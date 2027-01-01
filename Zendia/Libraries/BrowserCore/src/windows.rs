/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Multi-window kinds, closed-window undo history, and Firefox/Zen close & quit warning rules.

use crate::model::WindowId;
use crate::session_store::WindowRecord;
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};

/// Default `browser.sessionstore.max_windows_undo` from old Zendia (`prefs/zen/session-store.yaml:14`).
pub const DEFAULT_MAX_WINDOWS_UNDO: usize = 2;

/// Classification of a top-level browser window matching Zen's three window classes (`ZenSpaceManager.mjs`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowKind {
    /// Synced normal window (`Ctrl+N`): shares spaces, pinned tabs, essentials, and folders across all synced windows.
    #[default]
    Normal,
    /// Unsynced "blank" window (`Ctrl+Shift+N`): isolated single local space; closes when its last tab closes.
    Blank,
    /// Private browsing window (`Ctrl+Shift+P`): isolated "Incognito" space, `WebView_IsPrivate::Yes`, never persisted.
    Private,
    /// A popup a page opened (`window.open` with features, as Firefox's `browser.link.open_newwindow.restriction` 2
    /// puts in a window of its own): one tab, no sidebar, its address shown read-only; closes with its tab, never
    /// persisted. Its page may move and resize it (`dom.disable_window_move_resize` off). Private when its opener is.
    Popup,
}

/// Where a popup window opens and its first size, as its page asked (`window.open` features): the size of the page's
/// viewport and the position of the window on the screen, in CSS pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PopupPlacement {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub x: Option<i32>,
    pub y: Option<i32>,
}

/// What a popup window keeps of how it opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PopupWindow {
    pub placement: PopupPlacement,
    /// The window of the page that opened it: tabs opened from the popup go there.
    pub opener_window: Option<WindowId>,
}

impl WindowKind {
    pub const fn is_private(self) -> bool {
        matches!(self, Self::Private)
    }

    pub const fn is_synced(self) -> bool {
        matches!(self, Self::Normal)
    }

    pub const fn is_blank(self) -> bool {
        matches!(self, Self::Blank)
    }

    pub const fn is_popup(self) -> bool {
        matches!(self, Self::Popup)
    }

    /// Whether the window closes when its last tab closes, whatever `browser.tabs.closeWindowWithLastTab` says.
    pub const fn closes_with_last_tab(self) -> bool {
        matches!(self, Self::Blank | Self::Popup)
    }

    pub fn window_title(self) -> &'static str {
        match self {
            Self::Private => "Zendia (Private)",
            Self::Normal | Self::Blank | Self::Popup => "Zendia",
        }
    }
}

/// What triggered a quit request (determines whether `browser.warnOnQuitShortcut` applies).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum QuitSource {
    #[default]
    MenuOrOs,
    Shortcut,
}

/// Whether the most recently closed undoable item was a tab or a window (`Ctrl+Shift+T` restores the newest).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClosedItemKind {
    Tab,
    Window,
}

/// A recently closed normal window kept for `"Recently Closed Windows"` / `window.reopen_closed`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClosedWindowEntry {
    pub id: u64,
    pub title: String,
    pub tab_count: usize,
    pub closed_at_unix: u64,
    pub record: WindowRecord,
}

impl ClosedWindowEntry {
    /// Label matching Firefox 160's `recently-closed-window-panel-tooltip` (`recentlyClosed.ftl`).
    pub fn menu_label(&self, tz: &TimeZone) -> String {
        let base = if self.title.trim().is_empty() {
            "Window"
        } else {
            self.title.trim()
        };
        if self.tab_count == 0 {
            return base.to_string();
        }
        let noun = if self.tab_count == 1 { "tab" } else { "tabs" };
        if self.closed_at_unix > 0 {
            let time = format_closed_time(self.closed_at_unix, tz);
            format!("{base} ({} {noun}, closed at {time})", self.tab_count)
        } else {
            format!("{base} ({} {noun})", self.tab_count)
        }
    }
}

fn format_closed_time(unix_secs: u64, tz: &TimeZone) -> String {
    crate::history::local_time(unix_secs, tz).strftime("%H:%M").to_string()
}

