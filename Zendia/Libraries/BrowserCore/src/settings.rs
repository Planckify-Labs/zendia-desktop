/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Native settings catalog, profile settings, command bindings, and live search.
//!
//! Each setting entry binds to an existing profile setting and command on [`BrowserModel`] where one already exists
//! (layout, compact mode, sidebar side, theme, vim mode, statusline, side panels, agents, web chat). Profile settings
//! introduced by Phase 13 (Glance triggers, pinned tab close behavior, vertical tab options, workspace behaviors,
//! agent automation toggles) live in [`BrowserSettings`].

use crate::agent::{AGENT_PANEL_ID, AGENTS_PANEL_ID};
use crate::commands::Command;
use crate::contributions::{SidePanelId, SidePanelLayout, SidePanelSide};
use crate::input_state::{Mascot, StatuslineShow, VimWindowColour};
use crate::model::{AgentId, BrowserModel, CompactHide, SidebarSide, ThemeScheme, ToolbarLayout};
use crate::webchat::WEBCHAT_PANEL_ID;

/// Top-level navigation groups in Zendia's native settings window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SettingsGroupId {
    General,
    Search,
    Privacy,
    #[default]
    LookAndFeel,
    TabManagement,
    Spaces,
    Glance,
    Vim,
    Agents,
    WebChat,
    Downloads,
    Extensions,
    Passwords,
    Permissions,
    Shortcuts,
    Sync,
}

impl SettingsGroupId {
    /// All groups in sidebar display order.
    pub const ALL: &'static [Self] = &[
        Self::General,
        Self::Search,
        Self::Privacy,
        Self::Passwords,
        Self::Permissions,
        Self::Shortcuts,
        Self::Sync,
        Self::LookAndFeel,
        Self::TabManagement,
        Self::Spaces,
        Self::Glance,
        Self::Vim,
        Self::Agents,
        Self::WebChat,
        Self::Downloads,
        Self::Extensions,
    ];

    /// The browser's own groups (the old Zendia's Firefox sections), shown first.
    pub const BROWSER_GROUPS: &'static [Self] = &[
        Self::General,
        Self::Search,
        Self::Privacy,
        Self::Passwords,
        Self::Permissions,
        Self::Shortcuts,
        Self::Sync,
    ];

    /// Groups matching Zen's settings sidebar (shown above the Zendia divider).
    pub const ZEN_GROUPS: &'static [Self] = &[Self::LookAndFeel, Self::TabManagement, Self::Spaces, Self::Glance];

    /// Zendia-specific settings groups.
    pub const ZENDIA_GROUPS: &'static [Self] = &[Self::Vim, Self::Agents, Self::WebChat, Self::Downloads];

    /// Module and service groups (extensions, background services).
    pub const MODULE_GROUPS: &'static [Self] = &[Self::Extensions];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Search => "search",
            Self::Privacy => "privacy",
            Self::LookAndFeel => "look-and-feel",
            Self::TabManagement => "tab-management",
            Self::Spaces => "spaces",
            Self::Glance => "glance",
            Self::Vim => "vim",
            Self::Agents => "agents",
            Self::WebChat => "webchat",
            Self::Downloads => "downloads",
            Self::Extensions => "extensions",
            Self::Passwords => "passwords",
            Self::Permissions => "permissions",
            Self::Shortcuts => "shortcuts",
            Self::Sync => "sync",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "general" | "startup" | "default-browser" | "default_browser" | "import" | "spellcheck" | "spelling"
            | "language" | "languages" | "translation" | "translations" | "applications" | "handlers" => {
                Some(Self::General)
            }
            "sync" | "account" | "firefox-account" | "mozilla-account" | "fxa" => Some(Self::Sync),
            "look-and-feel" | "look_and_feel" | "looks" | "appearance" | "theme" => Some(Self::LookAndFeel),
            "tab-management" | "tab_management" | "tabs" | "pinned" => Some(Self::TabManagement),
            "spaces" | "workspaces" => Some(Self::Spaces),
            "glance" => Some(Self::Glance),
            "vim" | "vim-mode" | "keys" => Some(Self::Vim),
            "shortcuts" | "keyboard-shortcuts" | "keyboard" => Some(Self::Shortcuts),
            "agents" | "agent" | "ai" => Some(Self::Agents),
            "webchat" | "web-chat" | "chat" => Some(Self::WebChat),
            "downloads" | "download" | "download-manager" => Some(Self::Downloads),
            "extensions" | "services" | "extensions-services" => Some(Self::Extensions),
            "passwords" | "logins" | "autofill" | "passwords-and-autofill" => Some(Self::Passwords),
            "privacy"
            | "privacy-and-security"
            | "security"
            | "cookies"
            | "site-data"
            | "doh"
            | "dns"
            | "https-only"
            | "tracking-protection"
            | "clear-data"
            | "clear-history"
            | "certificates" => Some(Self::Privacy),
            "permissions" | "notifications" | "site-permissions" => Some(Self::Permissions),
            "search" | "search-engine" | "search-engines" => Some(Self::Search),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Search => "Search",
            Self::Privacy => "Privacy & Security",
            Self::LookAndFeel => "Look and Feel",
            Self::TabManagement => "Tab Management",
            Self::Spaces => "Spaces",
            Self::Glance => "Glance",
            Self::Vim => "Vim Mode",
            Self::Agents => "Agents",
            Self::WebChat => "Web Chat",
            Self::Downloads => "Downloads",
            Self::Extensions => "Extensions & Services",
            Self::Passwords => "Passwords and Autofill",
            Self::Permissions => "Permissions",
            Self::Shortcuts => "Keyboard Shortcuts",
            Self::Sync => "Sync",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Search => "search",
            Self::Privacy => "privacy",
            Self::LookAndFeel => "appearance",
            Self::TabManagement => "tab",
            Self::Spaces => "spaces",
            Self::Glance => "glance",
            Self::Vim => "keyboard",
            Self::Agents => "agent",
            Self::WebChat => "web-chat",
            Self::Downloads => "downloads",
            Self::Extensions => "extension",
            Self::Passwords => "key",
            Self::Permissions => "permissions",
            Self::Shortcuts => "keyboard",
            Self::Sync => "sync",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::General => {
                "Default browser, importing browser data, languages, translations, spell checking, and applications"
            }
            Self::Search => "Default search engine and search suggestions",
            Self::Privacy => {
                "Tracking protection, cookies and site data, history, permissions, HTTPS-Only Mode, DNS over HTTPS, and certificates"
            }
            Self::LookAndFeel => "Browser layout, vertical tabs, compact mode, window dragging, and theme",
            Self::TabManagement => "Tab cycling, pinned tab behavior, and essentials",
            Self::Spaces => "Workspaces, containers, and space routing",
            Self::Glance => "Quick link previews without leaving the current tab",
            Self::Vim => "Optional keyboard-driven browsing and statusline behavior",
            Self::Agents => "Default AI agent, dock layout, instructions, and automation rules",
            Self::WebChat => "Side-panel chat sites and dock layout",
            Self::Downloads => {
                "Connections, proxy and DNS, network adapter, site rules, logins, and which downloads Zendia takes"
            }
            Self::Passwords => "Saved logins, generated passwords, addresses, payment cards and form history",
            Self::Permissions => "Website notifications, location, camera, microphone, and per-site permissions",
            Self::Shortcuts => "See and change the keyboard shortcuts of the standard keymap",
            Self::Sync => "Mozilla account, connected devices, and what syncs across your browsers",
            Self::Extensions => "WebExtensions toolbar items and background service health",
        }
    }
}

/// Modifier key that opens a link in Glance (`zen.glance.activation-method`, `alt` by default in `glance.yaml`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum GlanceTrigger {
    Ctrl,
    #[default]
    Alt,
    Shift,
    Meta,
}

impl GlanceTrigger {
    pub const ALL: &'static [Self] = &[Self::Ctrl, Self::Alt, Self::Shift, Self::Meta];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ctrl => "ctrl",
            Self::Alt => "alt",
            Self::Shift => "shift",
            Self::Meta => "meta",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ctrl" | "control" => Some(Self::Ctrl),
            "alt" | "option" => Some(Self::Alt),
            "shift" => Some(Self::Shift),
            "meta" | "cmd" | "command" | "super" => Some(Self::Meta),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Ctrl => "Ctrl + Click",
            Self::Alt => "Alt + Click",
            Self::Shift => "Shift + Click",
            Self::Meta => "Meta + Click",
        }
    }
}

/// Action performed when closing a pinned tab with the close-tab shortcut (`zen.pinned-tab-manager.close-shortcut-behavior`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum PinnedTabCloseBehavior {
    ResetUnloadSwitch,
    UnloadSwitch,
    ResetSwitch,
    #[default]
    Switch,
    Reset,
    Close,
}

impl PinnedTabCloseBehavior {
    pub const ALL: &'static [Self] = &[
        Self::ResetUnloadSwitch,
        Self::UnloadSwitch,
        Self::ResetSwitch,
        Self::Switch,
        Self::Reset,
        Self::Close,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ResetUnloadSwitch => "reset-unload-switch",
            Self::UnloadSwitch => "unload-switch",
            Self::ResetSwitch => "reset-switch",
            Self::Switch => "switch",
            Self::Reset => "reset",
            Self::Close => "close",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "reset-unload-switch" => Some(Self::ResetUnloadSwitch),
            "unload-switch" => Some(Self::UnloadSwitch),
            "reset-switch" => Some(Self::ResetSwitch),
            "switch" => Some(Self::Switch),
            "reset" => Some(Self::Reset),
            "close" => Some(Self::Close),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::ResetUnloadSwitch => "Reset URL, unload and switch to next tab",
            Self::UnloadSwitch => "Unload and switch to next tab",
            Self::ResetSwitch => "Reset URL and switch to next tab",
            Self::Switch => "Switch to next tab",
            Self::Reset => "Reset URL",
            Self::Close => "Close tab",
        }
    }
}

