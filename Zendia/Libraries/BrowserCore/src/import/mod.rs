/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Browser data import: discovery, profile/file migration, bookmark-to-pinned-folder conversion, and core state.
//!
//! Supports Firefox, Zen (with spaces, folders, pinned tabs, and essentials), Chrome, Chromium, Brave, Edge,
//! Opera, Vivaldi, Arc (with `StorableSidebar.json` spaces & favorites), Dia, Ardia (with its spaces & tiles), Netscape Bookmark HTML / Firefox
//! JSON bookmark files, and Password CSV files (reusing [`crate::passwords::import_csv`]).
//!
//! Matches the old Zendia (`ZenMigrationUtils.sys.mjs`, `ZenProfileMigrators.sys.mjs`, `prefs/zen/migration.yaml`)
//! and Firefox (`MigrationUtils.sys.mjs`, `ChromeProfileMigrator.sys.mjs`, `FirefoxProfileMigrator.sys.mjs`).

pub mod ardia;
pub mod browsers;
pub mod crypto;
pub mod sqlite;

use crate::commands::{ArgumentSchema, ArgumentType, CommandDescriptor};
use crate::import::ardia::{discover_ardia_profiles_with_session, parse_ardia_session, read_ardia_session};
use crate::import::browsers::{
    arc_sidebar_path, discover_chromium_profiles, discover_mozilla_profiles, has_chromium_bookmarks,
    has_chromium_history, has_chromium_passwords, has_firefox_bookmarks, has_firefox_history, has_firefox_passwords,
    has_zen_spaces, parse_arc_sidebar, parse_bookmarks_html, parse_firefox_bookmarks_json, read_chromium_bookmarks,
    read_chromium_history, read_chromium_passwords, read_firefox_bookmarks, read_firefox_cookies, read_firefox_history,
    read_firefox_passwords, read_zen_spaces,
};
use crate::import::crypto::{ChromiumPasswordDecryptor, platform_chromium_decryptor_for_dir};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Synthetic profile ID representing importing from all discovered profiles of a browser (`ZenMigrationUtils`).
pub const ALL_PROFILES_ID: &str = "zen-all-profiles";

/// Default for `zen.migration.bookmarks-as-pinned-folders` in old Zendia (`prefs/zen/migration.yaml`).
pub const DEFAULT_BOOKMARKS_AS_PINNED_FOLDERS: bool = true;

/// Maximum pinned tabs imported from bookmark folders (`zen.migration.bookmarks-as-pinned-folders.max-tabs`).
pub const MAX_PINNED_TABS_FROM_BOOKMARKS: usize = 250;

/// Maximum nested folder depth in Zen sidebar folders (`zen.folders.max-subfolders`).
pub const MAX_SUBFOLDER_DEPTH: usize = 5;

/// Categories of data that can be imported from another browser.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportResourceKind {
    Bookmarks,
    History,
    Passwords,
    Spaces,
    /// Cookies, from Firefox-family profiles (Firefox's profile migrator copies them; its Chromium ones don't).
    Cookies,
}

impl ImportResourceKind {
    pub const ALL: [Self; 5] = [
        Self::Bookmarks,
        Self::History,
        Self::Passwords,
        Self::Spaces,
        Self::Cookies,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bookmarks => "bookmarks",
            Self::History => "history",
            Self::Passwords => "passwords",
            Self::Spaces => "spaces",
            Self::Cookies => "cookies",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Bookmarks => "Bookmarks",
            Self::History => "Browsing history",
            Self::Passwords => "Saved passwords",
            Self::Spaces => "Spaces and pinned tabs",
            Self::Cookies => "Cookies",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Bookmarks => "Bookmarks",
            Self::History => "History",
            Self::Passwords => "Passwords",
            Self::Spaces => "Spaces",
            Self::Cookies => "Cookies",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "bookmarks" | "bookmark" => Some(Self::Bookmarks),
            "history" => Some(Self::History),
            "passwords" | "password" | "logins" => Some(Self::Passwords),
            "spaces" | "space" | "zen_spaces" | "workspaces" => Some(Self::Spaces),
            "cookies" | "cookie" => Some(Self::Cookies),
            _ => None,
        }
    }
}

/// File formats supported by direct file import.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportFileKind {
    BookmarksHtml,
    PasswordsCsv,
}

impl ImportFileKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BookmarksHtml => "bookmarks_html",
            Self::PasswordsCsv => "passwords_csv",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "bookmarks_html" | "bookmarks-html" | "bookmarks" | "html" => Some(Self::BookmarksHtml),
            "passwords_csv" | "passwords-csv" | "passwords" | "csv" => Some(Self::PasswordsCsv),
            _ => None,
        }
    }
}

/// Discovered profile within a source browser.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportProfileInfo {
    pub id: String,
    pub name: String,
    pub path: String,
    pub available_resources: Vec<ImportResourceKind>,
    pub is_all_profiles: bool,
}

/// Discovered source browser available for import.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportSourceInfo {
    pub key: String,
    pub name: String,
    pub profiles: Vec<ImportProfileInfo>,
    pub available_resources: Vec<ImportResourceKind>,
}

impl ImportSourceInfo {
    /// Returns the matching profile info, or the first profile if `profile_id` is `None`.
    pub fn profile(&self, profile_id: Option<&str>) -> Option<&ImportProfileInfo> {
        if let Some(pid) = profile_id {
            self.profiles.iter().find(|p| p.id == pid)
        } else {
            self.profiles.first()
        }
    }
}

/// Lifecycle phase of the browser import dialog.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImportJobPhase {
    #[default]
    Idle,
    Running {
        source_name: String,
    },
    Done,
    Error(String),
}

/// Counts and warnings produced by a completed import operation.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportSummary {
    pub source_key: String,
    pub source_name: String,
    pub profile_name: String,
    pub bookmarks_imported: usize,
    pub pinned_folders_imported: usize,
    pub pinned_tabs_imported: usize,
    pub history_imported: usize,
    pub passwords_imported: usize,
    pub spaces_imported: usize,
    pub essentials_imported: usize,
    pub cookies_imported: usize,
    pub warnings: Vec<String>,
}

impl ImportSummary {
    /// Total items imported across all categories.
    pub fn total_items(&self) -> usize {
        self.bookmarks_imported
            + self.history_imported
            + self.passwords_imported
            + self.spaces_imported
            + self.essentials_imported
            + self.pinned_tabs_imported
            + self.cookies_imported
    }
}

/// Core-owned state for the browser import dialog.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportDialogState {
    pub open: bool,
    pub sources: Vec<ImportSourceInfo>,
    pub selected_source_key: Option<String>,
    pub selected_profile_id: Option<String>,
    pub selected_resources: Vec<ImportResourceKind>,
    pub bookmarks_as_pinned_folders: bool,
    pub phase: ImportJobPhase,
    pub last_summary: Option<ImportSummary>,
}

impl Default for ImportDialogState {
    fn default() -> Self {
        Self {
            open: false,
            sources: Vec::new(),
            selected_source_key: None,
            selected_profile_id: None,
            selected_resources: ImportResourceKind::ALL.to_vec(),
            bookmarks_as_pinned_folders: DEFAULT_BOOKMARKS_AS_PINNED_FOLDERS,
            phase: ImportJobPhase::Idle,
            last_summary: None,
        }
    }
}

impl ImportDialogState {
    /// Returns the currently selected source info.
    pub fn selected_source(&self) -> Option<&ImportSourceInfo> {
        let key = self.selected_source_key.as_deref()?;
        self.sources.iter().find(|s| s.key == key)
    }

    /// Returns the currently selected profile info.
    pub fn selected_profile(&self) -> Option<&ImportProfileInfo> {
        self.selected_source()?.profile(self.selected_profile_id.as_deref())
    }

    /// Synchronizes selection defaults after updating `sources`.
    pub fn sync_selection_after_discovery(&mut self) {
        let valid_source = self
            .selected_source_key
            .as_deref()
            .is_some_and(|k| self.sources.iter().any(|s| s.key == k));
        if !valid_source {
            self.selected_source_key = self.sources.first().map(|s| s.key.clone());
            self.selected_profile_id = None;
        }
        if let Some(source) = self.selected_source().cloned() {
            let valid_profile = self
                .selected_profile_id
                .as_deref()
                .is_some_and(|pid| source.profiles.iter().any(|p| p.id == pid));
            if !valid_profile {
                self.selected_profile_id = source.profiles.first().map(|p| p.id.clone());
            }
            if let Some(profile) = source.profile(self.selected_profile_id.as_deref()) {
                self.selected_resources = profile.available_resources.clone();
            }
        } else {
            self.selected_profile_id = None;
            self.selected_resources.clear();
        }
    }
}

// =====================================================================================================================
// Intermediate imported data structures
// =====================================================================================================================

/// Bookmark tree node produced by browser or file parsers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportedBookmarkNode {
    Bookmark {
        title: String,
        url: String,
        created_at_unix: u64,
    },
    Folder {
        title: String,
        children: Vec<ImportedBookmarkNode>,
    },
}

/// Top-level bookmark tree split by toolbar / menu / other roots.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportedBookmarkTree {
    pub toolbar: Vec<ImportedBookmarkNode>,
    pub menu: Vec<ImportedBookmarkNode>,
    pub other: Vec<ImportedBookmarkNode>,
}

