/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Per-site security state, permissions, tracking protection, site data summary, and extension contributions
//! surfaced by the address bar identity button and Site Data Panel.

use crate::contributions::{ContributionId, ContributionSource};

/// Connection and origin security classification for a tab's current URL.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SiteSecurityState {
    Secure,
    #[default]
    NotSecure,
    Internal,
    File,
    Local,
    Extension,
}

impl SiteSecurityState {
    /// The site panel's security pill text, as the old fork words it. Internal pages have no pill.
    pub fn label(self) -> &'static str {
        match self {
            Self::Secure => "Secure",
            Self::NotSecure | Self::File | Self::Local => "Not Secure",
            Self::Internal => "Internal Page",
            Self::Extension => "Extension",
        }
    }

    /// The site panel's security pill icon.
    pub fn icon(self) -> &'static str {
        match self {
            Self::Secure => "lock",
            Self::NotSecure | Self::File | Self::Local => "not-secure",
            Self::Internal => "window",
            Self::Extension => "extension",
        }
    }

    /// Toolbar identity icon name shown inside the location bar.
    pub fn toolbar_icon(self) -> &'static str {
        match self {
            Self::Secure => "lock",
            Self::NotSecure => "not-secure",
            Self::Internal => "window",
            Self::File => "document",
            Self::Local => "globe",
            Self::Extension => "extension",
        }
    }

    /// Whether this security state should render in warning/danger red.
    pub fn is_warning(self) -> bool {
        matches!(self, Self::NotSecure)
    }

    /// Whether HTTP/HTTPS site controls (tracking protection, sharing, cookies) apply to this page.
    pub fn is_web_page(self) -> bool {
        matches!(self, Self::Secure | Self::NotSecure)
    }
}

/// Site permissions the old fork lists in its site panel and Page Info, each stored per site.
///
/// The engine enforces only some of them (location, microphone, notifications, autoplay); the others are stored so the
/// panel and Page Info match the fork, and take effect as the engine gains the feature.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SitePermissionKind {
    Camera,
    Microphone,
    Location,
    Notifications,
    Autoplay,
    Popups,
    ScreenShare,
    Xr,
    Cookies,
    PersistentStorage,
    Install,
    Shortcuts,
    FocusTabByPrompt,
    OpenProtocolHandler,
    RegisterProtocolHandler,
    Midi,
    MidiSysex,
    Serial,
    LocalNetwork,
    LoopbackNetwork,
    Speaker,
}