/// Additional profile settings not already represented on another specialized field of [`BrowserModel`]. They are
/// kept in `<profile>/settings.json` ([`save_browser_settings`]); a setting the file lacks takes its default.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BrowserSettings {
    // Look and Feel
    pub show_new_tab_on_tab_list: bool,
    pub new_tab_button_top: bool,
    pub compact_toolbar_flash_popup: bool,
    pub compact_show_on_hover: bool,
    pub compact_animate_sidebar: bool,
    pub compact_show_background_tab_toast: bool,
    pub window_drag_from_content: bool,
    /// Draw pages and Zendia's own interface at most 60 times a second, instead of as often as the display refreshes.
    pub limit_frame_rate_60: bool,
    pub grey_out_inactive_windows: bool,
    /// Hide sidebar and top toolbar in F11 browser fullscreen and reveal them on edge hover (`browser.fullscreen.autohide`).
    pub fullscreen_autohide: bool,
    /// Two-finger horizontal swipe on a page navigates back and forward (`browser.gesture.swipe.*`).
    pub touchpad_swipe_navigation: bool,
    /// Two-finger pinch on a touchpad zooms the page (`browser.gesture.pinch.*`).
    pub touchpad_pinch_zoom: bool,

    // Liquid Glass appearance (`glass.*`)
    /// Persisted Tokyonight color scheme (`"system"`, `"dark"`, `"light"`).
    pub theme_scheme: String,
    /// Whether websites were put back to following the theme, which happens once in a profile
    /// (`StubBackend::follow_theme_on_websites_once`).
    pub websites_follow_theme_done: bool,
    /// Liquid Glass tinting percentage `0..=100` (default `25` -> `0.25`, Apple macOS 27 default).
    pub glass_tinting_percent: u8,
    /// Liquid Glass frost blur scale percentage `0..=200` (default `100` -> `1.0x` native blur).
    pub glass_blur_percent: u16,
    /// Whether floating glass adapts to what's behind it (default `true`).
    pub glass_adaptive: bool,
    /// Frostier, less transparent glass (`glass.reduce_transparency`, default `false`).
    pub glass_reduce_transparency: bool,
    /// High-contrast glass with stronger borders and ink contrast targets (`glass.increase_contrast`, default `false`).
    pub glass_increase_contrast: bool,
    /// Disable spring/gel motion on glass (`glass.reduce_motion`, default `false`).
    pub glass_reduce_motion: bool,

    // Developer Tools dock preferences
    /// Preferred native DevTools dock position (`"bottom"` or `"right"`).
    pub devtools_dock_side: String,
    /// Preferred native DevTools dock size in logical pixels.
    pub devtools_dock_size: u32,

    // Media & Picture-in-Picture (Zen's `zen.mediacontrols.enabled`, Firefox's `media.videocontrols.picture-in-picture.*`)
    /// Show the sidebar media controls card for background playing tabs (`zen.mediacontrols.enabled`).
    pub media_controls_enabled: bool,
    /// Show the floating Picture-in-Picture toggle over videos ≥ 45 s (`media.videocontrols.picture-in-picture.video-toggle.enabled`).
    pub pip_video_toggle_enabled: bool,
    /// Keep playing videos in Picture-in-Picture when switching tabs (`media.videocontrols.picture-in-picture.enable-when-switching-tabs.enabled`; off by default).
    pub pip_enable_when_switching_tabs: bool,
    /// Respect websites' `disablePictureInPicture` attribute (`media.videocontrols.picture-in-picture.respect-disablePictureInPicture`).
    pub pip_respect_disable_pip: bool,
    /// Control media via keyboard, headset, or desktop widget (MPRIS; `media.hardwaremediakeys.enabled`).
    pub media_hardware_keys_enabled: bool,

    // Tab Management & Spaces
    pub sync_only_pinned_tabs: bool,
    pub hide_default_container_indicator: bool,
    pub force_container_workspace: bool,
    pub close_on_back_with_no_history: bool,
    pub ctrl_tab_switches_recent: bool,
    pub ctrl_tab_ignore_pending_tabs: bool,
    pub ctrl_tab_cycle_by_attribute: bool,
    pub select_recently_used_on_close: bool,
    pub continue_where_left_off: bool,
    /// The home page (`browser.startup.homepage`): what new windows and Alt+Home open. Empty: the address bar, as Zen
    /// opens it for new tabs and windows.
    pub home_page: String,
    /// New tabs open the home page instead of the address bar (Firefox's "New tabs" choice).
    pub new_tab_opens_home: bool,
    /// Toolbar buttons the user took off (Customize Toolbar), by contribution id.
    pub toolbar_hidden: Vec<String>,
    /// Toolbar buttons in the order the user put them, by contribution id; the rest keep their own order after them.
    pub toolbar_order: Vec<String>,
    pub restore_pinned_tabs_on_startup: bool,
    pub separate_essentials_per_container: bool,
    pub pinned_tab_close_behavior: PinnedTabCloseBehavior,
    /// Close the window when closing its last tab (`browser.tabs.closeWindowWithLastTab`; `false` in old Zendia).
    pub close_window_with_last_tab: bool,
    /// Warn before closing a window with multiple loaded tabs (`browser.tabs.warnOnClose`; `false` in old Zendia).
    pub warn_on_close_tabs: bool,
    /// Warn before quitting via keyboard shortcut (`browser.warnOnQuitShortcut`; `true` in old Zendia).
    pub warn_on_quit_shortcut: bool,
    /// Maximum closed normal windows kept for reopening (`browser.sessionstore.max_windows_undo`; `2` in old Zendia).
    pub max_windows_undo: usize,

    // Glance
    pub glance_enabled: bool,
    pub glance_trigger: GlanceTrigger,

    // Vim Mode (`CFG-05`)
    pub vim_leader: String,
    pub vim_timeoutlen: u64,

    // Agents & AI (`ai.*`, `AGK-03`)
    /// Master switch for all built-in AI features (Agents, Web Chat, Ask menus, challenge assistant, and AgentServer).
    pub ai_enabled: bool,
    pub agent_steal_focus: bool,
    pub agent_loop_enabled: bool,
    pub agent_captcha_enabled: bool,
    pub agent_captcha_labels: bool,
    /// Optional agent CLI id (`""` or `"auto"` for smart selection) used for browser subagent turns.
    pub agent_captcha_agent: String,
    /// Optional model id (`""` or `"auto"` for fast vision selection) used for browser subagent turns.
    pub agent_captcha_model: String,
    pub dictation_hold_key: String,
    pub dictation_debug: bool,
    pub dictation_preload: bool,

    // Digital Rights Management (DRM / EME: `media.eme.enabled` in Firefox / old Zendia)
    pub drm_enabled: bool,

    // Downloads
    pub downloads_resume_on_start: bool,
    pub downloads_default_connections: u32,
    pub downloads_preserve_server_mtime: bool,
    pub global_download_speed_limit: Option<u64>,

    // Passwords and autofill (the old Zendia's `signon.*`, `extensions.formautofill.*`, `browser.formfill.enable`)
    /// Offer to save logins (`signon.rememberSignons`).
    pub passwords_remember: bool,
    /// Fill saved logins on page load (`signon.autofillForms`).
    pub passwords_autofill: bool,
    /// Offer generated passwords for new-password fields (`signon.generation.enabled`).
    pub passwords_generate: bool,
    /// Warn about logins of sites that leaked passwords (`signon.management.page.breach-alerts.enabled`).
    pub passwords_breach_alerts: bool,
    /// Fill and save addresses (`extensions.formautofill.addresses.enabled`).
    pub autofill_addresses: bool,
    /// Fill and save payment cards (`extensions.formautofill.creditCards.enabled`).
    pub autofill_cards: bool,
    /// Suggest what was typed in a field before (`browser.formfill.enable`; off in the old Zendia, on here).
    pub form_history: bool,

    // Privacy & Security (`preferences.ftl`, `sanitize.ftl`, old Zendia `privatefox/privacy.yaml`)
    /// Tell websites not to sell or share my data (`privacy.globalprivacycontrol.enabled`; `true` in old Zendia).
    pub global_privacy_control: bool,
    /// Delete cookies and site data when Zendia is closed (`network.cookie.lifetimePolicy` / `sitedata-delete-on-close2`).
    pub delete_cookies_on_close: bool,
    /// Sites allowed (exempt from clear on close) or blocked for cookies and site data.
    pub cookie_exceptions: Vec<crate::privacy::CookieException>,
    /// Whether the library's Media section shows what is in `library_media_folders` (`zen.library.media.enabled`).
    pub library_media_enabled: bool,
    /// The folders the Media section looks through (`zen.library.media.folders`): names such as `downloads` and
    /// `pictures`, or absolute paths, separated by commas.
    pub library_media_folders: String,
    /// Remember history / Never remember history / Use custom settings for history.
    pub history_mode: crate::privacy::HistoryMode,
    /// Remember browsing and download history (used in `HistoryMode::Custom`).
    pub remember_browsing_history: bool,
    /// Clear selected history categories when Zendia closes (`privacy.sanitize.sanitizeOnShutdown`).
    pub clear_history_on_close: bool,
    /// Remembered time span in the Clear Recent History dialog (`privacy.sanitize.timeSpan`; default Last hour).
    pub clear_data_time_span: crate::privacy::ClearTimeSpan,
    /// Remembered checkboxes for Clear Recent History (`privacy.clearHistory.*`).
    pub clear_history_selection: crate::privacy::ClearDataSelection,
    /// Remembered checkboxes for Clear Data (`privacy.clearSiteData.*`).
    pub clear_site_data_selection: crate::privacy::ClearDataSelection,
    /// Remembered checkboxes for Clear History When Zendia Closes (`privacy.clearOnShutdown_v2.*`).
    pub clear_on_shutdown_selection: crate::privacy::ClearDataSelection,
    /// HTTPS-Only Mode (`dom.security.https_only_mode`, `dom.security.https_only_mode_pbm`).
    pub https_only_mode: crate::privacy::HttpsOnlyMode,
    /// Hosts exempt from HTTPS-Only Mode upgrades.
    pub https_only_exceptions: Vec<String>,
    /// DNS over HTTPS protection level (`network.trr.mode`: 0, 2, 3, 5).
    pub doh_mode: crate::privacy::DohMode,
    /// Selected secure DNS provider (`Cloudflare`, `NextDns`, `Quad9`, `Custom`).
    pub doh_provider: crate::privacy::DohProvider,
    /// Custom secure DNS provider URL or host:port (`network.trr.custom_uri`).
    pub doh_custom_uri: String,
    /// Transport type when using a custom DNS server in Ladybird (`tls` or `udp`).
    pub doh_custom_type: crate::privacy::EngineDnsType,
    /// Validate DNSSEC locally when using a custom DNS server.
    pub doh_dnssec: bool,
    /// Domains excluded from DNS over HTTPS (`network.trr.excluded-domains`).
    pub doh_exceptions: Vec<String>,
    /// Block pop-ups and third-party redirects (`dom.disable_open_during_load`; `true` in Firefox).
    pub block_popups: bool,

    // Privacy & Permissions — notifications
    /// Hold website notifications while a window or video is fullscreen (matches downloads' `hold_notifications_in_fullscreen`).
    pub notifications_hold_in_fullscreen: bool,
    /// Do Not Disturb: hold all website notifications until turned off.
    pub notifications_do_not_disturb: bool,
    /// Only open the notification permission prompt immediately after user interaction; otherwise wait as an address
    /// bar icon (`dom.webnotifications.requireuserinteraction`).
    pub notifications_require_user_interaction: bool,
    // Search suggestions (`browser.search.suggest.enabled`, `browser.search.suggest.enabled.private`)
    /// Show search suggestions from the default search engine in the address bar.
    pub search_suggestions_enabled: bool,
    /// Allow search suggestions in private tabs/windows (`false` by default, matching Firefox).
    pub search_suggestions_in_private: bool,
    /// Keywords set for built-in engines (engine name → keyword; empty: none). Unset ones use `@name`.
    pub search_keywords: std::collections::BTreeMap<String, String>,
    /// Engines added in Settings → Search.
    pub custom_search_engines: Vec<crate::search_engines::CustomSearchEngine>,
    /// Built-in engines removed in Settings → Search ("Restore Default Search Engines" brings them back).
    pub hidden_search_engines: Vec<String>,

    // General: Default browser (`browser.shell.*` in Firefox / old Zendia)
    /// Check whether Zendia is the default browser on startup (`browser.shell.checkDefaultBrowser`, default `true`).
    pub check_default_browser: bool,
    /// Skip prompting on the very first run (`browser.shell.skipDefaultBrowserCheckOnFirstRun`, default `true`).
    pub skip_default_browser_check_on_first_run: bool,
    /// Recorded once the first-run skip has happened (`browser.shell.didSkipDefaultBrowserCheckOnFirstRun`).
    pub did_skip_default_browser_check_on_first_run: bool,
    /// Number of startup default-browser checks performed (`browser.shell.defaultBrowserCheckCount`).
    pub default_browser_check_count: u32,

    // General: Import (`zen.migration.bookmarks-as-pinned-folders` in old Zendia)
    /// Also create collapsed pinned folders from imported bookmark folders (up to 250 tabs).
    pub migration_bookmarks_as_pinned_folders: bool,

    // General: Spell checking (`layout.spellcheckDefault` in Firefox / old Zendia)
    /// Spell-checking mode (`0` = disabled, `1` = enabled for multi-line fields, `2` = all editable fields; default `1`).
    pub spellcheck_default: i32,
    /// Explicitly enabled spell-checking dictionary BCP-47 tags (empty = auto-select first available dictionary).
    pub spellcheck_languages: Vec<String>,

    // General: Languages & Translations (`browser.translations.*` in Firefox 160 / old Zendia)
    /// Offer full-page translation (`browser.translations.enable`, default `true`).
    pub translations_enabled: bool,
    /// Automatically open the translation popup on foreign-language pages (`browser.translations.automaticallyPopup`, default `true`).
    pub translations_automatically_popup: bool,
    /// Prefer higher-quality translation models when available (`translationPrefersHigherQuality`, default `false`).
    pub translations_prefer_higher_quality: bool,
    /// Whether the user has ever completed a page translation (switches intro header to standard header).
    pub translations_has_ever_translated: bool,
    /// Ordered preferred website languages (`intl.accept_languages` / Hub `languages`; empty = follow OS locale).
    pub preferred_languages: Vec<String>,

    // General: Updates (`app.update.auto` & `zen.updates.show-update-notification` in Firefox / old Zendia)
    /// Automatically download and install updates when available (`app.update.auto`, default `true`).
    pub updates_auto_install: bool,
    /// Show the "Update Complete!" sidebar notification after upgrading (`zen.updates.show-update-notification`, default `true`).
    pub updates_show_notification: bool,

    // Web Chat Ask preferences (`zendia.webchat.*`)
    /// Start a new chat when asking from a different page (`zendia.webchat.newChatPerPage`; default `true`).
    pub webchat_new_chat_per_page: bool,
    /// Show the "Ask <Site>" submenu in page and tab context menus (`zendia.webchat.askMenu`; default `true`).
    pub webchat_ask_menu: bool,
    /// Recently used Web Chat Ask language tags, newest first (`zendia.webchat.languages`).
    pub webchat_recent_languages: Vec<String>,
    /// Optional custom Web Chat prompt JSON overrides/additions (`zendia.webchat.prompts`).
    pub webchat_custom_prompts_json: String,
    /// Configured Web Chat accounts (each isolated in its own Hub container when `webchat_same_as_browser` is false).
    #[serde(default = "crate::webchat::default_webchat_accounts")]
    pub webchat_accounts: Vec<crate::webchat::WebChatAccount>,
    /// Active Web Chat account ID.
    #[serde(default = "crate::webchat::default_webchat_active_account_id")]
    pub webchat_active_account_id: String,
    /// Share regular browsing sessions/cookies with Web Chat instead of using an account container.
    #[serde(default = "crate::webchat::default_webchat_same_as_browser")]
    pub webchat_same_as_browser: bool,
    /// The chat site last chosen, which the web chat opens on; empty until one is (it opens on ChatGPT).
    pub webchat_site: String,
    /// Chat sites the person added.
    pub webchat_custom_sites: Vec<crate::webchat::WebChatCustomSite>,

    // Reader View & Read Aloud (`reader.*`, `narrate.*`)
    /// Typography, colour scheme, custom colours, and Read Aloud voice/rate preferences.
    pub reader: crate::reader::ReaderSettings,
}

impl Default for BrowserSettings {
    fn default() -> Self {
        Self {
            show_new_tab_on_tab_list: true,
            new_tab_button_top: true,
            compact_toolbar_flash_popup: false,
            compact_show_on_hover: true,
            compact_animate_sidebar: true,
            compact_show_background_tab_toast: true,
            window_drag_from_content: true,
            limit_frame_rate_60: false,
            grey_out_inactive_windows: true,
            fullscreen_autohide: true,
            touchpad_swipe_navigation: true,
            touchpad_pinch_zoom: true,
            theme_scheme: "system".to_string(),
            websites_follow_theme_done: false,
            glass_tinting_percent: 25,
            glass_blur_percent: 100,
            glass_adaptive: true,
            glass_reduce_transparency: false,
            glass_increase_contrast: false,
            glass_reduce_motion: false,
            devtools_dock_side: "bottom".to_string(),
            devtools_dock_size: crate::devtools::DEFAULT_DEVTOOLS_DOCK_SIZE,

            media_controls_enabled: true,
            pip_video_toggle_enabled: true,
            pip_enable_when_switching_tabs: false,
            pip_respect_disable_pip: true,
            media_hardware_keys_enabled: true,

            sync_only_pinned_tabs: false,
            hide_default_container_indicator: true,
            force_container_workspace: false,
            close_on_back_with_no_history: true,
            ctrl_tab_switches_recent: true,
            ctrl_tab_ignore_pending_tabs: false,
            ctrl_tab_cycle_by_attribute: false,
            select_recently_used_on_close: true,
            // The old Zendia restored the previous session at every start (`browser.startup.page = 3`).
            continue_where_left_off: true,
            home_page: String::new(),
            new_tab_opens_home: false,
            toolbar_hidden: Vec::new(),
            toolbar_order: Vec::new(),
            restore_pinned_tabs_on_startup: false,
            separate_essentials_per_container: true,
            pinned_tab_close_behavior: PinnedTabCloseBehavior::ResetUnloadSwitch,
            close_window_with_last_tab: false,
            warn_on_close_tabs: false,
            warn_on_quit_shortcut: true,
            max_windows_undo: crate::windows::DEFAULT_MAX_WINDOWS_UNDO,

            glance_enabled: true,
            glance_trigger: GlanceTrigger::Alt,

            vim_leader: "<Space>".to_string(),
            vim_timeoutlen: 300,

            ai_enabled: true,
            agent_steal_focus: false,
            agent_loop_enabled: true,
            agent_captcha_enabled: true,
            agent_captcha_labels: true,
            agent_captcha_agent: String::new(),
            agent_captcha_model: String::new(),
            dictation_hold_key: "<A-Space>".to_string(),
            dictation_debug: false,
            dictation_preload: true,

            drm_enabled: true,
            downloads_resume_on_start: true,
            downloads_default_connections: 8,
            downloads_preserve_server_mtime: true,
            global_download_speed_limit: None,

            passwords_remember: true,
            passwords_autofill: true,
            passwords_generate: true,
            passwords_breach_alerts: true,
            autofill_addresses: true,
            autofill_cards: true,
            form_history: true,

            global_privacy_control: true,
            delete_cookies_on_close: false,
            cookie_exceptions: Vec::new(),
            library_media_enabled: false,
            library_media_folders: "downloads,documents,pictures,videos".to_string(),
            history_mode: crate::privacy::HistoryMode::Remember,
            remember_browsing_history: true,
            clear_history_on_close: false,
            clear_data_time_span: crate::privacy::ClearTimeSpan::LastHour,
            clear_history_selection: crate::privacy::ClearDataSelection::clear_history_defaults(),
            clear_site_data_selection: crate::privacy::ClearDataSelection::clear_site_data_defaults(),
            clear_on_shutdown_selection: crate::privacy::ClearDataSelection::clear_on_shutdown_defaults(),
            https_only_mode: crate::privacy::HttpsOnlyMode::Off,
            https_only_exceptions: Vec::new(),
            doh_mode: crate::privacy::DohMode::Default,
            doh_provider: crate::privacy::DohProvider::Cloudflare,
            doh_custom_uri: String::new(),
            doh_custom_type: crate::privacy::EngineDnsType::Tls,
            doh_dnssec: false,
            doh_exceptions: Vec::new(),
            block_popups: true,

            notifications_hold_in_fullscreen: true,
            notifications_do_not_disturb: false,
            notifications_require_user_interaction: true,
            search_suggestions_enabled: true,
            search_suggestions_in_private: false,
            search_keywords: std::collections::BTreeMap::new(),
            custom_search_engines: Vec::new(),
            hidden_search_engines: Vec::new(),

            check_default_browser: true,
            skip_default_browser_check_on_first_run: true,
            did_skip_default_browser_check_on_first_run: false,
            default_browser_check_count: 0,

            migration_bookmarks_as_pinned_folders: crate::import::DEFAULT_BOOKMARKS_AS_PINNED_FOLDERS,

            spellcheck_default: crate::spellcheck::DEFAULT_SPELLCHECK_PREF,
            spellcheck_languages: Vec::new(),

            translations_enabled: crate::translation::DEFAULT_TRANSLATIONS_ENABLED,
            translations_automatically_popup: crate::translation::DEFAULT_AUTOMATICALLY_POPUP,
            translations_prefer_higher_quality: false,
            translations_has_ever_translated: false,
            preferred_languages: Vec::new(),

            updates_auto_install: true,
            updates_show_notification: true,

            webchat_new_chat_per_page: true,
            webchat_ask_menu: true,
            webchat_recent_languages: vec!["en".to_string()],
            webchat_custom_prompts_json: String::new(),
            webchat_accounts: crate::webchat::default_webchat_accounts(),
            webchat_active_account_id: crate::webchat::default_webchat_active_account_id(),
            webchat_same_as_browser: crate::webchat::default_webchat_same_as_browser(),
            webchat_site: String::new(),
            webchat_custom_sites: Vec::new(),

            reader: crate::reader::ReaderSettings::default(),
        }
    }
}

impl BrowserSettings {
    /// Returns Liquid Glass tinting as a normalized `0.0..=1.0` factor.
    pub fn glass_tinting(&self) -> f32 {
        f32::from(self.glass_tinting_percent.min(100)) / 100.0
    }

    /// Returns Liquid Glass frost blur scale in `0.0..=2.0` (`1.0` = native default).
    pub fn glass_blur_scale(&self) -> f32 {
        f32::from(self.glass_blur_percent.min(200)) / 100.0
    }
}

/// `<profile>/settings.json` for the active profile.
pub fn browser_settings_profile_path() -> Option<std::path::PathBuf> {
    crate::profiles::active_profile_file("settings.json")
}

/// Reads the settings file; `None` when there is none yet or it can't be read (the defaults apply).
pub fn load_browser_settings(path: &std::path::Path) -> Option<BrowserSettings> {
    let text = std::fs::read_to_string(path).ok()?;
    match serde_json::from_str(&text) {
        Ok(settings) => Some(settings),
        Err(error) => {
            eprintln!("zendia: settings.json is unreadable, using defaults: {error}");
            None
        }
    }
}

pub fn save_browser_settings(path: &std::path::Path, settings: &BrowserSettings) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(settings).map_err(std::io::Error::other)?;
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, text)?;
    std::fs::rename(temporary, path)
}

/// One selectable option for a choice setting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingOption {
    pub value: String,
    pub label: String,
}

impl SettingOption {
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
        }
    }
}

/// Control presentation for a setting in the catalog and search results.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingControl {
    Toggle,
    Choice(Vec<SettingOption>),
    Action { button_label: String },
}

/// Descriptor for one setting in Zendia's native settings catalog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingEntry {
    pub key: String,
    pub group: SettingsGroupId,
    pub section: String,
    pub title: String,
    pub description: String,
    pub keywords: Vec<String>,
    pub control: SettingControl,
    /// Primary browser core command invoked when this setting changes.
    pub command_name: String,
}

fn opt(value: &str, label: &str) -> SettingOption {
    SettingOption::new(value, label)
}

impl SettingEntry {
    fn new(
        key: &str,
        group: SettingsGroupId,
        section: &str,
        title: &str,
        description: &str,
        control: SettingControl,
    ) -> Self {
        Self {
            key: key.to_string(),
            group,
            section: section.to_string(),
            title: title.to_string(),
            description: description.to_string(),
            keywords: Vec::new(),
            control,
            command_name: "settings.set".to_string(),
        }
    }

    fn keywords(mut self, keywords: &[&str]) -> Self {
        self.keywords = keywords.iter().map(|kw| (*kw).to_string()).collect();
        self
    }

    fn command(mut self, command_name: &str) -> Self {
        self.command_name = command_name.to_string();
        self
    }
}

