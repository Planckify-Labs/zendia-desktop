/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Developer tools state, Task Manager snapshot grouping and formatting, tab performance statistics,
//! compositor layer inspection, and debug switches/dumps.
//!
//! All data models and non-UI logic live here so both the Freya UI and headless/agent callers share them.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// Default port Ladybird's DevTools server listens on when enabled.
pub const DEFAULT_DEVTOOLS_PORT: u16 = 6000;

/// Default height/width (in logical px) of the native docked DevTools pane.
pub const DEFAULT_DEVTOOLS_DOCK_SIZE: u32 = 320;
pub const MIN_DEVTOOLS_DOCK_SIZE: u32 = 180;
pub const MAX_DEVTOOLS_DOCK_SIZE: u32 = 900;

/// Side of the browser viewport where the native DevTools pane is docked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum DevToolsDockSide {
    #[default]
    Bottom,
    Right,
    Left,
}

impl DevToolsDockSide {
    pub const ALL: &'static [Self] = &[Self::Bottom, Self::Right, Self::Left];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bottom => "bottom",
            Self::Right => "right",
            Self::Left => "left",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Bottom => "Dock to Bottom",
            Self::Right => "Dock to Right",
            Self::Left => "Dock to Left",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "bottom" | "down" => Some(Self::Bottom),
            "right" | "side" => Some(Self::Right),
            "left" => Some(Self::Left),
            _ => None,
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Bottom => Self::Right,
            Self::Right => Self::Left,
            Self::Left => Self::Bottom,
        }
    }

    pub fn is_side_dock(self) -> bool {
        matches!(self, Self::Right | Self::Left)
    }
}

/// Active tab inside the native docked DevTools pane.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum DevToolsPanelTab {
    #[default]
    Inspector,
    Console,
    Debugger,
    Network,
    StyleEditor,
    Storage,
    Accessibility,
}

impl DevToolsPanelTab {
    pub const ALL: &'static [Self] = &[
        Self::Inspector,
        Self::Console,
        Self::Debugger,
        Self::Network,
        Self::StyleEditor,
        Self::Storage,
        Self::Accessibility,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inspector => "inspector",
            Self::Console => "console",
            Self::Debugger => "debugger",
            Self::Network => "network",
            Self::StyleEditor => "style-editor",
            Self::Storage => "storage",
            Self::Accessibility => "accessibility",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Inspector => "Inspector",
            Self::Console => "Console",
            Self::Debugger => "Debugger",
            Self::Network => "Network",
            Self::StyleEditor => "Style Editor",
            Self::Storage => "Storage",
            Self::Accessibility => "Accessibility",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Inspector => "Inspector",
            Self::Console => "Console",
            Self::Debugger => "Debugger",
            Self::Network => "Network",
            Self::StyleEditor => "Styles",
            Self::Storage => "Storage",
            Self::Accessibility => "A11y",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "inspector" | "elements" | "dom" => Some(Self::Inspector),
            "console" | "repl" => Some(Self::Console),
            "debugger" | "sources" | "js" => Some(Self::Debugger),
            "network" | "net" => Some(Self::Network),
            "style-editor" | "style_editor" | "styles" | "stylesheets" => Some(Self::StyleEditor),
            "storage" | "application" | "cookies" => Some(Self::Storage),
            "accessibility" | "a11y" => Some(Self::Accessibility),
            _ => None,
        }
    }
}

/// Injectable callback used to launch the external Firefox DevTools client (`(port, active_view_id)`).
pub type DevToolsClientLauncher = Arc<dyn Fn(u16, Option<u64>) -> Result<(), String> + Send + Sync>;

/// Builds the Firefox command-line arguments matching upstream `Libraries/LibDevTools/FirefoxClient.cpp`.
pub fn build_firefox_client_args(port: u16, tab_id: u64, profile_dir: &str) -> Vec<String> {
    vec![
        "-no-remote".to_string(),
        "-profile".to_string(),
        profile_dir.to_string(),
        "--width".to_string(),
        "1280".to_string(),
        "--height".to_string(),
        "850".to_string(),
        format!("about:devtools-toolbox?type=tab&id={tab_id}&host=localhost&port={port}"),
    ]
}

/// Navigator compatibility mode (`Web::NavigatorCompatibilityMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum NavigatorCompatMode {
    #[default]
    Chrome,
    Gecko,
    WebKit,
}

impl NavigatorCompatMode {
    pub const ALL: &'static [Self] = &[Self::Chrome, Self::Gecko, Self::WebKit];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Chrome => "chrome",
            Self::Gecko => "gecko",
            Self::WebKit => "webkit",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Chrome => "Chrome",
            Self::Gecko => "Gecko",
            Self::WebKit => "WebKit",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "chrome" => Some(Self::Chrome),
            "gecko" | "firefox" => Some(Self::Gecko),
            "webkit" | "safari" => Some(Self::WebKit),
            _ => None,
        }
    }
}

/// Preferred CSS contrast override (`Web::CSS::PreferredContrast`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PreferredContrast {
    #[default]
    Auto,
    Less,
    More,
    NoPreference,
}

impl PreferredContrast {
    pub const ALL: &'static [Self] = &[Self::Auto, Self::Less, Self::More, Self::NoPreference];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Less => "less",
            Self::More => "more",
            Self::NoPreference => "no-preference",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Less => "Less",
            Self::More => "More",
            Self::NoPreference => "No Preference",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "less" => Some(Self::Less),
            "more" => Some(Self::More),
            "no-preference" | "no_preference" | "none" => Some(Self::NoPreference),
            _ => None,
        }
    }
}

/// Preferred CSS motion override (`Web::CSS::PreferredMotion`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PreferredMotion {
    #[default]
    Auto,
    Reduce,
    NoPreference,
}

impl PreferredMotion {
    pub const ALL: &'static [Self] = &[Self::Auto, Self::Reduce, Self::NoPreference];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Reduce => "reduce",
            Self::NoPreference => "no-preference",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Reduce => "Reduce",
            Self::NoPreference => "No Preference",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "reduce" | "reduced" => Some(Self::Reduce),
            "no-preference" | "no_preference" | "none" => Some(Self::NoPreference),
            _ => None,
        }
    }
}

/// Preset spoofable user-agent strings matching upstream `Libraries/LibWebView/UserAgent.cpp`.
pub const USER_AGENT_PRESETS: &[(&str, &str)] = &[
    ("Disabled", ""),
    (
        "Chrome Linux Desktop",
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/153.0.0.0 Safari/537.36",
    ),
    (
        "Chrome macOS Desktop",
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/153.0.0.0 Safari/537.36",
    ),
    (
        "Firefox Linux Desktop",
        "Mozilla/5.0 (X11; Linux x86_64; rv:156.0) Gecko/20100101 Firefox/156.0",
    ),
    (
        "Firefox macOS Desktop",
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:156.0) Gecko/20100101 Firefox/156.0",
    ),
    (
        "Safari macOS Desktop",
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/27.2 Safari/605.1.15",
    ),
    (
        "Chrome Android Mobile",
        "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/153.0.0.0 Mobile Safari/537.36",
    ),
    (
        "Firefox Android Mobile",
        "Mozilla/5.0 (Android 13; Mobile; rv:156.0) Gecko/156.0 Firefox/156.0",
    ),
    (
        "Safari iOS Mobile",
        "Mozilla/5.0 (iPhone; CPU iPhone OS 27_2 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/27.2 Mobile/15E148 Safari/604.1",
    ),
];

/// Resolves a user-agent preset name (or literal user-agent string) against `default_ua`.
pub fn resolve_user_agent_preset(preset_or_ua: &str, default_ua: &str) -> String {
    let trimmed = preset_or_ua.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("disabled") || trimmed.eq_ignore_ascii_case("default") {
        return default_ua.to_string();
    }
    for &(name, value) in USER_AGENT_PRESETS {
        if trimmed.eq_ignore_ascii_case(name) {
            return if value.is_empty() {
                default_ua.to_string()
            } else {
                value.to_string()
            };
        }
    }
    trimmed.to_string()
}

/// Returns the matching preset label for `user_agent` (or `"Disabled"` when matching `default_ua`).
pub fn active_user_agent_preset_name<'a>(user_agent: &'a str, default_ua: &str) -> &'a str {
    if user_agent.is_empty() || user_agent == default_ua {
        return "Disabled";
    }
    for &(name, value) in USER_AGENT_PRESETS {
        if !value.is_empty() && value == user_agent {
            return name;
        }
    }
    "Custom"
}

/// Diagnostic dump targets available from the Developer submenu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DebugDumpKind {
    SessionHistoryTree,
    DomTree,
    LayoutTree,
    StackingContextTree,
    SiteIsolationProcessTree,
    DisplayList,
    StyleSheets,
    AllResolvedStyles,
    CssErrors,
    Cookies,
    LocalStorage,
    SessionStorage,
    GcGraph,
    PageDumps,
}

