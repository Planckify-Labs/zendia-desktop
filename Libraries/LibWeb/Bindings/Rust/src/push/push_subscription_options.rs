/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! PushSubscriptionOptions, https://w3c.github.io/push-api/#pushsubscriptionoptions-interface

use libjs_rust::api::{ArrayBuffer, ArrayBufferShared, Gc, Realm, Trace, Value, Vm};

use crate::bindings::interface::{Ref, Wrappable, allocate};
use crate::bindings::world::{self, BrandedCallContext, StoredValue};
use crate::bindings::{CallContext, WebIdlResult};

#[derive(Trace)]
pub(crate) struct PushSubscriptionOptions {
    realm: Gc<Realm>,
    #[gc(untraced)]
    user_visible_only: bool,
    #[gc(untraced)]
    application_server_key: Option<Vec<u8>>,
}

impl Wrappable for PushSubscriptionOptions {
    fn relevant_realm(&self) -> Option<Gc<Realm>> {
        Some(self.realm)
    }
}

impl PushSubscriptionOptions {
    pub(crate) fn create(
        vm: &Vm,
        realm: Gc<Realm>,
        user_visible_only: bool,
        application_server_key: Option<Vec<u8>>,
    ) -> Ref<Self> {
        allocate(vm, |_| Self {
            realm,
            user_visible_only,
            application_server_key,
        })
    }

    // https://w3c.github.io/push-api/#dom-pushsubscriptionoptions-uservisibleonly
    pub(crate) fn user_visible_only(&self, _: &mut CallContext) -> WebIdlResult<bool> {
        Ok(self.user_visible_only)
    }

    // https://w3c.github.io/push-api/#dom-pushsubscriptionoptions-applicationserverkey
    pub(crate) fn application_server_key<'w>(&self, cx: &mut BrandedCallContext<'w>) -> WebIdlResult<world::Value<'w>> {
        let value = match &self.application_server_key {
            Some(key) => Value::from_object(ArrayBuffer::create_from_bytes(
                cx.vm(),
                cx.realm(),
                key,
                ArrayBufferShared::No,
            )),
            None => Value::NULL,
        };
        Ok(StoredValue::from(value).load(cx))
    }
}
