/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Web Push (`PushManager`): the Hub's requests for subscriptions (`zendia_service_worker_request`), which the push
//! service client of the core answers, and the messages it receives, which go to the subscription's service worker
//! (`zendia_dispatch_push`). The permission to push is the permission to show notifications, as in Firefox: a site
//! without it is asked from the user's click.

use super::HubTabAdapter;
use crate::hub;
use hub_protocol::ipc_types::hub_server::messages as server;
use libipc_rust::wire::Utf8String;
use serde_json::{Value, json};
use zendia_browser_core::push_service::{PushDelivery, PushService, PushSubscriptionChange, SubscribeError};
use zendia_browser_core::site_info::PermissionState;

/// The scope of the account's push subscription, as Firefox names it (`FxAccountsPushService`). Its messages go to
/// Sync, not to a service worker.
pub const FXA_PUSH_SCOPE: &str = "chrome://fxa-device-update";

type FxaPushHandler = Box<dyn Fn(String) + Send + Sync>;

fn fxa_push_handler() -> &'static std::sync::Mutex<Option<FxaPushHandler>> {
    static HANDLER: std::sync::Mutex<Option<FxaPushHandler>> = std::sync::Mutex::new(None);
    &HANDLER
}

/// Who hears the account's push messages (decrypted, as text): Sync.
pub fn set_fxa_push_handler(handler: impl Fn(String) + Send + Sync + 'static) {
    *fxa_push_handler().lock().unwrap_or_else(|error| error.into_inner()) = Some(Box::new(handler));
}

/// The account's push subscription, made on first use (blocking: call it off the UI thread).
pub fn fxa_push_subscription() -> Option<zendia_browser_core::push::PushSubscriptionRecord> {
    let service = push_service_slot().get()?.clone();
    service.subscribe(FXA_PUSH_SCOPE, "chrome://fxa", None, false).ok()
}

fn push_service_slot() -> &'static std::sync::OnceLock<PushService> {
    static SERVICE: std::sync::OnceLock<PushService> = std::sync::OnceLock::new();
    &SERVICE
}

fn answer(answer_id: u64, answer: Value) {
    hub::connection().post_or_log(server::ZendiaAnswerServiceWorkerRequest {
        answer_id,
        answer_json: Utf8String::from(answer.to_string().as_str()),
    });
}

fn refuse(answer_id: u64, error: &str, message: &str) {
    answer(answer_id, json!({ "error": error, "message": message }));
}

/// Starts the push service of the profile (`push.json`): it reconnects for the subscriptions it has, and sends their
/// messages to their service workers.
pub fn start_push_service(path: Option<std::path::PathBuf>) {
    let _ = push_service_slot().get_or_init(|| {
        PushService::start_with_change(
            path,
            |delivery: PushDelivery| {
                if delivery.scope == FXA_PUSH_SCOPE {
                    let text = String::from_utf8_lossy(delivery.data.as_deref().unwrap_or_default()).into_owned();
                    if let Some(handler) = fxa_push_handler()
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .as_ref()
                    {
                        handler(text);
                    }
                    return;
                }
                hub::connection().post_or_log(server::ZendiaDispatchPush {
                    scope_url: Utf8String::from(delivery.scope.as_str()),
                    is_private: false,
                    data: delivery.data,
                });
            },
            |change: PushSubscriptionChange| {
                if change.scope == FXA_PUSH_SCOPE {
                    return;
                }
                let details = json!({
                    "oldSubscription": change.old_subscription.map(|s| s.engine_json()),
                    "newSubscription": change.new_subscription.map(|s| s.engine_json()),
                });
                hub::connection().post_or_log(server::ZendiaDispatchPushSubscriptionChange {
                    scope_url: Utf8String::from(change.scope.as_str()),
                    is_private: false,
                    details_json: Utf8String::from(details.to_string().as_str()),
                });
            },
        )
    });
}