impl DebugDumpKind {
    pub const ALL: &'static [Self] = &[
        Self::SessionHistoryTree,
        Self::DomTree,
        Self::LayoutTree,
        Self::StackingContextTree,
        Self::SiteIsolationProcessTree,
        Self::DisplayList,
        Self::StyleSheets,
        Self::AllResolvedStyles,
        Self::CssErrors,
        Self::Cookies,
        Self::LocalStorage,
        Self::SessionStorage,
        Self::GcGraph,
        Self::PageDumps,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::SessionHistoryTree => "session-history",
            Self::DomTree => "dom-tree",
            Self::LayoutTree => "layout-tree",
            Self::StackingContextTree => "stacking-context-tree",
            Self::SiteIsolationProcessTree => "site-isolation-process-tree",
            Self::DisplayList => "display-list",
            Self::StyleSheets => "style-sheets",
            Self::AllResolvedStyles => "all-resolved-styles",
            Self::CssErrors => "css-errors",
            Self::Cookies => "cookies",
            Self::LocalStorage => "local-storage",
            Self::SessionStorage => "session-storage",
            Self::GcGraph => "gc-graph",
            Self::PageDumps => "page-dumps",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::SessionHistoryTree => "Session History Tree",
            Self::DomTree => "DOM Tree",
            Self::LayoutTree => "Layout Tree",
            Self::StackingContextTree => "Stacking Context Tree",
            Self::SiteIsolationProcessTree => "Site Isolation Process Tree",
            Self::DisplayList => "Display List",
            Self::StyleSheets => "Style Sheets",
            Self::AllResolvedStyles => "All Resolved Styles",
            Self::CssErrors => "CSS Errors",
            Self::Cookies => "Cookies",
            Self::LocalStorage => "Local Storage",
            Self::SessionStorage => "Session Storage",
            Self::GcGraph => "GC Graph",
            Self::PageDumps => "Page Layout & Paint Dumps",
        }
    }

    /// Upstream `view_debug_request` command name when this dump goes through `view_debug_request`.
    pub fn debug_request_name(self) -> Option<&'static str> {
        match self {
            Self::SessionHistoryTree => Some("dump-session-history"),
            Self::DomTree => Some("dump-dom-tree"),
            Self::LayoutTree => Some("dump-layout-tree"),
            Self::StackingContextTree => Some("dump-stacking-context-tree"),
            Self::SiteIsolationProcessTree => Some("dump-site-isolation-process-tree"),
            Self::DisplayList => Some("dump-display-list"),
            Self::StyleSheets => Some("dump-style-sheets"),
            Self::AllResolvedStyles => Some("dump-all-resolved-styles"),
            Self::CssErrors => Some("dump-all-css-errors"),
            Self::LocalStorage => Some("dump-local-storage"),
            Self::SessionStorage => Some("dump-session-storage"),
            Self::Cookies | Self::GcGraph | Self::PageDumps => None,
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().replace('_', "-").as_str() {
            "session-history" | "dump-session-history" | "session-history-tree" => Some(Self::SessionHistoryTree),
            "dom-tree" | "dump-dom-tree" | "dom" => Some(Self::DomTree),
            "layout-tree" | "dump-layout-tree" | "layout" => Some(Self::LayoutTree),
            "stacking-context-tree" | "dump-stacking-context-tree" | "stacking-context" => {
                Some(Self::StackingContextTree)
            }
            "site-isolation-process-tree" | "dump-site-isolation-process-tree" | "site-isolation" => {
                Some(Self::SiteIsolationProcessTree)
            }
            "display-list" | "dump-display-list" => Some(Self::DisplayList),
            "style-sheets" | "dump-style-sheets" | "stylesheets" => Some(Self::StyleSheets),
            "all-resolved-styles" | "dump-all-resolved-styles" | "resolved-styles" => Some(Self::AllResolvedStyles),
            "css-errors" | "dump-all-css-errors" => Some(Self::CssErrors),
            "cookies" | "dump-cookies" => Some(Self::Cookies),
            "local-storage" | "dump-local-storage" => Some(Self::LocalStorage),
            "session-storage" | "dump-session-storage" => Some(Self::SessionStorage),
            "gc-graph" | "dump-gc-graph" => Some(Self::GcGraph),
            "page-dumps" | "request-page-dumps" => Some(Self::PageDumps),
            _ => None,
        }
    }
}

/// Core-owned state of DevTools, debug overlays, and engine page-behaviour overrides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevToolsState {
    pub enabled: bool,
    pub port: Option<u16>,
    pub dock_open: bool,
    pub dock_side: DevToolsDockSide,
    pub dock_size: u32,
    pub active_panel: DevToolsPanelTab,
    pub split_console: bool,
    pub show_external_banner: bool,
    pub pending_inspect_tab: Option<crate::model::TabId>,
    pub client_launch_count: u64,
    pub shows_line_box_borders: bool,
    pub shows_caret_hit_test_debug_overlay: bool,
    pub shows_compositor_layers: bool,
    pub shows_tab_performance_monitor: bool,
    pub user_agent: String,
    pub default_user_agent: String,
    pub navigator_compatibility_mode: NavigatorCompatMode,
    pub scripting_enabled: bool,
    pub blocks_pop_ups: bool,
    pub preferred_contrast: PreferredContrast,
    pub preferred_motion: PreferredMotion,
}

impl Default for DevToolsState {
    fn default() -> Self {
        Self {
            enabled: false,
            port: None,
            dock_open: false,
            dock_side: DevToolsDockSide::Bottom,
            dock_size: DEFAULT_DEVTOOLS_DOCK_SIZE,
            active_panel: DevToolsPanelTab::Inspector,
            split_console: false,
            show_external_banner: false,
            pending_inspect_tab: None,
            client_launch_count: 0,
            shows_line_box_borders: false,
            shows_caret_hit_test_debug_overlay: false,
            shows_compositor_layers: false,
            shows_tab_performance_monitor: false,
            user_agent: String::new(),
            default_user_agent: String::new(),
            navigator_compatibility_mode: NavigatorCompatMode::Chrome,
            scripting_enabled: true,
            blocks_pop_ups: true,
            preferred_contrast: PreferredContrast::Auto,
            preferred_motion: PreferredMotion::Auto,
        }
    }
}

/// Process kind reported by the Hub's `process_snapshots` (`WebView::ProcessType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ProcessType {
    Browser,
    UI,
    Hub,
    Compositor,
    WebContent,
    RequestServer,
    ImageDecoder,
    MediaServer,
    AudioServer,
    CameraServer,
    VideoDecoderServer,
    WebRTCClient,
}

impl ProcessType {
    pub fn label(self) -> &'static str {
        match self {
            Self::Browser => "Browser",
            Self::UI => "UI",
            Self::Hub => "Hub",
            Self::Compositor => "Compositor",
            Self::WebContent => "WebContent",
            Self::RequestServer => "RequestServer",
            Self::ImageDecoder => "ImageDecoder",
            Self::MediaServer => "MediaServer",
            Self::AudioServer => "AudioServer",
            Self::CameraServer => "CameraServer",
            Self::VideoDecoderServer => "VideoDecoderServer",
            Self::WebRTCClient => "WebRTCClient",
        }
    }

    /// Browser/UI/Hub processes cannot be terminated from the Task Manager (matches `ProcessManagerWindow.cpp`).
    pub fn can_terminate(self) -> bool {
        !matches!(self, Self::Browser | Self::UI | Self::Hub)
    }

    pub fn is_site_group_eligible(self) -> bool {
        matches!(self, Self::WebContent | Self::RequestServer | Self::ImageDecoder)
    }
}

/// Kind of page hosted inside a process (`WebView::ProcessPageKind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProcessPageKind {
    TopLevel,
    Frame,
}

/// Page identity attached to a process or tab snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessPageSnapshot {
    pub view_id: u64,
    pub url: String,
    pub kind: ProcessPageKind,
}

/// Reasons a tab cannot be discarded (`WebView::DiscardBlockers`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct DiscardBlockers(pub u32);

impl DiscardBlockers {
    pub const NONE: u32 = 0;
    pub const NOT_A_TAB: u32 = 1 << 0;
    pub const NOT_RESTORABLE: u32 = 1 << 1;
    pub const VISIBLE: u32 = 1 << 2;
    pub const PINNED: u32 = 1 << 3;
    pub const CURRENT_TAB_OF_WINDOW: u32 = 1 << 4;
    pub const LOADING: u32 = 1 << 5;
    pub const CRASHED: u32 = 1 << 6;
    pub const PLAYING_AUDIO: u32 = 1 << 7;
    pub const RECENTLY_PLAYED_AUDIO: u32 = 1 << 8;
    pub const CAPTURING_AUDIO: u32 = 1 << 9;
    pub const USING_LOCATION: u32 = 1 << 10;
    pub const OWNS_A_VIEW: u32 = 1 << 11;
    pub const DEVTOOLS_CONNECTED: u32 = 1 << 12;
    pub const USER_EDITS: u32 = 1 << 13;
    pub const DOWNLOADING: u32 = 1 << 14;
    pub const AWAITING_PERMISSION_PROMPT: u32 = 1 << 15;
    pub const CHANGED_TITLE_WHILE_HIDDEN: u32 = 1 << 16;
    pub const CHANGED_FAVICON_WHILE_HIDDEN: u32 = 1 << 17;
    pub const MAY_SHOW_NOTIFICATIONS: u32 = 1 << 18;

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn reasons(self) -> Vec<&'static str> {
        let pairs: &[(u32, &str)] = &[
            (Self::NOT_A_TAB, "Not a tab"),
            (Self::NOT_RESTORABLE, "Page cannot be restored"),
            (Self::VISIBLE, "Tab is visible"),
            (Self::PINNED, "Tab is pinned"),
            (Self::CURRENT_TAB_OF_WINDOW, "Active tab of window"),
            (Self::LOADING, "Page is loading"),
            (Self::CRASHED, "Tab crashed"),
            (Self::PLAYING_AUDIO, "Playing audio"),
            (Self::RECENTLY_PLAYED_AUDIO, "Recently played audio"),
            (Self::CAPTURING_AUDIO, "Capturing audio"),
            (Self::USING_LOCATION, "Using location"),
            (Self::OWNS_A_VIEW, "Owns another view"),
            (Self::DEVTOOLS_CONNECTED, "DevTools connected"),
            (Self::USER_EDITS, "Unsaved user edits"),
            (Self::DOWNLOADING, "Downloading"),
            (Self::AWAITING_PERMISSION_PROMPT, "Awaiting permission prompt"),
            (Self::CHANGED_TITLE_WHILE_HIDDEN, "Updated title in background"),
            (Self::CHANGED_FAVICON_WHILE_HIDDEN, "Updated favicon in background"),
            (Self::MAY_SHOW_NOTIFICATIONS, "May show notifications"),
        ];
        pairs
            .iter()
            .filter_map(|&(bit, desc)| (self.0 & bit != 0).then_some(desc))
            .collect()
    }
}

/// One tab hosted by a process in a Task Manager snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessTabSnapshot {
    pub title: String,
    pub page: ProcessPageSnapshot,
    pub discard_blockers_under_memory_pressure: DiscardBlockers,
    pub discard_blockers_after_inactivity: Option<DiscardBlockers>,
    pub seconds_until_discarded_after_inactivity: Option<i64>,
}

/// One subframe hosted by a process in a Task Manager snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessFrameSnapshot {
    pub url: String,
    pub is_sandboxed: bool,
}

/// Snapshot of one browser/engine process (`WebView::ProcessSnapshot`).
#[derive(Clone, Debug, PartialEq)]
pub struct ProcessSnapshot {
    pub child_id: u64,
    pub pid: i32,
    pub process_type: ProcessType,
    pub is_private: bool,
    pub title: Option<String>,
    pub site_url: Option<String>,
    pub owner_child_id: Option<u64>,
    pub cpu_percent: f32,
    pub memory_usage_bytes: u64,
    pub page: Option<ProcessPageSnapshot>,
    pub tabs: Vec<ProcessTabSnapshot>,
    pub frames: Vec<ProcessFrameSnapshot>,
}

