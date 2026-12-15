/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! PushEvent, https://w3c.github.io/push-api/#pushevent-interface

use core::ffi::c_void;
use core::ptr::NonNull;

use ak::Utf16String;
use libjs_rust::api::{Gc, Realm, Trace, Vm};

use crate::bindings::conversions::{BufferSource, UsvString};
use crate::bindings::event_target::CppEvent;
use crate::bindings::interface::{Inherits, Ref, Wrappable, allocate};
use crate::bindings::{CallContext, WebIdlResult};
use crate::push::push_message_data::PushMessageData;
use crate::service_worker::extendable_event::{ExtendableEvent, ExtendableEventInit};

/// The union (BufferSource or USVString) of Push/PushEvent.idl.
#[derive(Clone)]
pub(crate) enum PushMessageDataInit {
    BufferSource(BufferSource),
    USVString(UsvString),
}

/// The dictionary PushEventInit of Push/PushEvent.idl.
pub(crate) struct PushEventInit {
    pub(crate) parent: ExtendableEventInit,
    pub(crate) data: Option<PushMessageDataInit>,
}

#[derive(Trace)]
pub(crate) struct PushEvent {
    extendable_event: ExtendableEvent,
    data: Option<Ref<PushMessageData>>,
}

impl Wrappable for PushEvent {
    fn cpp_parent(&self) -> Option<NonNull<c_void>> {
        self.extendable_event.cpp_parent()
    }
}

impl Inherits<ExtendableEvent> for PushEvent {
    fn parent(&self) -> &ExtendableEvent {
        &self.extendable_event
    }
}

impl PushEvent {
    pub(crate) fn create(
        vm: &Vm,
        realm: Gc<Realm>,
        event_type: &Utf16String,
        event_init: &ExtendableEventInit,
        data: Option<Vec<u8>>,
    ) -> Ref<Self> {
        let event = CppEvent::create_for_owner(
            realm,
            event_type,
            event_init.parent.bubbles,
            event_init.parent.cancelable,
            event_init.parent.composed,
        );
        let data = data.map(|bytes| PushMessageData::create(vm, realm, bytes));
        let object = allocate(vm, |_| Self {
            extendable_event: ExtendableEvent::new(vm, event),
            data,
        });
        object.extendable_event.event().set_owner(object);
        object
    }

    // https://w3c.github.io/push-api/#dom-pushevent-pushevent
    pub(crate) fn event(&self) -> &CppEvent {
        self.extendable_event.event()
    }

    pub(crate) fn construct(
        cx: &mut CallContext,
        r#type: Utf16String,
        event_init_dict: PushEventInit,
    ) -> WebIdlResult<Ref<Self>> {
        // 1. If eventInitDict's data member is present, let data be its value, and set event's data attribute to a
        //    new PushMessageData instance with bytes set to: if data is a BufferSource, a copy of its bytes; if data
        //    is a USVString, the result of UTF-8 encoding it.
        let data = event_init_dict.data.as_ref().map(|data| match data {
            // SAFETY: Copying the bytes neither runs script nor allocates a cell.
            PushMessageDataInit::BufferSource(source) => unsafe { source.with_bytes(<[u8]>::to_vec) },
            PushMessageDataInit::USVString(text) => text.to_utf8().into_bytes(),
        });
        Ok(Self::create(
            cx.vm(),
            cx.realm(),
            &r#type,
            &event_init_dict.parent,
            data,
        ))
    }

    // https://w3c.github.io/push-api/#dom-pushevent-data
    pub(crate) fn data(&self, _: &mut CallContext) -> WebIdlResult<Option<Ref<PushMessageData>>> {
        Ok(self.data)
    }
}
