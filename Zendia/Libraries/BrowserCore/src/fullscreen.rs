/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Fullscreen, pointer lock, and keyboard lock state, timings, and display texts.
//!
//! Matches Firefox 160's `browser-fullScreenAndPointerLock.js`, `greprefs.js`, and `browser.ftl` for triggers,
//! timings, and strings, while leaving presentation and motion to Zendia's Liquid Glass UI.

use crate::model::{TabId, WindowId};
use std::time::Duration;

/// Delay before showing the DOM fullscreen warning notice (`full-screen-api.warning.delay`: `500 ms`).
pub const FULLSCREEN_WARNING_DELAY_MS: u64 = 500;
/// Duration the DOM fullscreen warning notice stays visible (`full-screen-api.warning.timeout`: `3000 ms`).
pub const FULLSCREEN_WARNING_TIMEOUT_MS: u64 = 3000;
/// Duration the keyboard-lock fullscreen warning notice stays visible
/// (`full-screen-api.keyboardlock-warning.timeout`: `4000 ms`).
pub const KEYBOARD_LOCK_WARNING_TIMEOUT_MS: u64 = 4000;
/// Duration the pointer-lock warning notice stays visible (`pointer-lock-api.warning.timeout`: `3000 ms`).
pub const POINTER_LOCK_WARNING_TIMEOUT_MS: u64 = 3000;
/// How long the user holds Esc to exit DOM fullscreen while keyboard lock is active.
pub const KEYBOARD_LOCK_HOLD_ESC_MS: u64 = 1500;
/// Vertical slack below the top notice box before moving the pointer away hides a top-revealed notice
/// (`browser-fullScreenAndPointerLock.js`: `elemRect.bottom + 50`).
pub const NOTICE_HOVER_BOTTOM_SLACK_PX: f32 = 50.0;
/// Top-edge hot zone height (in logical pixels) that re-triggers the fullscreen notice when hovered.
pub const NOTICE_TOP_EDGE_PX: f32 = 4.0;

/// Kind of top-edge security/exit notice currently applicable to the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FullscreenNoticeKind {
    /// A web page entered DOM fullscreen (`Element.requestFullscreen()`).
    PageFullscreen {
        /// Formatted host/domain (e.g. `"example.com"`), or `None` for local/document pages (`"This document..."`).
        domain: Option<String>,
        /// Whether keyboard lock is active (4 s timeout, "Press and hold Esc").
        keyboard_locked: bool,
    },
    /// A web page acquired pointer lock (`Element.requestPointerLock()`).
    PointerLock {
        /// Formatted host/domain, or `None` for local/document pages.
        domain: Option<String>,
    },
}

/// Active notice description with exact Firefox timings and strings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FullscreenNotice {
    pub kind: FullscreenNoticeKind,
    /// Delay before first appearing (`500 ms` for DOM fullscreen, `0 ms` for pointer lock).
    pub delay: Duration,
    /// Auto-hide duration (`3000 ms` normal / pointer lock, `4000 ms` keyboard lock).
    pub timeout: Duration,
    /// Monotonic counter incremented each time a notice should re-run its show cycle.
    pub seq: u64,
}

impl FullscreenNotice {
    /// Prefix domain segment (styled bold/emphasized in the UI), when the page has a host.
    pub fn domain(&self) -> Option<&str> {
        match &self.kind {
            FullscreenNoticeKind::PageFullscreen { domain, .. } | FullscreenNoticeKind::PointerLock { domain } => {
                domain.as_deref()
            }
        }
    }

