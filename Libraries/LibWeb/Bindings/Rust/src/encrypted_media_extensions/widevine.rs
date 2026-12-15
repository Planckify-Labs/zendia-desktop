/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Zendia: Widevine key system (`com.widevine.alpha`) and its FFI bridge to Hub's sandboxed `ladybird-cdm` process.

use core::cell::{Cell, RefCell};
use core::ffi::c_void;
use std::collections::HashMap;

use ak::Utf16String;
use libjs_rust::api::{CellRoot, EmbedderCell, Gc, PromiseCapability, Realm, Vm};
use liburl_rust::origin::Origin;

use super::algorithms::get_supported_configuration_with_restrictions;
use super::encrypted_media_extensions::MediaKeyRestrictions;
use super::key_system::KeySystem;
use super::media_key_system_access::{
    MediaKeySessionType, MediaKeySystemAccess, MediaKeySystemConfiguration, MediaKeysRequirement,
};
use super::media_keys::MediaKeys;
use crate::bindings::Exception;
use crate::bindings::cpp_cell::CppCell;
use crate::bindings::interface::{Ref, Wrapped, with_temporary_execution_context_and_callbacks, wrap};
use crate::bindings::promise::{WebIdlPromise, reject_promise_with_exception, resolve_promise};

pub(crate) const WIDEVINE_KEY_SYSTEM: &str = "com.widevine.alpha";

unsafe extern "C" {
    fn web_document_zendia_ask_embedder(
        document: *mut c_void,
        kind: ak::Span<'_, u8>,
        details_json: ak::Span<'_, u8>,
        callback_id: u64,
    );
    pub(crate) fn web_document_zendia_page(document: *mut c_void) -> *mut c_void;
    fn web_document_zendia_cdm_create(
        document: *mut c_void,
        request_id: u64,
        key_system: ak::Span<'_, u8>,
        allow_distinctive_identifier: bool,
        allow_persistent_state: bool,
    );
    #[allow(dead_code)]
    pub(crate) fn web_page_zendia_cdm_destroy(page: *mut c_void, instance_id: u64);
    pub(crate) fn web_page_zendia_cdm_set_server_certificate(
        page: *mut c_void,
        instance_id: u64,
        promise_id: u32,
        certificate: ak::Span<'_, u8>,
    );
    pub(crate) fn web_page_zendia_cdm_create_session(
        page: *mut c_void,
        instance_id: u64,
        promise_id: u32,
        session_type: u8,
        init_data_type: u8,
        init_data: ak::Span<'_, u8>,
    );
    pub(crate) fn web_page_zendia_cdm_load_session(
        page: *mut c_void,
        instance_id: u64,
        promise_id: u32,
        session_type: u8,
        session_id: ak::Span<'_, u8>,
    );
    pub(crate) fn web_page_zendia_cdm_update_session(
        page: *mut c_void,
        instance_id: u64,
        promise_id: u32,
        session_id: ak::Span<'_, u8>,
        response: ak::Span<'_, u8>,
    );
    pub(crate) fn web_page_zendia_cdm_close_session(
        page: *mut c_void,
        instance_id: u64,
        promise_id: u32,
        session_id: ak::Span<'_, u8>,
    );
    pub(crate) fn web_page_zendia_cdm_remove_session(
        page: *mut c_void,
        instance_id: u64,
        promise_id: u32,
        session_id: ak::Span<'_, u8>,
    );
}

#[derive(Clone, Debug)]
pub(crate) struct WidevineCapabilities {
    pub(crate) codecs: Vec<String>,
    pub(crate) encryption_schemes: Vec<String>,
    pub(crate) persistent_license: bool,
    pub(crate) is_private: bool,
}

impl Default for WidevineCapabilities {
    fn default() -> Self {
        Self {
            codecs: vec![
                "avc1".to_string(),
                "avc3".to_string(),
                "vp8".to_string(),
                "vp09".to_string(),
                "vp9".to_string(),
                "av01".to_string(),
                "mp4a".to_string(),
                "opus".to_string(),
                "vorbis".to_string(),
                "flac".to_string(),
            ],
            encryption_schemes: vec!["cenc".to_string(), "cbcs".to_string()],
            persistent_license: false,
            is_private: false,
        }
    }
}

