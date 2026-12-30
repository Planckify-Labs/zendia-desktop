/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Hub wiring for Web Notifications, GeoClue2 Geolocation, permission prompts, persisted engine `Permissions.json`,
//! and device-sharing controls.

use super::{HubTabAdapter, origin_host_display, origin_matches_url_string};
use crate::hub;
use hub_protocol::ipc_types::hub_server::messages as server;
use hub_protocol::{
    Core_GeolocationAuthorization, Core_GeolocationCoordinates, Core_GeolocationError, Core_GeolocationError_Type,
    Gfx_ShareableBitmap, URL_Host, URL_Origin, URL_OriginTuple, URL_URL, Web_Bindings_NotificationDirection,
    Web_NotificationsAPI_NotificationData, Web_Permissions_PermissionName, Web_Permissions_PromptOutcome,
    WebView_CaptureAuthorization, WebView_CaptureDevice, WebView_PermissionDecision, WebView_PermissionPromptKind,
    WebView_PermissionPromptRequest,
};
use libipc_rust::wire::Utf8String;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::Path;
use std::sync::Arc;
use zendia_browser_core::BrowserCore;
use zendia_browser_core::commands::Command;
use zendia_browser_core::geolocation::{
    GeolocationAuthorization, GeolocationErrorKind, GeolocationResponse, create_platform_geolocation_backend,
};
use zendia_browser_core::model::{FaviconImage, TabId};
use zendia_browser_core::notifications::{
    NotificationDelivery, NotificationDirection, WebNotification, create_platform_notification_backend,
};
use zendia_browser_core::permissions::{
    MediaDeviceChoice, PermissionAnswerOutcome, PermissionPrompt, PermissionPromptKind, PermissionPromptStyle,
    load_engine_permissions_json,
};
use zendia_browser_core::site_info::{PermissionState, SitePermissionKind};

/// Maps a core [`PermissionAnswerOutcome`] to the Hub wire enum.
pub(super) fn to_hub_permission_outcome(outcome: PermissionAnswerOutcome) -> Web_Permissions_PromptOutcome {
    match outcome {
        PermissionAnswerOutcome::AllowAlways => Web_Permissions_PromptOutcome::AllowAlways,
        PermissionAnswerOutcome::AllowOnce => Web_Permissions_PromptOutcome::AllowOnce,
        PermissionAnswerOutcome::Block => Web_Permissions_PromptOutcome::Block,
        PermissionAnswerOutcome::Dismissed => Web_Permissions_PromptOutcome::Dismissed,
        PermissionAnswerOutcome::Ignored => Web_Permissions_PromptOutcome::Ignored,
        PermissionAnswerOutcome::Cancelled => Web_Permissions_PromptOutcome::Cancelled,
    }
}

/// Maps Hub's `Web::Permissions::PermissionName` into core's [`PermissionPromptKind`].
pub(super) fn prompt_kind_from_hub(name: Web_Permissions_PermissionName) -> PermissionPromptKind {
    match name {
        Web_Permissions_PermissionName::Notifications => PermissionPromptKind::Notifications,
        Web_Permissions_PermissionName::Geolocation => PermissionPromptKind::Geolocation,
        Web_Permissions_PermissionName::Microphone => PermissionPromptKind::Microphone,
        Web_Permissions_PermissionName::Camera => PermissionPromptKind::Camera,
    }
}

/// Serializes a Hub [`URL_Origin`] into the normalized origin key used by `BrowserModel::site_info`.
pub(super) fn serialize_hub_origin(origin: &URL_Origin) -> String {
    match origin {
        URL_Origin::Tuple(tuple) => {
            let scheme = tuple.scheme.as_ref().and_then(|s| s.as_str().ok()).unwrap_or("");
            if scheme.is_empty() {
                return String::new();
            }
            let host = origin_host_display(origin);
            if host == "this site" || host.is_empty() {
                return String::new();
            }
            format!("{scheme}://{host}")
        }
        URL_Origin::Opaque(_) => String::new(),
    }
}