impl SitePermissionKind {
    /// Every kind, in the order Page Info lists them (sorted by label), then "Open applications", which only the
    /// site panel shows.
    pub const ALL: &'static [Self] = &[
        Self::LocalNetwork,
        Self::Midi,
        Self::MidiSysex,
        Self::Serial,
        Self::LoopbackNetwork,
        Self::Xr,
        Self::Location,
        Self::RegisterProtocolHandler,
        Self::Autoplay,
        Self::Install,
        Self::Shortcuts,
        Self::Speaker,
        Self::Notifications,
        Self::Cookies,
        Self::ScreenShare,
        Self::PersistentStorage,
        Self::FocusTabByPrompt,
        Self::Popups,
        Self::Camera,
        Self::Microphone,
        Self::OpenProtocolHandler,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Camera => "camera",
            Self::Microphone => "microphone",
            Self::Location => "location",
            Self::Notifications => "notifications",
            Self::Autoplay => "autoplay",
            Self::Popups => "popups",
            Self::ScreenShare => "screen_share",
            Self::Xr => "xr",
            Self::Cookies => "cookies",
            Self::PersistentStorage => "persistent_storage",
            Self::Install => "install",
            Self::Shortcuts => "shortcuts",
            Self::FocusTabByPrompt => "focus_tab_by_prompt",
            Self::OpenProtocolHandler => "open_protocol_handler",
            Self::RegisterProtocolHandler => "register_protocol_handler",
            Self::Midi => "midi",
            Self::MidiSysex => "midi_sysex",
            Self::Serial => "serial",
            Self::LocalNetwork => "local_network",
            Self::LoopbackNetwork => "loopback_network",
            Self::Speaker => "speaker",
        }
    }

    /// Accepts the names from [`Self::as_str`] and the old fork's permission ids (`geo`, `desktop-notification`, ...).
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "camera" => Some(Self::Camera),
            "microphone" | "mic" => Some(Self::Microphone),
            "location" | "geo" | "geolocation" => Some(Self::Location),
            "notifications" | "notification" | "desktop_notification" => Some(Self::Notifications),
            "autoplay" | "autoplay_media" => Some(Self::Autoplay),
            "popups" | "popup" => Some(Self::Popups),
            "screen_share" | "screen" => Some(Self::ScreenShare),
            "xr" => Some(Self::Xr),
            "cookies" | "cookie" => Some(Self::Cookies),
            "persistent_storage" => Some(Self::PersistentStorage),
            "install" => Some(Self::Install),
            "shortcuts" => Some(Self::Shortcuts),
            "focus_tab_by_prompt" => Some(Self::FocusTabByPrompt),
            "open_protocol_handler" => Some(Self::OpenProtocolHandler),
            "register_protocol_handler" => Some(Self::RegisterProtocolHandler),
            "midi" => Some(Self::Midi),
            "midi_sysex" => Some(Self::MidiSysex),
            "serial" => Some(Self::Serial),
            "local_network" => Some(Self::LocalNetwork),
            "loopback_network" => Some(Self::LoopbackNetwork),
            "speaker" => Some(Self::Speaker),
            _ => None,
        }
    }

    /// The old fork's name for the permission, as its site panel and Page Info show it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Camera => "Use the camera",
            Self::Microphone => "Use the microphone",
            Self::Location => "Access your location",
            Self::Notifications => "Send notifications",
            Self::Autoplay => "Autoplay",
            Self::Popups => "Third-party redirects",
            Self::ScreenShare => "Share the screen",
            Self::Xr => "Access virtual reality devices",
            Self::Cookies => "Set cookies",
            Self::PersistentStorage => "Store data in persistent storage",
            Self::Install => "Install add-ons",
            Self::Shortcuts => "Override keyboard shortcuts",
            Self::FocusTabByPrompt => "Switch to this tab",
            Self::OpenProtocolHandler => "Open applications",
            Self::RegisterProtocolHandler => "Ask to open app links",
            Self::Midi => "Access MIDI devices",
            Self::MidiSysex => "Access MIDI devices with SysEx support",
            Self::Serial => "Access serial ports",
            Self::LocalNetwork => "Access local network devices",
            Self::LoopbackNetwork => "Access this device",
            Self::Speaker => "Select speakers",
        }
    }

    /// The icon of the permission's row in the site panel.
    pub fn icon(self) -> &'static str {
        match self {
            Self::Camera => "camera",
            Self::Microphone => "microphone",
            Self::Location => "location",
            Self::Notifications => "notifications",
            Self::Autoplay => "autoplay",
            Self::Popups => "popups",
            Self::ScreenShare => "screen-share",
            Self::Xr => "xr",
            Self::PersistentStorage => "storage",
            Self::Install => "extension",
            Self::Cookies => "cookies",
            Self::Shortcuts => "keyboard",
            Self::FocusTabByPrompt => "tab",
            Self::OpenProtocolHandler | Self::RegisterProtocolHandler => "open-app",
            Self::Midi | Self::MidiSysex => "midi",
            Self::Serial => "serial-port",
            Self::LocalNetwork => "local-network",
            Self::LoopbackNetwork => "this-device",
            Self::Speaker => "speaker",
        }
    }

    /// The row's icon in `state`: blocked kinds that have one show the Slash variant (IconGuide.md, section 2), and
    /// the slash draws on when the state changes (section 6).
    pub fn icon_for(self, state: PermissionState) -> &'static str {
        let blocked = matches!(state, PermissionState::Block | PermissionState::BlockAll);
        match (self, blocked) {
            (Self::Camera, true) => "camera-blocked",
            (Self::Microphone, true) => "microphone-blocked",
            (Self::Notifications, true) => "notifications-blocked",
            (Self::Popups, true) => "popups-blocked",
            (Self::Autoplay, true) => "autoplay-blocked",
            _ => self.icon(),
        }
    }

    /// Whether the engine's permission manager stores and enforces this kind itself (it persists those decisions;
    /// the core mirrors them from each view's state).
    pub fn is_engine_permission(self) -> bool {
        matches!(
            self,
            Self::Camera | Self::Location | Self::Microphone | Self::Notifications
        )
    }

    /// The states Page Info offers for this kind, in its order, besides "Use Default".
    pub fn page_info_states(self) -> &'static [PermissionState] {
        use PermissionState::*;
        match self {
            Self::Autoplay => &[Allow, Block, BlockAll],
            Self::Cookies => &[Allow, AllowSession, Block],
            Self::Shortcuts | Self::Popups => &[Allow, Block],
            Self::RegisterProtocolHandler | Self::Speaker | Self::ScreenShare => &[Prompt, Block],
            Self::FocusTabByPrompt => &[Prompt, Allow],
            _ => &[Prompt, Allow, Block],
        }
    }

    /// The kind's state when the site has no decision of its own ("Use Default" in Page Info).
    pub fn default_state(self) -> PermissionState {
        match self {
            // The engine's default autoplay policy is "block-audio", which Page Info calls "Block Audio".
            Self::Autoplay | Self::Popups => PermissionState::Block,
            Self::Cookies | Self::Shortcuts => PermissionState::Allow,
            _ => PermissionState::Prompt,
        }
    }
}

