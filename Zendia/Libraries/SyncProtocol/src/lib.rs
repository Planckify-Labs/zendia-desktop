/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Typed wire protocol and shared data structures between Zendia's browser core / Freya runtime and the sandboxed
//! `zendia-sync-server` process.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Handshake service name checked by [`zendia_service::verify_service_handshake`].
pub const SYNC_SERVICE_NAME: &str = "sync_server";

/// Handshake protocol version checked by [`zendia_service::verify_service_handshake`].
pub const SYNC_PROTOCOL_VERSION: u32 = 1;

/// Firefox desktop OAuth client ID used in Phase 1 sign-in (`FxAccountsCommon.sys.mjs`).
pub const FX_DESKTOP_CLIENT_ID: &str = "5882386c6d801776";

/// WebChannel channel ID used by `accounts.firefox.com`.
pub const FXA_WEBCHANNEL_ID: &str = "account_updates";

/// OAuth context query parameter for desktop WebChannel sign-in.
pub const FXA_CONTEXT_PARAM: &str = "oauth_webchannel_v1";

/// Profile scope requested during sign-in.
pub const SCOPE_PROFILE: &str = "profile";

/// Firefox Sync 1.5 scoped-key OAuth scope.
pub const SCOPE_OLD_SYNC: &str = "https://identity.mozilla.com/apps/oldsync";

/// Device command URL for Send Tab (`FxAccountsCommands.sys.mjs`).
pub const CMD_OPEN_URI: &str = "https://identity.mozilla.com/cmd/open-uri";

/// Device command URL for Close Tab (`FxAccountsCommands.sys.mjs`).
pub const CMD_CLOSE_URI: &str = "https://identity.mozilla.com/cmd/close-uri/v1";

/// Places bookmark root GUIDs (Firefox Sync 1.5 bookmarks collection).
pub const BOOKMARK_ROOT_TOOLBAR_GUID: &str = "toolbar_____";
pub const BOOKMARK_ROOT_MENU_GUID: &str = "menu________";
pub const BOOKMARK_ROOT_UNFILED_GUID: &str = "unfiled_____";
pub const BOOKMARK_ROOT_MOBILE_GUID: &str = "mobile______";

/// Default Firefox production endpoints.
pub const DEFAULT_FXA_CONTENT_URL: &str = "https://accounts.firefox.com/";
pub const DEFAULT_FXA_AUTH_URL: &str = "https://api.accounts.firefox.com/v1";
pub const DEFAULT_FXA_OAUTH_URL: &str = "https://oauth.accounts.firefox.com/v1";
pub const DEFAULT_FXA_PROFILE_URL: &str = "https://profile.accounts.firefox.com/v1";
pub const DEFAULT_SYNC_TOKEN_SERVER_URL: &str = "https://token.services.mozilla.com/1.0/sync/1.5";

/// Default Firefox Sync scheduler intervals in seconds (`greprefs.js`).
pub const DEFAULT_IMMEDIATE_INTERVAL_SECS: u64 = 90;
pub const DEFAULT_ACTIVE_INTERVAL_SECS: u64 = 600;
pub const DEFAULT_IDLE_INTERVAL_SECS: u64 = 3600;
pub const DEFAULT_SINGLE_DEVICE_INTERVAL_SECS: u64 = 3600;
pub const DEFAULT_IDLE_TIME_SECS: u64 = 300;
pub const DEFAULT_TAB_CHANGE_DEBOUNCE_MS: u64 = 5_000;

/// Configured FxA and Sync endpoints, defaulting to Mozilla's production servers in release use and overridable via
/// environment variables so automated tests talk only to local loopback fakes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncEndpoints {
    pub content_url: String,
    pub auth_url: String,
    pub oauth_url: String,
    pub profile_url: String,
    pub token_server_url: String,
    /// Optional direct Sync 1.5 storage endpoint override for loopback tests.
    #[serde(default)]
    pub storage_url_override: Option<String>,
    pub client_id: String,
    #[serde(default = "default_immediate_secs")]
    pub immediate_interval_secs: u64,
    #[serde(default = "default_active_secs")]
    pub active_interval_secs: u64,
    #[serde(default = "default_idle_secs")]
    pub idle_interval_secs: u64,
    #[serde(default = "default_single_device_secs")]
    pub single_device_interval_secs: u64,
}

