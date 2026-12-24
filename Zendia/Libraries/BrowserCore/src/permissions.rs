/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Permission prompts, global permission defaults, and active camera/microphone/screen/location "in use" sharing
//! state.
//!
//! Rules, texts, and timings match Firefox 160 (`PermissionUI.sys.mjs`, `browser.properties`, `webrtcIndicator.ftl`,
//! `webrtcUI.sys.mjs`) and Zen (`ZenMediaController.sys.mjs`).

use crate::model::TabId;
use crate::site_info::{PermissionState, SitePermissionKind, origin_for_url};
use std::path::Path;
use std::time::Duration;

/// Window during which a user click or key press inside a page counts as transient user activation for showing a
/// notification permission prompt immediately rather than folding it to a waiting icon (`dom.user_activation.transient.timeout`).
pub const NOTIFICATION_USER_ACTIVATION_WINDOW: Duration = Duration::from_secs(5);

/// Permission prompt category requested by a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PermissionPromptKind {
    Notifications,
    Geolocation,
    Microphone,
    Camera,
    CameraAndMicrophone,
    ScreenShare,
    /// A site asks to open links of a scheme (`navigator.registerProtocolHandler`); `detail` is the scheme.
    ProtocolHandler,
    /// A site embedded in another asks for its cookies there (`document.requestStorageAccess`); `detail` is the
    /// embedded site's host, `host_label` the top-level site's.
    StorageAccess,
    /// A site asks to store data in persistent storage (`navigator.storage.persist()`).
    PersistentStorage,
}

impl PermissionPromptKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Notifications => "notifications",
            Self::Geolocation => "geolocation",
            Self::Microphone => "microphone",
            Self::Camera => "camera",
            Self::CameraAndMicrophone => "camera_and_microphone",
            Self::ScreenShare => "screen_share",
            Self::ProtocolHandler => "protocol_handler",
            Self::StorageAccess => "storage_access",
            Self::PersistentStorage => "persistent_storage",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "notifications" | "notification" | "desktop_notification" => Some(Self::Notifications),
            "geolocation" | "location" | "geo" => Some(Self::Geolocation),
            "microphone" | "mic" => Some(Self::Microphone),
            "camera" => Some(Self::Camera),
            "camera_and_microphone" | "camera_microphone" => Some(Self::CameraAndMicrophone),
            "screen_share" | "screen" => Some(Self::ScreenShare),
            "protocol_handler" | "register_protocol_handler" => Some(Self::ProtocolHandler),
            "storage_access" => Some(Self::StorageAccess),
            "persistent_storage" => Some(Self::PersistentStorage),
            _ => None,
        }
    }

    /// The site permission kind(s) corresponding to this prompt.
    pub fn site_permission_kinds(self) -> &'static [SitePermissionKind] {
        match self {
            Self::Notifications => &[SitePermissionKind::Notifications],
            Self::Geolocation => &[SitePermissionKind::Location],
            Self::Microphone => &[SitePermissionKind::Microphone],
            Self::Camera => &[SitePermissionKind::Camera],
            Self::CameraAndMicrophone => &[SitePermissionKind::Camera, SitePermissionKind::Microphone],
            Self::ScreenShare => &[SitePermissionKind::ScreenShare],
            Self::ProtocolHandler => &[SitePermissionKind::RegisterProtocolHandler],
            // NB: Kept per embedded site under the top-level site (`SiteInfo::storage_access`), not as one decision.
            Self::StorageAccess => &[],
            Self::PersistentStorage => &[SitePermissionKind::PersistentStorage],
        }
    }

    /// Interface icon meaning from `IconGuide.md`.
    pub fn icon(self) -> &'static str {
        match self {
            Self::Notifications => "notifications",
            Self::Geolocation => "location",
            Self::Microphone => "microphone",
            Self::Camera | Self::CameraAndMicrophone => "camera",
            Self::ScreenShare => "screen-share",
            Self::ProtocolHandler => "open-app",
            Self::StorageAccess => "cookies",
            Self::PersistentStorage => "storage",
        }
    }

    /// Tooltip for the waiting icon in the address bar (`browser.ftl` `urlbar-*-notification-anchor`).
    pub fn waiting_tooltip(self) -> &'static str {
        match self {
            Self::Notifications => "Change whether you can receive notifications from the site",
            Self::Geolocation => "Open location request panel",
            Self::Microphone => "Manage sharing your microphone with the site",
            Self::Camera | Self::CameraAndMicrophone => "Manage sharing your camera and/or microphone with the site",
            Self::ScreenShare => "Manage sharing your windows or screen with the site",
            Self::ProtocolHandler => "Choose whether the site opens links of this kind",
            Self::StorageAccess => "Manage the embedded site's access to its cookies",
            Self::PersistentStorage => "Manage whether the site can store data in persistent storage",
        }
    }
}

/// Whether a permission prompt is asking the user for a decision or telling them the OS denies the feature.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PermissionPromptStyle {
    #[default]
    Question,
    SystemDeniedNotice,
}

