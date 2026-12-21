/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Zendia: MediaKeyStatusMap, https://w3c.github.io/encrypted-media/#mediakeystatusmap-interface

use core::cell::RefCell;
use core::ops::Deref;

use libjs_rust::api::{ArrayBuffer, ArrayBufferShared, Gc, Object, Realm, ThrowCompletionOr, Trace, Value, Vm};

use crate::bindings::conversions::{BufferSource, ToJs};
use crate::bindings::interface::{Ref, Wrappable, allocate, implementation_of};
use crate::bindings::iterable::{IterationKind, PairIterable};
use crate::bindings::world::{self, BrandedCallContext, StoredValue};
use crate::bindings::WebIdlResult;
use crate::encrypted_media_extensions::clear_key::KeyId;

// https://w3c.github.io/encrypted-media/#dom-mediakeystatus
// NB: The bindings convert it.
#[derive(Clone, Copy, PartialEq, Eq)]
#[allow(dead_code, reason = "Clear Key keys are usable or released")]
pub(crate) enum MediaKeyStatus {
    Usable,
    Expired,
    Released,
    OutputRestricted,
    OutputDownscaled,
    UsableInFuture,
    StatusPending,
    InternalError,
}

#[derive(Trace)]
pub(crate) struct MediaKeyStatusMap {
    realm: Gc<Realm>,
    #[gc(untraced)]
    statuses: RefCell<Vec<(Vec<u8>, MediaKeyStatus)>>,
}

impl Wrappable for MediaKeyStatusMap {
    fn relevant_realm(&self) -> Option<Gc<Realm>> {
        Some(self.realm)
    }
}

impl MediaKeyStatusMap {
    pub(crate) fn create(vm: &Vm, realm: Gc<Realm>) -> Ref<Self> {
        allocate(vm, |_| Self {
            realm,
            statuses: RefCell::new(Vec::new()),
        })
    }

    pub(crate) fn set_status(&self, key_id: KeyId, status: MediaKeyStatus) {
        self.set_status_bytes(key_id.to_vec(), status);
    }

    pub(crate) fn set_status_bytes(&self, key_id: Vec<u8>, status: MediaKeyStatus) {
        let mut statuses = self.statuses.borrow_mut();
        if let Some(entry) = statuses.iter_mut().find(|(existing, _)| *existing == key_id) {
            entry.1 = status;
        } else {
            statuses.push((key_id, status));
        }
    }

    pub(crate) fn clear(&self) {
        self.statuses.borrow_mut().clear();
    }

    fn status_of(&self, key_id: &BufferSource) -> Option<MediaKeyStatus> {
        // SAFETY: Copying the bytes neither runs script nor allocates a cell.
        let key_id = unsafe { key_id.with_bytes(<[u8]>::to_vec) };
        self.statuses
            .borrow()
            .iter()
            .find(|(existing, _)| existing.as_slice() == key_id.as_slice())
            .map(|(_, status)| *status)
    }

    // https://w3c.github.io/encrypted-media/#dom-mediakeystatusmap-size
    pub(crate) fn size(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<u32> {
        Ok(u32::try_from(self.statuses.borrow().len()).unwrap_or(u32::MAX))
    }

    // https://w3c.github.io/encrypted-media/#dom-mediakeystatusmap-has
    pub(crate) fn has(&self, _: &BrandedCallContext<'_>, key_id: BufferSource) -> WebIdlResult<bool> {
        Ok(self.status_of(&key_id).is_some())
    }

    // https://w3c.github.io/encrypted-media/#dom-mediakeystatusmap-get
    pub(crate) fn get<'w>(
        &self,
        cx: &mut BrandedCallContext<'w>,
        key_id: BufferSource,
    ) -> WebIdlResult<world::Value<'w>> {
        let value = match self.status_of(&key_id) {
            Some(status) => status.to_js(cx)?,
            None => Value::UNDEFINED,
        };
        Ok(StoredValue::from(value).load(cx))
    }
}

impl ToJs for MediaKeyStatus {
    fn to_js(self, cx: &BrandedCallContext<'_>) -> ThrowCompletionOr<Value> {
        let name = match self {
            Self::Usable => "usable",
            Self::Expired => "expired",
            Self::Released => "released",
            Self::OutputRestricted => "output-restricted",
            Self::OutputDownscaled => "output-downscaled",
            Self::UsableInFuture => "usable-in-future",
            Self::StatusPending => "status-pending",
            Self::InternalError => "internal-error",
        };
        ak::Utf16String::from_utf8(name).to_js(cx)
    }
}

// NB: The key ids an iteration gives, each a new ArrayBuffer.
impl ToJs for BufferSource {
    fn to_js(self, _: &BrandedCallContext<'_>) -> ThrowCompletionOr<Value> {
        Ok(match self {
            BufferSource::ArrayBuffer(buffer) => Value::from_object(buffer.upcast::<Object>()),
            BufferSource::DataView(view) => Value::from_object(view.upcast::<Object>()),
            BufferSource::TypedArray(typed_array) => Value::from_object(typed_array.upcast::<Object>()),
        })
    }
}

impl PairIterable for MediaKeyStatusMap {
    type Key = BufferSource;
    type Value = MediaKeyStatus;
    type Target = Ref<MediaKeyStatusMap>;

    fn iteration_target(_: &BrandedCallContext<'_>, wrapper: Gc<Object>, _: IterationKind) -> Self::Target {
        implementation_of(wrapper)
    }

    fn value_pairs_to_iterate_over(target: &Self::Target) -> impl Deref<Target = [(Self::Key, Self::Value)]> + '_ {
        target
            .statuses
            .borrow()
            .iter()
            .map(|(key_id, status)| {
                let buffer =
                    ArrayBuffer::create_from_bytes(Vm::of_this_thread(), target.realm, key_id, ArrayBufferShared::No);
                (BufferSource::ArrayBuffer(buffer), *status)
            })
            .collect::<Vec<_>>()
    }
}
