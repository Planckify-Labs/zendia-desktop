/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Menu contribution builders, contribution merging/ordering, Ladybird-compatible page context menus, select dropdown
//! data, and About Zendia metadata.
//!
//! All types and functions here are pure data and independent of any UI toolkit.

use crate::contributions::{ContributionId, ContributionSource, MenuEntry, MenuEntryKind, MenuLocation};
use crate::model::{BrowserModel, ChatSite, ChatSiteId, FolderId, SpaceId, TabId, TabKind};
use std::collections::{BTreeMap, BTreeSet};
use zendia_keymap::{KeyModifiers, KeyTable};

/// Built-in widget identifier for the App Menu's zoom controls row (`- 100% + | fullscreen`).
pub const ZOOM_CONTROLS_WIDGET_ID: &str = "zendia.zoom_controls";

/// Built-in contribution ID for the App Menu's Vim mode switch row.
pub const APP_MENU_VIM_MODE_ID: &str = "zendia.app.vim_mode";

/// Preferred top-level group order for the application menu.
pub const APP_MENU_GROUPS: &[&str] = &["new", "library", "page", "zoom", "tools", "quit"];

/// Preferred top-level group order for the tab context menu.
pub const TAB_CONTEXT_GROUPS: &[&str] = &["zendia_ask", "organize", "tab_state", "manage", "close", "routing"];

/// Preferred top-level group order for the folder context menu.
pub const FOLDER_CONTEXT_GROUPS: &[&str] = &["edit", "organize", "danger"];

/// Preferred top-level group order for the space context menu.
pub const SPACE_CONTEXT_GROUPS: &[&str] = &["switch", "tabs", "manage"];

/// Preferred group order for contributed page context menu items.
pub const PAGE_CONTEXT_GROUPS: &[&str] = &["zendia"];

/// A single link shown in the About Zendia dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AboutLink {
    pub label: &'static str,
    pub url: &'static str,
}

/// Sentinel URL for the About dialog's inline Licenses viewer (`About → Licenses`).
pub const ABOUT_LICENSES_ACTION_URL: &str = "zendia:licenses";

/// License attribution entry displayed in the About → Licenses view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThirdPartyLicense {
    pub name: &'static str,
    pub license: &'static str,
    pub copyright: &'static str,
    pub url: &'static str,
    pub notice: &'static str,
}

/// Software licenses and third-party notices bundled with Zendia (shown in About → Licenses).
pub const THIRD_PARTY_LICENSES: &[ThirdPartyLicense] = &[
    ThirdPartyLicense {
        name: "Zendia",
        license: "BSD-2-Clause",
        copyright: "Copyright (c) 2026-present, the Zendia developers.",
        url: "https://github.com/Planckify-Labs/zendia-desktop/blob/main/Zendia/LICENSE",
        notice: "Redistribution and use in source and binary forms, with or without modification, are permitted under the 2-Clause BSD License.",
    },
    ThirdPartyLicense {
        name: "Mozilla Readability (Readability.js, Readability-readerable.js)",
        license: "Apache-2.0",
        copyright: "Copyright (c) 2010 Arc90 Inc; Mozilla Foundation and contributors.",
        url: "https://github.com/mozilla/readability",
        notice: "Vendored unmodified in Zendia/Vendor/readability/ and licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Based on Arc90's readability.js (1.7.1).",
    },
    ThirdPartyLicense {
        name: "Ladybird",
        license: "BSD-2-Clause",
        copyright: "Copyright (c) the Ladybird developers.",
        url: "https://ladybird.org",
        notice: "Web browser engine and supporting libraries licensed under the 2-Clause BSD License.",
    },
    ThirdPartyLicense {
        name: "glisse",
        license: "MIT",
        copyright: "Copyright (c) Kelvin Zhang.",
        url: "https://github.com/0kzh/glisse",
        notice: "Liquid Glass shader and motion reference ported to Freya under the MIT License.",
    },
    ThirdPartyLicense {
        name: "flag-icons",
        license: "MIT",
        copyright: "Copyright (c) Panayiotis Lipiridis.",
        url: "https://github.com/lipis/flag-icons",
        notice: "Country flag SVGs (v7.6.0) bundled in Zendia/Base/res/flags/ under the MIT License.",
    },
    ThirdPartyLicense {
        name: "Geist Font",
        license: "SIL OFL 1.1",
        copyright: "Copyright (c) Vercel Inc.",
        url: "https://vercel.com/font",
        notice: "Typeface licensed under the SIL Open Font License, Version 1.1.",
    },
    ThirdPartyLicense {
        name: "RustCrypto (aes, aes-gcm, cbc, hkdf, hmac, p256, sha2)",
        license: "MIT OR Apache-2.0",
        copyright: "Copyright (c) RustCrypto Developers.",
        url: "https://github.com/RustCrypto",
        notice: "Pure-Rust cryptographic primitives used by zendia-sync-server for Firefox Accounts JWE, Sync 1.5 BSO encryption, Hawk, and Web Push Send Tab encryption.",
    },
];

/// Current update-check status rendered in the About Zendia dialog (`#zen-about-update`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum AboutUpdateStatus {
    /// Updater is unavailable; section stays hidden.
    Hidden,
    /// Never checked yet; shows a "Check for updates" button.
    NeverChecked,
    /// Actively checking for updates.
    Checking,
    /// Current version is up to date.
    #[default]
    UpToDate,
    /// A newer version is available to download and install.
    Available { version: String },
    /// Downloading the update package with formatted transfer progress (e.g. `"12.3 of 90.1 MB"`).
    Downloading { transfer: String },
    /// Staging / applying the downloaded update.
    Applying,
    /// Update is ready; shows a primary "Restart to update" button.
    ReadyForRestart,
    /// Restarting to complete the update.
    Restarting,
    /// Checking or downloading failed; shows warning icon and retry or manual download action.
    Failed { message: String, retryable: bool },
    /// Updates are blocked by system/policy/another instance.
    Blocked {
        message: String,
        learn_more_url: Option<String>,
    },
}

impl AboutUpdateStatus {
    /// Parses a named status preset (for commands, settings, and gallery previews).
    pub fn from_preset(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "hidden" => Some(Self::Hidden),
            "never-checked" | "never_checked" => Some(Self::NeverChecked),
            "checking" => Some(Self::Checking),
            "up-to-date" | "up_to_date" => Some(Self::UpToDate),
            "available" => Some(Self::Available {
                version: "0.2.0".to_string(),
            }),
            "downloading" => Some(Self::Downloading {
                transfer: "18.4 of 64.0 MB".to_string(),
            }),
            "applying" => Some(Self::Applying),
            "ready" | "ready-for-restart" | "ready_for_restart" => Some(Self::ReadyForRestart),
            "restarting" => Some(Self::Restarting),
            "failed" => Some(Self::Failed {
                message: "Could not check for updates".to_string(),
                retryable: true,
            }),
            "blocked" => Some(Self::Blocked {
                message: "Updates are disabled by your organization".to_string(),
                learn_more_url: None,
            }),
            _ => None,
        }
    }

    pub fn preset_name(&self) -> &'static str {
        match self {
            Self::Hidden => "hidden",
            Self::NeverChecked => "never-checked",
            Self::Checking => "checking",
            Self::UpToDate => "up-to-date",
            Self::Available { .. } => "available",
            Self::Downloading { .. } => "downloading",
            Self::Applying => "applying",
            Self::ReadyForRestart => "ready",
            Self::Restarting => "restarting",
            Self::Failed { .. } => "failed",
            Self::Blocked { .. } => "blocked",
        }
    }
}

/// Core-owned metadata rendered by the About Zendia dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AboutInfo {
    pub app_name: &'static str,
    pub version: &'static str,
    pub architecture: &'static str,
    pub engine_line: &'static str,
    pub community_prefix: &'static str,
    pub community_link_label: &'static str,
    pub community_link_url: &'static str,
    pub community_suffix: &'static str,
    pub primary_links: &'static [AboutLink],
    pub legal_links: &'static [AboutLink],
}

impl AboutInfo {
    /// Formatted version line shown below the application name (e.g. `Version 0.1.0 (64-bit)`).
    pub fn version_line(&self) -> String {
        format!("Version {} ({})", self.version, self.architecture)
    }

    /// Plain text copied to the clipboard when the user clicks the version badge.
    pub fn clipboard_version(&self) -> String {
        format!(
            "{} {} ({}; {})",
            self.app_name, self.version, self.architecture, self.engine_line
        )
    }
}

const ABOUT_PRIMARY_LINKS: &[AboutLink] = &[
    AboutLink {
        label: "What's new",
        url: "https://github.com/Planckify-Labs/zendia-desktop/releases",
    },
    AboutLink {
        label: "Donate",
        url: "https://github.com/sponsors/Planckify-Labs",
    },
    AboutLink {
        label: "Report an issue",
        url: "https://github.com/Planckify-Labs/zendia-desktop/issues",
    },
];

const ABOUT_LEGAL_LINKS: &[AboutLink] = &[
    AboutLink {
        label: "Licenses",
        url: ABOUT_LICENSES_ACTION_URL,
    },
    AboutLink {
        label: "Your rights",
        url: "about:version",
    },
    AboutLink {
        label: "Privacy",
        url: "https://github.com/Planckify-Labs/zendia-desktop/blob/main/Zendia/Documentation/Privacy.md",
    },
];

/// Returns the metadata displayed by the About Zendia dialog.
pub fn about_info() -> AboutInfo {
    let architecture = if cfg!(target_pointer_width = "64") {
        "64-bit"
    } else {
        "32-bit"
    };
    AboutInfo {
        app_name: "Zendia",
        version: env!("CARGO_PKG_VERSION"),
        architecture,
        engine_line: "Based on Ladybird",
        community_prefix: "Zendia is free and open source, built on Ladybird by a ",
        community_link_label: "community of contributors",
        community_link_url: "https://github.com/Planckify-Labs/zendia-desktop",
        community_suffix: ".",
        primary_links: ABOUT_PRIMARY_LINKS,
        legal_links: ABOUT_LEGAL_LINKS,
    }
}

/// Resolved entries for the sidebar bottom `+` button's Create New popup (`#zenCreateNewPopup`).
pub fn builtin_create_new_menu_items(key_table: Option<&KeyTable>) -> Vec<ResolvedMenuItem> {
    let hint = |cmd: &str| key_table.and_then(|t| shortcut_hint_from_table(t, cmd, &[]));
    vec![
        ResolvedMenuItem {
            icon: Some("new-space".to_string()),
            shortcut_hint: hint("space.create_form.open"),
            ..ResolvedMenuItem::action("zendia.create.space", "New Space", "space.create_form.open")
        },
        ResolvedMenuItem {
            icon: Some("new-folder".to_string()),
            shortcut_hint: hint("folder.create"),
            ..ResolvedMenuItem::action("zendia.create.folder", "New Folder", "folder.create")
        },
        ResolvedMenuItem::separator("zendia.create.sep"),
        ResolvedMenuItem {
            icon: Some("split".to_string()),
            shortcut_hint: hint("split.new_empty"),
            ..ResolvedMenuItem::action("zendia.create.split", "New Empty Split", "split.new_empty")
        },
        ResolvedMenuItem {
            icon: Some("new-tab".to_string()),
            shortcut_hint: hint("tab.new"),
            ..ResolvedMenuItem::action("zendia.create.tab", "New Tab", "tab.new")
        },
    ]
}

/// A resolved menu entry ready for a UI view to draw (with separators inserted and submenus nested).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedMenuItem {
    pub id: ContributionId,
    pub label: String,
    pub icon: Option<String>,
    pub command: String,
    pub command_args: Vec<(String, String)>,
    pub shortcut_hint: Option<String>,
    pub badge: Option<String>,
    pub kind: MenuEntryKind,
    pub enabled: bool,
    pub keeps_menu_open: bool,
    pub children: Vec<ResolvedMenuItem>,
}

impl ResolvedMenuItem {
    pub fn separator(id: impl Into<String>) -> Self {
        Self {
            id: ContributionId::new(id),
            label: String::new(),
            icon: None,
            command: String::new(),
            command_args: Vec::new(),
            shortcut_hint: None,
            badge: None,
            kind: MenuEntryKind::Separator,
            enabled: false,
            keeps_menu_open: false,
            children: Vec::new(),
        }
    }

    pub fn action(id: impl Into<String>, label: impl Into<String>, command: impl Into<String>) -> Self {
        Self {
            id: ContributionId::new(id),
            label: label.into(),
            icon: None,
            command: command.into(),
            command_args: Vec::new(),
            shortcut_hint: None,
            badge: None,
            kind: MenuEntryKind::Action,
            enabled: true,
            keeps_menu_open: false,
            children: Vec::new(),
        }
    }

    pub fn with_arg(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.command_args.push((key.into(), value.into()));
        self
    }

    pub fn with_icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    pub fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn with_kind(mut self, kind: MenuEntryKind) -> Self {
        self.kind = kind;
        self
    }

    pub fn with_shortcut(mut self, shortcut: Option<String>) -> Self {
        self.shortcut_hint = shortcut;
        self
    }

    pub fn is_separator(&self) -> bool {
        matches!(self.kind, MenuEntryKind::Separator)
    }

    pub fn is_submenu(&self) -> bool {
        matches!(self.kind, MenuEntryKind::Submenu)
    }
}

/// Looks up the best human-readable shortcut hint for `(command, args)` in `key_table`.
///
/// Prefers bindings whose arguments match `command_args` exactly (for commands like `library.open` with
/// `section=downloads`) and prefers Ctrl/Alt shortcuts on Linux/Windows (Super on macOS).
pub fn shortcut_hint_from_table(
    key_table: &KeyTable,
    command: &str,
    command_args: &[(String, String)],
) -> Option<String> {
    if command.is_empty() {
        return None;
    }

    let prefer_super = cfg!(target_os = "macos");
    let mut best_exact: Option<(bool, String)> = None;
    let mut best_fallback: Option<(bool, String)> = None;

    for binding in key_table.bindings() {
        if binding.invocation.command != command {
            continue;
        }
        let is_super = binding
            .keys
            .strokes()
            .first()
            .is_some_and(|stroke| stroke.modifiers.contains(KeyModifiers::SUPER));
        let preferred_platform = is_super == prefer_super;
        let display = binding.keys.display_human();

        let args_match = binding.invocation.args.len() == command_args.len()
            && command_args.iter().all(|(key, value)| {
                binding
                    .invocation
                    .args
                    .get(key)
                    .is_some_and(|bound| bound.to_arg_string() == *value)
            });

        if args_match {
            if preferred_platform {
                return Some(display);
            }
            if best_exact.is_none() {
                best_exact = Some((preferred_platform, display));
            }
        } else if command_args.is_empty()
            && best_fallback
                .as_ref()
                .is_none_or(|(pref, _)| !*pref && preferred_platform)
        {
            best_fallback = Some((preferred_platform, display));
        }
    }

    best_exact.or(best_fallback).map(|(_, hint)| hint)
}

/// Resolves all contributed [`MenuEntry`] items for `location` into a grouped, ordered, nested menu tree.
///
/// Groups listed in `group_order` appear first in that order; any additional groups contributed by
/// extensions follow in deterministic alphabetical order. Separators are inserted between non-empty groups and
/// collapsed so no leading, trailing, or consecutive separators are ever emitted.
pub fn resolve_contributed_menu(
    entries: &[MenuEntry],
    location: MenuLocation,
    key_table: Option<&KeyTable>,
    group_order: &[&str],
) -> Vec<ResolvedMenuItem> {
    let scoped: Vec<&MenuEntry> = entries.iter().filter(|entry| entry.location == location).collect();
    resolve_menu_level(&scoped, None, key_table, group_order, 0)
}

fn resolve_menu_level(
    scoped: &[&MenuEntry],
    parent: Option<&ContributionId>,
    key_table: Option<&KeyTable>,
    group_order: &[&str],
    depth: usize,
) -> Vec<ResolvedMenuItem> {
    if depth > 4 {
        return Vec::new();
    }

    let level_entries: Vec<&MenuEntry> = scoped
        .iter()
        .copied()
        .filter(|entry| entry.parent.as_ref() == parent)
        .collect();
    if level_entries.is_empty() {
        return Vec::new();
    }

    let mut ordered_groups: Vec<String> = Vec::new();
    let mut seen_groups: BTreeSet<String> = BTreeSet::new();

    for &group in group_order {
        if level_entries.iter().any(|entry| entry.group == group) {
            ordered_groups.push(group.to_string());
            seen_groups.insert(group.to_string());
        }
    }
    // Groups the caller did not order come by their first entry's order, then by name.
    let mut extra_groups: BTreeMap<&str, i32> = BTreeMap::new();
    for entry in &level_entries {
        if !seen_groups.contains(&entry.group) {
            let first = extra_groups.entry(entry.group.as_str()).or_insert(entry.order);
            *first = (*first).min(entry.order);
        }
    }
    let mut extra_groups: Vec<(&str, i32)> = extra_groups.into_iter().collect();
    extra_groups.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(b.0)));
    for (group, _) in extra_groups {
        ordered_groups.push(group.to_string());
    }

    let mut items = Vec::new();
    for (group_index, group_name) in ordered_groups.iter().enumerate() {
        let mut group_entries: Vec<&MenuEntry> = level_entries
            .iter()
            .copied()
            .filter(|entry| entry.group == *group_name)
            .collect();
        group_entries.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.id.cmp(&b.id)));

        if group_entries.is_empty() {
            continue;
        }
        if !items.is_empty() {
            items.push(ResolvedMenuItem::separator(format!(
                "sep.{}.{group_index}.{group_name}",
                parent.map_or("root", ContributionId::as_str)
            )));
        }

        for entry in group_entries {
            let children = if matches!(entry.kind, MenuEntryKind::Submenu) {
                resolve_menu_level(scoped, Some(&entry.id), key_table, &[], depth + 1)
            } else {
                Vec::new()
            };
            let shortcut_hint = key_table
                .and_then(|table| shortcut_hint_from_table(table, &entry.command, &entry.command_args))
                .or_else(|| entry.shortcut_hint.clone());
            items.push(ResolvedMenuItem {
                id: entry.id.clone(),
                label: entry.label.clone(),
                icon: entry.icon.clone(),
                command: entry.command.clone(),
                command_args: entry.command_args.clone(),
                shortcut_hint,
                badge: entry.badge.clone(),
                kind: entry.kind.clone(),
                enabled: entry.enabled,
                keeps_menu_open: entry.keeps_menu_open,
                children,
            });
        }
    }

    collapse_separators(items)
}

fn collapse_separators(items: Vec<ResolvedMenuItem>) -> Vec<ResolvedMenuItem> {
    let mut out: Vec<ResolvedMenuItem> = Vec::with_capacity(items.len());
    for item in items {
        if item.is_separator() && (out.is_empty() || out.last().is_some_and(ResolvedMenuItem::is_separator)) {
            continue;
        }
        out.push(item);
    }
    while out.last().is_some_and(ResolvedMenuItem::is_separator) {
        out.pop();
    }
    out
}

fn menu_entry(
    id: &str,
    location: MenuLocation,
    label: &str,
    icon: Option<&str>,
    command: &str,
    group: &str,
    order: i32,
) -> MenuEntry {
    MenuEntry {
        id: ContributionId::new(id),
        location,
        label: label.to_string(),
        icon: icon.map(str::to_string),
        command: command.to_string(),
        command_args: Vec::new(),
        shortcut_hint: None,
        group: group.to_string(),
        order,
        enabled: true,
        source: ContributionSource::BuiltIn,
        parent: None,
        kind: MenuEntryKind::Action,
        badge: None,
        keeps_menu_open: false,
    }
}

fn submenu_entry(
    id: &str,
    location: MenuLocation,
    label: &str,
    icon: Option<&str>,
    group: &str,
    order: i32,
) -> MenuEntry {
    MenuEntry {
        kind: MenuEntryKind::Submenu,
        keeps_menu_open: true,
        ..menu_entry(id, location, label, icon, "", group, order)
    }
}

#[allow(clippy::too_many_arguments)]
fn child_entry(
    id: &str,
    parent: &str,
    location: MenuLocation,
    label: &str,
    icon: Option<&str>,
    command: &str,
    group: &str,
    order: i32,
) -> MenuEntry {
    MenuEntry {
        parent: Some(ContributionId::new(parent)),
        ..menu_entry(id, location, label, icon, command, group, order)
    }
}