    /// Message text following the domain, or the complete generic message when [`Self::domain`] is `None`.
    ///
    /// Matches Firefox `browser.ftl`:
    /// - `fullscreen-warning-domain` = `{ $domain } is now full screen`
    /// - `fullscreen-warning-no-domain` = `This document is now full screen`
    /// - `pointerlock-warning-domain` = `{ $domain } has control of your pointer. Press Esc to take back control.`
    /// - `pointerlock-warning-no-domain` = `This document has control of your pointer. Press Esc to take back control.`
    pub fn message_suffix(&self) -> &'static str {
        match &self.kind {
            FullscreenNoticeKind::PageFullscreen { domain: Some(_), .. } => " is now full screen",
            FullscreenNoticeKind::PageFullscreen { domain: None, .. } => "This document is now full screen",
            FullscreenNoticeKind::PointerLock { domain: Some(_) } => {
                " has control of your pointer. Press Esc to take back control."
            }
            FullscreenNoticeKind::PointerLock { domain: None } => {
                "This document has control of your pointer. Press Esc to take back control."
            }
        }
    }

    /// Full plain-text message (for accessibility labels and tests).
    pub fn full_message(&self) -> String {
        match self.domain() {
            Some(domain) => format!("{domain}{}", self.message_suffix()),
            None => self.message_suffix().to_string(),
        }
    }

    /// Exit button label for DOM fullscreen notices, or `None` for pointer lock notices (which have no button).
    ///
    /// Matches Firefox `browser.ftl`:
    /// - `fullscreen-exit-button` = `Exit Full Screen (Esc)` (macOS: `Exit Full Screen (esc)`)
    /// - `fullscreen-keyboardlock-exit-button` = `Exit Full Screen (Press and hold Esc)` (macOS: `... (Press and hold esc)`)
    pub fn exit_button_label(&self) -> Option<&'static str> {
        match &self.kind {
            FullscreenNoticeKind::PageFullscreen {
                keyboard_locked: false, ..
            } => Some(if cfg!(target_os = "macos") {
                "Exit Full Screen (esc)"
            } else {
                "Exit Full Screen (Esc)"
            }),
            FullscreenNoticeKind::PageFullscreen {
                keyboard_locked: true, ..
            } => Some(if cfg!(target_os = "macos") {
                "Exit Full Screen (Press and hold esc)"
            } else {
                "Exit Full Screen (Press and hold Esc)"
            }),
            FullscreenNoticeKind::PointerLock { .. } => None,
        }
    }

    /// Whether this notice can re-appear when the pointer reaches the top edge of the screen.
    pub fn reveals_at_top_edge(&self) -> bool {
        matches!(self.kind, FullscreenNoticeKind::PageFullscreen { .. })
    }

    pub fn is_keyboard_locked(&self) -> bool {
        matches!(
            self.kind,
            FullscreenNoticeKind::PageFullscreen {
                keyboard_locked: true,
                ..
            }
        )
    }
}

/// Complete browser/page fullscreen, pointer lock, and keyboard lock state owned by [`BrowserModel`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FullscreenState {
    /// The window in fullscreen (`None` while no window is). The other windows keep their normal UI and keys.
    pub window: Option<WindowId>,
    /// Browser-level fullscreen (F11 / View -> Full Screen). Preserved while a page enters and exits DOM fullscreen
    /// so exiting page fullscreen returns to F11 mode if it was already active.
    pub browser_fullscreen: bool,
    /// Tab currently occupying DOM/page fullscreen (`requestFullscreen()`), including a split pane or Glance tab.
    pub dom_fullscreen_tab: Option<TabId>,
    /// Hub `view_id` of the page currently in DOM fullscreen (if backed by a live Hub view).
    pub dom_fullscreen_view_id: Option<u64>,
    /// Display domain of the DOM fullscreen page (`None` for local/document pages).
    pub dom_fullscreen_domain: Option<String>,
    /// Whether keyboard lock is active alongside DOM fullscreen (4 s warning, press-and-hold Esc).
    pub keyboard_locked: bool,
    /// The keys the page locked (`navigator.keyboard.lock()`), as `KeyboardEvent.code` values; empty for every key.
    pub locked_keys: Vec<String>,
    /// Tab currently holding pointer lock (`requestPointerLock()`).
    pub pointer_lock_tab: Option<TabId>,
    /// Display domain of the pointer-locked page.
    pub pointer_lock_domain: Option<String>,
    /// Sequence counter bumped whenever the top notice should trigger its entrance/timeout cycle.
    pub notice_seq: u64,
}

impl FullscreenState {
    /// The state as `window` shows it: without the fullscreen of another window. Pointer lock stays, because only the
    /// focused window can hold it.
    pub fn for_window(&self, window: WindowId) -> Self {
        let mut state = self.clone();
        if self.window.is_some_and(|owner| owner != window) {
            state.leave();
        }
        state
    }

    /// Leaves DOM and browser fullscreen. Returns the page that was in DOM fullscreen, if any.
    pub fn leave(&mut self) -> Option<(TabId, Option<u64>)> {
        let exited_dom = self.exit_dom_fullscreen();
        self.browser_fullscreen = false;
        self.window = None;
        exited_dom
    }

