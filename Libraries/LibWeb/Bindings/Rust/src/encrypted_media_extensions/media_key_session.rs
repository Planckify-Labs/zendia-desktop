/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Zendia: MediaKeySession, https://w3c.github.io/encrypted-media/#mediakeysession-interface, for Clear Key and Widevine.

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
use crate::encrypted_media_extensions::media_key_system_access::MediaKeySessionType;
use crate::encrypted_media_extensions::media_keys::{MediaKeys, PendingCdmPromiseKind};
use crate::encrypted_media_extensions::widevine;

// https://w3c.github.io/encrypted-media/#dom-mediakeysessionclosedreason
#[derive(Clone, Copy, PartialEq, Eq)]
#[allow(dead_code, reason = "some closed reasons are reserved for hardware CDMs")]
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
    session_id_utf8: RefCell<String>,
    #[gc(untraced)]
    session_type: MediaKeySessionType,
    #[gc(untraced)]
    is_widevine: bool,
    #[gc(untraced)]
    uninitialized: Cell<bool>,
    #[gc(untraced)]
    closing_or_closed: Cell<bool>,
    #[gc(untraced)]
    expiration_ms: Cell<f64>,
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

fn random_session_id() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    thread_local! {
        static NEXT: Cell<u64> = const { Cell::new(1) };
    }
    let counter = NEXT.with(|next| {
        let value = next.get();
        next.set(value + 1);
        value
    });
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.subsec_nanos());
    format!("{:08x}{:08x}", nanos, counter)
}

fn cdm_message_type(code: u8) -> MediaKeyMessageType {
    match code {
        0 => MediaKeyMessageType::LicenseRequest,
        1 => MediaKeyMessageType::LicenseRenewal,
        2 => MediaKeyMessageType::LicenseRelease,
        3 => MediaKeyMessageType::IndividualizationRequest,
        _ => MediaKeyMessageType::LicenseRequest,
    }
}

fn cdm_key_status(code: u8) -> MediaKeyStatus {
    match code {
        0 => MediaKeyStatus::Usable,
        1 => MediaKeyStatus::InternalError,
        2 => MediaKeyStatus::Expired,
        3 => MediaKeyStatus::OutputRestricted,
        4 => MediaKeyStatus::OutputDownscaled,
        5 => MediaKeyStatus::StatusPending,
        6 => MediaKeyStatus::Released,
        7 => MediaKeyStatus::UsableInFuture,
        _ => MediaKeyStatus::InternalError,
    }
}

impl MediaKeySession {
    pub(crate) fn create(vm: &Vm, realm: Gc<Realm>, media_keys: Ref<MediaKeys>) -> Ref<Self> {
        Self::create_inner(vm, realm, media_keys, MediaKeySessionType::Temporary, false)
    }

    pub(crate) fn create_widevine(
        vm: &Vm,
        realm: Gc<Realm>,
        media_keys: Ref<MediaKeys>,
        session_type: MediaKeySessionType,
    ) -> Ref<Self> {
        Self::create_inner(vm, realm, media_keys, session_type, true)
    }