/// Returns the complete ordered catalog of settings across all groups.
pub fn settings_catalog() -> Vec<SettingEntry> {
    let mut entries = vec![
        // --- Look and Feel ---
        SettingEntry::new(
            "layout.toolbar_layout",
            SettingsGroupId::LookAndFeel,
            "Sidebar and tabs layout",
            "Browser Layout",
            "Choose between Only Sidebar, Sidebar and Top Toolbar, or Collapsed Sidebar.",
            SettingControl::Choice(vec![
                opt("single", "Only Sidebar"),
                opt("multiple", "Sidebar and Top Toolbar"),
                opt("collapsed", "Collapsed Sidebar"),
            ]),
        )
        .keywords(&["single", "multiple", "collapsed", "toolbar", "sidebar", "layout"])
        .command("layout.set_toolbar_layout"),
        SettingEntry::new(
            "layout.sidebar_side",
            SettingsGroupId::LookAndFeel,
            "Sidebar and tabs layout",
            "Sidebar position",
            "Place the vertical tab sidebar on the left or right edge of the window.",
            SettingControl::Choice(vec![opt("left", "Left"), opt("right", "Right")]),
        )
        .keywords(&["left", "right", "vertical", "edge"])
        .command("sidebar.set_side"),
        SettingEntry::new(
            "tabs.show_newtab_vertical",
            SettingsGroupId::LookAndFeel,
            "Vertical Tabs",
            "Show New Tab Button on Tab List",
            "Display a quick New Tab row directly inside the vertical tab list.",
            SettingControl::Toggle,
        )
        .keywords(&["new tab", "vertical tabs", "button"]),
        SettingEntry::new(
            "tabs.newtab_button_top",
            SettingsGroupId::LookAndFeel,
            "Vertical Tabs",
            "Move the new tab button to the top",
            "Keep the New Tab button pinned above normal tabs instead of below them.",
            SettingControl::Toggle,
        )
        .keywords(&["new tab", "top", "vertical tabs"]),
        SettingEntry::new(
            "glass.tinting",
            SettingsGroupId::LookAndFeel,
            "Liquid Glass",
            "Glass tinting",
            "Adjust Liquid Glass from clearest (0%) to fully tinted (100%).",
            SettingControl::Choice(vec![
                opt("0", "Clear (0%)"),
                opt("25", "Default (25%)"),
                opt("50", "Medium (50%)"),
                opt("75", "Tinted (75%)"),
                opt("100", "Full (100%)"),
            ]),
        )
        .keywords(&["liquid glass", "tinting", "transparency", "opacity", "clear", "frosted"]),
        SettingEntry::new(
            "glass.blur",
            SettingsGroupId::LookAndFeel,
            "Liquid Glass",
            "Glass blur",
            "Scale Liquid Glass frost blur from sharp clear glass (0%) to heavy frost (200%).",
            SettingControl::Choice(vec![
                opt("0", "None (0%)"),
                opt("50", "Light (50%)"),
                opt("100", "Default (100%)"),
                opt("150", "Strong (150%)"),
                opt("200", "Heavy (200%)"),
            ]),
        )
        .keywords(&["liquid glass", "blur", "frost", "backdrop", "clear"]),
        SettingEntry::new(
            "glass.adaptive",
            SettingsGroupId::LookAndFeel,
            "Liquid Glass",
            "Adaptive floating glass",
            "Adapt small floating glass bars and buttons to light or dark page content behind them.",
            SettingControl::Toggle,
        )
        .keywords(&["liquid glass", "adaptive", "backdrop", "probe"]),
        SettingEntry::new(
            "glass.reduce_transparency",
            SettingsGroupId::LookAndFeel,
            "Liquid Glass",
            "Reduce transparency",
            "Make Liquid Glass surfaces frostier and less transparent.",
            SettingControl::Toggle,
        )
        .keywords(&["liquid glass", "reduce transparency", "accessibility", "opaque"]),
        SettingEntry::new(
            "glass.increase_contrast",
            SettingsGroupId::LookAndFeel,
            "Liquid Glass",
            "Increase contrast",
            "Use stronger borders, fuller coats, and higher APCA ink contrast targets on glass.",
            SettingControl::Toggle,
        )
        .keywords(&["liquid glass", "increase contrast", "accessibility", "ink", "apca"]),
        SettingEntry::new(
            "glass.reduce_motion",
            SettingsGroupId::LookAndFeel,
            "Liquid Glass",
            "Reduce glass motion",
            "Replace Liquid Glass spring flex and overshoot with plain cross-fades.",
            SettingControl::Toggle,
        )
        .keywords(&["liquid glass", "reduce motion", "accessibility", "animation", "spring"]),
        SettingEntry::new(
            "layout.compact_mode",
            SettingsGroupId::LookAndFeel,
            "Compact mode",
            "Enable compact mode",
            "Hide chrome around the page and reveal the sidebar or toolbar on edge hover.",
            SettingControl::Toggle,
        )
        .keywords(&["compact", "hide", "fullscreen", "minimal"])
        .command("layout.set_compact_mode"),
        SettingEntry::new(
            "layout.compact_hide",
            SettingsGroupId::LookAndFeel,
            "Compact mode",
            "Hide in compact mode",
            "Choose whether compact mode hides the sidebar, the top toolbar, or both.",
            SettingControl::Choice(vec![
                opt("both", "Hide Both"),
                opt("sidebar", "Hide Tab Bar"),
                opt("toolbar", "Hide Top Bar"),
            ]),
        )
        .keywords(&["compact", "hide", "sidebar", "toolbar"])
        .command("layout.set_compact_hide"),
        SettingEntry::new(
            "compact.toolbar_flash_popup",
            SettingsGroupId::LookAndFeel,
            "Compact mode",
            "Briefly make the toolbar popup when switching or opening new tabs in compact mode",
            "Flash the hidden toolbar briefly on tab switch so you can see where you landed.",
            SettingControl::Toggle,
        )
        .keywords(&["compact", "flash", "popup", "toolbar"]),
        SettingEntry::new(
            "compact.show_on_hover",
            SettingsGroupId::LookAndFeel,
            "Compact mode",
            "Show hidden toolbars when hovering near the window edge",
            "Reveal the sidebar or top toolbar automatically when moving the pointer to the edge in compact mode.",
            SettingControl::Toggle,
        )
        .keywords(&["compact", "hover", "reveal", "sidebar", "toolbar"]),
        SettingEntry::new(
            "compact.animate_sidebar",
            SettingsGroupId::LookAndFeel,
            "Compact mode",
            "Animate sidebar reveal in compact mode",
            "Use Zendia's smooth slide animation when revealing and hiding the compact sidebar.",
            SettingControl::Toggle,
        )
        .keywords(&["compact", "animate", "sidebar", "motion"]),
        SettingEntry::new(
            "compact.show_background_tab_toast",
            SettingsGroupId::LookAndFeel,
            "Compact mode",
            "Show notification toast when opening a tab in the background",
            "Display a brief toast confirming that a link opened in a background tab while the tab bar is hidden.",
            SettingControl::Toggle,
        )
        .keywords(&["compact", "toast", "background tab", "notification"]),
        SettingEntry::new(
            "window.drag_from_content",
            SettingsGroupId::LookAndFeel,
            "Window dragging",
            "Allow dragging the window from web pages",
            "Move the window by dragging empty space at the top of websites, just like the titlebar.",
            SettingControl::Toggle,
        )
        .keywords(&["drag", "titlebar", "window"]),
        SettingEntry::new(
            "fullscreen.autohide",
            SettingsGroupId::LookAndFeel,
            "Fullscreen",
            "Auto-hide toolbars in full screen",
            "Hide the sidebar and toolbar in F11 full screen and reveal them when moving the pointer to the window edge.",
            SettingControl::Toggle,
        )
        .keywords(&["fullscreen", "f11", "autohide", "toolbar"]),
        SettingEntry::new(
            "gestures.swipe_navigation",
            SettingsGroupId::LookAndFeel,
            "Touchpad Gestures",
            "Swipe to go back and forward",
            "Use a two-finger horizontal swipe on a page to navigate back and forward in history.",
            SettingControl::Toggle,
        )
        .keywords(&["swipe", "touchpad", "trackpad", "gesture", "back", "forward", "navigation"]),
        SettingEntry::new(
            "gestures.pinch_zoom",
            SettingsGroupId::LookAndFeel,
            "Touchpad Gestures",
            "Pinch to zoom",
            "Use a two-finger pinch gesture on a touchpad to zoom pages (hold Shift to reset zoom).",
            SettingControl::Toggle,
        )
        .keywords(&["pinch", "zoom", "touchpad", "trackpad", "gesture"]),
        SettingEntry::new(
            "layout.tab_switch_motion",
            SettingsGroupId::LookAndFeel,
            "Motion",
            "Animate page transition when switching tabs",
            "Slide the page gently in the direction of the selected tab in the sidebar.",
            SettingControl::Toggle,
        )
        .keywords(&["motion", "animation", "slide", "tab switch"])
        .command("layout.set_tab_switch_motion"),
        SettingEntry::new(
            "display.limit_60fps",
            SettingsGroupId::LookAndFeel,
            "Motion",
            "Limit to 60 frames per second",
            "Zendia scrolls and animates as often as your display refreshes, such as 100 or 144 times a second. Limit \
             it to 60 to save power.",
            SettingControl::Toggle,
        )
        .keywords(&["fps", "frame rate", "refresh rate", "hz", "smooth", "scrolling", "battery", "power", "60"]),
        SettingEntry::new(
            "theme.scheme",
            SettingsGroupId::LookAndFeel,
            "Theme Settings",
            "Color scheme",
            "Follow your system appearance or lock Zendia's Tokyonight theme to Dark or Light.",
            SettingControl::Choice(vec![
                opt("system", "System"),
                opt("dark", "Dark (Tokyonight Moon)"),
                opt("light", "Light (Tokyonight Day)"),
            ]),
        )
        .keywords(&["dark", "light", "system", "tokyonight", "appearance", "theme"])
        .command("theme.set"),
        SettingEntry::new(
            "theme.websites",
            SettingsGroupId::LookAndFeel,
            "Theme Settings",
            "Websites",
            "Whether websites are asked to show their light or their dark design.",
            SettingControl::Choice(vec![
                opt("system", "Same as Zendia"),
                opt("light", "Light"),
                opt("dark", "Dark"),
            ]),
        )
        .keywords(&["dark", "light", "website", "page", "site", "appearance", "theme", "prefers-color-scheme"])
        .command("theme.set_websites"),
        SettingEntry::new(
            "media.controls_enabled",
            SettingsGroupId::LookAndFeel,
            "Media & Picture-in-Picture",
            "Show media controls in the sidebar",
            "Show playback controls at the foot of the sidebar when another tab is playing audio or video.",
            SettingControl::Toggle,
        )
        .keywords(&["media", "audio", "video", "sidebar", "controls", "music"]),
        SettingEntry::new(
            "media.hardware_keys_enabled",
            SettingsGroupId::LookAndFeel,
            "Media & Picture-in-Picture",
            "Control media via keyboard, headset, or virtual interface",
            "Expose playing tabs to desktop media widgets and hardware media keys (MPRIS).",
            SettingControl::Toggle,
        )
        .keywords(&["media", "mpris", "keyboard", "headset", "now playing", "keys"]),
        SettingEntry::new(
            "pip.video_toggle_enabled",
            SettingsGroupId::LookAndFeel,
            "Media & Picture-in-Picture",
            "Use Picture-in-Picture",
            "Show the floating Picture-in-Picture toggle over videos 45 seconds or longer.",
            SettingControl::Toggle,
        )
        .keywords(&["pip", "picture-in-picture", "video", "toggle", "floating"]),
        SettingEntry::new(
            "pip.enable_when_switching_tabs",
            SettingsGroupId::LookAndFeel,
            "Media & Picture-in-Picture",
            "Keep playing videos in Picture-in-Picture when switching tabs",
            "Automatically pop an unmuted playing video into Picture-in-Picture when you switch away from its tab.",
            SettingControl::Toggle,
        )
        .keywords(&["pip", "picture-in-picture", "auto", "tab switch", "video"]),
        SettingEntry::new(
            "pip.respect_disable_pip",
            SettingsGroupId::LookAndFeel,
            "Media & Picture-in-Picture",
            "Respect sites that disable Picture-in-Picture",
            "Hide the Picture-in-Picture toggle on videos marked with disablePictureInPicture.",
            SettingControl::Toggle,
        )
        .keywords(&["pip", "picture-in-picture", "disable", "video"]),
        // --- Tab Management ---
        SettingEntry::new(
            "workspaces.sync_only_pinned_tabs",
            SettingsGroupId::TabManagement,
            "Workspaces",
            "Sync only pinned tabs in workspaces",
            "Keep regular unpinned tabs local to each window while syncing pinned tabs across windows.",
            SettingControl::Toggle,
        )
        .keywords(&["sync", "pinned", "workspaces"]),
        SettingEntry::new(
            "workspaces.hide_default_container_indicator",
            SettingsGroupId::TabManagement,
            "Workspaces",
            "Hide the default container indicator in the tab bar",
            "Avoid showing a container badge on tabs using the space's default container.",
            SettingControl::Toggle,
        )
        .keywords(&["container", "indicator", "tab bar"]),
        SettingEntry::new(
            "workspaces.force_container_workspace",
            SettingsGroupId::TabManagement,
            "Workspaces",
            "Switch to workspace where container is set as default when opening container tabs",
            "Automatically move focus to the matching workspace when opening a containerized tab.",
            SettingControl::Toggle,
        )
        .keywords(&["container", "workspace", "switch"]),
        SettingEntry::new(
            "tabs.close_on_back_with_no_history",
            SettingsGroupId::TabManagement,
            "Workspaces",
            "Close tab and switch to its owner tab when going back with no history",
            "Pressing Back on the first page of a spawned tab closes it and returns to its opener.",
            SettingControl::Toggle,
        )
        .keywords(&["back", "history", "close", "owner"]),
        SettingEntry::new(
            "tabs.ctrl_tab_switches_recent",
            SettingsGroupId::TabManagement,
            "Workspaces",
            "Ctrl+Tab switches between your two most recent tabs",
            "Turn off to have Ctrl+Tab go to the next tab in the list.",
            SettingControl::Toggle,
        )
        .keywords(&["ctrl+tab", "recent", "mru", "last used", "cycle"]),
        SettingEntry::new(
            "tabs.ctrl_tab_ignore_pending",
            SettingsGroupId::TabManagement,
            "Workspaces",
            "Ignore Pending tabs when cycling with Ctrl+Tab",
            "Skip unloaded background tabs when cycling through tabs from the keyboard.",
            SettingControl::Toggle,
        )
        .keywords(&["ctrl+tab", "pending", "cycle", "unloaded"]),
        SettingEntry::new(
            "tabs.ctrl_tab_cycle_by_attribute",
            SettingsGroupId::TabManagement,
            "Workspaces",
            "Ctrl+Tab cycles within Essential or Workspace tabs only",
            "Keep Ctrl+Tab cycling scoped to the current group of essentials or workspace tabs.",
            SettingControl::Toggle,
        )
        .keywords(&["ctrl+tab", "essential", "workspace", "cycle"]),
        SettingEntry::new(
            "tabs.select_recently_used_on_close",
            SettingsGroupId::TabManagement,
            "Workspaces",
            "When closing a tab, switch to the most recently used tab instead of the next tab",
            "Return to the tab you were looking at before rather than the neighbor in the list.",
            SettingControl::Toggle,
        )
        .keywords(&["close", "mru", "recently used", "focus"]),
        SettingEntry::new(
            "tabs.close_window_with_last_tab",
            SettingsGroupId::TabManagement,
            "Closing Tabs & Windows",
            "Close window when closing the last tab",
            "Close the browser window automatically when its final tab is closed.",
            SettingControl::Toggle,
        )
        .keywords(&["close", "last tab", "window"]),
        SettingEntry::new(
            "tabs.warn_on_close",
            SettingsGroupId::TabManagement,
            "Closing Tabs & Windows",
            "Confirm before closing multiple tabs",
            "Ask for confirmation before closing a window with more than one loaded tab.",
            SettingControl::Toggle,
        )
        .keywords(&["warn", "confirm", "close", "multiple tabs"]),
        SettingEntry::new(
            "tabs.warn_on_quit_shortcut",
            SettingsGroupId::TabManagement,
            "Closing Tabs & Windows",
            "Confirm before quitting with Ctrl+Q",
            "Ask for confirmation when quitting Zendia using the keyboard shortcut.",
            SettingControl::Toggle,
        )
        .keywords(&["warn", "confirm", "quit", "shortcut", "ctrl+q"]),
        SettingEntry::new(
            "pinned.restore_url_on_startup",
            SettingsGroupId::TabManagement,
            "Pinned Tabs",
            "Restore pinned tabs to their originally pinned URL on startup",
            "Reset pinned tabs back to their saved home address each time Zendia starts.",
            SettingControl::Toggle,
        )
        .keywords(&["pinned", "startup", "restore", "url"]),
        SettingEntry::new(
            "pinned.separate_essentials",
            SettingsGroupId::TabManagement,
            "Pinned Tabs",
            "Enable container-specific essentials",
            "Keep separate sets of essential icon tiles per container profile.",
            SettingControl::Toggle,
        )
        .keywords(&["essentials", "container", "pinned"]),
        SettingEntry::new(
            "pinned.close_shortcut_behavior",
            SettingsGroupId::TabManagement,
            "Pinned Tabs",
            "Close Tab Shortcut Behavior",
            "Choose what Ctrl+W does when pressed on a pinned tab.",
            SettingControl::Choice(
                PinnedTabCloseBehavior::ALL
                    .iter()
                    .map(|b| opt(b.as_str(), b.label()))
                    .collect(),
            ),
        )
        .keywords(&["pinned", "close", "shortcut", "unload", "reset"]),
        // --- Spaces ---
        SettingEntry::new(
            "spaces.continue_where_left_off",
            SettingsGroupId::Spaces,
            "Spaces",
            "Continue where you left off",
            "Reopen the tabs from your last session on startup. Spaces, folders, pinned tabs and essentials always come back.",
            SettingControl::Toggle,
        )
        .keywords(&["spaces", "workspaces", "session", "restore", "startup"]),
        SettingEntry::new(
            "spaces.create",
            SettingsGroupId::Spaces,
            "Spaces",
            "Create a new Space",
            "Open the space creation form to configure a name, icon, and backdrop theme.",
            SettingControl::Action {
                button_label: "New Space…".to_string(),
            },
        )
        .keywords(&["space", "workspace", "create", "new"])
        .command("space.create_form.open"),
        // --- Glance ---
        SettingEntry::new(
            "glance.enabled",
            SettingsGroupId::Glance,
            "Glance",
            "Enable Glance",
            "Preview links in a floating card over the current page without opening a full tab.",
            SettingControl::Toggle,
        )
        .keywords(&["glance", "preview", "link", "popup"]),
        SettingEntry::new(
            "glance.trigger",
            SettingsGroupId::Glance,
            "Glance",
            "Trigger method",
            "Modifier key held while clicking a link to open it in Glance.",
            SettingControl::Choice(GlanceTrigger::ALL.iter().map(|t| opt(t.as_str(), t.label())).collect()),
        )
        .keywords(&["glance", "trigger", "click", "modifier", "ctrl", "alt", "shift"]),
        // --- Vim Mode ---
        SettingEntry::new(
            "vim.enabled",
            SettingsGroupId::Vim,
            "Vim Mode",
            "Enable Vim mode",
            "Turn on modal keyboard navigation, explorer and toolbar focus, hints, and which-key.",
            SettingControl::Toggle,
        )
        .keywords(&["vim", "neovim", "keyboard", "modal", "keymaps", "shortcuts"])
        .command("vim.set_enabled"),
        SettingEntry::new(
            "vim.statusline_enabled",
            SettingsGroupId::Vim,
            "Statusline",
            "Show mode indicator",
            "Display Zendia's mode mascot and pending keys in the bottom corner when Vim mode is on.",
            SettingControl::Toggle,
        )
        .keywords(&["statusline", "mascot", "indicator", "show", "hide"]),
        SettingEntry::new(
            "vim.mascot",
            SettingsGroupId::Vim,
            "Statusline",
            "Mascot",
            "Choose the character that shows the Vim mode in the corner.",
            SettingControl::Choice(
                Mascot::ALL
                    .into_iter()
                    .map(|mascot| opt(mascot.as_str(), mascot.name()))
                    .collect(),
            ),
        )
        .keywords(&["mascot", "character", "pip", "duo", "drop", "indicator", "statusline"])
        .command("statusline.set_mascot"),
        SettingEntry::new(
            "vim.statusline_show",
            SettingsGroupId::Vim,
            "Statusline",
            "Mode indicator resting style",
            "Keep the mode indicator full size, shrink it to a corner badge when idle, or hide it.",
            SettingControl::Choice(vec![
                opt("shrink", "Shrink to badge when quiet"),
                opt("always", "Always visible"),
                opt("never", "Hide when quiet"),
            ]),
        )
        .keywords(&["statusline", "mascot", "indicator", "badge", "shrink", "always"])
        .command("statusline.set_show"),
        SettingEntry::new(
            "vim.window_colour",
            SettingsGroupId::Vim,
            "Window",
            "Window colour in Vim mode",
            "Let the window's colour follow the mode, or keep the space's colour. The mascot shows the mode either way.",
            SettingControl::Choice(vec![
                opt("mode", "Follows the mode"),
                opt("space", "Keeps the space’s colour"),
            ]),
        )
        .keywords(&["window", "colour", "color", "tint", "mode", "space", "glass"])
        .command("vim.set_window_colour"),
        // --- Agents ---
        SettingEntry::new(
            "agent.default",
            SettingsGroupId::Agents,
            "Default Agent",
            "Default AI agent",
            "Choose which agent opens when starting a new conversation.",
            SettingControl::Choice(vec![opt("claude-code", "Claude"), opt("codex", "Codex")]),
        )
        .keywords(&["agent", "claude", "codex", "ai", "default"])
        .command("agent.select"),
        SettingEntry::new(
            "agent.panel_layout",
            SettingsGroupId::Agents,
            "Agent Side Panel",
            "Agent panel layout",
            "Float the agent panel over the page, slide it from the edge, or split beside the page.",
            SettingControl::Choice(vec![
                opt("float", "Float"),
                opt("slide", "Slide"),
                opt("split", "Split"),
            ]),
        )
        .keywords(&["agent", "dock", "float", "slide", "split", "panel"])
        .command("panel.set_layout"),
        SettingEntry::new(
            "agent.panel_side",
            SettingsGroupId::Agents,
            "Agent Side Panel",
            "Agent panel side",
            "Attach the agent side panel to the left or right edge of the page stage.",
            SettingControl::Choice(vec![opt("right", "Right"), opt("left", "Left")]),
        )
        .keywords(&["agent", "dock", "left", "right", "side"])
        .command("panel.set_side"),
        SettingEntry::new(
            "agents.panel_layout",
            SettingsGroupId::Agents,
            "Agents Roster Panel",
            "Agents roster layout",
            "Choose how the cross-window Agents roster panel docks against the page.",
            SettingControl::Choice(vec![
                opt("float", "Float"),
                opt("slide", "Slide"),
                opt("split", "Split"),
            ]),
        )
        .keywords(&["agents", "roster", "dock", "float", "slide", "split"])
        .command("panel.set_layout"),
        SettingEntry::new(
            "ai.enabled",
            SettingsGroupId::Agents,
            "AI Features",
            "Enable AI features",
            "Show Agents, Web Chat, and Ask menus, and allow Zendia to start AgentServer in the background.",
            SettingControl::Toggle,
        )
        .keywords(&["ai", "agents", "web chat", "ask", "disable", "turn off", "llm", "chatbot"]),
        SettingEntry::new(
            "agent.steal_focus",
            SettingsGroupId::Agents,
            "Automation",
            "Allow agents to focus tabs they drive",
            "Let an active agent bring the tab it is inspecting to the front automatically.",
            SettingControl::Toggle,
        )
        .keywords(&["agent", "focus", "automation", "steal"]),
        SettingEntry::new(
            "agent.loop_enabled",
            SettingsGroupId::Agents,
            "Automation",
            "Keep agents on their work list",
            "Automatically prompt an agent to continue until every item on its work list finishes.",
            SettingControl::Toggle,
        )
        .keywords(&["agent", "loop", "work list", "tasks"]),
        SettingEntry::new(
            "agent.captcha_enabled",
            SettingsGroupId::Agents,
            "Automation",
            "Assist with challenges during agent tasks",
            "Bring a tab forward and summarize challenge controls in the agent chat when a challenge pauses agent work.",
            SettingControl::Toggle,
        )
        .keywords(&["agent", "challenge", "subagent", "handoff"]),
        SettingEntry::new(
            "agent.captcha_labels",
            SettingsGroupId::Agents,
            "Automation",
            "Label challenge controls for keyboard control",
            "Show keyboard jump labels over a challenge before capturing its preview so you can finish it from the keyboard.",
            SettingControl::Toggle,
        )
        .keywords(&["agent", "challenge", "labels", "jump", "vim", "keyboard"]),
        SettingEntry::new(
            "agent.captcha_agent",
            SettingsGroupId::Agents,
            "Automation",
            "Browser subagent CLI",
            "Choose which installed agent CLI handles challenge guidance, or leave on Auto to pick a vision-capable agent automatically.",
            SettingControl::Choice(vec![
                opt("", "Auto (smart)"),
                opt("claude", "Claude Code"),
                opt("codex", "Codex"),
                opt("antigravity", "Antigravity"),
                opt("cursor", "Cursor"),
                opt("opencode", "OpenCode"),
                opt("kiro", "Kiro"),
            ]),
        )
        .keywords(&["agent", "challenge", "subagent", "cli", "claude", "codex", "antigravity", "kiro", "cursor", "opencode"]),
        SettingEntry::new(
            "agent.captcha_model",
            SettingsGroupId::Agents,
            "Automation",
            "Browser subagent model",
            "Choose a specific model for challenge guidance, or leave on Auto to select a fast vision-capable model with automatic fallback.",
            SettingControl::Choice(vec![opt("", "Auto (fast vision)")]),
        )
        .keywords(&["agent", "challenge", "subagent", "model", "vision", "fallback"]),
        // --- Web Chat ---
        SettingEntry::new(
            "webchat.panel_layout",
            SettingsGroupId::WebChat,
            "Web Chat Side Panel",
            "Web chat panel layout",
            "Float the web chat panel over the page, slide it from the edge, or split beside the page.",
            SettingControl::Choice(vec![
                opt("float", "Float"),
                opt("slide", "Slide"),
                opt("split", "Split"),
            ]),
        )
        .keywords(&["webchat", "chat", "dock", "float", "slide", "split"])
        .command("panel.set_layout"),
        SettingEntry::new(
            "webchat.panel_side",
            SettingsGroupId::WebChat,
            "Web Chat Side Panel",
            "Web chat panel side",
            "Attach the web chat side panel to the left or right edge of the page stage.",
            SettingControl::Choice(vec![opt("right", "Right"), opt("left", "Left")]),
        )
        .keywords(&["webchat", "chat", "left", "right", "side"])
        .command("panel.set_side"),
        SettingEntry::new(
            "downloads.resume_on_start",
            SettingsGroupId::Downloads,
            "Connection",
            "Resume unfinished downloads on startup",
            "Automatically continue active downloads from their saved .zdl.json state when Zendia restarts.",
            SettingControl::Toggle,
        )
        .keywords(&["downloads", "resume", "startup", "continue"]),
        SettingEntry::new(
            "downloads.preserve_server_mtime",
            SettingsGroupId::Downloads,
            "Connection",
            "Keep the server's file date",
            "Give finished files the date the server reports instead of the time they finished.",
            SettingControl::Toggle,
        )
        .keywords(&["downloads", "date", "mtime", "modified", "time"]),
        SettingEntry::new(
            "downloads.proxy",
            SettingsGroupId::Downloads,
            "Proxy and DNS",
            "Download proxy",
            "Send downloads through HTTP, HTTPS, SOCKS4 or SOCKS5 proxies, the system proxy, or a PAC script.",
            SettingControl::Action {
                button_label: "Open".to_string(),
            },
        )
        .keywords(&["downloads", "proxy", "socks", "pac", "vpn", "tor"]),
        SettingEntry::new(
            "downloads.dns",
            SettingsGroupId::Downloads,
            "Proxy and DNS",
            "Download DNS",
            "Look names up with DNS over HTTPS or TLS (Cloudflare, Google, Quad9, AdGuard, NextDNS) or your own server.",
            SettingControl::Action {
                button_label: "Open".to_string(),
            },
        )
        .keywords(&["downloads", "dns", "doh", "dot", "resolver", "cloudflare", "quad9"]),
        SettingEntry::new(
            "downloads.adapter",
            SettingsGroupId::Downloads,
            "Network adapter",
            "Download only through one network adapter",
            "Bind downloads to a VPN or another adapter, and stop them if it goes away (kill switch).",
            SettingControl::Action {
                button_label: "Open".to_string(),
            },
        )
        .keywords(&["downloads", "vpn", "adapter", "interface", "kill switch", "bind"]),
        SettingEntry::new(
            "downloads.site_rules",
            SettingsGroupId::Downloads,
            "Site rules",
            "Download site rules",
            "Per-site User-Agent, headers, connection count, proxy and adapter.",
            SettingControl::Action {
                button_label: "Open".to_string(),
            },
        )
        .keywords(&["downloads", "site", "rules", "user agent", "headers", "connections"]),
        SettingEntry::new(
            "downloads.site_logins",
            SettingsGroupId::Downloads,
            "Site logins",
            "Download site logins",
            "User names and passwords for sites and FTP servers, kept in the system keychain.",
            SettingControl::Action {
                button_label: "Open".to_string(),
            },
        )
        .keywords(&["downloads", "login", "password", "ftp", "basic", "digest", "keychain"]),
        SettingEntry::new(
            "downloads.capture",
            SettingsGroupId::Downloads,
            "Capture",
            "Which page downloads Zendia takes",
            "Choose file types, sites and sizes the download manager takes from pages, and the keys that force or skip it.",
            SettingControl::Action {
                button_label: "Open".to_string(),
            },
        )
        .keywords(&["downloads", "capture", "intercept", "file types", "alt click"]),
        // --- Passwords and Autofill ---
        SettingEntry::new(
            "passwords.remember",
            SettingsGroupId::Passwords,
            "Logins and passwords",
            "Ask to save passwords",
            "After you sign in, offer to save the login, or to update it when the password changed.",
            SettingControl::Toggle,
        )
        .keywords(&["passwords", "logins", "save", "remember", "credentials"]),
        SettingEntry::new(
            "passwords.autofill",
            SettingsGroupId::Passwords,
            "Logins and passwords",
            "Fill usernames and passwords automatically",
            "Fill a saved login when a page with one matching login loads. Never on insecure http pages.",
            SettingControl::Toggle,
        )
        .keywords(&["passwords", "logins", "autofill", "fill"]),
        SettingEntry::new(
            "passwords.generate",
            SettingsGroupId::Passwords,
            "Logins and passwords",
            "Suggest and generate strong passwords",
            "Offer a securely generated password in new-password fields.",
            SettingControl::Toggle,
        )
        .keywords(&["passwords", "generate", "strong", "new password"]),
        SettingEntry::new(
            "passwords.breach_alerts",
            SettingsGroupId::Passwords,
            "Logins and passwords",
            "Show alerts about passwords for breached websites",
            "Warn when a site you have a login for leaked passwords after you last changed yours.",
            SettingControl::Toggle,
        )
        .keywords(&["passwords", "breach", "leak", "pwned", "monitor"]),
        SettingEntry::new(
            "passwords.manage",
            SettingsGroupId::Passwords,
            "Logins and passwords",
            "Saved passwords",
            "See, edit, copy, add, import and export your saved logins.",
            SettingControl::Action {
                button_label: "Saved Passwords".to_string(),
            },
        )
        .keywords(&["passwords", "logins", "manager", "import", "export", "csv"]),
        SettingEntry::new(
            "passwords.exceptions",
            SettingsGroupId::Passwords,
            "Logins and passwords",
            "Exceptions",
            "Sites set to Never save.",
            SettingControl::Action {
                button_label: "Exceptions".to_string(),
            },
        )
        .keywords(&["passwords", "never save", "exceptions", "blocked"]),
        SettingEntry::new(
            "passwords.primary_password",
            SettingsGroupId::Passwords,
            "Logins and passwords",
            "Use a primary password",
            "Lock your saved logins with a password that is asked for before they fill.",
            SettingControl::Action {
                button_label: "Primary Password".to_string(),
            },
        )
        .keywords(&["passwords", "primary", "master", "lock"]),
        SettingEntry::new(
            "autofill.addresses",
            SettingsGroupId::Passwords,
            "Autofill",
            "Save and fill addresses",
            "Offer to save an address after you send a form, and fill it from a list under the field.",
            SettingControl::Toggle,
        )
        .keywords(&["autofill", "address", "shipping", "phone", "email"]),
        SettingEntry::new(
            "autofill.cards",
            SettingsGroupId::Passwords,
            "Autofill",
            "Save and fill payment methods",
            "Offer to save a card after a payment, and fill it from a list under the field.",
            SettingControl::Toggle,
        )
        .keywords(&["autofill", "credit card", "payment", "card"]),
        SettingEntry::new(
            "privacy.global_privacy_control",
            SettingsGroupId::Privacy,
            "Website Privacy Preferences",
            "Tell websites not to sell or share my data",
            "Send the Global Privacy Control (GPC) signal to websites.",
            SettingControl::Toggle,
        )
        .keywords(&["gpc", "global privacy control", "sell", "share", "do not track", "privacy"]),
        SettingEntry::new(
            "privacy.content_blocker_enabled",
            SettingsGroupId::Privacy,
            "Enhanced Tracking Protection",
            "Built-in content blocker",
            "Block known trackers and ads in the Ladybird engine.",
            SettingControl::Toggle,
        )
        .keywords(&["tracking protection", "etp", "content blocker", "trackers", "ads", "shield", "ublock"]),
        SettingEntry::new(
            "privacy.delete_cookies_on_close",
            SettingsGroupId::Privacy,
            "Cookies and Site Data",
            "Delete cookies and site data when Zendia is closed",
            "Clear cookies and site data every time you close Zendia, except for allowed exceptions.",
            SettingControl::Toggle,
        )
        .keywords(&["cookies", "site data", "clear on exit", "clear on close", "shutdown", "storage"]),
        SettingEntry::new(
            "privacy.history_mode",
            SettingsGroupId::Privacy,
            "History",
            "History",
            "Choose what you want Zendia to remember when you close the browser.",
            SettingControl::Choice(
                crate::privacy::HistoryMode::ALL
                    .iter()
                    .map(|mode| SettingOption::new(mode.as_str(), mode.label()))
                    .collect(),
            ),
        )
        .keywords(&["history", "remember", "clear history", "clear recent history", "browsing data"]),
        SettingEntry::new(
            "privacy.clear_history_on_close",
            SettingsGroupId::Privacy,
            "History",
            "Clear history when Zendia closes",
            "Automatically clear selected browsing data categories when Zendia exits.",
            SettingControl::Toggle,
        )
        .keywords(&["history", "clear on close", "clear on exit", "shutdown", "sanitize"]),
        SettingEntry::new(
            "privacy.block_popups",
            SettingsGroupId::Privacy,
            "Permissions",
            "Block pop-ups and third-party redirects",
            "Prevent websites from opening unsolicited pop-up windows.",
            SettingControl::Toggle,
        )
        .keywords(&["popups", "pop-ups", "redirects", "permissions"]),
        SettingEntry::new(
            "privacy.https_only_mode",
            SettingsGroupId::Privacy,
            "HTTPS-Only Mode",
            "HTTPS-Only Mode",
            "Upgrade browser-initiated HTTP navigations to HTTPS automatically.",
            SettingControl::Choice(
                crate::privacy::HttpsOnlyMode::ALL
                    .iter()
                    .map(|mode| SettingOption::new(mode.as_str(), mode.label()))
                    .collect(),
            ),
        )
        .keywords(&["https", "https-only", "secure", "http", "upgrade", "security"]),
        SettingEntry::new(
            "privacy.doh_mode",
            SettingsGroupId::Privacy,
            "DNS over HTTPS",
            "DNS over HTTPS",
            "Send domain name lookups through an encrypted connection.",
            SettingControl::Choice(
                crate::privacy::DohMode::ALL
                    .iter()
                    .map(|mode| SettingOption::new(mode.as_str(), mode.label()))
                    .collect(),
            ),
        )
        .keywords(&["dns", "doh", "dot", "dns over https", "dns over tls", "cloudflare", "nextdns", "quad9"]),
        SettingEntry::new(
            "privacy.form_history",
            SettingsGroupId::Passwords,
            "Autofill",
            "Remember search and form history",
            "Fields suggest what you typed in them before.",
            SettingControl::Toggle,
        )
        .keywords(&["form history", "autocomplete", "suggestions", "typed"]),
        SettingEntry::new(
            "notifications.hold_in_fullscreen",
            SettingsGroupId::Permissions,
            "Notifications",
            "Hold notifications while in full screen",
            "Keep website notifications quiet until you leave full screen.",
            SettingControl::Toggle,
        )
        .keywords(&["notifications", "fullscreen", "hold", "quiet", "focus"]),
        SettingEntry::new(
            "notifications.do_not_disturb",
            SettingsGroupId::Permissions,
            "Notifications",
            "Do Not Disturb",
            "Hold all website notifications until you turn Do Not Disturb off.",
            SettingControl::Toggle,
        )
        .keywords(&["notifications", "do not disturb", "dnd", "focus mode", "mute", "quiet"]),
        SettingEntry::new(
            "notifications.require_user_interaction",
            SettingsGroupId::Permissions,
            "Notifications",
            "Only show notification prompts after you interact with the page",
            "Sites that ask on load show a quiet waiting icon in the address bar instead of popping up.",
            SettingControl::Toggle,
        )
        .keywords(&["notifications", "permission", "prompt", "quiet", "post-prompt"]),
        SettingEntry::new(
            "permissions.notifications.block_new",
            SettingsGroupId::Permissions,
            "Notifications",
            "Block new requests asking to allow notifications",
            "Prevent websites not already allowed from asking to send notifications.",
            SettingControl::Toggle,
        )
        .keywords(&["notifications", "block", "requests", "permissions"]),
        SettingEntry::new(
            "permissions.location.block_new",
            SettingsGroupId::Permissions,
            "Location, Camera & Microphone",
            "Block new requests asking to access your location",
            "Prevent websites not already allowed from asking for your location.",
            SettingControl::Toggle,
        )
        .keywords(&["location", "geolocation", "block", "requests", "permissions"]),
        SettingEntry::new(
            "permissions.microphone.block_new",
            SettingsGroupId::Permissions,
            "Location, Camera & Microphone",
            "Block new requests asking to access your microphone",
            "Prevent websites not already allowed from asking to use your microphone.",
            SettingControl::Toggle,
        )
        .keywords(&["microphone", "mic", "audio", "block", "requests", "permissions"]),
        SettingEntry::new(
            "search.default_engine",
            SettingsGroupId::Search,
            "Search",
            "Default search engine",
            "The engine the address bar searches with.",
            SettingControl::Choice(
                crate::address_bar::SearchEngine::builtin_engines()
                    .into_iter()
                    .map(|engine| SettingOption::new(&engine.name, &engine.name))
                    .collect(),
            ),
        )
        .keywords(&["search", "engine", "default", "google", "duckduckgo", "bing"]),
        SettingEntry::new(
            "search.suggestions_enabled",
            SettingsGroupId::Search,
            "Search engine suggestions",
            "Show search suggestions",
            "Show suggestions from your default search engine while typing in the address bar.",
            SettingControl::Toggle,
        )
        .keywords(&["search", "suggestions", "address bar", "urlbar", "autocomplete"]),
        SettingEntry::new(
            "search.suggestions_in_private",
            SettingsGroupId::Search,
            "Search engine suggestions",
            "Search suggestions in private windows",
            "Send search queries to your search engine for suggestions in private tabs.",
            SettingControl::Toggle,
        )
        .keywords(&["search", "suggestions", "private", "incognito"]),
        SettingEntry::new(
            "general.new_tab_page",
            SettingsGroupId::General,
            "Startup",
            "New tabs open",
            "The address bar, as in Zen, or your home page. New windows and Alt+Home open the home page when there is one.",
            SettingControl::Choice(vec![opt("address_bar", "Address bar"), opt("home", "Home page")]),
        )
        .keywords(&["home", "homepage", "new tab", "new window", "start page"]),
        SettingEntry::new(
            "default_browser.always_check",
            SettingsGroupId::General,
            "Startup",
            "Always check if Zendia is your default browser",
            "Ask to make Zendia your default web browser at startup when another browser is set.",
            SettingControl::Toggle,
        )
        .keywords(&["default", "browser", "startup", "xdg", "check"]),
        SettingEntry::new(
            "default_browser.set",
            SettingsGroupId::General,
            "Startup",
            "Make Zendia your default browser",
            "Register Zendia as the default handler for web links and HTML files.",
            SettingControl::Action {
                button_label: "Make Default…".to_string(),
            },
        )
        .keywords(&["default", "browser", "startup", "http", "https"]),
        SettingEntry::new(
            "migration.open",
            SettingsGroupId::General,
            "Import Browser Data",
            "Import data from another browser",
            "Import bookmarks, history, passwords, and Zen or Arc spaces from another browser or file.",
            SettingControl::Action {
                button_label: "Import Data…".to_string(),
            },
        )
        .keywords(&[
            "import", "migrate", "bookmarks", "history", "passwords", "chrome", "firefox", "zen", "arc", "ardia", "brave",
            "edge",
        ]),
        SettingEntry::new(
            "migration.bookmarks_as_pinned_folders",
            SettingsGroupId::General,
            "Import Browser Data",
            "Import bookmark folders as pinned folders",
            "Also create collapsed pinned sidebar folders from imported bookmark folders (up to 250 tabs).",
            SettingControl::Toggle,
        )
        .keywords(&["import", "bookmarks", "pinned", "folders", "migration"]),
        SettingEntry::new(
            "translations.enabled",
            SettingsGroupId::General,
            "Languages and Translations",
            "Offer full page translation",
            "Detect pages written in other languages and offer on-device full-page translation.",
            SettingControl::Toggle,
        )
        .keywords(&["translate", "translation", "translations", "language", "languages", "offline"]),
        SettingEntry::new(
            "translations.automatically_popup",
            SettingsGroupId::General,
            "Languages and Translations",
            "Always offer to translate",
            "Automatically open the translation panel once per site when visiting a page in another language.",
            SettingControl::Toggle,
        )
        .keywords(&["translate", "translation", "popup", "offer", "automatic", "language"]),
        SettingEntry::new(
            "spellcheck.enabled",
            SettingsGroupId::General,
            "Languages and Translations",
            "Check your spelling as you type",
            "Underline misspelled words in editable text fields using Hunspell dictionaries.",
            SettingControl::Toggle,
        )
        .keywords(&["spell", "spelling", "spellcheck", "dictionary", "hunspell", "language"]),
        SettingEntry::new(
            "media.eme.enabled",
            SettingsGroupId::General,
            "Digital Rights Management (DRM) Content",
            "Play DRM-controlled content",
            "Allow sites to play protected audio and video using the sandboxed Widevine Content Decryption Module.",
            SettingControl::Toggle,
        )
        .keywords(&["drm", "widevine", "eme", "spotify", "netflix", "protected", "encrypted", "media"]),
        // --- Sync ---
        SettingEntry::new(
            "sync.account",
            SettingsGroupId::Sync,
            "Firefox Account",
            "Sign in to sync",
            "Sync your bookmarks, history, tabs, passwords, add-ons, settings, and spaces across all your devices.",
            SettingControl::Action {
                button_label: "Sign in…".to_string(),
            },
        )
        .keywords(&["sync", "account", "firefox", "fxa", "sign in", "login", "cloud"])
        .command("account.sign_in"),
        SettingEntry::new(
            "sync.now",
            SettingsGroupId::Sync,
            "Syncing",
            "Sync Now",
            "Run an immediate sync across every enabled collection.",
            SettingControl::Action {
                button_label: "Sync Now".to_string(),
            },
        )
        .keywords(&["sync", "now", "refresh", "upload", "download"])
        .command("sync.now"),
        SettingEntry::new(
            "sync.engine.spaces",
            SettingsGroupId::Sync,
            "Choose what to sync",
            "Spaces",
            "Sync your sidebar spaces, essentials, pinned tabs, folders, and split views across devices.",
            SettingControl::Toggle,
        )
        .keywords(&["sync", "spaces", "workspaces", "sidebar", "essentials", "pinned", "folders"]),
        SettingEntry::new(
            "sync.spaces.normal_tabs",
            SettingsGroupId::Sync,
            "Choose what to sync",
            "Include unpinned tabs",
            "Also sync regular unpinned tabs inside each space.",
            SettingControl::Toggle,
        )
        .keywords(&["sync", "spaces", "unpinned", "normal tabs"]),
        SettingEntry::new(
            "sync.engine.bookmarks",
            SettingsGroupId::Sync,
            "Choose what to sync",
            "Bookmarks",
            "Sync bookmarks and bookmark folders.",
            SettingControl::Toggle,
        )
        .keywords(&["sync", "bookmarks"]),
        SettingEntry::new(
            "sync.engine.history",
            SettingsGroupId::Sync,
            "Choose what to sync",
            "History",
            "Sync browsing history.",
            SettingControl::Toggle,
        )
        .keywords(&["sync", "history"]),
        SettingEntry::new(
            "sync.engine.tabs",
            SettingsGroupId::Sync,
            "Choose what to sync",
            "Open tabs",
            "Sync open tabs across devices and show remote tabs in Synced Tabs and the address bar.",
            SettingControl::Toggle,
        )
        .keywords(&["sync", "open tabs", "synced tabs", "devices"]),
        SettingEntry::new(
            "sync.engine.passwords",
            SettingsGroupId::Sync,
            "Choose what to sync",
            "Passwords",
            "Sync saved logins and passwords end-to-end encrypted.",
            SettingControl::Toggle,
        )
        .keywords(&["sync", "passwords", "logins"]),
        SettingEntry::new(
            "sync.engine.addresses",
            SettingsGroupId::Sync,
            "Choose what to sync",
            "Addresses",
            "Sync saved autofill addresses.",
            SettingControl::Toggle,
        )
        .keywords(&["sync", "addresses", "autofill"]),
        SettingEntry::new(
            "sync.engine.creditcards",
            SettingsGroupId::Sync,
            "Choose what to sync",
            "Payment methods",
            "Sync saved payment cards.",
            SettingControl::Toggle,
        )
        .keywords(&["sync", "payment", "credit cards", "autofill"]),
        SettingEntry::new(
            "sync.engine.addons",
            SettingsGroupId::Sync,
            "Choose what to sync",
            "Add-ons",
            "Sync installed extensions.",
            SettingControl::Toggle,
        )
        .keywords(&["sync", "addons", "extensions"]),
        SettingEntry::new(
            "sync.engine.prefs",
            SettingsGroupId::Sync,
            "Choose what to sync",
            "Settings",
            "Sync Zendia and Firefox-compatible settings.",
            SettingControl::Toggle,
        )
        .keywords(&["sync", "settings", "preferences"]),
        SettingEntry::new(
            "sync.devices",
            SettingsGroupId::Sync,
            "Devices",
            "Connected devices",
            "Manage devices signed in to your account and Send Tab targets.",
            SettingControl::Action {
                button_label: "Manage Devices…".to_string(),
            },
        )
        .keywords(&["sync", "devices", "send tab", "close tab", "phone", "desktop"])
        .command("sync.manage_devices"),
        SettingEntry::new(
            "updates.auto_install",
            SettingsGroupId::General,
            "Zendia Updates",
            "Automatically install updates (recommended)",
            "Download and stage Zendia updates automatically, or ask before downloading.",
            SettingControl::Toggle,
        )
        .keywords(&["update", "updates", "upgrade", "automatic", "version"]),
        SettingEntry::new(
            "updates.show_notification",
            SettingsGroupId::General,
            "Zendia Updates",
            "Show update notification after upgrading",
            "Display the \"Update Complete!\" sidebar card with release notes after Zendia updates.",
            SettingControl::Toggle,
        )
        .keywords(&["update", "notification", "whats new", "release notes"]),
        SettingEntry::new(
            "profiles.open",
            SettingsGroupId::General,
            "Profiles",
            "Manage user profiles",
            "Create, rename, delete, or launch separate Zendia user profiles.",
            SettingControl::Action {
                button_label: "Manage Profiles…".to_string(),
            },
        )
        .keywords(&["profile", "profiles", "user", "account", "about:profiles"]),
    ];
    if !crate::captcha::captcha_subagent_allowed() {
        entries.retain(|entry| {
            !matches!(
                entry.key.as_str(),
                "agent.captcha_enabled" | "agent.captcha_labels" | "agent.captcha_agent" | "agent.captcha_model"
            )
        });
    }
    entries
}

