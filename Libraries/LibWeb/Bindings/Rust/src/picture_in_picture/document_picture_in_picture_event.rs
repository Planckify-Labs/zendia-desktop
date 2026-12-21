/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! DocumentPictureInPictureEvent, https://wicg.github.io/document-picture-in-picture/#documentpictureinpictureevent

use core::mem::offset_of;

use ak::Utf16String;
use libjs_rust::api::{Gc, Realm, Trace, Vm};

use crate::bindings::WebIdlResult;
use crate::bindings::conversions::CppInterface;
use crate::bindings::interface::{Inherits, Ref, Wrappable, allocate};
use crate::bindings::world::BrandedCallContext;
use crate::dom::event::{Event, EventInit};

// https://wicg.github.io/document-picture-in-picture/#documentpictureinpictureevent
/// The dictionary DocumentPictureInPictureEventInit of PictureInPicture/DocumentPictureInPicture.idl.
pub(crate) struct DocumentPictureInPictureEventInit {
    pub(crate) parent: EventInit,
    pub(crate) window: CppInterface,
}

#[derive(Trace)]
#[repr(C)]
pub(crate) struct DocumentPictureInPictureEvent {
    event: Event,
    window: CppInterface,
}

impl Inherits<Event> for DocumentPictureInPictureEvent {
    const PARENT_IS_AT_START: bool = offset_of!(Self, event) == 0;

    fn parent(&self) -> &Event {
        &self.event
    }
}

impl Wrappable for DocumentPictureInPictureEvent {}

impl DocumentPictureInPictureEvent {
    pub(crate) fn create(
        vm: &Vm,
        realm: Gc<Realm>,
        event_name: &Utf16String,
        event_init: &EventInit,
        window: CppInterface,
    ) -> Ref<DocumentPictureInPictureEvent> {
        let event = Event::new::<Self>(realm, event_name, event_init);
        allocate(vm, |_| DocumentPictureInPictureEvent { event, window })
    }

    pub(crate) fn construct(
        cx: &BrandedCallContext<'_>,
        r#type: Utf16String,
        event_init_dict: DocumentPictureInPictureEventInit,
    ) -> WebIdlResult<Ref<DocumentPictureInPictureEvent>> {
        Ok(Self::create(
            cx.vm(),
            cx.realm(),
            &r#type,
            &event_init_dict.parent,
            event_init_dict.window,
        ))
    }

    pub(crate) fn window(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<CppInterface> {
        Ok(self.window)
    }
}