/// One selectable device or capture source shown in a camera, microphone, or screen-sharing permission prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaDeviceChoice {
    pub id: String,
    pub label: String,
}

/// Active or waiting permission prompt owned by the browser core.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionPrompt {
    /// Engine answer identifier (`ViewRequestPermission::answer_id`) or synthetic id in tests/gallery.
    pub answer_id: u64,
    /// Hub view identifier backing the requesting document.
    pub view_id: u64,
    /// Tab identifier when the view is a browser tab (`None` for dictation or auxiliary panels).
    pub tab_id: Option<TabId>,
    /// Normalized origin key (`https://example.com`).
    pub origin: String,
    /// Display host or `"this local file"` / `"this page"`.
    pub host_label: String,
    pub kind: PermissionPromptKind,
    pub style: PermissionPromptStyle,
    pub is_file: bool,
    /// Private browsing tabs never offer "Remember this decision" and never persist grants across sessions.
    pub is_private: bool,
    pub show_os_hint: bool,
    pub is_dictation: bool,
    /// `true` when the doorhanger popup is currently open; `false` when waiting quietly as an address bar icon.
    pub open: bool,
    /// `true` when this notification prompt arrived without user interaction (`DesktopNotificationPermissionPrompt`
    /// post-prompt waiting icon).
    pub quiet_post_prompt: bool,
    /// Whether the `"Remember this decision"` checkbox is currently checked (always false when hidden).
    pub remember: bool,
    pub audio_devices: Vec<MediaDeviceChoice>,
    pub selected_audio_device: Option<String>,
    pub video_devices: Vec<MediaDeviceChoice>,
    pub selected_video_device: Option<String>,
    pub screen_sources: Vec<MediaDeviceChoice>,
    pub selected_screen_source: Option<String>,
    pub shown_reported: bool,
    /// What the kind names besides the site: the scheme of a protocol handler, the embedded site of storage access.
    pub detail: Option<String>,
}

impl PermissionPrompt {
    /// Exact prompt headline matching Firefox's `browser.properties` and `webrtcIndicator.ftl`.
    pub fn message(&self) -> String {
        if self.style == PermissionPromptStyle::SystemDeniedNotice {
            return match self.kind {
                PermissionPromptKind::Microphone => "Zendia can\u{2019}t use your microphone".to_string(),
                PermissionPromptKind::Camera => "Zendia can\u{2019}t use your camera".to_string(),
                PermissionPromptKind::CameraAndMicrophone => {
                    "Zendia can\u{2019}t use your camera and microphone".to_string()
                }
                PermissionPromptKind::Geolocation => "Zendia can\u{2019}t access your location".to_string(),
                PermissionPromptKind::Notifications => "Zendia can\u{2019}t send notifications".to_string(),
                PermissionPromptKind::ScreenShare => "Zendia can\u{2019}t share your screen".to_string(),
                PermissionPromptKind::ProtocolHandler
                | PermissionPromptKind::StorageAccess
                | PermissionPromptKind::PersistentStorage => String::new(),
            };
        }

        if self.is_file {
            return match self.kind {
                PermissionPromptKind::Notifications => "Allow this local file to send notifications?".to_string(),
                PermissionPromptKind::Geolocation => "Allow this local file to access your location?".to_string(),
                PermissionPromptKind::Microphone => "Allow this local file to use your microphone?".to_string(),
                PermissionPromptKind::Camera => "Allow this local file to use your camera?".to_string(),
                PermissionPromptKind::CameraAndMicrophone => {
                    "Allow this local file to use your camera and microphone?".to_string()
                }
                PermissionPromptKind::ScreenShare => "Allow this local file to see your screen?".to_string(),
                PermissionPromptKind::ProtocolHandler
                | PermissionPromptKind::StorageAccess
                | PermissionPromptKind::PersistentStorage => String::new(),
            };
        }

        let host = if self.host_label.is_empty() {
            "this site"
        } else {
            self.host_label.as_str()
        };
        match self.kind {
            PermissionPromptKind::Notifications => format!("Allow {host} to send notifications?"),
            PermissionPromptKind::Geolocation => format!("Allow {host} to access your location?"),
            PermissionPromptKind::Microphone => format!("Allow {host} to use your microphone?"),
            PermissionPromptKind::Camera => format!("Allow {host} to use your camera?"),
            PermissionPromptKind::CameraAndMicrophone => {
                format!("Allow {host} to use your camera and microphone?")
            }
            PermissionPromptKind::ScreenShare => format!("Allow {host} to see your screen?"),
            // Firefox's `protocol.handler.add.message`-style infobar text (`WebProtocolHandlerRegistrar`).
            PermissionPromptKind::ProtocolHandler => format!(
                "Add {host} as an application for {} links?",
                crate::protocol_handlers::scheme_label(self.detail.as_deref().unwrap_or_default())
            ),
            // Firefox's `storage-access.message` (`browser.ftl`).
            PermissionPromptKind::StorageAccess => format!(
                "Allow {} to use its cookies on {host}?",
                self.detail.as_deref().unwrap_or("this site")
            ),
            PermissionPromptKind::PersistentStorage => {
                format!("Allow {host} to store data in persistent storage?")
            }
        }
    }