pub(crate) struct WidevineKeySystem {
    capabilities: WidevineCapabilities,
}

impl WidevineKeySystem {
    pub(crate) fn new(capabilities: WidevineCapabilities) -> Self {
        Self { capabilities }
    }

    fn supports_codec(&self, codec: &str) -> bool {
        let lower = codec.trim().to_ascii_lowercase();
        if lower.is_empty() {
            return false;
        }
        // Audio codecs are decrypted by Widevine via Decrypt() and decoded by Zendia's own audio decoders.
        const AUDIO_PREFIXES: [&str; 6] = ["mp4a", "opus", "vorbis", "flac", "ac-3", "ec-3"];
        if AUDIO_PREFIXES
            .iter()
            .any(|prefix| lower == *prefix || lower.starts_with(&format!("{prefix}.")))
        {
            return true;
        }
        // Video codecs match what the CDM advertises in manifest.json (`x-cdm-codecs`), plus common aliases.
        for advertised in &self.capabilities.codecs {
            let adv = advertised.to_ascii_lowercase();
            if lower == adv || lower.starts_with(&format!("{adv}.")) {
                return true;
            }
            if adv == "avc1" && (lower == "avc3" || lower.starts_with("avc3.")) {
                return true;
            }
            if adv == "vp09" && (lower == "vp9" || lower.starts_with("vp9.")) {
                return true;
            }
        }
        false
    }
}

impl KeySystem for WidevineKeySystem {
    fn supports_init_data_type(&self, init_data_type: &Utf16String) -> bool {
        *init_data_type == "cenc" || *init_data_type == "webm" || *init_data_type == "keyids"
    }

    fn supports_encryption_scheme(&self, encryption_scheme: &Utf16String) -> bool {
        let s = String::from_utf16_lossy(&encryption_scheme.to_utf16());
        self.capabilities
            .encryption_schemes
            .iter()
            .any(|supported| supported.eq_ignore_ascii_case(&s))
    }

    fn supports_robustness(&self, robustness: &Utf16String) -> bool {
        // Software L3 Widevine supports empty robustness, SW_SECURE_CRYPTO, and SW_SECURE_DECODE (never HW_SECURE_*).
        robustness.is_empty() || *robustness == "SW_SECURE_CRYPTO" || *robustness == "SW_SECURE_DECODE"
    }

    fn supports_persistent_state(&self) -> bool {
        !self.capabilities.is_private
    }

    fn supports_session_type(&self, session_type: MediaKeySessionType) -> bool {
        match session_type {
            MediaKeySessionType::Temporary => true,
            MediaKeySessionType::PersistentLicense => {
                !self.capabilities.is_private && self.capabilities.persistent_license
            }
        }
    }

    fn definitely_supports_playback(
        &self,
        container: &str,
        media_types: &str,
        _encryption_scheme: Option<&Utf16String>,
        _robustness: &Utf16String,
        _accumulated_configuration: &MediaKeySystemConfiguration,
        _restrictions: &MediaKeyRestrictions,
    ) -> bool {
        let container_lower = container.to_ascii_lowercase();
        if !matches!(
            container_lower.as_str(),
            "video/mp4" | "audio/mp4" | "video/webm" | "audio/webm"
        ) {
            return false;
        }
        let mut saw_any = false;
        for codec in media_types.split(',') {
            let trimmed = codec.trim().trim_matches('"');
            if trimmed.is_empty() {
                continue;
            }
            saw_any = true;
            if !self.supports_codec(trimmed) {
                return false;
            }
        }
        saw_any
    }
}

struct PendingAccessRequest {
    realm: CellRoot<Realm>,
    promise: CellRoot<PromiseCapability>,
    document: CppCell,
    key_system: Utf16String,
    supported_configurations: Vec<MediaKeySystemConfiguration>,
    origin: Origin,
}

struct PendingCreateRequest {
    realm: CellRoot<Realm>,
    promise: CellRoot<PromiseCapability>,
    page: *mut c_void,
    key_system: Utf16String,
    allow_persistent_license: bool,
}

