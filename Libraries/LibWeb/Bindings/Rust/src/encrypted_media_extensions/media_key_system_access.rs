/*
 * Copyright (c) 2025, stelar7 <dudedbz@gmail.com>
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! MediaKeySystemAccess, https://w3c.github.io/encrypted-media/#mediakeysystemaccess-interface

use ak::Utf16String;
use libjs_rust::api::{Trace, Vm};

use super::key_system::KeySystem;
use super::widevine;
use crate::bindings::WebIdlResult;
use crate::bindings::cpp_cell::CppCell;
use crate::bindings::interface::{Ref, Wrappable, allocate};
use crate::bindings::world::BrandedCallContext;

// https://w3c.github.io/encrypted-media/#dom-mediakeysrequirement
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MediaKeysRequirement {
    Required,
    Optional,
    NotAllowed,
}

// https://w3c.github.io/encrypted-media/#dom-mediakeysystemconfiguration
#[derive(Clone)]
pub(crate) struct MediaKeySystemConfiguration {
    pub(crate) label: Utf16String,
    pub(crate) init_data_types: Vec<Utf16String>,
    pub(crate) audio_capabilities: Vec<MediaKeySystemMediaCapability>,
    pub(crate) video_capabilities: Vec<MediaKeySystemMediaCapability>,
    pub(crate) distinctive_identifier: MediaKeysRequirement,
    pub(crate) persistent_state: MediaKeysRequirement,
    pub(crate) session_types: Option<Vec<Utf16String>>,
}

impl Default for MediaKeySystemConfiguration {
    fn default() -> Self {
        Self {
            label: Utf16String::from_ascii(b""),
            init_data_types: Vec::new(),
            audio_capabilities: Vec::new(),
            video_capabilities: Vec::new(),
            distinctive_identifier: MediaKeysRequirement::Optional,
            persistent_state: MediaKeysRequirement::Optional,
            session_types: None,
        }
    }
}

// https://w3c.github.io/encrypted-media/#dom-mediakeysystemmediacapability
#[derive(Clone)]
pub(crate) struct MediaKeySystemMediaCapability {
    pub(crate) content_type: Utf16String,
    pub(crate) encryption_scheme: Option<Utf16String>,
    pub(crate) robustness: Utf16String,
}

// https://w3c.github.io/encrypted-media/#dom-mediakeysessiontype
#[derive(Clone, Copy)]
pub(crate) enum MediaKeySessionType {
    Temporary,
    PersistentLicense,
}

impl MediaKeySessionType {
    pub(crate) fn from_string(session_type: &Utf16String) -> Option<Self> {
        if *session_type == "temporary" {
            return Some(Self::Temporary);
        }
        if *session_type == "persistent-license" {
            return Some(Self::PersistentLicense);
        }
        None
    }
}

// https://w3c.github.io/encrypted-media/#dom-mediakeysystemaccess
#[derive(Trace)]
pub(crate) struct MediaKeySystemAccess {
    key_system: Utf16String,

    #[gc(untraced)]
    configuration: MediaKeySystemConfiguration,
    #[gc(untraced)]
    #[cfg_attr(web_idl_bindings, allow(dead_code, reason = "kept for configuration negotiation"))]
    cdm_implementation: Box<dyn KeySystem>,
    document: Option<CppCell>,
}

impl Wrappable for MediaKeySystemAccess {}

impl MediaKeySystemAccess {
    pub(crate) fn create(
        vm: &Vm,
        key_system: Utf16String,
        configuration: MediaKeySystemConfiguration,
        cdm_implementation: Box<dyn KeySystem>,
    ) -> Ref<Self> {
        Self::create_with_document(vm, key_system, configuration, cdm_implementation, None)
    }

    pub(crate) fn create_with_document(
        vm: &Vm,
        key_system: Utf16String,
        configuration: MediaKeySystemConfiguration,
        cdm_implementation: Box<dyn KeySystem>,
        document: Option<CppCell>,
    ) -> Ref<Self> {
        allocate(vm, |_| Self {
            key_system,
            configuration,
            cdm_implementation,
            document,
        })
    }

    pub(crate) fn key_system(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<Utf16String> {
        Ok(self.key_system.clone())
    }

    pub(crate) fn get_configuration(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<MediaKeySystemConfiguration> {
        Ok(self.configuration.clone())
    }

    // Zendia: https://w3c.github.io/encrypted-media/#dom-mediakeysystemaccess-createmediakeys
    pub(crate) fn create_media_keys<'w>(
        &self,
        cx: &mut crate::bindings::world::BrandedCallContext<'w>,
    ) -> WebIdlResult<crate::bindings::world::Promise<'w>> {
        // 1. Let promise be a new promise.
        let promise = crate::bindings::promise::create_promise(cx.vm(), cx.realm());
        if self.key_system == widevine::WIDEVINE_KEY_SYSTEM {
            if let Some(document) = &self.document {
                widevine::create_widevine_media_keys(
                    cx.realm(),
                    promise,
                    document.as_ptr(),
                    self.key_system.clone(),
                    &self.configuration,
                );
            } else {
                crate::bindings::promise::reject_promise_with_exception(
                    cx.vm(),
                    promise,
                    crate::bindings::Exception::Dom(
                        "InvalidStateError",
                        Utf16String::from_utf8("No document available for Widevine CDM"),
                    ),
                );
            }
            return Ok(crate::bindings::world::StoredPromise::from(promise).load(cx));
        }
        // 2. Run the following steps in parallel: 1-5. Load and initialize the Key System implementation (Clear Key's
        //    is built in). 6. Let media keys be a new MediaKeys object. 7. Resolve promise with media keys.
        let media_keys = crate::encrypted_media_extensions::media_keys::MediaKeys::create(
            cx.vm(),
            cx.realm(),
            self.key_system.clone(),
        );
        let value = libjs_rust::api::Value::from_object(crate::bindings::interface::wrap(cx, media_keys));
        crate::bindings::promise::resolve_promise(cx.vm(), promise, value);
        // 3. Return promise.
        Ok(crate::bindings::world::StoredPromise::from(promise).load(cx))
    }
}