/// Built-in application menu contributions matching Zendia's menu layout (without Firefox account sync).
///
/// Icons follow IconGuide.md section 5 (macOS 27 took back Tahoe's icon on every item): only the library group
/// (places: history, bookmarks, downloads, passwords, extensions) and the settings group carry icons, a whole group
/// or none of it; the new-window group, generic page commands, More Tools, Help, Quit and the submenus have none.
pub fn builtin_app_menu_entries(vim_mode_enabled: bool) -> Vec<MenuEntry> {
    let loc = MenuLocation::AppMenu;
    let mut entries = vec![
        // Group: new
        MenuEntry {
            shortcut_hint: Some("Ctrl+T".to_string()),
            ..menu_entry(
                "zendia.app.new_tab",
                loc,
                "New Tab",
                Some("new-tab"),
                "tab.new",
                "new",
                10,
            )
        },
        menu_entry(
            "zendia.app.new_window",
            loc,
            "New Window",
            Some("new-window"),
            "window.new",
            "new",
            20,
        ),
        menu_entry(
            "zendia.app.new_blank_window",
            loc,
            "New Blank Window",
            Some("window"),
            "window.new_blank",
            "new",
            30,
        ),
        menu_entry(
            "zendia.app.new_private_window",
            loc,
            "New Private Window",
            Some("private-window"),
            "window.new_private",
            "new",
            40,
        ),
        MenuEntry {
            keeps_menu_open: true,
            ..menu_entry(
                "zendia.app.new_profile",
                loc,
                "New Profile",
                Some("account"),
                "profiles.new",
                "new",
                50,
            )
        },
        // Group: library
        submenu_entry("zendia.app.history", loc, "History", Some("history"), "library", 10),
        submenu_entry(
            "zendia.app.bookmarks",
            loc,
            "Bookmarks",
            Some("bookmark"),
            "library",
            20,
        ),
        MenuEntry {
            command_args: vec![("section".to_string(), "downloads".to_string())],
            ..menu_entry(
                "zendia.app.downloads",
                loc,
                "Downloads",
                Some("downloads"),
                "library.open",
                "library",
                30,
            )
        },
        menu_entry(
            "zendia.app.passwords",
            loc,
            "Passwords",
            Some("key"),
            "passwords.open",
            "library",
            40,
        ),
        menu_entry(
            "zendia.app.extensions",
            loc,
            "Extensions and Themes",
            Some("extension"),
            "extensions.open",
            "library",
            50,
        ),
        // Group: page
        menu_entry(
            "zendia.app.print",
            loc,
            "Print...",
            Some("print"),
            "page.print",
            "page",
            10,
        ),
        menu_entry(
            "zendia.app.save_page",
            loc,
            "Save Page As...",
            Some("save"),
            "page.save",
            "page",
            20,
        ),
        menu_entry(
            "zendia.app.find",
            loc,
            "Find in Page...",
            Some("find-in-page"),
            "page.find",
            "page",
            30,
        ),
        // Group: zoom
        MenuEntry {
            kind: MenuEntryKind::Widget {
                widget_id: ZOOM_CONTROLS_WIDGET_ID.to_string(),
            },
            keeps_menu_open: true,
            ..menu_entry("zendia.app.zoom", loc, "Zoom", None, "", "zoom", 10)
        },
        // Group: tools
        MenuEntry {
            command_args: vec![("enabled".to_string(), (!vim_mode_enabled).to_string())],
            kind: MenuEntryKind::Toggle {
                checked: vim_mode_enabled,
            },
            keeps_menu_open: true,
            ..menu_entry(
                APP_MENU_VIM_MODE_ID,
                loc,
                "Vim mode",
                Some("keyboard"),
                "vim.set_enabled",
                "tools",
                10,
            )
        },
        menu_entry(
            "zendia.app.settings",
            loc,
            "Settings",
            Some("settings"),
            "settings.open",
            "tools",
            20,
        ),
        submenu_entry("zendia.app.more_tools", loc, "More Tools", Some("tool"), "tools", 30),
        submenu_entry("zendia.app.help", loc, "Help and Report", Some("help"), "tools", 40),
        // Group: quit
        menu_entry("zendia.app.quit", loc, "Quit", Some("quit"), "app.quit", "quit", 10),
    ];

    // History submenu items
    entries.extend([
        child_entry(
            "zendia.app.history.recently_closed",
            "zendia.app.history",
            loc,
            "Reopen Closed Tab",
            Some("put-back"),
            "tab.reopen_closed",
            "actions",
            10,
        ),
        MenuEntry {
            parent: Some(ContributionId::new("zendia.app.history")),
            ..submenu_entry(
                "zendia.app.history.recently_closed_windows",
                loc,
                "Recently Closed Windows",
                Some("window"),
                "actions",
                12,
            )
        },
        child_entry(
            "zendia.app.history.restore_session",
            "zendia.app.history",
            loc,
            "Restore Previous Session",
            Some("restore"),
            "session.restore",
            "actions",
            15,
        ),
        child_entry(
            "zendia.app.synced_tabs",
            "zendia.app.history",
            loc,
            "Synced Tabs",
            Some("synced-tabs"),
            "synced_tabs.open",
            "manage",
            25,
        ),
        child_entry(
            "zendia.app.history.clear",
            "zendia.app.history",
            loc,
            "Clear Recent History\u{2026}",
            None,
            "privacy.clear_history.open",
            "clear",
            20,
        ),
        MenuEntry {
            command_args: vec![("section".to_string(), "history".to_string())],
            ..child_entry(
                "zendia.app.history.manage",
                "zendia.app.history",
                loc,
                "Show All History",
                Some("library"),
                "library.open",
                "manage",
                30,
            )
        },
    ]);

    // Bookmarks submenu sample items
    entries.extend([
        child_entry(
            "zendia.app.bookmarks.add",
            "zendia.app.bookmarks",
            loc,
            "Bookmark Current Tab",
            None,
            "site.bookmark.edit",
            "actions",
            10,
        ),
        MenuEntry {
            command_args: vec![("section".to_string(), "bookmarks".to_string())],
            ..child_entry(
                "zendia.app.bookmarks.manage",
                "zendia.app.bookmarks",
                loc,
                "Manage Bookmarks",
                None,
                "library.open",
                "actions",
                20,
            )
        },
    ]);

    // More Tools submenu items. Page tools and Developer live here so the main menu keeps its height (Vim mode and
    // Settings stay in view, no scrolling).
    entries.extend([
        child_entry(
            "zendia.app.translate_page",
            "zendia.app.more_tools",
            loc,
            "Translate Page…",
            None,
            "translation.panel.open",
            "page",
            5,
        ),
        MenuEntry {
            parent: Some(ContributionId::new("zendia.app.more_tools")),
            ..submenu_entry("zendia.app.developer", loc, "Developer", None, "dev", 50)
        },
        child_entry(
            "zendia.app.more_tools.devtools",
            "zendia.app.more_tools",
            loc,
            "Developer Tools",
            None,
            "devtools.dock.toggle",
            "dev",
            10,
        ),
        child_entry(
            "zendia.app.more_tools.view_source",
            "zendia.app.more_tools",
            loc,
            "View Page Source",
            None,
            "page.view_source",
            "dev",
            20,
        ),
        child_entry(
            "zendia.app.more_tools.task_manager",
            "zendia.app.more_tools",
            loc,
            "Task Manager",
            None,
            "task_manager.open",
            "dev",
            30,
        ),
        child_entry(
            "zendia.app.more_tools.customize",
            "zendia.app.more_tools",
            loc,
            "Customize Toolbar...",
            None,
            "toolbar.customize",
            "ui",
            40,
        ),
    ]);

    // Developer submenu items (Ladybird upstream Inspect + Debug menus)
    entries.extend([
        MenuEntry {
            kind: MenuEntryKind::Checkable { checked: false },
            ..child_entry(
                "zendia.app.developer.dock",
                "zendia.app.developer",
                loc,
                "Docked Developer Tools",
                None,
                "devtools.dock.toggle",
                "1_tools",
                5,
            )
        },
        MenuEntry {
            kind: MenuEntryKind::Checkable { checked: false },
            ..child_entry(
                "zendia.app.developer.devtools",
                "zendia.app.developer",
                loc,
                "Enable DevTools Server",
                None,
                "devtools.toggle",
                "1_tools",
                10,
            )
        },
        child_entry(
            "zendia.app.developer.launch_client",
            "zendia.app.developer",
            loc,
            "Launch External Firefox DevTools",
            None,
            "devtools.launch_client",
            "1_tools",
            15,
        ),
        child_entry(
            "zendia.app.developer.task_manager",
            "zendia.app.developer",
            loc,
            "Task Manager",
            None,
            "task_manager.open",
            "1_tools",
            20,
        ),
        child_entry(
            "zendia.app.developer.compositor_layers_win",
            "zendia.app.developer",
            loc,
            "Compositor Layers…",
            None,
            "devtools.compositor_layers.open",
            "1_tools",
            25,
        ),
        MenuEntry {
            kind: MenuEntryKind::Checkable { checked: false },
            keeps_menu_open: true,
            ..child_entry(
                "zendia.app.developer.perf_monitor",
                "zendia.app.developer",
                loc,
                "Tab Performance Monitor",
                None,
                "devtools.performance_monitor.toggle",
                "1_tools",
                30,
            )
        },
        child_entry(
            "zendia.app.developer.crash_reports",
            "zendia.app.developer",
            loc,
            "Crash Reports…",
            None,
            "crash_reports.open",
            "1_tools",
            35,
        ),
        // Group: dumps
        MenuEntry {
            parent: Some(ContributionId::new("zendia.app.developer")),
            ..submenu_entry("zendia.app.developer.dump", loc, "Dump", None, "3_dumps", 10)
        },
        // Group: debug
        MenuEntry {
            kind: MenuEntryKind::Checkable { checked: false },
            keeps_menu_open: true,
            ..child_entry(
                "zendia.app.developer.line_box_borders",
                "zendia.app.developer",
                loc,
                "Show Line Box Borders",
                None,
                "devtools.line_box_borders.toggle",
                "2_debug",
                10,
            )
        },
        MenuEntry {
            kind: MenuEntryKind::Checkable { checked: false },
            keeps_menu_open: true,
            ..child_entry(
                "zendia.app.developer.caret_hit_test",
                "zendia.app.developer",
                loc,
                "Show Caret Hit Test Debug Overlay",
                None,
                "devtools.caret_hit_test.toggle",
                "2_debug",
                20,
            )
        },
        MenuEntry {
            kind: MenuEntryKind::Checkable { checked: false },
            keeps_menu_open: true,
            ..child_entry(
                "zendia.app.developer.compositor_layers",
                "zendia.app.developer",
                loc,
                "Show Compositor Layers",
                None,
                "devtools.compositor_layers.toggle",
                "2_debug",
                30,
            )
        },
        child_entry(
            "zendia.app.developer.collect_gc",
            "zendia.app.developer",
            loc,
            "Collect Garbage",
            None,
            "devtools.collect_garbage",
            "2_debug",
            40,
        ),
        child_entry(
            "zendia.app.developer.leaked_docs",
            "zendia.app.developer",
            loc,
            "Report Leaked Documents",
            None,
            "devtools.report_leaked_documents",
            "2_debug",
            50,
        ),
        // Group: crash
        child_entry(
            "zendia.app.developer.crash_page",
            "zendia.app.developer",
            loc,
            "Crash Current Page",
            None,
            "devtools.crash_page",
            "5_crash",
            10,
        ),
        child_entry(
            "zendia.app.developer.crash_compositor",
            "zendia.app.developer",
            loc,
            "Crash Compositor Process",
            None,
            "devtools.crash_compositor",
            "5_crash",
            20,
        ),
        // Group: page overrides
        MenuEntry {
            parent: Some(ContributionId::new("zendia.app.developer")),
            ..submenu_entry(
                "zendia.app.developer.user_agent",
                loc,
                "Spoof User Agent",
                None,
                "4_page",
                10,
            )
        },
        MenuEntry {
            parent: Some(ContributionId::new("zendia.app.developer")),
            ..submenu_entry(
                "zendia.app.developer.compat_mode",
                loc,
                "Navigator Compatibility Mode",
                None,
                "4_page",
                20,
            )
        },
        MenuEntry {
            kind: MenuEntryKind::Checkable { checked: true },
            keeps_menu_open: true,
            ..child_entry(
                "zendia.app.developer.scripting",
                "zendia.app.developer",
                loc,
                "Enable Scripting",
                None,
                "devtools.scripting.toggle",
                "4_page",
                30,
            )
        },
        MenuEntry {
            kind: MenuEntryKind::Checkable { checked: true },
            keeps_menu_open: true,
            ..child_entry(
                "zendia.app.developer.block_popups",
                "zendia.app.developer",
                loc,
                "Block Pop-ups",
                None,
                "devtools.block_popups.toggle",
                "4_page",
                40,
            )
        },
        MenuEntry {
            parent: Some(ContributionId::new("zendia.app.developer")),
            ..submenu_entry(
                "zendia.app.developer.contrast",
                loc,
                "Preferred Contrast",
                None,
                "4_page",
                50,
            )
        },
        MenuEntry {
            parent: Some(ContributionId::new("zendia.app.developer")),
            ..submenu_entry(
                "zendia.app.developer.motion",
                loc,
                "Preferred Motion",
                None,
                "4_page",
                60,
            )
        },
    ]);

    // Developer -> Dump children
    for (idx, kind) in crate::devtools::DebugDumpKind::ALL.iter().enumerate() {
        entries.push(MenuEntry {
            command_args: vec![("kind".to_string(), kind.as_str().to_string())],
            ..child_entry(
                &format!("zendia.app.developer.dump.{}", kind.as_str()),
                "zendia.app.developer.dump",
                loc,
                kind.label(),
                None,
                "devtools.dump",
                "dumps",
                (idx as i32 + 1) * 10,
            )
        });
    }

    // Developer -> Spoof User Agent children
    for (idx, &(preset_name, _)) in crate::devtools::USER_AGENT_PRESETS.iter().enumerate() {
        entries.push(MenuEntry {
            command_args: vec![("preset".to_string(), preset_name.to_string())],
            kind: MenuEntryKind::Checkable { checked: false },
            keeps_menu_open: true,
            ..child_entry(
                &format!("zendia.app.developer.user_agent.{idx}"),
                "zendia.app.developer.user_agent",
                loc,
                preset_name,
                None,
                "devtools.set_user_agent",
                "ua",
                (idx as i32 + 1) * 10,
            )
        });
    }

    // Developer -> Navigator Compatibility Mode children
    for (idx, mode) in [
        crate::devtools::NavigatorCompatMode::Chrome,
        crate::devtools::NavigatorCompatMode::Gecko,
        crate::devtools::NavigatorCompatMode::WebKit,
    ]
    .iter()
    .enumerate()
    {
        entries.push(MenuEntry {
            command_args: vec![("mode".to_string(), mode.as_str().to_string())],
            kind: MenuEntryKind::Checkable {
                checked: *mode == crate::devtools::NavigatorCompatMode::Chrome,
            },
            keeps_menu_open: true,
            ..child_entry(
                &format!("zendia.app.developer.compat_mode.{}", mode.as_str()),
                "zendia.app.developer.compat_mode",
                loc,
                mode.label(),
                None,
                "devtools.set_compat_mode",
                "compat",
                (idx as i32 + 1) * 10,
            )
        });
    }

    // Developer -> Preferred Contrast children
    for (idx, contrast) in [
        crate::devtools::PreferredContrast::Auto,
        crate::devtools::PreferredContrast::Less,
        crate::devtools::PreferredContrast::More,
        crate::devtools::PreferredContrast::NoPreference,
    ]
    .iter()
    .enumerate()
    {
        entries.push(MenuEntry {
            command_args: vec![("contrast".to_string(), contrast.as_str().to_string())],
            kind: MenuEntryKind::Checkable {
                checked: *contrast == crate::devtools::PreferredContrast::Auto,
            },
            keeps_menu_open: true,
            ..child_entry(
                &format!("zendia.app.developer.contrast.{}", contrast.as_str()),
                "zendia.app.developer.contrast",
                loc,
                contrast.label(),
                None,
                "devtools.set_contrast",
                "contrast",
                (idx as i32 + 1) * 10,
            )
        });
    }

    // Developer -> Preferred Motion children (Auto, Reduce, No Preference)
    for (idx, motion) in [
        crate::devtools::PreferredMotion::Auto,
        crate::devtools::PreferredMotion::Reduce,
        crate::devtools::PreferredMotion::NoPreference,
    ]
    .iter()
    .enumerate()
    {
        entries.push(MenuEntry {
            command_args: vec![("motion".to_string(), motion.as_str().to_string())],
            kind: MenuEntryKind::Checkable {
                checked: *motion == crate::devtools::PreferredMotion::Auto,
            },
            keeps_menu_open: true,
            ..child_entry(
                &format!("zendia.app.developer.motion.{}", motion.as_str()),
                "zendia.app.developer.motion",
                loc,
                motion.label(),
                None,
                "devtools.set_motion",
                "motion",
                (idx as i32 + 1) * 10,
            )
        });
    }

    // Help and Report submenu items
    entries.extend([
        child_entry(
            "zendia.app.help.about",
            "zendia.app.help",
            loc,
            "About Zendia",
            None,
            "app.about",
            "about",
            10,
        ),
        child_entry(
            "zendia.app.help.report_issue",
            "zendia.app.help",
            loc,
            "Report Website Issue...",
            None,
            "page.report_issue",
            "support",
            20,
        ),
        child_entry(
            "zendia.app.help.shortcuts",
            "zendia.app.help",
            loc,
            "Keyboard Shortcuts",
            None,
            "help.shortcuts",
            "support",
            30,
        ),
        child_entry(
            "zendia.app.help.release_notes",
            "zendia.app.help",
            loc,
            "Release Notes",
            None,
            "help.release_notes",
            "support",
            40,
        ),
    ]);

    entries
}