/// Searches the settings catalog by title, description, section, group name, and keywords.
///
/// Every whitespace-separated query token must match at least one field (case-insensitive). Results are ordered with
/// title matches ahead of description/keyword matches.
pub fn search_settings(query: &str) -> Vec<SettingEntry> {
    let trimmed = query.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return settings_catalog();
    }
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    let mut scored: Vec<(u8, usize, SettingEntry)> = Vec::new();

    for (index, item) in settings_catalog().into_iter().enumerate() {
        let title_l = item.title.to_ascii_lowercase();
        let desc_l = item.description.to_ascii_lowercase();
        let section_l = item.section.to_ascii_lowercase();
        let group_l = item.group.label().to_ascii_lowercase();
        let kw_l: Vec<String> = item.keywords.iter().map(|k| k.to_ascii_lowercase()).collect();

        let all_match = tokens.iter().all(|tok| {
            title_l.contains(tok)
                || desc_l.contains(tok)
                || section_l.contains(tok)
                || group_l.contains(tok)
                || kw_l.iter().any(|k| k.contains(tok))
        });
        if !all_match {
            continue;
        }

        let rank = if title_l.starts_with(&trimmed) {
            0
        } else if tokens.iter().all(|tok| title_l.contains(tok)) {
            1
        } else if tokens
            .iter()
            .all(|tok| section_l.contains(tok) || group_l.contains(tok))
        {
            2
        } else if tokens.iter().all(|tok| desc_l.contains(tok)) {
            3
        } else {
            4
        };
        scored.push((rank, index, item));
    }

    scored.sort_by_key(|(rank, index, _)| (*rank, *index));
    scored.into_iter().map(|(_, _, item)| item).collect()
}

