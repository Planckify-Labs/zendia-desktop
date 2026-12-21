/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Zendia: MediaKeys, https://w3c.github.io/encrypted-media/#mediakeys-interface, and the HTMLMediaElement members that
//! set them (https://w3c.github.io/encrypted-media/#htmlmediaelement-extensions).

use core::cell::Cell;
use core::ffi::c_void;

use ak::Utf16String;
use libjs_rust::api::{Gc, GcRefCell, Realm, Trace, Value, Vm};

use crate::bindings::conversions::BufferSource;
use crate::bindings::cpp_cell::CppCell;
use crate::bindings::dom_node::DomNode;
use crate::bindings::interface::{
    Ref, Wrappable, allocate, cell_if_abi, cell_into_abi, with_temporary_execution_context_and_callbacks,
};
use crate::bindings::promise::{WebIdlPromise, create_promise, reject_promise_with_exception, resolve_promise};
use crate::bindings::world::{self, BrandedCallContext, StoredPromise};
use crate::bindings::{Exception, WebIdlResult};
use crate::encrypted_media_extensions::clear_key::KeyId;
use crate::encrypted_media_extensions::media_key_session::{MediaKeySession, MediaKeySessionClosedReason};
use crate::encrypted_media_extensions::media_key_system_access::MediaKeySessionType;
use crate::encrypted_media_extensions::widevine;

