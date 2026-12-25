/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Fullscreen (browser F11 and DOM/page `requestFullscreen`), pointer lock, and keyboard lock handling in [`StubBackend`].

use super::{InvokingWindowScope, StubBackend};
use crate::commands::{Command, CommandResult};
use crate::events::{Event, ViewRequest};
use crate::fullscreen::FullscreenState;
use crate::model::{TabId, WindowId};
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
    /// and notifies the OS window of `window` via `ViewRequest::WindowSetFullscreen` when its desired fullscreen state
    /// changes.
    fn publish_fullscreen_change(
        &self,
        state: FullscreenState,
        window: Option<WindowId>,
        desired_os_fullscreen: Option<bool>,
    ) {
        let is_window_fs = state.is_window_fullscreen();
        self.bus.publish(Event::FullscreenChanged { state });
        self.set_window_fullscreen(is_window_fs);
        if let Some(fullscreen) = desired_os_fullscreen {
            let _scope = window.map(InvokingWindowScope::enter);
            self.request_view(ViewRequest::WindowSetFullscreen { fullscreen });
        }
    }

    /// Takes `window` out of DOM and browser fullscreen, if it is the window in fullscreen. `os_window_follows` asks its
    /// OS window to leave fullscreen too.
    fn leave_fullscreen_of_window(&self, window: WindowId, os_window_follows: bool) {
        let (exited_dom, next_state) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.model.fullscreen.window != Some(window) {
                return;
            }
            let exited_dom = state.model.fullscreen.leave();
            (exited_dom, state.model.fullscreen.clone())
        };
        self.tell_page_fullscreen_ended(exited_dom);
        self.publish_fullscreen_change(next_state, Some(window), os_window_follows.then_some(false));
    }

    /// Only one window is in fullscreen at a time: takes any window other than `window` out of it.
    fn leave_fullscreen_of_other_windows(&self, window: WindowId) {
        let owner = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.model.fullscreen.window
        };
        if let Some(owner) = owner.filter(|&owner| owner != window) {
            self.leave_fullscreen_of_window(owner, true);
        }
    }

    /// Ends DOM fullscreen for the page that [`FullscreenState::leave`] or a toggle took out of it.
    fn tell_page_fullscreen_ended(&self, exited_dom: Option<(TabId, Option<u64>)>) {
        let Some((tab_id, view_id)) = exited_dom else {
            return;
        };
        if let Some(vid) = view_id
            && let Some(source) = self.current_tab_source()
        {
            source.exit_view_fullscreen(vid);
            source.set_view_is_fullscreen(vid, false);
        }
        self.sync_media_and_wake_lock_for_fullscreen(tab_id, false);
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
        let window = self.invoking_or_focused_window();
        self.leave_fullscreen_of_other_windows(window);
        let (exited_dom, next_state, desired_os) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let prev_os = state.model.fullscreen.is_window_fullscreen();
            let exited_dom = state.model.fullscreen.toggle_browser_fullscreen();
            let next_os = state.model.fullscreen.is_window_fullscreen();
            state.model.fullscreen.window = next_os.then_some(window);
            let snapshot = state.model.fullscreen.clone();
            (exited_dom, snapshot, (prev_os != next_os).then_some(next_os))
        };

        self.tell_page_fullscreen_ended(exited_dom);
        self.publish_fullscreen_change(next_state, Some(window), desired_os);
    }

    /// Exits whichever fullscreen / pointer-lock state is active in the invoking window:
    /// 1. If DOM fullscreen is active -> exits DOM fullscreen (returning to F11 if browser fullscreen was on).
    /// 2. Else if pointer lock is active -> exits pointer lock.
    /// 3. Else if browser fullscreen (F11) is active -> exits browser fullscreen.
    pub fn exit_fullscreen(&self) {
        let window = self.invoking_or_focused_window();
        let (is_dom, is_pl, is_browser) = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let fullscreen = state.model.fullscreen.for_window(window);
            (
                fullscreen.is_dom_fullscreen(),
                fullscreen.is_pointer_locked(),
                fullscreen.browser_fullscreen,
            )
        };
        if is_dom {
            self.exit_dom_fullscreen(true);
        } else if is_pl {
            self.exit_pointer_lock();
        } else if is_browser {
            self.leave_fullscreen_of_window(window, true);
        }
    }

    /// Handles an engine `view_fullscreen_window(view_id)` request (`Element.requestFullscreen()`).
    ///
    /// Denies the request (`view_deny_fullscreen_window`) if `view_id` does not belong to a currently visible tab
    /// (active tab, pane of the active split group, or currently open Glance tab) or if `focused_window`, the window
    /// showing the page when that window has the focus, is `None`.
    pub fn feed_view_fullscreen_request(&self, view_id: u64, focused_window: Option<WindowId>) {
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

        let Some(window) = focused_window.filter(|_| is_visible) else {
            if let Some(source) = self.current_tab_source() {
                source.deny_view_fullscreen_window(view_id);
            }
            return;
        };

        self.leave_fullscreen_of_other_windows(window);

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
        self.enter_dom_fullscreen_for_tab(window, tab_id, Some(view_id), &url, locked_keys.is_some());
        if let Some(keys) = locked_keys {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.model.fullscreen.locked_keys = keys;
        }
    }

    /// Enters DOM fullscreen for `tab_id` in `window`.
    fn enter_dom_fullscreen_for_tab(
        &self,
        window: WindowId,
        tab_id: TabId,
        view_id: Option<u64>,
        url: &str,
        keyboard_locked: bool,
    ) {
        let (next_state, need_os_fullscreen) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let was_window_fs = state.model.fullscreen.is_window_fullscreen();
            state
                .model
                .fullscreen
                .enter_dom_fullscreen(tab_id, view_id, url, keyboard_locked);
            state.model.fullscreen.window = Some(window);
            (state.model.fullscreen.clone(), !was_window_fs)
        };

        self.clear_vim_overlays_for_gameplay(tab_id);
        self.sync_media_and_wake_lock_for_fullscreen(tab_id, true);
        self.publish_fullscreen_change(next_state, Some(window), need_os_fullscreen.then_some(true));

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
        let (exited, window, next_state, desired_os) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let window = state.model.fullscreen.window;
            let Some(exited) = state.model.fullscreen.exit_dom_fullscreen() else {
                return;
            };
            let stay_fullscreen = state.model.fullscreen.browser_fullscreen;
            let snapshot = state.model.fullscreen.clone();
            (exited, window, snapshot, (!stay_fullscreen).then_some(false))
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
        self.publish_fullscreen_change(next_state, window, desired_os);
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
        self.clear_vim_overlays_for_gameplay(tab_id);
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

    /// Releases the pointer lock when the OS window loses focus. Fullscreen stays: the user may be working on another
    /// monitor while a video plays on this one.
    pub fn on_window_blur_for_fullscreen(&self) {
        self.exit_pointer_lock();
    }

    /// Ends the fullscreen of a window that closed (its page may live on in another window).
    pub(super) fn on_window_closed_for_fullscreen(&self, window: WindowId) {
        self.leave_fullscreen_of_window(window, false);
    }

    /// Exits DOM fullscreen (and pointer lock) when switching away to a different tab. A switch in another window than
    /// the one in fullscreen leaves DOM fullscreen alone.
    pub(crate) fn on_tab_switched_for_fullscreen(&self, prev_tab: Option<TabId>, next_tab: Option<TabId>) {
        if prev_tab == next_tab {
            return;
        }
        let (should_exit_dom, should_exit_pl) = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let dom_exit = state.model.fullscreen.dom_fullscreen_tab.is_some_and(|fs_tab| {
                // If a Glance tab is in DOM fullscreen, keep it only while Glance is still open on the active tab.
                let still_open_glance = state.model.glance.as_ref().is_some_and(|g| g.tab_id == fs_tab)
                    || next_tab
                        .and_then(|id| state.model.glance_of(id))
                        .is_some_and(|g| g.tab_id == fs_tab);
                let switched_here = state
                    .model
                    .fullscreen
                    .window
                    .and_then(|id| state.model.window(id))
                    .is_none_or(|window| window.active_tab == next_tab);
                switched_here && !still_open_glance && Some(fs_tab) != next_tab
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

    /// Reconciles an external OS fullscreen transition of `window` (for example, a WM shortcut leaving fullscreen).
    pub fn reconcile_os_window_fullscreen(&self, window: WindowId, os_fullscreen: bool) {
        if !os_fullscreen {
            self.leave_fullscreen_of_window(window, false);
            return;
        }
        let next_state = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            // While another window is in fullscreen, this one fills its screen with its normal UI.
            if state.model.fullscreen.window.is_some() {
                return;
            }
            state.model.fullscreen.browser_fullscreen = true;
            state.model.fullscreen.window = Some(window);
            state.model.fullscreen.clone()
        };
        self.publish_fullscreen_change(next_state, Some(window), None);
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

    const WINDOW: WindowId = WindowId(1);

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
        model
            .windows
            .push(crate::model::Window::new_normal(WINDOW, None, Some(t1)));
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
        core.feed_view_fullscreen_request(101, Some(WINDOW));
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
        core.feed_view_fullscreen_request(102, Some(WINDOW));
        assert!(!core.model().fullscreen.is_dom_fullscreen());
        assert_eq!(source.take_calls(), vec!["deny_fullscreen:102"]);

        // Active tab when window is unfocused denied.
        core.feed_view_fullscreen_request(101, None);
        assert!(!core.model().fullscreen.is_dom_fullscreen());
        assert_eq!(source.take_calls(), vec!["deny_fullscreen:101"]);
    }

    #[test]
    fn dom_fullscreen_ends_on_tab_switch_and_stays_on_window_blur() {
        let (core, source, t1, t2) = setup_core_with_two_tabs();

        core.feed_view_fullscreen_request(101, Some(WINDOW));
        assert_eq!(core.model().fullscreen.dom_fullscreen_tab, Some(t1));
        let _ = source.take_calls();

        // Switching to tab 2 exits DOM fullscreen.
        core.feed_tab_activated(Some(t2));
        assert!(!core.model().fullscreen.is_dom_fullscreen());
        assert_eq!(
            source.take_calls(),
            vec!["exit_fullscreen:101", "set_is_fullscreen:101:false"]
        );

        // Re-enter on tab 2: the user moves to another monitor, and the page stays in fullscreen without the pointer.
        core.feed_view_fullscreen_request(102, Some(WINDOW));
        assert_eq!(core.model().fullscreen.dom_fullscreen_tab, Some(t2));
        core.feed_pointer_lock_entered(t2, "https://other.example.org");
        let _ = source.take_calls();

        core.on_window_blur_for_fullscreen();
        assert_eq!(core.model().fullscreen.dom_fullscreen_tab, Some(t2));
        assert!(!core.model().fullscreen.is_pointer_locked());
        assert!(source.take_calls().is_empty());
    }

    /// Opens a second window with tabs 3 (view 103, shown) and 4, and gives it the focus.
    fn focus_second_window(core: &StubBackend) -> (WindowId, TabId) {
        let (window, tab) = (WindowId(2), TabId(3));
        {
            let mut state = core.state.lock().unwrap();
            state
                .model
                .tabs
                .push(make_tab(tab, 103, "https://third.example.net", "Third"));
            state
                .model
                .tabs
                .push(make_tab(TabId(4), 104, "https://fourth.example.net", "Fourth"));
            state.model.tab_windows.insert(tab, window);
            state.model.tab_windows.insert(TabId(4), window);
            state
                .model
                .windows
                .push(crate::model::Window::new_normal(window, None, Some(tab)));
        }
        core.on_window_blur_for_fullscreen();
        core.invoke(Command::WindowFocus { window_id: window }).unwrap();
        (window, tab)
    }

    /// The fullscreen changes asked of OS windows since the last call.
    fn os_requests(sub: &crate::events::Subscription) -> Vec<(Option<WindowId>, bool)> {
        let mut requests = Vec::new();
        while let Ok(event) = sub.try_recv() {
            if let Event::ViewRequested {
                window,
                request: ViewRequest::WindowSetFullscreen { fullscreen },
            } = event
            {
                requests.push((window, fullscreen));
            }
        }
        requests
    }

    #[test]
    fn fullscreen_belongs_to_one_window() {
        let (core, _source, t1, t2) = setup_core_with_two_tabs();
        let sub = core.subscribe();
        core.feed_view_fullscreen_request(101, Some(WINDOW));
        let (second, _) = focus_second_window(&core);

        // Only the first window shows the page in fullscreen.
        assert_eq!(core.model_for_window(WINDOW).fullscreen.dom_fullscreen_tab, Some(t1));
        assert!(!core.model_for_window(second).fullscreen.is_window_fullscreen());
        let mut second_view = core.model_for_window(second);
        second_view.apply_event(&Event::FullscreenChanged {
            state: core.model().fullscreen.clone(),
        });
        assert!(!second_view.fullscreen.is_dom_fullscreen());

        // Escape, a tab switch and a WM fullscreen change in the second window leave the first alone.
        core.invoke_in(second, Command::FullscreenExit).unwrap();
        core.feed_tab_activated(Some(TabId(4)));
        assert_eq!(core.model_for_window(second).active_tab, Some(TabId(4)));
        core.reconcile_os_window_fullscreen(second, true);
        core.reconcile_os_window_fullscreen(second, false);
        assert_eq!(core.model().fullscreen.dom_fullscreen_tab, Some(t1));
        assert_eq!(os_requests(&sub), vec![(Some(WINDOW), true)]);

        // The page leaving by itself (its video ended) reaches the first window, not the focused one.
        core.feed_view_exit_fullscreen_request(101);
        assert_eq!(os_requests(&sub), vec![(Some(WINDOW), false)]);
        assert_eq!(core.model().fullscreen.window, None);

        // A tab switch in the first window ends its fullscreen, also while the second has the focus.
        core.invoke(Command::WindowFocus { window_id: WINDOW }).unwrap();
        core.feed_view_fullscreen_request(101, Some(WINDOW));
        core.invoke(Command::WindowFocus { window_id: second }).unwrap();
        core.feed_tab_activated(Some(t2));
        assert!(!core.model().fullscreen.is_dom_fullscreen());
        assert_eq!(os_requests(&sub), vec![(Some(WINDOW), true), (Some(WINDOW), false)]);
    }

    #[test]
    fn a_second_window_entering_fullscreen_takes_it_over() {
        let (core, source, _t1, _t2) = setup_core_with_two_tabs();
        let sub = core.subscribe();
        core.feed_view_fullscreen_request(101, Some(WINDOW));
        let (second, third_tab) = focus_second_window(&core);
        let _ = source.take_calls();

        core.feed_view_fullscreen_request(103, Some(second));
        assert_eq!(core.model().fullscreen.dom_fullscreen_tab, Some(third_tab));
        assert_eq!(
            source.take_calls(),
            vec![
                "exit_fullscreen:101",
                "set_is_fullscreen:101:false",
                "set_is_fullscreen:103:true"
            ]
        );
        assert_eq!(
            os_requests(&sub),
            vec![(Some(WINDOW), true), (Some(WINDOW), false), (Some(second), true)]
        );

        // F11 in the first window does the same.
        core.invoke_in(WINDOW, Command::Tabs(TabAction::WindowToggleFullscreen))
            .unwrap();
        assert!(core.model_for_window(WINDOW).fullscreen.is_browser_fullscreen_only());
        assert_eq!(os_requests(&sub), vec![(Some(second), false), (Some(WINDOW), true)]);
    }

    #[test]
    fn closing_the_window_in_fullscreen_ends_it() {
        let (core, source, _t1, _t2) = setup_core_with_two_tabs();
        core.feed_view_fullscreen_request(101, Some(WINDOW));
        focus_second_window(&core);
        let _ = source.take_calls();

        core.invoke_in(WINDOW, Command::Tabs(TabAction::WindowClose)).unwrap();
        assert!(!core.model().fullscreen.is_window_fullscreen());
        assert!(source.take_calls().contains(&"exit_fullscreen:101".to_string()));
    }

    #[test]
    fn dom_fullscreen_holds_web_notifications_and_flushes_on_exit() {
        let (core, _source, t1, _t2) = setup_core_with_two_tabs();

        core.feed_view_fullscreen_request(101, Some(WINDOW));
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
        core.feed_view_fullscreen_request(103, Some(WINDOW));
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

    #[test]
    fn pointer_lock_and_dom_fullscreen_clear_vim_overlays_and_enable_game_passthrough() {
        let core = StubBackend::new();
        core.invoke(Command::VimSetEnabled { enabled: true }).unwrap();
        let tab = core.model().active_tab.unwrap();

        // Enter Explorer chrome mode and put pending keys in Vim state.
        core.set_chrome_mode(crate::model::InputMode::Explorer);
        assert_eq!(core.model().input_mode, crate::model::InputMode::Explorer);
        assert!(!core.model().is_pointer_lock_passthrough());

        // Acquiring pointer lock clears Explorer chrome mode and enables full game passthrough.
        core.feed_pointer_lock_entered(tab, "https://hazmobfps.io/");
        assert!(core.model().is_pointer_lock_passthrough());
        assert_eq!(core.model().input_mode, crate::model::InputMode::Normal);
        assert!(core.model().pending_keys.is_empty());

        // Exiting pointer lock ends passthrough and restores normal Vim interaction.
        core.exit_pointer_lock();
        assert!(!core.model().is_pointer_lock_passthrough());
        assert_eq!(core.model().input_mode, crate::model::InputMode::Normal);
    }
}