/// Effective permission grant state for one [`SitePermissionKind`] on a site origin.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PermissionState {
    Allow,
    Block,
    #[default]
    Prompt,
    /// Cookies only: "Allow for Session".
    AllowSession,
    /// Autoplay only: "Block Audio and Video" (`Block` is "Block Audio").
    BlockAll,
}

impl PermissionState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Block => "block",
            Self::Prompt => "prompt",
            Self::AllowSession => "allow_session",
            Self::BlockAll => "block_all",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "allow" | "allowed" => Some(Self::Allow),
            "block" | "blocked" => Some(Self::Block),
            "prompt" | "ask" | "default" => Some(Self::Prompt),
            "allow_session" | "allow-session" => Some(Self::AllowSession),
            "block_all" | "block-all" => Some(Self::BlockAll),
            _ => None,
        }
    }

    /// The state line under a row in the site panel. The fork shows none for "Allow for Session".
    pub fn label(self) -> &'static str {
        match self {
            Self::Allow => "Allowed",
            Self::Block | Self::BlockAll => "Blocked",
            Self::Prompt => "Ask",
            Self::AllowSession => "",
        }
    }

    /// The radio's label in Page Info for `kind`.
    pub fn page_info_label(self, kind: SitePermissionKind) -> &'static str {
        match (self, kind) {
            (Self::Allow, SitePermissionKind::Autoplay) => "Allow Audio and Video",
            (Self::Block, SitePermissionKind::Autoplay) => "Block Audio",
            (Self::BlockAll, _) => "Block Audio and Video",
            (Self::AllowSession, _) => "Allow for Session",
            (Self::Allow, _) => "Allow",
            (Self::Block, _) => "Block",
            (Self::Prompt, _) => "Always Ask",
        }
    }

    /// Whether the row's circle is at full opacity (`[state="allow"]` in the fork).
    pub fn is_allowing(self) -> bool {
        self == Self::Allow
    }

    /// The site panel's single-click toggle, as the fork's: Allow becomes Block, Block (either kind) becomes Allow,
    /// and other states do not change.
    pub fn toggled(self) -> Self {
        match self {
            Self::Allow => Self::Block,
            Self::Block | Self::BlockAll => Self::Allow,
            other => other,
        }
    }
}

/// One permission entry associated with a site origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SitePermission {
    pub kind: SitePermissionKind,
    pub state: PermissionState,
}

/// Cookie and storage usage summary for a site origin.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SiteDataSummary {
    pub cookie_count: u32,
    pub storage_bytes: u64,
}

impl SiteDataSummary {
    pub fn is_empty(self) -> bool {
        self.cookie_count == 0 && self.storage_bytes == 0
    }

    /// Formats a concise human-readable subtitle such as `"4 cookies · 128 KB"`.
    pub fn format_summary(self) -> String {
        if self.is_empty() {
            return "No stored data".to_string();
        }
        let cookie_word = if self.cookie_count == 1 { "cookie" } else { "cookies" };
        if self.storage_bytes == 0 {
            return format!("{} {cookie_word}", self.cookie_count);
        }
        let size = if self.storage_bytes >= 1_048_576 {
            format!("{:.1} MB", self.storage_bytes as f64 / 1_048_576.0)
        } else if self.storage_bytes >= 1024 {
            format!("{} KB", (self.storage_bytes + 511) / 1024)
        } else {
            format!("{} B", self.storage_bytes)
        };
        if self.cookie_count == 0 {
            size
        } else {
            format!("{} {cookie_word} · {size}", self.cookie_count)
        }
    }
}