    /// Optional secondary hint text shown under the headline.
    pub fn hint_text(&self) -> Option<String> {
        if self.style == PermissionPromptStyle::SystemDeniedNotice {
            let feature = match self.kind {
                PermissionPromptKind::Microphone => "microphone",
                PermissionPromptKind::Camera => "camera",
                PermissionPromptKind::CameraAndMicrophone => "camera and microphone",
                PermissionPromptKind::Geolocation => "location",
                PermissionPromptKind::Notifications => "notification",
                PermissionPromptKind::ScreenShare => "screen sharing",
                PermissionPromptKind::ProtocolHandler
                | PermissionPromptKind::StorageAccess
                | PermissionPromptKind::PersistentStorage => "",
            };
            return Some(format!("Grant Zendia {feature} permission in system settings."));
        }
        if self.is_dictation {
            return Some("Used for agent chat speech-to-text dictation.".to_string());
        }
        if self.kind == PermissionPromptKind::ScreenShare {
            return Some(
                "Only share screens with sites you trust. Sharing can allow deceptive sites to browse as you and steal your private data."
                    .to_string(),
            );
        }
        if self.kind == PermissionPromptKind::StorageAccess {
            return Some(format!(
                "You may want to block access if it\u{2019}s not clear why {} needs this data.",
                self.detail.as_deref().unwrap_or("this site")
            ));
        }
        if self.kind == PermissionPromptKind::PersistentStorage {
            return Some("This site will be able to keep offline data until you choose to clear it.".to_string());
        }
        if self.show_os_hint {
            return Some("The system will ask you to grant this permission to Zendia.".to_string());
        }
        if self.is_private && self.kind != PermissionPromptKind::Notifications {
            return Some("Decisions in private tabs are not remembered after you close them.".to_string());
        }
        None
    }

    /// Whether the `"Remember this decision"` checkbox is shown (`PermissionUI.sys.mjs`).
    ///
    /// - Hidden in private tabs (`!PrivateBrowsingUtils.isWindowPrivate`)
    /// - Hidden for `SystemDeniedNotice`
    /// - Hidden for `Notifications` (Allow and Always Block are direct persistent choices in Firefox)
    /// - Hidden for `ScreenShare` (Firefox never allows permanent screen sharing)
    /// - Shown for `Geolocation`, `Microphone`, `Camera`, `CameraAndMicrophone` in normal tabs
    pub fn shows_remember_checkbox(&self) -> bool {
        if self.is_private || self.style == PermissionPromptStyle::SystemDeniedNotice {
            return false;
        }
        // NB: Adding a protocol handler is its own lasting choice; storage access is always remembered, as Firefox
        //     keeps its grants.
        !matches!(
            self.kind,
            PermissionPromptKind::Notifications
                | PermissionPromptKind::ScreenShare
                | PermissionPromptKind::ProtocolHandler
                | PermissionPromptKind::StorageAccess
                | PermissionPromptKind::PersistentStorage
        )
    }

    /// Checkbox label matching `browser.properties` (`geolocation.remember`) and `webrtcIndicator.ftl`.
    pub fn remember_label(&self) -> &'static str {
        "Remember this decision"
    }

    /// Primary button label.
    pub fn allow_label(&self) -> &'static str {
        if self.style == PermissionPromptStyle::SystemDeniedNotice {
            "OK"
        } else if self.kind == PermissionPromptKind::ProtocolHandler {
            "Add Application"
        } else {
            "Allow"
        }
    }

    /// Secondary (deny) button label (`webNotifications.alwaysBlock` vs `webNotifications.block` in private tabs).
    pub fn block_label(&self) -> &'static str {
        match self.kind {
            PermissionPromptKind::Notifications if !self.is_private => "Always Block",
            PermissionPromptKind::ProtocolHandler => "Not Now",
            _ => "Block",
        }
    }
}

/// User action taken on a [`PermissionPrompt`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionDecisionAction {
    Allow,
    Block,
    Dismiss,
}

impl PermissionDecisionAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Block => "block",
            Self::Dismiss => "dismiss",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "allow" | "ok" | "accept" => Some(Self::Allow),
            "block" | "deny" | "always_block" => Some(Self::Block),
            "dismiss" | "not_now" | "cancel" | "close" => Some(Self::Dismiss),
            _ => None,
        }
    }
}

/// Wire-neutral outcome sent back to the engine (`Web::Permissions::PromptOutcome`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionAnswerOutcome {
    AllowAlways,
    AllowOnce,
    Block,
    Dismissed,
    Ignored,
    Cancelled,
}