/// Parses an origin string (`https://example.com`, `http://127.0.0.1:8810`, `http://[::1]:8080`) into a Hub
/// [`URL_Origin`] so Settings can update or revoke permissions even when no tab is currently open on that origin.
pub(super) fn origin_from_string(origin_str: &str) -> Option<URL_Origin> {
    let trimmed = origin_str.trim().trim_end_matches('/');
    let (scheme, rest) = trimmed.split_once("://")?;
    let scheme_lower = scheme.to_ascii_lowercase();
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() {
        return None;
    }

    let (host_str, port) = if let Some(after_bracket) = authority.strip_prefix('[') {
        let (v6, tail) = after_bracket.split_once(']')?;
        let port = tail.strip_prefix(':').and_then(|p| p.parse::<u16>().ok());
        (v6, port)
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        if let Ok(port_num) = p.parse::<u16>() {
            (h, Some(port_num))
        } else {
            (authority, None)
        }
    } else {
        (authority, None)
    };

    if host_str.is_empty() {
        return None;
    }

    let port = match (scheme_lower.as_str(), port) {
        ("http", Some(80)) | ("https", Some(443)) => None,
        (_, other) => other,
    };

    let host = if let Ok(v4) = host_str.parse::<Ipv4Addr>() {
        URL_Host::Ipv4(u32::from(v4))
    } else if let Ok(v6) = host_str.parse::<Ipv6Addr>() {
        URL_Host::Ipv6(v6.octets().to_vec())
    } else {
        URL_Host::Domain(Utf8String::from(host_str.to_ascii_lowercase()))
    };

    Some(URL_Origin::Tuple(URL_OriginTuple {
        scheme: Some(Utf8String::from(scheme_lower)),
        host,
        port,
        domain: None,
    }))
}

/// Enumerates system audio input devices for the microphone permission prompt picker via `cpal`, falling back to a
/// default placeholder when the host audio server is unavailable (e.g. headless Xvfb).
pub(super) fn enumerate_audio_input_devices() -> Vec<MediaDeviceChoice> {
    use cpal::traits::{DeviceTrait, HostTrait};

    let mut out = Vec::new();
    let host = cpal::default_host();
    if let Ok(devices) = host.input_devices() {
        for (idx, device) in devices.enumerate() {
            if let Ok(name) = device.name() {
                let label = name.trim().to_string();
                if !label.is_empty() {
                    out.push(MediaDeviceChoice {
                        id: format!("audio-{idx}:{label}"),
                        label,
                    });
                }
            }
        }
    }
    if out.is_empty() {
        out.push(MediaDeviceChoice {
            id: "default".to_string(),
            label: "Default microphone".to_string(),
        });
    }
    out
}

/// Builds a core [`PermissionPrompt`] from a Hub `ViewRequestPermission` payload.
pub(super) fn build_core_permission_prompt(
    view_id: u64,
    answer_id: u64,
    request: &WebView_PermissionPromptRequest,
    tab_id: Option<TabId>,
    is_private: bool,
    is_dictation: bool,
) -> PermissionPrompt {
    let kind = prompt_kind_from_hub(request.name);
    let style = match request.kind {
        WebView_PermissionPromptKind::Question => PermissionPromptStyle::Question,
        WebView_PermissionPromptKind::SystemDeniedNotice => PermissionPromptStyle::SystemDeniedNotice,
    };
    let origin = serialize_hub_origin(&request.top_level_origin);
    let host_label = if request.is_file {
        "this local file".to_string()
    } else {
        origin_host_display(&request.top_level_origin)
    };
    // The engine lists the cameras and microphones the page may be given; the user picks one in the prompt.
    let engine_devices: Vec<MediaDeviceChoice> = request
        .devices
        .iter()
        .map(|device| MediaDeviceChoice {
            id: String::from_utf8_lossy(&device.id.0).into_owned(),
            label: device.label.as_str().unwrap_or_default().to_string(),
        })
        .collect();
    let default_device = request
        .devices
        .iter()
        .find(|device| device.is_default)
        .map(|device| String::from_utf8_lossy(&device.id.0).into_owned());
    let is_question = style == PermissionPromptStyle::Question;
    let audio_devices = if kind == PermissionPromptKind::Microphone && is_question {
        if engine_devices.is_empty() {
            enumerate_audio_input_devices()
        } else {
            engine_devices.clone()
        }
    } else {
        Vec::new()
    };
    let video_devices = if matches!(
        kind,
        PermissionPromptKind::Camera | PermissionPromptKind::CameraAndMicrophone
    ) && is_question
    {
        engine_devices
    } else {
        Vec::new()
    };
    let selected_audio_device = (!audio_devices.is_empty())
        .then(|| {
            default_device
                .clone()
                .filter(|id| audio_devices.iter().any(|d| &d.id == id))
        })
        .flatten()
        .or_else(|| audio_devices.first().map(|d| d.id.clone()));
    let selected_video_device = (!video_devices.is_empty())
        .then(|| {
            default_device
                .clone()
                .filter(|id| video_devices.iter().any(|d| &d.id == id))
        })
        .flatten()
        .or_else(|| video_devices.first().map(|d| d.id.clone()));

    PermissionPrompt {
        answer_id,
        view_id,
        tab_id,
        origin,
        host_label,
        kind,
        style,
        is_file: request.is_file,
        is_private,
        show_os_hint: request.show_os_hint,
        is_dictation,
        open: true,
        quiet_post_prompt: false,
        remember: false,
        audio_devices,
        selected_audio_device,
        video_devices,
        selected_video_device,
        screen_sources: Vec::new(),
        selected_screen_source: None,
        shown_reported: false,
        detail: None,
    }
}