/// Resolves the application menu from `model`, adapting Undo/Redo enabled states and live Developer submenu
/// checkmarks, labels, and badges.
pub fn build_app_menu(model: &BrowserModel, key_table: Option<&KeyTable>) -> Vec<ResolvedMenuItem> {
    let mut items = resolve_contributed_menu(
        &model.contributions.menu_entries,
        MenuLocation::AppMenu,
        key_table,
        APP_MENU_GROUPS,
    );
    let can_translate = model.translation.enabled
        && model
            .active_tab()
            .is_some_and(|t| crate::translation::translatable_site_origin(&t.url).is_some());
    let active_ua_preset =
        crate::devtools::active_user_agent_preset_name(&model.devtools.user_agent, &model.devtools.default_user_agent);
    let pending_crashes = model.pending_crash_reports.len();
    let site_info = model.active_site_info();

    for item in &mut items {
        match item.id.as_str() {
            "zendia.app.history" => {
                sync_history_submenu(item, &model.closed_windows);
            }
            "zendia.app.more_tools" => {
                // Reader View is offered here while the page can be read (the address bar button is its main control).
                if site_info.reader_mode_available || site_info.reader_mode_active {
                    let reader_label = if site_info.reader_mode_active {
                        "Close Reader View"
                    } else {
                        "Enter Reader View"
                    };
                    let reader_shortcut = key_table
                        .and_then(|t| shortcut_hint_from_table(t, "site.reader_mode.toggle", &[]))
                        .or_else(|| Some("F9".to_string()));
                    let at = item
                        .children
                        .iter()
                        .position(|c| c.id.as_str() == "zendia.app.translate_page")
                        .map_or(0, |i| i + 1);
                    item.children.insert(
                        at,
                        ResolvedMenuItem::action(
                            "zendia.app.simplify_page",
                            "Save Simplified Page…",
                            "reader.simplify_page",
                        ),
                    );
                    item.children.insert(
                        at,
                        ResolvedMenuItem::action("zendia.app.reader_view", reader_label, "site.reader_mode.toggle")
                            .with_shortcut(reader_shortcut),
                    );
                }
                for child in &mut item.children {
                    match child.id.as_str() {
                        "zendia.app.translate_page" => child.enabled = can_translate,
                        "zendia.app.developer" => {
                            sync_developer_submenu(child, &model.devtools, active_ua_preset, pending_crashes);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    // The profiles, once there are some to choose from.
    if model.profile_manager.are_several() {
        let mut profiles = ResolvedMenuItem::action("zendia.app.profiles", "Profiles", "profiles.open");
        profiles.icon = Some("account".to_string());
        profiles.keeps_menu_open = true;
        let at = items
            .iter()
            .position(|item| item.id.as_str() == "zendia.app.history")
            .unwrap_or(items.len());
        items.insert(at, profiles);
    }

    // One account row beside Settings: the toolbar's account button is the main way in, and the single toolbar layout
    // has no room for it.
    let (account_label, account_badge) = match model.sync.status {
        crate::sync::SyncAccountStatus::NotConfigured | crate::sync::SyncAccountStatus::SignedOut => {
            ("Sign In to Sync".to_string(), None)
        }
        crate::sync::SyncAccountStatus::SignedIn => (
            model.sync.account_label().unwrap_or("Account").to_string(),
            if model.sync.syncing {
                Some("Syncing".to_string())
            } else if model.sync.sync_enabled {
                None
            } else {
                Some("Sync Off".to_string())
            },
        ),
        crate::sync::SyncAccountStatus::NotVerified => (
            model.sync.account_label().unwrap_or("Account").to_string(),
            Some("Verify".to_string()),
        ),
        crate::sync::SyncAccountStatus::LoginFailed => (
            model.sync.account_label().unwrap_or("Account").to_string(),
            Some("Reconnect".to_string()),
        ),
    };
    let mut account_item = ResolvedMenuItem::action("zendia.app.account", account_label, "account.open_menu");
    account_item.icon = Some("account".to_string());
    account_item.badge = account_badge;
    let at = items
        .iter()
        .position(|item| item.id.as_str() == "zendia.app.settings")
        .map_or(items.len(), |i| i + 1);
    items.insert(at, account_item);
    items
}

fn sync_history_submenu(history_menu: &mut ResolvedMenuItem, closed_windows: &[crate::windows::ClosedWindowEntry]) {
    for child in &mut history_menu.children {
        if child.id.as_str() == "zendia.app.history.recently_closed_windows" {
            child.children.clear();
            if closed_windows.is_empty() {
                child.enabled = false;
                child.children.push(
                    ResolvedMenuItem::action(
                        "zendia.app.history.closed_windows.empty",
                        "No recently closed windows",
                        "",
                    )
                    .with_enabled(false),
                );
            } else {
                child.enabled = true;
                let tz = crate::downloads::scheduler::system_time_zone();
                for (idx, entry) in closed_windows.iter().enumerate() {
                    let mut item = ResolvedMenuItem::action(
                        format!("zendia.app.history.closed_windows.{idx}"),
                        entry.menu_label(&tz),
                        "window.reopen_closed",
                    )
                    .with_arg("index", idx.to_string());
                    item.icon = Some("window".to_string());
                    child.children.push(item);
                }
                child
                    .children
                    .push(ResolvedMenuItem::separator("zendia.app.history.closed_windows.sep"));
                child.children.push(ResolvedMenuItem::action(
                    "zendia.app.history.closed_windows.reopen_all",
                    "Reopen All Windows",
                    "window.reopen_all_closed",
                ));
            }
        }
    }
}

fn sync_developer_submenu(
    dev_menu: &mut ResolvedMenuItem,
    devtools: &crate::devtools::DevToolsState,
    active_ua_preset: &str,
    pending_crashes: usize,
) {
    for child in &mut dev_menu.children {
        match child.id.as_str() {
            "zendia.app.developer.dock" => {
                child.kind = MenuEntryKind::Checkable {
                    checked: devtools.dock_open,
                };
            }
            "zendia.app.developer.devtools" => {
                child.label = if devtools.enabled {
                    match devtools.port {
                        Some(port) => format!("Disable DevTools (port {port})"),
                        None => "Disable DevTools".to_string(),
                    }
                } else {
                    "Enable DevTools".to_string()
                };
                child.kind = MenuEntryKind::Checkable {
                    checked: devtools.enabled,
                };
            }
            "zendia.app.developer.launch_client" => {
                child.enabled = devtools.enabled;
            }
            "zendia.app.developer.perf_monitor" => {
                child.kind = MenuEntryKind::Checkable {
                    checked: devtools.shows_tab_performance_monitor,
                };
            }
            "zendia.app.developer.crash_reports" => {
                child.badge = (pending_crashes > 0).then(|| pending_crashes.to_string());
            }
            "zendia.app.developer.line_box_borders" => {
                child.kind = MenuEntryKind::Checkable {
                    checked: devtools.shows_line_box_borders,
                };
            }
            "zendia.app.developer.caret_hit_test" => {
                child.kind = MenuEntryKind::Checkable {
                    checked: devtools.shows_caret_hit_test_debug_overlay,
                };
            }
            "zendia.app.developer.compositor_layers" => {
                child.kind = MenuEntryKind::Checkable {
                    checked: devtools.shows_compositor_layers,
                };
            }
            "zendia.app.developer.scripting" => {
                child.kind = MenuEntryKind::Checkable {
                    checked: devtools.scripting_enabled,
                };
            }
            "zendia.app.developer.block_popups" => {
                child.kind = MenuEntryKind::Checkable {
                    checked: devtools.blocks_pop_ups,
                };
            }
            "zendia.app.developer.user_agent" => {
                for ua_item in &mut child.children {
                    if let Some((_, preset)) = ua_item.command_args.iter().find(|(k, _)| k == "preset") {
                        ua_item.kind = MenuEntryKind::Checkable {
                            checked: preset == active_ua_preset,
                        };
                    }
                }
            }
            "zendia.app.developer.compat_mode" => {
                let active = devtools.navigator_compatibility_mode.as_str();
                for compat in &mut child.children {
                    if let Some((_, mode)) = compat.command_args.iter().find(|(k, _)| k == "mode") {
                        compat.kind = MenuEntryKind::Checkable {
                            checked: mode == active,
                        };
                    }
                }
            }
            "zendia.app.developer.contrast" => {
                let active = devtools.preferred_contrast.as_str();
                for c in &mut child.children {
                    if let Some((_, val)) = c.command_args.iter().find(|(k, _)| k == "contrast") {
                        c.kind = MenuEntryKind::Checkable { checked: val == active };
                    }
                }
            }
            "zendia.app.developer.motion" => {
                let active = devtools.preferred_motion.as_str();
                for m in &mut child.children {
                    if let Some((_, val)) = m.command_args.iter().find(|(k, _)| k == "motion") {
                        m.kind = MenuEntryKind::Checkable { checked: val == active };
                    }
                }
            }
            _ => {}
        }
    }
}

/// Id of the tab context menu's Ask submenu.
pub const TAB_ASK_MENU_ID: &str = "zendia.tab.ask";
/// Id of the page context menu's Ask submenu.
pub const PAGE_ASK_MENU_ID: &str = "zendia.page.ask";
/// Synthetic site id representing "All" chat sites in the Ask submenu's site row.
pub const ASK_ALL_SITE_ID: &str = "*";
/// Id of the Language radio submenu inside the Page Ask menu.
pub const ASK_LANGUAGE_MENU_ID: &str = "zendia.page.ask.language";
/// Group of the row of chat sites at the top of an Ask submenu.
const ASK_SITES_GROUP: &str = "ask_sites";

fn tab_ask_label(chat_site_name: &str) -> String {
    format!("Ask {chat_site_name} About This Tab")
}

fn multi_tab_ask_label(chat_site_name: &str, count: usize) -> String {
    format!("Ask {chat_site_name} About {count} Tabs")
}

fn page_ask_label(chat_site_name: &str) -> String {
    format!("Ask {chat_site_name}")
}

/// The row of chat sites at the top of an Ask submenu, the active one checked. Picking one points that open menu at
/// the site without changing the web chat panel, so it is view state and runs no command. With fewer than two sites
/// there is nothing to pick and no row.
fn ask_site_entries(
    ask_menu_id: &str,
    location: MenuLocation,
    chat_sites: &[ChatSite],
    active_site_id: &str,
) -> Vec<MenuEntry> {
    if chat_sites.len() < 2 {
        return Vec::new();
    }
    let mut entries: Vec<MenuEntry> = chat_sites
        .iter()
        .zip(0..)
        .map(|(site, order)| MenuEntry {
            command_args: vec![("site_id".to_string(), site.id.0.clone())],
            kind: MenuEntryKind::Checkable {
                checked: site.id.0 == active_site_id,
            },
            keeps_menu_open: true,
            ..child_entry(
                &format!("{ask_menu_id}.site.{}", site.id.0),
                ask_menu_id,
                location,
                &site.name,
                Some(&site.icon),
                "",
                ASK_SITES_GROUP,
                order,
            )
        })
        .collect();
    if ask_menu_id == PAGE_ASK_MENU_ID {
        let order = entries.len() as i32;
        entries.push(MenuEntry {
            command_args: vec![("site_id".to_string(), ASK_ALL_SITE_ID.to_string())],
            kind: MenuEntryKind::Checkable {
                checked: active_site_id == ASK_ALL_SITE_ID,
            },
            keeps_menu_open: true,
            ..child_entry(
                &format!("{ask_menu_id}.site.all"),
                ask_menu_id,
                location,
                "All",
                None,
                "",
                ASK_SITES_GROUP,
                order,
            )
        });
    }
    entries
}

/// Returns the chat site that `item` picks when it is in an Ask submenu's row of sites.
pub fn ask_site_pick(item: &ResolvedMenuItem) -> Option<ChatSiteId> {
    let in_row = [TAB_ASK_MENU_ID, PAGE_ASK_MENU_ID].iter().any(|menu_id| {
        item.id
            .as_str()
            .strip_prefix(menu_id)
            .is_some_and(|rest| rest.starts_with(".site."))
    });
    if !in_row {
        return None;
    }
    item.command_args
        .iter()
        .find(|(key, _)| key == "site_id")
        .map(|(_, value)| ChatSiteId::new(value.clone()))
}

fn ask_site_icon_token(chat_sites: &[ChatSite], chat_site_id: &str) -> String {
    let icon = chat_sites
        .iter()
        .find(|site| site.id.0 == chat_site_id)
        .map(|site| site.icon.as_str())
        .unwrap_or(chat_site_id);
    format!("chat-site:{icon}")
}

/// Returns the English display name of the language if `item` is a radio entry in the Ask language submenu.
pub fn ask_language_pick(item: &ResolvedMenuItem) -> Option<&str> {
    item.id
        .as_str()
        .strip_prefix(ASK_LANGUAGE_MENU_ID)
        .filter(|rest| rest.starts_with('.'))?;
    item.command_args
        .iter()
        .find(|(key, _)| key == "lang_name")
        .map(|(_, value)| value.as_str())
}

fn set_site_id_recursive(items: &mut [ResolvedMenuItem], site_id: &str) {
    let is_all = site_id == ASK_ALL_SITE_ID;
    for child in items {
        if child.command == "webchat.ask" || child.command == "webchat.ask_region" {
            let mut found_site = false;
            let mut found_all = false;
            for (key, value) in &mut child.command_args {
                if key == "site_id" {
                    *value = site_id.to_string();
                    found_site = true;
                } else if key == "all" {
                    *value = if is_all { "true" } else { "false" }.to_string();
                    found_all = true;
                }
            }
            if !found_site {
                child.command_args.push(("site_id".to_string(), site_id.to_string()));
            }
            if child.command == "webchat.ask_region" && !found_all && is_all {
                child.command_args.push(("all".to_string(), "true".to_string()));
            }
            if child.command_args.iter().any(|(k, v)| k == "prompt_id" && v == "ask") {
                child.enabled = !is_all;
            }
        }
        set_site_id_recursive(&mut child.children, site_id);
    }
}

/// Points the Ask submenus among `items` at `site`: relabels them, updates their site icon, checks `site` in their
/// row of sites and sends their prompts to it.
pub fn retarget_ask_menu(items: &mut [ResolvedMenuItem], site: &ChatSite) {
    for item in items {
        item.label = match item.id.as_str() {
            TAB_ASK_MENU_ID => tab_ask_label(&site.name),
            PAGE_ASK_MENU_ID => page_ask_label(&site.name),
            _ => continue,
        };
        item.icon = Some(format!("chat-site:{}", site.icon));
        for child in &mut item.children {
            if let Some(picked) = ask_site_pick(child) {
                child.kind = MenuEntryKind::Checkable {
                    checked: picked == site.id,
                };
            }
        }
        set_site_id_recursive(&mut item.children, &site.id.0);
    }
}

/// Points the Page Ask submenu among `items` at every chat site (`"*"`): updates the label to `"Ask Every Chat Site"`,
/// checks the `"All"` site-row button, and updates prompt `site_id` args to `"*"`.
pub fn retarget_ask_menu_all(items: &mut [ResolvedMenuItem]) {
    for item in items {
        if item.id.as_str() != PAGE_ASK_MENU_ID {
            continue;
        }
        item.label = "Ask Every Chat Site".to_string();
        item.icon = Some("web-chat".to_string());
        for child in &mut item.children {
            if let Some(picked) = ask_site_pick(child) {
                child.kind = MenuEntryKind::Checkable {
                    checked: picked.0 == ASK_ALL_SITE_ID,
                };
            }
        }
        set_site_id_recursive(&mut item.children, ASK_ALL_SITE_ID);
    }
}

/// Relabels all language-aware Ask prompts and updates the `"Language: <lang>"` radio submenu in place (`AM-05`).
pub fn relabel_ask_language(items: &mut [ResolvedMenuItem], lang_name: &str) {
    let lang_code = crate::webchat::language_code_from_label_or_code(lang_name);
    for item in items {
        if item.id.as_str() == ASK_LANGUAGE_MENU_ID {
            item.label = format!("Language: {lang_name}");
            for child in &mut item.children {
                if let Some(name) = ask_language_pick(child) {
                    child.kind = MenuEntryKind::Checkable {
                        checked: name == lang_name,
                    };
                }
            }
            continue;
        }
        if let Some((_, template)) = item.command_args.iter().find(|(k, _)| k == "label_template").cloned() {
            item.label = template.replace("{{lang}}", lang_name);
        }
        if let Some(prompt_template) = item
            .command_args
            .iter()
            .find(|(k, _)| k == "prompt_template")
            .map(|(_, v)| v.clone())
        {
            for (k, v) in &mut item.command_args {
                if k == "prompt" {
                    *v = prompt_template.replace("{{lang}}", lang_name);
                }
            }
        }
        if item.command == "webchat.ask" || item.command == "webchat.ask_all" {
            let mut updated_lang = false;
            for (k, v) in &mut item.command_args {
                if k == "lang" {
                    *v = lang_code.clone();
                    updated_lang = true;
                }
            }
            if !updated_lang {
                item.command_args.push(("lang".to_string(), lang_code.clone()));
            }
        }
        relabel_ask_language(&mut item.children, lang_name);
    }
}

/// Built-in tab context menu contributions matching Zendia's tab menu.
pub fn builtin_tab_context_entries(chat_site_name: &str, essentials_count: usize) -> Vec<MenuEntry> {
    builtin_tab_context_entries_for_site(&[], "chatgpt", chat_site_name, essentials_count)
}

/// Built-in tab context menu contributions targeting a specific active web chat site.
pub fn builtin_tab_context_entries_for_site(
    chat_sites: &[ChatSite],
    chat_site_id: &str,
    chat_site_name: &str,
    essentials_count: usize,
) -> Vec<MenuEntry> {
    let loc = MenuLocation::TabContext;
    let ask_label = tab_ask_label(chat_site_name);

    let ask_icon = ask_site_icon_token(chat_sites, chat_site_id);
    let mut entries = ask_site_entries(TAB_ASK_MENU_ID, loc, chat_sites, chat_site_id);
    entries.extend([
        // Group: zendia_ask
        submenu_entry(TAB_ASK_MENU_ID, loc, &ask_label, Some(&ask_icon), "zendia_ask", 10),
        MenuEntry {
            command_args: vec![
                ("site_id".to_string(), chat_site_id.to_string()),
                ("prompt_id".to_string(), "summarize-page".to_string()),
                ("kind".to_string(), "page".to_string()),
                ("lang".to_string(), "en".to_string()),
            ],
            ..child_entry(
                "zendia.tab.ask.summarize",
                "zendia.tab.ask",
                loc,
                "Summarize Page in English",
                None,
                "webchat.ask",
                "prompts",
                10,
            )
        },
        MenuEntry {
            command_args: vec![
                ("site_id".to_string(), chat_site_id.to_string()),
                ("prompt_id".to_string(), "key-points".to_string()),
                ("kind".to_string(), "page".to_string()),
                ("lang".to_string(), "en".to_string()),
            ],
            ..child_entry(
                "zendia.tab.ask.key_points",
                "zendia.tab.ask",
                loc,
                "Key Points and Action Items in English",
                None,
                "webchat.ask",
                "prompts",
                20,
            )
        },
        MenuEntry {
            command_args: vec![
                ("site_id".to_string(), chat_site_id.to_string()),
                ("prompt_id".to_string(), "translate-page".to_string()),
                ("kind".to_string(), "page".to_string()),
                ("lang".to_string(), "en".to_string()),
            ],
            ..child_entry(
                "zendia.tab.ask.translate",
                "zendia.tab.ask",
                loc,
                "Translate Page to English",
                None,
                "webchat.ask",
                "prompts",
                30,
            )
        },
        MenuEntry {
            command_args: vec![
                ("site_id".to_string(), chat_site_id.to_string()),
                ("prompt_id".to_string(), "ask".to_string()),
                ("kind".to_string(), "page".to_string()),
                ("send".to_string(), "false".to_string()),
            ],
            ..child_entry(
                "zendia.tab.ask.custom",
                "zendia.tab.ask",
                loc,
                "Ask…",
                None,
                "webchat.ask",
                "prompts",
                40,
            )
        },
        MenuEntry {
            command_args: vec![
                ("prompt_id".to_string(), "summarize-page".to_string()),
                ("kind".to_string(), "page".to_string()),
                ("lang".to_string(), "en".to_string()),
            ],
            ..child_entry(
                "zendia.tab.ask.every_site",
                "zendia.tab.ask",
                loc,
                "Summarize Page in English: Every Site",
                None,
                "webchat.ask_all",
                "all_sites",
                100,
            )
        },
        // Group: organize
        submenu_entry("zendia.tab.move_to_folder", loc, "Move to Folder", None, "organize", 10),
        child_entry(
            "zendia.tab.move_to_folder.new",
            "zendia.tab.move_to_folder",
            loc,
            "New Folder…",
            None,
            "folder.create",
            "create",
            10,
        ),
        submenu_entry("zendia.tab.move_to_space", loc, "Move to Space", None, "organize", 15),
        menu_entry(
            "zendia.tab.move_to_background",
            loc,
            "Move to Background Tabs",
            None,
            "background_tabs.demote",
            "organize",
            18,
        ),
        menu_entry(
            "zendia.tab.add_split",
            loc,
            "Add Split View...",
            None,
            "split.add",
            "organize",
            20,
        ),
        menu_entry("zendia.tab.new", loc, "New Tab", None, "tab.new", "organize", 30),
        // Group: tab_state
        menu_entry(
            "zendia.tab.reload",
            loc,
            "Reload Tab",
            None,
            "navigation.reload",
            "tab_state",
            10,
        ),
        menu_entry(
            "zendia.tab.mute",
            loc,
            "Mute Tab",
            None,
            "tab.toggle_mute",
            "tab_state",
            20,
        ),
        menu_entry("zendia.tab.pin", loc, "Pin Tab", None, "tab.pin", "tab_state", 30),
        MenuEntry {
            badge: Some(format!("{essentials_count} / 12")),
            ..menu_entry(
                "zendia.tab.essentials",
                loc,
                "Add to Essentials",
                None,
                "tab.add_to_essentials",
                "tab_state",
                40,
            )
        },
        menu_entry(
            "zendia.tab.rename",
            loc,
            "Rename Tab",
            None,
            "tab.start_rename",
            "tab_state",
            45,
        ),
        menu_entry(
            "zendia.tab.duplicate",
            loc,
            "Duplicate Tab",
            None,
            "tab.duplicate",
            "tab_state",
            50,
        ),
        menu_entry(
            "zendia.tab.unload",
            loc,
            "Unload Tab",
            None,
            "tab.unload",
            "tab_state",
            60,
        ),
        // Group: manage
        menu_entry(
            "zendia.tab.bookmark",
            loc,
            "Bookmark Tab…",
            None,
            "site.bookmark.edit",
            "manage",
            10,
        ),
        menu_entry(
            "zendia.tab.mention",
            loc,
            "Mention in Agent",
            None,
            "agent.mention",
            "manage",
            15,
        ),
        submenu_entry("zendia.tab.move", loc, "Move Tab", None, "manage", 20),
        submenu_entry(
            "zendia.tab.send_to_device",
            loc,
            "Send Tab to Device",
            Some("send-to-device"),
            "manage",
            25,
        ),
        child_entry(
            "zendia.tab.move.start",
            "zendia.tab.move",
            loc,
            "Move to Start",
            None,
            "tab.move_to_start",
            "move",
            10,
        ),
        child_entry(
            "zendia.tab.move.end",
            "zendia.tab.move",
            loc,
            "Move to End",
            None,
            "tab.move_to_end",
            "move",
            20,
        ),
        child_entry(
            "zendia.tab.move.new_window",
            "zendia.tab.move",
            loc,
            "Move to New Window",
            None,
            "tab.move_to_new_window",
            "move",
            30,
        ),
        menu_entry(
            "zendia.tab.select_all",
            loc,
            "Select All Tabs",
            None,
            "tab.select_all",
            "manage",
            30,
        ),
        // Group: close
        menu_entry("zendia.tab.close", loc, "Close Tab", None, "tab.close", "close", 10),
        menu_entry(
            "zendia.tab.close_others",
            loc,
            "Close Other Tabs",
            None,
            "tab.close_others",
            "close",
            20,
        ),
        menu_entry(
            "zendia.tab.reopen_closed",
            loc,
            "Reopen Closed Tab",
            None,
            "tab.reopen_closed",
            "close",
            30,
        ),
        // Group: routing
        menu_entry(
            "zendia.tab.route_domain",
            loc,
            "Add Route for Domain",
            None,
            "space_routing.add_domain",
            "routing",
            10,
        ),
    ]);
    entries
}

/// Built-in Zendia contributions injected into Ladybird's page context menus (Ask, Split View, Glance).
pub fn builtin_page_context_entries(chat_site_name: &str) -> Vec<MenuEntry> {
    builtin_page_context_entries_for_site(&[], "chatgpt", chat_site_name)
}

/// Built-in Zendia page context menu contributions targeting a specific active web chat site.
pub fn builtin_page_context_entries_for_site(
    chat_sites: &[ChatSite],
    chat_site_id: &str,
    chat_site_name: &str,
) -> Vec<MenuEntry> {
    let loc = MenuLocation::PageContext;
    let ask_label = page_ask_label(chat_site_name);

    let ask_icon = ask_site_icon_token(chat_sites, chat_site_id);
    let mut entries = ask_site_entries(PAGE_ASK_MENU_ID, loc, chat_sites, chat_site_id);
    entries.extend([
        submenu_entry(PAGE_ASK_MENU_ID, loc, &ask_label, Some(&ask_icon), "zendia", 10),
        MenuEntry {
            command_args: vec![
                ("site_id".to_string(), chat_site_id.to_string()),
                ("prompt".to_string(), "Summarize this page".to_string()),
            ],
            ..child_entry(
                "zendia.page.ask.summarize",
                "zendia.page.ask",
                loc,
                "Summarize Page",
                None,
                "webchat.ask",
                "prompts",
                10,
            )
        },
        MenuEntry {
            command_args: vec![
                ("site_id".to_string(), chat_site_id.to_string()),
                ("prompt".to_string(), "Explain this".to_string()),
            ],
            ..child_entry(
                "zendia.page.ask.explain",
                "zendia.page.ask",
                loc,
                "Explain",
                None,
                "webchat.ask",
                "prompts",
                20,
            )
        },
        MenuEntry {
            command_args: vec![
                ("site_id".to_string(), chat_site_id.to_string()),
                ("prompt".to_string(), "Translate to English".to_string()),
            ],
            ..child_entry(
                "zendia.page.ask.translate",
                "zendia.page.ask",
                loc,
                "Translate to English",
                None,
                "webchat.ask",
                "prompts",
                30,
            )
        },
        MenuEntry {
            command_args: vec![
                ("site_id".to_string(), chat_site_id.to_string()),
                ("prompt".to_string(), "Ask about this page".to_string()),
            ],
            ..child_entry(
                "zendia.page.ask.custom",
                "zendia.page.ask",
                loc,
                "Ask…",
                None,
                "webchat.ask",
                "prompts",
                40,
            )
        },
        menu_entry(
            "zendia.page.split_view",
            loc,
            "Open in Split View",
            None,
            "split.open_url",
            "zendia",
            20,
        ),
        menu_entry(
            "zendia.page.glance",
            loc,
            "Open Link in Glance",
            None,
            "glance.open",
            "zendia",
            30,
        ),
        menu_entry(
            "zendia.page.open_background",
            loc,
            "Open Link in Background Tabs",
            None,
            "background_tabs.new",
            "zendia",
            35,
        ),
    ]);
    entries
}

/// Built-in folder context menu contributions matching Zen's folder actions menu.
pub fn builtin_folder_context_entries() -> Vec<MenuEntry> {
    let loc = MenuLocation::FolderContext;
    vec![
        menu_entry(
            "zendia.folder.rename",
            loc,
            "Rename Folder",
            None,
            "folder.start_rename",
            "edit",
            10,
        ),
        menu_entry(
            "zendia.folder.toggle_collapsed",
            loc,
            "Collapse Folder",
            None,
            "folder.toggle_collapsed",
            "edit",
            20,
        ),
        menu_entry(
            "zendia.folder.new_tab",
            loc,
            "New Tab",
            Some("new-tab"),
            "tab.new_at",
            "organize",
            10,
        ),
        menu_entry(
            "zendia.folder.new_subfolder",
            loc,
            "New Subfolder",
            None,
            "folder.create",
            "organize",
            15,
        ),
        menu_entry(
            "zendia.folder.move_out",
            loc,
            "Move Out of Folder",
            Some("move-out"),
            "folder.reorder",
            "organize",
            18,
        ),
        menu_entry(
            "zendia.folder.share",
            loc,
            "Share Folder…",
            Some("share"),
            "share.open",
            "organize",
            20,
        ),
        menu_entry(
            "zendia.folder.unpack",
            loc,
            "Unpack Folder",
            None,
            "folder.unpack",
            "danger",
            10,
        ),
        menu_entry(
            "zendia.folder.delete",
            loc,
            "Delete Folder",
            None,
            "folder.delete",
            "danger",
            20,
        ),
    ]
}

/// Built-in space context menu contributions for space headers and switcher icons.
pub fn builtin_space_context_entries() -> Vec<MenuEntry> {
    let loc = MenuLocation::SpaceContext;
    vec![
        menu_entry(
            "zendia.space.switch",
            loc,
            "Switch to Space",
            None,
            "space.switch",
            "switch",
            10,
        ),
        menu_entry(
            "zendia.space.previous",
            loc,
            "Previous Space",
            None,
            "space.previous",
            "switch",
            20,
        ),
        menu_entry("zendia.space.next", loc, "Next Space", None, "space.next", "switch", 30),
        menu_entry(
            "zendia.space.new_folder",
            loc,
            "New Folder",
            None,
            "folder.create",
            "tabs",
            10,
        ),
        menu_entry(
            "zendia.space.clear_tabs",
            loc,
            "Clear Unpinned Tabs",
            Some("close"),
            "space.clear_tabs",
            "tabs",
            20,
        ),
        menu_entry(
            "zendia.space.theme",
            loc,
            "Theme…",
            Some("palette"),
            "theme.picker.open",
            "manage",
            10,
        ),
        menu_entry(
            "zendia.space.create",
            loc,
            "New Space…",
            Some("new-space"),
            "space.create_form.open",
            "manage",
            20,
        ),
        menu_entry(
            "zendia.space.share",
            loc,
            "Share Space…",
            Some("share"),
            "share.open",
            "manage",
            30,
        ),
    ]
}

/// All built-in menu contributions registered by the browser core at startup.
pub fn builtin_menu_entries(vim_mode_enabled: bool, chat_site_name: &str, essentials_count: usize) -> Vec<MenuEntry> {
    builtin_menu_entries_for_site(vim_mode_enabled, &[], "chatgpt", chat_site_name, essentials_count)
}

/// All built-in menu contributions, with Ask menus that list `chat_sites` and target the active site.
pub fn builtin_menu_entries_for_site(
    vim_mode_enabled: bool,
    chat_sites: &[ChatSite],
    chat_site_id: &str,
    chat_site_name: &str,
    essentials_count: usize,
) -> Vec<MenuEntry> {
    let mut entries = builtin_app_menu_entries(vim_mode_enabled);
    entries.extend(builtin_tab_context_entries_for_site(
        chat_sites,
        chat_site_id,
        chat_site_name,
        essentials_count,
    ));
    entries.extend(builtin_folder_context_entries());
    entries.extend(builtin_space_context_entries());
    entries.extend(builtin_page_context_entries_for_site(
        chat_sites,
        chat_site_id,
        chat_site_name,
    ));
    entries
}

/// Resolves the tab context menu for `tab_id` from the core's contributions, adapting dynamic labels (Pin/Unpin,
/// Add/Remove Essentials, Mute/Unmute) and populating folder/space destination submenus from `model`.
pub fn build_tab_context_menu(
    model: &BrowserModel,
    tab_id: TabId,
    key_table: Option<&KeyTable>,
) -> Vec<ResolvedMenuItem> {
    build_tab_context_menu_for_tabs(model, &[tab_id], key_table)
}

/// Resolves the tab context menu for one or more selected tabs (`AM-06`: multi-tab Ask prompts when `tab_ids.len() > 1`).
pub fn build_tab_context_menu_for_tabs(
    model: &BrowserModel,
    tab_ids: &[TabId],
    key_table: Option<&KeyTable>,
) -> Vec<ResolvedMenuItem> {
    let tab_id = tab_ids.first().copied().or(model.active_tab).unwrap_or(TabId(0));
    let mut items = resolve_contributed_menu(
        &model.contributions.menu_entries,
        MenuLocation::TabContext,
        key_table,
        TAB_CONTEXT_GROUPS,
    );
    if !model.settings.ai_enabled {
        items.retain(|item| item.id.as_str() != TAB_ASK_MENU_ID && item.id.as_str() != "zendia.tab.mention");
    } else if !model.settings.webchat_ask_menu {
        items.retain(|item| item.id.as_str() != TAB_ASK_MENU_ID);
    } else {
        let lang_code = model
            .webchat_recent_languages
            .first()
            .map(String::as_str)
            .unwrap_or("en");
        let lang_name = crate::webchat::language_name(lang_code);
        if tab_ids.len() > 1 {
            let site_id = model.active_chat_site().map(|s| s.id.0.as_str()).unwrap_or("chatgpt");
            let site_name = model.active_chat_site().map(|s| s.name.as_str()).unwrap_or("ChatGPT");
            let tab_ids_csv: String = tab_ids.iter().map(|id| id.0.to_string()).collect::<Vec<_>>().join(",");
            if let Some(ask) = items.iter_mut().find(|item| item.id.as_str() == TAB_ASK_MENU_ID) {
                ask.label = multi_tab_ask_label(site_name, tab_ids.len());
                let site_row: Vec<ResolvedMenuItem> = ask
                    .children
                    .iter()
                    .take_while(|child| ask_site_pick(child).is_some())
                    .cloned()
                    .collect();
                let mut next_children = Vec::new();
                if !site_row.is_empty() {
                    next_children.extend(site_row);
                    next_children.push(ResolvedMenuItem::separator("zendia.tab.ask.sites.sep"));
                }
                next_children.push(
                    ResolvedMenuItem::action(
                        "zendia.tab.ask.summarize_each",
                        format!("Summarize Each in {lang_name}"),
                        "webchat.ask",
                    )
                    .with_arg("site_id", site_id)
                    .with_arg("prompt_id", "summarize-tabs")
                    .with_arg("kind", "tabs")
                    .with_arg("lang", lang_code)
                    .with_arg("tab_ids", &tab_ids_csv),
                );
                next_children.push(
                    ResolvedMenuItem::action(
                        "zendia.tab.ask.compare",
                        format!("Compare in {lang_name}"),
                        "webchat.ask",
                    )
                    .with_arg("site_id", site_id)
                    .with_arg("prompt_id", "compare-tabs")
                    .with_arg("kind", "tabs")
                    .with_arg("lang", lang_code)
                    .with_arg("tab_ids", &tab_ids_csv),
                );
                next_children.push(
                    ResolvedMenuItem::action("zendia.tab.ask.custom_multi", "Ask…", "webchat.ask")
                        .with_arg("site_id", site_id)
                        .with_arg("prompt_id", "ask")
                        .with_arg("kind", "tabs")
                        .with_arg("send", "false")
                        .with_arg("tab_ids", &tab_ids_csv),
                );
                if model.chat_sites.len() > 1 {
                    next_children.push(ResolvedMenuItem::separator("zendia.tab.ask.every.sep"));
                    next_children.push(
                        ResolvedMenuItem::action(
                            "zendia.tab.ask.summarize_each.every",
                            format!("Summarize Each in {lang_name}: Every Site"),
                            "webchat.ask_all",
                        )
                        .with_arg("prompt_id", "summarize-tabs")
                        .with_arg("kind", "tabs")
                        .with_arg("lang", lang_code)
                        .with_arg("tab_ids", &tab_ids_csv),
                    );
                }
                ask.children = next_children;
            }
        } else if let Some(ask) = items.iter_mut().find(|item| item.id.as_str() == TAB_ASK_MENU_ID) {
            for child in &mut ask.children {
                if child.command == "webchat.ask" || child.command == "webchat.ask_all" {
                    if !child.command_args.iter().any(|(k, _)| k == "tab_id") {
                        child.command_args.push(("tab_id".to_string(), tab_id.0.to_string()));
                    }
                    for (k, v) in &mut child.command_args {
                        if k == "lang" {
                            *v = lang_code.to_string();
                        }
                    }
                    if child.label.contains("English") && lang_name != "English" {
                        child.label = child.label.replace("English", &lang_name);
                    }
                }
            }
        }
    }
    let tab = model.tab(tab_id);
    let essentials_count = model.essential_tabs().len();
    let tab_space = tab.and_then(|t| t.space_id).or(model.active_space);

    let split_group = model.split_group_for_tab(tab_id);
    for item in &mut items {
        match item.id.as_str() {
            "zendia.tab.add_split" => {
                if let Some(group) = split_group {
                    item.label = "Unsplit Tabs".to_string();
                    item.command = "split.unsplit".to_string();
                    item.command_args.push(("group_id".to_string(), group.id.0.to_string()));
                } else {
                    // Splitting adds this tab beside the one on screen, so it needs another tab to be on screen.
                    item.enabled = model.active_tab.is_some_and(|active| active != tab_id);
                }
            }
            "zendia.tab.pin" => {
                if let Some(tab) = tab {
                    match tab.kind {
                        TabKind::Pinned => {
                            item.label = "Unpin Tab".to_string();
                            item.command = "tab.unpin".to_string();
                        }
                        TabKind::Normal => {
                            item.label = "Pin Tab".to_string();
                            item.command = "tab.pin".to_string();
                        }
                        TabKind::Essential | TabKind::Background => {
                            item.label = "Pin Tab".to_string();
                            item.command = "tab.pin".to_string();
                            item.enabled = false;
                        }
                    }
                }
            }
            "zendia.tab.essentials" => {
                if let Some(tab) = tab
                    && tab.kind == TabKind::Essential
                {
                    item.label = "Remove from Essentials".to_string();
                    item.command = "tab.remove_from_essentials".to_string();
                    item.badge = Some(format!("{essentials_count} / 12"));
                } else {
                    item.label = "Add to Essentials".to_string();
                    item.command = "tab.add_to_essentials".to_string();
                    item.badge = Some(format!("{essentials_count} / 12"));
                    item.enabled = essentials_count < 12;
                }
            }
            "zendia.tab.mute" => {
                if tab.is_some_and(|t| t.is_muted) {
                    item.label = "Unmute Tab".to_string();
                } else {
                    item.label = "Mute Tab".to_string();
                }
            }
            "zendia.tab.mention" => {
                let ids = if tab_ids.is_empty() {
                    vec![tab_id]
                } else {
                    tab_ids.to_vec()
                };
                if ids.len() > 1 {
                    item.label = format!("Mention {} Tabs in Agent", ids.len());
                }
                let csv = ids.iter().map(|id| id.0.to_string()).collect::<Vec<_>>().join(",");
                item.command_args.push(("tab_ids".to_string(), csv));
            }
            "zendia.tab.rename" => {
                if tab.is_some_and(|t| t.kind == TabKind::Essential) {
                    item.enabled = false;
                }
            }
            "zendia.tab.move_to_folder" => {
                let effective_tabs: Vec<TabId> = if tab_ids.is_empty() {
                    vec![tab_id]
                } else {
                    let mut out = Vec::with_capacity(tab_ids.len());
                    for &id in tab_ids {
                        if !out.contains(&id) {
                            out.push(id);
                        }
                    }
                    out
                };
                let multi = effective_tabs.len() > 1;
                let tab_ids_csv: String = effective_tabs
                    .iter()
                    .map(|id| id.0.to_string())
                    .collect::<Vec<_>>()
                    .join(",");
                let target_tabs: Vec<&crate::model::Tab> =
                    effective_tabs.iter().filter_map(|id| model.tab(*id)).collect();
                let shared_parent = target_tabs
                    .first()
                    .and_then(|t| t.folder_id)
                    .filter(|pid| target_tabs.iter().all(|t| t.folder_id == Some(*pid)));
                let anchor_parent = shared_parent.or_else(|| tab.and_then(|t| t.folder_id));
                let can_nest_new =
                    anchor_parent.is_none_or(|pid| model.folder_depth(pid) + 1 < crate::model::MAX_FOLDER_DEPTH);
                let new_label = if anchor_parent.is_some() {
                    "New Subfolder…"
                } else {
                    "New Folder…"
                };
                if multi {
                    item.label = format!("Move {} Tabs to Folder", effective_tabs.len());
                }
                let mut new_folder_item = if multi {
                    let mut action =
                        ResolvedMenuItem::action("zendia.tab.move_to_folder.new", new_label, "folder.group_tabs")
                            .with_arg("tab_ids", &tab_ids_csv)
                            .with_arg("force_new", "true");
                    if let Some(pid) = anchor_parent {
                        action = action.with_arg("parent_folder_id", pid.0.to_string());
                    }
                    action
                } else {
                    ResolvedMenuItem::action("zendia.tab.move_to_folder.new", new_label, "folder.create")
                        .with_arg("tab_id", tab_id.0.to_string())
                };
                new_folder_item = new_folder_item.with_enabled(can_nest_new);

                let mut children = vec![new_folder_item];
                if let Some(space_id) = tab_space {
                    let folders = model.folders_in_drawn_order(space_id);
                    if !folders.is_empty() {
                        children.push(ResolvedMenuItem::separator("zendia.tab.move_to_folder.sep"));
                        for folder in folders {
                            let all_already_in =
                                !target_tabs.is_empty() && target_tabs.iter().all(|t| t.folder_id == Some(folder.id));
                            // Subfolders read as a path, so two "Design" folders stay apart.
                            let move_action = if multi {
                                ResolvedMenuItem::action(
                                    format!("zendia.tab.move_to_folder.{}", folder.id.0),
                                    model.folder_path(folder.id),
                                    "tabs.move_to_folder",
                                )
                                .with_arg("tab_ids", &tab_ids_csv)
                                .with_arg("folder_id", folder.id.0.to_string())
                            } else {
                                ResolvedMenuItem::action(
                                    format!("zendia.tab.move_to_folder.{}", folder.id.0),
                                    model.folder_path(folder.id),
                                    "tab.move_to_folder",
                                )
                                .with_arg("tab_id", tab_id.0.to_string())
                                .with_arg("folder_id", folder.id.0.to_string())
                            };
                            children.push(
                                move_action
                                    .with_icon(folder_row_icon(&folder.icon))
                                    .with_enabled(!all_already_in),
                            );
                        }
                    }
                }
                if target_tabs.iter().any(|t| t.folder_id.is_some()) {
                    children.push(ResolvedMenuItem::separator("zendia.tab.move_to_folder.remove_sep"));
                    let remove_action = if multi {
                        ResolvedMenuItem::action(
                            "zendia.tab.move_to_folder.remove",
                            "Remove from Folder",
                            "tabs.move_to_folder",
                        )
                        .with_arg("tab_ids", &tab_ids_csv)
                    } else {
                        ResolvedMenuItem::action(
                            "zendia.tab.move_to_folder.remove",
                            "Remove from Folder",
                            "tab.move_to_folder",
                        )
                        .with_arg("tab_id", tab_id.0.to_string())
                    };
                    children.push(remove_action);
                }
                item.children = children;
            }
            "zendia.tab.move_to_space" => {
                let mut children = Vec::new();
                for space in &model.spaces {
                    let is_current = tab_space == Some(space.id) && tab.is_some_and(|t| t.kind != TabKind::Essential);
                    children.push(
                        ResolvedMenuItem::action(
                            format!("zendia.tab.move_to_space.{}", space.id.0),
                            space.name.clone(),
                            "tab.move_to_space",
                        )
                        .with_arg("tab_id", tab_id.0.to_string())
                        .with_arg("space_id", space.id.0.to_string())
                        .with_icon(if space.icon.is_empty() {
                            "spaces".to_string()
                        } else {
                            format!("space-icon:{}", space.icon)
                        })
                        .with_enabled(!is_current),
                    );
                }
                item.enabled = !children.is_empty();
                item.children = children;
            }
            "zendia.tab.send_to_device" => {
                let url = tab.map(|t| t.url.as_str()).unwrap_or_default();
                let title = tab.map(crate::model::Tab::display_title).unwrap_or_default();
                let is_private = model.private_tabs.contains(&tab_id);
                if is_private || !is_sendable_sync_url(url) {
                    item.enabled = false;
                    item.children.clear();
                } else {
                    item.children = send_to_device_children_for(model, url, &title);
                }
            }
            _ => {}
        }
    }
    adapt_tab_menu_to_selection(&mut items, model, tab_ids);
    items.retain(|item| item.id.as_str() != "zendia.tab.send_to_device" || item.enabled);

    inject_arg_recursive(&mut items, "tab_id", &tab_id.0.to_string());
    items
}

/// Points the tab menu's rows at every tab of `tab_ids`, says how many they are, and turns off the rows that would
/// change nothing.
fn adapt_tab_menu_to_selection(items: &mut Vec<ResolvedMenuItem>, model: &BrowserModel, tab_ids: &[TabId]) {
    let tabs: Vec<&crate::model::Tab> = tab_ids.iter().filter_map(|id| model.tab(*id)).collect();
    if tabs.is_empty() {
        return;
    }
    let count = tabs.len();
    let several = count > 1;
    let ids: Vec<TabId> = tabs.iter().map(|tab| tab.id).collect();
    let list = |ids: &[TabId]| ids.iter().map(|id| id.0.to_string()).collect::<Vec<_>>().join(",");
    let ids_where = |wanted: &dyn Fn(&crate::model::Tab) -> bool| -> Vec<TabId> {
        tabs.iter().filter(|tab| wanted(tab)).map(|tab| tab.id).collect()
    };
    let run_on_each = |item: &mut ResolvedMenuItem, command: &str, ids: &[TabId]| {
        item.enabled = !ids.is_empty();
        item.command = "tabs.each".to_string();
        item.command_args.retain(|(key, _)| key != "tab_id");
        item.command_args.push(("command".to_string(), command.to_string()));
        item.command_args.push(("tab_ids".to_string(), list(ids)));
    };
    let window_id = model
        .current_window
        .or_else(|| model.focused_window())
        .unwrap_or(crate::model::WindowId(1));
    let section = model.tab_section(ids[0]);
    let one_section = ids.iter().all(|id| section.contains(id));
    let window_keeps_a_tab = model.tabs.iter().any(|tab| {
        !ids.contains(&tab.id) && !model.is_glance_tab(tab.id) && model.is_tab_visible_in_window(tab, window_id)
    });

    if several {
        items.retain(|item| {
            // A name and a route are given to one tab at a time.
            !matches!(item.id.as_str(), "zendia.tab.rename" | "zendia.tab.route_domain")
        });
    }
    for item in items.iter_mut() {
        match item.id.as_str() {
            "zendia.tab.close" if several => {
                item.label = format!("Close {count} Tabs");
                item.command = "tab.close_multiple".to_string();
                item.command_args = vec![("tab_ids".to_string(), list(&ids))];
            }
            "zendia.tab.close_others" => {
                item.command_args = vec![("tab_ids".to_string(), list(&ids))];
                item.enabled = !model.other_closable_tabs(&ids, window_id).is_empty();
            }
            "zendia.tab.move" => {
                if several {
                    item.label = format!("Move {count} Tabs");
                }
                for child in &mut item.children {
                    child.command_args = vec![("tab_ids".to_string(), list(&ids))];
                    child.enabled = match child.id.as_str() {
                        "zendia.tab.move.start" => !(one_section && section.starts_with(&ids)),
                        "zendia.tab.move.end" => !(one_section && section.ends_with(&ids)),
                        _ => window_keeps_a_tab,
                    };
                }
            }
            "zendia.tab.move_to_space" if several => {
                item.label = format!("Move {count} Tabs to Space");
                for child in &mut item.children {
                    let space = child
                        .command_args
                        .iter()
                        .find(|(key, _)| key == "space_id")
                        .and_then(|(_, value)| value.parse().ok())
                        .map(SpaceId);
                    let elsewhere = ids_where(&|tab| {
                        tab.kind == TabKind::Essential || tab.space_id.is_none() || tab.space_id != space
                    });
                    run_on_each(child, "tab.move_to_space", &elsewhere);
                }
            }
            "zendia.tab.add_split" if several => {
                let together = model
                    .split_group_for_tab(ids[0])
                    .is_some_and(|group| ids.iter().all(|id| group.tab_ids.contains(id)));
                if !together {
                    item.label = format!("Split {count} Tabs");
                    item.command = "split.tabs".to_string();
                    item.command_args = vec![
                        ("tab_ids".to_string(), list(&ids)),
                        ("direction".to_string(), "grid".to_string()),
                    ];
                    item.enabled = count <= crate::split::MAX_SPLIT_PANES;
                }
            }
            "zendia.tab.reload" if several => {
                item.label = format!("Reload {count} Tabs");
                run_on_each(item, "navigation.reload", &ids);
            }
            "zendia.tab.mute" if several => {
                let loud = ids_where(&|tab| !tab.is_muted);
                let (label, change) = if loud.is_empty() {
                    ("Unmute", &ids)
                } else {
                    ("Mute", &loud)
                };
                item.label = format!("{label} {count} Tabs");
                run_on_each(item, "tab.toggle_mute", change);
            }
            "zendia.tab.pin" if several => {
                if tabs.iter().all(|tab| tab.kind == TabKind::Pinned) {
                    item.label = format!("Unpin {count} Tabs");
                    run_on_each(item, "tab.unpin", &ids);
                } else {
                    item.label = format!("Pin {count} Tabs");
                    run_on_each(item, "tab.pin", &ids_where(&|tab| tab.kind == TabKind::Normal));
                }
            }
            "zendia.tab.essentials" if several => {
                let others = ids_where(&|tab| tab.kind != TabKind::Essential);
                if others.is_empty() {
                    item.label = format!("Remove {count} Tabs from Essentials");
                    run_on_each(item, "tab.remove_from_essentials", &ids);
                } else {
                    item.label = format!("Add {count} Tabs to Essentials");
                    run_on_each(item, "tab.add_to_essentials", &others);
                    item.enabled = model.essential_tabs().len() + others.len() <= 12;
                }
            }
            "zendia.tab.duplicate" if several => {
                item.label = format!("Duplicate {count} Tabs");
                run_on_each(item, "tab.duplicate", &ids);
            }
            "zendia.tab.unload" if several => {
                item.label = format!("Unload {count} Tabs");
                run_on_each(item, "tab.unload", &ids_where(&|tab| !model.is_tab_unloaded(tab.id)));
            }
            "zendia.tab.bookmark" if several => {
                item.label = format!("Bookmark {count} Tabs");
                let new = ids_where(&|tab| !model.is_url_bookmarked(&tab.url));
                item.enabled = !new.is_empty();
                item.command = "tab.bookmark".to_string();
                item.command_args = vec![("tab_ids".to_string(), list(&new))];
            }
            "zendia.tab.send_to_device" if several => {
                let sendable =
                    ids_where(&|tab| !model.private_tabs.contains(&tab.id) && is_sendable_sync_url(&tab.url));
                item.enabled = !sendable.is_empty();
                // Only web pages can go to a device: a blank tab or a local file is left out, and the row says so.
                item.label = if sendable.len() == count {
                    format!("Send {count} Tabs to Device")
                } else {
                    format!("Send {} of {count} Tabs to Device", sendable.len())
                };
                item.children = send_to_device_children_for(model, "", "");
                for child in &mut item.children {
                    if child.command == "tab.send_to_device" {
                        child.command_args.retain(|(key, _)| key == "device_id");
                        run_on_each(child, "tab.send_to_device", &sendable);
                    }
                }
            }
            _ => {}
        }
        // The keys act on the active tab, which may not be one of these.
        if several && item.command_args.iter().any(|(key, _)| key == "tab_ids") {
            item.shortcut_hint = None;
        }
    }
}

/// The rows of "Send Tab to Device" for a page, one for each signed-in device that takes tabs.
fn send_to_device_children_for(model: &BrowserModel, url: &str, title: &str) -> Vec<ResolvedMenuItem> {
    let devices: Vec<(String, String, String)> = model
        .sync
        .send_tab_targets()
        .into_iter()
        .map(|device| {
            (
                device.id.clone(),
                device.name.clone(),
                device_icon_name(device.device_type).to_string(),
            )
        })
        .collect();
    build_send_to_device_children(
        "zendia.tab.send",
        url,
        title,
        model.sync.status == crate::sync::SyncAccountStatus::SignedIn,
        &devices,
    )
}

/// Resolves the folder context menu for `folder_id` from the core's `MenuLocation::FolderContext` contributions.
pub fn build_folder_context_menu(
    model: &BrowserModel,
    folder_id: FolderId,
    key_table: Option<&KeyTable>,
) -> Vec<ResolvedMenuItem> {
    let mut items = resolve_contributed_menu(
        &model.contributions.menu_entries,
        MenuLocation::FolderContext,
        key_table,
        FOLDER_CONTEXT_GROUPS,
    );
    let collapsed = model.folder(folder_id).is_some_and(|folder| folder.collapsed);
    let parent = model.folder_parent(folder_id);
    let room_for_subfolder = model.folder_depth(folder_id) + 1 < crate::model::MAX_FOLDER_DEPTH;
    items.retain(|item| match item.id.as_str() {
        "zendia.folder.move_out" => parent.is_some(),
        "zendia.folder.new_subfolder" => room_for_subfolder,
        _ => true,
    });
    for item in &mut items {
        match item.id.as_str() {
            "zendia.folder.toggle_collapsed" => {
                item.label = if collapsed {
                    "Expand Folder".to_string()
                } else {
                    "Collapse Folder".to_string()
                };
            }
            "zendia.folder.new_tab" => {
                // After the folder's other tabs.
                let index = model.tabs.iter().filter(|tab| tab.folder_id == Some(folder_id)).count();
                item.command_args.push(("section".to_string(), "folder".to_string()));
                item.command_args.push(("index".to_string(), index.to_string()));
                item.command_args
                    .push(("folder_id".to_string(), folder_id.0.to_string()));
            }
            "zendia.folder.new_subfolder" => {
                item.command_args
                    .push(("parent_folder_id".to_string(), folder_id.0.to_string()));
            }
            "zendia.folder.move_out" => {
                // Out of the parent, right after it among the grandparent's folders.
                if let (Some(parent_id), Some(folder)) = (parent, model.folder(folder_id)) {
                    let grandparent = model.folder_parent(parent_id);
                    let siblings = model.child_folders(folder.space_id, grandparent);
                    let after_parent = siblings
                        .iter()
                        .position(|f| f.id == parent_id)
                        .map(|pos| pos + 1)
                        .unwrap_or(siblings.len());
                    item.command_args
                        .push(("target_index".to_string(), after_parent.to_string()));
                    if let Some(grandparent) = grandparent {
                        item.command_args
                            .push(("parent_folder_id".to_string(), grandparent.0.to_string()));
                    }
                }
            }
            _ => {}
        }
    }
    inject_arg_recursive(&mut items, "folder_id", &folder_id.0.to_string());
    items
}

/// Resolves the space context menu for `space_id` from the core's `MenuLocation::SpaceContext` contributions.
pub fn build_space_context_menu(
    model: &BrowserModel,
    space_id: SpaceId,
    key_table: Option<&KeyTable>,
) -> Vec<ResolvedMenuItem> {
    let mut items = resolve_contributed_menu(
        &model.contributions.menu_entries,
        MenuLocation::SpaceContext,
        key_table,
        SPACE_CONTEXT_GROUPS,
    );
    let is_active = model.active_space == Some(space_id);
    let has_normal_tabs = !model.normal_tabs_in_space(space_id).is_empty();
    let multi_space = model.spaces.len() > 1;
    for item in &mut items {
        match item.id.as_str() {
            "zendia.space.switch" => {
                item.enabled = !is_active;
            }
            "zendia.space.next" | "zendia.space.previous" => {
                item.enabled = multi_space;
            }
            "zendia.space.clear_tabs" => {
                item.enabled = has_normal_tabs;
            }
            _ => {}
        }
    }
    inject_arg_recursive(&mut items, "space_id", &space_id.0.to_string());
    items
}

fn inject_arg_recursive(items: &mut [ResolvedMenuItem], arg_key: &str, arg_value: &str) {
    for item in items {
        let should_inject = match arg_key {
            "tab_id" => {
                !item.command.is_empty()
                    && !matches!(
                        item.command.as_str(),
                        "tab.new" | "space.next" | "space.previous" | "space.switch"
                    )
            }
            "folder_id" => item.command.starts_with("folder.") || item.command == "share.open",
            "space_id" => matches!(
                item.command.as_str(),
                "space.switch" | "space.clear_tabs" | "folder.create" | "theme.picker.open" | "share.open"
            ),
            _ => false,
        };
        if should_inject && !item.command_args.iter().any(|(name, _)| name == arg_key) {
            item.command_args.push((arg_key.to_string(), arg_value.to_string()));
        }
        inject_arg_recursive(&mut item.children, arg_key, arg_value);
    }
}

/// Kind of element that triggered a page context menu (mirrors Ladybird's `WebView::ContextMenuKind`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PageContextMenuKind {
    #[default]
    Page,
    Link,
    Image,
    Media,
}

/// Media state for a media context menu (mirrors Ladybird's `Web::MediaContextMenu`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaMenuContext {
    pub media_url: Option<String>,
    pub is_video: bool,
    pub is_playing: bool,
    pub is_muted: bool,
    pub has_user_agent_controls: bool,
    pub is_looping: bool,
    pub is_fullscreen: bool,
    pub is_picture_in_picture: bool,
    pub can_enter_picture_in_picture: bool,
}

/// Core model representation of a page context menu request (mirrors `WebView::ContextMenuRequest` without Hub types).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageContextMenuRequest {
    pub tab_id: Option<TabId>,
    /// The address of the page the menu opened on.
    pub page_url: Option<String>,
    pub kind: PageContextMenuKind,
    pub position: (i32, i32),
    pub is_editable: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub selected_text: Option<String>,
    pub has_dictionary_lookup: bool,
    pub dictionary_lookup_text: Option<String>,
    pub misspelled_word: Option<String>,
    pub spelling_guesses: Vec<String>,
    /// Whether the Hunspell spell-check backend is active for editable fields.
    pub spell_check_available: bool,
    /// Current `layout.spellcheckDefault != 0` state for the editable "Check Spelling" checkbox.
    pub spell_check_enabled: bool,
    /// Installed dictionary `(bcp47_code, display_name)` pairs for the "Languages" submenu.
    pub spell_check_languages: Vec<(String, String)>,
    /// Active dictionary BCP-47 language codes checked in the "Languages" submenu.
    pub active_spell_check_languages: Vec<String>,
    pub makes_link_to_highlight: bool,
    pub has_link_to_highlight: bool,
    pub can_inspect_element: bool,
    pub link_url: Option<String>,
    pub has_link_navigation: bool,
    pub navigation_url: Option<String>,
    pub has_navigation: bool,
    pub has_image_bitmap: bool,
    pub image_mime_type: Option<String>,
    pub password_context: Option<PasswordContextMenuInfo>,
    pub media: Option<MediaMenuContext>,
    /// Enclosing post/card permalink for the hovered media element on feed pages (e.g. X `/status/<id>`).
    pub media_item_url: Option<String>,
    pub can_navigate_back: bool,
    pub can_navigate_forward: bool,
    pub can_view_source: bool,
    pub can_report_website_issue: bool,
    pub is_private: bool,
    pub supports_private_browsing_windows: bool,
    pub search_engine_name: Option<String>,
    /// Optional explicit put-back availability (`Some(true/false)` from live model; `None` defaults to `is_editable`).
    pub can_put_back: Option<bool>,
    /// Hide the "Ask <Site>" submenu when `settings.webchat_ask_menu` is disabled.
    pub webchat_ask_menu_hidden: bool,
    /// Preferred Web Chat Ask language tag (`"en"`, `"ja"`, …); defaults to `"en"`.
    pub webchat_active_language: Option<String>,
    /// Optional link anchor text captured when right-clicking a link.
    pub link_text: Option<String>,
    /// Whether the user is signed in to a Firefox account (for Send to Device submenus).
    pub sync_signed_in: bool,
    /// Send-Tab-capable remote devices `(device_id, device_name, icon_name)`.
    pub sync_devices: Vec<(String, String, String)>,
}

/// Saved-login & password-generation context when right-clicking a login/password field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasswordContextMenuInfo {
    pub origin: String,
    /// `"username"`, `"password"`, or `"new_password"`.
    pub role: String,
    pub is_locked: bool,
    pub can_generate_password: bool,
    /// Saved logins matching the field's origin: `(guid, label)`.
    pub matching_logins: Vec<(String, String)>,
}

fn is_sendable_sync_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// The icon of a row that names a folder: the folder's own, which may be an emoji.
fn folder_row_icon(icon: &str) -> String {
    match icon.trim() {
        "" | "folder" | "folder-open" => "folder".to_string(),
        emoji if !emoji.is_ascii() => format!("text:{emoji}"),
        name => name.to_string(),
    }
}

fn device_icon_name(kind: crate::sync::SyncDeviceType) -> &'static str {
    match kind {
        crate::sync::SyncDeviceType::Mobile => "device-phone",
        crate::sync::SyncDeviceType::Tablet => "device-tablet",
        _ => "device-desktop",
    }
}

fn build_send_to_device_children(
    prefix: &str,
    url: &str,
    title: &str,
    signed_in: bool,
    devices: &[(String, String, String)],
) -> Vec<ResolvedMenuItem> {
    if !signed_in {
        return vec![
            ResolvedMenuItem::action(format!("{prefix}.signin"), "Sign in to Send Tabs…", "account.sign_in")
                .with_arg("entrypoint", "send-tab-menu"),
        ];
    }
    let mut children = Vec::new();
    if devices.is_empty() {
        children
            .push(ResolvedMenuItem::action(format!("{prefix}.none"), "No Devices Connected", "").with_enabled(false));
        children.push(ResolvedMenuItem::separator(format!("{prefix}.sep")));
        children.push(ResolvedMenuItem::action(
            format!("{prefix}.connect"),
            "Connect Another Device…",
            "sync.manage_devices",
        ));
        return children;
    }
    for (id, name, icon) in devices {
        let mut item = ResolvedMenuItem::action(format!("{prefix}.dev.{id}"), name.clone(), "tab.send_to_device")
            .with_arg("device_id", id.clone())
            .with_arg("url", url)
            .with_arg("title", title);
        item.icon = Some(icon.clone());
        children.push(item);
    }
    if devices.len() > 1 {
        children.push(ResolvedMenuItem::separator(format!("{prefix}.all_sep")));
        let mut all = ResolvedMenuItem::action(format!("{prefix}.all"), "Send to All Devices", "tab.send_to_device")
            .with_arg("url", url)
            .with_arg("title", title);
        all.icon = Some("send-to-device".to_string());
        children.push(all);
    }
    children.push(ResolvedMenuItem::separator(format!("{prefix}.manage_sep")));
    children.push(ResolvedMenuItem::action(
        format!("{prefix}.manage"),
        "Manage Devices…",
        "sync.manage_devices",
    ));
    children
}

fn with_optional_tab(mut item: ResolvedMenuItem, tab_id: Option<TabId>) -> ResolvedMenuItem {
    if let Some(tab_id) = tab_id {
        item.command_args.push(("tab_id".to_string(), tab_id.0.to_string()));
    }
    item
}

/// Checks if selected text looks like a direct HTTP(S) URL, mirroring Ladybird's `WebView::url_from_text`.
pub fn url_from_selected_text(selected_text: &str) -> Option<String> {
    let trimmed = selected_text.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return None;
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        let rest = trimmed.split_once("://")?.1;
        if !rest.is_empty() && !rest.starts_with('/') {
            return Some(trimmed.to_string());
        }
    }
    None
}