/// Whether a newly arriving permission prompt should open immediately or wait quietly as an address bar icon.
///
/// Matches Firefox's `DesktopNotificationPermissionPrompt` (`dom.webnotifications.requireuserinteraction` +
/// `permissions.desktop-notification.postPrompt.enabled`): notification prompts without recent user interaction
/// fold to a waiting icon in the address bar until the user clicks it.
pub fn should_open_prompt_immediately(
    kind: PermissionPromptKind,
    require_user_interaction: bool,
    had_recent_interaction: bool,
    is_dictation: bool,
) -> bool {
    if is_dictation {
        return true;
    }
    if kind == PermissionPromptKind::Notifications && require_user_interaction {
        return had_recent_interaction;
    }
    true
}

/// Resolves the engine [`PermissionAnswerOutcome`] for `action` on `prompt` following Firefox's persistence rules.
pub fn resolve_permission_outcome(
    prompt: &PermissionPrompt,
    action: PermissionDecisionAction,
    remember: bool,
) -> PermissionAnswerOutcome {
    if prompt.style == PermissionPromptStyle::SystemDeniedNotice {
        return PermissionAnswerOutcome::Dismissed;
    }
    match action {
        PermissionDecisionAction::Dismiss => PermissionAnswerOutcome::Dismissed,
        PermissionDecisionAction::Allow => match prompt.kind {
            // Notifications have no one-time grant in the engine (a grant that expired on tab switch would break
            // background notifications); private sessions keep Allow in memory without persisting to disk.
            PermissionPromptKind::Notifications => PermissionAnswerOutcome::AllowAlways,
            // Screen sharing is never permanently granted.
            PermissionPromptKind::ScreenShare => PermissionAnswerOutcome::AllowOnce,
            PermissionPromptKind::ProtocolHandler
            | PermissionPromptKind::StorageAccess
            | PermissionPromptKind::PersistentStorage => PermissionAnswerOutcome::AllowAlways,
            PermissionPromptKind::Geolocation
            | PermissionPromptKind::Microphone
            | PermissionPromptKind::Camera
            | PermissionPromptKind::CameraAndMicrophone => {
                if remember && !prompt.is_private {
                    PermissionAnswerOutcome::AllowAlways
                } else {
                    PermissionAnswerOutcome::AllowOnce
                }
            }
        },
        PermissionDecisionAction::Block => match prompt.kind {
            PermissionPromptKind::Notifications => PermissionAnswerOutcome::Block,
            // "Not Now": nothing is kept.
            PermissionPromptKind::ProtocolHandler => PermissionAnswerOutcome::Dismissed,
            PermissionPromptKind::StorageAccess | PermissionPromptKind::PersistentStorage => {
                if prompt.is_private {
                    PermissionAnswerOutcome::Dismissed
                } else {
                    PermissionAnswerOutcome::Block
                }
            }
            PermissionPromptKind::ScreenShare => {
                if prompt.is_private {
                    PermissionAnswerOutcome::Dismissed
                } else {
                    PermissionAnswerOutcome::Block
                }
            }
            PermissionPromptKind::Geolocation
            | PermissionPromptKind::Microphone
            | PermissionPromptKind::Camera
            | PermissionPromptKind::CameraAndMicrophone => {
                if remember && !prompt.is_private {
                    PermissionAnswerOutcome::Block
                } else {
                    // Temporary refusal for this request: does not persist a permanent Block entry.
                    PermissionAnswerOutcome::Dismissed
                }
            }
        },
    }
}

/// Global default policies for new permission requests (synced with Ladybird's settings JSON where supported).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PermissionDefaults {
    pub block_new_notifications: bool,
    pub block_new_location: bool,
    pub block_new_microphone: bool,
    pub block_new_camera: bool,
    pub block_new_autoplay: bool,
}

impl PermissionDefaults {
    pub fn blocks_new(self, kind: SitePermissionKind) -> bool {
        match kind {
            SitePermissionKind::Notifications => self.block_new_notifications,
            SitePermissionKind::Location => self.block_new_location,
            SitePermissionKind::Microphone => self.block_new_microphone,
            SitePermissionKind::Camera => self.block_new_camera,
            SitePermissionKind::Autoplay => self.block_new_autoplay,
            _ => false,
        }
    }

    pub fn set_blocks_new(&mut self, kind: SitePermissionKind, block: bool) -> bool {
        let slot = match kind {
            SitePermissionKind::Notifications => &mut self.block_new_notifications,
            SitePermissionKind::Location => &mut self.block_new_location,
            SitePermissionKind::Microphone => &mut self.block_new_microphone,
            SitePermissionKind::Camera => &mut self.block_new_camera,
            SitePermissionKind::Autoplay => &mut self.block_new_autoplay,
            _ => return false,
        };
        if *slot == block {
            return false;
        }
        *slot = block;
        true
    }
}