fn to_hub_geo_error_type(kind: GeolocationErrorKind) -> Core_GeolocationError_Type {
    match kind {
        GeolocationErrorKind::PermissionDenied => Core_GeolocationError_Type::PermissionDenied,
        GeolocationErrorKind::PositionUnavailable => Core_GeolocationError_Type::PositionUnavailable,
        GeolocationErrorKind::Timeout => Core_GeolocationError_Type::Timeout,
    }
}

fn to_hub_geo_authorization(auth: GeolocationAuthorization) -> Core_GeolocationAuthorization {
    match auth {
        GeolocationAuthorization::NotDetermined => Core_GeolocationAuthorization::NotDetermined,
        GeolocationAuthorization::Authorized => Core_GeolocationAuthorization::Authorized,
        GeolocationAuthorization::Denied => Core_GeolocationAuthorization::Denied,
        GeolocationAuthorization::Unknown => Core_GeolocationAuthorization::Unknown,
    }
}

impl HubTabAdapter {
    /// Installs the platform notification backend (`org.freedesktop.Notifications` on Linux) on the core and wires
    /// daemon click/close signals back into `StubBackend`.
    pub fn start_notification_backend(&self) {
        let core = Arc::clone(&self.core);
        let backend = create_platform_notification_backend(Arc::new(move |event| {
            core.feed_notification_backend_event(event);
        }));
        self.core.set_notification_backend(backend);
    }

    /// Starts the platform geolocation backend (`org.freedesktop.GeoClue2` on Linux) and routes position/error replies
    /// straight to Hub.
    pub fn start_geolocation_backend(&self) {
        let backend = create_platform_geolocation_backend();
        backend.start(Arc::new(|response| match response {
            GeolocationResponse::Position { id, coordinates } => {
                hub::connection().post_or_log(server::GeolocationPosition {
                    id,
                    coordinates: Core_GeolocationCoordinates {
                        latitude: coordinates.latitude,
                        longitude: coordinates.longitude,
                        accuracy: coordinates.accuracy,
                        altitude: coordinates.altitude,
                        altitude_accuracy: coordinates.altitude_accuracy,
                        heading: coordinates.heading,
                        speed: coordinates.speed,
                    },
                });
            }
            GeolocationResponse::Error { id, error } => {
                hub::connection().post_or_log(server::GeolocationError {
                    id,
                    error: Core_GeolocationError {
                        r#type: to_hub_geo_error_type(error.kind),
                        message: Utf8String::from(error.message),
                    },
                });
            }
            GeolocationResponse::AuthorizationChanged(auth) => {
                hub::connection().post_or_log(server::GeolocationAuthorizationChanged {
                    authorization: to_hub_geo_authorization(auth),
                });
            }
        }));
        let available = backend.is_available();
        *self.geolocation.lock().unwrap_or_else(|error| error.into_inner()) = Some(backend);
        // Upstream Services/Hub/main.cpp constructs Application (which runs update_permission_defaults() while
        // Core::GeolocationProvider::is_available() still returns false) BEFORE registering GeolocationProviderInUI,
        // leaving m_geolocation_default stuck at Denied. Bouncing the geolocation setting policy once refreshes
        // Hub's PermissionManager default to Prompt now that ui_has_location_source() is active.
        if available && !crate::hub::startup().settings.permission_defaults.block_new_location {
            self.set_permission_policy_via_hub(SitePermissionKind::Location, true);
            self.set_permission_policy_via_hub(SitePermissionKind::Location, false);
        }
    }