/// Extension action contributed by ExtensionServer for the site data panel's Extensions grid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiteExtension {
    pub id: ContributionId,
    pub name: String,
    pub icon: String,
    pub enabled: bool,
    pub badge_text: Option<String>,
    pub command: String,
    pub source: ContributionSource,
}

impl SiteExtension {
    /// Returns the underlying [`ExtensionId`](crate::modules::ExtensionId) when backed by an extension contribution.
    pub fn extension_id(&self) -> Option<crate::modules::ExtensionId> {
        match &self.source {
            ContributionSource::Extension { extension_id } => {
                Some(crate::modules::ExtensionId::new(extension_id.clone()))
            }
            _ => None,
        }
    }
}

/// Live content blocking status reported by the engine (`WebView::ContentBlockingState`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ContentBlockingStatus {
    #[default]
    Unavailable,
    Disabled,
    SiteDisabled,
    Enabled,
    NoRules,
}

impl ContentBlockingStatus {
    pub fn is_enabled(self) -> bool {
        matches!(self, Self::Enabled | Self::NoRules)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Enabled => "Enabled",
            Self::SiteDisabled => "Disabled for this site",
            Self::Disabled => "Disabled",
            Self::NoRules => "No rules loaded",
            Self::Unavailable => "Unavailable",
        }
    }
}

/// One resource blocked on the page by Ladybird's content blocker (`WebView::BlockedResource`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockedResource {
    pub host: String,
    pub kind: String,
}

/// Per-tab content blocking snapshot received via `view_content_blocking_change` (`WebView::ContentBlockingSnapshot`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TabContentBlocking {
    pub site: Option<String>,
    pub status: ContentBlockingStatus,
    pub blocked_resources: Vec<BlockedResource>,
}

impl TabContentBlocking {
    pub fn enabled(&self) -> bool {
        self.status.is_enabled()
    }

    pub fn can_toggle(&self) -> bool {
        self.site.is_some() && (self.enabled() || self.status == ContentBlockingStatus::SiteDisabled)
    }

    /// Takes on what the exceptions say of its site. `turned_on` when the blocker was just switched on for the browser.
    pub fn follow_exceptions(&mut self, exceptions: &std::collections::BTreeSet<String>, turned_on: bool) {
        if self.status == ContentBlockingStatus::Unavailable {
            return;
        }
        let Some(site) = &self.site else {
            return;
        };
        if self.status == ContentBlockingStatus::Disabled && !turned_on {
            return;
        }
        if exceptions.contains(site) {
            self.status = ContentBlockingStatus::SiteDisabled;
        } else if !self.status.is_enabled() {
            self.status = ContentBlockingStatus::Enabled;
        }
    }
}

/// Security, permissions, tracking protection, and site data state for a single site origin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiteInfo {
    pub origin: String,
    pub host: String,
    pub security: SiteSecurityState,
    pub tracking_protection_enabled: bool,
    /// Live engine content blocking state for the active tab, when available (`view_content_blocking_change`).
    pub content_blocking: Option<TabContentBlocking>,
    pub permissions: Vec<SitePermission>,
    pub data: SiteDataSummary,
    pub bookmarked: bool,
    pub reader_mode_available: bool,
    /// The active tab shows the page in reader view (per tab; set by [`crate::model::BrowserModel::active_site_info`]).
    pub reader_mode_active: bool,
    /// Kinds the active tab is using right now without a stored decision (a microphone capture, for instance); the
    /// fork lists them as allowed rows.
    pub in_use: Vec<SitePermissionKind>,
    /// The link schemes (`mailto`, `zoommtg`) the site may always open in their apps without asking, as Firefox keeps
    /// them: one choice per site and scheme ("Always allow <site> to open <scheme> links").
    pub open_schemes: Vec<String>,
    /// The sites embedded in this one that may use their own cookies here (the Storage Access API), by origin.
    pub storage_access: Vec<String>,
    /// The embedded sites the user refused that.
    pub storage_access_blocked: Vec<String>,
}

