/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Zendia: MediaKeySession, https://w3c.github.io/encrypted-media/#mediakeysession-interface, of the Clear Key CDM.

use core::cell::{Cell, RefCell};
use core::ffi::c_void;
use core::ptr::NonNull;

use ak::Utf16String;
use libjs_rust::api::{ArrayBuffer, ArrayBufferShared, Gc, Realm, Trace, Value, Vm};

use crate::bindings::conversions::{BufferSource, ToJs};
use crate::bindings::event_target::{CppEvent, CppEventTarget, GetTheParent, current_high_resolution_time};
use crate::bindings::interface::{Ref, Wrappable, allocate, with_temporary_execution_context_and_callbacks};
use crate::bindings::promise::{
    TaskSource, WebIdlPromise, create_promise, queue_a_global_task, reject_promise_with_exception, resolve_promise,
};
use crate::bindings::world::{self, BrandedCallContext, StoredPromise};
use crate::bindings::{CallContext, Exception, WebIdlResult};
use crate::dom::event::EventInit;
use crate::encrypted_media_extensions::clear_key::{self, KeyId};
use crate::encrypted_media_extensions::media_key_message_event::{MediaKeyMessageEvent, MediaKeyMessageType};
use crate::encrypted_media_extensions::media_key_status_map::{MediaKeyStatus, MediaKeyStatusMap};
use crate::encrypted_media_extensions::media_keys::MediaKeys;

// https://w3c.github.io/encrypted-media/#dom-mediakeysessionclosedreason
#[derive(Clone, Copy, PartialEq, Eq)]
#[allow(dead_code, reason = "a Clear Key session closes when the application closes it")]
pub(crate) enum MediaKeySessionClosedReason {
    InternalError,
    ClosedByApplication,
    ReleaseAcknowledged,
    HardwareContextReset,
    ResourceEvicted,
}

#[derive(Trace)]
pub(crate) struct MediaKeySession {
    event_target: CppEventTarget,
    realm: Gc<Realm>,
    media_keys: Ref<MediaKeys>,
    #[gc(untraced)]
    session_id: RefCell<Utf16String>,
    #[gc(untraced)]
    uninitialized: Cell<bool>,
    #[gc(untraced)]
    closing_or_closed: Cell<bool>,
    closed: WebIdlPromise,
    key_statuses: Ref<MediaKeyStatusMap>,
    #[gc(untraced)]
    keys: RefCell<Vec<(KeyId, Vec<u8>)>>,
    // The object itself, for the tasks its methods queue.
    this: Cell<Option<Ref<MediaKeySession>>>,
}

impl Wrappable for MediaKeySession {
    fn relevant_realm(&self) -> Option<Gc<Realm>> {
        Some(self.realm)
    }

    fn cpp_parent(&self) -> Option<NonNull<c_void>> {
        self.event_target.as_cpp_parent()
    }
}

impl GetTheParent for MediaKeySession {
    fn get_the_parent(&self) -> Option<CppEventTarget> {
        None
    }
}

fn random_session_id() -> Utf16String {
    use std::time::{SystemTime, UNIX_EPOCH};
    thread_local! {
        static NEXT: Cell<u64> = const { Cell::new(1) };
    }
    let counter = NEXT.with(|next| {
        let value = next.get();
        next.set(value + 1);
        value
    });
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.subsec_nanos());
    Utf16String::from_utf8(&format!("{:08x}{:08x}", nanos, counter))
}

impl MediaKeySession {
    pub(crate) fn create(vm: &Vm, realm: Gc<Realm>, media_keys: Ref<MediaKeys>) -> Ref<Self> {
        let closed = create_promise(vm, realm);
        let key_statuses = MediaKeyStatusMap::create(vm, realm);
        let object = allocate(vm, |_| Self {
            event_target: CppEventTarget::new(),
            realm,
            media_keys,
            session_id: RefCell::new(Utf16String::from_utf8("")),
            uninitialized: Cell::new(true),
            closing_or_closed: Cell::new(false),
            closed,
            key_statuses,
            keys: RefCell::new(Vec::new()),
            this: Cell::new(None),
        });
        object.this.set(Some(object));
        object.event_target.set_owner(object);
        object
    }