    /// Whether the OS window should be fullscreen (either F11 browser fullscreen or DOM/page fullscreen).
    pub fn is_window_fullscreen(&self) -> bool {
        self.browser_fullscreen || self.dom_fullscreen_tab.is_some()
    }

    /// Whether a web page is currently in DOM/page fullscreen (edge-to-edge, no chrome).
    pub fn is_dom_fullscreen(&self) -> bool {
        self.dom_fullscreen_tab.is_some()
    }

    /// Whether browser fullscreen (F11) is active without DOM fullscreen (chrome auto-hides and reveals at edges).
    pub fn is_browser_fullscreen_only(&self) -> bool {
        self.browser_fullscreen && self.dom_fullscreen_tab.is_none()
    }

    /// Whether pointer lock is active on any tab.
    pub fn is_pointer_locked(&self) -> bool {
        self.pointer_lock_tab.is_some()
    }

    /// The active top-edge notice, if any.
    ///
    /// Matches Firefox `browser-fullScreenAndPointerLock.js:40,587`: DOM fullscreen notice supersedes pointer lock.
    pub fn active_notice(&self) -> Option<FullscreenNotice> {
        if self.dom_fullscreen_tab.is_some() {
            let timeout_ms = if self.keyboard_locked {
                KEYBOARD_LOCK_WARNING_TIMEOUT_MS
            } else {
                FULLSCREEN_WARNING_TIMEOUT_MS
            };
            return Some(FullscreenNotice {
                kind: FullscreenNoticeKind::PageFullscreen {
                    domain: self.dom_fullscreen_domain.clone(),
                    keyboard_locked: self.keyboard_locked,
                },
                delay: Duration::from_millis(FULLSCREEN_WARNING_DELAY_MS),
                timeout: Duration::from_millis(timeout_ms),
                seq: self.notice_seq,
            });
        }
        if self.pointer_lock_tab.is_some() {
            return Some(FullscreenNotice {
                kind: FullscreenNoticeKind::PointerLock {
                    domain: self.pointer_lock_domain.clone(),
                },
                delay: Duration::ZERO,
                timeout: Duration::from_millis(POINTER_LOCK_WARNING_TIMEOUT_MS),
                seq: self.notice_seq,
            });
        }
        None
    }

    /// Enters DOM fullscreen for `tab_id` and returns whether anything changed.
    pub fn enter_dom_fullscreen(
        &mut self,
        tab_id: TabId,
        view_id: Option<u64>,
        url: &str,
        keyboard_locked: bool,
    ) -> bool {
        let domain = format_fullscreen_domain(url);
        let same_tab = self.dom_fullscreen_tab == Some(tab_id);
        let same_origin = self.dom_fullscreen_domain == domain;
        let same_lock = self.keyboard_locked == keyboard_locked;
        self.dom_fullscreen_tab = Some(tab_id);
        self.dom_fullscreen_view_id = view_id;
        self.dom_fullscreen_domain = domain;
        self.keyboard_locked = keyboard_locked;
        if !same_tab || !same_origin || !same_lock {
            self.notice_seq = self.notice_seq.wrapping_add(1);
            true
        } else {
            false
        }
    }

    /// Updates keyboard lock status while DOM fullscreen is active, re-showing the 4 s warning when toggled on.
    pub fn set_keyboard_locked(&mut self, locked: bool) -> bool {
        if !self.is_dom_fullscreen() || self.keyboard_locked == locked {
            return false;
        }
        self.keyboard_locked = locked;
        if !locked {
            self.locked_keys.clear();
        }
        self.notice_seq = self.notice_seq.wrapping_add(1);
        true
    }

    /// Whether the page in fullscreen takes the key of `code` (a `KeyboardEvent.code` value) under its keyboard lock,
    /// rather than the browser's shortcuts.
    pub fn page_takes_key(&self, code: &str) -> bool {
        self.is_dom_fullscreen()
            && self.keyboard_locked
            && (self.locked_keys.is_empty() || self.locked_keys.iter().any(|key| key == code))
    }

    /// Exits DOM fullscreen (leaving `browser_fullscreen` intact so F11 is restored if it was on).
    /// Returns the previously fullscreen `(TabId, Option<u64>)` if DOM fullscreen was active.
    pub fn exit_dom_fullscreen(&mut self) -> Option<(TabId, Option<u64>)> {
        let tab_id = self.dom_fullscreen_tab.take()?;
        let view_id = self.dom_fullscreen_view_id.take();
        self.dom_fullscreen_domain = None;
        self.keyboard_locked = false;
        self.locked_keys.clear();
        if !self.browser_fullscreen {
            self.window = None;
        }
        if self.pointer_lock_tab.is_some() {
            self.notice_seq = self.notice_seq.wrapping_add(1);
        }
        Some((tab_id, view_id))
    }