fn default_immediate_secs() -> u64 {
    DEFAULT_IMMEDIATE_INTERVAL_SECS
}
fn default_active_secs() -> u64 {
    DEFAULT_ACTIVE_INTERVAL_SECS
}
fn default_idle_secs() -> u64 {
    DEFAULT_IDLE_INTERVAL_SECS
}
fn default_single_device_secs() -> u64 {
    DEFAULT_SINGLE_DEVICE_INTERVAL_SECS
}

impl Default for SyncEndpoints {
    fn default() -> Self {
        Self {
            content_url: DEFAULT_FXA_CONTENT_URL.to_string(),
            auth_url: DEFAULT_FXA_AUTH_URL.to_string(),
            oauth_url: DEFAULT_FXA_OAUTH_URL.to_string(),
            profile_url: DEFAULT_FXA_PROFILE_URL.to_string(),
            token_server_url: DEFAULT_SYNC_TOKEN_SERVER_URL.to_string(),
            storage_url_override: None,
            client_id: FX_DESKTOP_CLIENT_ID.to_string(),
            immediate_interval_secs: DEFAULT_IMMEDIATE_INTERVAL_SECS,
            active_interval_secs: DEFAULT_ACTIVE_INTERVAL_SECS,
            idle_interval_secs: DEFAULT_IDLE_INTERVAL_SECS,
            single_device_interval_secs: DEFAULT_SINGLE_DEVICE_INTERVAL_SECS,
        }
    }
}

impl SyncEndpoints {
    /// Builds endpoints from `ZENDIA_FXA_*` / `ZENDIA_SYNC_*` env overrides, falling back to Mozilla production URLs.
    pub fn from_env() -> Self {
        let mut cfg = Self::default();
        if let Ok(v) = std::env::var("ZENDIA_FXA_CONTENT_URL")
            && !v.trim().is_empty()
        {
            cfg.content_url = v.trim().to_string();
        }
        if let Ok(v) = std::env::var("ZENDIA_FXA_AUTH_URL")
            && !v.trim().is_empty()
        {
            cfg.auth_url = v.trim().to_string();
        }
        if let Ok(v) = std::env::var("ZENDIA_FXA_OAUTH_URL")
            && !v.trim().is_empty()
        {
            cfg.oauth_url = v.trim().to_string();
        }
        if let Ok(v) = std::env::var("ZENDIA_FXA_PROFILE_URL")
            && !v.trim().is_empty()
        {
            cfg.profile_url = v.trim().to_string();
        }
        if let Ok(v) = std::env::var("ZENDIA_SYNC_TOKEN_SERVER_URL")
            && !v.trim().is_empty()
        {
            cfg.token_server_url = v.trim().to_string();
        }
        if let Ok(v) = std::env::var("ZENDIA_SYNC_STORAGE_URL")
            && !v.trim().is_empty()
        {
            cfg.storage_url_override = Some(v.trim().to_string());
        }
        if let Ok(v) = std::env::var("ZENDIA_FXA_CLIENT_ID")
            && !v.trim().is_empty()
        {
            cfg.client_id = v.trim().to_string();
        }
        if let Ok(v) = std::env::var("ZENDIA_SYNC_IMMEDIATE_SECS")
            && let Ok(n) = v.trim().parse::<u64>()
        {
            cfg.immediate_interval_secs = n.max(1);
        }
        if let Ok(v) = std::env::var("ZENDIA_SYNC_ACTIVE_SECS")
            && let Ok(n) = v.trim().parse::<u64>()
        {
            cfg.active_interval_secs = n.max(1);
        }
        if let Ok(v) = std::env::var("ZENDIA_SYNC_IDLE_SECS")
            && let Ok(n) = v.trim().parse::<u64>()
        {
            cfg.idle_interval_secs = n.max(1);
        }
        if let Ok(v) = std::env::var("ZENDIA_SYNC_SINGLE_DEVICE_SECS")
            && let Ok(n) = v.trim().parse::<u64>()
        {
            cfg.single_device_interval_secs = n.max(1);
        }
        cfg
    }

    /// Returns the strict `<scheme>://<host>[:<port>]` origin authorized for WebChannel messages.
    pub fn webchannel_origin(&self) -> String {
        let trimmed = self.content_url.trim_end_matches('/');
        if let Some(scheme_end) = trimmed.find("://") {
            let after_scheme = &trimmed[scheme_end + 3..];
            let host_port = after_scheme.split('/').next().unwrap_or(after_scheme);
            format!("{}://{host_port}", &trimmed[..scheme_end])
        } else {
            trimmed.to_string()
        }
    }
}

