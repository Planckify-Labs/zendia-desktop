/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Fullscreen (browser F11 and DOM/page `requestFullscreen`), pointer lock, and keyboard lock handling in [`StubBackend`].

use super::StubBackend;
use crate::commands::{Command, CommandResult};
use crate::events::{Event, ViewRequest};
use crate::fullscreen::FullscreenState;
use crate::model::TabId;
use crate::permissions::PermissionDecisionAction;

impl StubBackend {
    /// Dispatches fullscreen and pointer-lock commands.
    pub(super) fn handle_fullscreen_command(&self, command: Command) -> CommandResult {
        match command {
            Command::FullscreenExit => {
                self.exit_fullscreen();
                Ok(())
            }
            Command::FullscreenExitDom => {
                self.exit_dom_fullscreen(true);
                Ok(())
            }
            Command::PointerLockExit => {
                self.exit_pointer_lock();
                Ok(())
            }
            _ => unreachable!("unexpected command routed to handle_fullscreen_command"),
        }
    }

    /// Publishes `Event::FullscreenChanged`, syncs `window_fullscreen` (for web & download notification holds),
    /// and notifies the OS window via `ViewRequest::WindowSetFullscreen` when the desired window fullscreen state changes.
    fn publish_fullscreen_change(&self, state: FullscreenState, desired_os_fullscreen: Option<bool>) {
        let is_window_fs = state.is_window_fullscreen();
        self.bus.publish(Event::FullscreenChanged { state });
        self.set_window_fullscreen(is_window_fs);
        if let Some(fullscreen) = desired_os_fullscreen {
            self.request_view(ViewRequest::WindowSetFullscreen { fullscreen });
        }
    }