fn subscribe_now(answer_id: u64, details: Value) {
    let Some(service) = push_service_slot().get().cloned() else {
        refuse(answer_id, "NotSupportedError", "Push is not available");
        return;
    };
    std::thread::spawn(move || {
        let text = |key: &str| details.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
        let key = details
            .get("applicationServerKey")
            .and_then(Value::as_str)
            .map(str::to_string);
        let user_visible_only = details.get("userVisibleOnly").and_then(Value::as_bool).unwrap_or(false);
        match service.subscribe(&text("scope"), &text("origin"), key, user_visible_only) {
            Ok(record) => answer(
                answer_id,
                json!({ "registrationId": details.get("registrationId"), "subscription": record.engine_json() }),
            ),
            Err(SubscribeError::KeyDiffers) => refuse(
                answer_id,
                "InvalidStateError",
                "The registration is subscribed with another application server key",
            ),
            Err(SubscribeError::Unavailable(error)) => refuse(answer_id, "AbortError", &error),
        }
    });
}

impl HubTabAdapter {
    /// Handles `zendia_service_worker_request` from the Hub: Push's subscribe, getSubscription and unsubscribe.
    pub fn on_service_worker_request(&self, answer_id: u64, kind: &str, details_json: &str) {
        let details: Value = serde_json::from_str(details_json).unwrap_or_else(|_| json!({}));
        let text = |key: &str| details.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
        let Some(service) = push_service_slot().get().cloned() else {
            refuse(answer_id, "NotSupportedError", "Push is not available");
            return;
        };
        match kind {
            "push.getSubscription" => answer(
                answer_id,
                json!({
                    "registrationId": details.get("registrationId"),
                    "subscription": service.subscription(&text("scope")).map(|record| record.engine_json()),
                }),
            ),
            "push.unsubscribe" => {
                let scope = text("scope");
                std::thread::spawn(move || answer(answer_id, json!({ "ok": service.unsubscribe(&scope) })));
            }
            "push.subscribe" => {
                // Private windows have no push, as in Firefox.
                if details.get("private").and_then(Value::as_bool).unwrap_or(false) {
                    refuse(answer_id, "NotAllowedError", "Push is not available in private windows");
                    return;
                }
                let origin = text("origin");
                match self.core.notification_permission_of(&origin) {
                    PermissionState::Allow => subscribe_now(answer_id, details),
                    PermissionState::Block => {
                        refuse(answer_id, "NotAllowedError", "The site may not show notifications");
                    }
                    _ => {
                        // The user is asked from a click in one of the site's windows only.
                        let view_id = details.get("viewId").and_then(Value::as_u64);
                        let activation = details.get("activation").and_then(Value::as_bool).unwrap_or(false);
                        match view_id.filter(|_| activation) {
                            Some(view_id) => self.core.feed_push_permission_request(
                                self.tab_id_for_view(view_id),
                                view_id,
                                answer_id,
                                &origin,
                                details_json,
                            ),
                            None => refuse(
                                answer_id,
                                "NotAllowedError",
                                "The site needs the permission to show notifications, which it asks for from a click",
                            ),
                        }
                    }
                }
            }
            _ => refuse(answer_id, "NotSupportedError", "Unknown request"),
        }
    }

    /// Implementation of [`zendia_browser_core::TabSource::continue_push_subscribe`].
    pub(super) fn continue_push_subscribe(&self, answer_id: u64, details_json: &str, allowed: bool) {
        if !allowed {
            refuse(answer_id, "NotAllowedError", "The user did not allow notifications");
            return;
        }
        subscribe_now(
            answer_id,
            serde_json::from_str(details_json).unwrap_or_else(|_| json!({})),
        );
    }
}

/// Ends the push subscriptions of a site whose notifications were blocked or reset.
pub fn forget_push_subscriptions_of(origin: &str) {
    if let Some(service) = push_service_slot().get() {
        service.unsubscribe_origin(origin);
    }
}

/// Ends the push subscriptions of the sites of a base domain whose data was cleared.
pub fn forget_push_subscriptions_of_base_domain(base_domain: &str) {
    if let Some(service) = push_service_slot().get() {
        service.unsubscribe_matching(|origin| {
            let host = zendia_browser_core::site_info::host_for_url(origin);
            host == base_domain || host.ends_with(&format!(".{base_domain}"))
        });
    }
}