/// Account sign-in state, matching Firefox `UIState.sys.mjs`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncAccountStatus {
    /// Never signed in on this profile.
    #[default]
    NotConfigured,
    /// Previously signed in, now signed out.
    SignedOut,
    /// Signed in locally, email address not verified yet.
    NotVerified,
    /// Session expired or rejected; user needs to sign in again.
    LoginFailed,
    /// Verified active session.
    SignedIn,
}

impl SyncAccountStatus {
    pub fn needs_attention(self) -> bool {
        matches!(self, Self::NotVerified | Self::LoginFailed)
    }

    pub fn is_signed_in(self) -> bool {
        matches!(self, Self::SignedIn)
    }
}

/// Device form factor reported by FxA / Sync clients collection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncDeviceType {
    #[default]
    Desktop,
    Mobile,
    Tablet,
    Other,
}

impl SyncDeviceType {
    pub fn icon_name(self) -> &'static str {
        match self {
            Self::Desktop => "device-desktop",
            Self::Mobile => "device-phone",
            Self::Tablet => "device-tablet",
            Self::Other => "this-device",
        }
    }

    pub fn as_fxa_str(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Mobile => "mobile",
            Self::Tablet => "tablet",
            Self::Other => "desktop",
        }
    }

    pub fn parse_fxa(raw: &str) -> Self {
        match raw.to_ascii_lowercase().as_str() {
            "desktop" => Self::Desktop,
            "mobile" => Self::Mobile,
            "tablet" => Self::Tablet,
            _ => Self::Other,
        }
    }
}

/// Which Sync engines are enabled (matching Firefox 160 + Zen defaults).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncEnginesConfig {
    /// `services.sync.engine.bookmarks` (default: true).
    #[serde(default = "default_true")]
    pub bookmarks: bool,
    /// `services.sync.engine.history` — also governs form history (`forms`) per Firefox (default: true).
    #[serde(default = "default_true")]
    pub history: bool,
    /// `services.sync.engine.passwords` (default: true).
    #[serde(default = "default_true")]
    pub passwords: bool,
    /// `services.sync.engine.addons` — governs AMO `addons`, CWS `zendia-extensions`, and `extension-storage`
    /// (default: true).
    #[serde(default = "default_true")]
    pub addons: bool,
    /// `services.sync.engine.prefs` — governs Firefox/Zen `prefs` and Zendia `zendia-prefs` (default: true).
    #[serde(default = "default_true")]
    pub prefs: bool,
    /// `services.sync.engine.tabs` (default: true).
    #[serde(default = "default_true")]
    pub tabs: bool,
    /// `services.sync.engine.spaces` — Zen Spaces v3 collection (default: false in releases).
    #[serde(default)]
    pub spaces: bool,
    /// `zen.spaces-sync.normal-tabs` — include unpinned tabs inside Spaces sync (default: false).
    #[serde(default)]
    pub spaces_normal_tabs: bool,
    /// `services.sync.engine.addresses` (default: false).
    #[serde(default)]
    pub addresses: bool,
    /// `services.sync.engine.creditcards` (default: false).
    #[serde(default)]
    pub creditcards: bool,
}

fn default_true() -> bool {
    true
}

impl Default for SyncEnginesConfig {
    fn default() -> Self {
        Self {
            bookmarks: true,
            history: true,
            passwords: true,
            addons: true,
            prefs: true,
            tabs: true,
            spaces: false,
            spaces_normal_tabs: false,
            addresses: false,
            creditcards: false,
        }
    }
}

/// One connected device on the user's Firefox account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncDevice {
    pub id: String,
    pub name: String,
    pub device_type: SyncDeviceType,
    #[serde(default)]
    pub is_current_device: bool,
    #[serde(default)]
    pub last_access_secs: Option<u64>,
    #[serde(default)]
    pub send_tab_capable: bool,
    #[serde(default)]
    pub close_tab_capable: bool,
}

/// One open tab reported from another synced device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedRemoteTab {
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub last_used_secs: u64,
    #[serde(default)]
    pub inactive: bool,
}

