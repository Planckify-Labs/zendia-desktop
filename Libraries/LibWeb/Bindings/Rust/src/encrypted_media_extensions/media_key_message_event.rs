/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Zendia: MediaKeyMessageEvent, https://w3c.github.io/encrypted-media/#mediakeymessageevent

use core::mem::offset_of;

use ak::Utf16String;
use libjs_rust::api::{ArrayBuffer, Gc, Realm, Trace, Vm};

use crate::bindings::WebIdlResult;
use crate::bindings::interface::{Inherits, Ref, Wrappable, allocate};
use crate::bindings::world::BrandedCallContext;
use crate::dom::event::{Event, EventInit};

// https://w3c.github.io/encrypted-media/#dom-mediakeymessagetype
#[derive(Clone, Copy, PartialEq, Eq)]
#[allow(dead_code, reason = "Clear Key sends license requests")]
pub(crate) enum MediaKeyMessageType {
    LicenseRequest,
    LicenseRenewal,
    LicenseRelease,
    IndividualizationRequest,
}

/// The dictionary MediaKeyMessageEventInit of EncryptedMediaExtensions/MediaKeyMessageEvent.idl.
pub(crate) struct MediaKeyMessageEventInit {
    pub(crate) parent: EventInit,
    pub(crate) message_type: MediaKeyMessageType,
    pub(crate) message: Gc<ArrayBuffer>,
}

#[derive(Trace)]
#[repr(C)]
pub(crate) struct MediaKeyMessageEvent {
    event: Event,
    #[gc(untraced)]
    message_type: MediaKeyMessageType,
    message: Gc<ArrayBuffer>,
}

impl Inherits<Event> for MediaKeyMessageEvent {
    const PARENT_IS_AT_START: bool = offset_of!(Self, event) == 0;

    fn parent(&self) -> &Event {
        &self.event
    }
}

impl Wrappable for MediaKeyMessageEvent {}

impl MediaKeyMessageEvent {
    pub(crate) fn create(
        vm: &Vm,
        realm: Gc<Realm>,
        event_name: &Utf16String,
        event_init: &EventInit,
        message_type: MediaKeyMessageType,
        message: Gc<ArrayBuffer>,
    ) -> Ref<Self> {
        let event = Event::new::<Self>(realm, event_name, event_init);
        allocate(vm, |_| Self {
            event,
            message_type,
            message,
        })
    }

    pub(crate) fn construct(
        cx: &BrandedCallContext<'_>,
        r#type: Utf16String,
        event_init_dict: MediaKeyMessageEventInit,
    ) -> WebIdlResult<Ref<Self>> {
        Ok(Self::create(
            cx.vm(),
            cx.realm(),
            &r#type,
            &event_init_dict.parent,
            event_init_dict.message_type,
            event_init_dict.message,
        ))
    }

    pub(crate) fn event(&self) -> &Event {
        &self.event
    }

    pub(crate) fn message_type(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<MediaKeyMessageType> {
        Ok(self.message_type)
    }

    pub(crate) fn message(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<Gc<ArrayBuffer>> {
        Ok(self.message)
    }
}
