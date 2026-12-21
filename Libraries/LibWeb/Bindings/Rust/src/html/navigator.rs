/*
 * Copyright (c) 2022, Andrew Kaster <akaster@serenityos.org>
 * Copyright (c) 2022, Linus Groh <linusg@serenityos.org>
 * Copyright (c) 2024, Jamie Mansfield <jmansfield@cadixdev.org>
 * Copyright (c) 2025, Jelle Raaijmakers <jelle@ladybird.org>
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Navigator, https://html.spec.whatwg.org/multipage/system-state.html#navigator

use core::cell::{Cell, OnceCell, RefCell};
use core::ffi::c_void;
use std::rc::Rc;

use ak::Utf16String;
use libfetch_rust::infrastructure::http::request::{CredentialsMode, InitiatorType, RequestOrigin};
use libhttp_rust::header::Header;
use libhttp_rust::header_list::HeaderList;
use libjs_rust::api::{
    CellRoot, Gc, MarkedVec, NativeFunctionSourceSyntax, Realm, StackFrameSyntax, Trace, Value, Vm, utf16_formatted,
};
use liburl_rust::origin::Origin;
use libwebcommon_rust::fetch::cors::is_cors_safelisted_request_header;

use crate::bindings::callback::CallbackFunction;
use crate::bindings::conversions::{CppInterface, UsvString};
use crate::bindings::dom_node::{dom_exception, wrapped_cpp_object};
use crate::bindings::environment_settings_object::{CppEnvironmentSettingsObject, relevant_settings_object};
use crate::bindings::global_object::{CppWindow, window_from_global_object};
use crate::bindings::interface::{
    Inherits, Ref, Wrappable, Wrapped, allocate, with_temporary_execution_context_and_callbacks,
};
use crate::bindings::promise::deferred_invoke;
use crate::bindings::world::{self, BrandedCallContext, StoredPromise};
use crate::bindings::{Exception, WebIdlResult};
use crate::clipboard::clipboard::Clipboard;
use crate::credential_management::credentials_container::CredentialsContainer;
use crate::encrypted_media_extensions::algorithms::{
    get_supported_configuration, is_supported_key_system, key_system_from_string,
};
use crate::encrypted_media_extensions::media_key_system_access::{MediaKeySystemAccess, MediaKeySystemConfiguration};
use crate::fetch::body_init::{BodyInit, extract_body};
use crate::fetch::fetching::{BodyIntent, FetchAlgorithms, UseParallelQueue, fetch};
use crate::fetch::headers::isomorphic_encode;
use crate::fetch::infrastructure::http::requests::{InfrastructureRequest, materialize};
use crate::fetch::request::RequestMode;
use crate::file_api::file::File;
use crate::gamepad::gamepad::Gamepad;
use crate::gamepad::navigator_gamepad::{check_for_connected_gamepads, get_gamepads as navigator_get_gamepads};
use crate::geolocation::geolocation::Geolocation;
use crate::html::fetch_client::FetchClient;
use crate::html::mime_type_array::MimeTypeArray;
use crate::html::navigator_mixins;
use crate::html::plugin_array::PluginArray;
use crate::html::user_activation::UserActivation;
use crate::html::window_or_worker_global_scope::global_scope_objects;
use crate::media_capabilities_api::media_capabilities::{self, MediaCapabilities};
use crate::media_capture::media_devices::run_get_user_media_steps;
use crate::media_capture::media_stream_constraints::MediaStreamConstraints;
use crate::media_session::media_session::MediaSession;
use crate::permissions_api::permissions::Permissions;
use crate::permissions_policy::permissions_policy::PolicyControlledFeature;
use crate::service_worker::service_worker_container::ServiceWorkerContainer;
use crate::storage_api::storage_manager::StorageManager;
use crate::web_locks::lock_manager::LockManager;
use crate::webidl::promise::react_to_promise_with_callbacks;

#[repr(C)]
struct ZendiaBlobSlice {
    data: *const u8,
    length: usize,
}

unsafe extern "C" {
    fn web_html_beacon_keepalive_maximum_size() -> u64;
    fn web_html_window_keyboard(window: *mut c_void) -> *mut c_void;
    fn web_html_window_wake_lock(window: *mut c_void) -> *mut c_void;
    fn web_html_zendia_ask_embedder_with_blobs(
        window: *mut c_void,
        kind_data: *const u8,
        kind_len: usize,
        details_data: *const u8,
        details_len: usize,
        blobs: *const ZendiaBlobSlice,
        blob_count: usize,
        callback_context: *mut c_void,
        callback: Option<unsafe extern "C" fn(*mut c_void, *const u8, usize)>,
    );
}

// https://w3c.github.io/web-share/#sharedata-dictionary
pub(crate) struct ShareData<'vm> {
    pub(crate) files: Option<MarkedVec<'vm, Ref<File>>>,
    pub(crate) title: Option<UsvString>,
    pub(crate) text: Option<UsvString>,
    pub(crate) url: Option<UsvString>,
}

// https://html.spec.whatwg.org/multipage/system-state.html#navigator
#[derive(Trace)]
pub(crate) struct Navigator {
    window: CppWindow,

    // https://w3c.github.io/clipboard-apis/#dom-navigator-clipboard
    clipboard: OnceCell<Ref<Clipboard>>,

    // https://w3c.github.io/geolocation/#navigator_interface
    geolocation: OnceCell<Ref<Geolocation>>,

    // https://html.spec.whatwg.org/multipage/interaction.html#dom-navigator-useractivation
    user_activation: OnceCell<Ref<UserActivation>>,

    // https://w3c.github.io/media-capabilities/#dom-navigator-mediacapabilities
    media_capabilities: OnceCell<Ref<MediaCapabilities>>,

    // https://w3c.github.io/mediasession/#dom-navigator-mediasession
    media_session: OnceCell<Ref<MediaSession>>,

    // https://w3c.github.io/webappsec-credential-management/#framework-credential-management
    credentials: OnceCell<Ref<CredentialsContainer>>,

    // https://w3c.github.io/battery/#dom-navigator-getbattery
    // [[BatteryPromise]]
    battery_promise: Cell<Option<StoredPromise>>,

    // Zendia: https://w3c.github.io/web-share/#dom-navigator-share
    // [[sharePromise]]
    share_promise: Cell<Option<StoredPromise>>,

    // https://w3c.github.io/permissions/#navigator-and-workernavigator-extension
    permissions: OnceCell<Ref<Permissions>>,

    // https://html.spec.whatwg.org/multipage/system-state.html#dom-navigator-plugins
    plugins: OnceCell<Ref<PluginArray>>,

    // https://html.spec.whatwg.org/multipage/system-state.html#dom-navigator-mimetypes
    mime_types: OnceCell<Ref<MimeTypeArray>>,
}

impl Wrappable for Navigator {}

/// What the parallel steps of requestMediaKeySystemAccess() capture.
#[derive(Clone, Trace)]
struct RequestMediaKeySystemAccessCaptures {
    realm: Gc<Realm>,
    promise: StoredPromise,
    key_system: Utf16String,
    #[gc(untraced)]
    supported_configurations: Vec<MediaKeySystemConfiguration>,
    #[gc(untraced)]
    origin: Origin,
}

impl Navigator {
    pub(crate) fn of_window(vm: &Vm, window: &CppWindow) -> Ref<Self> {
        let objects = global_scope_objects(vm, window.realm());
        if let Some(navigator) = objects.navigator.get() {
            return navigator;
        }
        let navigator = allocate(vm, |_| Self {
            window: window.clone(),
            clipboard: OnceCell::new(),
            geolocation: OnceCell::new(),
            user_activation: OnceCell::new(),
            media_capabilities: OnceCell::new(),
            media_session: OnceCell::new(),
            credentials: OnceCell::new(),
            battery_promise: Cell::new(None),
            share_promise: Cell::new(None),
            permissions: OnceCell::new(),
            plugins: OnceCell::new(),
            mime_types: OnceCell::new(),
        });
        // NB: The steps for a connected gamepad look up the Navigator, so it has to be in place before they run.
        objects.navigator.set(Some(navigator));
        check_for_connected_gamepads(window);
        navigator
    }

    fn settings(&self) -> CppEnvironmentSettingsObject {
        relevant_settings_object(self.window.realm().global_object())
    }

    // https://w3c.github.io/encrypted-media/#navigator-extension-requestmediakeysystemaccess
    pub(crate) fn request_media_key_system_access(
        &self,
        cx: &BrandedCallContext<'_>,
        promise: StoredPromise,
        key_system: Utf16String,
        supported_configurations: Vec<MediaKeySystemConfiguration>,
    ) -> WebIdlResult<()> {
        let promise = promise.raw();
        let vm = cx.vm();
        let promise = StoredPromise::from(promise);

        // 1. If this's relevant global object's associated Document is not allowed to use the encrypted-media feature, then throw a "SecurityError" DOMException and abort these steps.
        let associated_document = self.window.associated_document();
        if !associated_document.is_allowed_to_use_feature(PolicyControlledFeature::EncryptedMedia) {
            promise.reject_with_exception(
                vm,
                Exception::Dom(
                    "SecurityError",
                    Utf16String::from_ascii(b"This document is not allowed to use the encrypted-media feature"),
                ),
            );
            return Ok(());
        }

        // 2. If keySystem is the empty string, return a promise rejected with a newly created TypeError.
        if key_system.is_empty() {
            promise.reject_with_exception(
                vm,
                Exception::TypeError(Utf16String::from_ascii(b"keySystem must not be empty")),
            );
            return Ok(());
        }

        // 3. If supportedConfigurations is empty, return a promise rejected with a newly created TypeError.
        if supported_configurations.is_empty() {
            promise.reject_with_exception(
                vm,
                Exception::TypeError(Utf16String::from_ascii(b"supportedConfigurations must not be empty")),
            );
            return Ok(());
        }

        // 4. Let document be the calling context's Document.
        // FIXME: Is this the same as the associated document?
        let document = associated_document;

        // 5. Let origin be the origin of document.
        let origin = document.origin();

        // Zendia: Widevine (`com.widevine.alpha`) checks user preference / install state with the browser UI first.
        if key_system == crate::encrypted_media_extensions::widevine::WIDEVINE_KEY_SYSTEM {
            crate::encrypted_media_extensions::widevine::request_widevine_access(
                cx.realm(),
                promise.raw(),
                document.as_ptr(),
                key_system,
                supported_configurations,
                origin,
            );
            return Ok(());
        }

        // 7. Run the following steps in parallel:
        let captures = RequestMediaKeySystemAccessCaptures {
            realm: promise.realm(),
            promise,
            key_system,
            supported_configurations,
            origin,
        };
        deferred_invoke(vm, captures, |vm, captures| {
            let RequestMediaKeySystemAccessCaptures {
                realm,
                promise,
                key_system,
                supported_configurations,
                origin,
            } = captures;
            with_temporary_execution_context_and_callbacks(realm, || {
                // 1. If keySystem is not one of the Key Systems supported by the user agent, reject promise with a NotSupportedError. String comparison is case-sensitive.
                if !is_supported_key_system(&key_system) {
                    promise.reject_with_exception(
                        vm,
                        Exception::Dom("NotSupportedError", Utf16String::from_ascii(b"Unsupported key system")),
                    );
                    return;
                }

                // 2. Let implementation be the implementation of keySystem.
                let implementation = key_system_from_string(&key_system);

                // 3. For each value in supportedConfigurations:
                for candidate_configuration in &supported_configurations {
                    // 1. Let candidate configuration be the value.

                    // 2. Let supported configuration be the result of executing the Get Supported Configuration algorithm on implementation, candidate configuration, and origin.
                    let supported_configuration =
                        get_supported_configuration(implementation.as_ref(), candidate_configuration, &origin);

                    // 3. If supported configuration is not NotSupported, run the following steps:
                    if let Some(supported_configuration) = supported_configuration {
                        // 1. Let access be a new MediaKeySystemAccess object, and initialize it as follows:
                        // 1. Set the keySystem attribute to keySystem.
                        // 2. Let the configuration value be supported configuration.
                        // 3. Let the cdm implementation value be implementation.
                        let access = MediaKeySystemAccess::create(
                            vm,
                            key_system,
                            supported_configuration
                                .configuration
                                .expect("a supported configuration has a configuration"),
                            implementation,
                        );

                        // 2. Resolve promise with access and abort the parallel steps of this algorithm.
                        promise.resolve(vm, access);
                        return;
                    }
                }

                // 4. Reject promise with a NotSupportedError.
                promise.reject_with_exception(
                    vm,
                    Exception::Dom(
                        "NotSupportedError",
                        Utf16String::from_ascii(b"No supported configurations found for the requested key system"),
                    ),
                );
            });
        });

        Ok(())
    }

    pub(crate) fn app_code_name(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<Utf16String> {
        Ok(navigator_mixins::app_code_name())
    }

    pub(crate) fn app_name(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<Utf16String> {
        Ok(navigator_mixins::app_name())
    }

    pub(crate) fn app_version(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<Utf16String> {
        Ok(navigator_mixins::app_version(&self.settings()))
    }

    pub(crate) fn platform(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<Utf16String> {
        Ok(navigator_mixins::platform())
    }

    pub(crate) fn product(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<Utf16String> {
        Ok(navigator_mixins::product())
    }

    pub(crate) fn product_sub(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<Utf16String> {
        Ok(navigator_mixins::product_sub(&self.settings()))
    }

    pub(crate) fn user_agent(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<Utf16String> {
        Ok(navigator_mixins::user_agent(&self.settings()))
    }

    pub(crate) fn vendor(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<Utf16String> {
        Ok(navigator_mixins::vendor(&self.settings()))
    }

    pub(crate) fn vendor_sub(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<Utf16String> {
        Ok(navigator_mixins::vendor_sub())
    }

    pub(crate) fn taint_enabled(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<bool> {
        Ok(navigator_mixins::taint_enabled())
    }

    pub(crate) fn oscpu(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<Utf16String> {
        Ok(navigator_mixins::oscpu(&self.settings()))
    }

    pub(crate) fn build_id(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<Utf16String> {
        Ok(navigator_mixins::build_id())
    }

    pub(crate) fn language(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<Utf16String> {
        Ok(navigator_mixins::language())
    }

    pub(crate) fn languages(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<Vec<Utf16String>> {
        Ok(navigator_mixins::languages())
    }

    pub(crate) fn on_line(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<bool> {
        Ok(navigator_mixins::on_line())
    }

    pub(crate) fn hardware_concurrency(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<u64> {
        Ok(navigator_mixins::hardware_concurrency())
    }

    pub(crate) fn device_memory(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<f64> {
        Ok(navigator_mixins::device_memory())
    }

    pub(crate) fn storage(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<Ref<StorageManager>> {
        Ok(navigator_mixins::storage(&self.settings()))
    }

    pub(crate) fn locks(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<Ref<LockManager>> {
        Ok(navigator_mixins::locks(&self.settings()))
    }

    pub(crate) fn global_privacy_control(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<bool> {
        Ok(navigator_mixins::global_privacy_control())
    }

    /// https://w3c.github.io/clipboard-apis/#dom-navigator-clipboard
    pub(crate) fn clipboard(&self, cx: &BrandedCallContext<'_>) -> WebIdlResult<Ref<Clipboard>> {
        Ok(*self
            .clipboard
            .get_or_init(|| Clipboard::create(cx.vm(), self.window.realm())))
    }

    /// https://w3c.github.io/geolocation/#navigator_interface
    pub(crate) fn geolocation(&self, cx: &BrandedCallContext<'_>) -> WebIdlResult<Ref<Geolocation>> {
        Ok(*self
            .geolocation
            .get_or_init(|| Geolocation::create(cx.vm(), self.window.clone())))
    }

    /// https://w3c.github.io/pointerevents/#dom-navigator-maxtouchpoints
    pub(crate) fn max_touch_points(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<i32> {
        Ok(maximum_touch_points())
    }

    /// https://html.spec.whatwg.org/multipage/interaction.html#dom-navigator-useractivation
    pub(crate) fn user_activation(&self, cx: &BrandedCallContext<'_>) -> WebIdlResult<Ref<UserActivation>> {
        Ok(*self
            .user_activation
            .get_or_init(|| UserActivation::create(cx.vm(), self.window.clone())))
    }

    /// https://w3c.github.io/ServiceWorker/#navigator-serviceworker
    pub(crate) fn service_worker(&self, cx: &BrandedCallContext<'_>) -> WebIdlResult<Ref<ServiceWorkerContainer>> {
        Ok(ServiceWorkerContainer::of_service_worker_client(
            cx.vm(),
            self.window.realm(),
        ))
    }

    /// https://w3c.github.io/media-capabilities/#dom-navigator-mediacapabilities
    pub(crate) fn media_capabilities(&self, cx: &BrandedCallContext<'_>) -> WebIdlResult<Ref<MediaCapabilities>> {
        Ok(*self
            .media_capabilities
            .get_or_init(|| media_capabilities::create(cx.vm())))
    }

    /// https://w3c.github.io/mediasession/#dom-navigator-mediasession
    pub(crate) fn media_session(&self, cx: &BrandedCallContext<'_>) -> WebIdlResult<Ref<MediaSession>> {
        // The mediaSession attribute MUST return the MediaSession instance associated with the Navigator object.
        Ok(self.associated_media_session(cx.vm()))
    }

    pub(crate) fn associated_media_session(&self, vm: &Vm) -> Ref<MediaSession> {
        *self
            .media_session
            .get_or_init(|| MediaSession::create(vm, self.window.clone()))
    }

    /// https://w3c.github.io/mediacapture-main/#dom-navigator-mediadevices
    pub(crate) fn media_devices(&self, cx: &BrandedCallContext<'_>) -> WebIdlResult<CppInterface> {
        let media_devices = self.window.media_devices();
        // SAFETY: The MediaDevices is live.
        Ok(unsafe { wrapped_cpp_object(cx, media_devices.as_ptr()) }.expect("a Window has a MediaDevices"))
    }

    /// https://w3c.github.io/mediacapture-main/#dom-navigator-getusermedia
    pub(crate) fn webkit_get_user_media(
        &self,
        cx: &BrandedCallContext<'_>,
        constraints: MediaStreamConstraints,
        success_callback: CallbackFunction,
        error_callback: CallbackFunction,
    ) -> WebIdlResult<()> {
        // 1. Let constraints be the method's first argument.
        // 2. Let successCallback be the callback indicated by the method's second argument.
        // 3. Let errorCallback be the callback indicated by the method's third argument.

        // 4. Run the steps specified by the getUserMedia() algorithm with constraints as the argument, and let p be the
        //    resulting promise.
        let p = StoredPromise::create(cx.vm(), self.window.realm());
        run_get_user_media_steps(cx.vm(), &self.window.media_devices(), p, &constraints);

        // 5. Upon fulfillment of p with value stream, run the following step:
        //     1. Invoke successCallback with stream as the argument.
        // 6. Upon rejection of p with reason r, run the following step:
        //     1. Invoke errorCallback with r as the argument.
        react_to_promise_with_callbacks(cx.vm(), p.raw(), success_callback, error_callback);

        Ok(())
    }

    /// https://w3c.github.io/webappsec-credential-management/#framework-credential-management
    pub(crate) fn credentials(&self, cx: &BrandedCallContext<'_>) -> WebIdlResult<Ref<CredentialsContainer>> {
        Ok(*self
            .credentials
            .get_or_init(|| allocate(cx.vm(), |_| CredentialsContainer)))
    }

    /// https://w3c.github.io/battery/#the-getbattery-method
    pub(crate) fn get_battery<'w>(&self, cx: &mut BrandedCallContext<'w>) -> WebIdlResult<world::Promise<'w>> {
        let realm = self.window.realm();

        // 1. If this.[[BatteryPromise]] is null, then set it to a new promise in this's relevant realm.
        // NB: Steps 2 and 3 only run when the promise is new, as a promise that is rejected stays rejected.
        let Some(promise) = self.battery_promise.get() else {
            let promise = StoredPromise::create(cx.vm(), realm);
            self.battery_promise.set(Some(promise));

            // 2. If this's relevant global object's associated Document is not allowed to use the "battery"
            //    policy-controlled feature, then reject this.[[BatteryPromise]] with a "NotAllowedError" DOMException.
            // FIXME: Check the policy-controlled feature, and run step 3 otherwise:
            //        3. Otherwise:
            //           1. If this.[[BatteryManager]] is null, then set it to the result of creating a new BatteryManager
            //              in this's relevant realm.
            //           2. Resolve this.[[BatteryPromise]] with this.[[BatteryManager]].
            promise.reject_with_exception(
                cx.vm(),
                dom_exception("NotAllowedError", "Battery Status API is not yet implemented"),
            );

            // 4. Return this.[[BatteryPromise]].
            return Ok(promise.load(cx));
        };

        // 4. Return this.[[BatteryPromise]].
        Ok(promise.load(cx))
    }

    /// https://w3c.github.io/permissions/#navigator-and-workernavigator-extension
    pub(crate) fn permissions(&self, cx: &BrandedCallContext<'_>) -> WebIdlResult<Ref<Permissions>> {
        Ok(*self.permissions.get_or_init(|| allocate(cx.vm(), |_| Permissions)))
    }

    /// Zendia: https://wicg.github.io/keyboard-lock/#navigator-interface
    pub(crate) fn keyboard(&self, cx: &BrandedCallContext<'_>) -> WebIdlResult<CppInterface> {
        // SAFETY: The Window is live and owns its Keyboard.
        let keyboard = unsafe { web_html_window_keyboard(self.window.as_ptr()) };
        Ok(unsafe { wrapped_cpp_object(cx, keyboard) }.expect("a Window has a Keyboard"))
    }

    /// Zendia: https://w3c.github.io/screen-wake-lock/#extensions-to-the-navigator-interface
    pub(crate) fn wake_lock(&self, cx: &BrandedCallContext<'_>) -> WebIdlResult<CppInterface> {
        // SAFETY: The Window is live and owns its WakeLock.
        let wake_lock = unsafe { web_html_window_wake_lock(self.window.as_ptr()) };
        Ok(unsafe { wrapped_cpp_object(cx, wake_lock) }.expect("a Window has a WakeLock"))
    }

    fn validate_and_apply_share_data(&self, data: &ShareData<'_>) -> Option<serde_json::Value> {
        const MAX_SHARED_FILES: usize = 10;
        const MAX_SHARED_BYTES: u64 = 50 * 1024 * 1024;

        let has_files = data.files.as_ref().is_some_and(|files| !files.is_empty());
        if data.title.is_none() && data.text.is_none() && data.url.is_none() && !has_files {
            return None;
        }

        let mut details = serde_json::Map::new();

        if let Some(files) = &data.files {
            if data.title.is_none() && data.text.is_none() && data.url.is_none() && files.is_empty() {
                return None;
            }
            if files.len() > MAX_SHARED_FILES {
                return None;
            }
            let mut total: u64 = 0;
            let mut file_entries = Vec::with_capacity(files.len());
            for index in 0..files.len() {
                let Some(file) = files.get(index) else {
                    continue;
                };
                let size = file.parent().raw_bytes().len() as u64;
                total = total.saturating_add(size);
                if total > MAX_SHARED_BYTES {
                    return None;
                }
                file_entries.push(serde_json::json!({
                    "name": String::from_utf16_lossy(&file.name_string().to_utf16()),
                    "type": String::from_utf16_lossy(&file.parent().type_string().to_utf16()),
                    "size": size,
                }));
            }
            details.insert("files".to_owned(), serde_json::Value::Array(file_entries));
        }

        if let Some(url_str) = &data.url {
            let parsed = self.settings().encoding_parse_url(url_str.as_utf16_string())?;
            if parsed.scheme() != "http" && parsed.scheme() != "https" {
                return None;
            }
            details.insert(
                "url".to_owned(),
                serde_json::Value::String(parsed.serialize(liburl_rust::url::ExcludeFragment::No).to_owned()),
            );
        }

        if let Some(title) = &data.title {
            details.insert("title".to_owned(), serde_json::Value::String(title.to_utf8()));
        }
        if let Some(text) = &data.text {
            details.insert("text".to_owned(), serde_json::Value::String(text.to_utf8()));
        }

        Some(serde_json::Value::Object(details))
    }

    /// https://w3c.github.io/web-share/#canshare-method
    pub(crate) fn can_share(&self, _: &BrandedCallContext<'_>, data: ShareData<'_>) -> WebIdlResult<bool> {
        let document = self.window.associated_document();
        if !document.is_fully_active() {
            return Ok(false);
        }
        if !document.is_allowed_to_use_feature(PolicyControlledFeature::WebShare) {
            return Ok(false);
        }
        Ok(self.validate_and_apply_share_data(&data).is_some())
    }

    /// https://w3c.github.io/web-share/#share-method
    pub(crate) fn share(
        &self,
        cx: &BrandedCallContext<'_>,
        promise: StoredPromise,
        data: ShareData<'_>,
    ) -> WebIdlResult<()> {
        let vm = cx.vm();
        let document = self.window.associated_document();
        if !document.is_fully_active() {
            promise.reject_with_exception(vm, dom_exception("InvalidStateError", "Document is not fully active"));
            return Ok(());
        }
        if !document.is_allowed_to_use_feature(PolicyControlledFeature::WebShare) {
            promise.reject_with_exception(
                vm,
                dom_exception("NotAllowedError", "Sharing is not allowed in this document"),
            );
            return Ok(());
        }
        if self.share_promise.get().is_some() {
            promise.reject_with_exception(vm, dom_exception("InvalidStateError", "A share is already in progress"));
            return Ok(());
        }
        if !self.window.has_transient_activation() {
            promise.reject_with_exception(vm, dom_exception("NotAllowedError", "Sharing requires a user gesture"));
            return Ok(());
        }
        self.window.consume_user_activation();

        let Some(details) = self.validate_and_apply_share_data(&data) else {
            promise.reject_with_exception(vm, Exception::TypeError(Utf16String::from_utf8("Invalid share data")));
            return Ok(());
        };

        self.share_promise.set(Some(promise));
        let navigator_ref = Self::of_window(vm, &self.window);
        let navigator_root = CellRoot::new(navigator_ref);
        let details_json = details.to_string();

        let owned_blobs: Vec<Vec<u8>> = data
            .files
            .as_ref()
            .map(|files| {
                (0..files.len())
                    .filter_map(|index| files.get(index).map(|file| file.parent().raw_bytes().to_vec()))
                    .collect()
            })
            .unwrap_or_default();
        let slices: Vec<ZendiaBlobSlice> = owned_blobs
            .iter()
            .map(|b| ZendiaBlobSlice {
                data: b.as_ptr(),
                length: b.len(),
            })
            .collect();

        let ctx = Box::into_raw(Box::new(navigator_root)).cast::<c_void>();
        unsafe extern "C" fn on_share_answer(ctx: *mut c_void, answer_data: *const u8, answer_len: usize) {
            // SAFETY: Allocated with Box::into_raw above; called at most once by C++ (either with an answer or with
            //         `(null, 0)` on teardown to release the CellRoot without touching the JS heap).
            let navigator_root =
                unsafe { Box::from_raw(ctx.cast::<CellRoot<libjs_rust::api::EmbedderCell<Wrapped<Navigator>>>>()) };
            if answer_data.is_null() && answer_len == 0 {
                return;
            }
            let answer_bytes = if answer_data.is_null() || answer_len == 0 {
                b"{}".as_slice()
            } else {
                unsafe { core::slice::from_raw_parts(answer_data, answer_len) }
            };
            let answer_str = core::str::from_utf8(answer_bytes).unwrap_or("{}");
            let vm = Vm::of_this_thread();
            let navigator: Ref<Navigator> = navigator_root.cell();
            let Some(promise) = navigator.share_promise.take() else {
                return;
            };
            let realm = promise.realm();
            with_temporary_execution_context_and_callbacks(realm, || {
                let parsed: serde_json::Value = serde_json::from_str(answer_str).unwrap_or(serde_json::Value::Null);
                if parsed.get("shared").and_then(|v| v.as_bool()).unwrap_or(false) {
                    promise.resolve(vm, Value::UNDEFINED);
                    return;
                }
                let error = parsed.get("error").and_then(|v| v.as_str()).unwrap_or("AbortError");
                let exception = match error {
                    "NotAllowedError" => dom_exception("NotAllowedError", "Sharing is not allowed"),
                    "DataError" => dom_exception("DataError", "The share target could not take the data"),
                    "InvalidStateError" => dom_exception("InvalidStateError", "Document is not fully active"),
                    _ => dom_exception("AbortError", "Share canceled"),
                };
                promise.reject_with_exception(vm, exception);
            });
        }

        let kind = b"share";
        // SAFETY: Window is live; slices and strings are lent for the synchronous copy inside C++.
        unsafe {
            web_html_zendia_ask_embedder_with_blobs(
                self.window.as_ptr(),
                kind.as_ptr(),
                kind.len(),
                details_json.as_ptr(),
                details_json.len(),
                slices.as_ptr(),
                slices.len(),
                ctx,
                Some(on_share_answer),
            );
        }
        Ok(())
    }

    fn normalize_protocol_handler_parameters(&self, scheme: &Utf16String, url: &UsvString) -> WebIdlResult<String> {
        const SAFELISTED_SCHEMES: &[&str] = &[
            "bitcoin", "cabal", "dat", "did", "doi", "dweb", "ethereum", "ftp", "ftps", "geo", "im", "ipfs", "ipns",
            "irc", "ircs", "magnet", "mailto", "matrix", "mms", "news", "nntp", "openpgp4fpr", "sftp", "sip", "sms",
            "smsto", "ssb", "ssh", "tel", "urn", "webcal", "wtai", "xmpp",
        ];

        let normalized_scheme = String::from_utf16_lossy(&scheme.to_utf16()).to_ascii_lowercase();
        let is_web_plus = normalized_scheme
            .strip_prefix("web+")
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_lowercase()));
        if !is_web_plus && !SAFELISTED_SCHEMES.contains(&normalized_scheme.as_str()) {
            return Err(dom_exception("SecurityError", "The scheme can't be handled by a site"));
        }

        let url_utf8 = url.to_utf8();
        if !url_utf8.contains("%s") {
            return Err(dom_exception("SyntaxError", "The URL has no %s"));
        }

        let settings = self.settings();
        let Some(url_record) = settings.encoding_parse_url(url.as_utf16_string()) else {
            return Err(dom_exception("SyntaxError", "The URL is not valid"));
        };
        if (url_record.scheme() != "http" && url_record.scheme() != "https")
            || !url_record.origin().is_same_origin(&settings.origin())
        {
            return Err(dom_exception("SecurityError", "The URL is not on the page's origin"));
        }

        Ok(serde_json::json!({
            "scheme": normalized_scheme,
            "url": url_record.serialize(liburl_rust::url::ExcludeFragment::No),
        })
        .to_string())
    }

    /// https://html.spec.whatwg.org/multipage/system-state.html#dom-navigator-registerprotocolhandler
    pub(crate) fn register_protocol_handler(
        &self,
        _: &BrandedCallContext<'_>,
        scheme: Utf16String,
        url: UsvString,
    ) -> WebIdlResult<()> {
        let details = self.normalize_protocol_handler_parameters(&scheme, &url)?;
        let kind = b"registerProtocolHandler";
        // SAFETY: Window is live; strings are lent for the synchronous copy inside C++.
        unsafe {
            web_html_zendia_ask_embedder_with_blobs(
                self.window.as_ptr(),
                kind.as_ptr(),
                kind.len(),
                details.as_ptr(),
                details.len(),
                core::ptr::null(),
                0,
                core::ptr::null_mut(),
                None,
            );
        }
        Ok(())
    }

    /// https://html.spec.whatwg.org/multipage/system-state.html#dom-navigator-unregisterprotocolhandler
    pub(crate) fn unregister_protocol_handler(
        &self,
        _: &BrandedCallContext<'_>,
        scheme: Utf16String,
        url: UsvString,
    ) -> WebIdlResult<()> {
        let details = self.normalize_protocol_handler_parameters(&scheme, &url)?;
        let kind = b"unregisterProtocolHandler";
        // SAFETY: Window is live; strings are lent for the synchronous copy inside C++.
        unsafe {
            web_html_zendia_ask_embedder_with_blobs(
                self.window.as_ptr(),
                kind.as_ptr(),
                kind.len(),
                details.as_ptr(),
                details.len(),
                core::ptr::null(),
                0,
                core::ptr::null_mut(),
                None,
            );
        }
        Ok(())
    }

    /// https://html.spec.whatwg.org/multipage/system-state.html#dom-navigator-cookieenabled
    pub(crate) fn cookie_enabled(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<bool> {
        // FIXME: Hook up to Agent level state
        Ok(true)
    }

    /// https://html.spec.whatwg.org/multipage/system-state.html#dom-navigator-plugins
    pub(crate) fn plugins(&self, cx: &BrandedCallContext<'_>) -> WebIdlResult<Ref<PluginArray>> {
        Ok(*self
            .plugins
            .get_or_init(|| PluginArray::create(cx.vm(), self.window.clone())))
    }

    /// https://html.spec.whatwg.org/multipage/system-state.html#dom-navigator-mimetypes
    pub(crate) fn mime_types(&self, cx: &BrandedCallContext<'_>) -> WebIdlResult<Ref<MimeTypeArray>> {
        Ok(*self
            .mime_types
            .get_or_init(|| MimeTypeArray::create(cx.vm(), self.window.clone())))
    }

    /// https://html.spec.whatwg.org/multipage/system-state.html#dom-navigator-javaenabled
    pub(crate) fn java_enabled(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<bool> {
        Ok(false)
    }

    /// https://html.spec.whatwg.org/multipage/system-state.html#dom-navigator-pdfviewerenabled
    pub(crate) fn pdf_viewer_enabled(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<bool> {
        // The NavigatorPlugins mixin's pdfViewerEnabled getter steps are to return the user agent's PDF viewer supported.
        Ok(self.window.pdf_viewer_supported())
    }

    /// https://w3c.github.io/webdriver/#dom-navigatorautomationinformation-webdriver
    pub(crate) fn webdriver(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<bool> {
        // Returns true if webdriver-active flag is set, false otherwise.

        // NOTE: The NavigatorAutomationInformation interface should not be exposed on WorkerNavigator.
        Ok(self.window.is_webdriver_active())
    }

    /// https://w3c.github.io/gamepad/#dom-navigator-getgamepads
    pub(crate) fn get_gamepads<'vm>(
        &self,
        cx: &BrandedCallContext<'vm>,
    ) -> WebIdlResult<MarkedVec<'vm, Option<Ref<Gamepad>>>> {
        // NB: The global object of the current settings object is the current global object, which is a Window as the
        //     Navigator interface is only exposed on Window.
        let current_realm = cx.vm().current_realm().expect("a native function runs in a realm");
        let current_window =
            window_from_global_object(current_realm.global_object()).expect("the current global is a Window");
        navigator_get_gamepads(cx.vm(), &self.window, &current_window)
            .map_err(|_| dom_exception("SecurityError", "Not allowed to use gamepads"))
    }

    /// https://w3c.github.io/beacon/#sendbeacon-method
    pub(crate) fn send_beacon(
        &self,
        _: &BrandedCallContext<'_>,
        url: UsvString,
        data: Option<BodyInit>,
    ) -> WebIdlResult<bool> {
        let relevant_settings_object = self.settings();
        let realm = relevant_settings_object.realm();

        // 1. Set base to this's relevant settings object's API base URL.
        // NB: This is handled by the encoding_parse_url() call below.

        // 2. Set origin to this's relevant settings object's origin.
        let origin = relevant_settings_object.origin();

        // 3. Set parsedUrl to the result of the URL parser steps with url and base. If the algorithm returns an error, or if parsedUrl's scheme is not "http" or "https", throw a "TypeError" exception and terminate these steps.
        let url = url.as_utf16_string();
        let Some(parsed_url) = relevant_settings_object.encoding_parse_url(url) else {
            return Err(Exception::TypeError(utf16_formatted(
                "Beacon URL {} is invalid.",
                &[url],
            )));
        };
        if parsed_url.scheme() != "http" && parsed_url.scheme() != "https" {
            return Err(Exception::TypeError(utf16_formatted(
                "Beacon URL {} must be either http:// or https://.",
                &[url],
            )));
        }

        // 4. Let headerList be an empty list.
        let mut header_list = HeaderList::new();

        // 5. Let corsMode be "no-cors".
        let mut cors_mode = RequestMode::NoCors;

        // 6. If data is not null:
        let mut transmitted_data = None;
        if let Some(data) = &data {
            // 6.1 Set transmittedData and contentType to the result of extracting data's byte stream with the keepalive flag set.
            let body_with_type = extract_body(realm, data, true)?;
            let content_type = body_with_type.r#type;

            // 6.2 If the amount of data that can be queued to be sent by keepalive enabled requests is exceeded by the size of transmittedData (as defined in HTTP-network-or-cache fetch), set the return value to false and terminate these steps.
            // SAFETY: The call has no preconditions.
            let keepalive_maximum_size = unsafe { web_html_beacon_keepalive_maximum_size() };
            if body_with_type
                .body
                .length()
                .is_some_and(|length| length > keepalive_maximum_size)
            {
                return Ok(false);
            }

            // 6.3 If contentType is not null:
            if let Some(content_type) = content_type {
                // Set corsMode to "cors".
                cors_mode = RequestMode::Cors;

                // If contentType value is a CORS-safelisted request-header value for the Content-Type header, set corsMode to "no-cors".
                let content_type = isomorphic_encode(&content_type);
                if is_cors_safelisted_request_header(b"Content-Type", &content_type) {
                    cors_mode = RequestMode::NoCors;
                }

                // Append a Content-Type header with value contentType to headerList.
                header_list.append(Header::new(b"Content-Type".as_slice(), content_type));
            }

            transmitted_data = Some(body_with_type.body);
        }

        // FIXME: 7. Set the return value to true, return the sendBeacon() call, and continue to run the following steps in parallel:
        // 7.1 Let req be a new request, initialized as follows:
        // url: parsedUrl
        let mut req = InfrastructureRequest::new(parsed_url);
        // method: POST
        req.method = b"POST".to_vec();
        // client: this's relevant settings object
        req.client = Some(FetchClient::SettingsObject(relevant_settings_object.clone()));
        // header list: headerList
        req.header_list = Rc::new(RefCell::new(header_list));
        // origin: origin
        req.origin = RequestOrigin::Origin(origin);
        // keepalive: true
        req.keepalive = true;
        // body: transmittedData
        req.body = transmitted_data;
        // mode: corsMode
        req.mode = cors_mode.to_record();
        // credentials mode: include
        req.credentials_mode = CredentialsMode::Include;
        // initiator type: "beacon"
        req.initiator_type = Some(InitiatorType::Beacon);
        // INTEROP: Other browsers make a CORS preflight for a beacon with a non-safelisted Content-Type, but the spec
        //          does not set the unsafe-request flag that main fetch needs to make one. Set it, as fetch() and
        //          XMLHttpRequest do.
        req.unsafe_request = true;

        // 7.2 Fetch req.
        fetch(
            &relevant_settings_object,
            &materialize(&req),
            &FetchAlgorithms {
                body_intent: BodyIntent::DrainAndDiscard,
                process_response_consume_body: None,
            },
            UseParallelQueue::No,
        );

        Ok(true)
    }
}

/// The maximum number of simultaneous touch contacts that the device supports.
pub(crate) fn maximum_touch_points() -> i32 {
    // FIXME: Implement this for touch-capable devices.
    0
}

/// Makes the two strings that a script reads to tell engines apart, and that no navigator attribute covers, follow the
/// engine that the navigator claims to be: the frames of an error's stack are indented and the source text of a
/// built-in function is on a single line if the argument is true, and otherwise the frames are written with an at
/// sign and the source text spans several lines.
#[unsafe(no_mangle)]
pub extern "C" fn web_html_set_source_text_syntaxes(indented_stack_frames_and_single_line_native_functions: bool) {
    if indented_stack_frames_and_single_line_native_functions {
        Vm::set_source_text_syntaxes(StackFrameSyntax::Indented, NativeFunctionSourceSyntax::SingleLine);
    } else {
        Vm::set_source_text_syntaxes(StackFrameSyntax::AtSign, NativeFunctionSourceSyntax::MultiLine);
    }
}