/// Reads the current boolean value of a toggle setting from `model`.
pub fn setting_bool_value(model: &BrowserModel, key: &str) -> Option<bool> {
    let s = &model.settings;
    match key {
        "tabs.show_newtab_vertical" => Some(s.show_new_tab_on_tab_list),
        "tabs.newtab_button_top" => Some(s.new_tab_button_top),
        "layout.compact_mode" => Some(model.layout.compact_mode),
        "compact.toolbar_flash_popup" => Some(s.compact_toolbar_flash_popup),
        "compact.show_on_hover" => Some(s.compact_show_on_hover),
        "compact.animate_sidebar" => Some(s.compact_animate_sidebar),
        "compact.show_background_tab_toast" => Some(s.compact_show_background_tab_toast),
        "window.drag_from_content" => Some(s.window_drag_from_content),
        "display.limit_60fps" => Some(s.limit_frame_rate_60),
        "fullscreen.autohide" => Some(s.fullscreen_autohide),
        "gestures.swipe_navigation" => Some(s.touchpad_swipe_navigation),
        "gestures.pinch_zoom" => Some(s.touchpad_pinch_zoom),
        "glass.adaptive" => Some(s.glass_adaptive),
        "glass.reduce_transparency" => Some(s.glass_reduce_transparency),
        "glass.increase_contrast" => Some(s.glass_increase_contrast),
        "glass.reduce_motion" => Some(s.glass_reduce_motion),
        "media.controls_enabled" => Some(s.media_controls_enabled),
        "media.hardware_keys_enabled" => Some(s.media_hardware_keys_enabled),
        "pip.video_toggle_enabled" => Some(s.pip_video_toggle_enabled),
        "pip.enable_when_switching_tabs" => Some(s.pip_enable_when_switching_tabs),
        "pip.respect_disable_pip" => Some(s.pip_respect_disable_pip),
        "layout.tab_switch_motion" => Some(model.layout.tab_switch_motion),
        "workspaces.sync_only_pinned_tabs" => Some(s.sync_only_pinned_tabs),
        "workspaces.hide_default_container_indicator" => Some(s.hide_default_container_indicator),
        "workspaces.force_container_workspace" => Some(s.force_container_workspace),
        "tabs.close_on_back_with_no_history" => Some(s.close_on_back_with_no_history),
        "tabs.ctrl_tab_switches_recent" => Some(s.ctrl_tab_switches_recent),
        "tabs.ctrl_tab_ignore_pending" => Some(s.ctrl_tab_ignore_pending_tabs),
        "tabs.ctrl_tab_cycle_by_attribute" => Some(s.ctrl_tab_cycle_by_attribute),
        "tabs.select_recently_used_on_close" => Some(s.select_recently_used_on_close),
        "tabs.close_window_with_last_tab" => Some(s.close_window_with_last_tab),
        "tabs.warn_on_close" => Some(s.warn_on_close_tabs),
        "tabs.warn_on_quit_shortcut" => Some(s.warn_on_quit_shortcut),
        "pinned.restore_url_on_startup" => Some(s.restore_pinned_tabs_on_startup),
        "pinned.separate_essentials" => Some(s.separate_essentials_per_container),
        "spaces.continue_where_left_off" => Some(s.continue_where_left_off),
        "glance.enabled" => Some(s.glance_enabled),
        "vim.enabled" => Some(model.vim_mode_enabled),
        "vim.statusline_enabled" => Some(model.statusline.enabled),
        "ai.enabled" | "zendia.ai.enabled" => Some(s.ai_enabled),
        "agent.steal_focus" => Some(s.agent_steal_focus),
        "agent.loop_enabled" => Some(s.agent_loop_enabled),
        "agent.captcha_enabled" | "zendia.captcha.agent" => Some(s.agent_captcha_enabled),
        "agent.captcha_labels" | "zendia.captcha.agent.labels" => Some(s.agent_captcha_labels),
        "media.eme.enabled" | "drm.enabled" => Some(s.drm_enabled),
        "downloads.resume_on_start" => Some(s.downloads_resume_on_start),
        "downloads.preserve_server_mtime" => Some(s.downloads_preserve_server_mtime),
        "passwords.remember" => Some(s.passwords_remember),
        "passwords.autofill" => Some(s.passwords_autofill),
        "passwords.generate" => Some(s.passwords_generate),
        "passwords.breach_alerts" => Some(s.passwords_breach_alerts),
        "autofill.addresses" => Some(s.autofill_addresses),
        "autofill.cards" => Some(s.autofill_cards),
        "privacy.global_privacy_control" => Some(model.privacy.global_privacy_control),
        "privacy.content_blocker_enabled" => Some(model.privacy.content_blocker_enabled),
        "privacy.delete_cookies_on_close" => Some(s.delete_cookies_on_close),
        "privacy.remember_browsing_history" => Some(s.remember_browsing_history),
        "privacy.clear_history_on_close" => Some(s.clear_history_on_close),
        "privacy.block_popups" => Some(s.block_popups),
        "privacy.doh_dnssec" => Some(s.doh_dnssec),
        "privacy.form_history" => Some(s.form_history),
        "notifications.hold_in_fullscreen" => Some(s.notifications_hold_in_fullscreen),
        "notifications.do_not_disturb" => Some(s.notifications_do_not_disturb),
        "notifications.require_user_interaction" => Some(s.notifications_require_user_interaction),
        "permissions.notifications.block_new" => Some(model.permission_defaults.block_new_notifications),
        "permissions.location.block_new" => Some(model.permission_defaults.block_new_location),
        "permissions.microphone.block_new" => Some(model.permission_defaults.block_new_microphone),
        "permissions.camera.block_new" => Some(model.permission_defaults.block_new_camera),
        "permissions.autoplay.block_new" => Some(model.permission_defaults.block_new_autoplay),
        "search.suggestions_enabled" => Some(s.search_suggestions_enabled),
        "search.suggestions_in_private" => Some(s.search_suggestions_in_private),
        "default_browser.always_check" => Some(s.check_default_browser),
        "migration.bookmarks_as_pinned_folders" => Some(s.migration_bookmarks_as_pinned_folders),
        "spellcheck.enabled" => Some(s.spellcheck_default != 0),
        "translations.enabled" => Some(s.translations_enabled),
        "translations.automatically_popup" => Some(s.translations_automatically_popup),
        "updates.auto_install" => Some(s.updates_auto_install),
        "updates.show_notification" => Some(s.updates_show_notification),
        "webchat.new_chat_per_page" => Some(s.webchat_new_chat_per_page),
        "webchat.ask_menu" => Some(s.webchat_ask_menu),
        "sync.engine.bookmarks" => Some(model.sync.engines.bookmarks),
        "sync.engine.history" => Some(model.sync.engines.history),
        "sync.engine.tabs" => Some(model.sync.engines.tabs),
        "sync.engine.passwords" => Some(model.sync.engines.passwords),
        "sync.engine.addresses" => Some(model.sync.engines.addresses),
        "sync.engine.creditcards" => Some(model.sync.engines.creditcards),
        "sync.engine.addons" => Some(model.sync.engines.addons),
        "sync.engine.prefs" => Some(model.sync.engines.prefs),
        "sync.engine.spaces" => Some(model.sync.engines.spaces),
        "sync.spaces.normal_tabs" => Some(model.sync.engines.spaces_normal_tabs),
        _ => None,
    }
}