impl ImportedBookmarkTree {
    pub fn is_empty(&self) -> bool {
        self.toolbar.is_empty() && self.menu.is_empty() && self.other.is_empty()
    }

    pub fn bookmark_count(&self) -> usize {
        fn count(nodes: &[ImportedBookmarkNode]) -> usize {
            nodes
                .iter()
                .map(|n| match n {
                    ImportedBookmarkNode::Bookmark { .. } => 1,
                    ImportedBookmarkNode::Folder { children, .. } => count(children),
                })
                .sum()
        }
        count(&self.toolbar) + count(&self.menu) + count(&self.other)
    }

    pub fn extend(&mut self, other: Self) {
        self.toolbar.extend(other.toolbar);
        self.menu.extend(other.menu);
        self.other.extend(other.other);
    }
}

/// One history visit entry imported from another browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportedHistoryEntry {
    pub url: String,
    pub title: String,
    pub visited_at_unix: u64,
    pub visit_count: u32,
}

/// One decrypted login record imported from another browser or CSV file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportedLogin {
    pub origin: String,
    pub form_action_origin: Option<String>,
    pub http_realm: Option<String>,
    pub username: String,
    pub password: String,
    pub username_field: String,
    pub password_field: String,
    pub time_created: i64,
    pub time_last_used: i64,
    pub time_password_changed: i64,
    pub times_used: u32,
}

/// Space gradient theme imported from Zen, Arc or Ardia.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportedSpaceTheme {
    pub colors: Vec<[u8; 3]>,
    pub opacity: f32,
    pub texture: f32,
}

/// One sidebar pinned tab or folder imported from Zen, Arc, Ardia, or bookmark folders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportedSidebarItem {
    Tab {
        title: String,
        url: String,
    },
    Folder {
        title: String,
        collapsed: bool,
        items: Vec<ImportedSidebarItem>,
    },
}

/// One imported Zen, Arc or Ardia space along with its sidebar pinned items.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportedSpacePlan {
    pub name: String,
    pub icon: Option<String>,
    pub theme: Option<ImportedSpaceTheme>,
    pub items: Vec<ImportedSidebarItem>,
}

/// Complete import payload ready to be applied to Zendia's real stores by `StubBackend`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImportPayload {
    pub source_key: String,
    pub source_name: String,
    pub profile_name: String,
    pub bookmarks: ImportedBookmarkTree,
    /// Collapsed pinned folders derived from bookmark folders when `zen.migration.bookmarks-as-pinned-folders` is on.
    pub bookmark_pinned_folders: Vec<ImportedSidebarItem>,
    pub history: Vec<ImportedHistoryEntry>,
    pub logins: Vec<ImportedLogin>,
    pub essentials: Vec<(String, String)>,
    pub spaces: Vec<ImportedSpacePlan>,
    pub cookies: Vec<ImportedCookie>,
    pub warnings: Vec<String>,
}

/// A cookie read from another browser's profile, in the shape the engine imports (`zendia_import_cookies`): `host`
/// starts with "." for a domain cookie; times in seconds since the epoch, `expiry` 0 for a session cookie.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedCookie {
    pub host: String,
    pub name: String,
    pub value: String,
    pub path: String,
    pub expiry: i64,
    pub creation: i64,
    pub secure: bool,
    pub http_only: bool,
    /// "none", "lax", "strict", or "" when the site set none.
    pub same_site: String,
}

// =====================================================================================================================
// Bookmark folders -> pinned folders (`ZenMigrationUtils.bookmarkTreeToItems`)
// =====================================================================================================================

/// Converts top-level bookmark folders into collapsed sidebar pinned folders matching old Zendia's
/// `ZenMigrationUtils.sys.mjs` (`zen.migration.bookmarks-as-pinned-folders`, max 250 tabs, max 5 subfolder levels).
///
/// Loose top-level bookmarks are intentionally excluded from pinned folders (they are still imported into
/// Zendia's bookmark store).
pub fn bookmark_tree_to_pinned_folders(tree: &ImportedBookmarkTree) -> Vec<ImportedSidebarItem> {
    bookmark_tree_to_pinned_folders_with_limits(tree, MAX_PINNED_TABS_FROM_BOOKMARKS, MAX_SUBFOLDER_DEPTH)
}

pub fn bookmark_tree_to_pinned_folders_with_limits(
    tree: &ImportedBookmarkTree,
    max_tabs: usize,
    max_depth: usize,
) -> Vec<ImportedSidebarItem> {
    let mut remaining = max_tabs;
    let mut out = Vec::new();

    fn convert_folder(
        title: &str,
        children: &[ImportedBookmarkNode],
        depth: usize,
        max_depth: usize,
        remaining: &mut usize,
    ) -> Option<ImportedSidebarItem> {
        if *remaining == 0 {
            return None;
        }
        let mut items = Vec::new();
        for child in children {
            if *remaining == 0 {
                break;
            }
            match child {
                ImportedBookmarkNode::Bookmark { title, url, .. } => {
                    if let Some(norm) = browsers::normalize_importable_url(url) {
                        *remaining -= 1;
                        items.push(ImportedSidebarItem::Tab {
                            title: title.clone(),
                            url: norm,
                        });
                    }
                }
                ImportedBookmarkNode::Folder {
                    title: sub_title,
                    children: sub_children,
                } => {
                    if depth >= max_depth {
                        // Flatten deeper subfolders into the current folder (matches `ZenMigrationUtils`).
                        collect_flattened(sub_children, remaining, &mut items);
                    } else if let Some(sub) = convert_folder(sub_title, sub_children, depth + 1, max_depth, remaining) {
                        items.push(sub);
                    }
                }
            }
        }
        if items.is_empty() {
            return None;
        }
        Some(ImportedSidebarItem::Folder {
            title: if title.trim().is_empty() {
                "Imported Folder".to_string()
            } else {
                title.to_string()
            },
            collapsed: true,
            items,
        })
    }

    fn collect_flattened(children: &[ImportedBookmarkNode], remaining: &mut usize, out: &mut Vec<ImportedSidebarItem>) {
        for child in children {
            if *remaining == 0 {
                break;
            }
            match child {
                ImportedBookmarkNode::Bookmark { title, url, .. } => {
                    if let Some(norm) = browsers::normalize_importable_url(url) {
                        *remaining -= 1;
                        out.push(ImportedSidebarItem::Tab {
                            title: title.clone(),
                            url: norm,
                        });
                    }
                }
                ImportedBookmarkNode::Folder { children: sub, .. } => {
                    collect_flattened(sub, remaining, out);
                }
            }
        }
    }

    for section in [&tree.toolbar, &tree.menu, &tree.other] {
        for node in section {
            if remaining == 0 {
                break;
            }
            if let ImportedBookmarkNode::Folder { title, children } = node
                && let Some(folder) = convert_folder(title, children, 1, max_depth, &mut remaining)
            {
                out.push(folder);
            }
        }
    }
    out
}

// =====================================================================================================================
// Browser catalog & environment-isolated discovery
// =====================================================================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BrowserFamily {
    Mozilla { with_zen_spaces: bool },
    Chromium { sidebar: Option<ChromiumSidebar> },
}

/// The spaces and pinned tabs that a Chromium-family browser keeps in files of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChromiumSidebar {
    Arc,
    Ardia,
}

impl ChromiumSidebar {
    /// The favorites and spaces of the profile `profile_id`, or nothing when the browser has no such file.
    fn read(self, user_data_dir: &Path, profile_id: &str) -> Result<Option<ImportedSidebar>, String> {
        match self {
            Self::Arc => {
                let Some(path) = arc_sidebar_path(user_data_dir) else {
                    return Ok(None);
                };
                let raw = std::fs::read_to_string(&path).map_err(|e| format!("read StorableSidebar.json: {e}"))?;
                let json = serde_json::from_str::<serde_json::Value>(&raw)
                    .map_err(|e| format!("parse StorableSidebar.json: {e}"))?;
                Ok(Some(parse_arc_sidebar(&json, Some(profile_id))))
            }
            Self::Ardia => {
                Ok(read_ardia_session(user_data_dir).map(|session| parse_ardia_session(&session, Some(profile_id))))
            }
        }
    }
}

/// `(title, url)` of each favorite, and the spaces.
type ImportedSidebar = (Vec<(String, String)>, Vec<ImportedSpacePlan>);

struct BrowserSpec {
    key: &'static str,
    name: &'static str,
    family: BrowserFamily,
}