    /// Updates `media_sessions[..].in_fullscreen` and visible-video wake lock for `tab_id`.
    fn sync_media_and_wake_lock_for_fullscreen(&self, tab_id: TabId, in_fullscreen: bool) {
        let (sessions_snapshot, visible_playing) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let mut sessions_changed = false;
            for session in &mut state.model.media_sessions {
                if session.tab_id == tab_id && session.in_fullscreen != in_fullscreen {
                    session.in_fullscreen = in_fullscreen;
                    sessions_changed = true;
                }
            }
            let is_visible = in_fullscreen
                || state.model.active_tab == Some(tab_id)
                || state
                    .model
                    .active_split_group()
                    .is_some_and(|g| g.tab_ids.contains(&tab_id));
            let has_video = state
                .model
                .tab_videos
                .get(&tab_id)
                .is_some_and(|v| v.has_visible_playing_video);
            (
                sessions_changed.then(|| state.model.media_sessions.clone()),
                is_visible && has_video,
            )
        };
        if let Some(sessions) = sessions_snapshot {
            self.bus.publish(Event::MediaSessionsChanged { sessions });
        }
        if let Some(active) = self.wake_lock.set_tab_playing_visible_video(tab_id, visible_playing) {
            self.set_wake_lock_active(active);
        }
    }

    /// Dismisses any open permission prompts when entering DOM fullscreen (Firefox `browser-fullScreenAndPointerLock.js:644`).
    fn dismiss_permission_prompts_for_fullscreen(&self) {
        let open_prompts: Vec<(u64, u64)> = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state
                .model
                .permission_prompts
                .iter()
                .filter(|p| p.open && !p.is_dictation)
                .map(|p| (p.view_id, p.answer_id))
                .collect()
        };
        for (view_id, answer_id) in open_prompts {
            let _ = crate::BrowserCore::invoke(
                self,
                Command::PermissionPromptAnswer {
                    view_id,
                    answer_id,
                    action: PermissionDecisionAction::Dismiss,
                },
            );
        }
    }

    /// Toggles F11 browser fullscreen (`window.toggle_fullscreen`).
    ///
    /// If DOM fullscreen is currently active, exits DOM fullscreen and turns browser fullscreen off completely
    /// (matching Firefox's `View:FullScreen`).
    pub fn toggle_browser_fullscreen(&self) {
        let (exited_dom, next_state, desired_os) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let prev_os = state.model.fullscreen.is_window_fullscreen();
            let exited_dom = state.model.fullscreen.toggle_browser_fullscreen();
            let next_os = state.model.fullscreen.is_window_fullscreen();
            let snapshot = state.model.fullscreen.clone();
            (exited_dom, snapshot, (prev_os != next_os).then_some(next_os))
        };

        if let Some((tab_id, view_id)) = exited_dom {
            if let Some(vid) = view_id
                && let Some(source) = self.current_tab_source()
            {
                source.exit_view_fullscreen(vid);
                source.set_view_is_fullscreen(vid, false);
            }
            self.sync_media_and_wake_lock_for_fullscreen(tab_id, false);
        }

        self.publish_fullscreen_change(next_state, desired_os);
    }

    /// Exits whichever fullscreen / pointer-lock state is active:
    /// 1. If DOM fullscreen is active -> exits DOM fullscreen (returning to F11 if browser fullscreen was on).
    /// 2. Else if pointer lock is active -> exits pointer lock.
    /// 3. Else if browser fullscreen (F11) is active -> exits browser fullscreen.
    pub fn exit_fullscreen(&self) {
        let (is_dom, is_pl, is_browser) = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            (
                state.model.fullscreen.is_dom_fullscreen(),
                state.model.fullscreen.is_pointer_locked(),
                state.model.fullscreen.browser_fullscreen,
            )
        };
        if is_dom {
            self.exit_dom_fullscreen(true);
        } else if is_pl {
            self.exit_pointer_lock();
        } else if is_browser {
            let next_state = {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                state.model.fullscreen.browser_fullscreen = false;
                state.model.fullscreen.clone()
            };
            self.publish_fullscreen_change(next_state, Some(false));
        }
    }

    /// Handles an engine `view_fullscreen_window(view_id)` request (`Element.requestFullscreen()`).
    ///
    /// Denies the request (`view_deny_fullscreen_window`) if `view_id` does not belong to a currently visible tab
    /// (active tab, pane of the active split group, or currently open Glance tab) or if the window is unfocused.
    pub fn feed_view_fullscreen_request(&self, view_id: u64, window_focused: bool) {
        let found = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let tab = state.model.tabs.iter().find(|t| t.view_id == Some(view_id)).cloned();
            tab.map(|tab| {
                let is_active = state.model.active_tab == Some(tab.id);
                let is_split_pane = state
                    .model
                    .active_split_group()
                    .is_some_and(|g| g.tab_ids.contains(&tab.id));
                let is_open_glance = state.model.glance.as_ref().is_some_and(|g| g.tab_id == tab.id);
                (tab.id, tab.url, is_active || is_split_pane || is_open_glance)
            })
        };

        let Some((tab_id, url, is_visible)) = found else {
            if let Some(source) = self.current_tab_source() {
                source.deny_view_fullscreen_window(view_id);
            }
            return;
        };

        if !is_visible || !window_focused {
            if let Some(source) = self.current_tab_source() {
                source.deny_view_fullscreen_window(view_id);
            }
            return;
        }

        // If a different tab currently holds DOM fullscreen, exit it first.
        let prev_other = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state
                .model
                .fullscreen
                .dom_fullscreen_tab
                .filter(|&existing| existing != tab_id)
        };
        if prev_other.is_some() {
            self.exit_dom_fullscreen(true);
        }

        self.dismiss_permission_prompts_for_fullscreen();
        // A page that locked the keyboard (`navigator.keyboard.lock()`) holds the lock while it is fullscreen.
        let locked_keys = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.keyboard_lock_requests.get(&view_id).cloned()
        };
        self.enter_dom_fullscreen_for_tab(tab_id, Some(view_id), &url, locked_keys.is_some());
        if let Some(keys) = locked_keys {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.model.fullscreen.locked_keys = keys;
        }
    }

    /// Enters DOM fullscreen for `tab_id` (used both by live Hub requests and by headless/unit tests).
    pub fn enter_dom_fullscreen_for_tab(&self, tab_id: TabId, view_id: Option<u64>, url: &str, keyboard_locked: bool) {
        let (next_state, need_os_fullscreen) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let was_window_fs = state.model.fullscreen.is_window_fullscreen();
            state
                .model
                .fullscreen
                .enter_dom_fullscreen(tab_id, view_id, url, keyboard_locked);
            (state.model.fullscreen.clone(), !was_window_fs)
        };

        self.sync_media_and_wake_lock_for_fullscreen(tab_id, true);
        self.publish_fullscreen_change(next_state, need_os_fullscreen.then_some(true));

        if let Some(vid) = view_id
            && let Some(source) = self.current_tab_source()
        {
            source.set_view_is_fullscreen(vid, true);
        }
    }

    /// Handles an engine `view_exit_fullscreen_window(view_id)` request (`document.exitFullscreen()`).
    pub fn feed_view_exit_fullscreen_request(&self, view_id: u64) {
        let matches = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.model.fullscreen.dom_fullscreen_view_id == Some(view_id)
        };
        if matches {
            self.exit_dom_fullscreen(false);
        }
    }

    /// Exits DOM/page fullscreen. If `browser_fullscreen` (F11) was active before DOM fullscreen entered,
    /// the window stays in F11 browser fullscreen rather than returning to a normal window.
    pub fn exit_dom_fullscreen(&self, initiated_by_ui: bool) {
        let (exited, next_state, desired_os) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let Some(exited) = state.model.fullscreen.exit_dom_fullscreen() else {
                return;
            };
            let stay_fullscreen = state.model.fullscreen.browser_fullscreen;
            let snapshot = state.model.fullscreen.clone();
            (exited, snapshot, (!stay_fullscreen).then_some(false))
        };

        let (tab_id, view_id) = exited;
        if let Some(vid) = view_id
            && let Some(source) = self.current_tab_source()
        {
            if initiated_by_ui {
                source.exit_view_fullscreen(vid);
            }
            source.set_view_is_fullscreen(vid, false);
        }

        self.sync_media_and_wake_lock_for_fullscreen(tab_id, false);
        self.publish_fullscreen_change(next_state, desired_os);
    }

    /// A page locks the keyboard (`navigator.keyboard.lock(keys)`, `Some`; an empty list locks every key) or releases
    /// it (`None`). The lock holds while the page is fullscreen; a page already fullscreen takes it at once.
    pub fn feed_keyboard_lock_request(&self, view_id: u64, keys: Option<Vec<String>>) {
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            match &keys {
                Some(keys) => {
                    state.keyboard_lock_requests.insert(view_id, keys.clone());
                }
                None => {
                    state.keyboard_lock_requests.remove(&view_id);
                }
            }
            if state.model.fullscreen.dom_fullscreen_view_id == Some(view_id) {
                state.model.fullscreen.locked_keys = keys.clone().unwrap_or_default();
            }
        }
        self.feed_keyboard_lock_changed(view_id, keys.is_some());
    }

    /// Updates keyboard-lock state for an active DOM fullscreen view (triggers the 4 s warning).
    pub fn feed_keyboard_lock_changed(&self, view_id: u64, locked: bool) {
        let next_state = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.model.fullscreen.dom_fullscreen_view_id != Some(view_id) {
                return;
            }
            if !state.model.fullscreen.set_keyboard_locked(locked) {
                return;
            }
            state.model.fullscreen.clone()
        };
        self.bus.publish(Event::FullscreenChanged { state: next_state });
    }

    /// Records that `tab_id` entered pointer lock.
    pub fn feed_pointer_lock_entered(&self, tab_id: TabId, url: &str) {
        let next_state = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !state.model.fullscreen.enter_pointer_lock(tab_id, url) {
                return;
            }
            state.model.fullscreen.clone()
        };
        self.bus.publish(Event::FullscreenChanged { state: next_state });
    }

    /// Records that pointer lock ended (either engine-initiated or via Esc).
    pub fn exit_pointer_lock(&self) {
        let (tab_id, next_state) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let Some(tab_id) = state.model.fullscreen.exit_pointer_lock() else {
                return;
            };
            (tab_id, state.model.fullscreen.clone())
        };
        self.bus.publish(Event::FullscreenChanged { state: next_state });
        // The page lets go too (when it released the lock itself, this changes nothing there).
        if let Some(source) = self.current_tab_source() {
            let _ = source.exit_pointer_lock_for_tab(tab_id);
        }
    }

    /// Exits DOM fullscreen and pointer lock when the OS window loses focus.
    pub fn on_window_blur_for_fullscreen(&self) {
        let (has_dom, has_pl) = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            (
                state.model.fullscreen.is_dom_fullscreen(),
                state.model.fullscreen.is_pointer_locked(),
            )
        };
        if has_dom {
            self.exit_dom_fullscreen(true);
        }
        if has_pl {
            self.exit_pointer_lock();
        }
    }

    /// Exits DOM fullscreen (and pointer lock) when switching away to a different tab.
    pub(crate) fn on_tab_switched_for_fullscreen(&self, prev_tab: Option<TabId>, next_tab: Option<TabId>) {
        if prev_tab == next_tab {
            return;
        }
        let (should_exit_dom, should_exit_pl) = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let dom_exit = state.model.fullscreen.dom_fullscreen_tab.is_some_and(|fs_tab| {
                // If a Glance tab is in DOM fullscreen, keep it only while Glance is still open on the active tab.
                let still_open_glance = state.model.glance.as_ref().is_some_and(|g| g.tab_id == fs_tab);
                !still_open_glance && Some(fs_tab) != next_tab
            });
            let pl_exit = state
                .model
                .fullscreen
                .pointer_lock_tab
                .is_some_and(|pl_tab| Some(pl_tab) != next_tab);
            (dom_exit, pl_exit)
        };
        if should_exit_dom {
            self.exit_dom_fullscreen(true);
        }
        if should_exit_pl {
            self.exit_pointer_lock();
        }
    }

    /// Exits DOM fullscreen and pointer lock if `tab_id` is closed, unloaded, or its Glance card closes.
    pub(crate) fn on_tab_removed_for_fullscreen(&self, tab_id: TabId) {
        let (should_exit_dom, should_exit_pl) = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            (
                state.model.fullscreen.dom_fullscreen_tab == Some(tab_id),
                state.model.fullscreen.pointer_lock_tab == Some(tab_id),
            )
        };
        if should_exit_dom {
            self.exit_dom_fullscreen(true);
        }
        if should_exit_pl {
            self.exit_pointer_lock();
        }
    }

    /// Reconciles an external OS window fullscreen transition (for example, a WM shortcut leaving fullscreen).
    pub fn reconcile_os_window_fullscreen(&self, os_fullscreen: bool) {
        let (exited_dom, next_state) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let expected = state.model.fullscreen.is_window_fullscreen();
            if expected == os_fullscreen {
                return;
            }
            if !os_fullscreen {
                let exited_dom = state.model.fullscreen.exit_dom_fullscreen();
                state.model.fullscreen.browser_fullscreen = false;
                (exited_dom, state.model.fullscreen.clone())
            } else {
                state.model.fullscreen.browser_fullscreen = true;
                (None, state.model.fullscreen.clone())
            }
        };
        if let Some((tab_id, view_id)) = exited_dom {
            if let Some(vid) = view_id
                && let Some(source) = self.current_tab_source()
            {
                source.exit_view_fullscreen(vid);
                source.set_view_is_fullscreen(vid, false);
            }
            self.sync_media_and_wake_lock_for_fullscreen(tab_id, false);
        }
        self.publish_fullscreen_change(next_state, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BrowserCore;
    use crate::commands::CommandError;
    use crate::model::{BrowserModel, Tab};
    use crate::notifications::WebNotification;
    use crate::pip::TabVideoInfo;
    use crate::tab_actions::TabAction;
    use crate::tab_source::TabSource;
    use crate::wake_lock::ScreenWakeLockBackend;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct RecordingTabSource {
        calls: Mutex<Vec<String>>,
    }

    impl RecordingTabSource {
        fn take_calls(&self) -> Vec<String> {
            std::mem::take(&mut *self.calls.lock().unwrap())
        }
    }

    impl TabSource for RecordingTabSource {
        fn new_tab(&self, _: Option<&str>, _: Option<TabId>, _: bool) -> CommandResult {
            Ok(())
        }
        fn close_tab(&self, _: TabId, _: bool) -> CommandResult {
            Ok(())
        }
        fn activate_tab(&self, _: TabId) -> CommandResult {
            Ok(())
        }
        fn navigate_back(&self, _: TabId) -> CommandResult {
            Ok(())
        }
        fn navigate_forward(&self, _: TabId) -> CommandResult {
            Ok(())
        }
        fn reload(&self, _: TabId, _: bool) -> CommandResult {
            Ok(())
        }
        fn stop_loading(&self, _: TabId) -> CommandResult {
            Ok(())
        }
        fn load_url(&self, _: TabId, _: &str) -> CommandResult {
            Ok(())
        }
        fn set_view_is_fullscreen(&self, view_id: u64, is_fullscreen: bool) {
            self.calls
                .lock()
                .unwrap()
                .push(format!("set_is_fullscreen:{view_id}:{is_fullscreen}"));
        }
        fn exit_view_fullscreen(&self, view_id: u64) {
            self.calls.lock().unwrap().push(format!("exit_fullscreen:{view_id}"));
        }
        fn deny_view_fullscreen_window(&self, view_id: u64) {
            self.calls.lock().unwrap().push(format!("deny_fullscreen:{view_id}"));
        }
    }

    #[derive(Default)]
    struct CountingWakeLock {
        acquires: AtomicUsize,
        releases: AtomicUsize,
    }

    impl ScreenWakeLockBackend for CountingWakeLock {
        fn acquire(&self, _reason: &str) {
            self.acquires.fetch_add(1, Ordering::SeqCst);
        }
        fn release(&self) {
            self.releases.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn make_tab(id: TabId, view_id: u64, url: &str, title: &str) -> Tab {
        Tab {
            id,
            view_id: Some(view_id),
            space_id: None,
            folder_id: None,
            split_group_id: None,
            kind: crate::model::TabKind::Normal,
            title: title.into(),
            custom_title: None,
            url: url.into(),
            favicon: None,
            favicon_image: None,
            is_loading: false,
            can_navigate_back: false,
            can_navigate_forward: false,
            can_undo: false,
            can_redo: false,
            is_node_picker_active: false,
            is_audible: false,
            is_muted: false,
            closing: false,
        }
    }

    fn setup_core_with_two_tabs() -> (StubBackend, Arc<RecordingTabSource>, TabId, TabId) {
        let mut model = BrowserModel::default();
        let t1 = TabId(1);
        let t2 = TabId(2);
        model
            .tabs
            .push(make_tab(t1, 101, "https://www.example.com/video", "Video"));
        model.tabs.push(make_tab(t2, 102, "https://other.example.org", "Other"));
        model.active_tab = Some(t1);
        // Every real profile has window 1 (multi-window model): tab activation updates the focused window.
        model.windows.push(crate::model::Window::new_normal(
            crate::model::WindowId(1),
            None,
            Some(t1),
        ));
        let core = StubBackend::from_model(model);
        let source = Arc::new(RecordingTabSource::default());
        core.attach_tab_source(Arc::clone(&source) as Arc<dyn TabSource>);
        (core, source, t1, t2)
    }

    #[test]
    fn dom_fullscreen_protocol_and_f11_restoration() {
        let (core, source, t1, _t2) = setup_core_with_two_tabs();
        let sub = core.subscribe();

        // Enter F11 browser fullscreen first.
        core.invoke(Command::Tabs(TabAction::WindowToggleFullscreen)).unwrap();
        assert!(core.model().fullscreen.browser_fullscreen);
        assert!(core.model().fullscreen.is_browser_fullscreen_only());
        assert!(core.model().window_fullscreen);

        // Active tab requests DOM fullscreen.
        core.feed_view_fullscreen_request(101, true);
        assert_eq!(core.model().fullscreen.dom_fullscreen_tab, Some(t1));
        assert_eq!(
            core.model().fullscreen.dom_fullscreen_domain.as_deref(),
            Some("example.com")
        );
        assert!(core.model().window_fullscreen);
        assert_eq!(source.take_calls(), vec!["set_is_fullscreen:101:true"]);

        // Exiting DOM fullscreen via Esc returns to F11 (not normal window!).
        core.invoke(Command::FullscreenExitDom).unwrap();
        assert!(!core.model().fullscreen.is_dom_fullscreen());
        assert!(core.model().fullscreen.browser_fullscreen);
        assert!(core.model().window_fullscreen);
        assert_eq!(
            source.take_calls(),
            vec!["exit_fullscreen:101", "set_is_fullscreen:101:false"]
        );

        // No WindowSetFullscreen(false) was requested while F11 stayed active.
        let mut saw_os_exit = false;
        while let Ok(ev) = sub.try_recv() {
            if matches!(
                ev,
                Event::ViewRequested {
                    request: ViewRequest::WindowSetFullscreen { fullscreen: false },
                    ..
                }
            ) {
                saw_os_exit = true;
            }
        }
        assert!(!saw_os_exit);

        // Exiting fullscreen leaves F11 and requests OS window exit.
        core.invoke(Command::FullscreenExit).unwrap();
        assert!(!core.model().fullscreen.is_window_fullscreen());
        assert!(!core.model().window_fullscreen);
        let mut saw_os_exit_after = false;
        while let Ok(ev) = sub.try_recv() {
            if matches!(
                ev,
                Event::ViewRequested {
                    request: ViewRequest::WindowSetFullscreen { fullscreen: false },
                    ..
                }
            ) {
                saw_os_exit_after = true;
            }
        }
        assert!(saw_os_exit_after);
    }

    #[test]
    fn background_tab_or_unfocused_window_fullscreen_is_denied() {
        let (core, source, _t1, _t2) = setup_core_with_two_tabs();

        // Background tab (view 102) denied.
        core.feed_view_fullscreen_request(102, true);
        assert!(!core.model().fullscreen.is_dom_fullscreen());
        assert_eq!(source.take_calls(), vec!["deny_fullscreen:102"]);

        // Active tab when window is unfocused denied.
        core.feed_view_fullscreen_request(101, false);
        assert!(!core.model().fullscreen.is_dom_fullscreen());
        assert_eq!(source.take_calls(), vec!["deny_fullscreen:101"]);
    }

    #[test]
    fn tab_switch_and_window_blur_exit_dom_fullscreen() {
        let (core, source, t1, t2) = setup_core_with_two_tabs();

        core.feed_view_fullscreen_request(101, true);
        assert_eq!(core.model().fullscreen.dom_fullscreen_tab, Some(t1));
        let _ = source.take_calls();

        // Switching to tab 2 exits DOM fullscreen.
        core.feed_tab_activated(Some(t2));
        assert!(!core.model().fullscreen.is_dom_fullscreen());
        assert_eq!(
            source.take_calls(),
            vec!["exit_fullscreen:101", "set_is_fullscreen:101:false"]
        );

        // Re-enter on tab 2, then window blur exits DOM fullscreen.
        core.feed_view_fullscreen_request(102, true);
        assert_eq!(core.model().fullscreen.dom_fullscreen_tab, Some(t2));
        let _ = source.take_calls();

        core.on_window_blur_for_fullscreen();
        assert!(!core.model().fullscreen.is_dom_fullscreen());
        assert_eq!(
            source.take_calls(),
            vec!["exit_fullscreen:102", "set_is_fullscreen:102:false"]
        );
    }

    #[test]
    fn dom_fullscreen_holds_web_notifications_and_flushes_on_exit() {
        let (core, _source, t1, _t2) = setup_core_with_two_tabs();

        core.feed_view_fullscreen_request(101, true);
        assert!(core.model().window_fullscreen);

        core.feed_notification_show(WebNotification {
            id: 1,
            page_id: 1,
            tab_id: Some(t1),
            replaces: None,
            attribution: "chat.example.com".into(),
            title: "Ping".into(),
            body: "Hello".into(),
            tag: String::new(),
            language: "en".into(),
            direction: crate::notifications::NotificationDirection::Auto,
            silent: None,
            require_interaction: false,
            renotify: false,
            icon: None,
            buttons: Vec::new(),
            delivery: crate::notifications::NotificationDelivery::System,
        });
        assert_eq!(core.model().held_web_notifications_count, 1);

        // Engine exits fullscreen -> notifications are flushed.
        core.feed_view_exit_fullscreen_request(101);
        assert!(!core.model().window_fullscreen);
        assert_eq!(core.model().held_web_notifications_count, 0);
    }

    #[test]
    fn glance_fullscreen_video_acquires_wake_lock_and_releases_on_exit() {
        let (core, _source, t1, _t2) = setup_core_with_two_tabs();
        let wake = Arc::new(CountingWakeLock::default());
        core.attach_wake_lock_backend(Arc::clone(&wake) as Arc<dyn ScreenWakeLockBackend>);

        // Add a Glance tab (not model.active_tab, which stays t1).
        let glance_tab = TabId(3);
        {
            let mut state = core.state.lock().unwrap();
            state
                .model
                .tabs
                .push(make_tab(glance_tab, 103, "https://player.example.com", "Glance Video"));
            state.model.glance = Some(crate::split::Glance {
                tab_id: glance_tab,
                parent_tab_id: Some(t1),
                origin: None,
                confirming: false,
            });
        }
        core.feed_tab_video_info(
            glance_tab,
            TabVideoInfo {
                has_playing_video: true,
                has_visible_playing_video: true,
                ..TabVideoInfo::default()
            },
        );
        assert!(!core.model().wake_lock_active);

        // Glance tab requests DOM fullscreen -> allowed, acquires wake lock!
        core.feed_view_fullscreen_request(103, true);
        assert_eq!(core.model().fullscreen.dom_fullscreen_tab, Some(glance_tab));
        assert!(core.model().wake_lock_active);
        assert_eq!(wake.acquires.load(Ordering::SeqCst), 1);

        // Exiting DOM fullscreen releases wake lock.
        core.exit_dom_fullscreen(true);
        assert!(!core.model().wake_lock_active);
        assert_eq!(wake.releases.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn command_parsing_round_trips_fullscreen_commands() {
        let exit = Command::from_name_and_args("fullscreen.exit", &[]).unwrap();
        assert_eq!(exit, Command::FullscreenExit);
        assert_eq!(exit.name(), "fullscreen.exit");

        let exit_dom = Command::from_name_and_args("fullscreen.exit_dom", &[]).unwrap();
        assert_eq!(exit_dom, Command::FullscreenExitDom);
        assert_eq!(exit_dom.name(), "fullscreen.exit_dom");

        let exit_pl = Command::from_name_and_args("pointer_lock.exit", &[]).unwrap();
        assert_eq!(exit_pl, Command::PointerLockExit);
        assert_eq!(exit_pl.name(), "pointer_lock.exit");

        let _: Result<Command, CommandError> = Command::from_name_and_args("fullscreen.exit", &[]);
    }
}