    /// Toggles browser fullscreen (F11).
    ///
    /// Matches Firefox `View:FullScreen`: if DOM fullscreen is currently active, pressing F11 exits DOM fullscreen
    /// and turns browser fullscreen off (leaving fullscreen completely). Otherwise toggles `browser_fullscreen`.
    /// Returns any DOM fullscreen `(TabId, Option<u64>)` that was exited as a result.
    pub fn toggle_browser_fullscreen(&mut self) -> Option<(TabId, Option<u64>)> {
        if self.is_dom_fullscreen() {
            self.leave()
        } else {
            self.browser_fullscreen = !self.browser_fullscreen;
            if !self.browser_fullscreen {
                self.window = None;
            }
            None
        }
    }

    /// Enters pointer lock for `tab_id`.
    pub fn enter_pointer_lock(&mut self, tab_id: TabId, url: &str) -> bool {
        let domain = format_fullscreen_domain(url);
        let changed = self.pointer_lock_tab != Some(tab_id) || self.pointer_lock_domain != domain;
        self.pointer_lock_tab = Some(tab_id);
        self.pointer_lock_domain = domain;
        if changed && !self.is_dom_fullscreen() {
            self.notice_seq = self.notice_seq.wrapping_add(1);
        }
        changed
    }

    /// Exits pointer lock if active. Returns the previously locked tab.
    pub fn exit_pointer_lock(&mut self) -> Option<TabId> {
        let tab = self.pointer_lock_tab.take()?;
        self.pointer_lock_domain = None;
        Some(tab)
    }
}