/// Variant of the close-tabs / quit confirmation modal (exact Firefox 160 `tabbrowser.ftl` matrix).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseWarningKind {
    /// Closing a window (or last window without shortcut) with `tab_count >= 2` loaded visible tabs.
    CloseWindowTabs { tab_count: usize },
    /// Quitting with multiple windows (menu/OS quit when `warn_on_close_tabs` is enabled).
    QuitWindows { window_count: usize },
    /// Quitting via keyboard shortcut (`Ctrl+Q`) with 1 window and <= 1 visible tab.
    QuitShortcutSingle,
    /// Quitting via keyboard shortcut (`Ctrl+Q`) with > 1 window or > 1 visible tab (3-button dialog).
    QuitShortcutOrCloseTab,
}

/// Modal prompt state shown before closing a window or quitting the application.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloseWarningPrompt {
    pub window_id: WindowId,
    pub kind: CloseWarningKind,
    pub is_quit: bool,
    pub quit_shortcut_label: String,
}

impl CloseWarningPrompt {
    pub fn title(&self) -> String {
        match self.kind {
            CloseWarningKind::CloseWindowTabs { tab_count } => format!("Close {tab_count} tabs?"),
            CloseWarningKind::QuitWindows { window_count } => format!("Close {window_count} windows?"),
            CloseWarningKind::QuitShortcutSingle => "Close window and quit Zendia?".to_string(),
            CloseWarningKind::QuitShortcutOrCloseTab => "Quit Zendia or close current tab?".to_string(),
        }
    }

    pub fn primary_button(&self) -> String {
        match self.kind {
            CloseWarningKind::CloseWindowTabs { .. } => "Close tabs".to_string(),
            CloseWarningKind::QuitWindows { .. } => {
                if cfg!(target_os = "windows") {
                    "Close and exit".to_string()
                } else {
                    "Close and quit".to_string()
                }
            }
            CloseWarningKind::QuitShortcutSingle => "Quit Zendia".to_string(),
            CloseWarningKind::QuitShortcutOrCloseTab => {
                if cfg!(target_os = "windows") {
                    "Exit Zendia".to_string()
                } else {
                    "Quit Zendia".to_string()
                }
            }
        }
    }

    pub fn secondary_button(&self) -> Option<&'static str> {
        match self.kind {
            CloseWarningKind::QuitShortcutOrCloseTab => Some("Close current tab"),
            _ => None,
        }
    }

    pub fn cancel_button(&self) -> &'static str {
        "Cancel"
    }

    pub fn checkbox_label(&self) -> String {
        if self.uses_quit_shortcut_pref() {
            format!("Ask before quitting with {}", self.quit_shortcut_label)
        } else {
            "Ask before closing multiple tabs".to_string()
        }
    }

    /// Whether unchecking the dialog's checkbox clears `warn_on_quit_shortcut` rather than `warn_on_close_tabs`.
    pub fn uses_quit_shortcut_pref(&self) -> bool {
        matches!(
            self.kind,
            CloseWarningKind::QuitShortcutSingle | CloseWarningKind::QuitShortcutOrCloseTab
        )
    }
}

/// User's answer to an open [`CloseWarningPrompt`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseWarningAction {
    Confirm,
    Cancel,
    CloseCurrentTab,
}

impl CloseWarningAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Confirm => "confirm",
            Self::Cancel => "cancel",
            Self::CloseCurrentTab => "close_current_tab",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "confirm" | "ok" | "close" | "quit" => Some(Self::Confirm),
            "cancel" => Some(Self::Cancel),
            "close_current_tab" | "close-current-tab" | "tab" => Some(Self::CloseCurrentTab),
            _ => None,
        }
    }
}

/// Default platform quit shortcut text shown in the quit warning checkbox.
pub fn quit_shortcut_label() -> String {
    if cfg!(target_os = "macos") {
        "⌘Q".to_string()
    } else {
        "Ctrl+Q".to_string()
    }
}

/// Decides whether closing a single window (while other windows stay open) should show the multi-tab warning.
///
/// Follows Firefox 160 `warnAboutClosingWindow` + Zen's `browser-js.patch` (never warns on private windows; counts
/// visible loaded tabs in the closing window when `warn_on_close_tabs` is enabled).
pub fn window_close_warning_kind(
    is_private: bool,
    visible_loaded_tabs: usize,
    warn_on_close_tabs: bool,
) -> Option<CloseWarningKind> {
    if is_private || !warn_on_close_tabs || visible_loaded_tabs < 2 {
        return None;
    }
    Some(CloseWarningKind::CloseWindowTabs {
        tab_count: visible_loaded_tabs,
    })
}