fn copy_link_label_for_url(url: &str) -> &'static str {
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("mailto:") {
        "Copy Email Address"
    } else if lower.starts_with("tel:") {
        "Copy Phone Number"
    } else {
        "Copy Link"
    }
}

fn url_text_to_copy(url: &str) -> String {
    if let Some(rest) = url.strip_prefix("mailto:").or_else(|| url.strip_prefix("MAILTO:")) {
        rest.to_string()
    } else if let Some(rest) = url.strip_prefix("tel:").or_else(|| url.strip_prefix("TEL:")) {
        rest.to_string()
    } else {
        url.to_string()
    }
}

fn format_search_label(engine_name: &str, selected_text: &str) -> String {
    const MAX_LEN: usize = 32;
    let collapsed: String = selected_text.split_whitespace().collect::<Vec<_>>().join(" ");
    let truncated = if collapsed.chars().count() > MAX_LEN {
        let prefix: String = collapsed.chars().take(MAX_LEN).collect();
        format!("{prefix}…")
    } else {
        collapsed
    };
    format!("Search {engine_name} for \"{truncated}\"")
}

fn add_open_url_actions(items: &mut Vec<ResolvedMenuItem>, request: &PageContextMenuRequest, url: &str, prefix: &str) {
    items.push(with_optional_tab(
        ResolvedMenuItem::action(
            format!("{prefix}.open_new_tab"),
            "Open Link in New Tab",
            "page.open_link_in_new_tab",
        )
        .with_arg("url", url)
        .with_arg("activate", "false"),
        request.tab_id,
    ));
    if !request.is_private {
        items.push(with_optional_tab(
            ResolvedMenuItem::action(
                format!("{prefix}.open_new_window"),
                "Open Link in New Window",
                "page.open_link_in_new_window",
            )
            .with_arg("url", url),
            request.tab_id,
        ));
    }
    if request.supports_private_browsing_windows {
        items.push(with_optional_tab(
            ResolvedMenuItem::action(
                format!("{prefix}.open_private_window"),
                "Open Link in Private Window",
                "page.open_link_in_private_window",
            )
            .with_arg("url", url),
            request.tab_id,
        ));
    }
}