    fn create_inner(
        vm: &Vm,
        realm: Gc<Realm>,
        media_keys: Ref<MediaKeys>,
        session_type: MediaKeySessionType,
        is_widevine: bool,
    ) -> Ref<Self> {
        let closed = create_promise(vm, realm);
        let key_statuses = MediaKeyStatusMap::create(vm, realm);
        let object = allocate(vm, |_| Self {
            event_target: CppEventTarget::new(),
            realm,
            media_keys,
            session_id: RefCell::new(Utf16String::from_utf8("")),
            session_id_utf8: RefCell::new(String::new()),
            session_type,
            is_widevine,
            uninitialized: Cell::new(true),
            closing_or_closed: Cell::new(false),
            expiration_ms: Cell::new(f64::NAN),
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

    pub(crate) fn set_cdm_session_id(&self, session_id: &str) {
        *self.session_id_utf8.borrow_mut() = session_id.to_string();
        *self.session_id.borrow_mut() = Utf16String::from_utf8(session_id);
    }

    pub(crate) fn matches_session_id(&self, session_id: &str) -> bool {
        let current = self.session_id_utf8.borrow();
        !current.is_empty() && *current == session_id
    }

    pub(crate) fn session_id(&self, _: &mut CallContext) -> WebIdlResult<Utf16String> {
        Ok(self.session_id.borrow().clone())
    }

    pub(crate) fn expiration(&self, _: &mut CallContext) -> WebIdlResult<f64> {
        Ok(self.expiration_ms.get())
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

    pub(crate) fn load<'w>(
        &self,
        cx: &mut BrandedCallContext<'w>,
        session_id: Utf16String,
    ) -> WebIdlResult<world::Promise<'w>> {
        let promise = Self::load_steps(self.this(), cx, session_id);
        Ok(StoredPromise::from(promise).load(cx))
    }

    pub(crate) fn update<'w>(
        &self,
        cx: &mut BrandedCallContext<'w>,
        response: BufferSource,
    ) -> WebIdlResult<world::Promise<'w>> {
        let promise = Self::update_steps(self.this(), cx, response);
        Ok(StoredPromise::from(promise).load(cx))
    }