const BROWSER_SPECS: &[BrowserSpec] = &[
    BrowserSpec {
        key: "zen",
        name: "Zen",
        family: BrowserFamily::Mozilla { with_zen_spaces: true },
    },
    BrowserSpec {
        key: "firefox",
        name: "Firefox",
        family: BrowserFamily::Mozilla { with_zen_spaces: false },
    },
    BrowserSpec {
        key: "chrome",
        name: "Google Chrome",
        family: BrowserFamily::Chromium { sidebar: None },
    },
    BrowserSpec {
        key: "chromium",
        name: "Chromium",
        family: BrowserFamily::Chromium { sidebar: None },
    },
    BrowserSpec {
        key: "brave",
        name: "Brave",
        family: BrowserFamily::Chromium { sidebar: None },
    },
    BrowserSpec {
        key: "chromium-edge",
        name: "Microsoft Edge",
        family: BrowserFamily::Chromium { sidebar: None },
    },
    BrowserSpec {
        key: "opera",
        name: "Opera",
        family: BrowserFamily::Chromium { sidebar: None },
    },
    BrowserSpec {
        key: "vivaldi",
        name: "Vivaldi",
        family: BrowserFamily::Chromium { sidebar: None },
    },
    BrowserSpec {
        key: "arc",
        name: "Arc",
        family: BrowserFamily::Chromium {
            sidebar: Some(ChromiumSidebar::Arc),
        },
    },
    BrowserSpec {
        key: "dia",
        name: "Dia",
        family: BrowserFamily::Chromium { sidebar: None },
    },
    BrowserSpec {
        key: "ardia",
        name: "Ardia",
        family: BrowserFamily::Chromium {
            sidebar: Some(ChromiumSidebar::Ardia),
        },
    },
];

fn browser_spec(key: &str) -> Option<&'static BrowserSpec> {
    let normalized = match key.trim().to_ascii_lowercase().as_str() {
        "edge" | "msedge" | "microsoft-edge" | "chromium-edge" => "chromium-edge",
        "google-chrome" | "chrome" => "chrome",
        other => {
            return BROWSER_SPECS.iter().find(|s| s.key == other);
        }
    };
    BROWSER_SPECS.iter().find(|s| s.key == normalized)
}

/// Filesystem root configuration for browser discovery.
///
/// Honors `ZENDIA_IMPORT_ROOT` when set so tests and QA harnesses can isolate discovery to fake profiles
/// without ever scanning the user's real `$HOME` or `$XDG_CONFIG_HOME`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportEnvironment {
    pub home_dir: PathBuf,
    pub config_dir: PathBuf,
    pub override_roots: BTreeMap<String, PathBuf>,
    /// True when constructed from an explicit root (`from_root` or `ZENDIA_IMPORT_ROOT`), preventing Windows
    /// `LOCALAPPDATA`/`APPDATA` env vars from leaking the live user's profiles into isolated tests.
    pub isolated: bool,
}

impl ImportEnvironment {
    /// Builds an isolated environment rooted at `root` (both home and `root/.config`).
    pub fn from_root(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let config_dir = root.join(".config");
        Self {
            home_dir: root,
            config_dir,
            override_roots: BTreeMap::new(),
            isolated: true,
        }
    }

    /// Reads the active process environment (`ZENDIA_IMPORT_ROOT` takes strict precedence over `HOME`).
    pub fn from_env() -> Self {
        if let Ok(root) = std::env::var("ZENDIA_IMPORT_ROOT")
            && !root.trim().is_empty()
        {
            return Self::from_root(PathBuf::from(root));
        }
        let home_dir = std::env::var_os("SNAP_REAL_HOME")
            .or_else(|| std::env::var_os("HOME"))
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/nonexistent"));
        let config_dir = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir.join(".config"));
        Self {
            home_dir,
            config_dir,
            override_roots: BTreeMap::new(),
            isolated: false,
        }
    }

    fn candidate_dirs(&self, browser_key: &str) -> Vec<PathBuf> {
        if let Some(custom) = self.override_roots.get(browser_key) {
            return vec![custom.clone()];
        }
        let home = &self.home_dir;
        let cfg = &self.config_dir;
        let mut dirs: Vec<PathBuf> = Vec::new();
        let mut push_unique = |p: PathBuf| {
            if !dirs.contains(&p) {
                dirs.push(p);
            }
        };

        #[cfg(target_os = "macos")]
        {
            let app_support = home.join("Library/Application Support");
            match browser_key {
                "zen" => push_unique(app_support.join("zen")),
                "firefox" => push_unique(app_support.join("Firefox")),
                "chrome" => push_unique(app_support.join("Google/Chrome")),
                "chromium" => push_unique(app_support.join("Chromium")),
                "brave" => push_unique(app_support.join("BraveSoftware/Brave-Browser")),
                "chromium-edge" => push_unique(app_support.join("Microsoft Edge")),
                "opera" => push_unique(app_support.join("com.operasoftware.Opera")),
                "vivaldi" => push_unique(app_support.join("Vivaldi")),
                "arc" => push_unique(app_support.join("Arc/User Data")),
                "dia" => push_unique(app_support.join("Dia/User Data")),
                "ardia" => push_unique(app_support.join("com.ardia.browser/Chromium")),
                _ => {}
            }
        }

        #[cfg(target_os = "windows")]
        {
            let local = if self.isolated {
                home.join("AppData/Local")
            } else {
                std::env::var_os("LOCALAPPDATA")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home.join("AppData/Local"))
            };
            let roaming = if self.isolated {
                home.join("AppData/Roaming")
            } else {
                std::env::var_os("APPDATA")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home.join("AppData/Roaming"))
            };
            let push_msix_prefix = |prefix: &str, suffix: &str, out: &mut dyn FnMut(PathBuf)| {
                let packages = local.join("Packages");
                if let Ok(entries) = std::fs::read_dir(&packages) {
                    for entry in entries.flatten() {
                        let name = entry.file_name();
                        if name.to_string_lossy().starts_with(prefix) {
                            out(entry.path().join(suffix));
                        }
                    }
                }
            };
            match browser_key {
                "zen" => push_unique(roaming.join("zen")),
                "firefox" => {
                    push_unique(roaming.join("Mozilla/Firefox"));
                    push_msix_prefix(
                        "Mozilla.Firefox_",
                        "LocalCache/Roaming/Mozilla/Firefox",
                        &mut push_unique,
                    );
                }
                "chrome" => {
                    push_unique(local.join("Google/Chrome/User Data"));
                    push_unique(local.join("Google/Chrome Beta/User Data"));
                    push_unique(local.join("Google/Chrome SxS/User Data"));
                }
                "chromium" => push_unique(local.join("Chromium/User Data")),
                "brave" => {
                    push_unique(local.join("BraveSoftware/Brave-Browser/User Data"));
                    push_unique(local.join("BraveSoftware/Brave-Browser-Beta/User Data"));
                }
                "chromium-edge" => {
                    push_unique(local.join("Microsoft/Edge/User Data"));
                    push_unique(local.join("Microsoft/Edge Beta/User Data"));
                    push_unique(local.join("Microsoft/Edge Dev/User Data"));
                }
                "opera" => {
                    push_unique(roaming.join("Opera Software/Opera Stable"));
                    push_unique(roaming.join("Opera Software/Opera GX Stable"));
                }
                "vivaldi" => push_unique(local.join("Vivaldi/User Data")),
                "arc" => {
                    // Match any publisher-hash suffix (matches old Zendia's `arc_browser_migrator.patch`).
                    push_msix_prefix(
                        "TheBrowserCompany.Arc_",
                        "LocalCache/Local/Arc/User Data",
                        &mut push_unique,
                    );
                    push_unique(local.join("Arc/User Data"));
                }
                "dia" => {
                    push_unique(local.join("Dia/User Data"));
                    push_msix_prefix(
                        "TheBrowserCompany.Dia_",
                        "LocalCache/Local/Dia/User Data",
                        &mut push_unique,
                    );
                }
                "ardia" => {
                    push_unique(local.join("Ardia/User Data"));
                    push_unique(local.join("Ardia WebUI/Chromium"));
                }
                _ => {}
            }
        }

        // Linux (and also checked as fallback in cross-platform fixture tests):
        match browser_key {
            "zen" => {
                push_unique(home.join(".zen"));
                push_unique(cfg.join("zen"));
                push_unique(home.join(".var/app/app.zen_browser.zen/.zen"));
                push_unique(home.join(".var/app/app.zen_browser.zen/.config/zen"));
            }
            "firefox" => {
                push_unique(home.join(".mozilla/firefox"));
                push_unique(cfg.join("mozilla/firefox"));
                push_unique(home.join("snap/firefox/common/.mozilla/firefox"));
                push_unique(home.join(".var/app/org.mozilla.firefox/.mozilla/firefox"));
                push_unique(home.join(".var/app/org.mozilla.firefox/config/mozilla/firefox"));
            }
            "chrome" => {
                push_unique(cfg.join("google-chrome"));
                push_unique(cfg.join("google-chrome-beta"));
                push_unique(cfg.join("google-chrome-unstable"));
                push_unique(home.join(".config/google-chrome"));
                push_unique(home.join(".config/google-chrome-beta"));
                push_unique(home.join(".config/google-chrome-unstable"));
                push_unique(home.join(".var/app/com.google.Chrome/config/google-chrome"));
            }
            "chromium" => {
                push_unique(cfg.join("chromium"));
                push_unique(home.join(".config/chromium"));
                push_unique(home.join("snap/chromium/common/chromium"));
                push_unique(home.join(".var/app/org.chromium.Chromium/config/chromium"));
            }
            "brave" => {
                push_unique(cfg.join("BraveSoftware/Brave-Browser"));
                push_unique(cfg.join("BraveSoftware/Brave-Browser-Beta"));
                push_unique(home.join(".config/BraveSoftware/Brave-Browser"));
                push_unique(home.join(".config/BraveSoftware/Brave-Browser-Beta"));
                push_unique(home.join("snap/brave/current/.config/BraveSoftware/Brave-Browser"));
                push_unique(home.join(".var/app/com.brave.Browser/config/BraveSoftware/Brave-Browser"));
            }
            "chromium-edge" => {
                push_unique(cfg.join("microsoft-edge"));
                push_unique(cfg.join("microsoft-edge-beta"));
                push_unique(cfg.join("microsoft-edge-dev"));
                push_unique(home.join(".config/microsoft-edge"));
                push_unique(home.join(".config/microsoft-edge-beta"));
                push_unique(home.join(".config/microsoft-edge-dev"));
                push_unique(home.join(".var/app/com.microsoft.Edge/config/microsoft-edge"));
            }
            "opera" => {
                push_unique(cfg.join("opera"));
                push_unique(home.join(".config/opera"));
                push_unique(home.join("snap/opera/current/.config/opera"));
                push_unique(home.join(".var/app/com.opera.Opera/config/opera"));
            }
            "vivaldi" => {
                push_unique(cfg.join("vivaldi"));
                push_unique(home.join(".config/vivaldi"));
                push_unique(home.join(".var/app/com.vivaldi.Vivaldi/config/vivaldi"));
            }
            "arc" => {
                push_unique(cfg.join("Arc/User Data"));
                push_unique(cfg.join("Arc"));
                push_unique(home.join(".config/Arc/User Data"));
                push_unique(home.join(".config/Arc"));
            }
            "dia" => {
                push_unique(cfg.join("Dia/User Data"));
                push_unique(cfg.join("Dia"));
                push_unique(home.join(".config/Dia/User Data"));
                push_unique(home.join(".config/Dia"));
            }
            "ardia" => {
                push_unique(cfg.join("ardia"));
                push_unique(home.join(".config/ardia"));
                push_unique(home.join(".local/share/ardia-gpui/Chromium"));
                push_unique(home.join(".var/app/dev.ardia.Ardia/config/ardia"));
                push_unique(home.join(".var/app/dev.ardia.Ardia/data/ardia-gpui/Chromium"));
            }
            _ => {}
        }

        dirs
    }
}

