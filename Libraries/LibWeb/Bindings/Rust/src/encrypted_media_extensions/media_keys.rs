/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Zendia: MediaKeys, https://w3c.github.io/encrypted-media/#mediakeys-interface, and the HTMLMediaElement members that
//! set them (https://w3c.github.io/encrypted-media/#htmlmediaelement-extensions).

use core::ffi::c_void;

use ak::Utf16String;
use libjs_rust::api::{Gc, GcRefCell, Realm, Trace, Vm};

use crate::bindings::conversions::BufferSource;
use crate::bindings::cpp_cell::CppCell;
use crate::bindings::dom_node::DomNode;
use crate::bindings::interface::{Ref, Wrappable, allocate, cell_if_abi, cell_into_abi};
use crate::bindings::promise::{WebIdlPromise, create_promise, reject_promise_with_exception, resolve_promise};
use crate::bindings::world::{self, BrandedCallContext, StoredPromise};
use crate::bindings::{CallContext, Exception, WebIdlResult};
use crate::encrypted_media_extensions::clear_key::KeyId;
use crate::encrypted_media_extensions::media_key_session::MediaKeySession;
use crate::encrypted_media_extensions::media_key_system_access::MediaKeySessionType;

unsafe extern "C" {
    fn web_html_media_element_zendia_media_keys(element: *mut c_void) -> *mut c_void;
    fn web_html_media_element_zendia_set_media_keys(element: *mut c_void, media_keys: *mut c_void);
    fn web_html_media_element_zendia_set_decryption_key(element: *mut c_void, key_id: ak::Span<'_, u8>, key: ak::Span<'_, u8>);
    fn web_html_media_element_zendia_remove_decryption_key(element: *mut c_void, key_id: ak::Span<'_, u8>);
    fn web_html_media_element_zendia_clear_decryption_keys(element: *mut c_void);
}

// https://w3c.github.io/encrypted-media/#mediakeys-interface
#[derive(Trace)]
pub(crate) struct MediaKeys {
    realm: Gc<Realm>,
    sessions: GcRefCell<Vec<Ref<MediaKeySession>>>,
    // The media elements whose mediaKeys these are (one, as a CDM instance serves one element).
    elements: GcRefCell<Vec<CppCell>>,
    // The object itself, which its sessions refer to.
    this: core::cell::Cell<Option<Ref<MediaKeys>>>,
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
            this: core::cell::Cell::new(None),
        });
        object.this.set(Some(object));
        object
    }

    // https://w3c.github.io/encrypted-media/#dom-mediakeys-createsession
    pub(crate) fn create_session(
        &self,
        cx: &mut CallContext,
        session_type: MediaKeySessionType,
    ) -> WebIdlResult<Ref<MediaKeySession>> {
        let this = self.this.get().expect("MediaKeys refer to themselves");
        // 1. If this object's supported session types value does not contain sessionType, throw a NotSupportedError.
        // NB: Clear Key's sessions here are temporary.
        if !matches!(session_type, MediaKeySessionType::Temporary) {
            return Err(Exception::Dom(
                "NotSupportedError",
                Utf16String::from_utf8("Only temporary sessions are supported"),
            ));
        }
        // 2. If sessionType is not supported by the content decryption module ... (it is).
        // 3. Let session be a new MediaKeySession object, and initialize it.
        let session = MediaKeySession::create(cx.vm(), this.realm, this);
        this.sessions.borrow_mut(cx.vm()).push(session);
        // 4. Return session.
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

    fn set_server_certificate_steps(&self, cx: &CallContext, server_certificate: BufferSource) -> WebIdlPromise {
        let promise = create_promise(cx.vm(), self.realm);
        // 1. If the Key System implementation represented by this object's cdm implementation value does not support
        //    server certificates, return a promise resolved with false.
        // 2. If serverCertificate is an empty array, return a promise rejected with a new TypeError.
        // SAFETY: Reading the length neither runs script nor allocates a cell.
        if unsafe { server_certificate.with_bytes(<[u8]>::len) } == 0 {
            reject_promise_with_exception(cx.vm(), promise, Exception::type_error("The server certificate is empty"));
            return promise;
        }
        resolve_promise(cx.vm(), promise, libjs_rust::api::Value::from_bool(false));
        promise
    }

    /// Every key of the sessions, for an element that these become the mediaKeys of.
    fn for_each_key(&self, mut callback: impl FnMut(&KeyId, &[u8])) {
        for session in self.sessions.borrow().iter() {
            session.for_each_key(&mut callback);
        }
    }

    /// A session learned a key: the elements decrypt with it.
    pub(crate) fn key_added(&self, key_id: &KeyId, key: &[u8]) {
        for element in self.elements.borrow().iter() {
            // SAFETY: The element is live, and the bytes are lent for the call.
            unsafe { web_html_media_element_zendia_set_decryption_key(element.as_ptr(), ak::Span::new(key_id), ak::Span::new(key)) };
        }
    }

    /// A session closed: its keys are gone.
    pub(crate) fn key_removed(&self, key_id: &KeyId) {
        for element in self.elements.borrow().iter() {
            // SAFETY: The element is live, and the bytes are lent for the call.
            unsafe { web_html_media_element_zendia_remove_decryption_key(element.as_ptr(), ak::Span::new(key_id)) };
        }
    }

    fn is_attached_to_other_than(&self, element: *mut c_void) -> bool {
        self.elements.borrow().iter().any(|attached| attached.as_ptr() != element)
    }

    fn attach(&self, vm: &Vm, element: *mut c_void) {
        // SAFETY: The element is live.
        self.elements.borrow_mut(vm).push(unsafe { CppCell::from_raw(element) });
        self.for_each_key(|key_id, key| {
            // SAFETY: The element is live, and the bytes are lent for the call.
            unsafe { web_html_media_element_zendia_set_decryption_key(element, ak::Span::new(key_id), ak::Span::new(key)) };
        });
    }

    fn detach(&self, vm: &Vm, element: *mut c_void) {
        self.elements.borrow_mut(vm).retain(|attached| attached.as_ptr() != element);
    }
}