    /// Reads Ladybird's persisted `<config_directory>/Permissions.json` on startup so Settings → Privacy & Permissions
    /// and the Site Data Panel reflect prior sessions immediately.
    pub fn load_persisted_engine_permissions(&self, config_directory: &Path) {
        let path = config_directory.join("Permissions.json");
        let rows = load_engine_permissions_json(&path);
        self.core.feed_engine_persisted_permissions(&rows);
    }

    /// Records the mapping from a WebContent `page_id` to its Hub `view_id` (from `ViewInstallBackingStores`).
    pub fn record_page_view(&self, page_id: u64, view_id: u64) {
        self.page_to_view
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(page_id, view_id);
    }

    /// Records a user interaction (click or key press) on `view_id` so notification permission prompts requested
    /// shortly afterward open immediately instead of folding to the quiet waiting icon.
    pub fn on_view_user_interaction(&self, view_id: u64) {
        if self.is_auxiliary_view(view_id) {
            if self
                .agent_ui_views
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .contains_key(&view_id)
            {
                self.agent_ui_last_interaction
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .insert(view_id, std::time::Instant::now());
            }
            return;
        }
        let tab_id = self.tab_id_for_view(view_id);
        self.core.feed_tab_user_interaction(tab_id);
    }

    fn resolve_notification_tab_id(&self, page_id: u64, attribution: &str) -> Option<TabId> {
        let mapped_view = self
            .page_to_view
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(&page_id)
            .copied();
        if let Some(view_id) = mapped_view {
            let tab_id = self.tab_id_for_view(view_id);
            if self.core.model().tab(tab_id).is_some() {
                return Some(tab_id);
            }
        }
        let attr = attribution.trim();
        if !attr.is_empty() {
            let model = self.core.model();
            if let Some(tab) = model
                .tabs
                .iter()
                .find(|t| t.url.contains(attr) || zendia_browser_core::site_info::origin_for_url(&t.url).contains(attr))
            {
                return Some(tab.id);
            }
        }
        None
    }

    /// Handles Hub's `NotificationShow` message.
    pub fn on_notification_show(
        &self,
        id: u64,
        page_id: u64,
        replaces: Option<u64>,
        data: Web_NotificationsAPI_NotificationData,
        attribution: String,
        icon: Option<Gfx_ShareableBitmap>,
    ) {
        let icon_image = icon
            .and_then(|bitmap| bitmap.0)
            .and_then(|bitmap| crate::frames::read_bitmap_as_rgba(&bitmap))
            .and_then(|(w, h, rgba)| FaviconImage::new(w, h, rgba));
        let tab_id = self.resolve_notification_tab_id(page_id, &attribution);
        let direction = match data.direction {
            Web_Bindings_NotificationDirection::Auto => NotificationDirection::Auto,
            Web_Bindings_NotificationDirection::Ltr => NotificationDirection::Ltr,
            Web_Bindings_NotificationDirection::Rtl => NotificationDirection::Rtl,
        };
        let notification = WebNotification {
            id,
            page_id,
            tab_id,
            replaces,
            attribution,
            title: data.title.to_string_lossy(),
            body: data.body.to_string_lossy(),
            tag: data.tag.to_string_lossy(),
            language: data.language.to_string_lossy(),
            direction,
            silent: data.silent,
            require_interaction: data.require_interaction,
            renotify: data.renotify,
            icon: icon_image,
            buttons: Vec::new(),
            delivery: NotificationDelivery::System,
        };
        self.core.feed_notification_show(notification);
    }

    /// Handles Hub's `NotificationClose` message.
    pub fn on_notification_close(&self, id: u64) {
        self.core.feed_notification_close(id);
    }

    /// Handles Hub's `AppFocusViewFromNotification` message (activates the tab, switches to its space, focuses window).
    pub fn on_app_focus_view_from_notification(&self, view_id: u64) {
        let tab_id = self.tab_id_for_view(view_id);
        let _ = self.core.invoke(Command::NotificationFocusTab { tab_id });
    }