/// Whether an address names a file (its last path part has an extension), not a page.
fn looks_like_file(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let last = path.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
    path.matches('/').count() > 2
        && !path.ends_with('/')
        && last.rsplit_once('.').is_some_and(|(_, ext)| {
            !ext.is_empty() && ext.len() <= 5 && !matches!(ext, "html" | "htm" | "php" | "asp" | "aspx" | "jsp")
        })
}

fn is_engine_downloadable_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("ftp://")
        || lower.starts_with("ftps://")
        || lower.starts_with("magnet:")
}

fn add_link_actions(items: &mut Vec<ResolvedMenuItem>, request: &PageContextMenuRequest, url: &str) {
    add_open_url_actions(items, request, url, "ctx.link");
    items.push(ResolvedMenuItem::separator("ctx.link.sep"));
    items.push(
        ResolvedMenuItem::action("ctx.link.copy", copy_link_label_for_url(url), "page.copy_link")
            .with_arg("url", url_text_to_copy(url)),
    );
    items.push(with_optional_tab(
        ResolvedMenuItem::action("ctx.link.download", "Download Linked File", "page.download_link")
            .with_arg("url", url),
        request.tab_id,
    ));
    items.push(with_optional_tab(
        ResolvedMenuItem::action("ctx.link.save_as", "Save Link As…", "page.save_link_as").with_arg("url", url),
        request.tab_id,
    ));
    if !request.is_private && is_sendable_sync_url(url) {
        let title = request.link_text.as_deref().unwrap_or(url);
        let mut send_sub = ResolvedMenuItem::action("ctx.link.send_to_device", "Send Link to Device", "")
            .with_kind(MenuEntryKind::Submenu);
        send_sub.keeps_menu_open = true;
        send_sub.children = build_send_to_device_children(
            "ctx.link.send",
            url,
            title,
            request.sync_signed_in,
            &request.sync_devices,
        );
        items.push(send_sub);
    }
}

/// Gives the rows about the link to `url` its words, which the page tells after the menu is open: they name the tab sent
/// to a device and the link asked about, where the address stood in.
pub fn set_link_text(items: &mut [ResolvedMenuItem], url: &str, text: &str) {
    for item in items {
        let has = |key: &str| item.command_args.iter().any(|(k, v)| k == key && v == url);
        if has("link_url") {
            item.command_args.retain(|(key, _)| key != "link_text");
            item.command_args.push(("link_text".to_string(), text.to_string()));
        } else if has("url") && has("title") {
            for (key, value) in &mut item.command_args {
                if key == "title" {
                    *value = text.to_string();
                }
            }
        }
        set_link_text(&mut item.children, url, text);
    }
}

fn add_password_actions(items: &mut Vec<ResolvedMenuItem>, request: &PageContextMenuRequest) {
    if !request.is_editable {
        return;
    }
    let Some(pw) = request.password_context.as_ref() else {
        return;
    };
    let mut added = false;
    if pw.can_generate_password {
        items.push(with_optional_tab(
            ResolvedMenuItem::action(
                "ctx.password.generate",
                "Use a Generated Password",
                "login.generate_password",
            ),
            request.tab_id,
        ));
        added = true;
    }
    let mut children = Vec::new();
    if pw.is_locked {
        children.push(
            ResolvedMenuItem::action("ctx.password.unlock", "Unlock Passwords…", "settings.open")
                .with_arg("group", "passwords"),
        );
    } else {
        for (idx, (guid, label)) in pw.matching_logins.iter().take(15).enumerate() {
            children.push(with_optional_tab(
                ResolvedMenuItem::action(format!("ctx.password.fill.{idx}"), label.clone(), "login.fill_saved")
                    .with_arg("guid", guid.clone()),
                request.tab_id,
            ));
        }
        if !pw.matching_logins.is_empty() {
            children.push(ResolvedMenuItem::separator("ctx.password.menu.sep"));
        }
        children.push(ResolvedMenuItem::action(
            "ctx.password.manage",
            "Manage Passwords",
            "passwords.open",
        ));
    }
    if !children.is_empty() {
        let mut sub = ResolvedMenuItem::action("ctx.password.menu", "Passwords", "").with_kind(MenuEntryKind::Submenu);
        sub.children = children;
        items.push(sub);
        added = true;
    }
    if added {
        items.push(ResolvedMenuItem::separator("ctx.password.sep"));
    }
}

fn add_text_edit_actions(items: &mut Vec<ResolvedMenuItem>, request: &PageContextMenuRequest, has_selected_text: bool) {
    if request.is_editable {
        items.push(
            with_optional_tab(
                ResolvedMenuItem::action("ctx.edit.undo", "Undo", "page.undo").with_enabled(request.can_undo),
                request.tab_id,
            )
            .with_shortcut(Some("Ctrl+Z".to_string())),
        );
        items.push(
            with_optional_tab(
                ResolvedMenuItem::action("ctx.edit.redo", "Redo", "page.redo").with_enabled(request.can_redo),
                request.tab_id,
            )
            .with_shortcut(Some("Ctrl+Shift+Z".to_string())),
        );
        items.push(ResolvedMenuItem::separator("ctx.edit.undo_sep"));
        items.push(
            with_optional_tab(
                ResolvedMenuItem::action("ctx.edit.cut", "Cut", "page.cut"),
                request.tab_id,
            )
            .with_shortcut(Some("Ctrl+X".to_string())),
        );
    }
    if request.is_editable || has_selected_text {
        items.push(
            with_optional_tab(
                ResolvedMenuItem::action("ctx.edit.copy", "Copy", "page.copy"),
                request.tab_id,
            )
            .with_shortcut(Some("Ctrl+C".to_string())),
        );
    }
    if request.is_editable {
        items.push(
            with_optional_tab(
                ResolvedMenuItem::action("ctx.edit.paste", "Paste", "page.paste").with_arg("match_style", "false"),
                request.tab_id,
            )
            .with_shortcut(Some("Ctrl+V".to_string())),
        );
        items.push(
            with_optional_tab(
                ResolvedMenuItem::action(
                    "ctx.edit.paste_match",
                    "Paste and Match Style",
                    "page.paste_and_match_style",
                )
                .with_arg("match_style", "true"),
                request.tab_id,
            )
            .with_shortcut(Some("Ctrl+Shift+V".to_string())),
        );
        items.push(
            with_optional_tab(
                ResolvedMenuItem::action("ctx.edit.select_all", "Select All", "page.select_all"),
                request.tab_id,
            )
            .with_shortcut(Some("Ctrl+A".to_string())),
        );
    }
}