impl SiteInfo {
    /// Constructs default site info derived from a tab URL.
    pub fn for_url(url: &str) -> Self {
        let security = security_state_for_url(url);
        let origin = origin_for_url(url);
        let host = host_for_url(url);
        Self {
            origin,
            host,
            security,
            tracking_protection_enabled: security.is_web_page(),
            content_blocking: None,
            permissions: Vec::new(),
            data: SiteDataSummary::default(),
            bookmarked: false,
            reader_mode_available: false,
            reader_mode_active: false,
            in_use: Vec::new(),
            open_schemes: Vec::new(),
            storage_access: Vec::new(),
            storage_access_blocked: Vec::new(),
        }
    }

    /// The site panel's permission rows: every stored decision that is not "ask", in the order they were made, then
    /// the kinds in use without a decision, as allowed (the fork's `_sharingState` rows).
    pub fn visible_permissions(&self) -> Vec<SitePermission> {
        let mut rows: Vec<SitePermission> = self
            .permissions
            .iter()
            .filter(|perm| perm.state != PermissionState::Prompt)
            .copied()
            .collect();
        for kind in &self.in_use {
            if !rows.iter().any(|row| row.kind == *kind) {
                rows.push(SitePermission {
                    kind: *kind,
                    state: PermissionState::Allow,
                });
            }
        }
        // The schemes the site may open show as one "Open applications" row; changing it forgets them.
        if !self.open_schemes.is_empty()
            && !rows
                .iter()
                .any(|row| row.kind == SitePermissionKind::OpenProtocolHandler)
        {
            rows.push(SitePermission {
                kind: SitePermissionKind::OpenProtocolHandler,
                state: PermissionState::Allow,
            });
        }
        rows
    }

    /// Whether the site may open links of `scheme` in their app without asking: it may open every scheme, or the user
    /// chose "Always allow" for this one.
    pub fn may_open_scheme(&self, scheme: &str) -> bool {
        self.permission_state(SitePermissionKind::OpenProtocolHandler) == PermissionState::Allow
            || self
                .open_schemes
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(scheme))
    }

    /// Remembers "Always allow this site to open `scheme` links". Returns whether it was new.
    pub fn allow_scheme(&mut self, scheme: &str) -> bool {
        let scheme = scheme.to_ascii_lowercase();
        if scheme.is_empty() || self.open_schemes.contains(&scheme) {
            return false;
        }
        self.open_schemes.push(scheme);
        true
    }

    /// Returns the effective state for `kind` (`Prompt` when unset).
    pub fn permission_state(&self, kind: SitePermissionKind) -> PermissionState {
        self.permissions
            .iter()
            .find(|perm| perm.kind == kind)
            .map(|perm| perm.state)
            .unwrap_or(PermissionState::Prompt)
    }

    /// Updates or inserts `kind` to `state`. Setting `Prompt` removes the explicit override.
    pub fn set_permission(&mut self, kind: SitePermissionKind, state: PermissionState) {
        if kind == SitePermissionKind::OpenProtocolHandler && state != PermissionState::Allow {
            self.open_schemes.clear();
        }
        if let Some(existing) = self.permissions.iter_mut().find(|perm| perm.kind == kind) {
            if state == PermissionState::Prompt {
                self.permissions.retain(|perm| perm.kind != kind);
            } else {
                existing.state = state;
            }
        } else if state != PermissionState::Prompt {
            self.permissions.push(SitePermission { kind, state });
        }
    }

    /// Clears cookies and local storage counts for this origin.
    pub fn clear_data(&mut self) {
        self.data = SiteDataSummary::default();
    }
}

/// What a site (a base domain and its subdomains) stores, as the engine reports it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SiteDataUsage {
    pub base_domain: String,
    pub has_cookies: bool,
    pub has_storage: bool,
    pub storage_bytes: u64,
}

impl SiteDataUsage {
    pub fn has_data(&self) -> bool {
        self.has_cookies || self.has_storage
    }
}

/// Page Info's tabs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PageInfoSection {
    #[default]
    General,
    Media,
    Permissions,
    Security,
}