thread_local! {
    static NEXT_REQUEST_ID: Cell<u64> = const { Cell::new(1) };
    static PENDING_ACCESS: RefCell<HashMap<u64, PendingAccessRequest>> = RefCell::new(HashMap::new());
    static PENDING_GENERIC: RefCell<HashMap<u64, Box<dyn FnOnce(serde_json::Value)>>> = RefCell::new(HashMap::new());
    static PENDING_CREATE: RefCell<HashMap<u64, PendingCreateRequest>> = RefCell::new(HashMap::new());
    // Live Widevine MediaKeys instances rooted while active on this thread.
    static LIVE_INSTANCES: RefCell<HashMap<u64, CellRoot<EmbedderCell<Wrapped<MediaKeys>>>>> = RefCell::new(HashMap::new());
}

/// Zendia: Generic helper to send a document-scoped request over `Page::zendia_ask_embedder` and receive the JSON
/// answer on this thread. Used by Persistent Storage, Credential Management, etc.
pub(crate) fn ask_embedder_json(
    document_ptr: *mut c_void,
    kind: &str,
    details: &serde_json::Value,
    callback: impl FnOnce(serde_json::Value) + 'static,
) {
    let callback_id = next_request_id();
    PENDING_GENERIC.with(|map| {
        map.borrow_mut().insert(callback_id, Box::new(callback));
    });
    let details_str = details.to_string();
    // SAFETY: document_ptr is a live DOM::Document*, and the slices are lent for the duration of the call.
    unsafe {
        web_document_zendia_ask_embedder(
            document_ptr,
            ak::Span::new(kind.as_bytes()),
            ak::Span::new(details_str.as_bytes()),
            callback_id,
        );
    }
}

fn next_request_id() -> u64 {
    NEXT_REQUEST_ID.with(|cell| {
        let id = cell.get();
        cell.set(id + 1);
        id
    })
}

/// Asks Zendia's browser process whether Widevine is enabled and installed (triggering download + Installing bar or
/// Enable DRM bar if needed), then resolves or rejects `requestMediaKeySystemAccess`'s promise.
pub(crate) fn request_widevine_access(
    realm: Gc<Realm>,
    promise: WebIdlPromise,
    document_ptr: *mut c_void,
    key_system: Utf16String,
    supported_configurations: Vec<MediaKeySystemConfiguration>,
    origin: Origin,
) {
    let callback_id = next_request_id();
    let pending = PendingAccessRequest {
        realm: CellRoot::new(realm),
        promise: CellRoot::new(promise),
        // SAFETY: Document is kept alive by the realm while the request is in flight.
        document: unsafe { CppCell::from_raw(document_ptr) },
        key_system,
        supported_configurations,
        origin,
    };
    PENDING_ACCESS.with(|map| {
        map.borrow_mut().insert(callback_id, pending);
    });

    let kind = b"widevine.access";
    let details = b"{}";
    // SAFETY: document_ptr is a live DOM::Document*.
    unsafe {
        web_document_zendia_ask_embedder(document_ptr, ak::Span::new(kind), ak::Span::new(details), callback_id);
    }
}

pub(crate) fn create_widevine_media_keys(
    realm: Gc<Realm>,
    promise: WebIdlPromise,
    document_ptr: *mut c_void,
    key_system: Utf16String,
    configuration: &MediaKeySystemConfiguration,
) {
    let request_id = next_request_id();
    let allow_distinctive = configuration.distinctive_identifier == MediaKeysRequirement::Required;
    let allow_persistent = configuration.persistent_state == MediaKeysRequirement::Required;
    let allow_persistent_license = configuration
        .session_types
        .as_ref()
        .is_some_and(|types| types.iter().any(|t| *t == "persistent-license"));
    // SAFETY: document_ptr is live while creating MediaKeys.
    let page = unsafe { web_document_zendia_page(document_ptr) };
    let pending = PendingCreateRequest {
        realm: CellRoot::new(realm),
        promise: CellRoot::new(promise),
        page,
        key_system,
        allow_persistent_license,
    };
    PENDING_CREATE.with(|map| {
        map.borrow_mut().insert(request_id, pending);
    });

    // SAFETY: document_ptr is a live DOM::Document*.
    unsafe {
        web_document_zendia_cdm_create(
            document_ptr,
            request_id,
            ak::Span::new(WIDEVINE_KEY_SYSTEM.as_bytes()),
            allow_distinctive,
            allow_persistent,
        );
    }
}