fn push_resource(vec: &mut Vec<ImportResourceKind>, kind: ImportResourceKind) {
    if !vec.contains(&kind) {
        vec.push(kind);
    }
}

fn detect_profile_resources(
    family: BrowserFamily,
    user_data_dir: &Path,
    profile_dir: &Path,
    profile_id: &str,
    cached_ardia_session: Option<&serde_json::Value>,
) -> Vec<ImportResourceKind> {
    let mut resources = Vec::new();
    match family {
        BrowserFamily::Mozilla { with_zen_spaces } => {
            if has_firefox_bookmarks(profile_dir) {
                push_resource(&mut resources, ImportResourceKind::Bookmarks);
            }
            if has_firefox_history(profile_dir) {
                push_resource(&mut resources, ImportResourceKind::History);
            }
            if has_firefox_passwords(profile_dir) {
                push_resource(&mut resources, ImportResourceKind::Passwords);
            }
            if with_zen_spaces && has_zen_spaces(profile_dir) {
                push_resource(&mut resources, ImportResourceKind::Spaces);
            }
            if profile_dir.join("cookies.sqlite").is_file() {
                push_resource(&mut resources, ImportResourceKind::Cookies);
            }
        }
        BrowserFamily::Chromium { sidebar } => {
            if has_chromium_bookmarks(profile_dir) {
                push_resource(&mut resources, ImportResourceKind::Bookmarks);
            }
            if has_chromium_history(profile_dir) {
                push_resource(&mut resources, ImportResourceKind::History);
            }
            if has_chromium_passwords(profile_dir) {
                push_resource(&mut resources, ImportResourceKind::Passwords);
            }
            if let Some(sidebar) = sidebar {
                let has_spaces = match sidebar {
                    ChromiumSidebar::Ardia => cached_ardia_session
                        .map(|session| parse_ardia_session(session, Some(profile_id)))
                        .is_some_and(|(favorites, spaces)| !(favorites.is_empty() && spaces.is_empty())),
                    ChromiumSidebar::Arc => sidebar
                        .read(user_data_dir, profile_id)
                        .ok()
                        .flatten()
                        .is_some_and(|(favorites, spaces)| !(favorites.is_empty() && spaces.is_empty())),
                };
                if has_spaces {
                    push_resource(&mut resources, ImportResourceKind::Spaces);
                }
            }
        }
    }
    resources
}

/// Scans `env` for all supported browsers and their importable profiles.
pub fn discover_import_sources(env: &ImportEnvironment) -> Vec<ImportSourceInfo> {
    let mut sources = Vec::new();

    for spec in BROWSER_SPECS {
        let mut profiles: Vec<ImportProfileInfo> = Vec::new();
        let mut seen_paths: Vec<PathBuf> = Vec::new();

        for root in env.candidate_dirs(spec.key) {
            if !root.is_dir() {
                continue;
            }
            let cached_ardia_session = matches!(
                spec.family,
                BrowserFamily::Chromium {
                    sidebar: Some(ChromiumSidebar::Ardia)
                }
            )
            .then(|| read_ardia_session(&root))
            .flatten();
            let raw_profiles = match spec.family {
                BrowserFamily::Mozilla { .. } => discover_mozilla_profiles(&root),
                BrowserFamily::Chromium {
                    sidebar: Some(ChromiumSidebar::Ardia),
                } => discover_ardia_profiles_with_session(&root, cached_ardia_session.as_ref()),
                BrowserFamily::Chromium { .. } => discover_chromium_profiles(&root),
            };
            for (id, name, path) in raw_profiles {
                let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
                if seen_paths.contains(&canonical) {
                    continue;
                }
                let available =
                    detect_profile_resources(spec.family, &root, &path, &id, cached_ardia_session.as_ref());
                if available.is_empty() {
                    continue;
                }
                seen_paths.push(canonical);
                profiles.push(ImportProfileInfo {
                    id,
                    name,
                    path: path.to_string_lossy().into_owned(),
                    available_resources: available,
                    is_all_profiles: false,
                });
            }
        }

        if profiles.is_empty() {
            continue;
        }

        let mut union_resources = Vec::new();
        for kind in ImportResourceKind::ALL {
            if profiles.iter().any(|p| p.available_resources.contains(&kind)) {
                union_resources.push(kind);
            }
        }

        // Matches `ZenMigrationUtils`: add synthetic "All profiles" entry when >= 2 profiles exist.
        if profiles.len() >= 2 {
            profiles.push(ImportProfileInfo {
                id: ALL_PROFILES_ID.to_string(),
                name: "All profiles".to_string(),
                path: String::new(),
                available_resources: union_resources.clone(),
                is_all_profiles: true,
            });
        }

        sources.push(ImportSourceInfo {
            key: spec.key.to_string(),
            name: spec.name.to_string(),
            profiles,
            available_resources: union_resources,
        });
    }

    sources
}

// =====================================================================================================================
// Execution: profile import & file import
// =====================================================================================================================