/// Reads the current string value of a choice setting from `model`.
pub fn setting_choice_value(model: &BrowserModel, key: &str) -> Option<String> {
    match key {
        "general.new_tab_page" => Some(
            if model.settings.new_tab_opens_home {
                "home"
            } else {
                "address_bar"
            }
            .to_string(),
        ),
        "search.default_engine" => Some(model.search_engine.name.clone()),
        "privacy.history_mode" => Some(model.settings.history_mode.as_str().to_string()),
        "privacy.https_only_mode" => Some(model.settings.https_only_mode.as_str().to_string()),
        "privacy.doh_mode" => Some(model.settings.doh_mode.as_str().to_string()),
        "privacy.doh_provider" => Some(model.settings.doh_provider.as_str().to_string()),
        "layout.toolbar_layout" => Some(
            match model.layout.toolbar_layout {
                ToolbarLayout::Single => "single",
                ToolbarLayout::Multiple => "multiple",
                ToolbarLayout::Collapsed => "collapsed",
            }
            .to_string(),
        ),
        "layout.sidebar_side" => Some(
            match model.layout.sidebar_side {
                SidebarSide::Left => "left",
                SidebarSide::Right => "right",
            }
            .to_string(),
        ),
        "layout.compact_hide" => Some(model.layout.compact_hide.as_str().to_string()),
        "theme.scheme" => Some(model.theme.scheme.as_str().to_string()),
        "theme.websites" => Some(model.theme.websites.as_str().to_string()),
        "glass.tinting" => Some(model.settings.glass_tinting_percent.to_string()),
        "glass.blur" => Some(model.settings.glass_blur_percent.to_string()),
        "pinned.close_shortcut_behavior" => Some(model.settings.pinned_tab_close_behavior.as_str().to_string()),
        "glance.trigger" => Some(model.settings.glance_trigger.as_str().to_string()),
        "vim.mascot" => Some(model.statusline.mascot.as_str().to_string()),
        "vim.statusline_show" => Some(model.statusline.show.as_str().to_string()),
        "vim.window_colour" => Some(model.statusline.window_colour.as_str().to_string()),
        "agent.default" => model
            .default_agent_id
            .as_ref()
            .map(|id| id.0.clone())
            .or_else(|| model.agents.first().map(|a| a.id.0.clone())),
        "agent.panel_layout" => Some(panel_layout_str(
            model.panel_prefs(&SidePanelId::new(AGENT_PANEL_ID)).layout,
        )),
        "agent.panel_side" => Some(panel_side_str(
            model.panel_prefs(&SidePanelId::new(AGENT_PANEL_ID)).side,
        )),
        "agents.panel_layout" => Some(panel_layout_str(
            model.panel_prefs(&SidePanelId::new(AGENTS_PANEL_ID)).layout,
        )),
        "webchat.panel_layout" => Some(panel_layout_str(
            model.panel_prefs(&SidePanelId::new(WEBCHAT_PANEL_ID)).layout,
        )),
        "webchat.panel_side" => Some(panel_side_str(
            model.panel_prefs(&SidePanelId::new(WEBCHAT_PANEL_ID)).side,
        )),
        _ => None,
    }
}

fn panel_layout_str(layout: SidePanelLayout) -> String {
    match layout {
        SidePanelLayout::Float => "float",
        SidePanelLayout::Slide => "slide",
        SidePanelLayout::Split => "split",
    }
    .to_string()
}

fn parse_panel_layout(raw: &str) -> Option<SidePanelLayout> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "float" => Some(SidePanelLayout::Float),
        "slide" => Some(SidePanelLayout::Slide),
        "split" => Some(SidePanelLayout::Split),
        _ => None,
    }
}

fn panel_side_str(side: SidePanelSide) -> String {
    match side {
        SidePanelSide::Left => "left",
        SidePanelSide::Right => "right",
    }
    .to_string()
}

fn parse_panel_side(raw: &str) -> Option<SidePanelSide> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "left" => Some(SidePanelSide::Left),
        "right" => Some(SidePanelSide::Right),
        _ => None,
    }
}

