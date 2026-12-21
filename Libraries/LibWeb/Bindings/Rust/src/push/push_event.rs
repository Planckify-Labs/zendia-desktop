/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! PushEvent, https://w3c.github.io/push-api/#pushevent-interface

use core::mem::offset_of;

use ak::Utf16String;
use libjs_rust::api::{Gc, Realm, Trace, Vm};

use crate::bindings::WebIdlResult;
use crate::bindings::conversions::{BufferSource, UsvString};
use crate::bindings::interface::{Inherits, Ref, Wrappable, allocate};
use crate::bindings::world::BrandedCallContext;
use crate::dom::event::Event;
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
#[repr(C)]
pub(crate) struct PushEvent {
    extendable_event: ExtendableEvent,
    data: Option<Ref<PushMessageData>>,
}

impl Wrappable for PushEvent {}

impl Inherits<ExtendableEvent> for PushEvent {
    const PARENT_IS_AT_START: bool = offset_of!(Self, extendable_event) == 0;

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
        let event = Event::new::<Self>(realm, event_type, &event_init.parent);
        let data = data.map(|bytes| PushMessageData::create(vm, realm, bytes));
        allocate(vm, |_| Self {
            extendable_event: ExtendableEvent::new(event),
            data,
        })
    }

    // https://w3c.github.io/push-api/#dom-pushevent-pushevent
    pub(crate) fn construct(
        cx: &BrandedCallContext<'_>,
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
    pub(crate) fn data(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<Option<Ref<PushMessageData>>> {
        Ok(self.data)
    }
}