/// Runs a real browser profile import and returns an [`ImportPayload`] for `StubBackend` to persist into real stores.
pub fn run_profile_import(
    env: &ImportEnvironment,
    source_key: &str,
    profile_id: Option<&str>,
    selected_resources: &[ImportResourceKind],
    bookmarks_as_pinned_folders: bool,
    decryptor_override: Option<&dyn ChromiumPasswordDecryptor>,
) -> Result<ImportPayload, String> {
    let spec = browser_spec(source_key).ok_or_else(|| format!("unsupported import browser `{source_key}`"))?;
    let sources = discover_import_sources(env);
    let source = sources
        .iter()
        .find(|s| s.key == spec.key)
        .ok_or_else(|| format!("no {} profiles found to import", spec.name))?;

    let chosen = source.profile(profile_id).ok_or_else(|| {
        format!(
            "profile `{}` not found for {}",
            profile_id.unwrap_or("default"),
            spec.name
        )
    })?;

    let target_profiles: Vec<&ImportProfileInfo> = if chosen.is_all_profiles {
        source.profiles.iter().filter(|p| !p.is_all_profiles).collect()
    } else {
        vec![chosen]
    };

    let want = |k: ImportResourceKind| selected_resources.is_empty() || selected_resources.contains(&k);
    let mut payload = ImportPayload {
        source_key: source.key.clone(),
        source_name: source.name.clone(),
        profile_name: chosen.name.clone(),
        ..Default::default()
    };

    for prof in target_profiles {
        let profile_dir = PathBuf::from(&prof.path);
        // Opera Stable stores `Local State` inside `profile_dir` itself rather than in its parent folder.
        let user_data_dir = if profile_dir.join("Local State").is_file() {
            profile_dir.as_path()
        } else {
            profile_dir.parent().unwrap_or(&profile_dir)
        };

        let profile_decryptor;
        let decryptor: &dyn ChromiumPasswordDecryptor = match decryptor_override {
            Some(d) => d,
            None => {
                profile_decryptor = platform_chromium_decryptor_for_dir(spec.key, user_data_dir);
                profile_decryptor.as_ref()
            }
        };

        match spec.family {
            BrowserFamily::Mozilla { with_zen_spaces } => {
                if want(ImportResourceKind::Bookmarks)
                    && prof.available_resources.contains(&ImportResourceKind::Bookmarks)
                {
                    match read_firefox_bookmarks(&profile_dir) {
                        Ok(tree) => payload.bookmarks.extend(tree),
                        Err(e) => payload.warnings.push(format!("Bookmarks ({}): {e}", prof.name)),
                    }
                }
                if want(ImportResourceKind::History) && prof.available_resources.contains(&ImportResourceKind::History)
                {
                    match read_firefox_history(&profile_dir) {
                        Ok(entries) => payload.history.extend(entries),
                        Err(e) => payload.warnings.push(format!("History ({}): {e}", prof.name)),
                    }
                }
                if want(ImportResourceKind::Passwords)
                    && prof.available_resources.contains(&ImportResourceKind::Passwords)
                {
                    match read_firefox_passwords(&profile_dir) {
                        Ok((logins, warns)) => {
                            payload.logins.extend(logins);
                            payload.warnings.extend(warns);
                        }
                        Err(e) => payload.warnings.push(format!("Passwords ({}): {e}", prof.name)),
                    }
                }
                if want(ImportResourceKind::Cookies) && prof.available_resources.contains(&ImportResourceKind::Cookies)
                {
                    match read_firefox_cookies(&profile_dir) {
                        Ok(cookies) => payload.cookies.extend(cookies),
                        Err(e) => payload.warnings.push(format!("Cookies ({}): {e}", prof.name)),
                    }
                }
                if with_zen_spaces
                    && want(ImportResourceKind::Spaces)
                    && prof.available_resources.contains(&ImportResourceKind::Spaces)
                {
                    match read_zen_spaces(&profile_dir) {
                        Ok((essentials, spaces)) => {
                            payload.essentials.extend(essentials);
                            payload.spaces.extend(spaces);
                        }
                        Err(e) => payload.warnings.push(format!("Spaces ({}): {e}", prof.name)),
                    }
                }
            }
            BrowserFamily::Chromium { sidebar } => {
                if want(ImportResourceKind::Bookmarks)
                    && prof.available_resources.contains(&ImportResourceKind::Bookmarks)
                {
                    match read_chromium_bookmarks(&profile_dir) {
                        Ok(tree) => payload.bookmarks.extend(tree),
                        Err(e) => payload.warnings.push(format!("Bookmarks ({}): {e}", prof.name)),
                    }
                }
                if want(ImportResourceKind::History) && prof.available_resources.contains(&ImportResourceKind::History)
                {
                    match read_chromium_history(&profile_dir) {
                        Ok(entries) => payload.history.extend(entries),
                        Err(e) => payload.warnings.push(format!("History ({}): {e}", prof.name)),
                    }
                }
                if want(ImportResourceKind::Passwords)
                    && prof.available_resources.contains(&ImportResourceKind::Passwords)
                {
                    match read_chromium_passwords(&profile_dir, decryptor) {
                        Ok((logins, warns)) => {
                            payload.logins.extend(logins);
                            payload.warnings.extend(warns);
                        }
                        Err(e) => payload.warnings.push(format!("Passwords ({}): {e}", prof.name)),
                    }
                }
                if let Some(sidebar) = sidebar
                    && want(ImportResourceKind::Spaces)
                    && prof.available_resources.contains(&ImportResourceKind::Spaces)
                {
                    match sidebar.read(user_data_dir, &prof.id) {
                        Ok(found) => {
                            let (favorites, spaces) = found.unwrap_or_default();
                            payload.essentials.extend(favorites);
                            payload.spaces.extend(spaces);
                        }
                        Err(e) => payload
                            .warnings
                            .push(format!("{} spaces ({}): {e}", spec.name, prof.name)),
                    }
                }
            }
        }
    }

    if bookmarks_as_pinned_folders && !payload.bookmarks.is_empty() {
        payload.bookmark_pinned_folders = bookmark_tree_to_pinned_folders(&payload.bookmarks);
    }

    Ok(payload)
}

/// Imports a standalone Netscape Bookmark HTML / Firefox bookmark JSON file, or a Password CSV file
/// (reusing [`crate::passwords::import_csv`]).
pub fn run_file_import(
    kind: ImportFileKind,
    path: &Path,
    bookmarks_as_pinned_folders: bool,
) -> Result<ImportPayload, String> {
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();

    match kind {
        ImportFileKind::BookmarksHtml => {
            let bytes = std::fs::read(path).map_err(|e| format!("could not read `{}`: {e}", path.display()))?;
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase)
                .unwrap_or_default();
            let tree = if ext == "json" || ext == "jsonlz4" || bytes.starts_with(b"mozLz40\0") {
                parse_firefox_bookmarks_json(&bytes)?
            } else {
                let html = String::from_utf8_lossy(&bytes);
                parse_bookmarks_html(&html)
            };
            let bookmark_pinned_folders = if bookmarks_as_pinned_folders && !tree.is_empty() {
                bookmark_tree_to_pinned_folders(&tree)
            } else {
                Vec::new()
            };
            Ok(ImportPayload {
                source_key: "file-bookmarks".to_string(),
                source_name: "Bookmarks File".to_string(),
                profile_name: file_name,
                bookmarks: tree,
                bookmark_pinned_folders,
                ..Default::default()
            })
        }
        ImportFileKind::PasswordsCsv => {
            let text =
                std::fs::read_to_string(path).map_err(|e| format!("could not read `{}`: {e}", path.display()))?;
            let parsed = crate::passwords::import_csv(&text)?;
            let logins = parsed
                .into_iter()
                .map(|l| ImportedLogin {
                    origin: l.origin,
                    form_action_origin: l.form_action_origin,
                    http_realm: l.http_realm,
                    username: l.username,
                    password: l.password,
                    username_field: l.username_field,
                    password_field: l.password_field,
                    time_created: l.time_created,
                    time_last_used: l.time_last_used,
                    time_password_changed: l.time_password_changed,
                    times_used: l.times_used,
                })
                .collect();
            Ok(ImportPayload {
                source_key: "file-passwords".to_string(),
                source_name: "Passwords CSV".to_string(),
                profile_name: file_name,
                logins,
                ..Default::default()
            })
        }
    }
}

/// Command descriptors registered for the browser import dialog & file importers.
///
/// Note: `import.start` and `import.set_default_browser` are already registered by
/// [`crate::onboarding::onboarding_command_descriptors`].
pub fn import_command_descriptors() -> Vec<CommandDescriptor> {
    vec![
        CommandDescriptor {
            name: "import.open".to_string(),
            title: "Import Browser Data".to_string(),
            description: "Open the browser data import dialog.".to_string(),
            arguments: vec![ArgumentSchema::new(
                "source_key",
                ArgumentType::String,
                false,
                "Optional browser key to preselect (firefox, zen, chrome, chromium, brave, chromium-edge, opera, vivaldi, arc, dia, ardia).",
            )],
        },
        CommandDescriptor {
            name: "import.close".to_string(),
            title: "Close Browser Import Dialog".to_string(),
            description: "Close the browser data import dialog.".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "import.refresh".to_string(),
            title: "Refresh Detected Browsers".to_string(),
            description: "Rescan for installed browsers and profiles to import from.".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "import.select_source".to_string(),
            title: "Select Import Source".to_string(),
            description: "Select a source browser and optional profile in the import dialog.".to_string(),
            arguments: vec![
                ArgumentSchema::new("source_key", ArgumentType::String, true, "Browser key."),
                ArgumentSchema::new(
                    "profile_id",
                    ArgumentType::String,
                    false,
                    "Profile ID within the browser.",
                ),
            ],
        },
        CommandDescriptor {
            name: "import.toggle_resource".to_string(),
            title: "Toggle Import Resource".to_string(),
            description: "Toggle a data category (bookmarks, history, passwords, spaces) in the import dialog."
                .to_string(),
            arguments: vec![
                ArgumentSchema::new(
                    "resource",
                    ArgumentType::String,
                    true,
                    "Resource key: bookmarks, history, passwords, or spaces.",
                ),
                ArgumentSchema::new("enabled", ArgumentType::Bool, true, "Include this resource in import."),
            ],
        },
        CommandDescriptor {
            name: "import.file".to_string(),
            title: "Import From File".to_string(),
            description: "Import bookmarks from an HTML/JSON file or passwords from a CSV file.".to_string(),
            arguments: vec![
                ArgumentSchema::new(
                    "kind",
                    ArgumentType::String,
                    true,
                    "File type: bookmarks_html or passwords_csv.",
                ),
                ArgumentSchema::new("path", ArgumentType::String, true, "Path to the file to import."),
            ],
        },
    ]
}