fn add_look_up_action(items: &mut Vec<ResolvedMenuItem>, request: &PageContextMenuRequest) {
    if !request.has_dictionary_lookup {
        return;
    }
    let mut item = with_optional_tab(
        ResolvedMenuItem::action("ctx.lookup", "Look Up", "page.look_up"),
        request.tab_id,
    );
    if let Some(text) = &request.dictionary_lookup_text {
        item = item.with_arg("text", text);
    }
    items.push(item);
}

fn add_search_action(items: &mut Vec<ResolvedMenuItem>, request: &PageContextMenuRequest) {
    let (Some(engine), Some(selected)) = (&request.search_engine_name, &request.selected_text) else {
        return;
    };
    if selected.trim().is_empty() {
        return;
    }
    items.push(with_optional_tab(
        ResolvedMenuItem::action(
            "ctx.search_selected",
            format_search_label(engine, selected),
            "page.search_selected_text",
        )
        .with_arg("query", selected),
        request.tab_id,
    ));
}

fn add_spelling_actions(items: &mut Vec<ResolvedMenuItem>, request: &PageContextMenuRequest) {
    let Some(word) = &request.misspelled_word else {
        return;
    };
    if request.spelling_guesses.is_empty() {
        items.push(
            ResolvedMenuItem::action("ctx.spelling.none", "No Guesses Found", "")
                .with_icon("info")
                .with_enabled(false),
        );
    } else {
        for (idx, guess) in request.spelling_guesses.iter().enumerate() {
            items.push(with_optional_tab(
                ResolvedMenuItem::action(
                    format!("ctx.spelling.guess.{idx}"),
                    guess.clone(),
                    "page.replace_misspelling",
                )
                .with_arg("replacement", guess)
                .with_icon("spelling"),
                request.tab_id,
            ));
        }
    }
    items.push(ResolvedMenuItem::separator("ctx.spelling.sep"));
    items.push(with_optional_tab(
        ResolvedMenuItem::action("ctx.spelling.ignore", "Ignore Spelling", "page.ignore_misspelling")
            .with_arg("word", word)
            .with_icon("close"),
        request.tab_id,
    ));
    items.push(with_optional_tab(
        ResolvedMenuItem::action("ctx.spelling.learn", "Add to Dictionary", "page.learn_misspelling")
            .with_arg("word", word)
            .with_icon("add"),
        request.tab_id,
    ));
}

fn add_spell_check_toggle_and_languages(items: &mut Vec<ResolvedMenuItem>, request: &PageContextMenuRequest) {
    if !request.is_editable || (!request.spell_check_available && request.spell_check_languages.is_empty()) {
        return;
    }
    items.push(ResolvedMenuItem::separator("ctx.spellcheck.sep"));
    let toggle_next = if request.spell_check_enabled { "false" } else { "true" };
    items.push(
        ResolvedMenuItem::action("ctx.spellcheck.toggle", "Check Spelling", "spellcheck.set_enabled")
            .with_arg("enabled", toggle_next)
            .with_icon("spelling")
            .with_kind(MenuEntryKind::Checkable {
                checked: request.spell_check_enabled,
            }),
    );
    if request.spell_check_enabled && !request.spell_check_languages.is_empty() {
        let children: Vec<ResolvedMenuItem> = request
            .spell_check_languages
            .iter()
            .map(|(code, name)| {
                let checked = request
                    .active_spell_check_languages
                    .iter()
                    .any(|active| active.eq_ignore_ascii_case(code));
                ResolvedMenuItem::action(
                    format!("ctx.spellcheck.lang.{code}"),
                    name.clone(),
                    "spellcheck.toggle_language",
                )
                .with_arg("language", code)
                .with_kind(MenuEntryKind::Checkable { checked })
            })
            .collect();
        let mut submenu = ResolvedMenuItem::action("ctx.spellcheck.languages", "Languages", "")
            .with_icon("languages")
            .with_kind(MenuEntryKind::Submenu);
        submenu.children = children;
        items.push(submenu);
    }
}

fn add_copy_link_to_highlight_action(items: &mut Vec<ResolvedMenuItem>, request: &PageContextMenuRequest) {
    if request.makes_link_to_highlight {
        items.push(with_optional_tab(
            ResolvedMenuItem::action(
                "ctx.copy_link_to_highlight",
                "Copy Link to Highlight",
                "page.copy_link_to_highlight",
            )
            .with_icon("link")
            .with_enabled(request.has_link_to_highlight),
            request.tab_id,
        ));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AskTargetKind {
    Editable,
    Selection,
    Video,
    Image,
    Link,
    Page,
}

impl AskTargetKind {
    fn submenu_label(self) -> &'static str {
        match self {
            Self::Editable | Self::Selection => "Selected Text",
            Self::Video => "Video Frame",
            Self::Image => "Image",
            Self::Link => "Linked Page",
            Self::Page => "This Page",
        }
    }

    fn slug(self) -> &'static str {
        match self {
            Self::Editable => "editable",
            Self::Selection => "selection",
            Self::Video => "video",
            Self::Image => "image",
            Self::Link => "link",
            Self::Page => "page",
        }
    }
}

const ASK_LANGUAGES: &[(&str, &str, Option<&str>)] = &[
    ("en", "English", None),
    ("es", "Spanish", Some("Español")),
    ("fr", "French", Some("Français")),
    ("de", "German", Some("Deutsch")),
    ("it", "Italian", Some("Italiano")),
    ("pt", "Portuguese", Some("Português")),
    ("nl", "Dutch", Some("Nederlands")),
    ("ru", "Russian", Some("Русский")),
    ("ja", "Japanese", Some("日本語")),
    ("ko", "Korean", Some("한국어")),
    ("zh-CN", "Chinese (Simplified)", Some("简体中文")),
    ("zh-TW", "Chinese (Traditional)", Some("繁體中文")),
    ("ar", "Arabic", Some("العربية")),
    ("hi", "Hindi", Some("हिन्दी")),
    ("tr", "Turkish", Some("Türkçe")),
    ("pl", "Polish", Some("Polski")),
    ("vi", "Vietnamese", Some("Tiếng Việt")),
    ("id", "Indonesian", Some("Bahasa Indonesia")),
];

fn ask_kinds_for_request(request: &PageContextMenuRequest) -> Vec<AskTargetKind> {
    let mut kinds = Vec::new();
    let has_selection = request.selected_text.as_deref().is_some_and(|s| !s.trim().is_empty());
    if has_selection {
        kinds.push(if request.is_editable {
            AskTargetKind::Editable
        } else {
            AskTargetKind::Selection
        });
    }
    let is_video = request.media.as_ref().is_some_and(|m| m.is_video);
    let is_image = request.kind == PageContextMenuKind::Image || request.has_image_bitmap;
    if is_video {
        kinds.push(AskTargetKind::Video);
    } else if is_image {
        kinds.push(AskTargetKind::Image);
    }
    if request
        .link_url
        .as_deref()
        .is_some_and(|u| u.starts_with("http://") || u.starts_with("https://"))
    {
        kinds.push(AskTargetKind::Link);
    }
    if kinds.is_empty() || !request.is_editable {
        kinds.push(AskTargetKind::Page);
    }
    // Media comes before non-editable selection when clicking directly on media (`ZendiaWebChatMenu.#kindsOf`).
    if kinds.first() != Some(&AskTargetKind::Editable)
        && (is_image || is_video)
        && let Some(sel_pos) = kinds.iter().position(|k| *k == AskTargetKind::Selection)
    {
        kinds.remove(sel_pos);
        kinds.insert(1.min(kinds.len()), AskTargetKind::Selection);
    }
    kinds
}

struct AskItemCtx<'a> {
    kind: AskTargetKind,
    site_id: &'a str,
    lang_code: &'a str,
    lang_name: &'a str,
    request: &'a PageContextMenuRequest,
}

impl AskItemCtx<'_> {
    fn item(
        &self,
        id: impl Into<String>,
        prompt_id: &str,
        label_template: &str,
        prompt_template: &str,
        send: bool,
    ) -> ResolvedMenuItem {
        let mut item = ResolvedMenuItem::action(id, label_template.replace("{{lang}}", self.lang_name), "webchat.ask")
            .with_arg("site_id", self.site_id)
            .with_arg("prompt_id", prompt_id)
            .with_arg("kind", self.kind.slug())
            .with_arg("lang", self.lang_code)
            .with_arg("send", if send { "true" } else { "false" })
            .with_arg("prompt", prompt_template.replace("{{lang}}", self.lang_name));
        if let Some(tab_id) = self.request.tab_id {
            item = item.with_arg("tab_id", tab_id.0.to_string());
        }
        if self.kind == AskTargetKind::Link {
            if let Some(url) = &self.request.link_url {
                item = item.with_arg("link_url", url);
            }
            if let Some(text) = &self.request.link_text {
                item = item.with_arg("link_text", text);
            }
        }
        if matches!(self.kind, AskTargetKind::Image | AskTargetKind::Video) {
            if let Some(url) = self
                .request
                .media
                .as_ref()
                .and_then(|m| m.media_url.as_deref())
                .or(self.request.navigation_url.as_deref())
            {
                item = item.with_arg("media_url", url);
            }
            item = item
                .with_arg("click_x", self.request.position.0.to_string())
                .with_arg("click_y", self.request.position.1.to_string());
        }
        if label_template.contains("{{lang}}") {
            item = item
                .with_arg("label_template", label_template)
                .with_arg("prompt_template", prompt_template);
        }
        item
    }
}

fn build_ask_kind_items(
    prefix: &str,
    kind: AskTargetKind,
    site_id: &str,
    request: &PageContextMenuRequest,
    lang_code: &str,
    lang_name: &str,
) -> Vec<ResolvedMenuItem> {
    let ctx = AskItemCtx {
        kind,
        site_id,
        lang_code,
        lang_name,
        request,
    };
    let selected_text = request.selected_text.as_deref();
    let mut out = Vec::new();
    match kind {
        AskTargetKind::Editable => {
            out.push(ctx.item(
                format!("{prefix}.explain"),
                "explain",
                "Explain in {{lang}}",
                "Explain this in plain words in {{lang}}",
                true,
            ));
            out.push(ctx.item(
                format!("{prefix}.translate"),
                "translate",
                "Translate to {{lang}}",
                "Translate this into {{lang}}",
                true,
            ));
            out.push(ctx.item(
                format!("{prefix}.rewrite"),
                "rewrite",
                "Rewrite",
                "Rewrite this so it reads better",
                true,
            ));
            out.push(ctx.item(
                format!("{prefix}.grammar"),
                "grammar",
                "Fix Spelling and Grammar",
                "Fix the spelling and grammar of this",
                true,
            ));
            out.push(ctx.item(
                format!("{prefix}.shorter"),
                "shorter",
                "Make Shorter",
                "Make this shorter without losing anything that matters",
                true,
            ));
            out.push(ctx.item(
                format!("{prefix}.longer"),
                "longer",
                "Make Longer",
                "Expand this with a little more detail",
                true,
            ));
            let tones: Vec<ResolvedMenuItem> = ["Formal", "Friendly", "Confident", "Casual"]
                .iter()
                .map(|tone| {
                    let lower = tone.to_ascii_lowercase();
                    ctx.item(
                        format!("{prefix}.tone.{lower}"),
                        &format!("tone-{lower}"),
                        tone,
                        &format!("Rewrite this in a {lower} tone"),
                        true,
                    )
                })
                .collect();
            let mut tone_menu =
                ResolvedMenuItem::action(format!("{prefix}.tone"), "Change Tone", "").with_kind(MenuEntryKind::Submenu);
            tone_menu.children = tones;
            out.push(tone_menu);
        }
        AskTargetKind::Selection => {
            let word_count = selected_text.map(|t| t.split_whitespace().count()).unwrap_or(0);
            out.push(ctx.item(
                format!("{prefix}.explain"),
                "explain",
                "Explain in {{lang}}",
                "Explain this in plain words in {{lang}}",
                true,
            ));
            out.push(ctx.item(
                format!("{prefix}.summarize"),
                "summarize",
                "Summarize in {{lang}}",
                "Summarize this in a few short bullet points in {{lang}}",
                true,
            ));
            out.push(ctx.item(
                format!("{prefix}.translate"),
                "translate",
                "Translate to {{lang}}",
                "Translate this into {{lang}}",
                true,
            ));
            if word_count > 0 && word_count <= 4 {
                out.push(ctx.item(
                    format!("{prefix}.define"),
                    "define",
                    "Define in {{lang}}",
                    "Define this in two or three sentences in {{lang}}",
                    true,
                ));
            }
            out.push(ctx.item(
                format!("{prefix}.factcheck"),
                "factcheck",
                "Fact-Check in {{lang}}",
                "Fact-check this with sources in {{lang}}",
                true,
            ));
            out.push(ctx.item(
                format!("{prefix}.reply"),
                "reply",
                "Draft a Reply",
                "Draft a short, plain reply to this message",
                true,
            ));
        }
        AskTargetKind::Image | AskTargetKind::Video => {
            out.push(ctx.item(
                format!("{prefix}.describe"),
                "describe",
                "Describe in {{lang}}",
                "Describe what this shows in {{lang}}",
                true,
            ));
            out.push(ctx.item(
                format!("{prefix}.ocr"),
                "ocr",
                "Extract Text",
                "Write out all the text in this image",
                true,
            ));
            out.push(ctx.item(
                format!("{prefix}.translate_image"),
                "translate-image",
                "Translate Text in Image to {{lang}}",
                "Translate the text in this image into {{lang}}",
                true,
            ));
            out.push(ctx.item(
                format!("{prefix}.explain_image"),
                "explain-image",
                "Explain in {{lang}}",
                "Explain what this is and what it means in {{lang}}",
                true,
            ));
        }
        AskTargetKind::Link => {
            out.push(ctx.item(
                format!("{prefix}.summarize_link"),
                "summarize-link",
                "Summarize Linked Page in {{lang}}",
                "Summarize this linked page in a few short bullet points in {{lang}}",
                true,
            ));
        }
        AskTargetKind::Page => {
            out.push(ctx.item(
                format!("{prefix}.summarize_page"),
                "summarize-page",
                "Summarize Page in {{lang}}",
                "Summarize this page in a few short bullet points in {{lang}}",
                true,
            ));
            out.push(ctx.item(
                format!("{prefix}.key_points"),
                "key-points",
                "Key Points and Action Items in {{lang}}",
                "List the key points and action items of this page in {{lang}}",
                true,
            ));
            out.push(ctx.item(
                format!("{prefix}.translate_page"),
                "translate-page",
                "Translate Page to {{lang}}",
                "Translate this page into {{lang}}",
                true,
            ));
        }
    }
    out.push(ctx.item(
        format!("{prefix}.custom"),
        "ask",
        "Ask…",
        &format!("Ask about this {}", kind.slug()),
        false,
    ));
    out
}

fn build_ask_language_submenu(active_lang: &str) -> ResolvedMenuItem {
    let mut menu = ResolvedMenuItem::action(ASK_LANGUAGE_MENU_ID, format!("Language: {active_lang}"), "")
        .with_kind(MenuEntryKind::Submenu);
    menu.children = ASK_LANGUAGES
        .iter()
        .map(|(code, name, native)| {
            let label = match native {
                Some(n) => format!("{name} \u{00b7} {n}"),
                None => (*name).to_string(),
            };
            let mut item = ResolvedMenuItem::action(format!("{ASK_LANGUAGE_MENU_ID}.{code}"), label, "")
                .with_kind(MenuEntryKind::Checkable {
                    checked: *name == active_lang,
                })
                .with_arg("lang_code", *code)
                .with_arg("lang_name", *name);
            item.keeps_menu_open = true;
            item
        })
        .collect();
    menu
}

fn contextualize_page_ask_submenu(ask: &mut ResolvedMenuItem, request: &PageContextMenuRequest) {
    let site_row: Vec<ResolvedMenuItem> = ask
        .children
        .iter()
        .take_while(|child| ask_site_pick(child).is_some())
        .cloned()
        .collect();
    let active_site_id = site_row
        .iter()
        .find(|child| matches!(child.kind, MenuEntryKind::Checkable { checked: true }))
        .and_then(ask_site_pick)
        .map(|id| id.0)
        .or_else(|| {
            ask.icon
                .as_deref()
                .map(|i| i.strip_prefix("chat-site:").unwrap_or(i).to_string())
        })
        .unwrap_or_else(|| "chatgpt".to_string());

    let kinds = ask_kinds_for_request(request);
    let lang_code = request.webchat_active_language.as_deref().unwrap_or("en");
    let lang_name = crate::webchat::language_name(lang_code);
    let mut children = Vec::new();
    if !site_row.is_empty() {
        children.extend(site_row);
        children.push(ResolvedMenuItem::separator("zendia.page.ask.sites.sep"));
    }

    if let Some((&first, rest)) = kinds.split_first() {
        children.extend(build_ask_kind_items(
            &format!("zendia.page.ask.{}", first.slug()),
            first,
            &active_site_id,
            request,
            lang_code,
            &lang_name,
        ));
        if !rest.is_empty() {
            children.push(ResolvedMenuItem::separator("zendia.page.ask.secondary.sep"));
            for &kind in rest {
                let mut sub = ResolvedMenuItem::action(
                    format!("zendia.page.ask.kind.{}", kind.slug()),
                    kind.submenu_label(),
                    "",
                )
                .with_kind(MenuEntryKind::Submenu);
                sub.children = build_ask_kind_items(
                    &format!("zendia.page.ask.kind.{}", kind.slug()),
                    kind,
                    &active_site_id,
                    request,
                    lang_code,
                    &lang_name,
                );
                children.push(sub);
            }
        }
    }

    children.push(ResolvedMenuItem::separator("zendia.page.ask.footer.sep"));
    children.push(build_ask_language_submenu(&lang_name));
    let mut screen = with_optional_tab(
        ResolvedMenuItem::action(
            "zendia.page.ask.region",
            "Ask About Part of the Screen…",
            "webchat.ask_region",
        )
        .with_arg("site_id", &active_site_id),
        request.tab_id,
    );
    if active_site_id == ASK_ALL_SITE_ID {
        screen = screen.with_arg("all", "true");
    }
    screen.icon = Some("screenshot".to_string());
    children.push(screen);
    children.push(
        ResolvedMenuItem::action("zendia.page.ask.hint", "Shift-click to edit before sending", "").with_enabled(false),
    );
    ask.children = children;
}

fn add_contributed_page_entries(
    items: &mut Vec<ResolvedMenuItem>,
    request: &PageContextMenuRequest,
    contributions: &[MenuEntry],
    key_table: Option<&KeyTable>,
) {
    let mut contributed =
        resolve_contributed_menu(contributions, MenuLocation::PageContext, key_table, PAGE_CONTEXT_GROUPS);
    if contributed.is_empty() {
        return;
    }
    // Contextualize Zendia's Ask, split, and Glance contributions (`AM-05`).
    let link_url = request.link_url.as_deref();
    // Not for mail and phone links (`nsContextMenu`: `onLink && !onMailtoLink && !onTelLink`).
    let glanceable = link_url.is_some_and(|url| {
        let scheme = url.split(':').next().unwrap_or("").to_ascii_lowercase();
        scheme != "mailto" && scheme != "tel"
    });
    if !glanceable {
        contributed.retain(|item| item.command != "glance.open" && item.command != "background_tabs.new");
    }
    if request.webchat_ask_menu_hidden {
        contributed.retain(|item| item.id.as_str() != PAGE_ASK_MENU_ID);
    }
    let mut ask_idx = None;
    for (idx, item) in contributed.iter_mut().enumerate() {
        if item.id.as_str() == PAGE_ASK_MENU_ID {
            contextualize_page_ask_submenu(item, request);
            ask_idx = Some(idx);
        }
        if item.command == "split.open_url" || item.command == "glance.open" || item.command == "background_tabs.new" {
            match link_url {
                Some(url) => {
                    item.command_args.push(("url".to_string(), url.to_string()));
                    if item.command == "split.open_url" {
                        item.label = "Open Link in Split View".to_string();
                    }
                }
                None => {
                    if item.command == "split.open_url" {
                        item.command = "split.new_empty".to_string();
                    }
                }
            }
        }
        if let Some(tab_id) = request.tab_id
            && !item.command.is_empty()
            && !item.command_args.iter().any(|(k, _)| k == "tab_id")
        {
            item.command_args.push(("tab_id".to_string(), tab_id.0.to_string()));
        }
    }
    if request.is_editable && request.can_put_back.unwrap_or(true) {
        let put_back_item = with_optional_tab(
            ResolvedMenuItem::action("zendia.page.put_back", "Put the Chat's Reply Here", "webchat.put_reply"),
            request.tab_id,
        );
        if let Some(idx) = ask_idx {
            contributed.insert(idx + 1, put_back_item);
        } else {
            contributed.push(put_back_item);
        }
    }
    items.push(ResolvedMenuItem::separator("ctx.contributions.sep"));
    items.extend(contributed);
}

fn add_inspect_element_action(items: &mut Vec<ResolvedMenuItem>, request: &PageContextMenuRequest) {
    // Always offer Inspect Element on page context menus even before DevTools is active: invoking it enables
    // DevTools, launches the client, and inspects the target element.
    let _ = request.can_inspect_element;
    items.push(ResolvedMenuItem::separator("ctx.inspect.sep"));
    items.push(with_optional_tab(
        ResolvedMenuItem::action("ctx.inspect", "Inspect Element", "page.inspect_element"),
        request.tab_id,
    ));
}