impl PageInfoSection {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "general" => Some(Self::General),
            "media" => Some(Self::Media),
            "permissions" | "perm" => Some(Self::Permissions),
            "security" => Some(Self::Security),
            _ => None,
        }
    }
}

/// The add-ons store the site panel's `+` and "Add Extensions" open, as in the old fork.
pub const GET_EXTENSIONS_URL: &str = "https://addons.mozilla.org/en-US/firefox/";

/// The Chrome Web Store, the `+` tile's second choice (the ExtensionServer installs from both).
pub const CHROME_WEB_STORE_URL: &str = "https://chromewebstore.google.com/";

/// Whether `url` is a page of a store that installs extensions with its own buttons, which need the ExtensionServer.
pub fn is_extension_store_page(url: &str) -> bool {
    ["https://addons.mozilla.org", "https://chromewebstore.google.com"]
        .iter()
        .any(|origin| {
            url.strip_prefix(origin)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#']))
        })
}

/// An extension store `site.get_extensions` can open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ExtensionStore {
    /// addons.mozilla.org.
    #[default]
    Firefox,
    /// The Chrome Web Store.
    Chrome,
}

impl ExtensionStore {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "firefox" | "amo" | "mozilla" => Some(Self::Firefox),
            "chrome" | "cws" => Some(Self::Chrome),
            _ => None,
        }
    }

    pub fn url(self) -> &'static str {
        match self {
            Self::Firefox => GET_EXTENSIONS_URL,
            Self::Chrome => CHROME_WEB_STORE_URL,
        }
    }
}

/// Classifies the [`SiteSecurityState`] of a URL string.
pub fn security_state_for_url(url: &str) -> SiteSecurityState {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return SiteSecurityState::Internal;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("https://") {
        SiteSecurityState::Secure
    } else if lower.starts_with("http://") {
        SiteSecurityState::NotSecure
    } else if lower == "about:blank" || lower.starts_with("about:blank#") || lower.starts_with("about:blank?") {
        // The old fork treats a blank page like any page without a secure connection, not as a browser page.
        SiteSecurityState::Local
    } else if lower.starts_with("about:") || lower.starts_with("ladybird:") {
        SiteSecurityState::Internal
    } else if lower.starts_with("file://") {
        SiteSecurityState::File
    } else if lower.starts_with("chrome-extension://") || lower.starts_with("moz-extension://") {
        SiteSecurityState::Extension
    } else if lower.starts_with("local:") {
        SiteSecurityState::Local
    } else {
        SiteSecurityState::NotSecure
    }
}

/// The host the engine's content blocker matches a page by: lowercase, no port, no trailing dot, `http(s)` only
/// (`Web::content_blocking_site`).
pub fn content_blocking_host(url: &str) -> Option<String> {
    let lower = url.trim().to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit_once('@').map(|(_, h)| h).unwrap_or(authority);
    let host = if host_port.starts_with('[') {
        host_port.split_inclusive(']').next().unwrap_or(host_port)
    } else {
        host_port.split(':').next().unwrap_or(host_port)
    };
    let host = host.trim_end_matches('.');
    (!host.is_empty()).then(|| host.to_string())
}

/// Extracts a normalized origin key (such as `https://zendia.local` or `http://127.0.0.1:8080`) for `url`.
pub fn origin_for_url(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return "about:blank".to_string();
    }
    if let Some((scheme, rest)) = trimmed.split_once("://") {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        if authority.is_empty() {
            return format!("{}://", scheme.to_ascii_lowercase());
        }
        return format!("{}://{}", scheme.to_ascii_lowercase(), authority.to_ascii_lowercase());
    }
    if let Some((scheme, path)) = trimmed.split_once(':') {
        let page = path.split(['?', '#']).next().unwrap_or("");
        return format!("{}:{}", scheme.to_ascii_lowercase(), page);
    }
    trimmed.to_ascii_lowercase()
}

