/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! PushManager, https://w3c.github.io/push-api/#pushmanager-interface

use ak::Utf16String;
use libjs_rust::api::{Gc, Realm, Trace, Value, Vm};

use crate::bindings::conversions::{BufferSource, ToJs};
use crate::bindings::environment_settings_object::settings_object_of_realm;
use crate::bindings::global_object::window_from_global_object;
use crate::bindings::interface::{Ref, Wrappable, allocate, wrap};
use crate::bindings::promise::{
    TaskSource, WebIdlPromise, create_promise, create_rejected_promise_from_exception, queue_a_global_task,
    resolve_promise,
};
use crate::bindings::world::{self, BrandedCallContext, StoredPromise};
use crate::bindings::{Exception, WebIdlResult};
use crate::notifications_api::notification_permission::get_the_notifications_permission_state;
use crate::permissions_api::permission_status::PermissionState;
use crate::push::push_subscription::PushSubscription;
use crate::service_worker::service_worker_container::ServiceWorkerRequestKind;
use crate::service_worker::zendia_requests::{self, ZendiaAnswer};

/// The union (BufferSource or DOMString) of Push/PushManager.idl.
#[derive(Clone)]
pub(crate) enum PushApplicationServerKey {
    BufferSource(BufferSource),
    DOMString(Utf16String),
}

/// The dictionary PushSubscriptionOptionsInit of Push/PushManager.idl.
pub(crate) struct PushSubscriptionOptionsInit {
    pub(crate) user_visible_only: bool,
    pub(crate) application_server_key: Option<PushApplicationServerKey>,
}

#[derive(Trace)]
pub(crate) struct PushManager {
    realm: Gc<Realm>,
    #[gc(untraced)]
    registration_id: u64,
}

impl Wrappable for PushManager {
    fn relevant_realm(&self) -> Option<Gc<Realm>> {
        Some(self.realm)
    }
}

/// The content encodings this user agent decrypts, https://w3c.github.io/push-api/#dom-pushmanager-supportedcontentencodings
const SUPPORTED_CONTENT_ENCODINGS: [&str; 1] = ["aes128gcm"];

/// The length of an uncompressed P-256 public key, which is what an application server key is.
const P256_PUBLIC_KEY_LENGTH: usize = 65;

impl PushManager {
    pub(crate) fn create(vm: &Vm, realm: Gc<Realm>, registration_id: u64) -> Ref<Self> {
        allocate(vm, |_| Self { realm, registration_id })
    }

    // https://w3c.github.io/push-api/#dom-pushmanager-supportedcontentencodings
    pub(crate) fn supported_content_encodings(_: &BrandedCallContext<'_>) -> WebIdlResult<Vec<Utf16String>> {
        Ok(SUPPORTED_CONTENT_ENCODINGS
            .iter()
            .map(|encoding| Utf16String::from_utf8(encoding))
            .collect())
    }

    fn rejected(&self, vm: &Vm, exception: Exception) -> WebIdlPromise {
        create_rejected_promise_from_exception(vm, self.realm, exception)
    }