/// Open tabs grouped by remote device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedDeviceTabs {
    pub device_id: String,
    pub device_name: String,
    pub device_type: SyncDeviceType,
    #[serde(default)]
    pub last_modified_secs: u64,
    #[serde(default)]
    pub close_tab_capable: bool,
    #[serde(default)]
    pub tabs: Vec<SyncedRemoteTab>,
}

/// Merge warning requested by `fxaccounts:can_link_account` when signing into a different account than previously used
/// on this profile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncMergeWarning {
    pub request_id: u64,
    pub email: String,
    #[serde(default)]
    pub uid: Option<String>,
    #[serde(default)]
    pub previous_email: Option<String>,
}

/// Remote space deletion confirmation requested by Zen Spaces Sync (`zen-workspaces-remote-delete-*`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingRemoteSpaceDelete {
    pub space_uuid: String,
    pub space_name: String,
}

/// Full account and sync state owned by the browser core and projected to Freya views.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncState {
    #[serde(default)]
    pub status: SyncAccountStatus,
    #[serde(default)]
    pub uid: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub avatar_url: Option<String>,
    /// Cached avatar image bytes encoded as base64 (PNG/JPEG/WebP), ready for display without re-fetching.
    #[serde(default)]
    pub avatar_data_url: Option<String>,
    #[serde(default = "default_true")]
    pub avatar_default: bool,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub sync_enabled: bool,
    #[serde(default)]
    pub syncing: bool,
    #[serde(default)]
    pub last_sync_unix: Option<u64>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub device_name: String,
    #[serde(default)]
    pub secret_storage_location: String,
    #[serde(default)]
    pub engines: SyncEnginesConfig,
    #[serde(default)]
    pub devices: Vec<SyncDevice>,
    #[serde(default)]
    pub synced_tabs: Vec<SyncedDeviceTabs>,
    #[serde(default)]
    pub pending_merge_warning: Option<SyncMergeWarning>,
    #[serde(default)]
    pub pending_remote_space_delete: Option<PendingRemoteSpaceDelete>,
    #[serde(default)]
    pub has_ever_signed_in: bool,
}

impl Default for SyncState {
    fn default() -> Self {
        Self {
            status: SyncAccountStatus::NotConfigured,
            uid: None,
            email: None,
            display_name: None,
            avatar_url: None,
            avatar_data_url: None,
            avatar_default: true,
            verified: false,
            sync_enabled: false,
            syncing: false,
            last_sync_unix: None,
            last_error: None,
            device_id: None,
            device_name: default_device_name(),
            secret_storage_location: String::new(),
            engines: SyncEnginesConfig::default(),
            devices: Vec::new(),
            synced_tabs: Vec::new(),
            pending_merge_warning: None,
            pending_remote_space_delete: None,
            has_ever_signed_in: false,
        }
    }
}

impl SyncState {
    /// Primary display label for the signed-in user: display name if set, else email.
    pub fn account_label(&self) -> Option<&str> {
        self.display_name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or(self.email.as_deref().filter(|s| !s.trim().is_empty()))
    }

    /// Other devices capable of receiving Send Tab commands.
    pub fn send_tab_targets(&self) -> Vec<&SyncDevice> {
        self.devices
            .iter()
            .filter(|d| !d.is_current_device && d.send_tab_capable)
            .collect()
    }

    /// Connected devices excluding this computer.
    pub fn remote_devices(&self) -> Vec<&SyncDevice> {
        self.devices.iter().filter(|d| !d.is_current_device).collect()
    }
}

/// Computes Firefox's default device name format (`account-client-name = { $user }’s Zendia on { $system }`).
pub fn default_device_name() -> String {
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "User".to_string());
    let host = read_hostname().unwrap_or_else(|| "this computer".to_string());
    sanitize_device_name(&format!("{user}\u{2019}s Zendia on {host}"))
}