/// Builds a page, link, image, media, or selected-text context menu following Ladybird's `UI/Qt/ContextMenus.cpp`
/// strictly in entries, order, separators, conditions, and enabled states, then injects contributed
/// [`MenuLocation::PageContext`] entries (Zendia's Ask, Split View, Glance, and any extension items).
pub fn build_page_context_menu(
    request: &PageContextMenuRequest,
    contributions: &[MenuEntry],
    key_table: Option<&KeyTable>,
) -> Vec<ResolvedMenuItem> {
    let mut items = Vec::new();

    match request.kind {
        PageContextMenuKind::Page => {
            if let Some(selected) = &request.selected_text
                && let Some(url) = url_from_selected_text(selected)
            {
                add_look_up_action(&mut items, request);
                add_open_url_actions(&mut items, request, &url, "ctx.selected_link");
                items.push(ResolvedMenuItem::separator("ctx.selected_link.sep1"));
                add_text_edit_actions(&mut items, request, true);
                items.push(ResolvedMenuItem::separator("ctx.selected_link.sep2"));
                add_copy_link_to_highlight_action(&mut items, request);
                items.push(ResolvedMenuItem::separator("ctx.selected_link.sep_highlights"));
                add_search_action(&mut items, request);
                add_contributed_page_entries(&mut items, request, contributions, key_table);
                add_inspect_element_action(&mut items, request);
                return collapse_separators(items);
            }
            build_plain_page_items(&mut items, request, contributions, key_table);
        }
        PageContextMenuKind::Link => {
            if let Some(link_url) = &request.link_url {
                add_link_actions(&mut items, request, link_url);
                add_copy_link_to_highlight_action(&mut items, request);
                add_contributed_page_entries(&mut items, request, contributions, key_table);
                add_inspect_element_action(&mut items, request);
            } else {
                build_plain_page_items(&mut items, request, contributions, key_table);
            }
        }
        PageContextMenuKind::Image => {
            if let Some(image_url) = &request.navigation_url {
                if let Some(link_url) = &request.link_url {
                    add_link_actions(&mut items, request, link_url);
                    items.push(ResolvedMenuItem::separator("ctx.image.link_sep"));
                }
                items.push(with_optional_tab(
                    ResolvedMenuItem::action(
                        "ctx.image.open_new_tab",
                        "Open Image in New Tab",
                        "page.open_image_in_new_tab",
                    )
                    .with_arg("url", image_url)
                    .with_arg("activate", "false"),
                    request.tab_id,
                ));
                items.push(with_optional_tab(
                    ResolvedMenuItem::action("ctx.image.open", "Open Image", "navigation.load_url")
                        .with_arg("input", image_url),
                    request.tab_id,
                ));
                items.push(ResolvedMenuItem::separator("ctx.image.copy_sep"));
                items.push(with_optional_tab(
                    ResolvedMenuItem::action("ctx.image.copy", "Copy Image", "page.copy_image")
                        .with_enabled(request.has_image_bitmap),
                    request.tab_id,
                ));
                items.push(
                    ResolvedMenuItem::action(
                        "ctx.image.copy_address",
                        "Copy Image Address",
                        "page.copy_image_address",
                    )
                    .with_arg("url", url_text_to_copy(image_url)),
                );
                // The download manager's group (`add_zendia_download_group`) has "Download Image" too; this one is only
                // for where that group is not shown (private windows, editable fields), so the menu never has two.
                if is_engine_downloadable_url(image_url) && (request.is_private || request.is_editable) {
                    items.push(with_optional_tab(
                        ResolvedMenuItem::action("ctx.image.download", "Download Image", "page.download_image")
                            .with_arg("url", image_url),
                        request.tab_id,
                    ));
                }
                let mut save = with_optional_tab(
                    ResolvedMenuItem::action("ctx.image.save", "Save Image As…", "page.save_image")
                        .with_arg("url", image_url),
                    request.tab_id,
                );
                if let Some(mime) = &request.image_mime_type {
                    save = save.with_arg("mime_type", mime);
                }
                items.push(save);
                add_contributed_page_entries(&mut items, request, contributions, key_table);
                add_inspect_element_action(&mut items, request);
            } else {
                build_plain_page_items(&mut items, request, contributions, key_table);
            }
        }
        PageContextMenuKind::Media => {
            if let Some(media) = &request.media {
                items.push(with_optional_tab(
                    ResolvedMenuItem::action(
                        "ctx.media.play",
                        if media.is_playing { "Pause" } else { "Play" },
                        "media.toggle_play",
                    ),
                    request.tab_id,
                ));
                items.push(with_optional_tab(
                    ResolvedMenuItem::action(
                        "ctx.media.mute",
                        if media.is_muted { "Unmute" } else { "Mute" },
                        "media.toggle_mute",
                    ),
                    request.tab_id,
                ));
                items.push(with_optional_tab(
                    ResolvedMenuItem::action(
                        "ctx.media.controls",
                        if media.has_user_agent_controls {
                            "Hide Controls"
                        } else {
                            "Show Controls"
                        },
                        "media.toggle_controls",
                    ),
                    request.tab_id,
                ));
                items.push(with_optional_tab(
                    ResolvedMenuItem::action("ctx.media.loop", "Loop", "media.toggle_loop")
                        .with_icon("loop")
                        .with_kind(MenuEntryKind::Checkable {
                            checked: media.is_looping,
                        }),
                    request.tab_id,
                ));
                items.push(ResolvedMenuItem::separator("ctx.media.sep1"));
                if media.is_picture_in_picture {
                    items.push(with_optional_tab(
                        ResolvedMenuItem::action("ctx.media.pip", "Exit Picture in Picture", "media.toggle_pip"),
                        request.tab_id,
                    ));
                } else if media.can_enter_picture_in_picture {
                    items.push(with_optional_tab(
                        ResolvedMenuItem::action("ctx.media.pip", "Picture in Picture", "media.toggle_pip"),
                        request.tab_id,
                    ));
                }
                if media.is_video && media.is_fullscreen {
                    items.push(with_optional_tab(
                        ResolvedMenuItem::action("ctx.media.fullscreen", "Exit Full Screen", "media.toggle_fullscreen"),
                        request.tab_id,
                    ));
                } else if media.is_video {
                    items.push(with_optional_tab(
                        ResolvedMenuItem::action("ctx.media.fullscreen", "Full Screen", "media.toggle_fullscreen"),
                        request.tab_id,
                    ));
                }
                items.push(ResolvedMenuItem::separator("ctx.media.sep2"));
                if let Some(url) = &media.media_url {
                    if request.has_navigation {
                        items.push(with_optional_tab(
                            ResolvedMenuItem::action(
                                "ctx.media.open_new_tab",
                                if media.is_video {
                                    "Open Video in New Tab"
                                } else {
                                    "Open Audio in New Tab"
                                },
                                "page.open_media_in_new_tab",
                            )
                            .with_arg("url", url)
                            .with_arg("activate", "false"),
                            request.tab_id,
                        ));
                        items.push(with_optional_tab(
                            ResolvedMenuItem::action(
                                "ctx.media.open",
                                if media.is_video { "Open Video" } else { "Open Audio" },
                                "navigation.load_url",
                            )
                            .with_arg("input", url),
                            request.tab_id,
                        ));
                    }
                    items.push(
                        ResolvedMenuItem::action(
                            "ctx.media.copy_address",
                            if media.is_video {
                                "Copy Video Address"
                            } else {
                                "Copy Audio Address"
                            },
                            "page.copy_media_address",
                        )
                        .with_arg("url", url_text_to_copy(url)),
                    );
                }
                add_contributed_page_entries(&mut items, request, contributions, key_table);
                add_inspect_element_action(&mut items, request);
            } else {
                build_plain_page_items(&mut items, request, contributions, key_table);
            }
        }
    }

    add_zendia_download_group(&mut items, request);
    collapse_separators(items)
}

/// Zendia's download entries, as one group after Ladybird's own: the link to a chosen folder, the image, the
/// page's links and images, the links in the selection, all to the grabber.
fn add_zendia_download_group(items: &mut Vec<ResolvedMenuItem>, request: &PageContextMenuRequest) {
    if request.is_private || request.is_editable {
        return;
    }
    let mut group = Vec::new();
    let grab = |id: &str, label: &str, scope: &str| {
        with_optional_tab(
            ResolvedMenuItem::action(id, label, "download.grabber.collect").with_arg("scope", scope),
            request.tab_id,
        )
    };
    if let Some(url) = request.link_url.as_deref().filter(|u| is_engine_downloadable_url(u)) {
        group.push(
            ResolvedMenuItem::action("ctx.zdl.link_to", "Download Link To…", "download.add_dialog.open")
                .with_arg("input", url),
        );
        group.push(grab("ctx.zdl.all_links", "Add All Links to Grabber", "page"));
    }
    if request.kind == PageContextMenuKind::Image
        && let Some(src) = request
            .navigation_url
            .as_deref()
            .filter(|u| is_engine_downloadable_url(u))
    {
        group.push(with_optional_tab(
            ResolvedMenuItem::action("ctx.zdl.image", "Download Image", "download.add_from_page").with_arg("url", src),
            request.tab_id,
        ));
    }
    let has_selection = request.selected_text.as_deref().is_some_and(|s| !s.trim().is_empty());
    if has_selection {
        group.push(grab("ctx.zdl.selection", "Download Links in Selection", "selection"));
    }
    // A media element with a real address is a plain file for the add dialog. Otherwise, for a media element on a
    // feed (like X), use the enclosing post's permalink when known, falling back to the page's address; yt-dlp reads
    // it (and for a media click, skips gallery-dl's picture-gallery fallback).
    let is_media_with_file = request.kind == PageContextMenuKind::Media
        && request
            .media
            .as_ref()
            .and_then(|m| m.media_url.as_deref())
            .is_some_and(is_engine_downloadable_url);
    let media_video_target =
        (request.kind == PageContextMenuKind::Media && request.link_url.is_none() && !is_media_with_file)
            .then(|| {
                request
                    .media_item_url
                    .as_deref()
                    .or(request.page_url.as_deref())
                    .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
            })
            .flatten();
    let page_video_target = (request.kind == PageContextMenuKind::Page && request.link_url.is_none())
        .then(|| {
            request
                .page_url
                .as_deref()
                .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        })
        .flatten();
    let media_src = is_media_with_file
        .then(|| request.media.as_ref().and_then(|m| m.media_url.as_deref()))
        .flatten();
    if let Some(url) = media_video_target {
        let mut item = ResolvedMenuItem::action("ctx.zdl.video", "Download Video…", "download.video.open_media")
            .with_arg("url", url);
        if let Some(page) = request
            .page_url
            .as_deref()
            .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        {
            item = item.with_arg("page_url", page);
        }
        group.push(item);
    } else if let Some(url) = page_video_target {
        group.push(
            ResolvedMenuItem::action("ctx.zdl.video", "Download Video…", "download.video.open").with_arg("url", url),
        );
    } else if let Some(src) = media_src {
        group.push(with_optional_tab(
            ResolvedMenuItem::action("ctx.zdl.media_file", "Download Media File…", "download.add_dialog.open")
                .with_arg("input", src),
            request.tab_id,
        ));
    }
    // A link to a page (not to a file) may be a video page: yt-dlp decides.
    if let Some(url) = request
        .link_url
        .as_deref()
        .filter(|u| (u.starts_with("https://") || u.starts_with("http://")) && !looks_like_file(u))
    {
        group.push(
            ResolvedMenuItem::action("ctx.zdl.link_video", "Download Linked Video…", "download.video.open")
                .with_arg("url", url),
        );
    }
    if request.kind == PageContextMenuKind::Page && request.link_url.is_none() && !has_selection {
        group.push(grab("ctx.zdl.page_links", "Download All Links…", "page"));
        group.push(grab("ctx.zdl.page_images", "Download All Images…", "images"));
        group.push(grab("ctx.zdl.page_media", "Media on This Page…", "media"));
    }
    if !group.is_empty() {
        items.push(ResolvedMenuItem::separator("ctx.zdl.sep"));
        items.extend(group);
    }
}

fn build_plain_page_items(
    items: &mut Vec<ResolvedMenuItem>,
    request: &PageContextMenuRequest,
    contributions: &[MenuEntry],
    key_table: Option<&KeyTable>,
) {
    let is_about_page = !request.is_editable && request.selected_text.is_none();

    add_spelling_actions(items, request);
    items.push(ResolvedMenuItem::separator("ctx.page.sep1"));
    add_look_up_action(items, request);
    if is_about_page {
        let back_shortcut = key_table.and_then(|t| shortcut_hint_from_table(t, "navigation.back", &[]));
        let fwd_shortcut = key_table.and_then(|t| shortcut_hint_from_table(t, "navigation.forward", &[]));
        let reload_shortcut = key_table
            .and_then(|t| shortcut_hint_from_table(t, "navigation.reload", &[("bypass_cache".into(), "false".into())]))
            .or_else(|| key_table.and_then(|t| shortcut_hint_from_table(t, "navigation.reload", &[])));

        items.push(with_optional_tab(
            ResolvedMenuItem::action("ctx.page.back", "Back", "navigation.back")
                .with_enabled(request.can_navigate_back)
                .with_shortcut(back_shortcut),
            request.tab_id,
        ));
        items.push(with_optional_tab(
            ResolvedMenuItem::action("ctx.page.forward", "Forward", "navigation.forward")
                .with_enabled(request.can_navigate_forward)
                .with_shortcut(fwd_shortcut),
            request.tab_id,
        ));
        items.push(with_optional_tab(
            ResolvedMenuItem::action("ctx.page.reload", "Reload", "navigation.reload")
                .with_arg("bypass_cache", "false")
                .with_shortcut(reload_shortcut),
            request.tab_id,
        ));
    }
    items.push(ResolvedMenuItem::separator("ctx.page.sep2"));
    add_password_actions(items, request);
    add_text_edit_actions(items, request, request.selected_text.is_some());
    add_spell_check_toggle_and_languages(items, request);
    items.push(ResolvedMenuItem::separator("ctx.page.sep3"));
    // Firefox's order: the highlight group (context-sep-selectall .. context-sep-highlights) comes before Search.
    add_copy_link_to_highlight_action(items, request);
    items.push(ResolvedMenuItem::separator("ctx.page.sep_highlights"));
    add_search_action(items, request);
    items.push(ResolvedMenuItem::separator("ctx.page.sep4"));
    if is_about_page {
        items.push(with_optional_tab(
            ResolvedMenuItem::action("ctx.page.view_source", "View Page Source", "page.view_source")
                .with_enabled(request.can_view_source),
            request.tab_id,
        ));
    }
    items.push(with_optional_tab(
        ResolvedMenuItem::action("ctx.page.report_issue", "Report Website Issue…", "page.report_issue")
            .with_enabled(request.can_report_website_issue),
        request.tab_id,
    ));
    items.push(ResolvedMenuItem::separator("ctx.page.sep5"));
    if is_about_page {
        items.push(with_optional_tab(
            ResolvedMenuItem::action("ctx.page.screenshot", "Take Screenshot...", "page.take_screenshot"),
            request.tab_id,
        ));
        if !request.is_private
            && let Some(url) = request.page_url.as_deref()
            && is_sendable_sync_url(url)
        {
            let mut send_sub = ResolvedMenuItem::action("ctx.page.send_to_device", "Send Page to Device", "")
                .with_kind(MenuEntryKind::Submenu);
            send_sub.keeps_menu_open = true;
            send_sub.children =
                build_send_to_device_children("ctx.page.send", url, url, request.sync_signed_in, &request.sync_devices);
            items.push(send_sub);
        }
    }
    add_contributed_page_entries(items, request, contributions, key_table);
    add_inspect_element_action(items, request);
}

/// One selectable `<option>` entry inside a `<select>` dropdown popup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectOption {
    pub id: u32,
    pub label: String,
    pub value: String,
    pub selected: bool,
    pub disabled: bool,
}

/// One item inside a page `<select>` dropdown popup (mirrors `Web::HTML::SelectItem`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SelectDropdownItem {
    Option(SelectOption),
    Group { label: String, items: Vec<SelectOption> },
    Separator,
}