/// Unloadability summary shown in the Task Manager's "Can unload" column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum CanUnloadStatus {
    NotApplicable = 0,
    No = 1,
    Some = 2,
    Yes = 3,
}

impl CanUnloadStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Yes => "Yes",
            Self::Some => "Some",
            Self::No => "No",
            Self::NotApplicable => "",
        }
    }
}

/// Sortable columns of the Task Manager table.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TaskManagerSortColumn {
    Name,
    Cpu,
    #[default]
    Memory,
    Pid,
    CanUnload,
}

/// A flattened visual row in the Task Manager table.
#[derive(Clone, Debug, PartialEq)]
pub enum TaskManagerRow {
    SectionHeader {
        title: String,
        muted: bool,
    },
    SiteGroup {
        site_key: String,
        label: String,
        note: String,
        is_private: bool,
        expanded: bool,
        cpu_percent: f32,
        memory_usage_bytes: u64,
        can_unload: CanUnloadStatus,
        child_ids: Vec<u64>,
    },
    Process {
        child_id: u64,
        pid: i32,
        process_type: ProcessType,
        label: String,
        indent: u8,
        muted: bool,
        cpu_percent: f32,
        memory_usage_bytes: u64,
        can_unload: CanUnloadStatus,
        unload_tooltip: Option<String>,
        can_terminate: bool,
    },
    Tab {
        parent_child_id: u64,
        view_id: u64,
        title: String,
        url: String,
        indent: u8,
        can_unload: CanUnloadStatus,
        unload_tooltip: Option<String>,
    },
    Frame {
        parent_child_id: u64,
        label: String,
        is_sandboxed: bool,
        indent: u8,
    },
}

/// Grouped, filtered, and sorted Task Manager table model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TaskManagerTable {
    pub rows: Vec<TaskManagerRow>,
    pub total_cpu_percent: f32,
    pub total_memory_bytes: u64,
    pub site_count: usize,
    pub process_count: usize,
}

/// Computes the site label used to group site-isolated processes (matches upstream `task_manager_site_label`).
pub fn task_manager_site_label(url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(parsed) = url::Url::parse(trimmed) {
        if let Some(host) = parsed.host_str()
            && !host.is_empty()
        {
            return Some(host.to_string());
        }
        if parsed.scheme() == "file" {
            let basename = parsed.path().rsplit('/').find(|part| !part.is_empty());
            return Some(basename.unwrap_or("file:").to_string());
        }
        return Some(format!("{}:", parsed.scheme()));
    }
    Some(trimmed.to_string())
}

/// Formats a byte count using traditional binary units (`KiB`, `MiB`, `GiB`) as upstream's Task Manager does.
pub fn format_memory_binary(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.1} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

/// Formats an inactivity countdown in seconds matching upstream `ProcessManagerWindow.cpp`.
pub fn format_inactivity_countdown(seconds: i64) -> String {
    if seconds < 60 {
        "Unloads in less than a minute if it stays hidden".to_string()
    } else if seconds < 3600 {
        let mins = seconds / 60;
        format!("Unloads in {mins} min if it stays hidden")
    } else {
        let hours = seconds / 3600;
        let mins = (seconds % 3600) / 60;
        format!("Unloads in {hours} h {mins} min if it stays hidden")
    }
}

fn tab_unload_info(tab: &ProcessTabSnapshot) -> (CanUnloadStatus, Option<String>) {
    if tab.discard_blockers_under_memory_pressure.is_empty() {
        let tip = tab
            .seconds_until_discarded_after_inactivity
            .map(format_inactivity_countdown)
            .or_else(|| {
                tab.discard_blockers_after_inactivity
                    .filter(|b| !b.is_empty())
                    .map(|b| b.reasons().join("\n"))
            });
        (CanUnloadStatus::Yes, tip)
    } else {
        let reasons = tab.discard_blockers_under_memory_pressure.reasons();
        let tip = (!reasons.is_empty()).then(|| reasons.join("\n"));
        (CanUnloadStatus::No, tip)
    }
}

fn combine_unload_statuses(statuses: impl IntoIterator<Item = CanUnloadStatus>) -> CanUnloadStatus {
    let mut has_yes = false;
    let mut has_no = false;
    for s in statuses {
        match s {
            CanUnloadStatus::Yes => has_yes = true,
            CanUnloadStatus::No => has_no = true,
            CanUnloadStatus::Some => {
                has_yes = true;
                has_no = true;
            }
            CanUnloadStatus::NotApplicable => {}
        }
    }
    match (has_yes, has_no) {
        (true, true) => CanUnloadStatus::Some,
        (true, false) => CanUnloadStatus::Yes,
        (false, true) => CanUnloadStatus::No,
        (false, false) => CanUnloadStatus::NotApplicable,
    }
}

fn process_can_unload(proc: &ProcessSnapshot) -> (CanUnloadStatus, Option<String>) {
    if proc.tabs.is_empty() {
        return (CanUnloadStatus::NotApplicable, None);
    }
    let mut statuses = Vec::with_capacity(proc.tabs.len());
    let mut tooltips = Vec::new();
    for tab in &proc.tabs {
        let (st, tip) = tab_unload_info(tab);
        statuses.push(st);
        if let Some(t) = tip
            && !tooltips.contains(&t)
        {
            tooltips.push(t);
        }
    }
    (
        combine_unload_statuses(statuses),
        (!tooltips.is_empty()).then(|| tooltips.join("\n")),
    )
}

fn format_frame_label(url: &str) -> String {
    if let Ok(parsed) = url::Url::parse(url) {
        let host = parsed.host_str().unwrap_or("");
        let path = parsed.path();
        if !host.is_empty() {
            return if path == "/" || path.is_empty() {
                host.to_string()
            } else {
                format!("{host}{path}")
            };
        }
    }
    url.to_string()
}

fn matches_filter(query: &str, text: &str, pid: Option<i32>) -> bool {
    if query.is_empty() {
        return true;
    }
    if text.to_ascii_lowercase().contains(query) {
        return true;
    }
    if let Some(pid) = pid
        && pid.to_string().contains(query)
    {
        return true;
    }
    false
}