unsafe extern "C" {
    fn web_html_media_element_zendia_media_keys(element: *mut c_void) -> *mut c_void;
    fn web_html_media_element_zendia_set_media_keys(element: *mut c_void, media_keys: *mut c_void);
    fn web_html_media_element_zendia_set_decryption_key(
        element: *mut c_void,
        key_id: ak::Span<'_, u8>,
        key: ak::Span<'_, u8>,
    );
    fn web_html_media_element_zendia_remove_decryption_key(element: *mut c_void, key_id: ak::Span<'_, u8>);
    fn web_html_media_element_zendia_clear_decryption_keys(element: *mut c_void);
    fn web_html_media_element_zendia_set_cdm_instance(element: *mut c_void, cdm_instance_id: u64);
    fn web_html_media_element_zendia_cdm_keys_changed(element: *mut c_void);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PendingCdmPromiseKind {
    ServerCertificate,
    NewSession,
    LoadSession,
    Void,
}

#[derive(Trace)]
struct PendingCdmPromise {
    #[gc(untraced)]
    id: u32,
    promise: WebIdlPromise,
    session: Option<Ref<MediaKeySession>>,
    #[gc(untraced)]
    kind: PendingCdmPromiseKind,
}

fn cdm_exception(code: u8, message: &str) -> Exception {
    let msg = if message.is_empty() {
        "CDM operation failed"
    } else {
        message
    };
    match code {
        0 => Exception::type_error(msg),
        1 => Exception::Dom("NotSupportedError", Utf16String::from_utf8(msg)),
        2 => Exception::Dom("InvalidStateError", Utf16String::from_utf8(msg)),
        3 => Exception::Dom("QuotaExceededError", Utf16String::from_utf8(msg)),
        _ => Exception::Dom("OperationError", Utf16String::from_utf8(msg)),
    }
}

// https://w3c.github.io/encrypted-media/#mediakeys-interface
#[derive(Trace)]
pub(crate) struct MediaKeys {
    realm: Gc<Realm>,
    sessions: GcRefCell<Vec<Ref<MediaKeySession>>>,
    // The media elements whose mediaKeys these are (one, as a CDM instance serves one element).
    elements: GcRefCell<Vec<CppCell>>,
    // Pending CDM promises for Widevine operations.
    pending_promises: GcRefCell<Vec<PendingCdmPromise>>,
    // The object itself, which its sessions refer to.
    this: Cell<Option<Ref<MediaKeys>>>,
    #[gc(untraced)]
    cdm_instance_id: Cell<Option<u64>>,
    #[gc(untraced)]
    page_ptr: Cell<*mut c_void>,
    #[gc(untraced)]
    allow_persistent_license: bool,
    #[gc(untraced)]
    next_promise_id: Cell<u32>,
}

impl Wrappable for MediaKeys {
    fn relevant_realm(&self) -> Option<Gc<Realm>> {
        Some(self.realm)
    }
}

impl MediaKeys {
    pub(crate) fn create(vm: &Vm, realm: Gc<Realm>, key_system: Utf16String) -> Ref<Self> {
        let _ = key_system;
        let object = allocate(vm, |_| Self {
            realm,
            sessions: GcRefCell::new(Vec::new()),
            elements: GcRefCell::new(Vec::new()),
            pending_promises: GcRefCell::new(Vec::new()),
            this: Cell::new(None),
            cdm_instance_id: Cell::new(None),
            page_ptr: Cell::new(core::ptr::null_mut()),
            allow_persistent_license: false,
            next_promise_id: Cell::new(1),
        });
        object.this.set(Some(object));
        object
    }

    pub(crate) fn create_widevine(
        vm: &Vm,
        realm: Gc<Realm>,
        key_system: Utf16String,
        cdm_instance_id: u64,
        page_ptr: *mut c_void,
        allow_persistent_license: bool,
    ) -> Ref<Self> {
        let _ = key_system;
        let object = allocate(vm, |_| Self {
            realm,
            sessions: GcRefCell::new(Vec::new()),
            elements: GcRefCell::new(Vec::new()),
            pending_promises: GcRefCell::new(Vec::new()),
            this: Cell::new(None),
            cdm_instance_id: Cell::new(Some(cdm_instance_id)),
            page_ptr: Cell::new(page_ptr),
            allow_persistent_license,
            next_promise_id: Cell::new(1),
        });
        object.this.set(Some(object));
        object
    }

    pub(crate) fn cdm_instance_id(&self) -> Option<u64> {
        self.cdm_instance_id.get()
    }

    pub(crate) fn page_ptr(&self) -> *mut c_void {
        self.page_ptr.get()
    }

    pub(crate) fn register_cdm_promise(
        &self,
        vm: &Vm,
        promise: WebIdlPromise,
        session: Option<Ref<MediaKeySession>>,
        kind: PendingCdmPromiseKind,
    ) -> u32 {
        let id = self.next_promise_id.get();
        self.next_promise_id.set(id.wrapping_add(1).max(1));
        self.pending_promises.borrow_mut(vm).push(PendingCdmPromise {
            id,
            promise,
            session,
            kind,
        });
        id
    }

    fn take_pending_promise(&self, vm: &Vm, promise_id: u32) -> Option<PendingCdmPromise> {
        let mut pending = self.pending_promises.borrow_mut(vm);
        let pos = pending.iter().position(|entry| entry.id == promise_id)?;
        Some(pending.remove(pos))
    }

    // https://w3c.github.io/encrypted-media/#dom-mediakeys-createsession
    pub(crate) fn create_session(
        &self,
        cx: &BrandedCallContext<'_>,
        session_type: MediaKeySessionType,
    ) -> WebIdlResult<Ref<MediaKeySession>> {
        let this = self.this.get().expect("MediaKeys refer to themselves");
        if self.cdm_instance_id.get().is_some() {
            if matches!(session_type, MediaKeySessionType::PersistentLicense) && !self.allow_persistent_license {
                return Err(Exception::Dom(
                    "NotSupportedError",
                    Utf16String::from_utf8("Persistent license sessions were not negotiated"),
                ));
            }
            let session = MediaKeySession::create_widevine(cx.vm(), this.realm, this, session_type);
            this.sessions.borrow_mut(cx.vm()).push(session);
            return Ok(session);
        }
        // Clear Key's sessions are temporary.
        if !matches!(session_type, MediaKeySessionType::Temporary) {
            return Err(Exception::Dom(
                "NotSupportedError",
                Utf16String::from_utf8("Only temporary sessions are supported"),
            ));
        }
        let session = MediaKeySession::create(cx.vm(), this.realm, this);
        this.sessions.borrow_mut(cx.vm()).push(session);
        Ok(session)
    }

    // https://w3c.github.io/encrypted-media/#dom-mediakeys-setservercertificate
    pub(crate) fn set_server_certificate<'w>(
        &self,
        cx: &mut BrandedCallContext<'w>,
        server_certificate: BufferSource,
    ) -> WebIdlResult<world::Promise<'w>> {
        let promise = self.set_server_certificate_steps(cx, server_certificate);
        Ok(StoredPromise::from(promise).load(cx))
    }

    fn set_server_certificate_steps(&self, cx: &BrandedCallContext<'_>, server_certificate: BufferSource) -> WebIdlPromise {
        let promise = create_promise(cx.vm(), self.realm);
        // SAFETY: Copying bytes neither runs script nor allocates a cell.
        let bytes = unsafe { server_certificate.with_bytes(<[u8]>::to_vec) };
        if bytes.is_empty() {
            reject_promise_with_exception(
                cx.vm(),
                promise,
                Exception::type_error("The server certificate is empty"),
            );
            return promise;
        }
        if let Some(instance_id) = self.cdm_instance_id.get() {
            let page = self.page_ptr.get();
            if page.is_null() {
                reject_promise_with_exception(
                    cx.vm(),
                    promise,
                    Exception::Dom(
                        "InvalidStateError",
                        Utf16String::from_utf8("CDM is no longer attached to a page"),
                    ),
                );
                return promise;
            }
            let promise_id =
                self.register_cdm_promise(cx.vm(), promise, None, PendingCdmPromiseKind::ServerCertificate);
            // SAFETY: page is the live Page* for this document and bytes are lent for the call.
            unsafe {
                widevine::web_page_zendia_cdm_set_server_certificate(
                    page,
                    instance_id,
                    promise_id,
                    ak::Span::new(&bytes),
                );
            }
            return promise;
        }
        // Clear Key does not support server certificates: resolve with false.
        resolve_promise(cx.vm(), promise, Value::from_bool(false));
        promise
    }

    /// Every key of the sessions, for an element that these become the mediaKeys of.
    fn for_each_key(&self, mut callback: impl FnMut(&KeyId, &[u8])) {
        for session in self.sessions.borrow().iter() {
            session.for_each_key(&mut callback);
        }
    }

    /// A Clear Key session learned a key: the elements decrypt with it.
    pub(crate) fn key_added(&self, key_id: &KeyId, key: &[u8]) {
        for element in self.elements.borrow().iter() {
            // SAFETY: The element is live, and the bytes are lent for the call.
            unsafe {
                web_html_media_element_zendia_set_decryption_key(
                    element.as_ptr(),
                    ak::Span::new(key_id),
                    ak::Span::new(key),
                )
            };
        }
    }

    /// A Clear Key session closed: its keys are gone.
    pub(crate) fn key_removed(&self, key_id: &KeyId) {
        for element in self.elements.borrow().iter() {
            // SAFETY: The element is live, and the bytes are lent for the call.
            unsafe { web_html_media_element_zendia_remove_decryption_key(element.as_ptr(), ak::Span::new(key_id)) };
        }
    }

    /// A Widevine session learned newly usable keys: wake any playback waiting in DecryptingDemuxer.
    pub(crate) fn notify_cdm_keys_changed(&self) {
        for element in self.elements.borrow().iter() {
            // SAFETY: The element is live.
            unsafe { web_html_media_element_zendia_cdm_keys_changed(element.as_ptr()) };
        }
    }

    fn find_session_by_id(&self, session_id: &str) -> Option<Ref<MediaKeySession>> {
        self.sessions
            .borrow()
            .iter()
            .copied()
            .find(|s| s.matches_session_id(session_id))
    }

    pub(crate) fn on_cdm_promise_resolved(&self, vm: &Vm, promise_id: u32) {
        let Some(entry) = self.take_pending_promise(vm, promise_id) else {
            return;
        };
        with_temporary_execution_context_and_callbacks(self.realm, || match entry.kind {
            PendingCdmPromiseKind::ServerCertificate => {
                resolve_promise(vm, entry.promise, Value::from_bool(true));
            }
            PendingCdmPromiseKind::Void | PendingCdmPromiseKind::NewSession | PendingCdmPromiseKind::LoadSession => {
                resolve_promise(vm, entry.promise, Value::UNDEFINED);
            }
        });
    }

    pub(crate) fn on_cdm_promise_resolved_new_session(&self, vm: &Vm, promise_id: u32, session_id: String) {
        let Some(entry) = self.take_pending_promise(vm, promise_id) else {
            return;
        };
        with_temporary_execution_context_and_callbacks(self.realm, || match entry.kind {
            PendingCdmPromiseKind::LoadSession => {
                if session_id.is_empty() {
                    resolve_promise(vm, entry.promise, Value::from_bool(false));
                } else {
                    if let Some(session) = entry.session {
                        session.set_cdm_session_id(&session_id);
                    }
                    resolve_promise(vm, entry.promise, Value::from_bool(true));
                }
            }
            _ => {
                if let Some(session) = entry.session {
                    session.set_cdm_session_id(&session_id);
                }
                resolve_promise(vm, entry.promise, Value::UNDEFINED);
            }
        });
    }

    pub(crate) fn on_cdm_promise_rejected(
        &self,
        vm: &Vm,
        promise_id: u32,
        exception: u8,
        _system_code: u32,
        error_message: String,
    ) {
        let Some(entry) = self.take_pending_promise(vm, promise_id) else {
            return;
        };
        with_temporary_execution_context_and_callbacks(self.realm, || {
            if entry.kind == PendingCdmPromiseKind::ServerCertificate && exception == 1 {
                // Per EME spec, CDM NotSupportedError on setServerCertificate resolves with false.
                resolve_promise(vm, entry.promise, Value::from_bool(false));
                return;
            }
            reject_promise_with_exception(vm, entry.promise, cdm_exception(exception, &error_message));
        });
    }

    pub(crate) fn on_cdm_session_message(&self, vm: &Vm, session_id: &str, message_type: u8, message: &[u8]) {
        if let Some(session) = self.find_session_by_id(session_id) {
            session.on_cdm_message(vm, message_type, message);
        }
    }

    pub(crate) fn on_cdm_session_keys_change(
        &self,
        vm: &Vm,
        session_id: &str,
        has_additional_usable_key: bool,
        keys: &[(Vec<u8>, u8)],
    ) {
        if let Some(session) = self.find_session_by_id(session_id) {
            session.on_cdm_keys_change(vm, has_additional_usable_key, keys);
        }
        if has_additional_usable_key {
            self.notify_cdm_keys_changed();
        }
    }

    pub(crate) fn on_cdm_expiration_change(&self, session_id: &str, new_expiry_time: f64) {
        if let Some(session) = self.find_session_by_id(session_id) {
            session.on_cdm_expiration_change(new_expiry_time);
        }
    }

    pub(crate) fn on_cdm_session_closed(&self, vm: &Vm, session_id: &str) {
        if let Some(session) = self.find_session_by_id(session_id) {
            session.on_cdm_closed(vm, MediaKeySessionClosedReason::ClosedByApplication);
        }
    }

    pub(crate) fn on_cdm_crashed(&self, vm: &Vm) {
        self.cdm_instance_id.set(None);
        for element in self.elements.borrow().iter() {
            // SAFETY: The element is live.
            unsafe { web_html_media_element_zendia_set_cdm_instance(element.as_ptr(), 0) };
        }
        let pending: Vec<PendingCdmPromise> = self.pending_promises.borrow_mut(vm).drain(..).collect();
        let sessions: Vec<Ref<MediaKeySession>> = self.sessions.borrow().clone();
        with_temporary_execution_context_and_callbacks(self.realm, || {
            for entry in pending {
                reject_promise_with_exception(
                    vm,
                    entry.promise,
                    Exception::Dom(
                        "InvalidStateError",
                        Utf16String::from_utf8("The Widevine CDM process crashed"),
                    ),
                );
            }
            for session in sessions {
                session.on_cdm_closed(vm, MediaKeySessionClosedReason::InternalError);
            }
        });
    }

    fn is_attached_to_other_than(&self, element: *mut c_void) -> bool {
        self.elements
            .borrow()
            .iter()
            .any(|attached| attached.as_ptr() != element)
    }

    fn attach(&self, vm: &Vm, element: *mut c_void) {
        // SAFETY: The element is live.
        self.elements.borrow_mut(vm).push(unsafe { CppCell::from_raw(element) });
        if let Some(instance_id) = self.cdm_instance_id.get() {
            // SAFETY: The element is live.
            unsafe { web_html_media_element_zendia_set_cdm_instance(element, instance_id) };
        } else {
            self.for_each_key(|key_id, key| {
                // SAFETY: The element is live, and the bytes are lent for the call.
                unsafe {
                    web_html_media_element_zendia_set_decryption_key(element, ak::Span::new(key_id), ak::Span::new(key))
                };
            });
        }
    }

    fn detach(&self, vm: &Vm, element: *mut c_void) {
        self.elements
            .borrow_mut(vm)
            .retain(|attached| attached.as_ptr() != element);
        if self.cdm_instance_id.get().is_some() {
            // SAFETY: The element is live.
            unsafe { web_html_media_element_zendia_set_cdm_instance(element, 0) };
        }
    }
}