/// Live device and location "in use" state for a single tab.
///
/// Feeds:
/// - the separate sidebar sharing card (`camera`, `microphone`, `screen`), always visible while active
/// - the address bar and tab row "in use" indicators (`screen` > `camera` > `microphone` > `location`)
/// - `SiteInfo::in_use` in the Site Data Panel
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabSharingState {
    pub tab_id: TabId,
    pub camera: bool,
    pub camera_muted: bool,
    pub microphone: bool,
    pub microphone_muted: bool,
    pub screen: bool,
    pub location: bool,
}

impl TabSharingState {
    pub fn new(tab_id: TabId) -> Self {
        Self {
            tab_id,
            camera: false,
            camera_muted: false,
            microphone: false,
            microphone_muted: false,
            screen: false,
            location: false,
        }
    }

    /// Whether this tab should display a sidebar sharing card (`ZenMediaController` sharing card).
    pub fn is_sharing_devices(&self) -> bool {
        self.camera || self.microphone || self.screen
    }

    /// Whether any privacy-sensitive capability is active on this tab (address bar & tab row indicator).
    pub fn is_any_in_use(&self) -> bool {
        self.camera || self.microphone || self.screen || self.location
    }

    /// Highest-priority indicator icon matching Firefox's precedence (`webrtcUI.sys.mjs`: screen > camera > mic > geo).
    pub fn primary_icon(&self) -> Option<&'static str> {
        if self.screen {
            Some("screen-share")
        } else if self.camera {
            Some(if self.camera_muted && (!self.microphone || self.microphone_muted) {
                "camera-blocked"
            } else {
                "camera"
            })
        } else if self.microphone {
            Some(if self.microphone_muted {
                "microphone-blocked"
            } else {
                "microphone"
            })
        } else if self.location {
            Some("location")
        } else {
            None
        }
    }

    /// Whether any active capture device (camera, microphone, screen) is currently live (unmuted).
    pub fn is_live_capture(&self) -> bool {
        self.screen || (self.camera && !self.camera_muted) || (self.microphone && !self.microphone_muted)
    }

    /// Permission kinds currently in use on this tab (for `SiteInfo::in_use`).
    pub fn active_kinds(&self) -> Vec<SitePermissionKind> {
        let mut out = Vec::new();
        if self.screen {
            out.push(SitePermissionKind::ScreenShare);
        }
        if self.camera {
            out.push(SitePermissionKind::Camera);
        }
        if self.microphone {
            out.push(SitePermissionKind::Microphone);
        }
        if self.location {
            out.push(SitePermissionKind::Location);
        }
        out
    }

    /// Human-readable status text matching `webrtcIndicator.ftl`.
    pub fn tooltip(&self) -> String {
        if self.screen {
            "You are sharing a window or a screen. Click to control sharing.".to_string()
        } else if self.camera && self.microphone {
            "You are sharing your camera and microphone. Click to control sharing.".to_string()
        } else if self.camera {
            "You are sharing your camera. Click to control sharing.".to_string()
        } else if self.microphone {
            "You are sharing your microphone. Click to control sharing.".to_string()
        } else if self.location {
            "This site is accessing your location. Click to manage.".to_string()
        } else {
            String::new()
        }
    }

    /// Short comma-joined device summary for the sidebar sharing card subtitle.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if self.screen {
            parts.push("Sharing screen");
        }
        if self.camera {
            parts.push(if self.camera_muted { "Camera off" } else { "Camera" });
        }
        if self.microphone {
            parts.push(if self.microphone_muted {
                "Mic muted"
            } else {
                "Microphone"
            });
        }
        parts.join(" \u{00b7} ")
    }
}

/// Device/capability kind checked against OS-level privacy controls (Windows Privacy Settings, macOS TCC).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OsCaptureKind {
    Camera,
    Microphone,
    Location,
}

/// OS-level authorization state for a privacy-sensitive capability.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OsCapturePermission {
    Authorized,
    Denied,
    NotDetermined,
}