fn read_hostname() -> Option<String> {
    if let Ok(h) = std::fs::read_to_string("/etc/hostname") {
        let trimmed = h.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    std::env::var("HOSTNAME")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Sanitizes a device name to Firefox's rules: max 255 characters, control/private-use chars replaced with U+FFFD.
pub fn sanitize_device_name(raw: &str) -> String {
    raw.trim()
        .chars()
        .take(255)
        .map(|ch| {
            let code = ch as u32;
            let is_ctrl = ch.is_control();
            let is_pua = (0xE000..=0xF8FF).contains(&code)
                || (0xF0000..=0xFFFFD).contains(&code)
                || (0x100000..=0x10FFFD).contains(&code);
            if is_ctrl || is_pua { '\u{FFFD}' } else { ch }
        })
        .collect()
}

// =====================================================================================================================
// Local store snapshots & remote deltas (all synced collections)

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedBookmarkFolder {
    pub guid: String,
    pub title: String,
    #[serde(default)]
    pub parent_guid: Option<String>,
    #[serde(default)]
    pub child_guids: Vec<String>,
    #[serde(default)]
    pub change_counter: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedBookmarkItem {
    pub guid: String,
    pub url: String,
    pub title: String,
    pub parent_guid: String,
    #[serde(default)]
    pub date_added_ms: u64,
    #[serde(default)]
    pub position: usize,
    #[serde(default)]
    pub change_counter: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedVisit {
    /// Microseconds since epoch (Firefox Sync history format).
    pub date_us: u64,
    /// Places transition type (`1` = link, `2` = typed, etc.).
    #[serde(default = "default_visit_type")]
    pub visit_type: u8,
}

fn default_visit_type() -> u8 {
    1
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedHistoryPlace {
    pub guid: String,
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub visits: Vec<SyncedVisit>,
    #[serde(default)]
    pub change_counter: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedLogin {
    pub guid: String,
    pub origin: String,
    #[serde(default)]
    pub form_action_origin: Option<String>,
    #[serde(default)]
    pub http_realm: Option<String>,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub username_field: String,
    #[serde(default)]
    pub password_field: String,
    #[serde(default)]
    pub time_created_ms: u64,
    #[serde(default)]
    pub time_last_used_ms: u64,
    #[serde(default)]
    pub time_password_changed_ms: u64,
    #[serde(default)]
    pub times_used: u64,
    #[serde(default)]
    pub change_counter: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedAddress {
    pub guid: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub organization: String,
    #[serde(default)]
    pub street_address: String,
    #[serde(default)]
    pub city: String,
    #[serde(default)]
    pub region: String,
    #[serde(default)]
    pub postal_code: String,
    #[serde(default)]
    pub country: String,
    #[serde(default)]
    pub tel: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub time_created_ms: u64,
    #[serde(default)]
    pub time_last_used_ms: u64,
    #[serde(default)]
    pub times_used: u64,
    #[serde(default)]
    pub change_counter: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedCreditCard {
    pub guid: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub number: String,
    #[serde(default)]
    pub exp_month: u32,
    #[serde(default)]
    pub exp_year: u32,
    #[serde(default)]
    pub network: String,
    #[serde(default)]
    pub time_created_ms: u64,
    #[serde(default)]
    pub time_last_used_ms: u64,
    #[serde(default)]
    pub times_used: u64,
    #[serde(default)]
    pub change_counter: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedFormHistory {
    pub guid: String,
    pub field: String,
    pub value: String,
    #[serde(default)]
    pub times_used: u64,
    #[serde(default)]
    pub first_used_ms: u64,
    #[serde(default)]
    pub last_used_ms: u64,
    #[serde(default)]
    pub change_counter: u32,
}

/// Extension source distinguishing AMO (`addons` collection) from Chrome Web Store (`zendia-extensions` collection).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncExtensionSource {
    #[default]
    Amo,
    Cws,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedExtension {
    pub id: String,
    pub source: SyncExtensionSource,
    pub enabled: bool,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub store_url: Option<String>,
}

/// One extension's `browser.storage.sync` key-value data.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SyncedWebExtStorage {
    pub extension_id: String,
    pub data: serde_json::Map<String, serde_json::Value>,
}

/// One non-private local open tab supplied to Mozilla's `tabs` crate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedOpenTab {
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub last_used_secs: u64,
    #[serde(default)]
    pub inactive: bool,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub window_id: String,
}

// --- Zen Spaces Sync v3 records (`spaces` collection) ---

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedContainer {
    pub guid: String,
    pub name: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub color: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SyncedSpace {
    pub uuid: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub theme: Option<serde_json::Value>,
    #[serde(default, rename = "containerGuid")]
    pub container_guid: Option<String>,
    #[serde(default)]
    pub children: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedSpaceTab {
    #[serde(rename = "tabId")]
    pub tab_id: String,
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default, rename = "containerGuid")]
    pub container_guid: Option<String>,
    #[serde(default)]
    pub essential: bool,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default, rename = "workspaceUuid")]
    pub workspace_uuid: Option<String>,
    #[serde(default, rename = "folderId")]
    pub folder_id: Option<String>,
    #[serde(default, rename = "staticLabel")]
    pub static_label: Option<String>,
    #[serde(default, rename = "hasStaticIcon")]
    pub has_static_icon: bool,
    #[serde(default, rename = "defaultContainer")]
    pub default_container: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SyncedSpaceFolder {
    #[serde(rename = "folderId")]
    pub folder_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default, rename = "workspaceUuid")]
    pub workspace_uuid: Option<String>,
    #[serde(default, rename = "parentFolderId")]
    pub parent_folder_id: Option<String>,
    #[serde(default)]
    pub live: Option<serde_json::Value>,
    #[serde(default)]
    pub children: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedSpaceSplit {
    #[serde(rename = "splitId")]
    pub split_id: String,
    #[serde(default = "default_grid_type", rename = "gridType")]
    pub grid_type: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub tabs: Vec<String>,
    #[serde(default, rename = "workspaceUuid")]
    pub workspace_uuid: Option<String>,
    #[serde(default, rename = "folderId")]
    pub folder_id: Option<String>,
}

fn default_grid_type() -> String {
    "grid".to_string()
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedSpacesLayout {
    #[serde(default)]
    pub spaces: Vec<String>,
    #[serde(default)]
    pub essentials: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SyncedSpacesSnapshot {
    #[serde(default)]
    pub containers: Vec<SyncedContainer>,
    #[serde(default)]
    pub spaces: Vec<SyncedSpace>,
    #[serde(default)]
    pub tabs: Vec<SyncedSpaceTab>,
    #[serde(default)]
    pub folders: Vec<SyncedSpaceFolder>,
    #[serde(default)]
    pub splits: Vec<SyncedSpaceSplit>,
    #[serde(default)]
    pub layout: Option<SyncedSpacesLayout>,
    /// Monotonic local collection stamp used by Zen's skew-window guard.
    #[serde(default)]
    pub collection_stamp: u64,
}

/// Full non-private local data snapshot sent from UI/BrowserCore to `SyncServer` before a sync cycle.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SyncLocalSnapshot {
    #[serde(default)]
    pub bookmark_folders: Vec<SyncedBookmarkFolder>,
    #[serde(default)]
    pub bookmarks: Vec<SyncedBookmarkItem>,
    #[serde(default)]
    pub deleted_bookmark_guids: Vec<String>,
    #[serde(default)]
    pub history: Vec<SyncedHistoryPlace>,
    #[serde(default)]
    pub deleted_history_guids: Vec<String>,
    /// Present only when the local password store is unlocked.
    #[serde(default)]
    pub logins_unlocked: bool,
    #[serde(default)]
    pub logins: Vec<SyncedLogin>,
    #[serde(default)]
    pub deleted_login_guids: Vec<String>,
    #[serde(default)]
    pub addresses: Vec<SyncedAddress>,
    #[serde(default)]
    pub deleted_address_guids: Vec<String>,
    #[serde(default)]
    pub credit_cards: Vec<SyncedCreditCard>,
    #[serde(default)]
    pub deleted_card_guids: Vec<String>,
    #[serde(default)]
    pub form_history: Vec<SyncedFormHistory>,
    #[serde(default)]
    pub deleted_form_guids: Vec<String>,
    /// Synced Firefox/Zen prefs (pref name -> JSON value).
    #[serde(default)]
    pub firefox_prefs: BTreeMap<String, serde_json::Value>,
    /// Zendia-only settings kept in `zendia-prefs` so Firefox's `prefs` collection stays clean.
    #[serde(default)]
    pub zendia_prefs: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub extensions: Vec<SyncedExtension>,
    #[serde(default)]
    pub deleted_extension_ids: Vec<String>,
    #[serde(default)]
    pub webext_storage: Vec<SyncedWebExtStorage>,
    #[serde(default)]
    pub open_tabs: Vec<SyncedOpenTab>,
    #[serde(default)]
    pub spaces: SyncedSpacesSnapshot,
}

/// Merged remote changes returned by `SyncServer` to be applied into `BrowserCore`'s local stores.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SyncRemoteDelta {
    #[serde(default)]
    pub upsert_bookmark_folders: Vec<SyncedBookmarkFolder>,
    #[serde(default)]
    pub upsert_bookmarks: Vec<SyncedBookmarkItem>,
    #[serde(default)]
    pub delete_bookmark_guids: Vec<String>,
    #[serde(default)]
    pub upsert_history: Vec<SyncedHistoryPlace>,
    #[serde(default)]
    pub delete_history_guids: Vec<String>,
    #[serde(default)]
    pub upsert_logins: Vec<SyncedLogin>,
    #[serde(default)]
    pub delete_login_guids: Vec<String>,
    #[serde(default)]
    pub upsert_addresses: Vec<SyncedAddress>,
    #[serde(default)]
    pub delete_address_guids: Vec<String>,
    #[serde(default)]
    pub upsert_credit_cards: Vec<SyncedCreditCard>,
    #[serde(default)]
    pub delete_card_guids: Vec<String>,
    #[serde(default)]
    pub upsert_form_history: Vec<SyncedFormHistory>,
    #[serde(default)]
    pub delete_form_guids: Vec<String>,
    #[serde(default)]
    pub firefox_prefs: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub zendia_prefs: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub upsert_extensions: Vec<SyncedExtension>,
    #[serde(default)]
    pub remove_extension_ids: Vec<String>,
    #[serde(default)]
    pub upsert_webext_storage: Vec<SyncedWebExtStorage>,
    #[serde(default)]
    pub spaces_apply: Option<SyncedSpacesDelta>,
    /// Synced GUIDs whose change counters / tombstones were uploaded and may now be cleared.
    #[serde(default)]
    pub uploaded_bookmark_guids: Vec<String>,
    #[serde(default)]
    pub uploaded_history_guids: Vec<String>,
    #[serde(default)]
    pub uploaded_login_guids: Vec<String>,
    #[serde(default)]
    pub uploaded_address_guids: Vec<String>,
    #[serde(default)]
    pub uploaded_card_guids: Vec<String>,
    #[serde(default)]
    pub uploaded_form_guids: Vec<String>,
}

/// Incoming Zen Spaces Sync batch delta to materialize into BrowserCore.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SyncedSpacesDelta {
    #[serde(default)]
    pub upsert_containers: Vec<SyncedContainer>,
    #[serde(default)]
    pub delete_container_guids: Vec<String>,
    #[serde(default)]
    pub upsert_spaces: Vec<SyncedSpace>,
    #[serde(default)]
    pub delete_space_uuids: Vec<String>,
    #[serde(default)]
    pub upsert_folders: Vec<SyncedSpaceFolder>,
    #[serde(default)]
    pub delete_folder_ids: Vec<String>,
    #[serde(default)]
    pub upsert_tabs: Vec<SyncedSpaceTab>,
    #[serde(default)]
    pub delete_tab_ids: Vec<String>,
    #[serde(default)]
    pub upsert_splits: Vec<SyncedSpaceSplit>,
    #[serde(default)]
    pub delete_split_ids: Vec<String>,
    #[serde(default)]
    pub layout: Option<SyncedSpacesLayout>,
    #[serde(default)]
    pub first_sync: bool,
}

/// One received tab from FxA's `open-uri` device command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceivedTab {
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub private: bool,
}

// =====================================================================================================================
// Wire messages between UI/Core and SyncServer

/// Requests sent from the UI process to `zendia-sync-server`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum CoreToSync {
    Init {
        state_dir: String,
        endpoints: SyncEndpoints,
        secret_storage_location: String,
    },
    BeginOAuthFlow {
        entrypoint: String,
        #[serde(default)]
        scopes: Vec<String>,
        #[serde(default)]
        reauth_email: Option<String>,
    },
    WebChannelMessage {
        tab_id: u64,
        origin: String,
        channel_id: String,
        command: String,
        #[serde(default)]
        message_id: Option<String>,
        #[serde(default)]
        data: serde_json::Value,
        #[serde(default)]
        is_private: bool,
    },
    ConfirmCanLinkAccount {
        request_id: u64,
        allow: bool,
    },
    ConfirmRemoteSpaceDelete {
        space_uuid: String,
        delete: bool,
    },
    SignOut {
        delete_local_data: bool,
        #[serde(default)]
        local_only: bool,
    },
    DisconnectSync,
    TurnOnSync,
    SyncNow {
        #[serde(default)]
        reason: String,
        snapshot: Box<SyncLocalSnapshot>,
    },
    ProvideLocalSnapshot {
        request_id: u64,
        snapshot: Box<SyncLocalSnapshot>,
    },
    SetEngines {
        engines: SyncEnginesConfig,
    },
    SetDeviceName {
        name: String,
    },
    RefreshDevices,
    SendTab {
        /// `None` sends to all Send-Tab-capable remote devices.
        target_device_id: Option<String>,
        url: String,
        title: String,
        #[serde(default)]
        private: bool,
    },
    CloseRemoteTab {
        target_device_id: String,
        url: String,
    },
    NotifyLocalChange {
        engine: String,
    },
    SetIdle {
        idle: bool,
    },
    ManageAccountUrl,
    ManageDevicesUrl,
    GetStatus,
    /// The browser's push subscription for the account (autopush): the device record carries it, so the account
    /// server can wake this device (incoming Send Tab, another device's sync, the device list changing).
    SetPushSubscription {
        endpoint: String,
        /// The subscription's P-256 public key and auth secret, base64url.
        public_key: String,
        auth_key: String,
    },
    /// A message the account server pushed, decrypted: `{"command": "fxaccounts:command_received", "data": ...}`.
    PushReceived {
        payload: String,
    },
    SecretResponse {
        request_id: u64,
        value: Option<String>,
        #[serde(default)]
        error: Option<String>,
    },
    Shutdown,
}

/// Events and broker requests sent from `zendia-sync-server` to the UI process.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum SyncToCore {
    StateChanged {
        state: Box<SyncState>,
    },
    OpenUrl {
        url: String,
        #[serde(default)]
        background: bool,
    },
    WebChannelReply {
        tab_id: u64,
        origin: String,
        channel_id: String,
        message: serde_json::Value,
    },
    OpenSettingsSync,
    OpenSyncedTabs,
    RequestLocalSnapshot {
        request_id: u64,
        reason: String,
    },
    ApplyRemoteChanges {
        delta: Box<SyncRemoteDelta>,
    },
    IncomingTabs {
        tabs: Vec<ReceivedTab>,
        #[serde(default)]
        sender_device_name: Option<String>,
    },
    IncomingCloseTabs {
        urls: Vec<String>,
        #[serde(default)]
        sender_device_name: Option<String>,
    },
    ConfirmCanLinkAccount {
        warning: SyncMergeWarning,
    },
    ConfirmRemoteSpaceDelete {
        prompt: PendingRemoteSpaceDelete,
    },
    WipeLocalData,
    TabSentConfirmation {
        target_label: String,
    },
    /// OS keyring broker operations (executed in the trusted UI process via `SecretStore`).
    SecretGet {
        request_id: u64,
        key: String,
    },
    SecretSet {
        request_id: u64,
        key: String,
        label: String,
        value: String,
    },
    SecretDelete {
        request_id: u64,
        key: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_endpoints_point_to_mozilla_production() {
        let ep = SyncEndpoints::default();
        assert_eq!(ep.content_url, "https://accounts.firefox.com/");
        assert_eq!(ep.webchannel_origin(), "https://accounts.firefox.com");
        assert_eq!(ep.client_id, "5882386c6d801776");
    }

    #[test]
    fn webchannel_origin_keeps_loopback_port_and_drops_path() {
        let ep = SyncEndpoints {
            content_url: "http://127.0.0.1:8940/oauth/".to_string(),
            ..SyncEndpoints::default()
        };
        assert_eq!(ep.webchannel_origin(), "http://127.0.0.1:8940");
    }

    #[test]
    fn default_engines_match_old_zendia() {
        let e = SyncEnginesConfig::default();
        assert!(e.bookmarks && e.history && e.passwords && e.addons && e.prefs && e.tabs);
        assert!(!e.spaces && !e.spaces_normal_tabs && !e.addresses && !e.creditcards);
    }

    #[test]
    fn sanitize_device_name_strips_control_and_caps_255() {
        assert_eq!(
            sanitize_device_name("  My\x07Laptop\u{E001}  "),
            "My\u{FFFD}Laptop\u{FFFD}"
        );
        assert_eq!(sanitize_device_name(&"a".repeat(300)).chars().count(), 255);
    }
}
