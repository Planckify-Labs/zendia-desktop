/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! BlobEvent, https://w3c.github.io/mediacapture-record/#blobevent-section

use core::mem::offset_of;

use ak::Utf16String;
use libjs_rust::api::{Gc, Realm, Trace, Vm};

use crate::bindings::WebIdlResult;
use crate::bindings::interface::{Inherits, Ref, Wrappable, allocate};
use crate::bindings::world::BrandedCallContext;
use crate::dom::event::{Event, EventInit};
use crate::file_api::blob::AnyBlob;

/// The dictionary BlobEventInit of MediaCapture/BlobEvent.idl.
pub(crate) struct BlobEventInit {
    pub(crate) parent: EventInit,
    pub(crate) data: AnyBlob,
    pub(crate) timecode: Option<f64>,
}

// https://w3c.github.io/mediacapture-record/#blobevent-section
#[derive(Trace)]
#[repr(C)]
pub(crate) struct BlobEvent {
    event: Event,
    data: AnyBlob,
    timecode: f64,
}

impl Inherits<Event> for BlobEvent {
    const PARENT_IS_AT_START: bool = offset_of!(Self, event) == 0;

    fn parent(&self) -> &Event {
        &self.event
    }
}

impl Wrappable for BlobEvent {}

#[expect(
    clippy::unnecessary_wraps,
    reason = "the bindings call every method of an implementation for its WebIDL result, whether or not it can fail"
)]
impl BlobEvent {
    pub(crate) fn create(vm: &Vm, realm: Gc<Realm>, event_name: &Utf16String, init: BlobEventInit) -> Ref<Self> {
        let event = Event::new::<Self>(realm, event_name, &init.parent);
        allocate(vm, |_| Self {
            event,
            data: init.data,
            timecode: init.timecode.unwrap_or(0.0),
        })
    }

    pub(crate) fn construct(
        cx: &BrandedCallContext<'_>,
        r#type: Utf16String,
        event_init_dict: BlobEventInit,
    ) -> WebIdlResult<Ref<Self>> {
        Ok(Self::create(cx.vm(), cx.realm(), &r#type, event_init_dict))
    }

    // https://w3c.github.io/mediacapture-record/#dom-blobevent-data
    pub(crate) fn data(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<AnyBlob> {
        Ok(self.data.clone())
    }

    // https://w3c.github.io/mediacapture-record/#dom-blobevent-timecode
    pub(crate) fn timecode(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<f64> {
        Ok(self.timecode)
    }
}