fn parse_bool(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// Builds the typed [`Command`] that updates setting `key` to `value`, binding to existing browser commands whenever one
/// exists.
pub fn command_for_setting_change(key: &str, value: &str) -> Option<Command> {
    match key {
        "search.default_engine" => {
            crate::onboarding::resolve_search_engine_by_name(value).map(|engine| Command::SettingsSetSearchEngine {
                name: engine.name,
                search_url: engine.search_url,
            })
        }
        "passwords.manage" => Some(Command::PasswordsOpen),
        "sync.sign_in" => Some(Command::AccountSignIn {
            entrypoint: Some("settings".to_string()),
        }),
        "sync.now" => Some(Command::SyncNow),
        "sync.open" => Some(Command::SettingsOpen {
            group: Some(SettingsGroupId::Sync),
        }),
        "default_browser.set" => Some(Command::DefaultBrowserSet),
        "migration.open" => Some(Command::ImportOpen { source_key: None }),
        "spellcheck.enabled" => Some(Command::SpellCheckSetEnabled {
            enabled: parse_bool(value)?,
        }),
        "media.eme.enabled" | "drm.enabled" => Some(Command::DrmSetEnabled {
            enabled: parse_bool(value)?,
        }),
        "translations.enabled" => Some(Command::Translation(
            crate::translation::TranslationAction::SetEnabled {
                enabled: parse_bool(value)?,
            },
        )),
        "translations.automatically_popup" => Some(Command::Translation(
            crate::translation::TranslationAction::SetAutomaticallyPopup {
                enabled: parse_bool(value)?,
            },
        )),
        "passwords.exceptions" | "passwords.primary_password" => Some(Command::SettingsOpen {
            group: Some(SettingsGroupId::Passwords),
        }),
        "permissions.notifications.block_new" => Some(Command::SitePermissionPolicySet {
            permission: crate::site_info::SitePermissionKind::Notifications,
            block_new: parse_bool(value)?,
        }),
        "permissions.location.block_new" => Some(Command::SitePermissionPolicySet {
            permission: crate::site_info::SitePermissionKind::Location,
            block_new: parse_bool(value)?,
        }),
        "permissions.microphone.block_new" => Some(Command::SitePermissionPolicySet {
            permission: crate::site_info::SitePermissionKind::Microphone,
            block_new: parse_bool(value)?,
        }),
        "permissions.camera.block_new" => Some(Command::SitePermissionPolicySet {
            permission: crate::site_info::SitePermissionKind::Camera,
            block_new: parse_bool(value)?,
        }),
        "permissions.autoplay.block_new" => Some(Command::SitePermissionPolicySet {
            permission: crate::site_info::SitePermissionKind::Autoplay,
            block_new: parse_bool(value)?,
        }),
        "privacy.global_privacy_control" => Some(Command::PrivacySetGlobalPrivacyControl {
            enabled: parse_bool(value)?,
        }),
        "privacy.content_blocker_enabled" => Some(Command::PrivacySetContentBlockerEnabled {
            enabled: parse_bool(value)?,
        }),
        "privacy.https_only_mode" => Some(Command::PrivacySetHttpsOnly {
            mode: crate::privacy::HttpsOnlyMode::parse(value)?,
        }),
        "privacy.doh_mode" => Some(Command::PrivacySetDoh {
            mode: Some(crate::privacy::DohMode::parse(value)?),
            provider: None,
            custom_uri: None,
            custom_type: None,
            dnssec: None,
        }),
        "downloads.proxy"
        | "downloads.dns"
        | "downloads.adapter"
        | "downloads.site_rules"
        | "downloads.site_logins"
        | "downloads.capture" => Some(Command::SettingsOpen {
            group: Some(SettingsGroupId::Downloads),
        }),
        "layout.toolbar_layout" => {
            let layout = match value.trim().to_ascii_lowercase().as_str() {
                "single" => ToolbarLayout::Single,
                "multiple" => ToolbarLayout::Multiple,
                "collapsed" => ToolbarLayout::Collapsed,
                _ => return None,
            };
            Some(Command::LayoutSetToolbarLayout { layout })
        }
        "layout.sidebar_side" => {
            let side = match value.trim().to_ascii_lowercase().as_str() {
                "left" => SidebarSide::Left,
                "right" => SidebarSide::Right,
                _ => return None,
            };
            Some(Command::SidebarSetSide { side })
        }
        "layout.compact_mode" => Some(Command::LayoutSetCompactMode {
            enabled: parse_bool(value)?,
        }),
        "layout.compact_hide" => Some(Command::LayoutSetCompactHide {
            hide: CompactHide::parse(value)?,
        }),
        "layout.tab_switch_motion" => Some(Command::LayoutSetTabSwitchMotion {
            enabled: parse_bool(value)?,
        }),
        "theme.scheme" => Some(Command::ThemeSet {
            scheme: Some(ThemeScheme::parse(value)?),
            overrides: None,
        }),
        "theme.websites" => Some(Command::ThemeSetWebsites {
            scheme: ThemeScheme::parse(value)?,
        }),
        "vim.enabled" => Some(Command::VimSetEnabled {
            enabled: parse_bool(value)?,
        }),
        "vim.statusline_enabled" => Some(Command::StatuslineSetEnabled {
            enabled: parse_bool(value)?,
        }),
        "vim.mascot" => Some(Command::StatuslineSetMascot {
            mascot: Mascot::parse(value)?,
        }),
        "vim.window_colour" => Some(Command::VimSetWindowColour {
            colour: VimWindowColour::parse(value)?,
        }),
        "vim.statusline_show" => Some(Command::StatuslineSetShow {
            show: StatuslineShow::parse(value)?,
        }),
        "agent.default" => Some(Command::AgentSelect {
            agent_id: Some(AgentId::new(value.trim())),
        }),
        "agent.panel_layout" => Some(Command::PanelSetLayout {
            panel_id: SidePanelId::new(AGENT_PANEL_ID),
            layout: parse_panel_layout(value)?,
        }),
        "agent.panel_side" => Some(Command::PanelSetSide {
            panel_id: SidePanelId::new(AGENT_PANEL_ID),
            side: parse_panel_side(value)?,
        }),
        "agents.panel_layout" => Some(Command::PanelSetLayout {
            panel_id: SidePanelId::new(AGENTS_PANEL_ID),
            layout: parse_panel_layout(value)?,
        }),
        "webchat.panel_layout" => Some(Command::PanelSetLayout {
            panel_id: SidePanelId::new(WEBCHAT_PANEL_ID),
            layout: parse_panel_layout(value)?,
        }),
        "webchat.panel_side" => Some(Command::PanelSetSide {
            panel_id: SidePanelId::new(WEBCHAT_PANEL_ID),
            side: parse_panel_side(value)?,
        }),
        "spaces.create" => Some(Command::SpaceCreateFormOpen),
        _ => Some(Command::SettingsSet {
            key: key.to_string(),
            value: value.to_string(),
        }),
    }
}

/// Applies a Phase 13 setting update directly to [`BrowserSettings`].
pub fn apply_browser_setting(settings: &mut BrowserSettings, key: &str, value: &str) -> Result<(), String> {
    let bool_val = |v: &str| parse_bool(v).ok_or_else(|| format!("expected boolean value for `{key}`, got `{v}`"));
    match key {
        "tabs.show_newtab_vertical" => settings.show_new_tab_on_tab_list = bool_val(value)?,
        "tabs.newtab_button_top" => settings.new_tab_button_top = bool_val(value)?,
        "compact.toolbar_flash_popup" => settings.compact_toolbar_flash_popup = bool_val(value)?,
        "compact.show_on_hover" => settings.compact_show_on_hover = bool_val(value)?,
        "compact.animate_sidebar" => settings.compact_animate_sidebar = bool_val(value)?,
        "compact.show_background_tab_toast" => settings.compact_show_background_tab_toast = bool_val(value)?,
        "window.drag_from_content" => settings.window_drag_from_content = bool_val(value)?,
        "display.limit_60fps" => settings.limit_frame_rate_60 = bool_val(value)?,
        "fullscreen.autohide" => settings.fullscreen_autohide = bool_val(value)?,
        "gestures.swipe_navigation" => settings.touchpad_swipe_navigation = bool_val(value)?,
        "gestures.pinch_zoom" => settings.touchpad_pinch_zoom = bool_val(value)?,
        "glass.tinting" => {
            let trimmed = value.trim().trim_end_matches('%');
            let parsed = trimmed
                .parse::<f32>()
                .map_err(|_| format!("expected number 0..=1 or 0..=100 for `glass.tinting`, got `{value}`"))?;
            let pct = if !value.contains('%') && trimmed.contains('.') && (0.0..=1.0).contains(&parsed) {
                (parsed * 100.0).round() as u8
            } else {
                parsed.clamp(0.0, 100.0).round() as u8
            };
            settings.glass_tinting_percent = pct.min(100);
        }
        "glass.blur" => {
            let trimmed = value.trim().trim_end_matches('%');
            let parsed = trimmed
                .parse::<f32>()
                .map_err(|_| format!("expected number 0..=200 for `glass.blur`, got `{value}`"))?;
            let pct = if !value.contains('%') && trimmed.contains('.') && (0.0..=2.0).contains(&parsed) {
                (parsed * 100.0).round() as u16
            } else {
                parsed.clamp(0.0, 200.0).round() as u16
            };
            settings.glass_blur_percent = pct.min(200);
        }
        "glass.adaptive" => settings.glass_adaptive = bool_val(value)?,
        "glass.reduce_transparency" => settings.glass_reduce_transparency = bool_val(value)?,
        "glass.increase_contrast" => settings.glass_increase_contrast = bool_val(value)?,
        "glass.reduce_motion" => settings.glass_reduce_motion = bool_val(value)?,
        "media.controls_enabled" => settings.media_controls_enabled = bool_val(value)?,
        "media.hardware_keys_enabled" => settings.media_hardware_keys_enabled = bool_val(value)?,
        "pip.video_toggle_enabled" => settings.pip_video_toggle_enabled = bool_val(value)?,
        "pip.enable_when_switching_tabs" => settings.pip_enable_when_switching_tabs = bool_val(value)?,
        "pip.respect_disable_pip" => settings.pip_respect_disable_pip = bool_val(value)?,
        "workspaces.sync_only_pinned_tabs" => settings.sync_only_pinned_tabs = bool_val(value)?,
        "workspaces.hide_default_container_indicator" => settings.hide_default_container_indicator = bool_val(value)?,
        "workspaces.force_container_workspace" => settings.force_container_workspace = bool_val(value)?,
        "tabs.close_on_back_with_no_history" => settings.close_on_back_with_no_history = bool_val(value)?,
        "tabs.ctrl_tab_switches_recent" => settings.ctrl_tab_switches_recent = bool_val(value)?,
        "tabs.ctrl_tab_ignore_pending" => settings.ctrl_tab_ignore_pending_tabs = bool_val(value)?,
        "tabs.ctrl_tab_cycle_by_attribute" => settings.ctrl_tab_cycle_by_attribute = bool_val(value)?,
        "tabs.select_recently_used_on_close" => settings.select_recently_used_on_close = bool_val(value)?,
        "tabs.close_window_with_last_tab" => settings.close_window_with_last_tab = bool_val(value)?,
        "tabs.warn_on_close" => settings.warn_on_close_tabs = bool_val(value)?,
        "tabs.warn_on_quit_shortcut" => settings.warn_on_quit_shortcut = bool_val(value)?,
        "session.max_windows_undo" => {
            let n: usize = value
                .trim()
                .parse()
                .map_err(|_| format!("expected non-negative integer for `{key}`, got `{value}`"))?;
            settings.max_windows_undo = n.min(20);
        }
        "spaces.continue_where_left_off" => settings.continue_where_left_off = bool_val(value)?,
        "pinned.restore_url_on_startup" => settings.restore_pinned_tabs_on_startup = bool_val(value)?,
        "pinned.separate_essentials" => settings.separate_essentials_per_container = bool_val(value)?,
        "pinned.close_shortcut_behavior" => {
            settings.pinned_tab_close_behavior = PinnedTabCloseBehavior::parse(value)
                .ok_or_else(|| format!("unknown pinned tab close behavior `{value}`"))?;
        }
        "glance.enabled" => settings.glance_enabled = bool_val(value)?,
        "passwords.remember" => settings.passwords_remember = bool_val(value)?,
        "passwords.autofill" => settings.passwords_autofill = bool_val(value)?,
        "passwords.generate" => settings.passwords_generate = bool_val(value)?,
        "passwords.breach_alerts" => settings.passwords_breach_alerts = bool_val(value)?,
        "autofill.addresses" => settings.autofill_addresses = bool_val(value)?,
        "autofill.cards" => settings.autofill_cards = bool_val(value)?,
        "privacy.global_privacy_control" => settings.global_privacy_control = bool_val(value)?,
        "privacy.delete_cookies_on_close" => settings.delete_cookies_on_close = bool_val(value)?,
        "privacy.remember_browsing_history" => settings.remember_browsing_history = bool_val(value)?,
        "privacy.clear_history_on_close" => settings.clear_history_on_close = bool_val(value)?,
        "privacy.block_popups" => settings.block_popups = bool_val(value)?,
        "privacy.doh_dnssec" => settings.doh_dnssec = bool_val(value)?,
        "privacy.history_mode" => {
            settings.history_mode =
                crate::privacy::HistoryMode::parse(value).ok_or_else(|| format!("unknown history mode `{value}`"))?;
        }
        "privacy.https_only_mode" => {
            settings.https_only_mode = crate::privacy::HttpsOnlyMode::parse(value)
                .ok_or_else(|| format!("unknown HTTPS-Only mode `{value}`"))?;
        }
        "privacy.doh_mode" => {
            settings.doh_mode = crate::privacy::DohMode::parse(value)
                .ok_or_else(|| format!("unknown DNS over HTTPS mode `{value}`"))?;
        }
        "privacy.doh_provider" => {
            settings.doh_provider = crate::privacy::DohProvider::parse(value)
                .ok_or_else(|| format!("unknown DNS over HTTPS provider `{value}`"))?;
        }
        "privacy.doh_custom_uri" => settings.doh_custom_uri = value.trim().to_string(),
        "privacy.doh_custom_type" => {
            settings.doh_custom_type =
                crate::privacy::EngineDnsType::parse(value).ok_or_else(|| format!("unknown DNS type `{value}`"))?;
        }
        "privacy.form_history" => settings.form_history = bool_val(value)?,
        "notifications.hold_in_fullscreen" => settings.notifications_hold_in_fullscreen = bool_val(value)?,
        "notifications.do_not_disturb" => settings.notifications_do_not_disturb = bool_val(value)?,
        "notifications.require_user_interaction" => settings.notifications_require_user_interaction = bool_val(value)?,
        "search.suggestions_enabled" => settings.search_suggestions_enabled = bool_val(value)?,
        "search.suggestions_in_private" => settings.search_suggestions_in_private = bool_val(value)?,
        "default_browser.always_check" => settings.check_default_browser = bool_val(value)?,
        "general.home_page" => settings.home_page = normalize_home_page(value),
        "general.new_tab_page" => {
            settings.new_tab_opens_home = match value {
                "home" => true,
                "address_bar" => false,
                other => return Err(format!("unknown new tab page `{other}`")),
            }
        }
        "migration.bookmarks_as_pinned_folders" => settings.migration_bookmarks_as_pinned_folders = bool_val(value)?,
        "spellcheck.enabled" => settings.spellcheck_default = if bool_val(value)? { 1 } else { 0 },
        "translations.enabled" => settings.translations_enabled = bool_val(value)?,
        "translations.automatically_popup" => settings.translations_automatically_popup = bool_val(value)?,
        "translations.prefer_higher_quality" => settings.translations_prefer_higher_quality = bool_val(value)?,
        "updates.auto_install" => settings.updates_auto_install = bool_val(value)?,
        "updates.show_notification" => settings.updates_show_notification = bool_val(value)?,
        "glance.trigger" => {
            settings.glance_trigger =
                GlanceTrigger::parse(value).ok_or_else(|| format!("unknown Glance trigger `{value}`"))?;
        }
        "vim.leader" | "zendia.leader" => {
            let trimmed = if value == " " { "<Space>" } else { value.trim() };
            if trimmed.is_empty() {
                settings.vim_leader = "<Space>".to_string();
            } else {
                if trimmed.to_ascii_lowercase().contains("<leader>") {
                    return Err("leader cannot contain <leader>".to_string());
                }
                zendia_keymap::KeySequence::parse(trimmed)
                    .map_err(|e| format!("invalid leader key `{trimmed}`: {e}"))?;
                settings.vim_leader = trimmed.to_string();
            }
        }
        "vim.timeoutlen" | "zendia.timeoutlen" => {
            let ms: u64 = value
                .trim()
                .parse()
                .map_err(|_| format!("expected non-negative milliseconds for `{key}`, got `{value}`"))?;
            settings.vim_timeoutlen = ms.clamp(10, 10_000);
        }
        "ai.enabled" | "zendia.ai.enabled" => settings.ai_enabled = bool_val(value)?,
        "agent.steal_focus" => settings.agent_steal_focus = bool_val(value)?,
        "agent.loop_enabled" => settings.agent_loop_enabled = bool_val(value)?,
        "agent.captcha_enabled" | "zendia.captcha.agent" => settings.agent_captcha_enabled = bool_val(value)?,
        "agent.captcha_labels" | "zendia.captcha.agent.labels" => settings.agent_captcha_labels = bool_val(value)?,
        "agent.captcha_agent" | "zendia.captcha.agent.driver" => {
            let trimmed = value.trim();
            let normalized = if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
                String::new()
            } else if trimmed.eq_ignore_ascii_case("claude-code") {
                "claude".to_string()
            } else {
                trimmed.to_ascii_lowercase()
            };
            if settings.agent_captcha_agent != normalized {
                settings.agent_captcha_agent = normalized;
                // Reset explicit model when switching target agent CLI so an incompatible model id never lingers.
                settings.agent_captcha_model.clear();
            }
        }
        "agent.captcha_model" | "zendia.captcha.agent.model" => {
            let trimmed = value.trim();
            settings.agent_captcha_model = if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
                String::new()
            } else {
                trimmed.to_string()
            };
        }
        "agent.dictation_hold_key" | "zendia.dictation.hold-key" => {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                settings.dictation_hold_key = "<A-Space>".to_string();
            } else {
                trimmed
                    .parse::<zendia_keymap::KeyStroke>()
                    .map_err(|e| format!("invalid dictation key `{trimmed}`: {e}"))?;
                settings.dictation_hold_key = trimmed.to_string();
            }
        }
        "agent.dictation_debug" | "zendia.dictation.debug" => settings.dictation_debug = bool_val(value)?,
        "agent.dictation_preload" | "zendia.dictation.preload" => settings.dictation_preload = bool_val(value)?,
        "media.eme.enabled" | "drm.enabled" => settings.drm_enabled = bool_val(value)?,
        "downloads.resume_on_start" => settings.downloads_resume_on_start = bool_val(value)?,
        "downloads.preserve_server_mtime" => settings.downloads_preserve_server_mtime = bool_val(value)?,
        "downloads.default_connections" => {
            let n: u32 = value
                .trim()
                .parse()
                .map_err(|_| format!("expected connection count for `{key}`, got `{value}`"))?;
            settings.downloads_default_connections = n.clamp(1, 128);
        }
        "downloads.global_speed_limit" => {
            let trimmed = value.trim();
            if trimmed.is_empty() || trimmed == "0" || trimmed.eq_ignore_ascii_case("unlimited") {
                settings.global_download_speed_limit = None;
            } else {
                let bps: u64 = trimmed
                    .parse()
                    .map_err(|_| format!("expected bytes/sec for `{key}`, got `{value}`"))?;
                settings.global_download_speed_limit = (bps > 0).then_some(bps);
            }
        }
        "webchat.new_chat_per_page" => {
            settings.webchat_new_chat_per_page =
                parse_bool(value).ok_or_else(|| format!("expected boolean for `{key}`, got `{value}`"))?;
        }
        "webchat.ask_menu" => {
            settings.webchat_ask_menu =
                parse_bool(value).ok_or_else(|| format!("expected boolean for `{key}`, got `{value}`"))?;
        }
        "webchat.prompts" => {
            settings.webchat_custom_prompts_json = value.to_string();
        }
        "reader.font_size" => {
            let n: u8 = value
                .trim()
                .parse()
                .map_err(|_| format!("expected integer 1..=15 for `{key}`, got `{value}`"))?;
            settings.reader.font_size = n.clamp(crate::reader::FONT_SIZE_MIN, crate::reader::FONT_SIZE_MAX);
        }
        "reader.font_type" => {
            settings.reader.font_type = crate::reader::ReaderFontType::parse(value)
                .ok_or_else(|| format!("invalid font type `{value}` for `{key}`"))?;
        }
        "reader.font_weight" => {
            settings.reader.font_weight = crate::reader::ReaderFontWeight::parse(value)
                .ok_or_else(|| format!("invalid font weight `{value}` for `{key}`"))?;
        }
        "reader.content_width" => {
            let n: u8 = value
                .trim()
                .parse()
                .map_err(|_| format!("expected integer 1..=9 for `{key}`, got `{value}`"))?;
            settings.reader.content_width = n.clamp(crate::reader::SLIDER_MIN, crate::reader::SLIDER_MAX);
        }
        "reader.line_height" => {
            let n: u8 = value
                .trim()
                .parse()
                .map_err(|_| format!("expected integer 1..=9 for `{key}`, got `{value}`"))?;
            settings.reader.line_height = n.clamp(crate::reader::SLIDER_MIN, crate::reader::SLIDER_MAX);
        }
        "reader.character_spacing" => {
            let n: u8 = value
                .trim()
                .parse()
                .map_err(|_| format!("expected integer 1..=9 for `{key}`, got `{value}`"))?;
            settings.reader.character_spacing = n.clamp(crate::reader::SLIDER_MIN, crate::reader::SLIDER_MAX);
        }
        "reader.word_spacing" => {
            let n: u8 = value
                .trim()
                .parse()
                .map_err(|_| format!("expected integer 1..=9 for `{key}`, got `{value}`"))?;
            settings.reader.word_spacing = n.clamp(crate::reader::SLIDER_MIN, crate::reader::SLIDER_MAX);
        }
        "reader.text_alignment" => {
            settings.reader.text_alignment = crate::reader::ReaderTextAlignment::parse(value)
                .ok_or_else(|| format!("invalid alignment `{value}` for `{key}`"))?;
        }
        "reader.color_scheme" => {
            let scheme = crate::reader::ReaderColorScheme::parse(value)
                .ok_or_else(|| format!("invalid color scheme `{value}` for `{key}`"))?;
            settings.reader.color_scheme = scheme;
            if scheme != crate::reader::ReaderColorScheme::Custom {
                settings.reader.last_preset_scheme = scheme;
            }
        }
        "narrate.rate" => {
            let n: i32 = value
                .trim()
                .parse()
                .map_err(|_| format!("expected integer -100..=100 for `{key}`, got `{value}`"))?;
            settings.reader.narrate_rate = n.clamp(crate::reader::NARRATE_RATE_MIN, crate::reader::NARRATE_RATE_MAX);
        }
        _ => return Err(format!("unknown setting key `{key}`")),
    }
    Ok(())
}

/// The home page as typed, read as the address bar reads an address (`localhost` and IP addresses get `http://`,
/// other hosts `https://`); blank means none.
pub fn normalize_home_page(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    match crate::address_bar::classify_location_input(trimmed, &crate::address_bar::SearchEngine::default()) {
        Some(crate::address_bar::LocationInputKind::Url { normalized_url, .. }) => normalized_url,
        _ => format!("https://{trimmed}"),
    }
}