// https://w3c.github.io/encrypted-media/#dom-htmlmediaelement-mediakeys
pub(crate) fn media_keys(this: &DomNode, _: &BrandedCallContext<'_>) -> WebIdlResult<Option<Ref<MediaKeys>>> {
    // SAFETY: The node is a live media element, and holds a MediaKeys cell or none.
    Ok(unsafe {
        let cell = web_html_media_element_zendia_media_keys(this.as_ptr());
        if cell.is_null() {
            None
        } else {
            cell_if_abi::<MediaKeys>(cell)
        }
    })
}

// https://w3c.github.io/encrypted-media/#dom-htmlmediaelement-setmediakeys
pub(crate) fn set_media_keys<'w>(
    this: &DomNode,
    cx: &mut BrandedCallContext<'w>,
    media_keys: Option<Ref<MediaKeys>>,
) -> WebIdlResult<world::Promise<'w>> {
    let vm = cx.vm();
    let promise = create_promise(vm, cx.realm());
    let element = this.as_ptr();
    let current = self::media_keys(this, cx)?;

    // 2. If mediaKeys and the mediaKeys attribute are the same object, return a resolved promise.
    if let (Some(new), Some(old)) = (media_keys, current)
        && new.as_ptr() == old.as_ptr()
    {
        resolve_promise(vm, promise, Value::UNDEFINED);
        return Ok(StoredPromise::from(promise).load(cx));
    }

    // 5.1. If mediaKeys is already in use by another media element, reject with QuotaExceededError.
    if let Some(new) = media_keys
        && new.is_attached_to_other_than(element)
    {
        reject_promise_with_exception(
            vm,
            promise,
            Exception::Dom(
                "QuotaExceededError",
                Utf16String::from_utf8("The MediaKeys are in use by another media element"),
            ),
        );
        return Ok(StoredPromise::from(promise).load(cx));
    }

    // 5.2. Dissociate previous MediaKeys.
    if let Some(old) = current {
        old.detach(vm, element);
        // SAFETY: The node is a live media element.
        unsafe { web_html_media_element_zendia_clear_decryption_keys(element) };
    }

    // 5.3-5.4. Associate new MediaKeys.
    // SAFETY: The node is a live media element.
    unsafe {
        web_html_media_element_zendia_set_media_keys(element, media_keys.map_or(core::ptr::null_mut(), cell_into_abi));
    }
    if let Some(new) = media_keys {
        new.attach(vm, element);
    }

    resolve_promise(vm, promise, Value::UNDEFINED);
    Ok(StoredPromise::from(promise).load(cx))
}