    /// Handles Hub's `AppOpenUrlInNewTabFromNotification` message when the originating tab has closed.
    pub fn on_app_open_url_in_new_tab_from_notification(&self, url: URL_URL, source_view_id: Option<u64>) {
        let after = source_view_id.map(|vid| self.tab_id_for_view(vid));
        let _ = self.core.invoke(Command::NotificationOpenUrl {
            url: url.as_str().to_string(),
            after,
        });
    }

    /// Handles Hub's `GeolocationStart` message.
    pub fn on_geolocation_start(&self) {
        let has_backend = self
            .geolocation
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_some();
        if !has_backend {
            self.start_geolocation_backend();
        }
    }

    /// Handles Hub's `GeolocationRequestPosition` message.
    pub fn on_geolocation_request_position(&self, id: u64) {
        let backend = self
            .geolocation
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        if let Some(backend) = backend {
            backend.request_position(id);
        }
    }

    /// Handles Hub's `GeolocationCancelPositionRequest` message.
    pub fn on_geolocation_cancel_position_request(&self, id: u64) {
        let backend = self
            .geolocation
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        if let Some(backend) = backend {
            backend.cancel_position_request(id);
        }
    }

    /// Handles Hub's `GeolocationStartWatching` message.
    pub fn on_geolocation_start_watching(&self, id: u64) {
        let backend = self
            .geolocation
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        if let Some(backend) = backend {
            backend.start_watching(id);
        }
    }

    /// Handles Hub's `GeolocationStopWatching` message.
    pub fn on_geolocation_stop_watching(&self, id: u64) {
        let backend = self
            .geolocation
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        if let Some(backend) = backend {
            backend.stop_watching(id);
        }
    }

    /// Handles Hub's `CaptureRequestAuthorization` message: re-checks OS-level capture privacy (Windows Privacy
    /// Settings; on Linux desktop audio/video servers grant directly) and notifies Hub.
    pub fn on_capture_request_authorization(&self, device: WebView_CaptureDevice) {
        #[cfg(target_os = "linux")]
        if device == WebView_CaptureDevice::Camera && zendia_browser_core::permissions::is_running_in_flatpak() {
            let _ = std::thread::Builder::new()
                .name("zendia-camera-portal".into())
                .spawn(
                    move || match zendia_browser_core::screen_capture::open_camera_portal_remote() {
                        Ok(fd) => {
                            zendia_browser_core::permissions::set_flatpak_camera_permission(true);
                            hub::connection().post_or_log(server::ZendiaSetCameraPortalFd {
                                pipewire_remote: libipc_rust::wire::File(fd),
                            });
                            hub::connection().post_or_log(server::CaptureAuthorizationChanged {
                                device: WebView_CaptureDevice::Camera,
                                authorization: WebView_CaptureAuthorization::Authorized,
                            });
                        }
                        Err(err) => {
                            eprintln!("zendia: Flatpak camera portal refused/unavailable: {err:?}");
                            zendia_browser_core::permissions::set_flatpak_camera_permission(false);
                            hub::connection().post_or_log(server::CaptureAuthorizationChanged {
                                device: WebView_CaptureDevice::Camera,
                                authorization: WebView_CaptureAuthorization::Denied,
                            });
                        }
                    },
                );
            return;
        }

        let kind = match device {
            WebView_CaptureDevice::Camera => zendia_browser_core::permissions::OsCaptureKind::Camera,
            WebView_CaptureDevice::Microphone => zendia_browser_core::permissions::OsCaptureKind::Microphone,
        };
        let authorization = match zendia_browser_core::permissions::check_os_capture_permission(kind) {
            zendia_browser_core::permissions::OsCapturePermission::Authorized => {
                WebView_CaptureAuthorization::Authorized
            }
            zendia_browser_core::permissions::OsCapturePermission::Denied => WebView_CaptureAuthorization::Denied,
            zendia_browser_core::permissions::OsCapturePermission::NotDetermined => {
                WebView_CaptureAuthorization::NotDetermined
            }
        };
        hub::connection().post_or_log(server::CaptureAuthorizationChanged { device, authorization });
    }