/// Resets the settings belonging to `group` inside [`BrowserSettings`] back to defaults.
pub fn reset_browser_settings_group(settings: &mut BrowserSettings, group: SettingsGroupId) {
    let defaults = BrowserSettings::default();
    match group {
        SettingsGroupId::General => {
            settings.home_page = defaults.home_page;
            settings.new_tab_opens_home = defaults.new_tab_opens_home;
            settings.check_default_browser = defaults.check_default_browser;
            settings.migration_bookmarks_as_pinned_folders = defaults.migration_bookmarks_as_pinned_folders;
            settings.spellcheck_default = defaults.spellcheck_default;
            settings.spellcheck_languages = defaults.spellcheck_languages;
            settings.translations_enabled = defaults.translations_enabled;
            settings.translations_automatically_popup = defaults.translations_automatically_popup;
            settings.translations_prefer_higher_quality = defaults.translations_prefer_higher_quality;
            settings.preferred_languages = defaults.preferred_languages;
            settings.updates_auto_install = defaults.updates_auto_install;
            settings.updates_show_notification = defaults.updates_show_notification;
            settings.drm_enabled = defaults.drm_enabled;
        }
        SettingsGroupId::LookAndFeel => {
            settings.show_new_tab_on_tab_list = defaults.show_new_tab_on_tab_list;
            settings.new_tab_button_top = defaults.new_tab_button_top;
            settings.compact_toolbar_flash_popup = defaults.compact_toolbar_flash_popup;
            settings.compact_show_on_hover = defaults.compact_show_on_hover;
            settings.compact_animate_sidebar = defaults.compact_animate_sidebar;
            settings.compact_show_background_tab_toast = defaults.compact_show_background_tab_toast;
            settings.window_drag_from_content = defaults.window_drag_from_content;
            settings.limit_frame_rate_60 = defaults.limit_frame_rate_60;
            settings.fullscreen_autohide = defaults.fullscreen_autohide;
            settings.touchpad_swipe_navigation = defaults.touchpad_swipe_navigation;
            settings.touchpad_pinch_zoom = defaults.touchpad_pinch_zoom;
            settings.theme_scheme = defaults.theme_scheme;
            settings.glass_tinting_percent = defaults.glass_tinting_percent;
            settings.glass_blur_percent = defaults.glass_blur_percent;
            settings.glass_adaptive = defaults.glass_adaptive;
            settings.glass_reduce_transparency = defaults.glass_reduce_transparency;
            settings.glass_increase_contrast = defaults.glass_increase_contrast;
            settings.glass_reduce_motion = defaults.glass_reduce_motion;
            settings.media_controls_enabled = defaults.media_controls_enabled;
            settings.media_hardware_keys_enabled = defaults.media_hardware_keys_enabled;
            settings.pip_video_toggle_enabled = defaults.pip_video_toggle_enabled;
            settings.pip_enable_when_switching_tabs = defaults.pip_enable_when_switching_tabs;
            settings.pip_respect_disable_pip = defaults.pip_respect_disable_pip;
        }
        SettingsGroupId::TabManagement => {
            settings.sync_only_pinned_tabs = defaults.sync_only_pinned_tabs;
            settings.hide_default_container_indicator = defaults.hide_default_container_indicator;
            settings.force_container_workspace = defaults.force_container_workspace;
            settings.close_on_back_with_no_history = defaults.close_on_back_with_no_history;
            settings.close_window_with_last_tab = defaults.close_window_with_last_tab;
            settings.warn_on_close_tabs = defaults.warn_on_close_tabs;
            settings.warn_on_quit_shortcut = defaults.warn_on_quit_shortcut;
            settings.max_windows_undo = defaults.max_windows_undo;
            settings.ctrl_tab_switches_recent = defaults.ctrl_tab_switches_recent;
            settings.ctrl_tab_ignore_pending_tabs = defaults.ctrl_tab_ignore_pending_tabs;
            settings.ctrl_tab_cycle_by_attribute = defaults.ctrl_tab_cycle_by_attribute;
            settings.select_recently_used_on_close = defaults.select_recently_used_on_close;
            settings.restore_pinned_tabs_on_startup = defaults.restore_pinned_tabs_on_startup;
            settings.separate_essentials_per_container = defaults.separate_essentials_per_container;
            settings.pinned_tab_close_behavior = defaults.pinned_tab_close_behavior;
        }
        SettingsGroupId::Spaces => {
            settings.continue_where_left_off = defaults.continue_where_left_off;
        }
        SettingsGroupId::Glance => {
            settings.glance_enabled = defaults.glance_enabled;
            settings.glance_trigger = defaults.glance_trigger;
        }
        SettingsGroupId::Vim => {
            settings.vim_leader = defaults.vim_leader;
            settings.vim_timeoutlen = defaults.vim_timeoutlen;
        }
        SettingsGroupId::Agents => {
            settings.ai_enabled = defaults.ai_enabled;
            settings.agent_steal_focus = defaults.agent_steal_focus;
            settings.agent_loop_enabled = defaults.agent_loop_enabled;
            settings.agent_captcha_enabled = defaults.agent_captcha_enabled;
            settings.agent_captcha_labels = defaults.agent_captcha_labels;
            settings.agent_captcha_agent = defaults.agent_captcha_agent;
            settings.agent_captcha_model = defaults.agent_captcha_model;
            settings.dictation_hold_key = defaults.dictation_hold_key;
            settings.dictation_debug = defaults.dictation_debug;
            settings.dictation_preload = defaults.dictation_preload;
        }
        SettingsGroupId::Downloads => {
            settings.downloads_resume_on_start = defaults.downloads_resume_on_start;
            settings.downloads_preserve_server_mtime = defaults.downloads_preserve_server_mtime;
            settings.downloads_default_connections = defaults.downloads_default_connections;
        }
        SettingsGroupId::Passwords => {
            settings.passwords_remember = defaults.passwords_remember;
            settings.passwords_autofill = defaults.passwords_autofill;
            settings.passwords_generate = defaults.passwords_generate;
            settings.passwords_breach_alerts = defaults.passwords_breach_alerts;
            settings.autofill_addresses = defaults.autofill_addresses;
            settings.autofill_cards = defaults.autofill_cards;
            settings.form_history = defaults.form_history;
        }
        SettingsGroupId::Privacy => {
            settings.global_privacy_control = defaults.global_privacy_control;
            settings.delete_cookies_on_close = defaults.delete_cookies_on_close;
            settings.cookie_exceptions = defaults.cookie_exceptions;
            settings.history_mode = defaults.history_mode;
            settings.remember_browsing_history = defaults.remember_browsing_history;
            settings.clear_history_on_close = defaults.clear_history_on_close;
            settings.clear_data_time_span = defaults.clear_data_time_span;
            settings.clear_history_selection = defaults.clear_history_selection;
            settings.clear_site_data_selection = defaults.clear_site_data_selection;
            settings.clear_on_shutdown_selection = defaults.clear_on_shutdown_selection;
            settings.https_only_mode = defaults.https_only_mode;
            settings.https_only_exceptions = defaults.https_only_exceptions;
            settings.doh_mode = defaults.doh_mode;
            settings.doh_provider = defaults.doh_provider;
            settings.doh_custom_uri = defaults.doh_custom_uri;
            settings.doh_custom_type = defaults.doh_custom_type;
            settings.doh_dnssec = defaults.doh_dnssec;
            settings.doh_exceptions = defaults.doh_exceptions;
            settings.block_popups = defaults.block_popups;
        }
        SettingsGroupId::Permissions => {
            settings.notifications_hold_in_fullscreen = defaults.notifications_hold_in_fullscreen;
            settings.notifications_do_not_disturb = defaults.notifications_do_not_disturb;
            settings.notifications_require_user_interaction = defaults.notifications_require_user_interaction;
        }
        SettingsGroupId::Search => {
            settings.search_suggestions_enabled = defaults.search_suggestions_enabled;
            settings.search_suggestions_in_private = defaults.search_suggestions_in_private;
        }
        SettingsGroupId::WebChat => {
            settings.webchat_new_chat_per_page = defaults.webchat_new_chat_per_page;
            settings.webchat_ask_menu = defaults.webchat_ask_menu;
            settings.webchat_recent_languages = defaults.webchat_recent_languages;
            settings.webchat_custom_prompts_json = defaults.webchat_custom_prompts_json;
            settings.webchat_accounts = defaults.webchat_accounts;
            settings.webchat_active_account_id = defaults.webchat_active_account_id;
            settings.webchat_same_as_browser = defaults.webchat_same_as_browser;
        }
        // Shortcuts have their own "Restore defaults" (`shortcuts.restore_all`).
        SettingsGroupId::Extensions | SettingsGroupId::Shortcuts | SettingsGroupId::Sync => {}
    }
}

/// Persisted snapshot of vim & browser settings stored in `<profile>/vim.conf` (`CFG-01`, `CFG-02`, `CFG-05`, `AGK-03`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VimConfigRecord {
    pub vim_enabled: Option<bool>,
    pub statusline_enabled: bool,
    pub statusline_show: StatuslineShow,
    pub mascot: Mascot,
    pub window_colour: VimWindowColour,
    pub vim_leader: String,
    pub vim_timeoutlen: u64,
    pub dictation_hold_key: String,
    pub shield_enabled: Option<bool>,
    pub downloads_resume_on_start: bool,
    pub downloads_default_connections: u32,
    pub downloads_preserve_server_mtime: bool,
    pub global_download_speed_limit: Option<u64>,
}

impl Default for VimConfigRecord {
    fn default() -> Self {
        let s = BrowserSettings::default();
        Self {
            vim_enabled: None,
            statusline_enabled: true,
            statusline_show: StatuslineShow::Shrink,
            mascot: Mascot::default(),
            window_colour: VimWindowColour::default(),
            vim_leader: s.vim_leader,
            vim_timeoutlen: s.vim_timeoutlen,
            dictation_hold_key: s.dictation_hold_key,
            shield_enabled: None,
            downloads_resume_on_start: s.downloads_resume_on_start,
            downloads_default_connections: s.downloads_default_connections,
            downloads_preserve_server_mtime: s.downloads_preserve_server_mtime,
            global_download_speed_limit: s.global_download_speed_limit,
        }
    }
}

/// Returns the active Zendia profile directory (delegating to [`crate::profiles::active_profile_dir`]).
pub fn zendia_profile_dir() -> Option<std::path::PathBuf> {
    crate::profiles::active_profile_dir()
}

/// Returns the path to `<profile>/vim.conf`.
pub fn vim_config_profile_path() -> Option<std::path::PathBuf> {
    zendia_profile_dir().map(|dir| dir.join("vim.conf"))
}

/// Returns candidate paths for the user's `zendia.json` (`<profile>/zendia/zendia.json` first, matching the fork,
/// then `<profile>/zendia.json`, `CFG-04`).
pub fn user_keymap_profile_paths() -> Vec<std::path::PathBuf> {
    let Some(dir) = zendia_profile_dir() else {
        return Vec::new();
    };
    vec![dir.join("zendia").join("zendia.json"), dir.join("zendia.json")]
}

/// Reads the first existing user `zendia.json` file from [`user_keymap_profile_paths`].
pub fn load_user_keymap_json() -> Option<(std::path::PathBuf, String)> {
    for path in user_keymap_profile_paths() {
        if let Ok(contents) = std::fs::read_to_string(&path) {
            return Some((path, contents));
        }
    }
    None
}

/// Loads [`VimConfigRecord`] from `path`.
pub fn load_vim_config_from(path: &std::path::Path) -> Option<VimConfigRecord> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut rec = VimConfigRecord::default();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        match key {
            "vim_enabled" => rec.vim_enabled = parse_bool(val),
            "statusline_enabled" => {
                if let Some(b) = parse_bool(val) {
                    rec.statusline_enabled = b;
                }
            }
            "statusline_show" => {
                if let Some(show) = StatuslineShow::parse(val) {
                    rec.statusline_show = show;
                }
            }
            "mascot" => {
                if let Some(mascot) = Mascot::parse(val) {
                    rec.mascot = mascot;
                }
            }
            "window_colour" => {
                if let Some(colour) = VimWindowColour::parse(val) {
                    rec.window_colour = colour;
                }
            }
            "vim_leader" => {
                if !val.is_empty() && !val.to_ascii_lowercase().contains("<leader>") {
                    let normalized = if val == " " { "<Space>" } else { val };
                    if zendia_keymap::KeySequence::parse(normalized).is_ok() {
                        rec.vim_leader = normalized.to_string();
                    }
                }
            }
            "vim_timeoutlen" => {
                if let Ok(ms) = val.parse::<u64>() {
                    rec.vim_timeoutlen = ms.clamp(10, 10_000);
                }
            }
            "dictation_hold_key" => {
                if val.parse::<zendia_keymap::KeyStroke>().is_ok() {
                    rec.dictation_hold_key = val.to_string();
                }
            }
            "shield_enabled" => rec.shield_enabled = parse_bool(val),
            "downloads_resume_on_start" => {
                if let Some(b) = parse_bool(val) {
                    rec.downloads_resume_on_start = b;
                }
            }
            "downloads_default_connections" => {
                if let Ok(n) = val.parse::<u32>() {
                    rec.downloads_default_connections = n.clamp(1, 128);
                }
            }
            "downloads_preserve_server_mtime" => {
                if let Some(b) = parse_bool(val) {
                    rec.downloads_preserve_server_mtime = b;
                }
            }
            "global_download_speed_limit" => {
                if let Ok(bps) = val.parse::<u64>() {
                    rec.global_download_speed_limit = (bps > 0).then_some(bps);
                }
            }
            _ => {}
        }
    }
    Some(rec)
}

/// Saves [`VimConfigRecord`] to `path`.
pub fn save_vim_config_to(path: &std::path::Path, rec: &VimConfigRecord) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut out = String::new();
    if let Some(enabled) = rec.vim_enabled {
        out.push_str(&format!("vim_enabled={enabled}\n"));
    }
    out.push_str(&format!("statusline_enabled={}\n", rec.statusline_enabled));
    out.push_str(&format!("statusline_show={}\n", rec.statusline_show.as_str()));
    out.push_str(&format!("mascot={}\n", rec.mascot.as_str()));
    out.push_str(&format!("window_colour={}\n", rec.window_colour.as_str()));
    out.push_str(&format!("vim_leader={}\n", rec.vim_leader));
    out.push_str(&format!("vim_timeoutlen={}\n", rec.vim_timeoutlen));
    out.push_str(&format!("dictation_hold_key={}\n", rec.dictation_hold_key));
    if let Some(shield) = rec.shield_enabled {
        out.push_str(&format!("shield_enabled={shield}\n"));
    }
    out.push_str(&format!(
        "downloads_resume_on_start={}\n",
        rec.downloads_resume_on_start
    ));
    out.push_str(&format!(
        "downloads_default_connections={}\n",
        rec.downloads_default_connections
    ));
    out.push_str(&format!(
        "downloads_preserve_server_mtime={}\n",
        rec.downloads_preserve_server_mtime
    ));
    if let Some(limit) = rec.global_download_speed_limit {
        out.push_str(&format!("global_download_speed_limit={limit}\n"));
    }
    std::fs::write(path, out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stub::sample_model;

    #[test]
    fn vim_config_keeps_the_mascot_and_the_window_colour() {
        let path = std::env::temp_dir().join(format!("zendia-vim-conf-{}.conf", std::process::id()));
        let record = VimConfigRecord {
            mascot: Mascot::Drop,
            window_colour: VimWindowColour::Space,
            ..VimConfigRecord::default()
        };
        save_vim_config_to(&path, &record).unwrap();
        assert_eq!(load_vim_config_from(&path), Some(record));

        // A profile from before there was a choice, or with a name this version doesn't know, shows the default.
        for text in ["statusline_enabled=true\n", "mascot=flower\n"] {
            std::fs::write(&path, text).unwrap();
            let loaded = load_vim_config_from(&path).unwrap();
            assert_eq!(
                (loaded.mascot, loaded.window_colour),
                (Mascot::Pip, VimWindowColour::Mode)
            );
        }
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn group_ids_round_trip_and_cover_all_groups() {
        for group in SettingsGroupId::ALL {
            assert_eq!(SettingsGroupId::parse(group.as_str()), Some(*group));
            assert!(!group.label().is_empty());
            assert!(!group.icon().is_empty());
        }
        assert_eq!(SettingsGroupId::parse("unknown"), None);
    }

    #[test]
    fn search_matches_titles_descriptions_and_handles_empty() {
        let all = search_settings("");
        assert_eq!(all.len(), settings_catalog().len());

        let glance = search_settings("glance");
        assert!(glance.iter().any(|e| e.key == "glance.enabled"));
        assert!(glance.iter().any(|e| e.key == "glance.trigger"));

        let pinned = search_settings("ctrl+w pinned");
        assert!(pinned.iter().any(|e| e.key == "pinned.close_shortcut_behavior"));

        let vim = search_settings("mascot");
        assert!(vim.iter().any(|e| e.key == "vim.statusline_show"));

        let none = search_settings("zzzz-no-such-setting");
        assert!(none.is_empty());
    }

    #[test]
    fn command_bindings_reuse_existing_commands() {
        assert_eq!(
            command_for_setting_change("layout.toolbar_layout", "multiple"),
            Some(Command::LayoutSetToolbarLayout {
                layout: ToolbarLayout::Multiple,
            })
        );
        assert_eq!(
            command_for_setting_change("layout.sidebar_side", "right"),
            Some(Command::SidebarSetSide {
                side: SidebarSide::Right,
            })
        );
        assert_eq!(
            command_for_setting_change("vim.enabled", "true"),
            Some(Command::VimSetEnabled { enabled: true })
        );
        assert_eq!(
            command_for_setting_change("theme.scheme", "light"),
            Some(Command::ThemeSet {
                scheme: Some(ThemeScheme::Light),
                overrides: None,
            })
        );
        assert_eq!(
            command_for_setting_change("theme.websites", "dark"),
            Some(Command::ThemeSetWebsites {
                scheme: ThemeScheme::Dark,
            })
        );
        assert_eq!(command_for_setting_change("theme.websites", "blue"), None);
        assert_eq!(
            command_for_setting_change("spaces.create", ""),
            Some(Command::SpaceCreateFormOpen)
        );
    }

    #[test]
    fn apply_browser_setting_validates_and_updates_values() {
        let mut settings = BrowserSettings::default();
        apply_browser_setting(&mut settings, "glance.enabled", "false").unwrap();
        apply_browser_setting(&mut settings, "glance.trigger", "ctrl").unwrap();
        apply_browser_setting(&mut settings, "pinned.close_shortcut_behavior", "unload-switch").unwrap();
        assert!(!settings.glance_enabled);
        assert_eq!(settings.glance_trigger, GlanceTrigger::Ctrl);
        assert_eq!(settings.pinned_tab_close_behavior, PinnedTabCloseBehavior::UnloadSwitch);

        assert!(apply_browser_setting(&mut settings, "glance.trigger", "invalid").is_err());
        assert!(apply_browser_setting(&mut settings, "nope", "true").is_err());

        reset_browser_settings_group(&mut settings, SettingsGroupId::Glance);
        assert!(settings.glance_enabled);
        assert_eq!(settings.glance_trigger, GlanceTrigger::Alt);
    }

    #[test]
    fn catalog_value_readers_match_model_state() {
        let model = sample_model(true);
        assert_eq!(
            setting_choice_value(&model, "layout.toolbar_layout").as_deref(),
            Some("single")
        );
        assert_eq!(setting_bool_value(&model, "vim.enabled"), Some(false));
        assert_eq!(setting_bool_value(&model, "glance.enabled"), Some(true));
        assert_eq!(setting_choice_value(&model, "glance.trigger").as_deref(), Some("alt"));
        assert_eq!(setting_choice_value(&model, "glass.tinting").as_deref(), Some("25"));
        assert_eq!(setting_choice_value(&model, "glass.blur").as_deref(), Some("100"));
        assert_eq!(setting_bool_value(&model, "glass.adaptive"), Some(true));
    }

    #[test]
    fn glass_settings_parse_and_reset() {
        let mut settings = BrowserSettings::default();
        assert_eq!(settings.glass_tinting_percent, 25);
        assert_eq!(settings.glass_blur_percent, 100);
        assert!((settings.glass_blur_scale() - 1.0).abs() < 1e-6);

        apply_browser_setting(&mut settings, "glass.tinting", "1").unwrap();
        assert_eq!(settings.glass_tinting_percent, 1);
        apply_browser_setting(&mut settings, "glass.tinting", "0.65").unwrap();
        assert_eq!(settings.glass_tinting_percent, 65);
        apply_browser_setting(&mut settings, "glass.tinting", "100%").unwrap();
        assert_eq!(settings.glass_tinting_percent, 100);

        apply_browser_setting(&mut settings, "glass.blur", "0").unwrap();
        assert_eq!(settings.glass_blur_percent, 0);
        assert_eq!(settings.glass_blur_scale(), 0.0);
        apply_browser_setting(&mut settings, "glass.blur", "1.5").unwrap();
        assert_eq!(settings.glass_blur_percent, 150);
        apply_browser_setting(&mut settings, "glass.blur", "200%").unwrap();
        assert_eq!(settings.glass_blur_percent, 200);

        apply_browser_setting(&mut settings, "glass.adaptive", "false").unwrap();
        apply_browser_setting(&mut settings, "glass.reduce_transparency", "true").unwrap();
        apply_browser_setting(&mut settings, "glass.increase_contrast", "true").unwrap();
        apply_browser_setting(&mut settings, "glass.reduce_motion", "true").unwrap();

        reset_browser_settings_group(&mut settings, SettingsGroupId::LookAndFeel);
        assert_eq!(settings.glass_tinting_percent, 25);
        assert_eq!(settings.glass_blur_percent, 100);
        assert!(settings.glass_adaptive);
        assert!(!settings.glass_reduce_transparency);
        assert!(!settings.glass_increase_contrast);
        assert!(!settings.glass_reduce_motion);
    }
}