/// Builds the grouped, filtered, and sorted Task Manager table from raw process snapshots.
pub fn build_task_manager_table(
    snapshots: &[ProcessSnapshot],
    search_filter: &str,
    sort_col: TaskManagerSortColumn,
    sort_desc: bool,
    expanded_sites: &BTreeSet<String>,
) -> TaskManagerTable {
    let query = search_filter.trim().to_ascii_lowercase();
    let by_child_id: BTreeMap<u64, &ProcessSnapshot> = snapshots.iter().map(|s| (s.child_id, s)).collect();

    // Resolve owner chain to determine site grouping or spare status.
    fn resolve_root<'a>(
        snap: &'a ProcessSnapshot,
        by_child_id: &BTreeMap<u64, &'a ProcessSnapshot>,
    ) -> &'a ProcessSnapshot {
        let mut current = snap;
        let mut hops = 0;
        while let Some(owner_id) = current.owner_child_id {
            if hops >= 8 {
                break;
            }
            if let Some(&owner) = by_child_id.get(&owner_id) {
                current = owner;
                hops += 1;
            } else {
                break;
            }
        }
        current
    }

    let mut ungrouped: Vec<&ProcessSnapshot> = Vec::new();
    let mut spare: Vec<&ProcessSnapshot> = Vec::new();
    let mut site_groups: BTreeMap<String, (String, bool, Vec<&ProcessSnapshot>)> = BTreeMap::new();

    for snap in snapshots {
        let root = resolve_root(snap, &by_child_id);
        let is_spare = root.process_type == ProcessType::WebContent && root.title.as_deref() == Some("(spare)");
        if is_spare {
            spare.push(snap);
            continue;
        }
        if root.process_type.is_site_group_eligible()
            && let Some(site_url) = root.site_url.as_deref()
            && let Some(site_label) = task_manager_site_label(site_url)
        {
            let prefix = if root.is_private { "private" } else { "regular" };
            let key = format!("{prefix}:{site_label}");
            let display = if root.is_private {
                format!("{site_label} (Private)")
            } else {
                site_label
            };
            site_groups
                .entry(key)
                .or_insert_with(|| (display, root.is_private, Vec::new()))
                .2
                .push(snap);
            continue;
        }
        ungrouped.push(snap);
    }

    let sort_processes = |list: &mut Vec<&ProcessSnapshot>, pin_core: bool| {
        list.sort_by(|a, b| {
            if pin_core {
                let rank = |t: ProcessType| match t {
                    ProcessType::UI => 0,
                    ProcessType::Hub | ProcessType::Browser => 1,
                    _ => 2,
                };
                let r = rank(a.process_type).cmp(&rank(b.process_type));
                if r != std::cmp::Ordering::Equal {
                    return r;
                }
            }
            let ord = match sort_col {
                TaskManagerSortColumn::Name => a.process_type.label().cmp(b.process_type.label()),
                TaskManagerSortColumn::Cpu => a.cpu_percent.total_cmp(&b.cpu_percent),
                TaskManagerSortColumn::Memory => a.memory_usage_bytes.cmp(&b.memory_usage_bytes),
                TaskManagerSortColumn::Pid => a.pid.cmp(&b.pid),
                TaskManagerSortColumn::CanUnload => process_can_unload(a).0.cmp(&process_can_unload(b).0),
            };
            let ord = if sort_desc { ord.reverse() } else { ord };
            ord.then_with(|| a.pid.cmp(&b.pid))
        });
    };

    sort_processes(&mut ungrouped, true);
    sort_processes(&mut spare, false);

    let mut rows = Vec::new();
    let total_cpu_percent: f32 = snapshots.iter().map(|s| s.cpu_percent).sum();
    let total_memory_bytes: u64 = snapshots.iter().map(|s| s.memory_usage_bytes).sum();
    let site_count = site_groups.len();
    let process_count = snapshots.len();

    let push_process = |rows: &mut Vec<TaskManagerRow>, snap: &ProcessSnapshot, indent: u8, muted: bool| {
        let mut label = snap.process_type.label().to_string();
        if snap.process_type != ProcessType::WebContent
            && let Some(title) = snap.title.as_deref()
            && !title.is_empty()
        {
            label = format!("{label} — {title}");
        } else if muted && let Some(title) = snap.title.as_deref() {
            label = format!("{label} {title}");
        }
        if snap.is_private && indent == 0 {
            label.push_str(" (Private)");
        }
        let (can_unload, unload_tooltip) = process_can_unload(snap);
        rows.push(TaskManagerRow::Process {
            child_id: snap.child_id,
            pid: snap.pid,
            process_type: snap.process_type,
            label,
            indent,
            muted,
            cpu_percent: snap.cpu_percent,
            memory_usage_bytes: snap.memory_usage_bytes,
            can_unload,
            unload_tooltip,
            can_terminate: snap.process_type.can_terminate(),
        });
        for tab in &snap.tabs {
            let (t_unload, t_tip) = tab_unload_info(tab);
            let title = if tab.title.trim().is_empty() {
                "Untitled".to_string()
            } else {
                tab.title.clone()
            };
            rows.push(TaskManagerRow::Tab {
                parent_child_id: snap.child_id,
                view_id: tab.page.view_id,
                title,
                url: tab.page.url.clone(),
                indent: indent + 1,
                can_unload: t_unload,
                unload_tooltip: t_tip,
            });
        }
        for frame in &snap.frames {
            rows.push(TaskManagerRow::Frame {
                parent_child_id: snap.child_id,
                label: format_frame_label(&frame.url),
                is_sandboxed: frame.is_sandboxed,
                indent: indent + 1,
            });
        }
    };

    for snap in &ungrouped {
        let label = format!(
            "{} {}",
            snap.process_type.label(),
            snap.title.as_deref().unwrap_or_default()
        );
        if matches_filter(&query, &label, Some(snap.pid)) {
            push_process(&mut rows, snap, 0, false);
        }
    }

    // Sites section.
    let mut site_entries: Vec<_> = site_groups
        .into_iter()
        .map(|(key, (display, is_private, mut procs))| {
            sort_processes(&mut procs, false);
            let cpu: f32 = procs.iter().map(|p| p.cpu_percent).sum();
            let mem: u64 = procs.iter().map(|p| p.memory_usage_bytes).sum();
            let can_unload = combine_unload_statuses(procs.iter().map(|p| process_can_unload(p).0));
            let tab_count: usize = procs.iter().map(|p| p.tabs.len()).sum();
            let frame_count: usize = procs.iter().map(|p| p.frames.len()).sum();
            (
                key,
                display,
                is_private,
                procs,
                cpu,
                mem,
                can_unload,
                tab_count,
                frame_count,
            )
        })
        .collect();

    site_entries.sort_by(|a, b| {
        let ord = match sort_col {
            TaskManagerSortColumn::Name => a.1.cmp(&b.1),
            TaskManagerSortColumn::Cpu => a.4.total_cmp(&b.4),
            TaskManagerSortColumn::Memory => a.5.cmp(&b.5),
            TaskManagerSortColumn::Pid => {
                a.3.first()
                    .map(|p| p.pid)
                    .unwrap_or(0)
                    .cmp(&b.3.first().map(|p| p.pid).unwrap_or(0))
            }
            TaskManagerSortColumn::CanUnload => a.6.cmp(&b.6),
        };
        let ord = if sort_desc { ord.reverse() } else { ord };
        ord.then_with(|| a.1.cmp(&b.1))
    });

    let mut site_rows = Vec::new();
    for (key, display, is_private, procs, cpu, mem, can_unload, tab_count, frame_count) in site_entries {
        let site_matches = matches_filter(&query, &display, None);
        let child_matches = !query.is_empty()
            && procs.iter().any(|p| {
                matches_filter(&query, p.process_type.label(), Some(p.pid))
                    || p.tabs.iter().any(|t| matches_filter(&query, &t.title, None))
                    || p.frames.iter().any(|f| matches_filter(&query, &f.url, None))
            });
        if !query.is_empty() && !site_matches && !child_matches {
            continue;
        }
        let mut note_parts = Vec::new();
        if tab_count > 0 {
            note_parts.push(format!("{tab_count} {}", if tab_count == 1 { "tab" } else { "tabs" }));
        }
        if frame_count > 0 {
            note_parts.push(format!(
                "{frame_count} embedded {}",
                if frame_count == 1 { "frame" } else { "frames" }
            ));
        }
        let note = note_parts.join(" · ");
        let expanded = expanded_sites.contains(&key) || child_matches;
        let child_ids: Vec<u64> = procs
            .iter()
            .filter(|p| p.process_type.can_terminate())
            .map(|p| p.child_id)
            .collect();
        site_rows.push(TaskManagerRow::SiteGroup {
            site_key: key,
            label: display,
            note,
            is_private,
            expanded,
            cpu_percent: cpu,
            memory_usage_bytes: mem,
            can_unload,
            child_ids,
        });
        if expanded {
            for proc in procs {
                push_process(&mut site_rows, proc, 1, false);
            }
        }
    }
    if !site_rows.is_empty() {
        rows.push(TaskManagerRow::SectionHeader {
            title: "Sites".to_string(),
            muted: false,
        });
        rows.extend(site_rows);
    }

    // Spare section.
    let filtered_spare: Vec<&ProcessSnapshot> = spare
        .into_iter()
        .filter(|s| matches_filter(&query, "spare webcontent", Some(s.pid)))
        .collect();
    if !filtered_spare.is_empty() {
        rows.push(TaskManagerRow::SectionHeader {
            title: "Spare".to_string(),
            muted: true,
        });
        for snap in filtered_spare {
            push_process(&mut rows, snap, 0, true);
        }
    }

    TaskManagerTable {
        rows,
        total_cpu_percent,
        total_memory_bytes,
        site_count,
        process_count,
    }
}

/// Per-tab live performance telemetry (`WebView::TabPerformanceStats`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TabPerformanceStats {
    pub cpu_percent: Option<f64>,
    pub memory_bytes: Option<u64>,
    pub peak_memory_bytes: Option<u64>,
    pub download_bytes_per_second: u64,
    pub upload_bytes_per_second: u64,
    pub frames_per_second: Option<f64>,
    pub cpu_history: Vec<f64>,
    pub other_tabs_sharing_processes: u32,
}

impl TabPerformanceStats {
    /// Formats bytes using decimal (base-1000) units matching upstream `TabPerformanceStats.cpp`.
    pub fn format_bytes_decimal(bytes: u64) -> String {
        let b = bytes as f64;
        if b >= 1_000_000_000.0 {
            format!("{:.1} GB", b / 1_000_000_000.0)
        } else if b >= 1_000_000.0 {
            format!("{:.1} MB", b / 1_000_000.0)
        } else if b >= 1_000.0 {
            format!("{:.0} KB", b / 1_000.0)
        } else {
            format!("{bytes} B")
        }
    }

    pub fn format_rate(bytes_per_second: u64) -> String {
        format!("{}/s", Self::format_bytes_decimal(bytes_per_second))
    }

    pub fn format_cpu(&self) -> String {
        self.cpu_percent
            .map(|c| format!("{c:.1}%"))
            .unwrap_or_else(|| "—".to_string())
    }

    pub fn format_mem(&self) -> String {
        self.memory_bytes
            .map(Self::format_bytes_decimal)
            .unwrap_or_else(|| "—".to_string())
    }

    pub fn format_peak(&self) -> String {
        self.peak_memory_bytes
            .map(Self::format_bytes_decimal)
            .unwrap_or_else(|| "—".to_string())
    }

    pub fn format_fps(&self) -> String {
        self.frames_per_second
            .map(|fps| format!("{fps:.0}"))
            .unwrap_or_else(|| "—".to_string())
    }

    pub fn shared_process_tooltip(&self) -> Option<String> {
        if self.other_tabs_sharing_processes == 0 {
            return None;
        }
        let n = self.other_tabs_sharing_processes;
        Some(format!(
            "* CPU and memory are for processes this tab shares with {n} other {}.",
            if n == 1 { "tab" } else { "tabs" }
        ))
    }
}

/// Visual context node kind (`Compositing::VisualContextNodeKind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VisualContextNodeKind {
    Spatial,
    Effect,
}

impl VisualContextNodeKind {
    pub fn prefix(self) -> &'static str {
        match self {
            Self::Spatial => "s",
            Self::Effect => "e",
        }
    }
}

/// One spatial/effect visual context node attached to a compositor layer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompositorLayerNode {
    pub kind: VisualContextNodeKind,
    pub index: u32,
    pub element: String,
}

/// One compositor layer (`Compositing::CompositorLayerDescription`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompositorLayer {
    pub id: u64,
    pub name: String,
    pub details: String,
    pub rgb_of_outline: u32,
    pub hidden: bool,
    pub visible_rect: (i32, i32, i32, i32),
    pub nodes: Vec<CompositorLayerNode>,
    pub tiles_rastered_since_reset: u64,
    pub raster_causes_since_reset: String,
}

impl CompositorLayer {
    /// Unique non-empty DOM element labels attached to this layer.
    pub fn unique_elements(&self) -> Vec<&str> {
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for node in &self.nodes {
            let trimmed = node.element.trim();
            if !trimmed.is_empty() && seen.insert(trimmed) {
                out.push(trimmed);
            }
        }
        out
    }

    pub fn contains_point(&self, x: i32, y: i32) -> bool {
        let (rx, ry, rw, rh) = self.visible_rect;
        rw > 0 && rh > 0 && x >= rx && y >= ry && x < rx.saturating_add(rw) && y < ry.saturating_add(rh)
    }

    pub fn area(&self) -> i64 {
        let (_, _, rw, rh) = self.visible_rect;
        i64::from(rw.max(0)) * i64::from(rh.max(0))
    }
}

/// Tile raster highlight legend item (`Compositing::CompositorTileHighlightDescription`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompositorTileHighlight {
    pub raster_cause: String,
    pub rgb: u32,
}

/// Full compositor layers snapshot for one view (`Compositing::CompositorLayersDescription`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompositorLayersSnapshot {
    pub layers: Vec<CompositorLayer>,
    pub notes: Vec<String>,
    pub summary_of_last_frame: String,
    pub tile_highlights: Vec<CompositorTileHighlight>,
    pub summary_since_reset: String,
    pub visual_context_tree_structural_epoch: u64,
}

