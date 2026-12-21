/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! PushSubscriptionChangeEvent, https://w3c.github.io/push-api/#pushsubscriptionchangeevent-interface

use core::mem::offset_of;

use ak::Utf16String;
use libjs_rust::api::{Gc, Realm, Trace, Vm};

use crate::bindings::WebIdlResult;
use crate::bindings::interface::{Inherits, Ref, Wrappable, allocate};
use crate::bindings::world::BrandedCallContext;
use crate::dom::event::Event;
use crate::push::push_subscription::PushSubscription;
use crate::service_worker::extendable_event::{ExtendableEvent, ExtendableEventInit};

/// The dictionary PushSubscriptionChangeEventInit of Push/PushSubscriptionChangeEvent.idl.
pub(crate) struct PushSubscriptionChangeEventInit {
    pub(crate) parent: ExtendableEventInit,
    pub(crate) new_subscription: Option<Ref<PushSubscription>>,
    pub(crate) old_subscription: Option<Ref<PushSubscription>>,
}

#[derive(Trace)]
#[repr(C)]
pub(crate) struct PushSubscriptionChangeEvent {
    extendable_event: ExtendableEvent,
    new_subscription: Option<Ref<PushSubscription>>,
    old_subscription: Option<Ref<PushSubscription>>,
}

impl Wrappable for PushSubscriptionChangeEvent {}

impl Inherits<ExtendableEvent> for PushSubscriptionChangeEvent {
    const PARENT_IS_AT_START: bool = offset_of!(Self, extendable_event) == 0;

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
        let event = Event::new::<Self>(realm, event_type, &event_init.parent);
        allocate(vm, |_| Self {
            extendable_event: ExtendableEvent::new(event),
            new_subscription,
            old_subscription,
        })
    }

    pub(crate) fn construct(
        cx: &BrandedCallContext<'_>,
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
    pub(crate) fn new_subscription(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<Option<Ref<PushSubscription>>> {
        Ok(self.new_subscription)
    }

    // https://w3c.github.io/push-api/#dom-pushsubscriptionchangeevent-oldsubscription
    pub(crate) fn old_subscription(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<Option<Ref<PushSubscription>>> {
        Ok(self.old_subscription)
    }
}