/// Returns whether Zendia is currently running inside a Linux Flatpak sandbox (`/.flatpak-info` exists).
pub fn is_running_in_flatpak() -> bool {
    #[cfg(target_os = "linux")]
    {
        Path::new("/.flatpak-info").exists()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

#[cfg(target_os = "linux")]
static FLATPAK_CAMERA_AUTH: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Records the outcome of a Linux Flatpak `org.freedesktop.portal.Camera` authorization request.
pub fn set_flatpak_camera_permission(granted: bool) {
    #[cfg(target_os = "linux")]
    {
        FLATPAK_CAMERA_AUTH.store(if granted { 1 } else { 2 }, std::sync::atomic::Ordering::Relaxed);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = granted;
}

/// Checks OS-level privacy settings for `kind`.
///
/// On Windows, queries `CapabilityAccessManager\ConsentStore\{webcam,microphone,location}` across HKLM policy,
/// HKCU global toggle, HKCU `NonPackaged` desktop-apps toggle, and this executable's per-app override.
/// On Linux inside Flatpak, reports `NotDetermined` for `Camera` until `org.freedesktop.portal.Camera` grants access.
pub fn check_os_capture_permission(kind: OsCaptureKind) -> OsCapturePermission {
    #[cfg(target_os = "windows")]
    {
        windows_privacy::check(kind)
    }
    #[cfg(target_os = "linux")]
    {
        if kind == OsCaptureKind::Camera && is_running_in_flatpak() {
            return match FLATPAK_CAMERA_AUTH.load(std::sync::atomic::Ordering::Relaxed) {
                1 => OsCapturePermission::Authorized,
                2 => OsCapturePermission::Denied,
                _ => OsCapturePermission::NotDetermined,
            };
        }
        OsCapturePermission::Authorized
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let _ = kind;
        OsCapturePermission::Authorized
    }
}

/// Opens the platform's OS privacy settings page for `kind` (e.g. `ms-settings:privacy-webcam` on Windows).
pub fn open_os_privacy_settings(kind: PermissionPromptKind) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let uri = match kind {
            PermissionPromptKind::Camera | PermissionPromptKind::CameraAndMicrophone => "ms-settings:privacy-webcam",
            PermissionPromptKind::Microphone => "ms-settings:privacy-microphone",
            PermissionPromptKind::Geolocation => "ms-settings:privacy-location",
            PermissionPromptKind::Notifications => "ms-settings:notifications",
            _ => "ms-settings:privacy",
        };
        open::that(uri).map_err(|e| format!("failed to open Windows settings `{uri}`: {e}"))
    }
    #[cfg(target_os = "macos")]
    {
        let uri = match kind {
            PermissionPromptKind::Camera | PermissionPromptKind::CameraAndMicrophone => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Camera"
            }
            PermissionPromptKind::Microphone => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
            }
            PermissionPromptKind::Geolocation => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_LocationServices"
            }
            PermissionPromptKind::ScreenShare => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
            }
            _ => "x-apple.systempreferences:com.apple.preference.security?Privacy",
        };
        open::that(uri).map_err(|e| format!("failed to open macOS privacy settings: {e}"))
    }
    #[cfg(target_os = "linux")]
    {
        // Try desktop-specific privacy settings panels on Linux (GNOME, KDE Plasma 6/5, Cinnamon, XFCE).
        let desktop = std::env::var("XDG_CURRENT_DESKTOP")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let mut candidates: Vec<(&str, Vec<&str>)> = Vec::new();
        if desktop.contains("gnome") || desktop.contains("ubuntu") {
            let panel = match kind {
                PermissionPromptKind::Notifications => "notifications",
                PermissionPromptKind::Microphone => "sound",
                _ => "privacy",
            };
            candidates.push(("gnome-control-center", vec![panel]));
        } else if desktop.contains("kde") || desktop.contains("plasma") {
            let module = match kind {
                PermissionPromptKind::Notifications => "kcm_notifications",
                PermissionPromptKind::Microphone => "kcm_pulseaudio",
                _ => "kcm_flatpak",
            };
            candidates.push(("kcmshell6", vec![module]));
            candidates.push(("kcmshell5", vec![module]));
            candidates.push(("systemsettings", vec![module]));
            candidates.push(("systemsettings", vec![]));
        } else if desktop.contains("cinnamon") {
            let panel = match kind {
                PermissionPromptKind::Notifications => "notifications",
                PermissionPromptKind::Microphone => "sound",
                _ => "privacy",
            };
            candidates.push(("cinnamon-settings", vec![panel]));
        } else if desktop.contains("xfce") {
            candidates.push(("xfce4-settings-manager", vec![]));
        }
        // Generic fallbacks if XDG_CURRENT_DESKTOP didn't match or the primary binary isn't present.
        candidates.push(("gnome-control-center", vec!["privacy"]));
        candidates.push(("systemsettings", vec![]));
        candidates.push(("xfce4-settings-manager", vec![]));

        for (prog, args) in candidates {
            if std::process::Command::new(prog)
                .args(&args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .is_ok()
            {
                return Ok(());
            }
        }
        Err("Could not find a system privacy settings application on this desktop".to_string())
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = kind;
        Err("System privacy settings shortcut is not available on this platform".to_string())
    }
}