/// Picks the smallest non-hidden compositor layer containing `(x, y)` in viewport device pixels, breaking ties
/// in favour of the topmost (highest index) layer — matching upstream `CompositorLayersWindow.cpp:367-384`.
pub fn pick_compositor_layer_at(snapshot: &CompositorLayersSnapshot, x: i32, y: i32) -> Option<u64> {
    let mut best: Option<(i64, usize, u64)> = None;
    for (idx, layer) in snapshot.layers.iter().enumerate() {
        if layer.hidden || !layer.contains_point(x, y) {
            continue;
        }
        let area = layer.area();
        let replace = match best {
            None => true,
            Some((best_area, best_idx, _)) => area < best_area || (area == best_area && idx > best_idx),
        };
        if replace {
            best = Some((area, idx, layer.id));
        }
    }
    best.map(|(_, _, id)| id)
}

/// Sample process snapshots used ONLY by gallery fixtures (never inserted into `sample_model()`).
pub fn sample_process_snapshots() -> Vec<ProcessSnapshot> {
    vec![
        ProcessSnapshot {
            child_id: u64::MAX,
            pid: 4100,
            process_type: ProcessType::UI,
            is_private: false,
            title: None,
            site_url: None,
            owner_child_id: None,
            cpu_percent: 2.4,
            memory_usage_bytes: 94 * 1024 * 1024,
            page: None,
            tabs: Vec::new(),
            frames: Vec::new(),
        },
        ProcessSnapshot {
            child_id: 1,
            pid: 4101,
            process_type: ProcessType::Hub,
            is_private: false,
            title: None,
            site_url: None,
            owner_child_id: None,
            cpu_percent: 0.8,
            memory_usage_bytes: 38 * 1024 * 1024,
            page: None,
            tabs: Vec::new(),
            frames: Vec::new(),
        },
        ProcessSnapshot {
            child_id: 2,
            pid: 4105,
            process_type: ProcessType::Compositor,
            is_private: false,
            title: None,
            site_url: None,
            owner_child_id: None,
            cpu_percent: 3.1,
            memory_usage_bytes: 62 * 1024 * 1024,
            page: None,
            tabs: Vec::new(),
            frames: Vec::new(),
        },
        ProcessSnapshot {
            child_id: 10,
            pid: 4210,
            process_type: ProcessType::WebContent,
            is_private: false,
            title: Some("Ladybird Browser".to_string()),
            site_url: Some("https://ladybird.org/".to_string()),
            owner_child_id: None,
            cpu_percent: 6.7,
            memory_usage_bytes: 184 * 1024 * 1024,
            page: Some(ProcessPageSnapshot {
                view_id: 1,
                url: "https://ladybird.org/".to_string(),
                kind: ProcessPageKind::TopLevel,
            }),
            tabs: vec![ProcessTabSnapshot {
                title: "Ladybird Browser".to_string(),
                page: ProcessPageSnapshot {
                    view_id: 1,
                    url: "https://ladybird.org/".to_string(),
                    kind: ProcessPageKind::TopLevel,
                },
                discard_blockers_under_memory_pressure: DiscardBlockers(
                    DiscardBlockers::VISIBLE | DiscardBlockers::CURRENT_TAB_OF_WINDOW,
                ),
                discard_blockers_after_inactivity: None,
                seconds_until_discarded_after_inactivity: None,
            }],
            frames: vec![ProcessFrameSnapshot {
                url: "https://cdn.ladybird.org/embed/demo".to_string(),
                is_sandboxed: true,
            }],
        },
        ProcessSnapshot {
            child_id: 11,
            pid: 4211,
            process_type: ProcessType::RequestServer,
            is_private: false,
            title: None,
            site_url: None,
            owner_child_id: Some(10),
            cpu_percent: 0.3,
            memory_usage_bytes: 18 * 1024 * 1024,
            page: None,
            tabs: Vec::new(),
            frames: Vec::new(),
        },
        ProcessSnapshot {
            child_id: 12,
            pid: 4220,
            process_type: ProcessType::WebContent,
            is_private: false,
            title: Some("Docs".to_string()),
            site_url: Some("https://docs.rs/freya".to_string()),
            owner_child_id: None,
            cpu_percent: 0.4,
            memory_usage_bytes: 96 * 1024 * 1024,
            page: None,
            tabs: vec![ProcessTabSnapshot {
                title: "freya — Rust GUI".to_string(),
                page: ProcessPageSnapshot {
                    view_id: 2,
                    url: "https://docs.rs/freya".to_string(),
                    kind: ProcessPageKind::TopLevel,
                },
                discard_blockers_under_memory_pressure: DiscardBlockers(DiscardBlockers::NONE),
                discard_blockers_after_inactivity: None,
                seconds_until_discarded_after_inactivity: Some(420),
            }],
            frames: Vec::new(),
        },
        ProcessSnapshot {
            child_id: 13,
            pid: 4230,
            process_type: ProcessType::WebContent,
            is_private: false,
            title: Some("(spare)".to_string()),
            site_url: None,
            owner_child_id: None,
            cpu_percent: 0.0,
            memory_usage_bytes: 28 * 1024 * 1024,
            page: None,
            tabs: Vec::new(),
            frames: Vec::new(),
        },
    ]
}

/// Sample compositor layers snapshot used ONLY by gallery fixtures.
pub fn sample_compositor_layers_snapshot() -> CompositorLayersSnapshot {
    CompositorLayersSnapshot {
        layers: vec![
            CompositorLayer {
                id: 1,
                name: "Root Viewport".to_string(),
                details: "1280×860 · 12 tiles".to_string(),
                rgb_of_outline: 0x3B82F6,
                hidden: false,
                visible_rect: (0, 0, 1280, 860),
                nodes: vec![CompositorLayerNode {
                    kind: VisualContextNodeKind::Spatial,
                    index: 0,
                    element: "html#root".to_string(),
                }],
                tiles_rastered_since_reset: 14,
                raster_causes_since_reset: "initial paint (12), scroll (2)".to_string(),
            },
            CompositorLayer {
                id: 2,
                name: "Sticky Header".to_string(),
                details: "1280×64 · backdrop-filter".to_string(),
                rgb_of_outline: 0x10B981,
                hidden: false,
                visible_rect: (0, 0, 1280, 64),
                nodes: vec![
                    CompositorLayerNode {
                        kind: VisualContextNodeKind::Spatial,
                        index: 2,
                        element: "header.site-nav".to_string(),
                    },
                    CompositorLayerNode {
                        kind: VisualContextNodeKind::Effect,
                        index: 1,
                        element: "header.site-nav".to_string(),
                    },
                ],
                tiles_rastered_since_reset: 2,
                raster_causes_since_reset: "property animation (2)".to_string(),
            },
            CompositorLayer {
                id: 3,
                name: "Hero Canvas".to_string(),
                details: "640×360 · will-change: transform".to_string(),
                rgb_of_outline: 0xF59E0B,
                hidden: true,
                visible_rect: (320, 120, 640, 360),
                nodes: vec![CompositorLayerNode {
                    kind: VisualContextNodeKind::Spatial,
                    index: 5,
                    element: "canvas#hero".to_string(),
                }],
                tiles_rastered_since_reset: 0,
                raster_causes_since_reset: String::new(),
            },
        ],
        notes: vec!["GPU compositing active".to_string()],
        summary_of_last_frame: "3 layers · 2 visible · 16 tiles rastered last frame".to_string(),
        tile_highlights: vec![
            CompositorTileHighlight {
                raster_cause: "Initial paint".to_string(),
                rgb: 0x3B82F6,
            },
            CompositorTileHighlight {
                raster_cause: "Scroll".to_string(),
                rgb: 0x10B981,
            },
            CompositorTileHighlight {
                raster_cause: "Invalidation".to_string(),
                rgb: 0xEF4444,
            },
        ],
        summary_since_reset: "16 tiles rastered since reset".to_string(),
        visual_context_tree_structural_epoch: 7,
    }
}

/// Sample tab performance stats used ONLY by gallery fixtures.
pub fn sample_tab_performance_stats() -> TabPerformanceStats {
    TabPerformanceStats {
        cpu_percent: Some(14.6),
        memory_bytes: Some(184_500_000),
        peak_memory_bytes: Some(212_300_000),
        download_bytes_per_second: 428_000,
        upload_bytes_per_second: 12_400,
        frames_per_second: Some(60.0),
        cpu_history: vec![4.2, 6.5, 9.1, 18.4, 24.0, 19.2, 12.8, 11.4, 15.0, 14.6],
        other_tabs_sharing_processes: 2,
    }
}

/// Typed developer tools, Task Manager, compositor layers, and crash report commands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DevToolsAction {
    Toggle,
    DockToggle,
    DockOpen {
        panel: Option<DevToolsPanelTab>,
    },
    DockClose,
    SelectPanel {
        panel: DevToolsPanelTab,
    },
    SetDockSide {
        side: DevToolsDockSide,
    },
    SetDockSize {
        size: u32,
    },
    ToggleSplitConsole,
    TriggerInspectElement {
        tab_id: Option<crate::model::TabId>,
    },
    LaunchClient {
        tab_id: Option<crate::model::TabId>,
    },
    Inspect {
        tab_id: Option<crate::model::TabId>,
    },
    Console {
        tab_id: Option<crate::model::TabId>,
    },
    TaskManagerOpen,
    TaskManagerClose,
    TaskManagerRefresh,
    TaskManagerTerminate {
        pid: i64,
    },
    PerformanceMonitorToggle {
        enabled: Option<bool>,
    },
    CompositorLayersToggle {
        enabled: Option<bool>,
    },
    CompositorLayersOpen {
        tab_id: Option<crate::model::TabId>,
    },
    CompositorLayersClose,
    CompositorLayerSetHidden {
        tab_id: Option<crate::model::TabId>,
        layer_id: u64,
        hidden: bool,
    },
    CompositorLayerSelect {
        tab_id: Option<crate::model::TabId>,
        layer_ids: Vec<u64>,
    },
    CompositorLayerHover {
        tab_id: Option<crate::model::TabId>,
        layer_id: Option<u64>,
    },
    CompositorLayerShowOnly {
        tab_id: Option<crate::model::TabId>,
        layer_ids: Vec<u64>,
    },
    CompositorLayerShowAll {
        tab_id: Option<crate::model::TabId>,
    },
    CompositorLayerResetRasterCounts {
        tab_id: Option<crate::model::TabId>,
    },
    Dump {
        tab_id: Option<crate::model::TabId>,
        kind: DebugDumpKind,
    },
    LineBoxBordersToggle {
        enabled: Option<bool>,
    },
    CaretHitTestToggle {
        enabled: Option<bool>,
    },
    CollectGarbage {
        tab_id: Option<crate::model::TabId>,
    },
    ReportLeakedDocuments {
        tab_id: Option<crate::model::TabId>,
    },
    CrashPage {
        tab_id: Option<crate::model::TabId>,
    },
    CrashCompositor,
    SetUserAgent {
        preset: Option<String>,
        user_agent: Option<String>,
    },
    SetCompatMode {
        mode: NavigatorCompatMode,
    },
    ScriptingToggle {
        enabled: Option<bool>,
    },
    BlockPopupsToggle {
        enabled: Option<bool>,
    },
    SetPreferredContrast {
        contrast: PreferredContrast,
    },
    SetPreferredMotion {
        motion: PreferredMotion,
    },
    CrashReportsOpen,
    CrashReportSend {
        tab_id: Option<crate::model::TabId>,
        path: String,
        description: String,
        website: Option<String>,
    },
    CrashReportDismiss {
        tab_id: Option<crate::model::TabId>,
        path: String,
    },
    CrashReportCancel {
        tab_id: Option<crate::model::TabId>,
    },
}