/// Extracts the display host (or internal page identifier) from `url`.
pub fn host_for_url(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return "about:blank".to_string();
    }
    if let Some((_, rest)) = trimmed.split_once("://") {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        let without_user = authority.rsplit_once('@').map(|(_, h)| h).unwrap_or(authority);
        if !without_user.is_empty() {
            return without_user.to_string();
        }
    }
    trimmed.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_security_states_across_schemes() {
        assert_eq!(
            security_state_for_url("https://zendia.local/docs"),
            SiteSecurityState::Secure
        );
        assert_eq!(
            security_state_for_url("http://127.0.0.1:8080/index.html"),
            SiteSecurityState::NotSecure
        );
        assert_eq!(security_state_for_url("about:newtab"), SiteSecurityState::Internal);
        assert_eq!(security_state_for_url("about:blank"), SiteSecurityState::Local);
        assert_eq!(security_state_for_url("file:///etc/hosts"), SiteSecurityState::File);
        assert_eq!(
            security_state_for_url("chrome-extension://abc/popup.html"),
            SiteSecurityState::Extension
        );
        assert!(SiteSecurityState::NotSecure.is_warning());
        assert!(!SiteSecurityState::Secure.is_warning());
    }

    #[test]
    fn store_pages_are_recognised_by_their_exact_origin() {
        for url in [
            GET_EXTENSIONS_URL,
            CHROME_WEB_STORE_URL,
            "https://chromewebstore.google.com",
            "https://addons.mozilla.org?q=x",
        ] {
            assert!(is_extension_store_page(url), "{url}");
        }
        for url in [
            "http://addons.mozilla.org/",
            "https://addons.mozilla.org.evil.test/",
            "https://addons.mozilla.org:8443/",
            "https://evil.test/https://addons.mozilla.org/",
        ] {
            assert!(!is_extension_store_page(url), "{url}");
        }
    }

    #[test]
    fn permission_kinds_round_trip_and_accept_the_forks_ids() {
        for kind in SitePermissionKind::ALL {
            assert_eq!(SitePermissionKind::parse(kind.as_str()), Some(*kind));
        }
        assert_eq!(SitePermissionKind::ALL.len(), 21);
        assert_eq!(SitePermissionKind::parse("geo"), Some(SitePermissionKind::Location));
        assert_eq!(
            SitePermissionKind::parse("desktop-notification"),
            Some(SitePermissionKind::Notifications)
        );
        assert_eq!(
            SitePermissionKind::parse("persistent-storage"),
            Some(SitePermissionKind::PersistentStorage)
        );
        assert_eq!(SitePermissionKind::Popups.label(), "Third-party redirects");
    }

    #[test]
    fn extracts_origin_and_host_cleanly() {
        assert_eq!(
            origin_for_url("HTTPS://Zendia.Local/docs?q=1#top"),
            "https://zendia.local"
        );
        assert_eq!(
            origin_for_url("http://127.0.0.1:8080/page.html"),
            "http://127.0.0.1:8080"
        );
        assert_eq!(origin_for_url("about:settings#general"), "about:settings");
        assert_eq!(host_for_url("https://zendia.local/docs"), "zendia.local");
        assert_eq!(host_for_url("http://127.0.0.1:8080/"), "127.0.0.1:8080");
    }

    #[test]
    fn updates_permissions_and_formats_site_data_summary() {
        let mut info = SiteInfo::for_url("https://zendia.local/docs");
        assert!(info.tracking_protection_enabled);
        assert!(info.visible_permissions().is_empty());

        info.set_permission(SitePermissionKind::Camera, PermissionState::Allow);
        info.set_permission(SitePermissionKind::Location, PermissionState::Block);
        assert_eq!(
            info.visible_permissions()
                .iter()
                .map(|perm| perm.kind)
                .collect::<Vec<_>>(),
            vec![SitePermissionKind::Camera, SitePermissionKind::Location],
            "rows keep the order the permissions were set in, as the fork's do"
        );
        assert_eq!(
            info.permission_state(SitePermissionKind::Camera),
            PermissionState::Allow
        );
        assert_eq!(info.visible_permissions().len(), 2);

        info.set_permission(SitePermissionKind::Camera, PermissionState::Prompt);
        assert_eq!(
            info.permission_state(SitePermissionKind::Camera),
            PermissionState::Prompt
        );
        assert_eq!(info.visible_permissions().len(), 1);

        info.data = SiteDataSummary {
            cookie_count: 3,
            storage_bytes: 24 * 1024,
        };
        assert_eq!(info.data.format_summary(), "3 cookies · 24 KB");
        info.clear_data();
        assert_eq!(info.data.format_summary(), "No stored data");
    }
}