pub(crate) fn register_live_instance(instance_id: u64, media_keys: Ref<MediaKeys>) {
    LIVE_INSTANCES.with(|map| {
        map.borrow_mut().insert(instance_id, CellRoot::new(media_keys));
    });
}

pub(crate) fn unregister_live_instance(instance_id: u64) {
    LIVE_INSTANCES.with(|map| {
        map.borrow_mut().remove(&instance_id);
    });
}

fn find_live_instance(instance_id: u64) -> Option<Ref<MediaKeys>> {
    LIVE_INSTANCES.with(|map| map.borrow().get(&instance_id).map(|root| root.cell()))
}

fn parse_capabilities(json: &serde_json::Value) -> WidevineCapabilities {
    let mut caps = WidevineCapabilities::default();
    if let Some(arr) = json.get("codecs").and_then(|v| v.as_array()) {
        let parsed: Vec<String> = arr.iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
        if !parsed.is_empty() {
            caps.codecs = parsed;
        }
    }
    if let Some(arr) = json.get("encryptionSchemes").and_then(|v| v.as_array()) {
        let parsed: Vec<String> = arr.iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
        if !parsed.is_empty() {
            caps.encryption_schemes = parsed;
        }
    }
    if let Some(pl) = json.get("persistentLicense").and_then(|v| v.as_bool()) {
        caps.persistent_license = pl;
    }
    if let Some(priv_flag) = json.get("isPrivate").and_then(|v| v.as_bool()) {
        caps.is_private = priv_flag;
    }
    caps
}