    pub(crate) fn subscribe<'w>(
        &self,
        cx: &mut BrandedCallContext<'w>,
        options: PushSubscriptionOptionsInit,
    ) -> WebIdlResult<world::Promise<'w>> {
        let promise = self.subscribe_steps(cx, options);
        Ok(StoredPromise::from(promise).load(cx))
    }

    pub(crate) fn get_subscription<'w>(&self, cx: &mut BrandedCallContext<'w>) -> WebIdlResult<world::Promise<'w>> {
        let promise = self.get_subscription_steps(cx);
        Ok(StoredPromise::from(promise).load(cx))
    }

    pub(crate) fn permission_state<'w>(
        &self,
        cx: &mut BrandedCallContext<'w>,
        options: PushSubscriptionOptionsInit,
    ) -> WebIdlResult<world::Promise<'w>> {
        let promise = self.permission_state_steps(cx, options);
        Ok(StoredPromise::from(promise).load(cx))
    }

    // https://w3c.github.io/push-api/#dom-pushmanager-subscribe
    fn subscribe_steps(&self, cx: &BrandedCallContext<'_>, options: PushSubscriptionOptionsInit) -> WebIdlPromise {
        let vm = cx.vm();

        // 1. If the options argument has a userVisibleOnly value set to false and the user agent requires it to be
        //    true, return a promise rejected with a "NotAllowedError" DOMException.
        // NB: Like Firefox, Zendia doesn't require it.

        // 2. If the options argument does not include a non-null value for the applicationServerKey member, and the
        //    push service requires one to be given, return a promise rejected with a "NotSupportedError" DOMException.
        // NB: Mozilla's push service doesn't require one.

        // 3. If the options argument includes a non-null value for the applicationServerKey attribute, run the
        //    following sub-steps:
        let mut application_server_key = None;
        if let Some(key) = &options.application_server_key {
            // 1. If applicationServerKey is a DOMString, set its value to an ArrayBuffer containing the sequence of
            //    octets that result from decoding applicationServerKey using the base64url encoding.
            // 2. If decoding fails, return a promise rejected with an "InvalidCharacterError" DOMException.
            let bytes = match key {
                PushApplicationServerKey::DOMString(text) => {
                    match crate::push::base64url_decode(&String::from_utf16_lossy(&text.to_utf16())) {
                        Some(bytes) => bytes,
                        None => {
                            return self.rejected(
                                vm,
                                Exception::Dom(
                                    "InvalidCharacterError",
                                    Utf16String::from_utf8("The application server key is not base64url"),
                                ),
                            );
                        }
                    }
                }
                // SAFETY: Copying the bytes neither runs script nor allocates a cell.
                PushApplicationServerKey::BufferSource(source) => unsafe { source.with_bytes(<[u8]>::to_vec) },
            };

            // 3. Ensure that applicationServerKey describes a valid point on the P-256 curve. If its value is
            //    invalid, return a promise rejected with an "InvalidAccessError" DOMException.
            // NB: The browser checks that the point is on the curve; the shape is checked here.
            if bytes.len() != P256_PUBLIC_KEY_LENGTH || bytes[0] != 0x04 {
                return self.rejected(
                    vm,
                    Exception::Dom(
                        "InvalidAccessError",
                        Utf16String::from_utf8("The application server key is not a P-256 public key"),
                    ),
                );
            }
            application_server_key = Some(bytes);
        }

        // 4. Let promise be a new promise.
        let promise = create_promise(vm, self.realm);

        // 5. Return promise and continue the following steps asynchronously.
        // NB: The browser runs the remaining steps: It checks the registration's active worker, asks for permission
        //     to show notifications when there is none yet, and subscribes with the push service. A window may only
        //     ask while it has transient activation.
        let window = window_from_global_object(self.realm.global_object());
        let details = serde_json::json!({
            "userVisibleOnly": options.user_visible_only,
            "applicationServerKey": application_server_key.as_deref().map(crate::push::base64url_encode),
            "fromWindow": window.is_some(),
            "activation": window.as_ref().is_some_and(|window| window.has_transient_activation()),
        });
        zendia_requests::ask(
            vm,
            promise,
            ServiceWorkerRequestKind::ZendiaPushSubscribe,
            self.registration_id,
            &details,
            &[],
        );
        promise
    }

    // https://w3c.github.io/push-api/#dom-pushmanager-getsubscription
    fn get_subscription_steps(&self, cx: &BrandedCallContext<'_>) -> WebIdlPromise {
        // 1. Let promise be a new promise.
        let promise = create_promise(cx.vm(), self.realm);

        // 2. Return promise and continue the following steps asynchronously.
        // NB: The browser holds the subscriptions.
        zendia_requests::ask(
            cx.vm(),
            promise,
            ServiceWorkerRequestKind::ZendiaPushGetSubscription,
            self.registration_id,
            &serde_json::json!({}),
            &[],
        );
        promise
    }

    // https://w3c.github.io/push-api/#dom-pushmanager-permissionstate
    fn permission_state_steps(&self, cx: &BrandedCallContext<'_>, _options: PushSubscriptionOptionsInit) -> WebIdlPromise {
        let vm = cx.vm();

        // 1. Let promise be a new promise.
        let promise = create_promise(vm, self.realm);

        // 2. Return promise and continue the following steps asynchronously.
        // 3. Retrieve the push permission status (PermissionState) of the requesting webapp.
        // NB: As in Firefox, the push permission is the permission to show notifications.
        let state = get_the_notifications_permission_state(&settings_object_of_realm(vm, self.realm));

        // 4. Resolve promise with the PermissionState providing the push permission status.
        let name: &'static str = match state {
            PermissionState::Granted => "granted",
            PermissionState::Denied => "denied",
            PermissionState::Prompt => "prompt",
        };
        queue_a_global_task(
            vm,
            self.realm.global_object(),
            TaskSource::DOMManipulation,
            (promise, name),
            |vm, (promise, name)| {
                let realm = crate::bindings::promise::promise_realm(promise);
                crate::bindings::interface::with_temporary_execution_context_and_callbacks(realm, || {
                    let value = crate::bindings::world::with_call_context(vm, realm, |cx| {
                        Utf16String::from_utf8(name).to_js(cx)
                    })
                    .unwrap_or(Value::UNDEFINED);
                    resolve_promise(vm, promise, value);
                });
            },
        );
        promise
    }
}

/// Settles a Push request with the browser's answer: {"subscription": null or a subscription, "registrationId"} for
/// subscribe() and getSubscription(), {"ok": bool} for unsubscribe().
pub(crate) fn settle_push_request(
    vm: &Vm,
    promise: WebIdlPromise,
    kind: ServiceWorkerRequestKind,
    answer: &ZendiaAnswer,
) {
    let realm = crate::bindings::promise::promise_realm(promise);
    match kind {
        ServiceWorkerRequestKind::ZendiaPushUnsubscribe => {
            let ok = answer
                .json
                .get("ok")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            resolve_promise(vm, promise, Value::from_bool(ok));
        }
        _ => {
            let subscription = answer.json.get("subscription").filter(|value| !value.is_null());
            let Some(subscription) = subscription else {
                resolve_promise(vm, promise, Value::NULL);
                return;
            };
            let registration_id = answer
                .json
                .get("registrationId")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or_default();
            let subscription = PushSubscription::from_json(vm, realm, registration_id, subscription);
            let wrapped = crate::bindings::world::with_call_context(vm, realm, |cx| {
                Value::from_object(wrap(cx, subscription))
            });
            resolve_promise(vm, promise, wrapped);
        }
    }
}
