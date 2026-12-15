/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Zendia: MediaKeyMessageEvent, https://w3c.github.io/encrypted-media/#mediakeymessageevent

use core::ffi::c_void;
use core::ptr::NonNull;

use ak::Utf16String;
use libjs_rust::api::{ArrayBuffer, Gc, Trace, Vm};

use crate::bindings::event_target::{CppEvent, current_high_resolution_time};
use crate::bindings::interface::{Ref, Wrappable, allocate};
use crate::bindings::{CallContext, WebIdlResult};
use crate::dom::event::EventInit;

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
pub(crate) struct MediaKeyMessageEvent {
    event: CppEvent,
    #[gc(untraced)]
    message_type: MediaKeyMessageType,
    message: Gc<ArrayBuffer>,
}

impl Wrappable for MediaKeyMessageEvent {
    fn cpp_parent(&self) -> Option<NonNull<c_void>> {
        self.event.as_cpp_parent()
    }
}

impl MediaKeyMessageEvent {
    pub(crate) fn create(
        vm: &Vm,
        time_stamp: f64,
        event_name: &Utf16String,
        event_init: &EventInit,
        message_type: MediaKeyMessageType,
        message: Gc<ArrayBuffer>,
    ) -> Ref<Self> {
        let event = CppEvent::create_for_owner_at(
            time_stamp,
            event_name,
            event_init.bubbles,
            event_init.cancelable,
            event_init.composed,
        );
        let object = allocate(vm, |_| Self {
            event,
            message_type,
            message,
        });
        object.event.set_owner(object);
        object
    }

    pub(crate) fn construct(
        cx: &mut CallContext,
        r#type: Utf16String,
        event_init_dict: MediaKeyMessageEventInit,
    ) -> WebIdlResult<Ref<Self>> {
        Ok(Self::create(
            cx.vm(),
            current_high_resolution_time(cx.realm()),
            &r#type,
            &event_init_dict.parent,
            event_init_dict.message_type,
            event_init_dict.message,
        ))
    }

    pub(crate) fn event(&self) -> &CppEvent {
        &self.event
    }

    pub(crate) fn message_type(&self, _: &mut CallContext) -> WebIdlResult<MediaKeyMessageType> {
        Ok(self.message_type)
    }

    pub(crate) fn message(&self, _: &mut CallContext) -> WebIdlResult<Gc<ArrayBuffer>> {
        Ok(self.message)
    }
}
