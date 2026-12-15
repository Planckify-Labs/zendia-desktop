/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Zendia: MediaEncryptedEvent, https://w3c.github.io/encrypted-media/#mediaencryptedevent, which a media element
//! fires for the initialization data of its encrypted media.

use core::ffi::c_void;
use core::ptr::NonNull;

use ak::Utf16String;
use libjs_rust::api::{ArrayBuffer, ArrayBufferShared, Gc, Trace, Vm};

use crate::bindings::cpp_cell::{LentCppCell, cpp_class};
use crate::bindings::environment_settings_object::settings_object_argument;
use crate::bindings::event_target::{CppEvent, CppEventTarget, current_high_resolution_time};
use crate::bindings::interface::{Ref, Wrappable, allocate, with_temporary_execution_context_and_callbacks};
use crate::bindings::{CallContext, WebIdlResult};
use crate::dom::event::EventInit;

/// The dictionary MediaEncryptedEventInit of EncryptedMediaExtensions/MediaEncryptedEvent.idl.
pub(crate) struct MediaEncryptedEventInit {
    pub(crate) parent: EventInit,
    pub(crate) init_data_type: Utf16String,
    pub(crate) init_data: Option<Gc<ArrayBuffer>>,
}

#[derive(Trace)]
pub(crate) struct MediaEncryptedEvent {
    event: CppEvent,
    #[gc(untraced)]
    init_data_type: Utf16String,
    init_data: Option<Gc<ArrayBuffer>>,
}

impl Wrappable for MediaEncryptedEvent {
    fn cpp_parent(&self) -> Option<NonNull<c_void>> {
        self.event.as_cpp_parent()
    }
}

impl MediaEncryptedEvent {
    pub(crate) fn create(
        vm: &Vm,
        time_stamp: f64,
        event_name: &Utf16String,
        event_init: &EventInit,
        init_data_type: Utf16String,
        init_data: Option<Gc<ArrayBuffer>>,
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
            init_data_type,
            init_data,
        });
        object.event.set_owner(object);
        object
    }

    pub(crate) fn construct(
        cx: &mut CallContext,
        r#type: Utf16String,
        event_init_dict: MediaEncryptedEventInit,
    ) -> WebIdlResult<Ref<Self>> {
        Ok(Self::create(
            cx.vm(),
            current_high_resolution_time(cx.realm()),
            &r#type,
            &event_init_dict.parent,
            event_init_dict.init_data_type,
            event_init_dict.init_data,
        ))
    }

    pub(crate) fn event(&self) -> &CppEvent {
        &self.event
    }

    pub(crate) fn init_data_type(&self, _: &mut CallContext) -> WebIdlResult<Utf16String> {
        Ok(self.init_data_type.clone())
    }

    pub(crate) fn init_data(&self, _: &mut CallContext) -> WebIdlResult<Option<Gc<ArrayBuffer>>> {
        Ok(self.init_data)
    }
}

/// The media element's media holds initialization data of the type: fire encrypted at it.
/// https://w3c.github.io/encrypted-media/#initdata-encountered
///
/// # Safety
///
/// The settings object must be the media element's, the pointer the live element, and the bytes lent for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn web_rust_eme_fire_encrypted(
    settings_object: &LentCppCell<cpp_class::EnvironmentSettingsObject>,
    element: *mut c_void,
    init_data_type: ak::Span<'_, u8>,
    init_data: ak::Span<'_, u8>,
) {
    // SAFETY: The caller passes the element's live settings object and the element.
    let (vm, realm, element) = unsafe {
        let (vm, realm) = settings_object_argument(settings_object);
        (vm, realm, CppEventTarget::from_raw(element))
    };
    let init_data_type = Utf16String::from_utf8(&String::from_utf8_lossy(init_data_type.as_slice()));
    let init_data = init_data.as_slice().to_vec();
    with_temporary_execution_context_and_callbacks(realm, || {
        // 5. Fire an event named encrypted at the media element, with initDataType and initData.
        let buffer = ArrayBuffer::create_from_bytes(vm, realm, &init_data, ArrayBufferShared::No);
        let event = MediaEncryptedEvent::create(
            vm,
            current_high_resolution_time(realm),
            &Utf16String::from_utf8("encrypted"),
            &EventInit {
                bubbles: false,
                cancelable: false,
                composed: false,
            },
            init_data_type,
            Some(buffer),
        );
        let cpp_event = event.event().clone();
        cpp_event.set_is_trusted(true);
        element.dispatch_event(&cpp_event);
    });
}
