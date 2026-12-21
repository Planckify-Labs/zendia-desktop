/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! NotificationEvent, https://notifications.spec.whatwg.org/#notificationevent

use core::mem::offset_of;

use ak::Utf16String;
use libjs_rust::api::{Gc, Realm, Trace, Vm};

use crate::bindings::WebIdlResult;
use crate::bindings::interface::{Inherits, Ref, Wrappable, allocate};
use crate::bindings::world::BrandedCallContext;
use crate::dom::event::Event;
use crate::notifications_api::notification::Notification;
use crate::service_worker::extendable_event::{ExtendableEvent, ExtendableEventInit};

/// The dictionary NotificationEventInit of NotificationsAPI/NotificationEvent.idl.
pub(crate) struct NotificationEventInit {
    pub(crate) parent: ExtendableEventInit,
    pub(crate) notification: Ref<Notification>,
    pub(crate) action: Utf16String,
}

#[derive(Trace)]
#[repr(C)]
pub(crate) struct NotificationEvent {
    extendable_event: ExtendableEvent,
    notification: Ref<Notification>,
    #[gc(untraced)]
    action: Utf16String,
}

impl Wrappable for NotificationEvent {}

impl Inherits<ExtendableEvent> for NotificationEvent {
    const PARENT_IS_AT_START: bool = offset_of!(Self, extendable_event) == 0;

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
        let event = Event::new::<Self>(realm, event_type, &event_init.parent);
        allocate(vm, |_| Self {
            extendable_event: ExtendableEvent::new(event),
            notification,
            action,
        })
    }

    pub(crate) fn construct(
        cx: &BrandedCallContext<'_>,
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
    pub(crate) fn notification(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<Ref<Notification>> {
        Ok(self.notification)
    }

    // https://notifications.spec.whatwg.org/#dom-notificationevent-action
    pub(crate) fn action(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<Utf16String> {
        Ok(self.action.clone())
    }
}