#[unsafe(no_mangle)]
pub extern "C" fn web_rust_eme_embedder_answered(callback_id: u64, answer_json: ak::Span<'_, u8>) {
    if let Some(callback) = PENDING_GENERIC.with(|map| map.borrow_mut().remove(&callback_id)) {
        let text = String::from_utf8_lossy(answer_json.as_slice());
        let parsed: serde_json::Value = serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
        callback(parsed);
        return;
    }
    let Some(pending) = PENDING_ACCESS.with(|map| map.borrow_mut().remove(&callback_id)) else {
        return;
    };
    let vm = Vm::of_this_thread();
    let realm = pending.realm.cell();
    let promise = pending.promise.cell();
    let text = String::from_utf8_lossy(answer_json.as_slice());
    let parsed: serde_json::Value = serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);

    with_temporary_execution_context_and_callbacks(realm, || {
        let allowed = parsed.get("allowed").and_then(|v| v.as_bool()).unwrap_or(false);
        if !allowed {
            let msg = parsed
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("Key system access denied or unavailable");
            reject_promise_with_exception(
                vm,
                promise,
                Exception::Dom("NotSupportedError", Utf16String::from_utf8(msg)),
            );
            return;
        }

        let caps = parse_capabilities(&parsed);
        let is_private = caps.is_private;
        let implementation = Box::new(WidevineKeySystem::new(caps));

        let mut base_restrictions = MediaKeyRestrictions::default();
        if is_private {
            base_restrictions.persist_state = false;
            base_restrictions.distinctive_identifiers = false;
        }

        for candidate in &pending.supported_configurations {
            if let Some(supported) = get_supported_configuration_with_restrictions(
                implementation.as_ref(),
                candidate,
                &pending.origin,
                base_restrictions.clone(),
            ) {
                let config = supported
                    .configuration
                    .expect("a supported configuration has a configuration");
                let access = MediaKeySystemAccess::create_with_document(
                    vm,
                    pending.key_system,
                    config,
                    implementation,
                    Some(pending.document),
                );
                let mut cx = crate::bindings::CallContext::new(vm, realm);
                let value = libjs_rust::api::Value::from_object(wrap(&mut cx, access));
                resolve_promise(vm, promise, value);
                return;
            }
        }

        reject_promise_with_exception(
            vm,
            promise,
            Exception::Dom(
                "NotSupportedError",
                Utf16String::from_ascii(b"None of the requested configurations were supported"),
            ),
        );
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn web_rust_eme_cdm_created(request_id: u64, instance_id: u64, ok: bool) {
    let Some(pending) = PENDING_CREATE.with(|map| map.borrow_mut().remove(&request_id)) else {
        return;
    };
    let vm = Vm::of_this_thread();
    let realm = pending.realm.cell();
    let promise = pending.promise.cell();

    with_temporary_execution_context_and_callbacks(realm, || {
        if !ok || instance_id == 0 {
            reject_promise_with_exception(
                vm,
                promise,
                Exception::Dom(
                    "NotSupportedError",
                    Utf16String::from_utf8("Widevine CDM instance could not be created"),
                ),
            );
            return;
        }
        let media_keys = MediaKeys::create_widevine(
            vm,
            realm,
            pending.key_system,
            instance_id,
            pending.page,
            pending.allow_persistent_license,
        );
        register_live_instance(instance_id, media_keys);
        let mut cx = crate::bindings::CallContext::new(vm, realm);
        let value = libjs_rust::api::Value::from_object(wrap(&mut cx, media_keys));
        resolve_promise(vm, promise, value);
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn web_rust_eme_cdm_promise_resolved(instance_id: u64, promise_id: u32) {
    if let Some(mk) = find_live_instance(instance_id) {
        mk.on_cdm_promise_resolved(Vm::of_this_thread(), promise_id);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn web_rust_eme_cdm_promise_resolved_new_session(
    instance_id: u64,
    promise_id: u32,
    session_id: ak::Span<'_, u8>,
) {
    if let Some(mk) = find_live_instance(instance_id) {
        let sid = String::from_utf8_lossy(session_id.as_slice()).into_owned();
        mk.on_cdm_promise_resolved_new_session(Vm::of_this_thread(), promise_id, sid);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn web_rust_eme_cdm_promise_rejected(
    instance_id: u64,
    promise_id: u32,
    exception: u8,
    system_code: u32,
    error_message: ak::Span<'_, u8>,
) {
    if let Some(mk) = find_live_instance(instance_id) {
        let msg = String::from_utf8_lossy(error_message.as_slice()).into_owned();
        mk.on_cdm_promise_rejected(Vm::of_this_thread(), promise_id, exception, system_code, msg);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn web_rust_eme_cdm_session_message(
    instance_id: u64,
    session_id: ak::Span<'_, u8>,
    message_type: u8,
    message: ak::Span<'_, u8>,
) {
    if let Some(mk) = find_live_instance(instance_id) {
        let sid = String::from_utf8_lossy(session_id.as_slice()).into_owned();
        mk.on_cdm_session_message(Vm::of_this_thread(), &sid, message_type, message.as_slice());
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn web_rust_eme_cdm_session_keys_change(
    instance_id: u64,
    session_id: ak::Span<'_, u8>,
    has_additional_usable_key: bool,
    key_ids: *const ak::Span<'_, u8>,
    statuses: *const u8,
    _system_codes: *const u32,
    count: usize,
) {
    if let Some(mk) = find_live_instance(instance_id) {
        let sid = String::from_utf8_lossy(session_id.as_slice()).into_owned();
        let mut pairs = Vec::with_capacity(count);
        for i in 0..count {
            // SAFETY: key_ids and statuses point to arrays of `count` elements lent by C++.
            let kid = unsafe { (*key_ids.add(i)).as_slice().to_vec() };
            let status = unsafe { *statuses.add(i) };
            pairs.push((kid, status));
        }
        mk.on_cdm_session_keys_change(Vm::of_this_thread(), &sid, has_additional_usable_key, &pairs);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn web_rust_eme_cdm_expiration_change(
    instance_id: u64,
    session_id: ak::Span<'_, u8>,
    new_expiry_time: f64,
) {
    if let Some(mk) = find_live_instance(instance_id) {
        let sid = String::from_utf8_lossy(session_id.as_slice()).into_owned();
        mk.on_cdm_expiration_change(&sid, new_expiry_time);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn web_rust_eme_cdm_session_closed(instance_id: u64, session_id: ak::Span<'_, u8>) {
    if let Some(mk) = find_live_instance(instance_id) {
        let sid = String::from_utf8_lossy(session_id.as_slice()).into_owned();
        mk.on_cdm_session_closed(Vm::of_this_thread(), &sid);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn web_rust_eme_cdm_crashed(instance_id: u64) {
    if let Some(mk) = find_live_instance(instance_id) {
        mk.on_cdm_crashed(Vm::of_this_thread());
    }
    unregister_live_instance(instance_id);
}