#[cfg(target_os = "windows")]
mod windows_privacy {
    use super::{OsCaptureKind, OsCapturePermission};
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
    };

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn read_reg_sz(root: HKEY, subkey: &str, value_name: &str) -> Option<String> {
        let subkey_w = to_wide(subkey);
        let mut hkey: HKEY = std::ptr::null_mut();
        if unsafe { RegOpenKeyExW(root, subkey_w.as_ptr(), 0, KEY_READ, &mut hkey) } != ERROR_SUCCESS {
            return None;
        }
        let val_w = to_wide(value_name);
        let mut reg_type: u32 = 0;
        let mut byte_len: u32 = 0;
        let status = unsafe {
            RegQueryValueExW(
                hkey,
                val_w.as_ptr(),
                std::ptr::null(),
                &mut reg_type,
                std::ptr::null_mut(),
                &mut byte_len,
            )
        };
        if status != ERROR_SUCCESS || reg_type != REG_SZ || byte_len == 0 {
            unsafe { RegCloseKey(hkey) };
            return None;
        }
        let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
        let status2 = unsafe {
            RegQueryValueExW(
                hkey,
                val_w.as_ptr(),
                std::ptr::null(),
                &mut reg_type,
                buf.as_mut_ptr().cast(),
                &mut byte_len,
            )
        };
        unsafe { RegCloseKey(hkey) };
        if status2 != ERROR_SUCCESS {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }

    fn is_denied(root: HKEY, subkey: &str) -> bool {
        read_reg_sz(root, subkey, "Value").is_some_and(|v| v.trim().eq_ignore_ascii_case("Deny"))
    }

    pub fn check(kind: OsCaptureKind) -> OsCapturePermission {
        let capability = match kind {
            OsCaptureKind::Camera => "webcam",
            OsCaptureKind::Microphone => "microphone",
            OsCaptureKind::Location => "location",
        };
        let base = format!(
            "Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\{capability}"
        );
        let non_packaged = format!("{base}\\NonPackaged");

        if is_denied(HKEY_LOCAL_MACHINE, &base)
            || is_denied(HKEY_CURRENT_USER, &base)
            || is_denied(HKEY_CURRENT_USER, &non_packaged)
        {
            return OsCapturePermission::Denied;
        }

        if let Ok(exe) = std::env::current_exe() {
            let check_exe = |path: &std::path::Path| -> bool {
                let mangled = path.to_string_lossy().replace('\\', "#");
                let per_app = format!("{non_packaged}\\{mangled}");
                is_denied(HKEY_CURRENT_USER, &per_app)
            };
            if check_exe(&exe) {
                return OsCapturePermission::Denied;
            }
            if let Some(dir) = exe.parent() {
                let helper = match kind {
                    OsCaptureKind::Camera => Some("ladybird-camera.exe"),
                    OsCaptureKind::Microphone => Some("ladybird-audio.exe"),
                    OsCaptureKind::Location => None,
                };
                if let Some(helper_name) = helper
                    && check_exe(&dir.join(helper_name))
                {
                    return OsCapturePermission::Denied;
                }
            }
        }

        OsCapturePermission::Authorized
    }
}

/// Reads persisted per-site decisions from Ladybird's `Permissions.json` (`PermissionManager::persist`) so Settings →
/// Permissions shows every site decided in previous sessions before any tab visits them.
pub fn load_engine_permissions_json(path: &Path) -> Vec<(String, SitePermissionKind, PermissionState)> {
    let Ok(bytes) = std::fs::read(path) else {
        return Vec::new();
    };
    parse_engine_permissions_json(&bytes)
}

