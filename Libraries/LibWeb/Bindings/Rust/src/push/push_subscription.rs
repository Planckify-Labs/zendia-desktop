/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! PushSubscription, https://w3c.github.io/push-api/#pushsubscription-interface

use ak::Utf16String;
use libjs_rust::api::{ArrayBuffer, ArrayBufferShared, Gc, Must, PropertyKey, Realm, Trace, Value, Vm};

use crate::bindings::conversions::{ToJs, UsvString};
use crate::bindings::interface::{Ref, Wrappable, allocate, create_dictionary_object, set_dictionary_member};
use crate::bindings::promise::create_promise;
use crate::bindings::world::{self, BrandedCallContext, StoredPromise, StoredValue};
use crate::bindings::WebIdlResult;
use crate::push::base64url_encode;
use crate::push::push_subscription_options::PushSubscriptionOptions;
use crate::service_worker::service_worker_container::ServiceWorkerRequestKind;
use crate::service_worker::zendia_requests;

// https://w3c.github.io/push-api/#pushencryptionkeyname-enumeration
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PushEncryptionKeyName {
    P256dh,
    Auth,
}

#[derive(Trace)]
pub(crate) struct PushSubscription {
    realm: Gc<Realm>,
    #[gc(untraced)]
    registration_id: u64,
    #[gc(untraced)]
    endpoint: String,
    #[gc(untraced)]
    expiration_time: Option<u64>,
    options: Ref<PushSubscriptionOptions>,
    #[gc(untraced)]
    p256dh: Vec<u8>,
    #[gc(untraced)]
    auth: Vec<u8>,
}

impl Wrappable for PushSubscription {
    fn relevant_realm(&self) -> Option<Gc<Realm>> {
        Some(self.realm)
    }
}

impl PushSubscription {
    /// The subscription that the Hub described: {"endpoint", "p256dh", "auth", "applicationServerKey",
    /// "expirationTime", "userVisibleOnly"}, keys in base64url.
    pub(crate) fn from_json(vm: &Vm, realm: Gc<Realm>, registration_id: u64, json: &serde_json::Value) -> Ref<Self> {
        let text = |key: &str| json.get(key).and_then(serde_json::Value::as_str).unwrap_or_default();
        let bytes = |key: &str| crate::push::base64url_decode(text(key)).unwrap_or_default();
        let application_server_key = json
            .get("applicationServerKey")
            .and_then(serde_json::Value::as_str)
            .and_then(crate::push::base64url_decode);
        let user_visible_only = json
            .get("userVisibleOnly")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let options = PushSubscriptionOptions::create(vm, realm, user_visible_only, application_server_key);
        allocate(vm, |_| Self {
            realm,
            registration_id,
            endpoint: text("endpoint").to_string(),
            expiration_time: json.get("expirationTime").and_then(serde_json::Value::as_u64),
            options,
            p256dh: bytes("p256dh"),
            auth: bytes("auth"),
        })
    }

    // https://w3c.github.io/push-api/#dom-pushsubscription-endpoint
    pub(crate) fn endpoint(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<UsvString> {
        Ok(UsvString::from_utf8(&self.endpoint))
    }

    // https://w3c.github.io/push-api/#dom-pushsubscription-expirationtime
    pub(crate) fn expiration_time(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<Option<u64>> {
        Ok(self.expiration_time)
    }

    // https://w3c.github.io/push-api/#dom-pushsubscription-options
    pub(crate) fn options(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<Ref<PushSubscriptionOptions>> {
        Ok(self.options)
    }

    // https://w3c.github.io/push-api/#dom-pushsubscription-getkey
    pub(crate) fn get_key<'w>(
        &self,
        cx: &mut BrandedCallContext<'w>,
        name: PushEncryptionKeyName,
    ) -> WebIdlResult<world::Value<'w>> {
        // The getKey() method retrieves keying material that can be used for encrypting and authenticating messages.
        // When getKey() is invoked the following process is followed:
        // 1. Find the internal slot corresponding to the key named by the name argument.
        // 2. If a slot was not found, return null.
        // 3. Initialize a variable key with a newly instantiated ArrayBuffer instance.
        // 4. If the internal slot contains a non-empty value, set the contents of key to a copy of that value.
        // 5. Return key.
        let key = match name {
            PushEncryptionKeyName::P256dh => &self.p256dh,
            PushEncryptionKeyName::Auth => &self.auth,
        };
        let key = Value::from_object(ArrayBuffer::create_from_bytes(
            cx.vm(),
            cx.realm(),
            key,
            ArrayBufferShared::No,
        ));
        Ok(StoredValue::from(key).load(cx))
    }

    // https://w3c.github.io/push-api/#dom-pushsubscription-unsubscribe
    pub(crate) fn unsubscribe<'w>(&self, cx: &mut BrandedCallContext<'w>) -> WebIdlResult<world::Promise<'w>> {
        // 1. Let promise be a new promise.
        let promise = create_promise(cx.vm(), self.realm);

        // 2. Run the following steps in parallel:
        // NB: The browser holds the subscriptions, and runs the steps.
        zendia_requests::ask(
            cx.vm(),
            promise,
            ServiceWorkerRequestKind::ZendiaPushUnsubscribe,
            self.registration_id,
            &serde_json::json!({ "endpoint": self.endpoint }),
            &[],
        );

        // 3. Return promise.
        Ok(StoredPromise::from(promise).load(cx))
    }

    // https://w3c.github.io/push-api/#dom-pushsubscription-tojson
    pub(crate) fn to_json<'w>(&self, cx: &mut BrandedCallContext<'w>) -> WebIdlResult<world::Value<'w>> {
        let object = create_dictionary_object(cx);
        let endpoint = Utf16String::from_utf8(&self.endpoint).to_js(cx).must();
        set_dictionary_member(cx, object, &PropertyKey::from_utf8("endpoint"), endpoint).must();
        let expiration_time = match self.expiration_time {
            #[allow(clippy::cast_precision_loss, reason = "an EpochTimeStamp fits a double")]
            Some(time) => Value::from_f64(time as f64),
            None => Value::NULL,
        };
        set_dictionary_member(cx, object, &PropertyKey::from_utf8("expirationTime"), expiration_time).must();
        let keys = create_dictionary_object(cx);
        for (name, key) in [("p256dh", &self.p256dh), ("auth", &self.auth)] {
            let value = Utf16String::from_utf8(&base64url_encode(key)).to_js(cx).must();
            set_dictionary_member(cx, keys, &PropertyKey::from_utf8(name), value).must();
        }
        set_dictionary_member(cx, object, &PropertyKey::from_utf8("keys"), Value::from_object(keys)).must();
        Ok(StoredValue::from(Value::from_object(object)).load(cx))
    }
}
