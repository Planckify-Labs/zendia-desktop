/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Zendia: what the service worker APIs that Zendia adds ask the Hub for, and how its answers come back: Push
//! (PushManager, PushSubscription), the notifications of a service worker registration (showNotification(),
//! getNotifications(), and close() of one of them), Clients.openWindow() and WindowClient.focus().
//!
//! A request names its kind, the registration it is about (0 for none), a JSON object of details and bytes. The Hub
//! answers with a JSON object and bytes, except openWindow() and focus(), which it answers as it answers
//! WindowClient.navigate().

use core::ffi::c_void;

use ak::Utf16String;
use libjs_rust::api::{EmbedderCell, EmbedderClass, EmbedderValue, Gc, Realm, Trace, Vm};

use crate::bindings::Exception;
use crate::bindings::environment_settings_object::settings_object_of_realm;
use crate::bindings::interface::with_temporary_execution_context_and_callbacks;
use crate::bindings::promise::{
    TaskSource, WebIdlPromise, promise_realm, queue_a_global_task, reject_promise_with_exception,
};
use crate::service_worker::service_worker_container::{
    ServiceWorkerRequestKind, add_pending_request, take_pending_request_of_kinds,
};

unsafe extern "C" {
    /// Sends the request to the Hub, through the page or the worker of the settings object.
    fn web_zendia_service_worker_request(
        settings_object: *mut c_void,
        request_id: u64,
        registration_id: u64,
        kind: ak::Span<'_, u8>,
        details: ak::Span<'_, u8>,
        bytes: ak::Span<'_, u8>,
    );
}

/// The kinds of request whose answer comes through web_rust_zendia_service_worker_request_settled().
const ANSWERED_KINDS: [ServiceWorkerRequestKind; 7] = [
    ServiceWorkerRequestKind::ZendiaPushSubscribe,
    ServiceWorkerRequestKind::ZendiaPushGetSubscription,
    ServiceWorkerRequestKind::ZendiaPushPermissionState,
    ServiceWorkerRequestKind::ZendiaPushUnsubscribe,
    ServiceWorkerRequestKind::ZendiaShowNotification,
    ServiceWorkerRequestKind::ZendiaGetNotifications,
    ServiceWorkerRequestKind::ClientNavigate,
];

fn kind_name(kind: ServiceWorkerRequestKind) -> &'static str {
    match kind {
        ServiceWorkerRequestKind::ZendiaPushSubscribe => "push.subscribe",
        ServiceWorkerRequestKind::ZendiaPushGetSubscription => "push.getSubscription",
        ServiceWorkerRequestKind::ZendiaPushPermissionState => "push.permissionState",
        ServiceWorkerRequestKind::ZendiaPushUnsubscribe => "push.unsubscribe",
        ServiceWorkerRequestKind::ZendiaShowNotification => "notification.show",
        ServiceWorkerRequestKind::ZendiaGetNotifications => "notification.get",
        _ => unreachable!("only Zendia's kinds are named"),
    }
}

fn send(
    vm: &Vm,
    realm: Gc<Realm>,
    request_id: u64,
    registration_id: u64,
    kind: &str,
    details: &serde_json::Value,
    bytes: &[u8],
) {
    let details = details.to_string();
    // SAFETY: The realm is live, and the strings and bytes are lent for the call.
    unsafe {
        web_zendia_service_worker_request(
            settings_object_of_realm(vm, realm).as_ptr(),
            request_id,
            registration_id,
            ak::Span::new(kind.as_bytes()),
            ak::Span::new(details.as_bytes()),
            ak::Span::new(bytes),
        );
    }
}

/// Asks the Hub, and settles the promise once it answers: answered() runs with the answer, in a task on the promise's
/// global.
pub(crate) fn ask(
    vm: &Vm,
    promise: WebIdlPromise,
    kind: ServiceWorkerRequestKind,
    registration_id: u64,
    details: &serde_json::Value,
    bytes: &[u8],
) {
    let realm = promise_realm(promise);
    let request_id = add_pending_request(vm, promise, kind);
    send(vm, realm, request_id, registration_id, kind_name(kind), details, bytes);
}

/// Asks the Hub to run openWindow() or focus() ("clients.openWindow", "client.focus"), which it answers as
/// WindowClient.navigate().
pub(crate) fn ask_for_window_client(vm: &Vm, promise: WebIdlPromise, kind: &str, details: &serde_json::Value) {
    let realm = promise_realm(promise);
    let request_id = add_pending_request(vm, promise, ServiceWorkerRequestKind::ClientNavigate);
    send(vm, realm, request_id, 0, kind, details, &[]);
}