/// Parses the JSON format written by `Libraries/LibWebView/PermissionManager.cpp`.
pub fn parse_engine_permissions_json(bytes: &[u8]) -> Vec<(String, SitePermissionKind, PermissionState)> {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return Vec::new();
    };
    let Some(decisions) = value.get("decisions").and_then(serde_json::Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in decisions {
        let Some(origin) = entry.get("origin").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let Some(perm_raw) = entry.get("permission").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let Some(decision_raw) = entry.get("decision").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let Some(kind) = SitePermissionKind::parse(perm_raw) else {
            continue;
        };
        let state = match decision_raw {
            "allow" => PermissionState::Allow,
            "block" => PermissionState::Block,
            _ => continue,
        };
        out.push((origin_for_url(origin), kind, state));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt(kind: PermissionPromptKind, is_private: bool) -> PermissionPrompt {
        PermissionPrompt {
            answer_id: 1,
            view_id: 10,
            tab_id: Some(TabId(1)),
            origin: "https://chat.example.org".to_string(),
            host_label: "chat.example.org".to_string(),
            kind,
            style: PermissionPromptStyle::Question,
            is_file: false,
            is_private,
            show_os_hint: false,
            is_dictation: false,
            open: true,
            quiet_post_prompt: false,
            remember: false,
            audio_devices: Vec::new(),
            selected_audio_device: None,
            video_devices: Vec::new(),
            selected_video_device: None,
            screen_sources: Vec::new(),
            selected_screen_source: None,
            shown_reported: false,
            detail: None,
        }
    }

    #[test]
    fn firefox_permission_texts_and_checkbox_rules() {
        let notif = prompt(PermissionPromptKind::Notifications, false);
        assert_eq!(notif.message(), "Allow chat.example.org to send notifications?");
        assert!(!notif.shows_remember_checkbox());
        assert_eq!(notif.allow_label(), "Allow");
        assert_eq!(notif.block_label(), "Always Block");

        let notif_private = prompt(PermissionPromptKind::Notifications, true);
        assert!(!notif_private.shows_remember_checkbox());
        assert_eq!(notif_private.block_label(), "Block");

        let geo = prompt(PermissionPromptKind::Geolocation, false);
        assert_eq!(geo.message(), "Allow chat.example.org to access your location?");
        assert!(geo.shows_remember_checkbox());
        assert_eq!(geo.remember_label(), "Remember this decision");

        let geo_private = prompt(PermissionPromptKind::Geolocation, true);
        assert!(!geo_private.shows_remember_checkbox(), "private tabs never remember");

        let screen = prompt(PermissionPromptKind::ScreenShare, false);
        assert_eq!(screen.message(), "Allow chat.example.org to see your screen?");
        assert!(!screen.shows_remember_checkbox(), "screen share is never permanent");
        assert!(screen.hint_text().unwrap().contains("Only share screens"));
    }

    #[test]
    fn notification_prompt_requires_user_interaction_for_immediate_open() {
        assert!(!should_open_prompt_immediately(
            PermissionPromptKind::Notifications,
            true,
            false,
            false
        ));
        assert!(should_open_prompt_immediately(
            PermissionPromptKind::Notifications,
            true,
            true,
            false
        ));
        assert!(should_open_prompt_immediately(
            PermissionPromptKind::Geolocation,
            true,
            false,
            false
        ));
        assert!(should_open_prompt_immediately(
            PermissionPromptKind::Microphone,
            true,
            false,
            true
        ));
    }

    #[test]
    fn resolves_outcomes_by_remember_checkbox_and_private_mode() {
        let geo = prompt(PermissionPromptKind::Geolocation, false);
        assert_eq!(
            resolve_permission_outcome(&geo, PermissionDecisionAction::Allow, false),
            PermissionAnswerOutcome::AllowOnce
        );
        assert_eq!(
            resolve_permission_outcome(&geo, PermissionDecisionAction::Allow, true),
            PermissionAnswerOutcome::AllowAlways
        );
        assert_eq!(
            resolve_permission_outcome(&geo, PermissionDecisionAction::Block, false),
            PermissionAnswerOutcome::Dismissed
        );
        assert_eq!(
            resolve_permission_outcome(&geo, PermissionDecisionAction::Block, true),
            PermissionAnswerOutcome::Block
        );

        let geo_priv = prompt(PermissionPromptKind::Geolocation, true);
        assert_eq!(
            resolve_permission_outcome(&geo_priv, PermissionDecisionAction::Allow, true),
            PermissionAnswerOutcome::AllowOnce,
            "private tab ignores remember=true"
        );
        assert_eq!(
            resolve_permission_outcome(&geo_priv, PermissionDecisionAction::Block, true),
            PermissionAnswerOutcome::Dismissed,
            "private tab never stores permanent block"
        );

        let notif = prompt(PermissionPromptKind::Notifications, false);
        assert_eq!(
            resolve_permission_outcome(&notif, PermissionDecisionAction::Allow, false),
            PermissionAnswerOutcome::AllowAlways
        );
        assert_eq!(
            resolve_permission_outcome(&notif, PermissionDecisionAction::Block, false),
            PermissionAnswerOutcome::Block
        );
    }

    #[test]
    fn sharing_state_prioritizes_screen_camera_mic_location() {
        let mut s = TabSharingState::new(TabId(3));
        assert!(!s.is_any_in_use());
        assert!(!s.is_sharing_devices());

        s.location = true;
        assert!(s.is_any_in_use());
        assert!(!s.is_sharing_devices());
        assert_eq!(s.primary_icon(), Some("location"));

        s.microphone = true;
        assert!(s.is_sharing_devices());
        assert_eq!(s.primary_icon(), Some("microphone"));

        s.microphone_muted = true;
        assert_eq!(s.primary_icon(), Some("microphone-blocked"));

        s.camera = true;
        assert_eq!(s.primary_icon(), Some("camera"));

        s.screen = true;
        assert_eq!(s.primary_icon(), Some("screen-share"));
    }

    #[test]
    fn parses_engine_permissions_json() {
        let json = br#"{
            "version": 1,
            "decisions": [
                {"origin": "https://mail.example.org", "permission": "notifications", "decision": "allow"},
                {"origin": "https://maps.example.org", "permission": "geolocation", "decision": "block"},
                {"origin": "https://meet.example.org", "permission": "microphone", "decision": "allow"}
            ],
            "embargoes": []
        }"#;
        let rows = parse_engine_permissions_json(json);
        assert_eq!(
            rows,
            vec![
                (
                    "https://mail.example.org".to_string(),
                    SitePermissionKind::Notifications,
                    PermissionState::Allow
                ),
                (
                    "https://maps.example.org".to_string(),
                    SitePermissionKind::Location,
                    PermissionState::Block
                ),
                (
                    "https://meet.example.org".to_string(),
                    SitePermissionKind::Microphone,
                    PermissionState::Allow
                ),
            ]
        );
    }
}