/// Formats a page URL into the display domain shown in fullscreen and pointer-lock warnings.
///
/// Mirrors Firefox's `PointerlockFsWarning.show`: returns `None` for local/document/PDF.js URLs (`about:`, `file:`,
/// `data:`, `resource://pdf.js`, empty URLs) so the notice says `"This document..."`; otherwise returns the host
/// without a leading `www.` prefix.
pub fn format_fullscreen_domain(url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.starts_with("resource://pdf.js") {
        return None;
    }
    let (scheme, rest) = trimmed.split_once("://")?;
    if !matches!(scheme, "http" | "https" | "ws" | "wss" | "ftp") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or("");
    let host = if let Some(bracketed) = host_port.strip_prefix('[') {
        bracketed.split(']').next().unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    let host = host.trim().trim_end_matches('.');
    if host.is_empty() {
        return None;
    }
    let stripped = host.strip_prefix("www.").filter(|s| s.contains('.')).unwrap_or(host);
    Some(stripped.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_domains_like_firefox() {
        assert_eq!(
            format_fullscreen_domain("https://www.youtube.com/watch?v=123").as_deref(),
            Some("youtube.com")
        );
        assert_eq!(
            format_fullscreen_domain("http://127.0.0.1:8850/fullscreen.html").as_deref(),
            Some("127.0.0.1")
        );
        assert_eq!(
            format_fullscreen_domain("https://video.example.org:8443/player").as_deref(),
            Some("video.example.org")
        );
        assert_eq!(format_fullscreen_domain("file:///home/user/video.html"), None);
        assert_eq!(format_fullscreen_domain("about:blank"), None);
        assert_eq!(format_fullscreen_domain("resource://pdf.js/web/viewer.html"), None);
        assert_eq!(format_fullscreen_domain(""), None);
    }

    #[test]
    fn dom_fullscreen_preserves_f11_state_and_restores_it_on_exit() {
        let mut fs = FullscreenState::default();
        assert!(!fs.is_window_fullscreen());

        // Turn on F11 browser fullscreen.
        assert_eq!(fs.toggle_browser_fullscreen(), None);
        assert!(fs.browser_fullscreen);
        assert!(fs.is_browser_fullscreen_only());
        assert!(fs.is_window_fullscreen());
        assert!(fs.active_notice().is_none());

        // Page requests DOM fullscreen while F11 is active.
        assert!(fs.enter_dom_fullscreen(TabId(1), Some(42), "https://www.example.com/v", false));
        assert!(fs.is_dom_fullscreen());
        assert!(!fs.is_browser_fullscreen_only());
        assert!(fs.is_window_fullscreen());
        let notice = fs.active_notice().expect("DOM fullscreen notice");
        assert_eq!(notice.full_message(), "example.com is now full screen");
        assert_eq!(notice.delay, Duration::from_millis(500));
        assert_eq!(notice.timeout, Duration::from_millis(3000));
        assert_eq!(notice.exit_button_label(), Some("Exit Full Screen (Esc)"));

        // Exiting DOM fullscreen returns to F11 browser fullscreen!
        assert_eq!(fs.exit_dom_fullscreen(), Some((TabId(1), Some(42))));
        assert!(!fs.is_dom_fullscreen());
        assert!(fs.browser_fullscreen);
        assert!(fs.is_browser_fullscreen_only());
        assert!(fs.is_window_fullscreen());

        // Pressing F11 exits browser fullscreen.
        assert_eq!(fs.toggle_browser_fullscreen(), None);
        assert!(!fs.is_window_fullscreen());
    }

    #[test]
    fn f11_during_dom_fullscreen_exits_fullscreen_completely() {
        let mut fs = FullscreenState {
            browser_fullscreen: true,
            ..Default::default()
        };
        fs.enter_dom_fullscreen(TabId(3), Some(99), "https://example.org", false);

        assert_eq!(fs.toggle_browser_fullscreen(), Some((TabId(3), Some(99))));
        assert!(!fs.is_dom_fullscreen());
        assert!(!fs.browser_fullscreen);
        assert!(!fs.is_window_fullscreen());
    }

    #[test]
    fn a_locked_page_takes_its_keys_only_in_fullscreen() {
        let mut fs = FullscreenState::default();
        assert!(!fs.page_takes_key("KeyW"));
        fs.enter_dom_fullscreen(TabId(1), Some(10), "https://game.example.com", true);
        assert!(fs.page_takes_key("KeyW"));
        fs.locked_keys = vec!["KeyW".to_string(), "Escape".to_string()];
        assert!(fs.page_takes_key("Escape"));
        assert!(!fs.page_takes_key("KeyT"));
        fs.set_keyboard_locked(false);
        assert!(!fs.page_takes_key("KeyW"));
        assert!(fs.locked_keys.is_empty());
        fs.set_keyboard_locked(true);
        assert!(fs.page_takes_key("KeyT"));
        fs.exit_dom_fullscreen();
        assert!(!fs.page_takes_key("KeyT"));
    }

    #[test]
    fn keyboard_lock_uses_4s_timeout_and_press_and_hold_label() {
        let mut fs = FullscreenState::default();
        fs.enter_dom_fullscreen(TabId(1), Some(10), "https://game.example.com", true);
        let notice = fs.active_notice().expect("keyboard lock notice");
        assert_eq!(notice.timeout, Duration::from_millis(4000));
        assert_eq!(notice.delay, Duration::from_millis(500));
        assert_eq!(
            notice.exit_button_label(),
            Some("Exit Full Screen (Press and hold Esc)")
        );
        assert!(notice.is_keyboard_locked());
    }

    #[test]
    fn pointer_lock_notice_is_superseded_by_dom_fullscreen() {
        let mut fs = FullscreenState::default();
        fs.enter_pointer_lock(TabId(2), "https://fps.example.com");
        let notice = fs.active_notice().expect("pointer lock notice");
        assert_eq!(notice.delay, Duration::ZERO);
        assert_eq!(notice.timeout, Duration::from_millis(3000));
        assert_eq!(
            notice.full_message(),
            "fps.example.com has control of your pointer. Press Esc to take back control."
        );
        assert_eq!(notice.exit_button_label(), None);

        // DOM fullscreen supersedes pointer lock warning.
        fs.enter_dom_fullscreen(TabId(2), Some(20), "https://fps.example.com", false);
        let notice = fs.active_notice().expect("dom fullscreen notice");
        assert!(matches!(notice.kind, FullscreenNoticeKind::PageFullscreen { .. }));

        // Exiting DOM fullscreen while pointer lock remains restores pointer lock notice.
        fs.exit_dom_fullscreen();
        let notice = fs.active_notice().expect("pointer lock notice restored");
        assert!(matches!(notice.kind, FullscreenNoticeKind::PointerLock { .. }));

        // Exiting pointer lock clears notice.
        assert_eq!(fs.exit_pointer_lock(), Some(TabId(2)));
        assert!(fs.active_notice().is_none());
    }
}