/// Tells the Hub something that needs no answer, such as that a notification is to close.
pub(crate) fn tell(vm: &Vm, realm: Gc<Realm>, kind: &str, registration_id: u64, details: &serde_json::Value) {
    send(vm, realm, 0, registration_id, kind, details, &[]);
}

/// The Hub's answer to a request, as the steps that settle the request's promise get it.
pub(crate) struct ZendiaAnswer {
    pub(crate) json: serde_json::Value,
}

impl ZendiaAnswer {
    /// The DOMException the Hub's answer names, if it is a refusal: {"error": name, "message": text}.
    pub(crate) fn exception(&self) -> Option<Exception> {
        let name = self.json.get("error")?.as_str()?;
        let message = Utf16String::from_utf8(self.json.get("message").and_then(|m| m.as_str()).unwrap_or(name));
        Some(match name {
            "TypeError" => Exception::TypeError(message),
            "NotAllowedError" => Exception::Dom("NotAllowedError", message),
            "AbortError" => Exception::Dom("AbortError", message),
            "NotSupportedError" => Exception::Dom("NotSupportedError", message),
            "InvalidAccessError" => Exception::Dom("InvalidAccessError", message),
            _ => Exception::Dom("InvalidStateError", message),
        })
    }
}

#[derive(Trace)]
struct SettledRequest {
    promise: WebIdlPromise,
    #[gc(untraced)]
    kind: ServiceWorkerRequestKind,
    #[gc(untraced)]
    answer: ZendiaAnswerCell,
}

/// The answer, which the task takes once.
struct ZendiaAnswerCell(core::cell::RefCell<Option<ZendiaAnswer>>);

static SETTLED_REQUEST_CLASS: EmbedderClass<SettledRequest> = EmbedderClass::new("ZendiaServiceWorkerAnswer");

impl EmbedderValue for SettledRequest {
    const CLASS: &'static EmbedderClass<Self> = &SETTLED_REQUEST_CLASS;
}

fn settle(vm: &Vm, request: &SettledRequest, answer: ZendiaAnswer) {
    let promise = request.promise;
    if let Some(exception) = answer.exception() {
        reject_promise_with_exception(vm, promise, exception);
        return;
    }
    match request.kind {
        ServiceWorkerRequestKind::ZendiaPushSubscribe
        | ServiceWorkerRequestKind::ZendiaPushGetSubscription
        | ServiceWorkerRequestKind::ZendiaPushPermissionState
        | ServiceWorkerRequestKind::ZendiaPushUnsubscribe => {
            crate::push::push_manager::settle_push_request(vm, promise, request.kind, &answer);
        }
        ServiceWorkerRequestKind::ZendiaShowNotification | ServiceWorkerRequestKind::ZendiaGetNotifications => {
            crate::notifications_api::notification::settle_service_worker_notification_request(
                vm,
                promise,
                request.kind,
                &answer,
            );
        }
        // A refused openWindow() or focus() was rejected above.
        _ => crate::bindings::promise::resolve_promise(vm, promise, libjs_rust::api::Value::NULL),
    }
}

/// The Hub answered a request of this process.
///
/// # Safety
///
/// The answer and the bytes must be lent for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn web_rust_zendia_service_worker_request_settled(
    request_id: u64,
    answer: ak::Span<'_, u8>,
    _bytes: ak::Span<'_, u8>,
) {
    let vm = Vm::of_this_thread();
    // NB: The Hub answers openWindow() and focus() (ClientNavigate requests) through
    //     web_rust_service_worker_client_navigated(), and through here only when it refuses them.
    let Some((request, _root)) = take_pending_request_of_kinds(vm, request_id, &ANSWERED_KINDS) else {
        return;
    };
    let json = serde_json::from_slice(answer.as_slice())
        .unwrap_or_else(|_| serde_json::json!({ "error": "InvalidStateError" }));
    let settled = SETTLED_REQUEST_CLASS.allocate(vm, |_| SettledRequest {
        promise: request.promise,
        kind: request.kind(),
        answer: ZendiaAnswerCell(core::cell::RefCell::new(Some(ZendiaAnswer { json }))),
    });
    queue_a_global_task(
        vm,
        promise_realm(settled.promise).global_object(),
        TaskSource::DOMManipulation,
        settled,
        |vm, settled: Gc<EmbedderCell<SettledRequest>>| {
            let realm = promise_realm(settled.promise);
            let Some(answer) = settled.answer.0.borrow_mut().take() else {
                return;
            };
            with_temporary_execution_context_and_callbacks(realm, || settle(vm, &settled, answer));
        },
    );
}