    pub(crate) fn close<'w>(&self, cx: &mut BrandedCallContext<'w>) -> WebIdlResult<world::Promise<'w>> {
        let promise = Self::close_steps(self.this(), cx);
        Ok(StoredPromise::from(promise).load(cx))
    }

    pub(crate) fn remove<'w>(&self, cx: &mut BrandedCallContext<'w>) -> WebIdlResult<world::Promise<'w>> {
        let promise = Self::remove_steps(self.this(), cx);
        Ok(StoredPromise::from(promise).load(cx))
    }

    fn rejected(&self, vm: &Vm, exception: Exception) -> WebIdlPromise {
        let promise = create_promise(vm, self.realm);
        reject_promise_with_exception(vm, promise, exception);
        promise
    }

    fn cdm_session_type_code(&self) -> u8 {
        match self.session_type {
            MediaKeySessionType::Temporary => 0,
            MediaKeySessionType::PersistentLicense => 1,
        }
    }

    // https://w3c.github.io/encrypted-media/#dom-mediakeysession-generaterequest
    pub(crate) fn generate_request_steps(
        this: Ref<Self>,
        cx: &CallContext,
        init_data_type: Utf16String,
        init_data: BufferSource,
    ) -> WebIdlPromise {
        let vm = cx.vm();
        if this.closing_or_closed.get() || !this.uninitialized.get() {
            return this.rejected(
                vm,
                Exception::Dom(
                    "InvalidStateError",
                    Utf16String::from_utf8("The session is in use or closed"),
                ),
            );
        }
        this.uninitialized.set(false);
        // SAFETY: Copying the bytes neither runs script nor allocates a cell.
        let init_data = unsafe { init_data.with_bytes(<[u8]>::to_vec) };
        let init_data_type = String::from_utf16_lossy(&init_data_type.to_utf16());
        if init_data_type.is_empty() || init_data.is_empty() {
            return this.rejected(vm, Exception::type_error("The initialization data is empty"));
        }

        let init_data_type_code = match init_data_type.as_str() {
            "cenc" => 0u8,
            "keyids" => 1u8,
            "webm" => 2u8,
            _ => {
                return this.rejected(
                    vm,
                    Exception::Dom(
                        "NotSupportedError",
                        Utf16String::from_utf8("The initialization data type is not supported"),
                    ),
                );
            }
        };

        if this.is_widevine {
            let Some(instance_id) = this.media_keys.cdm_instance_id() else {
                return this.rejected(
                    vm,
                    Exception::Dom("InvalidStateError", Utf16String::from_utf8("CDM is no longer active")),
                );
            };
            let page = this.media_keys.page_ptr();
            if page.is_null() {
                return this.rejected(
                    vm,
                    Exception::Dom("InvalidStateError", Utf16String::from_utf8("CDM has no page")),
                );
            }
            let promise = create_promise(vm, this.realm);
            let promise_id =
                this.media_keys
                    .register_cdm_promise(vm, promise, Some(this), PendingCdmPromiseKind::NewSession);
            // SAFETY: page is live and init_data is lent for the call.
            unsafe {
                widevine::web_page_zendia_cdm_create_session(
                    page,
                    instance_id,
                    promise_id,
                    this.cdm_session_type_code(),
                    init_data_type_code,
                    ak::Span::new(&init_data),
                );
            }
            return promise;
        }

        // Clear Key path
        let Some(key_ids) = clear_key::key_ids_of_initialization_data(&init_data_type, &init_data) else {
            return this.rejected(vm, Exception::type_error("The initialization data is not valid"));
        };
        let promise = create_promise(vm, this.realm);
        let message = clear_key::license_request(&key_ids);

        let sid = random_session_id();
        this.set_cdm_session_id(&sid);
        let realm = this.realm;
        let message = ArrayBuffer::create_from_bytes(vm, realm, &message, ArrayBufferShared::No);
        queue_a_global_task(
            vm,
            realm.global_object(),
            TaskSource::DOMManipulation,
            (this, promise, message),
            |vm, (this, promise, message)| {
                with_temporary_execution_context_and_callbacks(this.realm, || {
                    resolve_promise(vm, promise, Value::UNDEFINED);
                    let event = MediaKeyMessageEvent::create(
                        vm,
                        current_high_resolution_time(this.realm),
                        &Utf16String::from_utf8("message"),
                        &EventInit {
                            bubbles: false,
                            cancelable: false,
                            composed: false,
                        },
                        MediaKeyMessageType::LicenseRequest,
                        message,
                    );
                    let cpp_event = event.event().clone();
                    cpp_event.set_is_trusted(true);
                    this.event_target.dispatch_event(&cpp_event);
                });
            },
        );
        promise
    }

    // https://w3c.github.io/encrypted-media/#dom-mediakeysession-load
    pub(crate) fn load_steps(this: Ref<Self>, cx: &CallContext, session_id: Utf16String) -> WebIdlPromise {
        let vm = cx.vm();
        if !this.is_widevine || !matches!(this.session_type, MediaKeySessionType::PersistentLicense) {
            return this.rejected(
                vm,
                Exception::Dom(
                    "NotSupportedError",
                    Utf16String::from_utf8("Persistent sessions are not supported"),
                ),
            );
        }
        if this.closing_or_closed.get() || !this.uninitialized.get() {
            return this.rejected(
                vm,
                Exception::Dom(
                    "InvalidStateError",
                    Utf16String::from_utf8("The session is in use or closed"),
                ),
            );
        }
        let sid = String::from_utf16_lossy(&session_id.to_utf16());
        if sid.is_empty() {
            return this.rejected(vm, Exception::type_error("The sessionId is empty"));
        }
        this.uninitialized.set(false);
        let Some(instance_id) = this.media_keys.cdm_instance_id() else {
            return this.rejected(
                vm,
                Exception::Dom("InvalidStateError", Utf16String::from_utf8("CDM is no longer active")),
            );
        };
        let page = this.media_keys.page_ptr();
        if page.is_null() {
            return this.rejected(
                vm,
                Exception::Dom("InvalidStateError", Utf16String::from_utf8("CDM has no page")),
            );
        }
        let promise = create_promise(vm, this.realm);
        let promise_id =
            this.media_keys
                .register_cdm_promise(vm, promise, Some(this), PendingCdmPromiseKind::LoadSession);
        // SAFETY: page is live and sid bytes are lent for the call.
        unsafe {
            widevine::web_page_zendia_cdm_load_session(
                page,
                instance_id,
                promise_id,
                this.cdm_session_type_code(),
                ak::Span::new(sid.as_bytes()),
            );
        }
        promise
    }

    // https://w3c.github.io/encrypted-media/#dom-mediakeysession-update
    pub(crate) fn update_steps(this: Ref<Self>, cx: &CallContext, response: BufferSource) -> WebIdlPromise {
        let vm = cx.vm();
        if this.closing_or_closed.get() || this.uninitialized.get() {
            return this.rejected(
                vm,
                Exception::Dom(
                    "InvalidStateError",
                    Utf16String::from_utf8("The session has no request to update"),
                ),
            );
        }
        // SAFETY: Copying the bytes neither runs script nor allocates a cell.
        let response = unsafe { response.with_bytes(<[u8]>::to_vec) };
        if response.is_empty() {
            return this.rejected(vm, Exception::type_error("The response is empty"));
        }

        if this.is_widevine {
            let sid = this.session_id_utf8.borrow().clone();
            if sid.is_empty() {
                return this.rejected(
                    vm,
                    Exception::Dom(
                        "InvalidStateError",
                        Utf16String::from_utf8("The session is not initialized yet"),
                    ),
                );
            }
            let Some(instance_id) = this.media_keys.cdm_instance_id() else {
                return this.rejected(
                    vm,
                    Exception::Dom("InvalidStateError", Utf16String::from_utf8("CDM is no longer active")),
                );
            };
            let page = this.media_keys.page_ptr();
            if page.is_null() {
                return this.rejected(
                    vm,
                    Exception::Dom("InvalidStateError", Utf16String::from_utf8("CDM has no page")),
                );
            }
            let promise = create_promise(vm, this.realm);
            let promise_id = this
                .media_keys
                .register_cdm_promise(vm, promise, Some(this), PendingCdmPromiseKind::Void);
            // SAFETY: page is live and slices are lent for the call.
            unsafe {
                widevine::web_page_zendia_cdm_update_session(
                    page,
                    instance_id,
                    promise_id,
                    ak::Span::new(sid.as_bytes()),
                    ak::Span::new(&response),
                );
            }
            return promise;
        }

        // Clear Key path
        let Some(keys) = clear_key::keys_of_license(&response) else {
            return this.rejected(vm, Exception::type_error("The response is not a Clear Key license"));
        };

        for (key_id, key) in &keys {
            {
                let mut session_keys = this.keys.borrow_mut();
                session_keys.retain(|(existing, _)| existing != key_id);
                session_keys.push((*key_id, key.clone()));
            }
            this.media_keys.key_added(key_id, key);
            this.key_statuses.set_status(*key_id, MediaKeyStatus::Usable);
        }

        let promise = create_promise(vm, this.realm);
        queue_a_global_task(
            vm,
            this.realm.global_object(),
            TaskSource::DOMManipulation,
            (this, promise),
            |vm, (this, promise)| {
                with_temporary_execution_context_and_callbacks(this.realm, || {
                    let event = CppEvent::create(this.realm, "keystatuseschange", false, false, false);
                    event.set_is_trusted(true);
                    this.event_target.dispatch_event(&event);
                    resolve_promise(vm, promise, Value::UNDEFINED);
                });
            },
        );
        promise
    }

    pub(crate) fn on_cdm_message(&self, vm: &Vm, message_type: u8, message: &[u8]) {
        let this = self.this();
        let buffer = ArrayBuffer::create_from_bytes(vm, this.realm, message, ArrayBufferShared::No);
        let msg_type = cdm_message_type(message_type);
        with_temporary_execution_context_and_callbacks(this.realm, || {
            let event = MediaKeyMessageEvent::create(
                vm,
                current_high_resolution_time(this.realm),
                &Utf16String::from_utf8("message"),
                &EventInit {
                    bubbles: false,
                    cancelable: false,
                    composed: false,
                },
                msg_type,
                buffer,
            );
            let cpp_event = event.event().clone();
            cpp_event.set_is_trusted(true);
            this.event_target.dispatch_event(&cpp_event);
        });
    }

    pub(crate) fn on_cdm_keys_change(&self, _vm: &Vm, _has_additional_usable_key: bool, keys: &[(Vec<u8>, u8)]) {
        self.key_statuses.clear();
        for (key_id, status_code) in keys {
            self.key_statuses
                .set_status_bytes(key_id.clone(), cdm_key_status(*status_code));
        }
        with_temporary_execution_context_and_callbacks(self.realm, || {
            let event = CppEvent::create(self.realm, "keystatuseschange", false, false, false);
            event.set_is_trusted(true);
            self.event_target.dispatch_event(&event);
        });
    }

    pub(crate) fn on_cdm_expiration_change(&self, new_expiry_time: f64) {
        // CDM reports seconds since epoch (0 means no expiration -> NaN in EME spec).
        if new_expiry_time <= 0.0 || !new_expiry_time.is_finite() {
            self.expiration_ms.set(f64::NAN);
        } else {
            self.expiration_ms.set(new_expiry_time * 1000.0);
        }
    }

    pub(crate) fn on_cdm_closed(&self, vm: &Vm, reason: MediaKeySessionClosedReason) {
        with_temporary_execution_context_and_callbacks(self.realm, || {
            self.close_session(vm, reason);
        });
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
        resolve_promise(
            vm,
            self.closed,
            Utf16String::from_utf8(reason).to_js(&cx).unwrap_or(Value::UNDEFINED),
        );
    }

    // https://w3c.github.io/encrypted-media/#dom-mediakeysession-close
    pub(crate) fn close_steps(this: Ref<Self>, cx: &CallContext) -> WebIdlPromise {
        let vm = cx.vm();
        let promise = create_promise(vm, this.realm);
        if this.closing_or_closed.get() {
            resolve_promise(vm, promise, Value::UNDEFINED);
            return promise;
        }
        if this.uninitialized.get() {
            reject_promise_with_exception(
                vm,
                promise,
                Exception::Dom(
                    "InvalidStateError",
                    Utf16String::from_utf8("The session was never used"),
                ),
            );
            return promise;
        }
        if this.is_widevine {
            let sid = this.session_id_utf8.borrow().clone();
            if let Some(instance_id) = this.media_keys.cdm_instance_id() {
                let page = this.media_keys.page_ptr();
                if !page.is_null() && !sid.is_empty() {
                    let promise_id =
                        this.media_keys
                            .register_cdm_promise(vm, promise, Some(this), PendingCdmPromiseKind::Void);
                    // SAFETY: page is live and sid bytes are lent for the call.
                    unsafe {
                        widevine::web_page_zendia_cdm_close_session(
                            page,
                            instance_id,
                            promise_id,
                            ak::Span::new(sid.as_bytes()),
                        );
                    }
                    return promise;
                }
            }
        }
        this.close_session(vm, MediaKeySessionClosedReason::ClosedByApplication);
        resolve_promise(vm, promise, Value::UNDEFINED);
        promise
    }

    // https://w3c.github.io/encrypted-media/#dom-mediakeysession-remove
    pub(crate) fn remove_steps(this: Ref<Self>, cx: &CallContext) -> WebIdlPromise {
        let vm = cx.vm();
        if this.closing_or_closed.get() || this.uninitialized.get() {
            return this.rejected(
                vm,
                Exception::Dom(
                    "InvalidStateError",
                    Utf16String::from_utf8("The session has nothing to remove"),
                ),
            );
        }
        let promise = create_promise(vm, this.realm);
        if this.is_widevine {
            let sid = this.session_id_utf8.borrow().clone();
            if let Some(instance_id) = this.media_keys.cdm_instance_id() {
                let page = this.media_keys.page_ptr();
                if !page.is_null() && !sid.is_empty() {
                    let promise_id =
                        this.media_keys
                            .register_cdm_promise(vm, promise, Some(this), PendingCdmPromiseKind::Void);
                    // SAFETY: page is live and sid bytes are lent for the call.
                    unsafe {
                        widevine::web_page_zendia_cdm_remove_session(
                            page,
                            instance_id,
                            promise_id,
                            ak::Span::new(sid.as_bytes()),
                        );
                    }
                    return promise;
                }
            }
        }
        for (key_id, _) in this.keys.borrow_mut().drain(..) {
            this.media_keys.key_removed(&key_id);
            this.key_statuses.set_status(key_id, MediaKeyStatus::Released);
        }
        resolve_promise(vm, promise, Value::UNDEFINED);
        promise
    }
}
