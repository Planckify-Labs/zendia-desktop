/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! PushSubscriptionChangeEvent, https://w3c.github.io/push-api/#pushsubscriptionchangeevent-interface

use core::ffi::c_void;
use core::ptr::NonNull;

use ak::Utf16String;
use libjs_rust::api::{Gc, Realm, Trace, Vm};

use crate::bindings::event_target::CppEvent;
use crate::bindings::interface::{Inherits, Ref, Wrappable, allocate};
use crate::bindings::{CallContext, WebIdlResult};
use crate::push::push_subscription::PushSubscription;
use crate::service_worker::extendable_event::{ExtendableEvent, ExtendableEventInit};

/// The dictionary PushSubscriptionChangeEventInit of Push/PushSubscriptionChangeEvent.idl.
pub(crate) struct PushSubscriptionChangeEventInit {
    pub(crate) parent: ExtendableEventInit,
    pub(crate) new_subscription: Option<Ref<PushSubscription>>,
    pub(crate) old_subscription: Option<Ref<PushSubscription>>,
}

#[derive(Trace)]
pub(crate) struct PushSubscriptionChangeEvent {
    extendable_event: ExtendableEvent,
    new_subscription: Option<Ref<PushSubscription>>,
    old_subscription: Option<Ref<PushSubscription>>,
}

impl Wrappable for PushSubscriptionChangeEvent {
    fn cpp_parent(&self) -> Option<NonNull<c_void>> {
        self.extendable_event.cpp_parent()
    }
}

impl Inherits<ExtendableEvent> for PushSubscriptionChangeEvent {
    fn parent(&self) -> &ExtendableEvent {
        &self.extendable_event
    }
}

impl PushSubscriptionChangeEvent {
    pub(crate) fn create(
        vm: &Vm,
        realm: Gc<Realm>,
        event_type: &Utf16String,
        event_init: &ExtendableEventInit,
        new_subscription: Option<Ref<PushSubscription>>,
        old_subscription: Option<Ref<PushSubscription>>,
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
            new_subscription,
            old_subscription,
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
        event_init_dict: PushSubscriptionChangeEventInit,
    ) -> WebIdlResult<Ref<Self>> {
        Ok(Self::create(
            cx.vm(),
            cx.realm(),
            &r#type,
            &event_init_dict.parent,
            event_init_dict.new_subscription,
            event_init_dict.old_subscription,
        ))
    }

    // https://w3c.github.io/push-api/#dom-pushsubscriptionchangeevent-newsubscription
    pub(crate) fn new_subscription(&self, _: &mut CallContext) -> WebIdlResult<Option<Ref<PushSubscription>>> {
        Ok(self.new_subscription)
    }

    // https://w3c.github.io/push-api/#dom-pushsubscriptionchangeevent-oldsubscription
    pub(crate) fn old_subscription(&self, _: &mut CallContext) -> WebIdlResult<Option<Ref<PushSubscription>>> {
        Ok(self.old_subscription)
    }
}