// https://w3c.github.io/encrypted-media/#dom-htmlmediaelement-mediakeys
pub(crate) fn media_keys(this: &DomNode, _: &mut CallContext) -> WebIdlResult<Option<Ref<MediaKeys>>> {
    // SAFETY: The node is a live media element, and holds a MediaKeys cell or none.
    Ok(unsafe {
        let cell = web_html_media_element_zendia_media_keys(this.as_ptr());
        if cell.is_null() { None } else { cell_if_abi::<MediaKeys>(cell) }
    })
}

// https://w3c.github.io/encrypted-media/#dom-htmlmediaelement-setmediakeys
pub(crate) fn set_media_keys(this: &DomNode, cx: &mut CallContext, media_keys: Option<Ref<MediaKeys>>) -> WebIdlResult<WebIdlPromise> {
    let vm = cx.vm();
    let promise = create_promise(vm, cx.realm());
    let element = this.as_ptr();
    let current = self::media_keys(this, cx)?;

    // 1. If this object's attaching media keys value is true, return a promise rejected with an InvalidStateError.
    // 2. If mediaKeys and the mediaKeys attribute are the same object, return a resolved promise.
    if let (Some(new), Some(old)) = (media_keys, current)
        && new.as_ptr() == old.as_ptr()
    {
        resolve_promise(vm, promise, libjs_rust::api::Value::UNDEFINED);
        return Ok(promise);
    }

    // 5.1. If mediaKeys is not null, the CDM instance represented by mediaKeys is already in use by another media
    //      element, ... reject promise with a QuotaExceededError.
    if let Some(new) = media_keys
        && new.is_attached_to_other_than(element)
    {
        reject_promise_with_exception(
            vm,
            promise,
            Exception::Dom("QuotaExceededError", Utf16String::from_utf8("The MediaKeys are in use by another media element")),
        );
        return Ok(promise);
    }

    // 5.2. If the mediaKeys attribute is not null: dissociate its CDM instance from the media element.
    if let Some(old) = current {
        old.detach(vm, element);
        // SAFETY: The node is a live media element.
        unsafe { web_html_media_element_zendia_clear_decryption_keys(element) };
    }

    // 5.3. If mediaKeys is not null: associate the CDM instance represented by mediaKeys with the media element for
    //      decrypting media data. 5.4. Set the mediaKeys attribute to mediaKeys.
    // SAFETY: The node is a live media element.
    unsafe {
        web_html_media_element_zendia_set_media_keys(element, media_keys.map_or(core::ptr::null_mut(), cell_into_abi));
    }
    if let Some(new) = media_keys {
        new.attach(vm, element);
    }

    // 5.6. Resolve promise.
    resolve_promise(vm, promise, libjs_rust::api::Value::UNDEFINED);
    Ok(promise)
}