    /// Sends a per-site permission update to Hub, falling back to any open non-private view if no tab is currently
    /// visiting `origin_str` so Settings changes always persist to Ladybird's `Permissions.json`.
    pub(super) fn set_site_permission_via_hub(
        &self,
        origin_str: &str,
        permission: SitePermissionKind,
        state: PermissionState,
    ) {
        let name = match permission {
            SitePermissionKind::Camera => Web_Permissions_PermissionName::Camera,
            SitePermissionKind::Microphone => Web_Permissions_PermissionName::Microphone,
            SitePermissionKind::Location => Web_Permissions_PermissionName::Geolocation,
            SitePermissionKind::Notifications => Web_Permissions_PermissionName::Notifications,
            _ => return,
        };
        let decision = match state {
            PermissionState::Allow => Some(WebView_PermissionDecision::Allow),
            PermissionState::Block => Some(WebView_PermissionDecision::Block),
            _ => None,
        };

        let target = {
            let media = self.view_media.lock().unwrap_or_else(|error| error.into_inner());
            media
                .iter()
                .find_map(|(&vid, info)| {
                    let origin = info.permission_origin.as_ref()?;
                    origin_matches_url_string(origin, origin_str).then(|| (vid, origin.clone()))
                })
                .or_else(|| {
                    // No open tab is on `origin_str`: parse the origin and route through any open non-private tab view
                    // so Hub updates the shared normal session's `PermissionManager` and persists `Permissions.json`.
                    let parsed = origin_from_string(origin_str)?;
                    let model = self.core.model();
                    let vid = model
                        .tabs
                        .iter()
                        .find(|t| !model.private_tabs.contains(&t.id) && t.view_id.is_some())
                        .and_then(|t| t.view_id)?;
                    Some((vid, parsed))
                })
        };

        if let Some((view_id, origin)) = target {
            hub::connection().post_or_log(server::ViewSetSitePermission {
                view_id,
                origin,
                name,
                decision,
            });
        }
    }

    /// Updates a global permission default policy (`"block"` vs `"ask"`) in Ladybird's settings JSON.
    pub(super) fn set_permission_policy_via_hub(&self, permission: SitePermissionKind, block_new: bool) {
        if permission == SitePermissionKind::Autoplay {
            let policy = if block_new {
                "block-audio"
            } else {
                "allow-audio-and-video"
            };
            self.post_settings_change(serde_json::json!({ "autoplay": { "policy": policy } }));
            return;
        }
        let section = match permission {
            SitePermissionKind::Notifications => "notifications",
            SitePermissionKind::Location => "geolocation",
            SitePermissionKind::Microphone => "microphone",
            SitePermissionKind::Camera => "camera",
            _ => return,
        };
        let policy = if block_new { "block" } else { "ask" };
        self.post_settings_change(serde_json::json!({ section: { "policy": policy } }));
    }

    /// Stops live device capture on `tab_id` by resetting its active Microphone/Camera grants and closing any screen
    /// sharing session on the view.
    pub(super) fn stop_tab_device_sharing_via_hub(&self, tab_id: TabId) {
        let Ok(view_id) = self.view_id_for_tab(tab_id, "sharing.stop") else {
            return;
        };
        self.stop_display_capture_of_view(view_id);
        let origin = {
            let media = self.view_media.lock().unwrap_or_else(|error| error.into_inner());
            media.get(&view_id).and_then(|m| m.permission_origin.clone())
        };
        if let Some(origin) = origin {
            for name in [
                Web_Permissions_PermissionName::Microphone,
                Web_Permissions_PermissionName::Camera,
            ] {
                hub::connection().post_or_log(server::ViewSetSitePermission {
                    view_id,
                    origin: origin.clone(),
                    name,
                    decision: None,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_domain_ipv4_and_ipv6_origins_for_settings_updates() {
        let domain = origin_from_string("https://Example.COM:443/").unwrap();
        assert_eq!(serialize_hub_origin(&domain), "https://example.com");

        let ipv4 = origin_from_string("http://127.0.0.1:8810").unwrap();
        assert_eq!(serialize_hub_origin(&ipv4), "http://127.0.0.1:8810");

        let ipv6 = origin_from_string("http://[::1]:8080").unwrap();
        assert_eq!(serialize_hub_origin(&ipv6), "http://[::1]:8080");
    }
}