    pub(crate) fn for_each_key(&self, callback: &mut impl FnMut(&KeyId, &[u8])) {
        for (key_id, key) in self.keys.borrow().iter() {
            callback(key_id, key);
        }
    }

    pub(crate) fn session_id(&self, _: &mut CallContext) -> WebIdlResult<Utf16String> {
        Ok(self.session_id.borrow().clone())
    }

    pub(crate) fn expiration(&self, _: &mut CallContext) -> WebIdlResult<f64> {
        // Clear Key licenses don't expire.
        Ok(f64::NAN)
    }

    pub(crate) fn key_statuses(&self, _: &mut CallContext) -> WebIdlResult<Ref<MediaKeyStatusMap>> {
        Ok(self.key_statuses)
    }

    fn this(&self) -> Ref<Self> {
        self.this.get().expect("a session refers to itself")
    }

    // https://w3c.github.io/encrypted-media/#dom-mediakeysession-closed
    pub(crate) fn closed<'w>(&self, cx: &mut BrandedCallContext<'w>) -> WebIdlResult<world::Promise<'w>> {
        Ok(StoredPromise::from(self.closed).load(cx))
    }

    pub(crate) fn generate_request<'w>(
        &self,
        cx: &mut BrandedCallContext<'w>,
        init_data_type: Utf16String,
        init_data: BufferSource,
    ) -> WebIdlResult<world::Promise<'w>> {
        let promise = Self::generate_request_steps(self.this(), cx, init_data_type, init_data);
        Ok(StoredPromise::from(promise).load(cx))
    }

    pub(crate) fn load<'w>(&self, cx: &mut BrandedCallContext<'w>, _session_id: Utf16String) -> WebIdlResult<world::Promise<'w>> {
        let promise = self.load_steps(cx);
        Ok(StoredPromise::from(promise).load(cx))
    }

    pub(crate) fn update<'w>(&self, cx: &mut BrandedCallContext<'w>, response: BufferSource) -> WebIdlResult<world::Promise<'w>> {
        let promise = Self::update_steps(self.this(), cx, response);
        Ok(StoredPromise::from(promise).load(cx))
    }

    pub(crate) fn close<'w>(&self, cx: &mut BrandedCallContext<'w>) -> WebIdlResult<world::Promise<'w>> {
        let promise = self.close_steps(cx);
        Ok(StoredPromise::from(promise).load(cx))
    }

    pub(crate) fn remove<'w>(&self, cx: &mut BrandedCallContext<'w>) -> WebIdlResult<world::Promise<'w>> {
        let promise = self.remove_steps(cx);
        Ok(StoredPromise::from(promise).load(cx))
    }

    fn rejected(&self, vm: &Vm, exception: Exception) -> WebIdlPromise {
        let promise = create_promise(vm, self.realm);
        reject_promise_with_exception(vm, promise, exception);
        promise
    }

    // https://w3c.github.io/encrypted-media/#dom-mediakeysession-generaterequest
    pub(crate) fn generate_request_steps(
        this: Ref<Self>,
        cx: &CallContext,
        init_data_type: Utf16String,
        init_data: BufferSource,
    ) -> WebIdlPromise {
        let vm = cx.vm();
        // 1. If this object's closing or closed value is true, return a promise rejected with an InvalidStateError.
        // 2. If this object's uninitialized value is false, return a promise rejected with an InvalidStateError.
        if this.closing_or_closed.get() || !this.uninitialized.get() {
            return this.rejected(vm, Exception::Dom("InvalidStateError", Utf16String::from_utf8("The session is in use or closed")));
        }
        // 3. Let this object's uninitialized value be false.
        this.uninitialized.set(false);
        // 4. If initDataType is the empty string, return a promise rejected with a newly created TypeError.
        // 5. If initData is an empty array, return a promise rejected with a newly created TypeError.
        // SAFETY: Copying the bytes neither runs script nor allocates a cell.
        let init_data = unsafe { init_data.with_bytes(<[u8]>::to_vec) };
        let init_data_type = String::from_utf16_lossy(&init_data_type.to_utf16());
        if init_data_type.is_empty() || init_data.is_empty() {
            return this.rejected(vm, Exception::type_error("The initialization data is empty"));
        }
        // 6. If the Key System implementation does not support initDataType, return a promise rejected with a
        //    NotSupportedError.
        if !matches!(init_data_type.as_str(), "keyids" | "cenc" | "webm") {
            return this.rejected(
                vm,
                Exception::Dom("NotSupportedError", Utf16String::from_utf8("The initialization data type is not supported")),
            );
        }
        // 10. Run the following steps in parallel: 1-2. If the init data is not valid for initDataType, reject
        //     promise with a newly created TypeError. 3-9. Let sanitized init data be the validated init data; the CDM
        //     processes it and produces a license request.
        let Some(key_ids) = clear_key::key_ids_of_initialization_data(&init_data_type, &init_data) else {
            return this.rejected(vm, Exception::type_error("The initialization data is not valid"));
        };
        let promise = create_promise(vm, this.realm);
        let message = clear_key::license_request(&key_ids);

        // 10.10. Queue a task to run the following steps: set the session id, run the Queue a "message" Event
        //        algorithm with "license-request" and the message, and resolve promise.
        *this.session_id.borrow_mut() = random_session_id();
        let realm = this.realm;
        let message = ArrayBuffer::create_from_bytes(vm, realm, &message, ArrayBufferShared::No);
        queue_a_global_task(vm, realm.global_object(), TaskSource::DOMManipulation, (this, promise, message), |vm, (this, promise, message)| {
            with_temporary_execution_context_and_callbacks(this.realm, || {
                resolve_promise(vm, promise, Value::UNDEFINED);
                let event = MediaKeyMessageEvent::create(
                    vm,
                    current_high_resolution_time(this.realm),
                    &Utf16String::from_utf8("message"),
                    &EventInit { bubbles: false, cancelable: false, composed: false },
                    MediaKeyMessageType::LicenseRequest,
                    message,
                );
                let cpp_event = event.event().clone();
                cpp_event.set_is_trusted(true);
                this.event_target.dispatch_event(&cpp_event);
            });
        });
        promise
    }

    // https://w3c.github.io/encrypted-media/#dom-mediakeysession-load
    pub(crate) fn load_steps(&self, cx: &CallContext) -> WebIdlPromise {
        // Clear Key keeps no persistent sessions to load.
        self.rejected(cx.vm(), Exception::Dom("NotSupportedError", Utf16String::from_utf8("Persistent sessions are not supported")))
    }

    // https://w3c.github.io/encrypted-media/#dom-mediakeysession-update
    pub(crate) fn update_steps(this: Ref<Self>, cx: &CallContext, response: BufferSource) -> WebIdlPromise {
        let vm = cx.vm();
        // 1. If this object's closing or closed value is true, return a promise rejected with an InvalidStateError.
        // 2. If this object's callable value is false, return a promise rejected with an InvalidStateError.
        if this.closing_or_closed.get() || this.uninitialized.get() {
            return this.rejected(vm, Exception::Dom("InvalidStateError", Utf16String::from_utf8("The session has no request to update")));
        }
        // 3. If response is an empty array, return a promise rejected with a newly created TypeError.
        // SAFETY: Copying the bytes neither runs script nor allocates a cell.
        let response = unsafe { response.with_bytes(<[u8]>::to_vec) };
        // 6.1. If the format of sanitized response is invalid in any way, reject promise with a newly created TypeError.
        let Some(keys) = (!response.is_empty()).then(|| clear_key::keys_of_license(&response)).flatten() else {
            return this.rejected(vm, Exception::type_error("The response is not a Clear Key license"));
        };

        // 6.2-6.7. Process the response: each key is the session's, and the media elements decrypt with it.
        for (key_id, key) in &keys {
            {
                let mut session_keys = this.keys.borrow_mut();
                session_keys.retain(|(existing, _)| existing != key_id);
                session_keys.push((*key_id, key.clone()));
            }
            this.media_keys.key_added(key_id, key);
            this.key_statuses.set_status(*key_id, MediaKeyStatus::Usable);
        }

        // 6.8. Queue a task to run the Update Key Statuses algorithm (fires keystatuseschange) and resolve promise.
        let promise = create_promise(vm, this.realm);
        queue_a_global_task(vm, this.realm.global_object(), TaskSource::DOMManipulation, (this, promise), |vm, (this, promise)| {
            with_temporary_execution_context_and_callbacks(this.realm, || {
                let event = CppEvent::create(this.realm, "keystatuseschange", false, false, false);
                event.set_is_trusted(true);
                this.event_target.dispatch_event(&event);
                resolve_promise(vm, promise, Value::UNDEFINED);
            });
        });
        promise
    }

    fn close_session(&self, vm: &Vm, reason: MediaKeySessionClosedReason) {
        if self.closing_or_closed.replace(true) {
            return;
        }
        for (key_id, _) in self.keys.borrow_mut().drain(..) {
            self.media_keys.key_removed(&key_id);
        }
        self.key_statuses.clear();
        let cx = CallContext::new(vm, self.realm);
        let reason = match reason {
            MediaKeySessionClosedReason::InternalError => "internal-error",
            MediaKeySessionClosedReason::ClosedByApplication => "closed-by-application",
            MediaKeySessionClosedReason::ReleaseAcknowledged => "release-acknowledged",
            MediaKeySessionClosedReason::HardwareContextReset => "hardware-context-reset",
            MediaKeySessionClosedReason::ResourceEvicted => "resource-evicted",
        };
        resolve_promise(vm, self.closed, Utf16String::from_utf8(reason).to_js(&cx).unwrap_or(Value::UNDEFINED));
    }

    // https://w3c.github.io/encrypted-media/#dom-mediakeysession-close
    pub(crate) fn close_steps(&self, cx: &CallContext) -> WebIdlPromise {
        let vm = cx.vm();
        let promise = create_promise(vm, self.realm);
        // 2. If this object's closing or closed value is true, return a resolved promise.
        // 3. If this object's callable value is false, return a promise rejected with an InvalidStateError.
        if !self.closing_or_closed.get() && self.uninitialized.get() {
            reject_promise_with_exception(vm, promise, Exception::Dom("InvalidStateError", Utf16String::from_utf8("The session was never used")));
            return promise;
        }
        // 5-7. Use the CDM to close the key session, run the Session Closed algorithm, and resolve promise.
        self.close_session(vm, MediaKeySessionClosedReason::ClosedByApplication);
        resolve_promise(vm, promise, Value::UNDEFINED);
        promise
    }

    // https://w3c.github.io/encrypted-media/#dom-mediakeysession-remove
    pub(crate) fn remove_steps(&self, cx: &CallContext) -> WebIdlPromise {
        let vm = cx.vm();
        // 1. If this object's closing or closed value is true, return a promise rejected with an InvalidStateError.
        // 2. If this object's callable value is false, return a promise rejected with an InvalidStateError.
        if self.closing_or_closed.get() || self.uninitialized.get() {
            return self.rejected(vm, Exception::Dom("InvalidStateError", Utf16String::from_utf8("The session has nothing to remove")));
        }
        // 4.2. For a temporary session, the keys are released.
        let promise = create_promise(vm, self.realm);
        for (key_id, _) in self.keys.borrow_mut().drain(..) {
            self.media_keys.key_removed(&key_id);
            self.key_statuses.set_status(key_id, MediaKeyStatus::Released);
        }
        resolve_promise(vm, promise, Value::UNDEFINED);
        promise
    }
}