/// Decides whether quitting the application (or closing the last OS window on Linux/Windows) should show a warning.
///
/// Follows Firefox 160 `BrowserGlue._onQuitRequest` + Zen's `BrowserGlue-sys-mjs.patch`:
/// - `should_warn_for_shortcut = source == Shortcut && warn_on_quit_shortcut`
/// - `should_warn_for_tabs = total_visible_loaded_tabs >= 2 && warn_on_close_tabs`
/// - Does NOT skip when session restore is enabled.
pub fn quit_warning_kind(
    source: QuitSource,
    window_count: usize,
    active_window_visible_tabs: usize,
    total_visible_loaded_tabs: usize,
    warn_on_close_tabs: bool,
    warn_on_quit_shortcut: bool,
) -> Option<CloseWarningKind> {
    if window_count == 0 {
        return None;
    }
    let warn_shortcut = source == QuitSource::Shortcut && warn_on_quit_shortcut;
    let warn_tabs = total_visible_loaded_tabs >= 2 && warn_on_close_tabs;
    if !warn_shortcut && !warn_tabs {
        return None;
    }
    if warn_shortcut {
        if window_count > 1 || active_window_visible_tabs > 1 {
            Some(CloseWarningKind::QuitShortcutOrCloseTab)
        } else {
            Some(CloseWarningKind::QuitShortcutSingle)
        }
    } else if window_count > 1 {
        Some(CloseWarningKind::QuitWindows { window_count })
    } else {
        Some(CloseWarningKind::CloseWindowTabs {
            tab_count: total_visible_loaded_tabs,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_close_warning_skips_private_and_single_tab() {
        assert_eq!(window_close_warning_kind(true, 5, true), None);
        assert_eq!(window_close_warning_kind(false, 1, true), None);
        assert_eq!(window_close_warning_kind(false, 4, false), None);
        assert_eq!(
            window_close_warning_kind(false, 4, true),
            Some(CloseWarningKind::CloseWindowTabs { tab_count: 4 })
        );
    }

    #[test]
    fn quit_warning_matches_firefox_matrix() {
        // Shortcut with 1 window and 1 tab -> single-window quit confirmation.
        assert_eq!(
            quit_warning_kind(QuitSource::Shortcut, 1, 1, 1, false, true),
            Some(CloseWarningKind::QuitShortcutSingle)
        );
        // Shortcut with 1 window and 3 tabs -> 3-button "Quit or close current tab?".
        assert_eq!(
            quit_warning_kind(QuitSource::Shortcut, 1, 3, 3, false, true),
            Some(CloseWarningKind::QuitShortcutOrCloseTab)
        );
        // Shortcut with 2 windows -> 3-button "Quit or close current tab?".
        assert_eq!(
            quit_warning_kind(QuitSource::Shortcut, 2, 1, 2, false, true),
            Some(CloseWarningKind::QuitShortcutOrCloseTab)
        );
        // Menu quit with 2 windows and warn_on_close_tabs=true -> "Close 2 windows?".
        assert_eq!(
            quit_warning_kind(QuitSource::MenuOrOs, 2, 1, 2, true, true),
            Some(CloseWarningKind::QuitWindows { window_count: 2 })
        );
        // Menu quit with 1 window, 3 loaded tabs, warn_on_close_tabs=true -> "Close 3 tabs?".
        assert_eq!(
            quit_warning_kind(QuitSource::MenuOrOs, 1, 3, 3, true, true),
            Some(CloseWarningKind::CloseWindowTabs { tab_count: 3 })
        );
        // Menu quit with warn_on_close_tabs=false -> no warning.
        assert_eq!(quit_warning_kind(QuitSource::MenuOrOs, 2, 3, 5, false, true), None);
    }

    #[test]
    fn closed_window_entry_formats_firefox_label() {
        let entry = ClosedWindowEntry {
            id: 1,
            title: "Docs".to_string(),
            tab_count: 3,
            closed_at_unix: 3600 * 14 + 60 * 5,
            record: WindowRecord::default(),
        };
        assert_eq!(entry.menu_label(&TimeZone::UTC), "Docs (3 tabs, closed at 14:05)");
        let berlin = TimeZone::get("Europe/Berlin").unwrap();
        assert_eq!(entry.menu_label(&berlin), "Docs (3 tabs, closed at 15:05)");

        let single = ClosedWindowEntry {
            id: 2,
            title: "Home".to_string(),
            tab_count: 1,
            closed_at_unix: 3600 * 9 + 60 * 30,
            record: WindowRecord::default(),
        };
        assert_eq!(single.menu_label(&TimeZone::UTC), "Home (1 tab, closed at 09:30)");
    }
}