/// Core model representation of a `<select>` dropdown request (no Hub types).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectDropdownRequest {
    pub tab_id: Option<TabId>,
    pub position: (i32, i32),
    pub minimum_width: i32,
    pub items: Vec<SelectDropdownItem>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ask_submenu_starts_with_a_row_of_sites_that_retargets_it() {
        let model = crate::stub::sample_model(true);
        let tab_id = model.tabs[0].id;
        let mut items = build_tab_context_menu(&model, tab_id, None);
        let ask = items.iter().find(|item| item.id.as_str() == TAB_ASK_MENU_ID).unwrap();
        assert_eq!(ask.label, "Ask ChatGPT About This Tab");

        let row: Vec<ChatSiteId> = ask.children.iter().map_while(ask_site_pick).collect();
        let site_ids: Vec<ChatSiteId> = model.chat_sites.iter().map(|site| site.id.clone()).collect();
        assert_eq!(row, site_ids);
        assert!(ask.children[row.len()].is_separator());
        assert_eq!(
            ask.children.last().map(|item| item.label.as_str()),
            Some("Summarize Page in English: Every Site")
        );

        let claude = model.chat_sites.iter().find(|site| site.id.0 == "claude").unwrap();
        retarget_ask_menu(&mut items, claude);
        let ask = items.iter().find(|item| item.id.as_str() == TAB_ASK_MENU_ID).unwrap();
        assert_eq!(ask.label, "Ask Claude About This Tab");
        assert_eq!(ask.icon.as_deref(), Some("chat-site:claude"));
        for child in &ask.children {
            if let Some(site_id) = ask_site_pick(child) {
                assert_eq!(
                    child.kind,
                    MenuEntryKind::Checkable {
                        checked: site_id == claude.id
                    }
                );
            } else if child.command == "webchat.ask" {
                assert!(
                    child
                        .command_args
                        .contains(&("site_id".to_string(), "claude".to_string()))
                );
            }
        }
    }

    #[test]
    fn a_links_words_reach_the_rows_about_it() {
        let request = PageContextMenuRequest {
            kind: PageContextMenuKind::Link,
            link_url: Some("https://example.org/a".into()),
            has_link_navigation: true,
            page_url: Some("https://example.org/".into()),
            sync_signed_in: true,
            sync_devices: vec![("d1".into(), "Phone".into(), "device-phone".into())],
            ..Default::default()
        };
        fn args<'a>(items: &'a [ResolvedMenuItem], key: &str, out: &mut Vec<&'a str>) {
            for item in items {
                out.extend(
                    item.command_args
                        .iter()
                        .filter(|(k, _)| k == key)
                        .map(|(_, v)| v.as_str()),
                );
                args(&item.children, key, out);
            }
        }
        let values = |items: &[ResolvedMenuItem], key: &str| {
            let mut out = Vec::new();
            args(items, key, &mut out);
            out.into_iter().map(str::to_string).collect::<Vec<_>>()
        };
        let model = crate::stub::sample_model(true);
        let contribs = &model.contributions.menu_entries;
        let mut items = build_page_context_menu(&request, &contribs, None);
        let untouched = items.clone();
        set_link_text(&mut items, "https://example.org/other", "Another link");
        assert_eq!(items, untouched);

        set_link_text(&mut items, "https://example.org/a", "Read the guide");
        let titles = values(&items, "title");
        assert!(titles.iter().any(|title| title == "Read the guide"), "{titles:?}");
        let texts = values(&items, "link_text");
        assert!(
            !texts.is_empty() && texts.iter().all(|text| text == "Read the guide"),
            "{texts:?}"
        );
    }

    #[test]
    fn page_ask_menu_adapts_to_editable_selection_image_and_language() {
        let model = crate::stub::sample_model(true);
        let contribs = &model.contributions.menu_entries;

        // Editable selection: Rewrite, Change Tone submenu, Put the Chat's Reply Here, All button, Language submenu.
        let edit_req = PageContextMenuRequest {
            kind: PageContextMenuKind::Page,
            is_editable: true,
            selected_text: Some("hello world".to_string()),
            ..PageContextMenuRequest::default()
        };
        let mut edit_items = build_page_context_menu(&edit_req, contribs, None);
        assert!(edit_items.iter().any(|i| i.label == "Put the Chat's Reply Here"));
        let ask = edit_items.iter().find(|i| i.id.as_str() == PAGE_ASK_MENU_ID).unwrap();
        assert_eq!(ask.icon.as_deref(), Some("chat-site:chatgpt"));
        assert!(
            ask.children
                .iter()
                .any(|c| ask_site_pick(c).is_some_and(|s| s.0 == ASK_ALL_SITE_ID))
        );
        assert!(ask.children.iter().any(|c| c.label == "Change Tone" && c.is_submenu()));
        assert!(
            ask.children
                .iter()
                .any(|c| c.label == "Language: English" && c.is_submenu())
        );
        assert!(ask.children.iter().any(|c| c.label == "Ask About Part of the Screen…"));
        assert!(
            ask.children
                .iter()
                .any(|c| c.label == "Shift-click to edit before sending" && !c.enabled)
        );

        // Retarget to All and relabel language to Japanese.
        retarget_ask_menu_all(&mut edit_items);
        relabel_ask_language(&mut edit_items, "Japanese");
        let ask = edit_items.iter().find(|i| i.id.as_str() == PAGE_ASK_MENU_ID).unwrap();
        assert_eq!(ask.label, "Ask Every Chat Site");
        assert!(ask.children.iter().any(|c| c.label == "Language: Japanese"));
        assert!(ask.children.iter().any(|c| c.label == "Translate to Japanese"));

        // Short non-editable selection (<= 4 words) includes Define and This Page secondary submenu.
        let sel_req = PageContextMenuRequest {
            kind: PageContextMenuKind::Page,
            selected_text: Some("ephemeral state".to_string()),
            ..PageContextMenuRequest::default()
        };
        let sel_items = build_page_context_menu(&sel_req, contribs, None);
        let sel_ask = sel_items.iter().find(|i| i.id.as_str() == PAGE_ASK_MENU_ID).unwrap();
        assert!(sel_ask.children.iter().any(|c| c.label == "Define in English"));
        assert!(
            sel_ask
                .children
                .iter()
                .any(|c| c.label == "This Page" && c.is_submenu())
        );

        // Multi-tab Ask menu (`AM-06`).
        let multi = build_tab_context_menu_for_tabs(&model, &[model.tabs[0].id, model.tabs[1].id], None);
        let tab_ask = multi.iter().find(|i| i.id.as_str() == TAB_ASK_MENU_ID).unwrap();
        assert_eq!(tab_ask.label, "Ask ChatGPT About 2 Tabs");
        assert!(tab_ask.children.iter().any(|c| c.label == "Summarize Each in English"));
        assert!(tab_ask.children.iter().any(|c| c.label == "Compare in English"));
    }

    fn labels(items: &[ResolvedMenuItem]) -> Vec<&str> {
        items
            .iter()
            .map(|item| {
                if item.is_separator() {
                    "---"
                } else {
                    item.label.as_str()
                }
            })
            .collect()
    }

    #[test]
    fn app_menu_order_groups_shortcuts_and_submenus() {
        let table = KeyTable::standard();
        let entries = builtin_app_menu_entries(false);
        let resolved = resolve_contributed_menu(&entries, MenuLocation::AppMenu, Some(&table), APP_MENU_GROUPS);

        assert_eq!(
            labels(&resolved),
            vec![
                "New Tab",
                "New Window",
                "New Blank Window",
                "New Private Window",
                "New Profile",
                "---",
                "History",
                "Bookmarks",
                "Downloads",
                "Passwords",
                "Extensions and Themes",
                "---",
                "Print...",
                "Save Page As...",
                "Find in Page...",
                "---",
                "Zoom",
                "---",
                "Vim mode",
                "Settings",
                "More Tools",
                "Help and Report",
                "---",
                "Quit",
            ]
        );

        let new_tab = resolved.iter().find(|i| i.label == "New Tab").unwrap();
        assert_eq!(new_tab.command, "tab.new");
        assert!(new_tab.shortcut_hint.as_deref().is_some_and(|s| s.ends_with("+T")));

        let downloads = resolved.iter().find(|i| i.label == "Downloads").unwrap();
        assert!(
            downloads
                .shortcut_hint
                .as_deref()
                .is_some_and(|s| s.contains("Shift+Y"))
        );

        let zoom = resolved.iter().find(|i| i.label == "Zoom").unwrap();
        assert_eq!(
            zoom.kind,
            MenuEntryKind::Widget {
                widget_id: ZOOM_CONTROLS_WIDGET_ID.to_string()
            }
        );

        let vim = resolved.iter().find(|i| i.label == "Vim mode").unwrap();
        assert_eq!(vim.kind, MenuEntryKind::Toggle { checked: false });
        assert!(vim.keeps_menu_open);

        let help = resolved.iter().find(|i| i.label == "Help and Report").unwrap();
        assert!(help.is_submenu());
        assert!(
            help.children
                .iter()
                .any(|c| c.label == "About Zendia" && c.command == "app.about")
        );
    }

    #[test]
    fn merges_extension_contributions_with_deterministic_ordering() {
        let mut entries = builtin_app_menu_entries(true);
        // An extension injects a new group and an extra item inside an existing submenu.
        entries.push(MenuEntry {
            id: ContributionId::new("ext.demo.item"),
            location: MenuLocation::AppMenu,
            label: "Demo Action".to_string(),
            icon: Some("run".to_string()),
            command: "ext.demo.run".to_string(),
            command_args: Vec::new(),
            shortcut_hint: None,
            group: "zz_demo".to_string(),
            order: 5,
            enabled: true,
            source: ContributionSource::Extension {
                extension_id: "demo".to_string(),
            },
            parent: None,
            kind: MenuEntryKind::Action,
            badge: None,
            keeps_menu_open: false,
        });
        entries.push(MenuEntry {
            id: ContributionId::new("ext.tools.inspect_json"),
            location: MenuLocation::AppMenu,
            label: "JSON Inspector".to_string(),
            icon: None,
            command: "ext.json.open".to_string(),
            command_args: Vec::new(),
            shortcut_hint: None,
            group: "dev".to_string(),
            order: 15,
            enabled: true,
            source: ContributionSource::Extension {
                extension_id: "json-tools".to_string(),
            },
            parent: Some(ContributionId::new("zendia.app.more_tools")),
            kind: MenuEntryKind::Action,
            badge: None,
            keeps_menu_open: false,
        });

        let resolved = resolve_contributed_menu(&entries, MenuLocation::AppMenu, None, APP_MENU_GROUPS);
        assert_eq!(resolved.last().unwrap().label, "Demo Action");
        assert!(resolved[resolved.len() - 2].is_separator());

        let more_tools = resolved.iter().find(|i| i.label == "More Tools").unwrap();
        let child_labels = labels(&more_tools.children);
        assert_eq!(child_labels[0], "Translate Page…");
        assert_eq!(child_labels[1], "---");
        assert_eq!(child_labels[2], "Developer Tools");
        assert_eq!(child_labels[3], "JSON Inspector");
        assert_eq!(child_labels[4], "View Page Source");

        // Ensure no duplicate consecutive separators exist anywhere.
        for pair in resolved.windows(2) {
            assert!(!(pair[0].is_separator() && pair[1].is_separator()));
        }
    }

    #[test]
    fn builds_plain_page_context_menu_matching_qt_order() {
        let req = PageContextMenuRequest {
            tab_id: Some(TabId(4)),
            kind: PageContextMenuKind::Page,
            can_navigate_back: true,
            can_navigate_forward: false,
            can_view_source: true,
            can_report_website_issue: true,
            can_inspect_element: true,
            ..PageContextMenuRequest::default()
        };
        let contribs = builtin_page_context_entries("ChatGPT");
        let items = build_page_context_menu(&req, &contribs, Some(&KeyTable::standard()));

        assert_eq!(
            labels(&items),
            vec![
                "Back",
                "Forward",
                "Reload",
                "---",
                "View Page Source",
                "Report Website Issue…",
                "---",
                "Take Screenshot...",
                "---",
                "Ask ChatGPT",
                "Open in Split View",
                "---",
                "Inspect Element",
                "---",
                "Download All Links…",
                "Download All Images…",
                "Media on This Page…",
            ]
        );
        assert!(items[0].enabled);
        assert!(!items[1].enabled);
        // Ladybird's own entries end with Inspect Element; Zendia's download group follows them.
        let inspect = items.iter().position(|i| i.command == "page.inspect_element").unwrap();
        assert!(
            items[inspect + 1..]
                .iter()
                .all(|i| i.command.is_empty() || i.command == "download.grabber.collect")
        );
    }

    #[test]
    fn builds_editable_menu_with_spelling_guesses_and_no_page_nav() {
        let req = PageContextMenuRequest {
            tab_id: Some(TabId(2)),
            kind: PageContextMenuKind::Page,
            is_editable: true,
            misspelled_word: Some("browsr".to_string()),
            spelling_guesses: vec!["browser".to_string(), "browsed".to_string()],
            can_report_website_issue: false,
            can_inspect_element: true,
            ..PageContextMenuRequest::default()
        };
        let items = build_page_context_menu(&req, &[], None);
        assert_eq!(
            labels(&items),
            vec![
                "browser",
                "browsed",
                "---",
                "Ignore Spelling",
                "Add to Dictionary",
                "---",
                "Undo",
                "Redo",
                "---",
                "Cut",
                "Copy",
                "Paste",
                "Paste and Match Style",
                "Select All",
                "---",
                "Report Website Issue…",
                "---",
                "Inspect Element",
            ]
        );
        assert!(!items.iter().any(|i| i.label == "Back" || i.label == "Reload"));
        assert!(
            !items
                .iter()
                .find(|i| i.label == "Report Website Issue…")
                .unwrap()
                .enabled
        );
    }

    #[test]
    fn builds_editable_menu_with_disabled_no_guesses_placeholder() {
        let req = PageContextMenuRequest {
            kind: PageContextMenuKind::Page,
            is_editable: true,
            misspelled_word: Some("zzzzzz".to_string()),
            spelling_guesses: Vec::new(),
            ..PageContextMenuRequest::default()
        };
        let items = build_page_context_menu(&req, &[], None);
        assert_eq!(items[0].label, "No Guesses Found");
        assert!(!items[0].enabled);
    }

    #[test]
    fn builds_editable_menu_with_check_spelling_toggle_and_languages_submenu() {
        let req = PageContextMenuRequest {
            tab_id: Some(TabId(2)),
            kind: PageContextMenuKind::Page,
            is_editable: true,
            spell_check_available: true,
            spell_check_enabled: true,
            spell_check_languages: vec![
                ("en-US".to_string(), "English (United States)".to_string()),
                ("es-ES".to_string(), "Spanish (Spain)".to_string()),
            ],
            active_spell_check_languages: vec!["en-US".to_string()],
            ..PageContextMenuRequest::default()
        };
        let items = build_page_context_menu(&req, &[], None);
        let check_item = items.iter().find(|i| i.label == "Check Spelling").unwrap();
        assert_eq!(check_item.command, "spellcheck.set_enabled");
        assert_eq!(check_item.kind, MenuEntryKind::Checkable { checked: true });

        let langs = items.iter().find(|i| i.label == "Languages").unwrap();
        assert!(langs.is_submenu());
        assert_eq!(langs.children.len(), 2);
        assert_eq!(langs.children[0].label, "English (United States)");
        assert_eq!(langs.children[0].kind, MenuEntryKind::Checkable { checked: true });
        assert_eq!(langs.children[1].label, "Spanish (Spain)");
        assert_eq!(langs.children[1].kind, MenuEntryKind::Checkable { checked: false });
    }

    #[test]
    fn builds_selected_text_and_selected_url_menus() {
        let text_req = PageContextMenuRequest {
            kind: PageContextMenuKind::Page,
            selected_text: Some("Ladybird engine".to_string()),
            has_dictionary_lookup: true,
            dictionary_lookup_text: Some("Ladybird".to_string()),
            search_engine_name: Some("Google".to_string()),
            makes_link_to_highlight: true,
            can_report_website_issue: true,
            can_inspect_element: true,
            ..PageContextMenuRequest::default()
        };
        let text_items = build_page_context_menu(&text_req, &[], None);
        assert_eq!(
            labels(&text_items),
            vec![
                "Look Up",
                "---",
                "Copy",
                "---",
                "Copy Link to Highlight",
                "---",
                "Search Google for \"Ladybird engine\"",
                "---",
                "Report Website Issue…",
                "---",
                "Inspect Element",
                "---",
                "Download Links in Selection"
            ]
        );

        let url_req = PageContextMenuRequest {
            kind: PageContextMenuKind::Page,
            selected_text: Some("https://ladybird.org".to_string()),
            supports_private_browsing_windows: true,
            search_engine_name: Some("Google".to_string()),
            can_inspect_element: true,
            ..PageContextMenuRequest::default()
        };
        let url_items = build_page_context_menu(&url_req, &[], None);
        assert_eq!(
            labels(&url_items),
            vec![
                "Open Link in New Tab",
                "Open Link in New Window",
                "Open Link in Private Window",
                "---",
                "Copy",
                "---",
                "Search Google for \"https://ladybird.org\"",
                "---",
                "Inspect Element",
            ]
        );
    }

    #[test]
    fn builds_link_image_and_media_context_menus() {
        let mail_req = PageContextMenuRequest {
            kind: PageContextMenuKind::Link,
            link_url: Some("mailto:hello@zendia.dev".to_string()),
            has_link_navigation: true,
            is_private: true,
            supports_private_browsing_windows: true,
            can_inspect_element: true,
            ..PageContextMenuRequest::default()
        };
        let mail_items = build_page_context_menu(&mail_req, &[], None);
        assert_eq!(
            labels(&mail_items),
            vec![
                "Open Link in New Tab",
                "Open Link in Private Window",
                "---",
                "Copy Email Address",
                "Download Linked File",
                "Save Link As…",
                "---",
                "Inspect Element",
            ]
        );
        let copy_email = mail_items.iter().find(|i| i.label == "Copy Email Address").unwrap();
        assert_eq!(
            copy_email.command_args,
            vec![("url".to_string(), "hello@zendia.dev".to_string())]
        );

        let img_req = PageContextMenuRequest {
            kind: PageContextMenuKind::Image,
            link_url: Some("https://example.org".to_string()),
            navigation_url: Some("https://example.org/hero.png".to_string()),
            has_navigation: true,
            has_image_bitmap: false,
            can_inspect_element: true,
            ..PageContextMenuRequest::default()
        };
        let img_items = build_page_context_menu(&img_req, &[], None);
        assert!(!img_items.iter().find(|i| i.label == "Copy Image").unwrap().enabled);
        assert!(img_items.iter().any(|i| i.label == "Open Image in New Tab"));
        assert!(img_items.iter().any(|i| i.label == "Copy Image Address"));

        let media_req = PageContextMenuRequest {
            kind: PageContextMenuKind::Media,
            has_navigation: true,
            media: Some(MediaMenuContext {
                media_url: Some("https://example.org/demo.mp4".to_string()),
                is_video: true,
                is_playing: true,
                is_muted: false,
                has_user_agent_controls: true,
                is_looping: true,
                is_fullscreen: false,
                is_picture_in_picture: false,
                can_enter_picture_in_picture: true,
            }),
            can_inspect_element: true,
            ..PageContextMenuRequest::default()
        };
        let media_items = build_page_context_menu(&media_req, &[], None);
        assert_eq!(
            labels(&media_items),
            vec![
                "Pause",
                "Mute",
                "Hide Controls",
                "Loop",
                "---",
                "Picture in Picture",
                "Full Screen",
                "---",
                "Open Video in New Tab",
                "Open Video",
                "Copy Video Address",
                "---",
                "Inspect Element",
                "---",
                "Download Media File…",
            ]
        );
        let loop_item = media_items.iter().find(|i| i.label == "Loop").unwrap();
        assert_eq!(loop_item.kind, MenuEntryKind::Checkable { checked: true });
    }

    #[test]
    fn about_info_uses_cargo_version_and_ladybird_attribution() {
        let info = about_info();
        assert_eq!(info.app_name, "Zendia");
        assert_eq!(info.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(info.engine_line, "Based on Ladybird");
        assert!(!info.primary_links.is_empty());
        assert!(!info.legal_links.is_empty());
    }

    #[test]
    fn tab_folder_and_space_context_menus_reflect_model_state() {
        use crate::BrowserCore;
        use crate::stub::StubBackend;

        let core = StubBackend::new();
        let model = core.model();
        let table = KeyTable::standard();

        // Normal tab in Space 1 shows Pin Tab, Add to Essentials, Rename Tab, Move to Folder, Move to Space.
        let normal_tab = model.normal_tabs_in_space(SpaceId(1))[0].id;
        let tab_items = build_tab_context_menu(&model, normal_tab, Some(&table));
        assert!(tab_items.iter().any(|i| i.label == "Pin Tab" && i.command == "tab.pin"));
        assert!(
            tab_items
                .iter()
                .any(|i| i.label == "Add to Essentials" && i.command == "tab.add_to_essentials")
        );
        assert!(
            tab_items
                .iter()
                .any(|i| i.label == "Rename Tab" && i.command == "tab.start_rename")
        );
        let move_folder = tab_items
            .iter()
            .find(|i| i.id.as_str() == "zendia.tab.move_to_folder")
            .unwrap();
        assert!(move_folder.children.iter().any(|c| c.label == "UI Spec"));
        assert!(move_folder.children.iter().any(|c| c.label == "Engine"));
        let move_space = tab_items
            .iter()
            .find(|i| i.id.as_str() == "zendia.tab.move_to_space")
            .unwrap();
        assert!(move_space.children.iter().any(|c| c.label == "Work" && c.enabled));

        // Pinned tab flips to Unpin Tab.
        let pinned_tab = model.pinned_tabs_in_space(SpaceId(1))[0].id;
        let pinned_items = build_tab_context_menu(&model, pinned_tab, Some(&table));
        assert!(
            pinned_items
                .iter()
                .any(|i| i.label == "Unpin Tab" && i.command == "tab.unpin")
        );

        // Essential tab flips to Remove from Essentials.
        let ess_tab = model.essential_tabs()[0].id;
        let ess_items = build_tab_context_menu(&model, ess_tab, Some(&table));
        assert!(
            ess_items
                .iter()
                .any(|i| i.label == "Remove from Essentials" && i.command == "tab.remove_from_essentials")
        );

        // Folder menu toggles Expand / Collapse label based on collapsed state.
        let open_folder = build_folder_context_menu(&model, FolderId(1), Some(&table));
        assert!(open_folder.iter().any(|i| i.label == "Collapse Folder"));
        let collapsed_folder = build_folder_context_menu(&model, FolderId(2), Some(&table));
        assert!(collapsed_folder.iter().any(|i| i.label == "Expand Folder"));

        // Space menu disables Switch to Space for the active space and enables it for inactive spaces.
        let active_space_menu = build_space_context_menu(&model, SpaceId(1), Some(&table));
        assert!(
            !active_space_menu
                .iter()
                .find(|i| i.id.as_str() == "zendia.space.switch")
                .unwrap()
                .enabled
        );
        let inactive_space_menu = build_space_context_menu(&model, SpaceId(2), Some(&table));
        assert!(
            inactive_space_menu
                .iter()
                .find(|i| i.id.as_str() == "zendia.space.switch")
                .unwrap()
                .enabled
        );
    }

    #[test]
    fn a_video_site_page_offers_download_video() {
        let req = PageContextMenuRequest {
            kind: PageContextMenuKind::Page,
            page_url: Some("https://www.youtube.com/watch?v=jNQXAC9IVRw".into()),
            ..PageContextMenuRequest::default()
        };
        let mut items = Vec::new();
        add_zendia_download_group(&mut items, &req);
        assert!(items.iter().any(|i| i.id.as_str() == "ctx.zdl.video"));
        // No list of sites: any page is offered, yt-dlp decides.
        let other = PageContextMenuRequest {
            kind: PageContextMenuKind::Page,
            page_url: Some("https://news.example.org/2026/12/a-story".into()),
            ..PageContextMenuRequest::default()
        };
        let mut items = Vec::new();
        add_zendia_download_group(&mut items, &other);
        assert!(items.iter().any(|i| i.id.as_str() == "ctx.zdl.video"));
        let local = PageContextMenuRequest {
            kind: PageContextMenuKind::Page,
            page_url: Some("about:newtab".into()),
            ..PageContextMenuRequest::default()
        };
        let mut items = Vec::new();
        add_zendia_download_group(&mut items, &local);
        assert!(!items.iter().any(|i| i.id.as_str() == "ctx.zdl.video"));

        // Right-clicking a stream video on a feed uses the enclosing post permalink via `download.video.open_media`.
        let feed_media = PageContextMenuRequest {
            kind: PageContextMenuKind::Media,
            page_url: Some("https://x.com/home".into()),
            media_item_url: Some("https://x.com/alice/status/999".into()),
            media: Some(MediaMenuContext {
                is_video: true,
                media_url: Some("blob:https://x.com/abc".into()),
                ..MediaMenuContext::default()
            }),
            ..PageContextMenuRequest::default()
        };
        let mut items = Vec::new();
        add_zendia_download_group(&mut items, &feed_media);
        let item = items.iter().find(|i| i.id.as_str() == "ctx.zdl.video").unwrap();
        assert_eq!(item.command, "download.video.open_media");
        assert!(
            item.command_args
                .iter()
                .any(|(k, v)| k == "url" && v == "https://x.com/alice/status/999")
        );
        assert!(
            item.command_args
                .iter()
                .any(|(k, v)| k == "page_url" && v == "https://x.com/home")
        );
        assert!(
            looks_like_file("https://example.org/files/a.zip") && !looks_like_file("https://example.org/watch?v=1")
        );
        assert!(!looks_like_file("https://example.org/a/story.html") && !looks_like_file("https://example.org/"));
    }

    #[test]
    fn image_menu_has_one_download_image_entry() {
        let count = |is_private: bool| {
            let req = PageContextMenuRequest {
                kind: PageContextMenuKind::Image,
                navigation_url: Some("https://x.test/a.png".to_string()),
                has_navigation: true,
                is_private,
                ..PageContextMenuRequest::default()
            };
            build_page_context_menu(&req, &[], None)
                .iter()
                .filter(|item| item.label == "Download Image")
                .count()
        };
        // The download manager's group has it in normal windows; the image group keeps it where that group is hidden.
        assert_eq!(count(false), 1);
        assert_eq!(count(true), 1);
    }

    #[test]
    fn editable_password_field_context_menu_includes_generate_saved_and_unlock_states() {
        let unlocked = PageContextMenuRequest {
            tab_id: Some(TabId(2)),
            kind: PageContextMenuKind::Page,
            is_editable: true,
            password_context: Some(PasswordContextMenuInfo {
                origin: "https://accounts.example.org".into(),
                role: "new_password".into(),
                is_locked: false,
                can_generate_password: true,
                matching_logins: vec![("g1".into(), "ada@example.org".into())],
            }),
            ..PageContextMenuRequest::default()
        };
        let items = build_page_context_menu(&unlocked, &[], None);
        assert!(
            items
                .iter()
                .any(|i| i.id.as_str() == "ctx.password.generate" && i.command == "login.generate_password")
        );
        let sub = items.iter().find(|i| i.id.as_str() == "ctx.password.menu").unwrap();
        assert!(sub.is_submenu());
        assert!(sub.children.iter().any(|c| c.command == "login.fill_saved"));
        assert!(sub.children.iter().any(|c| c.command == "passwords.open"));

        let locked = PageContextMenuRequest {
            tab_id: Some(TabId(2)),
            kind: PageContextMenuKind::Page,
            is_editable: true,
            password_context: Some(PasswordContextMenuInfo {
                origin: "https://accounts.example.org".into(),
                role: "password".into(),
                is_locked: true,
                can_generate_password: false,
                matching_logins: Vec::new(),
            }),
            ..PageContextMenuRequest::default()
        };
        let locked_items = build_page_context_menu(&locked, &[], None);
        assert!(!locked_items.iter().any(|i| i.id.as_str() == "ctx.password.generate"));
        let locked_sub = locked_items
            .iter()
            .find(|i| i.id.as_str() == "ctx.password.menu")
            .unwrap();
        assert_eq!(locked_sub.children[0].id.as_str(), "ctx.password.unlock");
        assert_eq!(locked_sub.children[0].command, "settings.open");
    }
}
