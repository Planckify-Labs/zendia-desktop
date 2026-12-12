/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! NotificationEvent, https://notifications.spec.whatwg.org/#notificationevent

use core::ffi::c_void;
use core::ptr::NonNull;

use ak::Utf16String;
use libjs_rust::api::{Gc, Realm, Trace, Vm};

use crate::bindings::event_target::CppEvent;
use crate::bindings::interface::{Inherits, Ref, Wrappable, allocate};
use crate::bindings::{CallContext, WebIdlResult};
use crate::notifications_api::notification::Notification;
use crate::service_worker::extendable_event::{ExtendableEvent, ExtendableEventInit};

/// The dictionary NotificationEventInit of NotificationsAPI/NotificationEvent.idl.
pub(crate) struct NotificationEventInit {
    pub(crate) parent: ExtendableEventInit,
    pub(crate) notification: Ref<Notification>,
    pub(crate) action: Utf16String,
}

#[derive(Trace)]
pub(crate) struct NotificationEvent {
    extendable_event: ExtendableEvent,
    notification: Ref<Notification>,
    #[gc(untraced)]
    action: Utf16String,
}

impl Wrappable for NotificationEvent {
    fn cpp_parent(&self) -> Option<NonNull<c_void>> {
        self.extendable_event.cpp_parent()
    }
}

impl Inherits<ExtendableEvent> for NotificationEvent {
    fn parent(&self) -> &ExtendableEvent {
        &self.extendable_event
    }
}

impl NotificationEvent {
    pub(crate) fn create(
        vm: &Vm,
        realm: Gc<Realm>,
        event_type: &Utf16String,
        event_init: &ExtendableEventInit,
        notification: Ref<Notification>,
        action: Utf16String,
    ) -> Ref<Self> {
        let event = CppEvent::create_for_owner(
            realm,
            event_type,
            event_init.parent.bubbles,
            event_init.parent.cancelable,
            event_init.parent.composed,
        );
        let object = allocate(vm, |_| Self {
            extendable_event: ExtendableEvent::new(vm, event),
            notification,
            action,
        });
        object.extendable_event.event().set_owner(object);
        object
    }

    pub(crate) fn event(&self) -> &CppEvent {
        self.extendable_event.event()
    }

    pub(crate) fn construct(
        cx: &mut CallContext,
        r#type: Utf16String,
        event_init_dict: NotificationEventInit,
    ) -> WebIdlResult<Ref<Self>> {
        Ok(Self::create(
            cx.vm(),
            cx.realm(),
            &r#type,
            &event_init_dict.parent,
            event_init_dict.notification,
            event_init_dict.action,
        ))
    }

    // https://notifications.spec.whatwg.org/#dom-notificationevent-notification
    pub(crate) fn notification(&self, _: &mut CallContext) -> WebIdlResult<Ref<Notification>> {
        Ok(self.notification)
    }

    // https://notifications.spec.whatwg.org/#dom-notificationevent-action
    pub(crate) fn action(&self, _: &mut CallContext) -> WebIdlResult<Utf16String> {
        Ok(self.action.clone())
    }
}