impl DevToolsAction {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Toggle => "devtools.toggle",
            Self::DockToggle => "devtools.dock.toggle",
            Self::DockOpen { .. } => "devtools.dock.open",
            Self::DockClose => "devtools.dock.close",
            Self::SelectPanel { .. } => "devtools.dock.select_panel",
            Self::SetDockSide { .. } => "devtools.dock.set_side",
            Self::SetDockSize { .. } => "devtools.dock.set_size",
            Self::ToggleSplitConsole => "devtools.dock.toggle_split_console",
            Self::TriggerInspectElement { .. } => "devtools.dock.trigger_inspect",
            Self::LaunchClient { .. } => "devtools.launch_client",
            Self::Inspect { .. } => "devtools.inspect",
            Self::Console { .. } => "devtools.console",
            Self::TaskManagerOpen => "task_manager.open",
            Self::TaskManagerClose => "task_manager.close",
            Self::TaskManagerRefresh => "task_manager.refresh",
            Self::TaskManagerTerminate { .. } => "task_manager.terminate",
            Self::PerformanceMonitorToggle { .. } => "devtools.performance_monitor.toggle",
            Self::CompositorLayersToggle { .. } => "devtools.compositor_layers.toggle",
            Self::CompositorLayersOpen { .. } => "devtools.compositor_layers.open",
            Self::CompositorLayersClose => "devtools.compositor_layers.close",
            Self::CompositorLayerSetHidden { .. } => "devtools.compositor_layers.set_hidden",
            Self::CompositorLayerSelect { .. } => "devtools.compositor_layers.select",
            Self::CompositorLayerHover { .. } => "devtools.compositor_layers.hover",
            Self::CompositorLayerShowOnly { .. } => "devtools.compositor_layers.show_only",
            Self::CompositorLayerShowAll { .. } => "devtools.compositor_layers.show_all",
            Self::CompositorLayerResetRasterCounts { .. } => "devtools.compositor_layers.reset_raster_counts",
            Self::Dump { .. } => "devtools.dump",
            Self::LineBoxBordersToggle { .. } => "devtools.line_box_borders.toggle",
            Self::CaretHitTestToggle { .. } => "devtools.caret_hit_test.toggle",
            Self::CollectGarbage { .. } => "devtools.collect_garbage",
            Self::ReportLeakedDocuments { .. } => "devtools.report_leaked_documents",
            Self::CrashPage { .. } => "devtools.crash_page",
            Self::CrashCompositor => "devtools.crash_compositor",
            Self::SetUserAgent { .. } => "devtools.set_user_agent",
            Self::SetCompatMode { .. } => "devtools.set_compat_mode",
            Self::ScriptingToggle { .. } => "devtools.scripting.toggle",
            Self::BlockPopupsToggle { .. } => "devtools.block_popups.toggle",
            Self::SetPreferredContrast { .. } => "devtools.set_contrast",
            Self::SetPreferredMotion { .. } => "devtools.set_motion",
            Self::CrashReportsOpen => "crash_reports.open",
            Self::CrashReportSend { .. } => "crash_reports.send",
            Self::CrashReportDismiss { .. } => "crash_reports.dismiss",
            Self::CrashReportCancel { .. } => "crash_reports.cancel",
        }
    }

    pub fn from_name_and_args(
        name: &str,
        args: &[(String, String)],
    ) -> Result<Option<Self>, crate::commands::CommandError> {
        use crate::commands::CommandError;
        let arg = |key: &str| args.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
        let opt_tab = || -> Result<Option<crate::model::TabId>, CommandError> {
            match arg("tab_id") {
                None => Ok(None),
                Some(raw) => raw.parse::<u64>().map(|id| Some(crate::model::TabId(id))).map_err(|_| {
                    CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: format!("argument `tab_id` expected integer, got `{raw}`"),
                    }
                }),
            }
        };
        let opt_bool = |key: &str| -> Result<Option<bool>, CommandError> {
            match arg(key) {
                None => Ok(None),
                Some("true") => Ok(Some(true)),
                Some("false") => Ok(Some(false)),
                Some(other) => Err(CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("argument `{key}` expected bool, got `{other}`"),
                }),
            }
        };
        let parse_u64_list = |key: &str| -> Result<Vec<u64>, CommandError> {
            let Some(raw) = arg(key) else {
                return Ok(Vec::new());
            };
            if raw.trim().is_empty() {
                return Ok(Vec::new());
            }
            raw.split(',')
                .map(|part| {
                    part.trim().parse::<u64>().map_err(|_| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: format!("argument `{key}` has invalid id `{part}`"),
                    })
                })
                .collect()
        };

        let parsed = match name {
            "devtools.toggle" => Self::Toggle,
            "devtools.dock.toggle" => Self::DockToggle,
            "devtools.dock.open" => {
                let panel = match arg("panel") {
                    None | Some("") => None,
                    Some(raw) => Some(
                        DevToolsPanelTab::parse(raw).ok_or_else(|| CommandError::InvalidArgument {
                            command: name.to_string(),
                            message: format!("unknown DevTools panel `{raw}`"),
                        })?,
                    ),
                };
                Self::DockOpen { panel }
            }
            "devtools.dock.close" => Self::DockClose,
            "devtools.dock.select_panel" => {
                let raw = arg("panel").ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: "missing required argument `panel`".to_string(),
                })?;
                let panel = DevToolsPanelTab::parse(raw).ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("unknown DevTools panel `{raw}`"),
                })?;
                Self::SelectPanel { panel }
            }
            "devtools.dock.set_side" => {
                let raw = arg("side").ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: "missing required argument `side`".to_string(),
                })?;
                let side = DevToolsDockSide::parse(raw).ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("unknown DevTools dock side `{raw}`"),
                })?;
                Self::SetDockSide { side }
            }
            "devtools.dock.set_size" => {
                let raw = arg("size").ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: "missing required argument `size`".to_string(),
                })?;
                let size = raw.parse::<u32>().map_err(|_| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("argument `size` expected integer, got `{raw}`"),
                })?;
                Self::SetDockSize { size }
            }
            "devtools.dock.toggle_split_console" => Self::ToggleSplitConsole,
            "devtools.dock.trigger_inspect" => Self::TriggerInspectElement { tab_id: opt_tab()? },
            "devtools.launch_client" => Self::LaunchClient { tab_id: opt_tab()? },
            "devtools.inspect" => Self::Inspect { tab_id: opt_tab()? },
            "devtools.console" => Self::Console { tab_id: opt_tab()? },
            "task_manager.open" => Self::TaskManagerOpen,
            "task_manager.close" => Self::TaskManagerClose,
            "task_manager.refresh" => Self::TaskManagerRefresh,
            "task_manager.terminate" => {
                let raw = arg("pid").ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: "missing required argument `pid`".to_string(),
                })?;
                let pid = raw.parse::<i64>().map_err(|_| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("argument `pid` expected integer, got `{raw}`"),
                })?;
                Self::TaskManagerTerminate { pid }
            }
            "devtools.performance_monitor.toggle" => Self::PerformanceMonitorToggle {
                enabled: opt_bool("enabled")?,
            },
            "devtools.compositor_layers.toggle" => Self::CompositorLayersToggle {
                enabled: opt_bool("enabled")?,
            },
            "devtools.compositor_layers.open" => Self::CompositorLayersOpen { tab_id: opt_tab()? },
            "devtools.compositor_layers.close" => Self::CompositorLayersClose,
            "devtools.compositor_layers.set_hidden" => {
                let raw = arg("layer_id").ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: "missing required argument `layer_id`".to_string(),
                })?;
                let layer_id = raw.parse::<u64>().map_err(|_| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("argument `layer_id` expected integer, got `{raw}`"),
                })?;
                let hidden = opt_bool("hidden")?.unwrap_or(true);
                Self::CompositorLayerSetHidden {
                    tab_id: opt_tab()?,
                    layer_id,
                    hidden,
                }
            }
            "devtools.compositor_layers.select" => Self::CompositorLayerSelect {
                tab_id: opt_tab()?,
                layer_ids: parse_u64_list("layer_ids")?,
            },
            "devtools.compositor_layers.hover" => {
                let layer_id = match arg("layer_id") {
                    None | Some("") => None,
                    Some(raw) => Some(raw.parse::<u64>().map_err(|_| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: format!("argument `layer_id` expected integer, got `{raw}`"),
                    })?),
                };
                Self::CompositorLayerHover {
                    tab_id: opt_tab()?,
                    layer_id,
                }
            }
            "devtools.compositor_layers.show_only" => Self::CompositorLayerShowOnly {
                tab_id: opt_tab()?,
                layer_ids: parse_u64_list("layer_ids")?,
            },
            "devtools.compositor_layers.show_all" => Self::CompositorLayerShowAll { tab_id: opt_tab()? },
            "devtools.compositor_layers.reset_raster_counts" => {
                Self::CompositorLayerResetRasterCounts { tab_id: opt_tab()? }
            }
            "devtools.dump" => {
                let raw = arg("kind").ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: "missing required argument `kind`".to_string(),
                })?;
                let kind = DebugDumpKind::parse(raw).ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("unknown debug dump kind `{raw}`"),
                })?;
                Self::Dump {
                    tab_id: opt_tab()?,
                    kind,
                }
            }
            "devtools.line_box_borders.toggle" => Self::LineBoxBordersToggle {
                enabled: opt_bool("enabled")?,
            },
            "devtools.caret_hit_test.toggle" => Self::CaretHitTestToggle {
                enabled: opt_bool("enabled")?,
            },
            "devtools.collect_garbage" => Self::CollectGarbage { tab_id: opt_tab()? },
            "devtools.report_leaked_documents" => Self::ReportLeakedDocuments { tab_id: opt_tab()? },
            "devtools.crash_page" => Self::CrashPage { tab_id: opt_tab()? },
            "devtools.crash_compositor" => Self::CrashCompositor,
            "devtools.set_user_agent" => Self::SetUserAgent {
                preset: arg("preset").map(str::to_string),
                user_agent: arg("user_agent").map(str::to_string),
            },
            "devtools.set_compat_mode" => {
                let raw = arg("mode").ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: "missing required argument `mode`".to_string(),
                })?;
                let mode = NavigatorCompatMode::parse(raw).ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("unknown compatibility mode `{raw}`"),
                })?;
                Self::SetCompatMode { mode }
            }
            "devtools.scripting.toggle" => Self::ScriptingToggle {
                enabled: opt_bool("enabled")?,
            },
            "devtools.block_popups.toggle" => Self::BlockPopupsToggle {
                enabled: opt_bool("enabled")?,
            },
            "devtools.set_contrast" => {
                let raw = arg("contrast").ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: "missing required argument `contrast`".to_string(),
                })?;
                let contrast = PreferredContrast::parse(raw).ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("unknown preferred contrast `{raw}`"),
                })?;
                Self::SetPreferredContrast { contrast }
            }
            "devtools.set_motion" => {
                let raw = arg("motion").ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: "missing required argument `motion`".to_string(),
                })?;
                let motion = PreferredMotion::parse(raw).ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("unknown preferred motion `{raw}`"),
                })?;
                Self::SetPreferredMotion { motion }
            }
            "crash_reports.open" => Self::CrashReportsOpen,
            "crash_reports.send" => {
                let path = arg("path")
                    .ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: "missing required argument `path`".to_string(),
                    })?
                    .to_string();
                Self::CrashReportSend {
                    tab_id: opt_tab()?,
                    path,
                    description: arg("description").unwrap_or_default().to_string(),
                    website: arg("website").filter(|w| !w.is_empty()).map(str::to_string),
                }
            }
            "crash_reports.dismiss" => {
                let path = arg("path")
                    .ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: "missing required argument `path`".to_string(),
                    })?
                    .to_string();
                Self::CrashReportDismiss {
                    tab_id: opt_tab()?,
                    path,
                }
            }
            "crash_reports.cancel" => Self::CrashReportCancel { tab_id: opt_tab()? },
            _ => return Ok(None),
        };
        Ok(Some(parsed))
    }
}

