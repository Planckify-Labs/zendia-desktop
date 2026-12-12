/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! DocumentPictureInPictureEvent, https://wicg.github.io/document-picture-in-picture/#documentpictureinpictureevent

use core::ffi::c_void;
use core::ptr::NonNull;

use ak::Utf16String;
use libjs_rust::api::{Trace, Vm};

use crate::bindings::conversions::CppInterface;
use crate::bindings::event_target::{CppEvent, current_high_resolution_time};
use crate::bindings::interface::{Ref, Wrappable, allocate};
use crate::bindings::{CallContext, WebIdlResult};
use crate::dom::event::EventInit;

// https://wicg.github.io/document-picture-in-picture/#documentpictureinpictureevent
/// The dictionary DocumentPictureInPictureEventInit of PictureInPicture/DocumentPictureInPicture.idl.
pub(crate) struct DocumentPictureInPictureEventInit {
    pub(crate) parent: EventInit,
    pub(crate) window: CppInterface,
}

#[derive(Trace)]
pub(crate) struct DocumentPictureInPictureEvent {
    event: CppEvent,
    window: CppInterface,
}

impl Wrappable for DocumentPictureInPictureEvent {
    fn cpp_parent(&self) -> Option<NonNull<c_void>> {
        self.event.as_cpp_parent()
    }
}

impl DocumentPictureInPictureEvent {
    pub(crate) fn create(
        vm: &Vm,
        time_stamp: f64,
        event_name: &Utf16String,
        event_init: &EventInit,
        window: CppInterface,
    ) -> Ref<DocumentPictureInPictureEvent> {
        let event = CppEvent::create_for_owner_at(
            time_stamp,
            event_name,
            event_init.bubbles,
            event_init.cancelable,
            event_init.composed,
        );
        let object = allocate(vm, |_| DocumentPictureInPictureEvent { event, window });
        object.event.set_owner(object);
        object
    }

    pub(crate) fn construct(
        cx: &mut CallContext,
        r#type: Utf16String,
        event_init_dict: DocumentPictureInPictureEventInit,
    ) -> WebIdlResult<Ref<DocumentPictureInPictureEvent>> {
        Ok(Self::create(
            cx.vm(),
            current_high_resolution_time(cx.realm()),
            &r#type,
            &event_init_dict.parent,
            event_init_dict.window,
        ))
    }

    pub(crate) fn event(&self) -> &CppEvent {
        &self.event
    }

    pub(crate) fn window(&self, _: &mut CallContext) -> WebIdlResult<CppInterface> {
        Ok(self.window)
    }
}