/// Dispatches a functional event that the browser sends the service worker at its global object: "push" with the
/// message's bytes, when details has "hasData"; "notificationclick" and "notificationclose" with the notification the
/// browser describes in details ({"registrationId", "notification", "action"}). Returns the id that the event is in
/// the set of extended events with, or 0 if it is not in it.
///
/// # Safety
///
/// The settings object must be live, and the pointer must be the live global EventTarget of its realm. The strings
/// and bytes must be lent for the call. `on_pending_events_changed` must be callable with `ctx` for as long as the
/// process runs the worker.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn web_rust_zendia_dispatch_functional_event(
    settings_object: &crate::bindings::cpp_cell::LentCppCell<
        crate::bindings::cpp_cell::cpp_class::EnvironmentSettingsObject,
    >,
    global: *mut c_void,
    event_type: ak::Span<'_, u8>,
    details: ak::Span<'_, u8>,
    bytes: ak::Span<'_, u8>,
    ctx: *mut c_void,
    on_pending_events_changed: crate::service_worker::messages::OnPendingEventsChanged,
) -> u64 {
    use crate::bindings::interface::Inherits;
    use crate::service_worker::extendable_event::ExtendableEventInit;

    // SAFETY: The caller passes a live settings object and its global EventTarget.
    let (vm, realm, global) = unsafe {
        let (vm, realm) = crate::bindings::environment_settings_object::settings_object_argument(settings_object);
        (
            vm,
            realm,
            crate::bindings::event_target::CppEventTarget::from_raw(global),
        )
    };
    crate::service_worker::messages::set_on_pending_events_changed(ctx, on_pending_events_changed);
    let event_type = String::from_utf8_lossy(event_type.as_slice()).into_owned();
    let details: serde_json::Value = serde_json::from_slice(details.as_slice()).unwrap_or_default();
    let event_init = ExtendableEventInit {
        parent: crate::dom::event::EventInit {
            bubbles: false,
            cancelable: false,
            composed: false,
        },
    };
    let name = Utf16String::from_utf8(&event_type);

    let (cpp_event, lifetime) =
        match event_type.as_str() {
            // https://w3c.github.io/push-api/#receiving-a-push-message
            // 2. Fire a functional event named "push" using PushEvent on registration with the following properties:
            //    data: A new PushMessageData object with bytes set to the bytes of the message, if any.
            "push" => {
                let has_data = details
                    .get("hasData")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false);
                let data = has_data.then(|| bytes.as_slice().to_vec());
                let event = crate::push::push_event::PushEvent::create(vm, realm, &name, &event_init, data);
                (event.parent().event().clone(), event.parent().lifetime())
            }
            // https://w3c.github.io/push-api/#the-pushsubscriptionchange-event
            "pushsubscriptionchange" => {
                let registration_id = details
                    .get("registrationId")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or_default();
                let old_subscription = details.get("oldSubscription").filter(|v| v.is_object()).map(|v| {
                    crate::push::push_subscription::PushSubscription::from_json(vm, realm, registration_id, v)
                });
                let new_subscription = details.get("newSubscription").filter(|v| v.is_object()).map(|v| {
                    crate::push::push_subscription::PushSubscription::from_json(vm, realm, registration_id, v)
                });
                let event = crate::push::push_subscription_change_event::PushSubscriptionChangeEvent::create(
                    vm,
                    realm,
                    &name,
                    &event_init,
                    new_subscription,
                    old_subscription,
                );
                (event.parent().event().clone(), event.parent().lifetime())
            }
            // https://notifications.spec.whatwg.org/#activating-a-notification
            // https://notifications.spec.whatwg.org/#handle-close-events
            // Fire a service worker notification event named "notificationclick" (or "notificationclose") given the
            // notification (and the action).
            "notificationclick" | "notificationclose" => {
                let registration_id = details
                    .get("registrationId")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or_default();
                let notification = details.get("notification").cloned().unwrap_or_default();
                let action = details
                    .get("action")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default();
                let notification = crate::notifications_api::notification::Notification::create_persistent(
                    vm,
                    realm,
                    registration_id,
                    &notification,
                );
                let event = crate::notifications_api::notification_event::NotificationEvent::create(
                    vm,
                    realm,
                    &name,
                    &event_init,
                    notification,
                    Utf16String::from_utf8(action),
                );
                (event.parent().event().clone(), event.parent().lifetime())
            }
            _ => return 0,
        };
    cpp_event.set_is_trusted(true);
    global.dispatch_event(&cpp_event);
    crate::service_worker::messages::update_service_worker_extended_events_set(vm, lifetime).unwrap_or(0)
}