/// Command palette descriptors for all developer tools, Task Manager, compositor layers, and crash report actions.
pub fn command_descriptors() -> Vec<crate::commands::CommandDescriptor> {
    use crate::commands::{ArgumentSchema, ArgumentType, CommandDescriptor};
    let simple = |name: &str, title: &str, description: &str| CommandDescriptor {
        name: name.to_string(),
        title: title.to_string(),
        description: description.to_string(),
        arguments: Vec::new(),
    };
    vec![
        simple(
            "devtools.toggle",
            "Toggle Developer Tools",
            "Enable or disable the Ladybird DevTools server",
        ),
        simple(
            "devtools.dock.toggle",
            "Toggle Docked Developer Tools",
            "Open or close Zendia's built-in docked Developer Tools pane",
        ),
        CommandDescriptor {
            name: "devtools.dock.open".to_string(),
            title: "Open Docked Developer Tools".to_string(),
            description: "Open Zendia's built-in docked Developer Tools pane on a specific panel".to_string(),
            arguments: vec![ArgumentSchema::new(
                "panel",
                ArgumentType::String,
                false,
                "inspector, console, network, or storage",
            )],
        },
        simple(
            "devtools.dock.close",
            "Close Docked Developer Tools",
            "Close Zendia's built-in docked Developer Tools pane",
        ),
        CommandDescriptor {
            name: "devtools.dock.select_panel".to_string(),
            title: "Switch DevTools Panel".to_string(),
            description: "Switch between Inspector, Console, Network, and Storage in docked DevTools".to_string(),
            arguments: vec![ArgumentSchema::new(
                "panel",
                ArgumentType::String,
                true,
                "inspector, console, network, or storage",
            )],
        },
        CommandDescriptor {
            name: "devtools.dock.set_side".to_string(),
            title: "Set DevTools Dock Position".to_string(),
            description: "Dock Developer Tools at the bottom, right, or left of the browser viewport".to_string(),
            arguments: vec![ArgumentSchema::new(
                "side",
                ArgumentType::String,
                true,
                "bottom, right, or left",
            )],
        },
        CommandDescriptor {
            name: "devtools.dock.set_size".to_string(),
            title: "Resize DevTools Dock".to_string(),
            description: "Set the docked Developer Tools height or width in logical pixels".to_string(),
            arguments: vec![ArgumentSchema::new(
                "size",
                ArgumentType::Integer,
                true,
                "Size in logical pixels (180..=900)",
            )],
        },
        simple(
            "devtools.dock.toggle_split_console",
            "Toggle Split Console",
            "Toggle the split Console drawer below the active Developer Tools panel",
        ),
        simple(
            "devtools.dock.trigger_inspect",
            "Trigger Context Inspect Element",
            "Notify Hub to dispatch the pending right-click Inspect Element target to the attached DevTools client",
        ),
        simple(
            "devtools.launch_client",
            "Launch External Firefox DevTools",
            "Launch the external Firefox DevTools client attached to the active tab",
        ),
        simple(
            "devtools.inspect",
            "Inspect Element / DevTools Inspector",
            "Enable DevTools if needed, launch the client, and inspect the page",
        ),
        simple(
            "devtools.console",
            "Developer Console",
            "Enable DevTools if needed and launch the DevTools client",
        ),
        simple(
            "task_manager.open",
            "Open Task Manager",
            "Open the live browser process Task Manager window",
        ),
        simple(
            "task_manager.close",
            "Close Task Manager",
            "Close the Task Manager window",
        ),
        simple(
            "task_manager.refresh",
            "Refresh Task Manager",
            "Request fresh process snapshots from Hub",
        ),
        CommandDescriptor {
            name: "task_manager.terminate".to_string(),
            title: "End Process".to_string(),
            description: "Terminate a child WebContent or helper process by PID".to_string(),
            arguments: vec![ArgumentSchema::new(
                "pid",
                ArgumentType::Integer,
                true,
                "Process ID to terminate",
            )],
        },
        simple(
            "devtools.performance_monitor.toggle",
            "Toggle Tab Performance Monitor",
            "Show or hide live per-tab CPU, memory, network, and FPS stats under the toolbar",
        ),
        simple(
            "devtools.compositor_layers.toggle",
            "Toggle Compositor Layers Overlay",
            "Show or hide compositor layer borders on the page",
        ),
        simple(
            "devtools.compositor_layers.open",
            "Open Compositor Layers Inspector",
            "Open the Compositor Layers inspector window for the active tab",
        ),
        simple(
            "devtools.compositor_layers.close",
            "Close Compositor Layers Inspector",
            "Close the Compositor Layers inspector window",
        ),
        CommandDescriptor {
            name: "devtools.compositor_layers.set_hidden".to_string(),
            title: "Hide or Show Compositor Layer".to_string(),
            description: "Toggle visibility of one compositor layer".to_string(),
            arguments: vec![
                ArgumentSchema::new("layer_id", ArgumentType::Integer, true, "Compositor layer ID"),
                ArgumentSchema::new("hidden", ArgumentType::Bool, false, "Whether to hide the layer"),
            ],
        },
        simple(
            "devtools.compositor_layers.select",
            "Select Compositor Layers",
            "Highlight selected compositor layers on the page",
        ),
        simple(
            "devtools.compositor_layers.hover",
            "Hover Compositor Layer",
            "Hover a compositor layer to outline it on the page",
        ),
        simple(
            "devtools.compositor_layers.show_only",
            "Show Only Selected Compositor Layers",
            "Hide all compositor layers except the selected ones",
        ),
        simple(
            "devtools.compositor_layers.show_all",
            "Show All Compositor Layers",
            "Restore visibility for every compositor layer",
        ),
        simple(
            "devtools.compositor_layers.reset_raster_counts",
            "Reset Compositor Raster Counts",
            "Reset per-layer tile rasterization counters",
        ),
        CommandDescriptor {
            name: "devtools.dump".to_string(),
            title: "Dump Engine State".to_string(),
            description: "Trigger a Ladybird debug dump (DOM, layout, paint, GC graph, cookies, etc.)".to_string(),
            arguments: vec![ArgumentSchema::new(
                "kind",
                ArgumentType::String,
                true,
                "Dump kind identifier",
            )],
        },
        simple(
            "devtools.line_box_borders.toggle",
            "Toggle Line Box Borders",
            "Show or hide CSS line box borders on rendered pages",
        ),
        simple(
            "devtools.caret_hit_test.toggle",
            "Toggle Caret Hit Test Debug Overlay",
            "Show or hide the caret hit-test debug overlay",
        ),
        simple(
            "devtools.collect_garbage",
            "Collect Garbage",
            "Force JavaScript garbage collection in the active tab",
        ),
        simple(
            "devtools.report_leaked_documents",
            "Report Leaked Documents",
            "Trigger leaked-document diagnostics in the active tab",
        ),
        simple(
            "devtools.crash_page",
            "Crash Current Page",
            "Intentionally crash the active WebContent process for testing crash recovery",
        ),
        simple(
            "devtools.crash_compositor",
            "Crash Compositor Process",
            "Intentionally crash the GPU/Compositor process for testing crash recovery",
        ),
        CommandDescriptor {
            name: "devtools.set_user_agent".to_string(),
            title: "Spoof User Agent".to_string(),
            description: "Override the browser User-Agent string with a preset or custom string".to_string(),
            arguments: vec![
                ArgumentSchema::new("preset", ArgumentType::String, false, "Named preset"),
                ArgumentSchema::new("user_agent", ArgumentType::String, false, "Custom User-Agent"),
            ],
        },
        CommandDescriptor {
            name: "devtools.set_compat_mode".to_string(),
            title: "Set Navigator Compatibility Mode".to_string(),
            description: "Switch navigator compatibility mode between Chrome, Gecko, and WebKit".to_string(),
            arguments: vec![ArgumentSchema::new(
                "mode",
                ArgumentType::String,
                true,
                "chrome, gecko, or webkit",
            )],
        },
        simple(
            "devtools.scripting.toggle",
            "Toggle JavaScript",
            "Enable or disable scripting globally",
        ),
        simple(
            "devtools.block_popups.toggle",
            "Toggle Pop-up Blocker",
            "Enable or disable pop-up blocking globally",
        ),
        CommandDescriptor {
            name: "devtools.set_contrast".to_string(),
            title: "Set Preferred Contrast".to_string(),
            description: "Override prefers-contrast media query (auto, less, more, no_preference)".to_string(),
            arguments: vec![ArgumentSchema::new(
                "contrast",
                ArgumentType::String,
                true,
                "Contrast value",
            )],
        },
        CommandDescriptor {
            name: "devtools.set_motion".to_string(),
            title: "Set Preferred Motion".to_string(),
            description: "Override prefers-reduced-motion media query (auto, reduce, no_preference)".to_string(),
            arguments: vec![ArgumentSchema::new(
                "motion",
                ArgumentType::String,
                true,
                "Motion value",
            )],
        },
        simple(
            "crash_reports.open",
            "Open Crash Reports",
            "Review and submit or dismiss pending crash reports",
        ),
        CommandDescriptor {
            name: "crash_reports.send".to_string(),
            title: "Send Crash Report".to_string(),
            description: "Upload a crash report with optional description and website URL".to_string(),
            arguments: vec![
                ArgumentSchema::new("path", ArgumentType::String, true, "Path to crash report file"),
                ArgumentSchema::new("description", ArgumentType::String, false, "Optional user description"),
                ArgumentSchema::new("website", ArgumentType::String, false, "Optional website URL"),
            ],
        },
        CommandDescriptor {
            name: "crash_reports.dismiss".to_string(),
            title: "Dismiss Crash Report".to_string(),
            description: "Mark a crash report as seen without sending it".to_string(),
            arguments: vec![ArgumentSchema::new(
                "path",
                ArgumentType::String,
                true,
                "Path to crash report file",
            )],
        },
        simple(
            "crash_reports.cancel",
            "Cancel Crash Report Upload",
            "Cancel an in-progress crash report upload",
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_sorts_and_filters_process_snapshots() {
        let snaps = sample_process_snapshots();
        let mut expanded = BTreeSet::new();
        expanded.insert("regular:ladybird.org".to_string());
        let table = build_task_manager_table(&snaps, "", TaskManagerSortColumn::Memory, true, &expanded);

        assert_eq!(table.process_count, 7);
        assert_eq!(table.site_count, 2);

        // UI comes first, then Hub, then Compositor, then Sites section, then Spare section.
        match &table.rows[0] {
            TaskManagerRow::Process {
                process_type,
                can_terminate,
                ..
            } => {
                assert_eq!(*process_type, ProcessType::UI);
                assert!(!can_terminate);
            }
            other => panic!("expected UI process first, got {other:?}"),
        }
        assert!(matches!(
            &table.rows[1],
            TaskManagerRow::Process {
                process_type: ProcessType::Hub,
                can_terminate: false,
                ..
            }
        ));
        assert!(table.rows.iter().any(|r| matches!(
            r,
            TaskManagerRow::SiteGroup {
                label,
                expanded: true,
                ..
            } if label == "ladybird.org"
        )));
        assert!(
            table
                .rows
                .iter()
                .any(|r| matches!(r, TaskManagerRow::SectionHeader { title, muted: true } if title == "Spare"))
        );

        // Searching for a child tab title auto-expands its site group.
        let filtered = build_task_manager_table(&snaps, "freya", TaskManagerSortColumn::Memory, true, &BTreeSet::new());
        assert!(filtered.rows.iter().any(|r| matches!(
            r,
            TaskManagerRow::SiteGroup {
                label,
                expanded: true,
                ..
            } if label == "docs.rs"
        )));
        assert!(
            filtered
                .rows
                .iter()
                .any(|r| matches!(r, TaskManagerRow::Tab { title, .. } if title.contains("freya")))
        );
    }

    #[test]
    fn picks_smallest_visible_compositor_layer() {
        let snap = sample_compositor_layers_snapshot();
        // Inside both Root Viewport (1280x860) and Sticky Header (1280x64): Sticky Header wins (smaller).
        assert_eq!(pick_compositor_layer_at(&snap, 100, 32), Some(2));
        // Inside hidden Hero Canvas (320..960, 120..480): skipped because hidden, so Root Viewport wins.
        assert_eq!(pick_compositor_layer_at(&snap, 400, 200), Some(1));
        // Outside viewport: none.
        assert_eq!(pick_compositor_layer_at(&snap, 2000, 2000), None);
    }

    #[test]
    fn formats_performance_and_memory_units() {
        assert_eq!(format_memory_binary(512), "512 B");
        assert_eq!(format_memory_binary(1536), "1.5 KiB");
        assert_eq!(format_memory_binary(2 * 1024 * 1024), "2.0 MiB");
        assert_eq!(TabPerformanceStats::format_bytes_decimal(950), "950 B");
        assert_eq!(TabPerformanceStats::format_bytes_decimal(42_500), "42 KB");
        assert_eq!(TabPerformanceStats::format_bytes_decimal(184_500_000), "184.5 MB");
        assert_eq!(TabPerformanceStats::format_bytes_decimal(2_500_000_000), "2.5 GB");
        assert_eq!(
            format_inactivity_countdown(30),
            "Unloads in less than a minute if it stays hidden"
        );
        assert_eq!(format_inactivity_countdown(300), "Unloads in 5 min if it stays hidden");
        assert_eq!(
            format_inactivity_countdown(3900),
            "Unloads in 1 h 5 min if it stays hidden"
        );
    }

    #[test]
    fn user_agent_presets_and_firefox_args() {
        let default_ua = "Mozilla/5.0 Ladybird/0.1.0";
        assert_eq!(resolve_user_agent_preset("Disabled", default_ua), default_ua);
        let ff = resolve_user_agent_preset("Firefox Linux Desktop", default_ua);
        assert!(ff.contains("Firefox/156.0"));
        assert_eq!(active_user_agent_preset_name(&ff, default_ua), "Firefox Linux Desktop");
        assert_eq!(active_user_agent_preset_name(default_ua, default_ua), "Disabled");

        let args = build_firefox_client_args(6000, 42, "/tmp/ff-prof");
        assert!(args.contains(&"-no-remote".to_string()));
        assert!(args.contains(&"about:devtools-toolbox?type=tab&id=42&host=localhost&port=6000".to_string()));
    }

    #[test]
    fn devtools_dock_commands_and_state() {
        use crate::BrowserCore as _;
        use crate::commands::Command;
        use crate::stub::StubBackend;

        assert_eq!(DevToolsDockSide::parse("bottom"), Some(DevToolsDockSide::Bottom));
        assert_eq!(DevToolsDockSide::parse("right"), Some(DevToolsDockSide::Right));
        assert_eq!(DevToolsDockSide::parse("left"), Some(DevToolsDockSide::Left));
        assert_eq!(DevToolsDockSide::Bottom.toggle(), DevToolsDockSide::Right);
        assert_eq!(DevToolsDockSide::Right.toggle(), DevToolsDockSide::Left);
        assert_eq!(DevToolsDockSide::Left.toggle(), DevToolsDockSide::Bottom);
        assert_eq!(DevToolsPanelTab::parse("console"), Some(DevToolsPanelTab::Console));
        assert_eq!(DevToolsPanelTab::parse("debugger"), Some(DevToolsPanelTab::Debugger));
        assert_eq!(DevToolsPanelTab::parse("network"), Some(DevToolsPanelTab::Network));
        assert_eq!(
            DevToolsPanelTab::parse("style-editor"),
            Some(DevToolsPanelTab::StyleEditor)
        );
        assert_eq!(DevToolsPanelTab::parse("storage"), Some(DevToolsPanelTab::Storage));
        assert_eq!(
            DevToolsPanelTab::parse("accessibility"),
            Some(DevToolsPanelTab::Accessibility)
        );

        let core = StubBackend::new();
        assert!(!core.model().devtools.dock_open);
        assert_eq!(core.model().devtools.dock_side, DevToolsDockSide::Bottom);
        assert_eq!(core.model().devtools.dock_size, DEFAULT_DEVTOOLS_DOCK_SIZE);

        // Opening dock enables DevTools server in stub mode and opens the requested panel without banner.
        core.invoke(Command::DevTools(DevToolsAction::DockOpen {
            panel: Some(DevToolsPanelTab::Console),
        }))
        .unwrap();
        let dt = core.model().devtools;
        assert!(dt.enabled);
        assert!(dt.dock_open);
        assert!(!dt.show_external_banner);
        assert_eq!(dt.active_panel, DevToolsPanelTab::Console);

        // Switching dock side, panel, split console, and clamped size persists into settings.
        core.invoke(Command::DevTools(DevToolsAction::SetDockSide {
            side: DevToolsDockSide::Right,
        }))
        .unwrap();
        core.invoke(Command::DevTools(DevToolsAction::SetDockSize { size: 480 }))
            .unwrap();
        core.invoke(Command::DevTools(DevToolsAction::SelectPanel {
            panel: DevToolsPanelTab::Debugger,
        }))
        .unwrap();
        core.invoke(Command::DevTools(DevToolsAction::ToggleSplitConsole))
            .unwrap();
        let m = core.model();
        assert_eq!(m.devtools.dock_side, DevToolsDockSide::Right);
        assert_eq!(m.devtools.dock_size, 480);
        assert_eq!(m.devtools.active_panel, DevToolsPanelTab::Debugger);
        assert!(m.devtools.split_console);
        assert_eq!(m.settings.devtools_dock_side, "right");
        assert_eq!(m.settings.devtools_dock_size, 480);

        // Toggling dock closes it and disables the native-only DevTools server (no stray banner).
        core.invoke(Command::DevTools(DevToolsAction::DockToggle)).unwrap();
        assert!(!core.model().devtools.dock_open);
        assert!(!core.model().devtools.enabled);
        assert!(!core.model().devtools.show_external_banner);
        core.invoke(Command::DevTools(DevToolsAction::DockToggle)).unwrap();
        assert!(core.model().devtools.dock_open);
        assert!(core.model().devtools.enabled);
        core.feed_devtools_disabled();
        assert!(!core.model().devtools.dock_open);
    }
}