// =====================================================================================================================
// Unit tests
// =====================================================================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::browsers::{compress_mozlz4_literals, unix_secs_to_chrome_time};
    use crate::import::crypto::{LinuxChromiumCrypto, encrypt_chromium_linux_blob};
    use crate::import::sqlite::SqliteDb;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn firefox_cookies_are_read_for_the_default_context_only() {
        let dir = std::env::temp_dir().join(format!("zendia-import-cookies-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let future = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
            + 86_400;
        SqliteDb::create_for_test(
            &dir.join("cookies.sqlite"),
            &[
                "CREATE TABLE moz_cookies (id INTEGER PRIMARY KEY, originAttributes TEXT NOT NULL DEFAULT '', name TEXT, value TEXT, host TEXT, path TEXT, expiry INTEGER, lastAccessed INTEGER, creationTime INTEGER, isSecure INTEGER, isHttpOnly INTEGER, inBrowserElement INTEGER DEFAULT 0, sameSite INTEGER DEFAULT 0)",
                &format!("INSERT INTO moz_cookies (originAttributes, name, value, host, path, expiry, creationTime, isSecure, isHttpOnly, sameSite) VALUES ('', 'sid', 'abc', '.example.org', '/', {future}, 1700000000000000, 1, 1, 1)"),
                &format!("INSERT INTO moz_cookies (originAttributes, name, value, host, path, expiry, creationTime, isSecure, isHttpOnly, sameSite) VALUES ('^userContextId=2', 'work', 'x', 'example.org', '/', {future}, 0, 0, 0, 0)"),
                "INSERT INTO moz_cookies (originAttributes, name, value, host, path, expiry, creationTime, isSecure, isHttpOnly, sameSite) VALUES ('', 'old', 'y', 'example.org', '/', 1000, 0, 0, 0, 0)",
                &format!("INSERT INTO moz_cookies (originAttributes, name, value, host, path, expiry, creationTime, isSecure, isHttpOnly, sameSite) VALUES ('', 'ms', 'z', 'shop.example.org', '/cart', {}, 0, 0, 0, 2)", future * 1000),
            ],
        )
        .unwrap();
        let cookies = crate::import::browsers::read_firefox_cookies(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(cookies.len(), 2, "{cookies:?}");
        assert_eq!(cookies[0].host, ".example.org");
        assert!(cookies[0].secure && cookies[0].http_only);
        assert_eq!(cookies[0].same_site, "lax");
        assert_eq!(cookies[0].creation, 1_700_000_000);
        assert_eq!(cookies[1].name, "ms");
        assert_eq!(cookies[1].expiry, future);
        assert_eq!(cookies[1].same_site, "strict");
        assert_eq!(cookies[1].path, "/cart");
    }

    static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    fn temp_root(tag: &str) -> PathBuf {
        let id = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("zendia-import-test-{tag}-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn hex_upper(bytes: &[u8]) -> String {
        let mut s = String::with_capacity(bytes.len() * 2);
        for b in bytes {
            use std::fmt::Write;
            let _ = write!(&mut s, "{b:02X}");
        }
        s
    }

    fn create_fake_chromium_profile(root: &Path, rel_user_data: &str, profile_id: &str, v11_key: &str) {
        let user_data = root.join(rel_user_data);
        let prof = user_data.join(profile_id);
        std::fs::create_dir_all(&prof).unwrap();

        let bookmarks = r#"{
            "roots": {
                "bookmark_bar": {
                    "children": [
                        { "type": "url", "name": "Loose Top", "url": "https://loose.example.com" },
                        {
                            "type": "folder",
                            "name": "Dev Tools",
                            "children": [
                                { "type": "url", "name": "Rust", "url": "https://www.rust-lang.org/" },
                                { "type": "url", "name": "Ignored JS", "url": "javascript:alert(1)" },
                                {
                                    "type": "folder",
                                    "name": "Docs",
                                    "children": [
                                        { "type": "url", "name": "MDN", "url": "https://developer.mozilla.org/" }
                                    ]
                                }
                            ]
                        }
                    ]
                },
                "other": {
                    "children": [
                        { "type": "url", "name": "Other Site", "url": "https://other.example.org/" }
                    ]
                }
            }
        }"#;
        std::fs::write(prof.join("Bookmarks"), bookmarks).unwrap();

        let now_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let recent_chrome = unix_secs_to_chrome_time(now_secs - 3600);
        let old_chrome = unix_secs_to_chrome_time(now_secs - 200 * 86400);

        SqliteDb::create_for_test(
            &prof.join("History"),
            &[
                "CREATE TABLE urls (id INTEGER PRIMARY KEY, url LONGVARCHAR, title LONGVARCHAR, visit_count INTEGER, typed_count INTEGER, last_visit_time INTEGER, hidden INTEGER)",
                &format!(
                    "INSERT INTO urls VALUES (1, 'https://recent.example.com/', 'Recent Page', 5, 1, {recent_chrome}, 0)"
                ),
                &format!(
                    "INSERT INTO urls VALUES (2, 'https://ancient.example.com/', 'Old Page', 1, 0, {old_chrome}, 0)"
                ),
                &format!(
                    "INSERT INTO urls VALUES (3, 'https://hidden.example.com/', 'Hidden', 1, 0, {recent_chrome}, 1)"
                ),
            ],
        )
        .unwrap();

        let v10_blob = encrypt_chromium_linux_blob(b"v10", b"peanuts", b"secret-v10-pass");
        let v11_blob = encrypt_chromium_linux_blob(b"v11", v11_key.as_bytes(), b"secret-v11-pass");
        let v10_hex = hex_upper(&v10_blob);
        let v11_hex = hex_upper(&v11_blob);

        SqliteDb::create_for_test(
            &prof.join("Login Data"),
            &[
                "CREATE TABLE logins (origin_url VARCHAR, action_url VARCHAR, username_element VARCHAR, username_value VARCHAR, password_element VARCHAR, password_value BLOB, signon_realm VARCHAR, date_created INTEGER, times_used INTEGER, scheme INTEGER, blacklisted_by_user INTEGER)",
                &format!(
                    "INSERT INTO logins VALUES ('https://v10.example.com/login', 'https://v10.example.com/submit', 'user', 'alice', 'pass', X'{v10_hex}', 'https://v10.example.com/', {recent_chrome}, 3, 0, 0)"
                ),
                &format!(
                    "INSERT INTO logins VALUES ('https://v11.example.com/login', '', 'email', 'bob', 'pwd', X'{v11_hex}', 'https://v11.example.com/', {recent_chrome}, 1, 0, 0)"
                ),
                &format!(
                    "INSERT INTO logins VALUES ('https://blocked.example.com/', '', '', '', '', X'', 'https://blocked.example.com/', {recent_chrome}, 0, 0, 1)"
                ),
            ],
        )
        .unwrap();
    }

    #[test]
    fn chromium_discovery_all_profiles_and_full_import_with_v10_v11_passwords() {
        let root = temp_root("chromium");
        let v11_key = "test-keyring-secret-42";
        create_fake_chromium_profile(&root, ".config/google-chrome", "Default", v11_key);
        create_fake_chromium_profile(&root, ".config/google-chrome", "Profile 1", v11_key);

        let local_state = r#"{
            "profile": {
                "info_cache": {
                    "Default": { "name": "Personal" },
                    "Profile 1": { "name": "Work" }
                }
            }
        }"#;
        std::fs::write(root.join(".config/google-chrome/Local State"), local_state).unwrap();

        let env = ImportEnvironment::from_root(&root);
        let sources = discover_import_sources(&env);
        assert_eq!(sources.len(), 1);
        let chrome = &sources[0];
        assert_eq!(chrome.key, "chrome");
        assert_eq!(chrome.profiles.len(), 3); // Personal, Work, All profiles
        assert_eq!(chrome.profiles[2].id, ALL_PROFILES_ID);
        assert!(chrome.profiles[2].is_all_profiles);
        assert_eq!(
            chrome.available_resources,
            vec![
                ImportResourceKind::Bookmarks,
                ImportResourceKind::History,
                ImportResourceKind::Passwords
            ]
        );

        let decryptor = LinuxChromiumCrypto::with_v11_secret(Some(v11_key.as_bytes()));
        let payload = run_profile_import(
            &env,
            "chrome",
            Some("Default"),
            &[
                ImportResourceKind::Bookmarks,
                ImportResourceKind::History,
                ImportResourceKind::Passwords,
            ],
            true,
            Some(&decryptor),
        )
        .unwrap();

        // Bookmarks: 4 valid URLs (javascript: ignored).
        assert_eq!(payload.bookmarks.bookmark_count(), 4);
        // Pinned folders: ONLY the "Dev Tools" folder (loose top bookmarks excluded).
        assert_eq!(payload.bookmark_pinned_folders.len(), 1);
        match &payload.bookmark_pinned_folders[0] {
            ImportedSidebarItem::Folder {
                title,
                collapsed,
                items,
            } => {
                assert_eq!(title, "Dev Tools");
                assert!(*collapsed);
                assert_eq!(items.len(), 2); // Rust tab + Docs subfolder
            }
            _ => panic!("expected collapsed folder"),
        }

        // History: only the recent non-hidden entry (ancient >180d and hidden excluded).
        assert_eq!(payload.history.len(), 1);
        assert_eq!(payload.history[0].url, "https://recent.example.com/");
        assert_eq!(payload.history[0].visit_count, 5);

        // Passwords: both v10 and v11 decrypted; blacklisted row skipped.
        assert_eq!(payload.logins.len(), 2);
        assert_eq!(payload.logins[0].username, "alice");
        assert_eq!(payload.logins[0].password, "secret-v10-pass");
        assert_eq!(payload.logins[1].username, "bob");
        assert_eq!(payload.logins[1].password, "secret-v11-pass");

        // All profiles merges both profiles.
        let all_payload = run_profile_import(
            &env,
            "chrome",
            Some(ALL_PROFILES_ID),
            &[ImportResourceKind::Bookmarks],
            false,
            Some(&decryptor),
        )
        .unwrap();
        assert_eq!(all_payload.bookmarks.bookmark_count(), 8);
        assert!(all_payload.bookmark_pinned_folders.is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn zen_profile_import_reads_spaces_essentials_folders_and_places() {
        let root = temp_root("zen");
        let zen_base = root.join(".zen");
        let prof = zen_base.join("abc123.Default");
        std::fs::create_dir_all(&prof).unwrap();
        std::fs::write(
            zen_base.join("profiles.ini"),
            "[Profile0]\nName=Default (release)\nIsRelative=1\nPath=abc123.Default\nDefault=1\n",
        )
        .unwrap();

        let now_us = (std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64)
            * 1_000_000;
        SqliteDb::create_for_test(
            &prof.join("places.sqlite"),
            &[
                "CREATE TABLE moz_places (id INTEGER PRIMARY KEY, url LONGVARCHAR, title LONGVARCHAR, visit_count INTEGER, hidden INTEGER, last_visit_date INTEGER)",
                "CREATE TABLE moz_historyvisits (id INTEGER PRIMARY KEY, place_id INTEGER, visit_date INTEGER)",
                "CREATE TABLE moz_bookmarks (id INTEGER PRIMARY KEY, type INTEGER, fk INTEGER, parent INTEGER, position INTEGER, title LONGVARCHAR, guid TEXT, dateAdded INTEGER)",
                &format!("INSERT INTO moz_places VALUES (1, 'https://zen-browser.app/', 'Zen Browser', 9, 0, {now_us})"),
                &format!("INSERT INTO moz_historyvisits VALUES (1, 1, {now_us})"),
                "INSERT INTO moz_bookmarks VALUES (1, 2, NULL, 0, 0, '', 'root________', 0)",
                "INSERT INTO moz_bookmarks VALUES (3, 2, NULL, 1, 0, 'toolbar', 'toolbar_____', 0)",
                "INSERT INTO moz_bookmarks VALUES (10, 2, NULL, 3, 0, 'Reading', 'folder10____', 0)",
                &format!("INSERT INTO moz_bookmarks VALUES (11, 1, 1, 10, 0, 'Zen Home', 'bm11________', {now_us})"),
            ],
        )
        .unwrap();

        let session_json = r#"{
            "spaces": [
                {
                    "uuid": "sp-work",
                    "name": "Work",
                    "icon": "💼",
                    "theme": {
                        "gradientColors": [{ "c": [70, 120, 230] }],
                        "opacity": 0.45,
                        "texture": 0.25
                    }
                }
            ],
            "folders": [
                {
                    "id": "fld-1",
                    "name": "PR Reviews",
                    "workspaceId": "sp-work",
                    "collapsed": true
                }
            ],
            "tabs": [
                {
                    "zenEssential": true,
                    "entries": [{ "url": "https://mail.example.com/", "title": "Mail" }]
                },
                {
                    "pinned": true,
                    "zenWorkspace": "sp-work",
                    "groupId": "fld-1",
                    "entries": [{ "url": "https://github.com/pulls", "title": "Pull Requests" }]
                },
                {
                    "pinned": true,
                    "zenWorkspace": "sp-work",
                    "entries": [{ "url": "https://docs.example.com/", "title": "Docs" }]
                }
            ]
        }"#;
        let lz4_bytes = compress_mozlz4_literals(session_json.as_bytes());
        std::fs::write(prof.join("zen-sessions.jsonlz4"), lz4_bytes).unwrap();

        let env = ImportEnvironment::from_root(&root);
        let sources = discover_import_sources(&env);
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].key, "zen");
        assert!(sources[0].available_resources.contains(&ImportResourceKind::Spaces));

        let payload = run_profile_import(
            &env,
            "zen",
            None,
            &[
                ImportResourceKind::Bookmarks,
                ImportResourceKind::History,
                ImportResourceKind::Spaces,
            ],
            true,
            None,
        )
        .unwrap();
        assert_eq!(payload.bookmarks.bookmark_count(), 1);
        assert_eq!(payload.history.len(), 1);
        assert_eq!(payload.essentials.len(), 1);
        assert_eq!(payload.essentials[0].1, "https://mail.example.com/");
        assert_eq!(payload.spaces.len(), 1);
        assert_eq!(payload.spaces[0].name, "Work");
        assert_eq!(payload.spaces[0].icon.as_deref(), Some("💼"));
        assert_eq!(payload.spaces[0].items.len(), 2);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn arc_sidebar_import_extracts_spaces_and_favorites() {
        let root = temp_root("arc");
        let arc_root = root.join(".config/Arc/User Data");
        let prof = arc_root.join("Default");
        std::fs::create_dir_all(&prof).unwrap();
        std::fs::write(
            prof.join("Bookmarks"),
            r#"{"roots":{"bookmark_bar":{"children":[{"type":"url","name":"Arc","url":"https://arc.net/"}]}}}"#,
        )
        .unwrap();
        let sidebar = r#"{
            "sidebar": {
                "containers": [
                    { "global": {} },
                    {
                        "topAppsContainerIDs": [
                            { "default": true },
                            "top-apps"
                        ],
                        "spaces": [
                            "sp1",
                            {
                                "title": "Design",
                                "profile": { "default": true },
                                "containerIDs": ["pinned", "pin-root"]
                            }
                        ],
                        "items": [
                            "top-apps", { "id": "top-apps", "childrenIds": ["fav-1"] },
                            "fav-1", { "id": "fav-1", "data": { "tab": { "savedURL": "https://figma.com/", "savedTitle": "Figma" } } },
                            "pin-root", { "id": "pin-root", "childrenIds": ["tab-1"] },
                            "tab-1", { "id": "tab-1", "data": { "tab": { "savedURL": "https://dribbble.com/", "savedTitle": "Dribbble" } } }
                        ]
                    }
                ]
            }
        }"#;
        std::fs::write(arc_root.join("StorableSidebar.json"), sidebar).unwrap();

        let env = ImportEnvironment::from_root(&root);
        let sources = discover_import_sources(&env);
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].key, "arc");
        assert!(sources[0].available_resources.contains(&ImportResourceKind::Spaces));

        let payload = run_profile_import(
            &env,
            "arc",
            Some("Default"),
            &[ImportResourceKind::Bookmarks, ImportResourceKind::Spaces],
            false,
            None,
        )
        .unwrap();
        assert_eq!(payload.essentials.len(), 1);
        assert_eq!(payload.essentials[0].1, "https://figma.com/");
        assert_eq!(payload.spaces.len(), 1);
        assert_eq!(payload.spaces[0].name, "Design");
        assert_eq!(payload.spaces[0].items.len(), 1);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn arc_brings_names_folders_colors_and_both_forms_of_pins() {
        let root = temp_root("arc-forms");
        let arc = root.join(".config/Arc");
        for profile in ["Default", "Profile 1"] {
            let profile = arc.join("User Data").join(profile);
            std::fs::create_dir_all(&profile).unwrap();
            std::fs::write(profile.join("Bookmarks"), r#"{"roots":{}}"#).unwrap();
        }
        std::fs::write(
            arc.join("User Data/Local State"),
            r#"{"profile":{"info_cache":{"Default":{"name":"Me"},"Profile 1":{"name":"Work"}}}}"#,
        )
        .unwrap();
        let tab = |id: &str, parent: &str, renamed: Option<&str>, title: &str| {
            serde_json::json!({
                "id": id, "parentID": parent, "childrenIds": [], "title": renamed,
                "data": { "tab": { "savedURL": format!("https://{id}.example/"), "savedTitle": title } }
            })
        };
        let work = serde_json::json!({ "custom": { "_0": { "directoryBasename": "Profile 1", "machineID": "m" } } });
        let sidebar = serde_json::json!({ "sidebar": { "containers": [
            { "global": {} },
            {
                "topAppsContainerIDs": [{ "default": true }, "top", work, "top-work"],
                "spaces": [
                    "home", {
                        "id": "home", "title": "Home", "profile": { "default": true },
                        // Only the newer form.
                        "newContainerIDs": [{ "unpinned": { "_0": { "shared": {} } } }, "today", { "pinned": {} }, "pins"],
                        "customInfo": {
                            "iconType": { "emoji_v2": "🏡", "emoji": 127969 },
                            "windowTheme": { "background": { "single": { "_0": { "style": { "color": { "_0": {
                                "blendedGradient": { "_0": {
                                    "baseColors": [
                                        { "red": 1.0, "green": 0.0, "blue": 0.0, "alpha": 1.0 },
                                        { "red": 0.0, "green": 0.0, "blue": 1.0, "alpha": 1.0 }
                                    ],
                                    "modifiers": { "intensityFactor": 1.0, "noiseFactor": 0.5 }
                                } }
                            } } } } } } }
                        }
                    },
                    "job", {
                        "id": "job", "title": "Job", "profile": work,
                        // Only the older form.
                        "containerIDs": ["unpinned", "today", "pinned", "job-pins"]
                    }
                ],
                "items": [
                    "top", { "id": "top", "childrenIds": ["mail"] },
                    "mail", tab("mail", "top", None, "Mail"),
                    "top-work", { "id": "top-work", "childrenIds": ["desk"] },
                    "desk", tab("desk", "top-work", None, "Desk"),
                    "pins", { "id": "pins", "childrenIds": ["news", "folder", "split"] },
                    "news", tab("news", "pins", Some("My news"), "Example news, the newest"),
                    "folder", { "id": "folder", "parentID": "pins", "title": "Read", "childrenIds": ["inner", "a"], "data": { "list": {} } },
                    "inner", { "id": "inner", "parentID": "folder", "title": "Later", "childrenIds": ["b"], "data": { "list": {} } },
                    "a", tab("a", "folder", Some(""), "A"),
                    "b", tab("b", "inner", None, "B"),
                    "split", { "id": "split", "parentID": "pins", "childrenIds": ["left", "right"], "data": { "splitView": {} } },
                    "left", tab("left", "split", None, "Left"),
                    "right", tab("right", "split", None, "Right"),
                    "today", { "id": "today", "childrenIds": ["open"] },
                    "open", tab("open", "today", None, "Not pinned"),
                    // Without a list of its children, which are then in the order of the file.
                    "job-pins", { "id": "job-pins", "childrenIds": [] },
                    "one", tab("one", "job-pins", None, "One"),
                    "two", tab("two", "job-pins", None, "Two"),
                    "three", tab("three", "job-pins", None, "Three"),
                    "four", tab("four", "job-pins", None, "Four")
                ]
            }
        ] } });
        std::fs::write(arc.join("StorableSidebar.json"), sidebar.to_string()).unwrap();

        let env = ImportEnvironment::from_root(&root);
        let import = |profile: &str| {
            run_profile_import(&env, "arc", Some(profile), &[ImportResourceKind::Spaces], false, None).unwrap()
        };
        let page = |title: &str, host: &str| ImportedSidebarItem::Tab {
            title: title.to_string(),
            url: format!("https://{host}.example/"),
        };
        let folder = |title: &str, items: Vec<ImportedSidebarItem>| ImportedSidebarItem::Folder {
            title: title.to_string(),
            collapsed: true,
            items,
        };

        let home = import("Default");
        assert_eq!(
            home.essentials,
            [("Mail".to_string(), "https://mail.example/".to_string())]
        );
        assert_eq!(home.spaces.len(), 1);
        assert_eq!(home.spaces[0].name, "Home");
        assert_eq!(home.spaces[0].icon.as_deref(), Some("🏡"));
        let theme = home.spaces[0].theme.as_ref().unwrap();
        assert_eq!(theme.colors, [[255, 0, 0], [0, 0, 255]]);
        assert_eq!(theme.texture, 0.5);
        assert_eq!(
            home.spaces[0].items,
            [
                page("My news", "news"),
                folder("Read", vec![folder("Later", vec![page("B", "b")]), page("A", "a")]),
                page("Left", "left"),
                page("Right", "right"),
            ]
        );

        let job = import("Profile 1");
        assert_eq!(job.essentials.len(), 1);
        assert_eq!(job.spaces.len(), 1);
        assert_eq!(
            job.spaces[0].items,
            [
                page("One", "one"),
                page("Two", "two"),
                page("Three", "three"),
                page("Four", "four")
            ]
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ardia_brings_its_bookmarks_tiles_and_spaces() {
        let root = temp_root("ardia");
        // The two places on Linux: Chromium's data in the config folder, the session in the data folder.
        let profile = root.join(".config/ardia/Default");
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::write(
            profile.join("Bookmarks"),
            r#"{"roots":{"bookmark_bar":{"children":[{"type":"url","name":"Ardia","url":"https://ardia.dev/"}]}}}"#,
        )
        .unwrap();
        let session = root.join(".local/share/ardia-gpui");
        std::fs::create_dir_all(&session).unwrap();
        std::fs::write(
            session.join("session.json"),
            r##"{"profiles":{"default":{"id":"default","name":"Home","color":"blue"}},"profileOrder":["default"],
                "windows":[{"id":"w","tabIds":["a","b"]}],"windowOrder":["w"],"groups":[],"tabs":[
                {"id":"a","profileId":"default","url":"https://mail.example.com/","title":"Mail","pin":{"as":"tile"}},
                {"id":"b","profileId":"default","url":"https://docs.example.com/","title":"Docs","pin":{"as":"row"}}]}"##,
        )
        .unwrap();

        let env = ImportEnvironment::from_root(&root);
        let sources = discover_import_sources(&env);
        assert_eq!(sources.len(), 1);
        assert_eq!((sources[0].key.as_str(), sources[0].name.as_str()), ("ardia", "Ardia"));
        assert_eq!(sources[0].profiles[0].name, "Home");
        assert_eq!(
            sources[0].available_resources,
            [ImportResourceKind::Bookmarks, ImportResourceKind::Spaces]
        );

        let payload = run_profile_import(&env, "ardia", None, &[], false, None).unwrap();
        assert_eq!(payload.bookmarks.toolbar.len(), 1);
        assert_eq!(payload.essentials[0].1, "https://mail.example.com/");
        assert_eq!(payload.spaces.len(), 1);
        assert_eq!(payload.spaces[0].items.len(), 1);
        assert!(payload.warnings.is_empty(), "{:?}", payload.warnings);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn bookmark_pinned_folder_conversion_enforces_250_tab_cap_and_depth_5_flatten() {
        let mut deep = ImportedBookmarkNode::Folder {
            title: "Level 7".to_string(),
            children: vec![ImportedBookmarkNode::Bookmark {
                title: "Deep Link".to_string(),
                url: "https://deep.example.com/".to_string(),
                created_at_unix: 0,
            }],
        };
        for level in (1..=6).rev() {
            deep = ImportedBookmarkNode::Folder {
                title: format!("Level {level}"),
                children: vec![deep],
            };
        }
        let mut many_children = Vec::new();
        for i in 0..300 {
            many_children.push(ImportedBookmarkNode::Bookmark {
                title: format!("Tab {i}"),
                url: format!("https://example.com/{i}"),
                created_at_unix: 0,
            });
        }
        let tree = ImportedBookmarkTree {
            toolbar: vec![
                ImportedBookmarkNode::Bookmark {
                    title: "Loose".to_string(),
                    url: "https://loose.example.com/".to_string(),
                    created_at_unix: 0,
                },
                deep,
                ImportedBookmarkNode::Folder {
                    title: "Bulk".to_string(),
                    children: many_children,
                },
            ],
            menu: Vec::new(),
            other: Vec::new(),
        };

        let items = bookmark_tree_to_pinned_folders(&tree);
        assert_eq!(items.len(), 2); // Loose excluded; Deep + Bulk included.

        fn max_folder_depth(items: &[ImportedSidebarItem]) -> usize {
            items
                .iter()
                .map(|i| match i {
                    ImportedSidebarItem::Tab { .. } => 0,
                    ImportedSidebarItem::Folder { items, .. } => 1 + max_folder_depth(items),
                })
                .max()
                .unwrap_or(0)
        }
        fn count_tabs(items: &[ImportedSidebarItem]) -> usize {
            items
                .iter()
                .map(|i| match i {
                    ImportedSidebarItem::Tab { .. } => 1,
                    ImportedSidebarItem::Folder { items, .. } => count_tabs(items),
                })
                .sum()
        }
        assert!(max_folder_depth(&items) <= MAX_SUBFOLDER_DEPTH);
        assert_eq!(count_tabs(&items), MAX_PINNED_TABS_FROM_BOOKMARKS);
    }

    #[test]
    fn file_imports_parse_netscape_html_and_passwords_csv() {
        let root = temp_root("files");
        let html_path = root.join("bookmarks.html");
        std::fs::write(
            &html_path,
            r#"<!DOCTYPE NETSCAPE-Bookmark-file-1>
<DL><p>
  <DT><H3 PERSONAL_TOOLBAR_FOLDER="true">Bookmarks Toolbar</H3>
  <DL><p>
    <DT><H3>News</H3>
    <DL><p>
      <DT><A HREF="https://news.ycombinator.com/">HN</A>
    </DL><p>
    <DT><A HREF="https://example.com/">Example</A>
  </DL><p>
</DL><p>"#,
        )
        .unwrap();

        let bm_payload = run_file_import(ImportFileKind::BookmarksHtml, &html_path, true).unwrap();
        assert_eq!(bm_payload.bookmarks.bookmark_count(), 2);
        assert_eq!(bm_payload.bookmark_pinned_folders.len(), 1);

        let csv_path = root.join("passwords.csv");
        std::fs::write(
            &csv_path,
            "url,username,password\nhttps://github.com,octocat,hunter2\nhttps://gitlab.com,tanuki,s3cr3t\n",
        )
        .unwrap();
        let pw_payload = run_file_import(ImportFileKind::PasswordsCsv, &csv_path, false).unwrap();
        assert_eq!(pw_payload.logins.len(), 2);
        assert_eq!(pw_payload.logins[0].username, "octocat");
        assert_eq!(pw_payload.logins[0].password, "hunter2");

        let _ = std::fs::remove_dir_all(&root);
    }
}
