/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! PushMessageData, https://w3c.github.io/push-api/#pushmessagedata-interface

use ak::Utf16String;
use encoding_rs::UTF_8;
use libjs_rust::api::{
    ArrayBuffer, ArrayBufferShared, Gc, JSONObject, Object, Realm, Trace, TypedArrayKind, Utf16View, Value, Vm,
    create_typed_array_on_buffer,
};

use crate::bindings::conversions::UsvString;
use crate::bindings::interface::{Ref, Wrappable, allocate};
use crate::bindings::world::{self, BrandedCallContext, StoredValue};
use crate::bindings::{CallContext, WebIdlResult};
use crate::file_api::blob::Blob;

#[derive(Trace)]
pub(crate) struct PushMessageData {
    realm: Gc<Realm>,
    #[gc(untraced)]
    bytes: Vec<u8>,
}

impl Wrappable for PushMessageData {
    fn relevant_realm(&self) -> Option<Gc<Realm>> {
        Some(self.realm)
    }
}

impl PushMessageData {
    pub(crate) fn create(vm: &Vm, realm: Gc<Realm>, bytes: Vec<u8>) -> Ref<Self> {
        allocate(vm, |_| Self { realm, bytes })
    }

    fn utf8_decoded(&self) -> Utf16String {
        let (text, _) = UTF_8.decode_with_bom_removal(&self.bytes);
        Utf16String::from_utf8(&text)
    }

    // https://w3c.github.io/push-api/#dom-pushmessagedata-arraybuffer
    pub(crate) fn array_buffer<'w>(&self, cx: &mut BrandedCallContext<'w>) -> WebIdlResult<world::Value<'w>> {
        // The arrayBuffer() method steps are to return an ArrayBuffer whose contents are this's bytes.
        let buffer = Value::from_object(ArrayBuffer::create_from_bytes(
            cx.vm(),
            cx.realm(),
            &self.bytes,
            ArrayBufferShared::No,
        ));
        Ok(StoredValue::from(buffer).load(cx))
    }

    // https://w3c.github.io/push-api/#dom-pushmessagedata-blob
    pub(crate) fn blob(&self, cx: &mut CallContext) -> WebIdlResult<Ref<Blob>> {
        // The blob() method steps are to return a new Blob object whose contents are this's bytes.
        Ok(allocate(cx.vm(), |_| {
            Blob::new(self.bytes.clone(), Utf16String::from_utf8(""))
        }))
    }

    // https://w3c.github.io/push-api/#dom-pushmessagedata-bytes
    pub(crate) fn bytes<'w>(&self, cx: &mut BrandedCallContext<'w>) -> WebIdlResult<world::Value<'w>> {
        // The bytes() method steps are to return the result of creating a Uint8Array from this's bytes.
        let buffer = ArrayBuffer::create_from_bytes(cx.vm(), cx.realm(), &self.bytes, ArrayBufferShared::No);
        let typed_array = create_typed_array_on_buffer(
            cx.vm(),
            cx.realm(),
            TypedArrayKind::Uint8Array,
            self.bytes.len(),
            buffer,
        );
        Ok(StoredValue::from(Value::from_object(typed_array.upcast::<Object>())).load(cx))
    }

    // https://w3c.github.io/push-api/#dom-pushmessagedata-json
    pub(crate) fn json<'w>(&self, cx: &mut BrandedCallContext<'w>) -> WebIdlResult<world::Value<'w>> {
        // The json() method steps are to return the result of parsing JSON bytes to a JavaScript value given this's
        // bytes.
        let text = self.utf8_decoded();
        let value = JSONObject::parse_json(cx.vm(), Utf16View::of_string(&text), None)?;
        Ok(StoredValue::from(value).load(cx))
    }

    // https://w3c.github.io/push-api/#dom-pushmessagedata-text
    pub(crate) fn text(&self, _: &mut CallContext) -> WebIdlResult<UsvString> {
        // The text() method steps are to return the result of running UTF-8 decode on this's bytes.
        Ok(UsvString::from_utf16_string(&self.utf8_decoded()))
    }
}
