/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Multi-window lifecycle, private browsing isolation, ZenWindowSync coordination, close/quit preflight + warnings,
//! and Recently Closed Windows undo in [`StubBackend`].

use super::{INVOKING_WINDOW, RESTORED_TAB_IDS, StubBackend};
use crate::BrowserCore;
use crate::commands::{Command, CommandError, CommandResult};
use crate::events::{Event, ViewRequest};
use crate::model::{Space, SpaceGradient, SpaceId, Tab, TabId, TabKind, Window, WindowId};
use crate::tab_source::TabSource;
use crate::windows::{
    CloseWarningAction, CloseWarningPrompt, ClosedItemKind, QuitSource, WindowKind, quit_shortcut_label,
    quit_warning_kind, window_close_warning_kind,
};
use std::sync::Arc;

/// In-flight async Hub `beforeunload` preflight for a window close or application quit.
#[derive(Clone, Debug)]
pub(super) enum PendingClosePreflight {
    Window {
        window_id: WindowId,
        remaining_tabs: Vec<TabId>,
        active_request: Option<(TabId, u64)>,
    },
    Quit {
        remaining_tabs: Vec<TabId>,
        active_request: Option<(TabId, u64)>,
    },
}

impl StubBackend {
    /// Returns the window whose view invoked the running command, else the focused window, else Window 1.
    pub fn invoking_or_focused_window(&self) -> WindowId {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        Self::resolve_window_locked(&state.model)
    }

    pub(super) fn resolve_window_locked(model: &crate::model::BrowserModel) -> WindowId {
        INVOKING_WINDOW
            .get()
            .filter(|id| model.window(*id).is_some())
            .or_else(|| model.focused_window())
            .unwrap_or(WindowId(1))
    }

    /// Returns a snapshot of the browser model projected for `window_id`.
    pub fn model_for_window(&self, window_id: WindowId) -> crate::model::BrowserModel {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.model.project_for_window(window_id)
    }

    /// Adds an empty window of `kind` to the model and gives it the focus. A Blank, private or popup window gets a space
    /// of its own.
    pub(super) fn add_window_locked(model: &mut crate::model::BrowserModel, kind: WindowKind) -> Window {
        let new_id = WindowId(model.windows.iter().map(|w| w.id.0).max().unwrap_or(0) + 1);
        let invoking_id = Self::resolve_window_locked(model);

        let active_space = match kind {
            WindowKind::Normal => {
                // Inherit the invoking normal window's active synced space, or fall back to the first synced space.
                model
                    .window(invoking_id)
                    .filter(|w| w.kind.is_synced())
                    .and_then(|w| w.active_space)
                    .filter(|sid| !model.space_owners.contains_key(sid))
                    .or_else(|| {
                        model
                            .spaces
                            .iter()
                            .find(|s| !model.space_owners.contains_key(&s.id))
                            .map(|s| s.id)
                    })
            }
            WindowKind::Blank | WindowKind::Popup => {
                let space_id = SpaceId(model.spaces.iter().map(|s| s.id.0).max().unwrap_or(0) + 1);
                model.spaces.push(Space {
                    id: space_id,
                    name: "Default".to_string(),
                    icon: "window".to_string(),
                    gradient: SpaceGradient {
                        stops: vec![(34, 36, 54)],
                        angle_deg: 135.0,
                        opacity: 0.0,
                    },
                    last_active_tab: None,
                });
                model.space_owners.insert(space_id, new_id);
                Some(space_id)
            }
            WindowKind::Private => {
                let space_id = SpaceId(model.spaces.iter().map(|s| s.id.0).max().unwrap_or(0) + 1);
                model.spaces.push(Space {
                    id: space_id,
                    name: "Incognito".to_string(),
                    icon: "private-window".to_string(),
                    gradient: SpaceGradient {
                        stops: vec![(22, 26, 40), (34, 42, 62)],
                        angle_deg: 135.0,
                        opacity: 0.42,
                    },
                    last_active_tab: None,
                });
                model.space_owners.insert(space_id, new_id);
                Some(space_id)
            }
        };

        let window = match kind {
            WindowKind::Normal => Window::new_normal(new_id, active_space, None),
            WindowKind::Blank => Window::new_blank(new_id, active_space, None),
            WindowKind::Private => Window::new_private(new_id, active_space, None),
            WindowKind::Popup => Window::new_popup(
                new_id,
                active_space,
                false,
                crate::windows::PopupWindow {
                    placement: crate::windows::PopupPlacement::default(),
                    opener_window: Some(invoking_id),
                },
            ),
        };
        model.windows.push(window.clone());
        model.focused_window = Some(new_id);
        model.active_space = active_space;
        model.active_tab = None;
        window
    }

    /// Opens a new browser window of `kind` (`Normal`, `Blank`, or `Private`), optionally loading `initial_url`.
    pub fn open_window(
        &self,
        kind: WindowKind,
        initial_url: Option<String>,
        tab_source: Option<&Arc<dyn TabSource>>,
    ) -> Result<WindowId, CommandError> {
        let (window, spaces_snapshot, windows_event) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let window = Self::add_window_locked(&mut state.model, kind);
            (
                window,
                (!kind.is_synced()).then(|| state.model.spaces.clone()),
                state.model.windows_changed_event(),
            )
        };

        if let Some(spaces) = spaces_snapshot {
            self.bus.publish(Event::SpacesUpdated { spaces });
        }
        self.bus.publish(Event::WindowOpened { window: window.clone() });
        self.bus.publish(windows_event);

        let is_private = kind.is_private();
        if let Some(source) = tab_source {
            source.new_tab_in_window(window.id, initial_url.as_deref(), None, true, is_private)?;
        } else {
            self.handle_stub_tab_new_in_window(window.id, initial_url, None, true)?;
        }
        Ok(window.id)
    }

    /// Opens a popup window for a page that `opener_window` opened (see [`WindowKind::Popup`]), with no tab yet: the
    /// caller adopts the opened page's view into it.
    pub fn open_popup_window(
        &self,
        opener_window: Option<WindowId>,
        is_private: bool,
        placement: crate::windows::PopupPlacement,
    ) -> WindowId {
        let (window, spaces, windows_event) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let new_id = WindowId(state.model.windows.iter().map(|w| w.id.0).max().unwrap_or(0) + 1);
            // Its own space, as a Blank window has, so its tab is in no other window's lists.
            let space_id = SpaceId(state.model.spaces.iter().map(|s| s.id.0).max().unwrap_or(0) + 1);
            state.model.spaces.push(Space {
                id: space_id,
                name: "Popup".to_string(),
                icon: "window".to_string(),
                gradient: SpaceGradient {
                    stops: vec![(34, 36, 54)],
                    angle_deg: 135.0,
                    opacity: 0.0,
                },
                last_active_tab: None,
            });
            state.model.space_owners.insert(space_id, new_id);
            let window = Window::new_popup(
                new_id,
                Some(space_id),
                is_private,
                crate::windows::PopupWindow {
                    placement,
                    opener_window,
                },
            );
            state.model.windows.push(window.clone());
            state.model.focused_window = Some(new_id);
            state.model.active_space = Some(space_id);
            state.model.active_tab = None;
            (window, state.model.spaces.clone(), state.model.windows_changed_event())
        };
        self.bus.publish(Event::SpacesUpdated { spaces });
        self.bus.publish(Event::WindowOpened { window: window.clone() });
        self.bus.publish(windows_event);
        window.id
    }

    /// Records that `window_id` gained OS focus and mirrors its active space/tab into top-level model fields.
    pub(super) fn handle_window_focus(&self, window_id: WindowId) -> CommandResult {
        let changed = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(window) = state.model.window(window_id).cloned() else {
                return Ok(());
            };
            let was_focused = state.model.focused_window == Some(window_id)
                && state.model.active_space == window.active_space
                && state.model.active_tab == window.active_tab;
            if was_focused {
                return Ok(());
            }
            state.model.focused_window = Some(window_id);
            state.model.active_space = window.active_space;
            state.model.active_tab = window.active_tab;
            Some(state.model.windows_changed_event())
        };
        if let Some(windows_event) = changed {
            self.bus.publish(windows_event);
        }
        Ok(())
    }

    /// Creates a stub tab (without an external `TabSource`) inside `window_id`.
    pub(super) fn handle_stub_tab_new_in_window(
        &self,
        window_id: WindowId,
        url: Option<String>,
        after: Option<TabId>,
        activate: bool,
    ) -> CommandResult {
        let tab = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let id = TabId(state.next_tab_id);
            state.next_tab_id += 1;
            let is_private = state.model.window(window_id).is_some_and(|w| w.is_private);
            let raw_url = url.unwrap_or_else(|| if is_private { "about:blank" } else { "about:newtab" }.to_string());
            let resolved_url = crate::privacy::maybe_upgrade_https_only_url(
                &raw_url,
                state.model.settings.https_only_mode,
                is_private,
                &state.model.settings.https_only_exceptions,
            )
            .unwrap_or(raw_url);
            let title = if matches!(resolved_url.as_str(), "" | "about:blank" | "about:newtab") {
                "New Tab".to_string()
            } else {
                resolved_url.clone()
            };
            let space_id = state
                .model
                .window(window_id)
                .and_then(|w| w.active_space)
                .or(state.model.active_space);
            Tab {
                id,
                view_id: None,
                space_id,
                folder_id: None,
                split_group_id: None,
                kind: TabKind::Normal,
                title,
                custom_title: None,
                url: resolved_url,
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
        };
        self.feed_tab_opened_in_window(window_id, tab, after, activate);
        Ok(())
    }

    /// Records a tab opened inside `window_id` and publishes the corresponding events.
    pub fn feed_tab_opened_in_window(&self, window_id: WindowId, mut tab: Tab, after: Option<TabId>, activate: bool) {
        let prev_effective = self.effective_keyed_tab();
        let (opened_event, activated_event, windows_event, bg_toast_tab, focus_home) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.model.tabs.iter().any(|existing| existing.id == tab.id) {
                return;
            }
            let mut target_wid = if state.model.window(window_id).is_some() {
                window_id
            } else {
                Self::resolve_window_locked(&state.model)
            };
            // A popup holds the one page it opened with; another tab opened from it goes to a browser window.
            let mut focus_home = None;
            let popup_has_its_page = state.model.window(target_wid).is_some_and(|w| w.kind.is_popup())
                && state
                    .model
                    .tabs
                    .iter()
                    .any(|t| state.model.is_tab_visible_in_window(t, target_wid));
            if popup_has_its_page {
                target_wid = state.model.tab_home_window(target_wid);
                if tab.space_id.is_some_and(|sid| {
                    state
                        .model
                        .space_owners
                        .get(&sid)
                        .is_some_and(|owner| *owner != target_wid)
                }) {
                    tab.space_id = None;
                }
                if activate {
                    state.model.focused_window = Some(target_wid);
                    focus_home = Some(target_wid);
                }
            }
            let (is_private, target_space, had_active_tab) = state
                .model
                .window(target_wid)
                .map(|w| (w.is_private, w.active_space, w.active_tab.is_some()))
                .unwrap_or((false, state.model.active_space, state.model.active_tab.is_some()));

            if tab.space_id.is_none() && tab.kind != TabKind::Essential {
                tab.space_id = target_space.or(state.model.active_space);
            }
            if is_private {
                state.model.private_tabs.insert(tab.id);
                tab.kind = TabKind::Normal;
            }
            if tab.kind == TabKind::Normal
                || is_private
                || !state.model.window(target_wid).is_some_and(|w| w.kind.is_synced())
            {
                state.model.tab_windows.insert(tab.id, target_wid);
            }

            state.vim.pages.entry(tab.id).or_default().last_url = tab.url.clone();
            let index = after
                .and_then(|after_id| state.model.tabs.iter().position(|existing| existing.id == after_id))
                .map(|position| position + 1)
                .unwrap_or(state.model.tabs.len());
            state.model.tabs.insert(index, tab.clone());
            state.last_opened_tab = Some(tab.id);

            let should_activate = activate || !had_active_tab;
            let is_focused = state.model.focused_window() == Some(target_wid);
            let activated = if should_activate {
                if let Some(window) = state.model.window_mut(target_wid) {
                    window.active_tab = Some(tab.id);
                    if let Some(space_id) = tab.space_id {
                        window.active_space = Some(space_id);
                    }
                }
                if is_focused {
                    state.model.active_tab = Some(tab.id);
                    if let Some(space_id) = tab.space_id {
                        state.model.active_space = Some(space_id);
                    }
                }
                state.vim.tab_recency.retain(|existing| *existing != tab.id);
                state.vim.tab_recency.push(tab.id);
                if let Some(space_id) = tab.space_id {
                    state
                        .model
                        .window_space_last_active
                        .insert((target_wid, space_id), tab.id);
                    if let Some(space) = state.model.spaces.iter_mut().find(|s| s.id == space_id) {
                        space.last_active_tab = Some(tab.id);
                    }
                }
                Some(Event::TabActivated { tab_id: Some(tab.id) })
            } else {
                None
            };
            let bg_toast_tab = (!should_activate
                && !state.suppress_bg_tab_toast
                && state.model.layout.compact_hides_sidebar()
                && state.model.settings.compact_show_background_tab_toast)
                .then_some(tab.id);
            let windows_event = state.model.windows_changed_event();
            (
                Event::TabOpened { tab, index },
                activated,
                windows_event,
                bg_toast_tab,
                focus_home,
            )
        };

        self.bus.publish(opened_event);
        self.bus.publish(windows_event);
        if let Some(window) = focus_home {
            self.bus.publish(Event::ViewRequested {
                window: Some(window),
                request: ViewRequest::FocusWindow,
            });
        }
        if let Some(activated_event) = activated_event {
            self.bus.publish(activated_event);
            self.on_effective_page_changed(prev_effective);
        }
        if let Some(bg_tab_id) = bg_toast_tab {
            self.show_background_tab_toast(bg_tab_id);
        }
    }

    /// Updates the cached hex-encoded `WebView::SessionHistorySnapshot` for a non-private tab.
    pub fn feed_tab_session_history(&self, tab_id: TabId, snapshot_hex: String) {
        if snapshot_hex.is_empty() {
            return;
        }
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if state.model.private_tabs.contains(&tab_id) {
            return;
        }
        if state.model.tab(tab_id).is_none() {
            return;
        }
        state
            .model
            .tab_session_history
            .insert(tab_id, crate::model::SessionHistoryBlob::from_hex(&snapshot_hex));
    }

    /// Requests closing `window_id` (or the invoking/focused window), running warnings BEFORE `beforeunload` preflight.
    pub fn request_window_close(&self, window_id: Option<WindowId>) -> CommandResult {
        let (target_wid, is_last_window, warning) = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let target_wid = window_id
                .filter(|id| state.model.window(*id).is_some())
                .unwrap_or_else(|| Self::resolve_window_locked(&state.model));
            let Some(window) = state.model.window(target_wid) else {
                return Ok(());
            };
            let is_last = state.model.windows.len() <= 1;
            if is_last {
                (target_wid, true, None)
            } else {
                let loaded_visible = state.model.visible_loaded_tab_count_in_window(target_wid);
                let kind = window_close_warning_kind(
                    window.is_private,
                    loaded_visible,
                    state.model.settings.warn_on_close_tabs,
                );
                let prompt = kind.map(|k| CloseWarningPrompt {
                    window_id: target_wid,
                    kind: k,
                    is_quit: false,
                    quit_shortcut_label: quit_shortcut_label(),
                });
                (target_wid, false, prompt)
            }
        };

        if is_last_window {
            return self.request_app_quit(QuitSource::MenuOrOs, Some(target_wid));
        }

        if let Some(prompt) = warning {
            {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                state.model.close_warning = Some(prompt.clone());
            }
            self.bus.publish(Event::CloseWarningChanged { warning: Some(prompt) });
            return Ok(());
        }

        self.begin_window_close_preflight(target_wid)
    }

    /// Requests quitting the application (`QuitSource::Shortcut` for `Ctrl+Q`, `MenuOrOs` for menu / last window).
    pub fn request_app_quit(&self, source: QuitSource, trigger_window: Option<WindowId>) -> CommandResult {
        let warning = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let prompt_wid = trigger_window
                .filter(|id| state.model.window(*id).is_some())
                .unwrap_or_else(|| Self::resolve_window_locked(&state.model));
            let window_count = state.model.windows.len();
            let active_visible = state.model.visible_tab_count_in_window(prompt_wid);
            let total_loaded: usize = state
                .model
                .windows
                .iter()
                .map(|w| state.model.visible_loaded_tab_count_in_window(w.id))
                .sum();
            let kind = quit_warning_kind(
                source,
                window_count,
                active_visible,
                total_loaded,
                state.model.settings.warn_on_close_tabs,
                state.model.settings.warn_on_quit_shortcut,
            );
            kind.map(|k| CloseWarningPrompt {
                window_id: prompt_wid,
                kind: k,
                is_quit: true,
                quit_shortcut_label: quit_shortcut_label(),
            })
        };

        if let Some(prompt) = warning {
            {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                state.model.close_warning = Some(prompt.clone());
            }
            self.bus.publish(Event::CloseWarningChanged { warning: Some(prompt) });
            return Ok(());
        }

        self.begin_quit_preflight()
    }

    /// Handles the user's choice in the close-tabs / quit warning modal.
    pub(super) fn handle_close_warning_answer(&self, action: CloseWarningAction, ask_again: bool) -> CommandResult {
        let prompt = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.close_warning.take()
        };
        self.bus.publish(Event::CloseWarningChanged { warning: None });

        let Some(prompt) = prompt else {
            return Ok(());
        };

        match action {
            CloseWarningAction::Cancel => Ok(()),
            CloseWarningAction::CloseCurrentTab => {
                let active_tab = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.window(prompt.window_id).and_then(|w| w.active_tab)
                };
                if let Some(tab_id) = active_tab {
                    self.invoke_in(
                        prompt.window_id,
                        Command::TabClose {
                            tab_id: Some(tab_id),
                            force: false,
                        },
                    )?;
                }
                Ok(())
            }
            CloseWarningAction::Confirm => {
                if !ask_again {
                    let updated_settings = {
                        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                        if prompt.uses_quit_shortcut_pref() {
                            state.model.settings.warn_on_quit_shortcut = false;
                        } else {
                            state.model.settings.warn_on_close_tabs = false;
                        }
                        state.model.settings.clone()
                    };
                    self.bus.publish(Event::BrowserSettingsChanged {
                        settings: updated_settings,
                    });
                }
                if prompt.is_quit {
                    self.begin_quit_preflight()
                } else {
                    self.begin_window_close_preflight(prompt.window_id)
                }
            }
        }
    }

    fn begin_window_close_preflight(&self, window_id: WindowId) -> CommandResult {
        let live_tabs = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(window) = state.model.window(window_id) else {
                return Ok(());
            };
            let is_last_window = state.model.windows.len() <= 1;
            let is_last_synced =
                window.kind.is_synced() && state.model.windows.iter().filter(|w| w.kind.is_synced()).count() <= 1;
            let tabs: Vec<TabId> = state
                .model
                .tabs
                .iter()
                .filter(|tab| {
                    if tab.kind == TabKind::Background && !state.model.is_background_tab_pinned(tab.id) {
                        return false;
                    }
                    let is_pinned_shared_bg = tab.kind == TabKind::Background
                        && state.model.is_background_tab_pinned(tab.id)
                        && !state.model.private_tabs.contains(&tab.id)
                        && !state.model.tab_windows.contains_key(&tab.id);
                    if is_pinned_shared_bg && !is_last_window {
                        return false;
                    }
                    tab.view_id.is_some()
                        && (state.model.tab_windows.get(&tab.id).copied() == Some(window_id)
                            || (is_last_synced
                                && !state.model.tab_windows.contains_key(&tab.id)
                                && state.model.is_tab_visible_in_window(tab, window_id)))
                })
                .map(|tab| tab.id)
                .collect();
            if self.current_tab_source().is_some() && !tabs.is_empty() {
                state.pending_close_preflight = Some(PendingClosePreflight::Window {
                    window_id,
                    remaining_tabs: tabs.clone(),
                    active_request: None,
                });
            }
            tabs
        };

        if self.current_tab_source().is_none() || live_tabs.is_empty() {
            return self.complete_window_close(window_id);
        }
        self.bus.publish(Event::WindowClosePreflightRequested {
            window_id,
            tab_ids: live_tabs,
        });
        self.advance_close_preflight()
    }

    fn begin_quit_preflight(&self) -> CommandResult {
        let live_tabs = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let tabs: Vec<TabId> = state
                .model
                .tabs
                .iter()
                .filter(|tab| {
                    if tab.kind == TabKind::Background && !state.model.is_background_tab_pinned(tab.id) {
                        return false;
                    }
                    tab.view_id.is_some()
                })
                .map(|tab| tab.id)
                .collect();
            if self.current_tab_source().is_some() && !tabs.is_empty() {
                state.pending_close_preflight = Some(PendingClosePreflight::Quit {
                    remaining_tabs: tabs.clone(),
                    active_request: None,
                });
            }
            tabs
        };

        if self.current_tab_source().is_none() || live_tabs.is_empty() {
            return self.complete_app_quit();
        }
        self.bus.publish(Event::QuitPreflightRequested { tab_ids: live_tabs });
        self.advance_close_preflight()
    }

    fn advance_close_preflight(&self) -> CommandResult {
        let Some(source) = self.current_tab_source() else {
            let pending = {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                state.pending_close_preflight.take()
            };
            return match pending {
                Some(PendingClosePreflight::Window { window_id, .. }) => self.complete_window_close(window_id),
                Some(PendingClosePreflight::Quit { .. }) => self.complete_app_quit(),
                None => Ok(()),
            };
        };

        loop {
            let next_step = {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                let state = &mut *state;
                let Some(pending) = state.pending_close_preflight.as_mut() else {
                    return Ok(());
                };
                match pending {
                    PendingClosePreflight::Window {
                        window_id,
                        remaining_tabs,
                        active_request,
                    } => {
                        if let Some(tab_id) = remaining_tabs.first().copied() {
                            remaining_tabs.remove(0);
                            state.next_close_preflight_id += 1;
                            let req_id = state.next_close_preflight_id;
                            *active_request = Some((tab_id, req_id));
                            Ok((tab_id, req_id))
                        } else {
                            let wid = *window_id;
                            state.pending_close_preflight = None;
                            Err(Some(wid))
                        }
                    }
                    PendingClosePreflight::Quit {
                        remaining_tabs,
                        active_request,
                    } => {
                        if let Some(tab_id) = remaining_tabs.first().copied() {
                            remaining_tabs.remove(0);
                            state.next_close_preflight_id += 1;
                            let req_id = state.next_close_preflight_id;
                            *active_request = Some((tab_id, req_id));
                            Ok((tab_id, req_id))
                        } else {
                            state.pending_close_preflight = None;
                            Err(None)
                        }
                    }
                }
            };

            match next_step {
                Ok((tab_id, req_id)) => {
                    if source.request_close_preflight(tab_id, req_id) {
                        return Ok(());
                    }
                    // No live view for this tab — continue with the next one immediately.
                }
                Err(Some(window_id)) => return self.complete_window_close(window_id),
                Err(None) => return self.complete_app_quit(),
            }
        }
    }

    /// Called by the Hub adapter when Hub replies with `ViewClosePreflightFinished`.
    pub fn feed_close_preflight_finished(&self, request_id: u64, may_close: bool) {
        let matches_active = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let matched = match state.pending_close_preflight.as_mut() {
                Some(
                    PendingClosePreflight::Window { active_request, .. }
                    | PendingClosePreflight::Quit { active_request, .. },
                ) if active_request.is_some_and(|(_, id)| id == request_id) => {
                    *active_request = None;
                    true
                }
                _ => false,
            };
            if matched && !may_close {
                state.pending_close_preflight = None;
            }
            matched
        };

        if matches_active && may_close {
            let _ = self.advance_close_preflight();
        }
    }

    /// Brings the tab that just raised a `beforeunload` dialog (and its window) to the front so the user can answer it.
    pub fn focus_tab_for_beforeunload(&self, tab_id: TabId) {
        let (window_id, space_id) = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let wid = state.model.window_for_tab(tab_id);
            let sid = state.model.tab(tab_id).and_then(|t| t.space_id);
            (wid, sid)
        };
        if let Some(wid) = window_id {
            let _ = self.handle_window_focus(wid);
            if let Some(sid) = space_id {
                let _ = self.invoke_in(wid, Command::SpaceSwitch { space_id: sid });
            }
            let _ = self.invoke_in(wid, Command::TabActivate { tab_id });
            self.bus.publish(Event::ViewRequested {
                window: Some(wid),
                request: ViewRequest::FocusWindow,
            });
        }
    }

    fn refresh_live_session_histories(&self, tab_ids: &[TabId]) {
        let Some(source) = self.current_tab_source() else {
            return;
        };
        for &tab_id in tab_ids {
            let is_private = {
                let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                state.model.private_tabs.contains(&tab_id)
            };
            if is_private {
                continue;
            }
            if let Some(hex) = source.session_history_snapshot_hex(tab_id) {
                self.feed_tab_session_history(tab_id, hex);
            }
        }
    }

    /// Finalizes closing `window_id` after warnings and `beforeunload` preflight have succeeded.
    pub fn complete_window_close(&self, window_id: WindowId) -> CommandResult {
        // Snapshot back/forward history of normal tabs being closed BEFORE destroying their Hub views.
        let tabs_to_snapshot: Vec<TabId> = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state
                .model
                .tabs
                .iter()
                .filter(|tab| {
                    tab.view_id.is_some()
                        && !state.model.private_tabs.contains(&tab.id)
                        && !(tab.kind == TabKind::Background && !state.model.is_background_tab_pinned(tab.id))
                        && state.model.tab_windows.get(&tab.id).copied() == Some(window_id)
                })
                .map(|t| t.id)
                .collect()
        };
        self.refresh_live_session_histories(&tabs_to_snapshot);

        let (tabs_to_destroy, was_last_private, closed_windows_changed, bg_event, remaining_empty, windows_event) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(window) = state.model.window(window_id).cloned() else {
                return Ok(());
            };
            let is_last_window = state.model.windows.len() <= 1;
            let is_last_synced =
                window.kind.is_synced() && state.model.windows.iter().filter(|w| w.kind.is_synced()).count() <= 1;
            let was_last_private =
                window.is_private && state.model.windows.iter().filter(|w| w.is_private).count() <= 1;

            // Record closed normal window for Recently Closed Windows (not private, not blank, not when quitting last).
            let mut closed_windows_changed = None;
            if !is_last_window && state.model.settings.max_windows_undo > 0 {
                let next_id = state.model.closed_windows.iter().map(|e| e.id).max().unwrap_or(0) + 1;
                if let Some(entry) = crate::session_store::snapshot_closed_window(
                    &state.model,
                    window_id,
                    crate::history::current_unix_secs(),
                    next_id,
                ) {
                    let cap = state.model.settings.max_windows_undo;
                    state.model.closed_windows.insert(0, entry);
                    state.model.closed_windows.truncate(cap);
                    state.closed_kind_stack.push(ClosedItemKind::Window);
                    closed_windows_changed = Some(state.model.closed_windows.clone());
                }
            }

            let destroy_ids: Vec<TabId> = state
                .model
                .tabs
                .iter()
                .filter(|tab| {
                    let is_pinned_shared_bg = tab.kind == TabKind::Background
                        && state.model.is_background_tab_pinned(tab.id)
                        && !state.model.private_tabs.contains(&tab.id)
                        && !state.model.tab_windows.contains_key(&tab.id);
                    if is_pinned_shared_bg {
                        return false;
                    }
                    state.model.tab_windows.get(&tab.id).copied() == Some(window_id)
                        || (is_last_synced
                            && !state.model.tab_windows.contains_key(&tab.id)
                            && state.model.is_tab_visible_in_window(tab, window_id))
                })
                .map(|tab| tab.id)
                .collect();
            let destroy_live: Vec<TabId> = destroy_ids
                .iter()
                .copied()
                .filter(|id| state.model.tab(*id).is_some_and(|t| t.view_id.is_some()))
                .collect();

            let mut bg_changed = false;
            for &tid in &destroy_ids {
                state.model.tabs.retain(|t| t.id != tid);
                if state.model.background_tabs.remove(&tid).is_some() | state.model.pinned_background_tabs.remove(&tid)
                {
                    bg_changed = true;
                }
                state.model.tab_windows.remove(&tid);
                state.model.private_tabs.remove(&tid);
                state.model.unloaded_tabs.remove(&tid);
                state.model.discarded_tabs.remove(&tid);
                state.model.tab_session_history.remove(&tid);
                state.model.driving_tabs.remove(&tid);
                state.model.tab_captcha_findings.remove(&tid);
                state.model.tab_zoom.remove(&tid);
                state.model.page_dialogs.remove(&tid);
                state.model.password_prompts.remove(&tid);
                state.model.passkey_prompts.remove(&tid);
                state.model.http_auth_prompts.remove(&tid);
                state.model.autofill_prompts.remove(&tid);
                state.model.tab_sharing.remove(&tid);
                state.model.tab_microphone_in_use.remove(&tid);
                state.model.permission_prompts.retain(|p| p.tab_id != Some(tid));
                state.model.media_sessions.retain(|s| s.tab_id != tid);
                state
                    .model
                    .glances
                    .retain(|g| g.tab_id != tid && g.parent_tab_id != Some(tid));
                if state
                    .model
                    .glance
                    .as_ref()
                    .is_some_and(|g| g.tab_id == tid || g.parent_tab_id == Some(tid))
                {
                    state.model.glance = None;
                }
                state.model.essentials.retain(|e| e.tab_id != tid);
                state.model.pinned_tabs.retain(|p| p.tab_id != tid);
                state.model.pinned_urls.remove(&tid);
                for tab_ids in state.model.conversation_tabs.values_mut() {
                    tab_ids.retain(|id| *id != tid);
                }
                state.model.conversation_tabs.retain(|_, tab_ids| !tab_ids.is_empty());
                for folder in &mut state.model.folders {
                    folder.tab_ids.retain(|id| *id != tid);
                }
            }
            let removed_split_groups: Vec<crate::model::SplitGroupId> = state
                .model
                .split_groups
                .iter()
                .filter(|g| g.tab_ids.iter().any(|id| destroy_ids.contains(id)))
                .map(|g| g.id)
                .collect();
            if !removed_split_groups.is_empty() {
                state
                    .model
                    .split_groups
                    .retain(|g| !removed_split_groups.contains(&g.id));
                for tab in &mut state.model.tabs {
                    if tab
                        .split_group_id
                        .is_some_and(|gid| removed_split_groups.contains(&gid))
                    {
                        tab.split_group_id = None;
                    }
                }
            }

            // Remove isolated local spaces owned by this window.
            let owned_spaces: Vec<SpaceId> = state
                .model
                .space_owners
                .iter()
                .filter(|(_, owner)| **owner == window_id)
                .map(|(sid, _)| *sid)
                .collect();
            for sid in owned_spaces {
                state.model.space_owners.remove(&sid);
                state.model.spaces.retain(|s| s.id != sid);
            }
            state
                .model
                .window_space_last_active
                .retain(|(wid, _), _| *wid != window_id);

            state.model.windows.retain(|w| w.id != window_id);
            let next_focus = if state.model.focused_window == Some(window_id) {
                state.model.windows.first().map(|w| w.id)
            } else {
                state.model.focused_window()
            };
            state.model.focused_window = next_focus;
            if let Some(next_win) = next_focus.and_then(|id| state.model.window(id).cloned()) {
                state.model.active_space = next_win.active_space;
                state.model.active_tab = next_win.active_tab;
            } else {
                state.model.active_tab = None;
            }
            if state
                .model
                .close_warning
                .as_ref()
                .is_some_and(|w| w.window_id == window_id)
            {
                state.model.close_warning = None;
            }

            let bg_event = bg_changed.then(|| Event::BackgroundTabsChanged {
                owners: state.model.background_tabs.clone(),
                pinned: state.model.pinned_background_tabs.clone(),
            });

            (
                destroy_live,
                was_last_private,
                closed_windows_changed,
                bg_event,
                state.model.windows.is_empty(),
                state.model.windows_changed_event(),
            )
        };

        self.on_window_closed_for_fullscreen(window_id);
        if let Some(source) = self.current_tab_source() {
            for tab_id in tabs_to_destroy {
                let _ = source.close_tab_immediately(tab_id);
            }
            if was_last_private {
                source.reset_private_browsing_session();
            }
        }
        if was_last_private {
            self.clear_private_translation_state();
            self.bus.publish(Event::ResetPrivateBrowsingSessionRequested);
        }
        if let Some(closed_windows) = closed_windows_changed {
            self.bus.publish(Event::ClosedWindowsChanged { closed_windows });
        }
        if let Some(bg_event) = bg_event {
            self.bus.publish(bg_event);
        }
        self.bus.publish(Event::WindowClosed { window_id });
        self.bus.publish(windows_event);
        self.bus.publish(Event::ModelReplaced);

        if remaining_empty {
            return self.complete_app_quit();
        }
        Ok(())
    }

    /// Finalizes quitting the application after warnings and `beforeunload` preflight have succeeded.
    pub fn complete_app_quit(&self) -> CommandResult {
        let (normal_live_tabs, had_private, unpinned_bg_live_tabs, bg_event, windows_event) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let had_private = state.model.windows.iter().any(|w| w.is_private) || !state.model.private_tabs.is_empty();
            let unpinned_bg_ids: Vec<TabId> = state
                .model
                .tabs
                .iter()
                .filter(|t| t.kind == TabKind::Background && !state.model.is_background_tab_pinned(t.id))
                .map(|t| t.id)
                .collect();
            let unpinned_bg_live: Vec<TabId> = unpinned_bg_ids
                .iter()
                .copied()
                .filter(|id| state.model.tab(*id).is_some_and(|t| t.view_id.is_some()))
                .collect();
            for &tid in &unpinned_bg_ids {
                state.model.tabs.retain(|t| t.id != tid);
                state.model.background_tabs.remove(&tid);
                state.model.pinned_background_tabs.remove(&tid);
                state.model.tab_windows.remove(&tid);
                state.model.private_tabs.remove(&tid);
                state.model.unloaded_tabs.remove(&tid);
                state.model.discarded_tabs.remove(&tid);
                state.model.tab_session_history.remove(&tid);
                state.model.driving_tabs.remove(&tid);
                state.model.tab_captcha_findings.remove(&tid);
            }
            let bg_event = (!unpinned_bg_ids.is_empty()).then(|| Event::BackgroundTabsChanged {
                owners: state.model.background_tabs.clone(),
                pinned: state.model.pinned_background_tabs.clone(),
            });
            let windows_event = (!unpinned_bg_ids.is_empty()).then(|| state.model.windows_changed_event());

            let tabs: Vec<TabId> = state
                .model
                .tabs
                .iter()
                .filter(|t| t.view_id.is_some() && !state.model.private_tabs.contains(&t.id))
                .map(|t| t.id)
                .collect();
            (tabs, had_private, unpinned_bg_live, bg_event, windows_event)
        };
        if let Some(source) = self.current_tab_source() {
            for tab_id in unpinned_bg_live_tabs {
                let _ = source.close_tab_immediately(tab_id);
            }
        }
        if let Some(bg_event) = bg_event {
            self.bus.publish(bg_event);
        }
        if let Some(windows_event) = windows_event {
            self.bus.publish(windows_event);
        }
        self.refresh_live_session_histories(&normal_live_tabs);
        if had_private {
            self.clear_private_translation_state();
            if let Some(source) = self.current_tab_source() {
                source.reset_private_browsing_session();
            }
            self.bus.publish(Event::ResetPrivateBrowsingSessionRequested);
        }
        self.bus.publish(Event::QuitRequested);
        Ok(())
    }

    /// Reopens a recently closed normal window (`index` defaults to `0`, the most recently closed).
    pub(super) fn handle_window_reopen_closed(
        &self,
        index: Option<usize>,
        tab_source: Option<&Arc<dyn TabSource>>,
    ) -> CommandResult {
        let (window, active_tab, restored_histories, closed_windows_snapshot, windows_event) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let idx = index.unwrap_or(0);
            if idx >= state.model.closed_windows.len() {
                return Ok(());
            }
            let entry = state.model.closed_windows.remove(idx);
            let new_wid = WindowId(state.model.windows.iter().map(|w| w.id.0).max().unwrap_or(0) + 1);
            let next_tab = state.next_tab_id.max(RESTORED_TAB_IDS);
            let next_split = state.next_split_id;
            let (window, active_tab, next_tab, next_split) =
                crate::session_store::restore_closed_window(&mut state.model, &entry, new_wid, next_tab, next_split);
            state.next_tab_id = next_tab;
            state.next_split_id = next_split;
            state.model.focused_window = Some(window.id);
            state.model.active_space = window.active_space;
            state.model.active_tab = active_tab;
            let histories: Vec<(TabId, crate::model::SessionHistoryBlob)> = state
                .model
                .tabs
                .iter()
                .filter(|t| state.model.tab_windows.get(&t.id).copied() == Some(window.id))
                .filter_map(|t| {
                    state
                        .model
                        .tab_session_history
                        .get(&t.id)
                        .cloned()
                        .map(|blob| (t.id, blob))
                })
                .collect();
            (
                window,
                active_tab,
                histories,
                state.model.closed_windows.clone(),
                state.model.windows_changed_event(),
            )
        };

        if let Some(source) = tab_source {
            for (tab_id, blob) in restored_histories {
                source.set_restored_session_history(tab_id, blob);
            }
        }
        self.bus.publish(Event::ClosedWindowsChanged {
            closed_windows: closed_windows_snapshot,
        });
        self.bus.publish(Event::WindowOpened { window: window.clone() });
        self.bus.publish(windows_event);
        self.bus.publish(Event::ModelReplaced);

        if let (Some(source), Some(tab_id)) = (tab_source, active_tab) {
            source.activate_tab(tab_id)?;
        }
        Ok(())
    }

    /// Reopens every recently closed normal window in order.
    pub(super) fn handle_window_reopen_all_closed(&self, tab_source: Option<&Arc<dyn TabSource>>) -> CommandResult {
        loop {
            let has_more = !self
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .model
                .closed_windows
                .is_empty();
            if !has_more {
                break;
            }
            self.handle_window_reopen_closed(Some(0), tab_source)?;
        }
        Ok(())
    }

    /// Opens a link URL from a page context menu in a new browser window (blank by default, matching Zen) or private window.
    pub(super) fn handle_page_open_link_in_window(
        &self,
        url: String,
        is_private: bool,
        tab_source: Option<&Arc<dyn TabSource>>,
    ) -> CommandResult {
        let kind = if is_private {
            WindowKind::Private
        } else {
            WindowKind::Normal
        };
        let _ = self.open_window(kind, Some(url), tab_source)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::Event;
    use crate::menus::build_app_menu;
    use crate::tab_actions::TabAction;
    use crate::tab_source::TabUpdate;
    use crate::windows::CloseWarningKind;
    use std::sync::Mutex;

    #[test]
    fn multi_window_independent_spaces_tabs_and_zen_window_sync() {
        let core = StubBackend::new();
        let win1 = WindowId(1);
        assert_eq!(core.model().windows.len(), 1);

        // Open a second synced normal window.
        core.invoke(Command::Tabs(TabAction::WindowNew)).unwrap();
        let win2 = core.model().windows[1].id;
        assert_ne!(win1, win2);

        // Switch Window 2 to Space 2 while Window 1 stays in Space 1.
        core.invoke_in(win1, Command::SpaceSwitch { space_id: SpaceId(1) })
            .unwrap();
        core.invoke_in(win2, Command::SpaceSwitch { space_id: SpaceId(2) })
            .unwrap();
        assert_eq!(core.model_for_window(win1).active_space, Some(SpaceId(1)));
        assert_eq!(core.model_for_window(win2).active_space, Some(SpaceId(2)));

        // Open a normal tab in Window 2: visible in Window 2, hidden from Window 1.
        core.invoke_in(
            win2,
            Command::TabNew {
                url: Some("https://win2.example.org/".to_string()),
                after: None,
                activate: true,
            },
        )
        .unwrap();
        let win2_tab = core.model_for_window(win2).active_tab.unwrap();
        assert!(core.model_for_window(win2).tab(win2_tab).is_some());
        assert!(core.model_for_window(win1).tab(win2_tab).is_none());

        // Pinning `win2_tab` promotes it to a ZenWindowSync shared pinned tab visible in BOTH windows.
        core.invoke_in(win2, Command::TabPin { tab_id: Some(win2_tab) })
            .unwrap();
        assert!(core.model_for_window(win1).tab(win2_tab).is_some());
        assert!(core.model_for_window(win2).tab(win2_tab).is_some());

        // Unpinning it from Window 1 assigns ownership strictly to Window 1.
        core.invoke_in(win1, Command::TabUnpin { tab_id: Some(win2_tab) })
            .unwrap();
        assert!(core.model_for_window(win1).tab(win2_tab).is_some());
        assert!(core.model_for_window(win2).tab(win2_tab).is_none());
    }

    #[test]
    fn popup_window_holds_its_page_and_sends_other_tabs_home() {
        let core = StubBackend::new();
        let page = |id: u64, url: &str| Tab {
            id: TabId(id),
            view_id: Some(id),
            space_id: None,
            folder_id: None,
            split_group_id: None,
            kind: TabKind::Normal,
            title: url.to_string(),
            custom_title: None,
            url: url.to_string(),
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
        };
        let placement = crate::windows::PopupPlacement {
            width: Some(420),
            height: Some(300),
            x: Some(100),
            y: None,
        };
        let popup = core.open_popup_window(Some(WindowId(1)), false, placement);
        let window = core.model().window(popup).cloned().unwrap();
        assert_eq!(window.kind, WindowKind::Popup);
        assert_eq!(window.popup.map(|p| p.placement), Some(placement));

        // The page the site opened is the popup's one tab.
        core.feed_tab_opened_in_window(popup, page(701, "https://login.example.org/"), None, true);
        assert_eq!(core.model().window_for_tab(TabId(701)), Some(popup));
        assert_eq!(core.model_for_window(popup).active_tab, Some(TabId(701)));

        // Another tab opened from it (a link, Ctrl+T) goes to the browser window it came from, which takes focus.
        core.feed_tab_opened_in_window(popup, page(702, "https://other.example.org/"), None, true);
        assert_eq!(core.model().window_for_tab(TabId(702)), Some(WindowId(1)));
        assert_eq!(core.model_for_window(popup).active_tab, Some(TabId(701)));
        assert_eq!(core.model().focused_window, Some(WindowId(1)));

        // It is not kept in the session, and closing its tab closes it.
        let session = core.session_file();
        assert!(session.windows.iter().all(|w| w.kind != "popup"));
        core.invoke_in(
            popup,
            Command::TabClose {
                tab_id: Some(TabId(701)),
                force: true,
            },
        )
        .unwrap();
        assert!(core.model().window(popup).is_none());
    }

    #[test]
    fn private_window_isolation_and_reset_on_last_private_close() {
        let core = StubBackend::new();
        let sub = core.subscribe();

        // Open two private windows.
        core.invoke(Command::Tabs(TabAction::WindowNewPrivate)).unwrap();
        let priv1 = core.model().windows.last().unwrap().id;
        assert!(core.model_for_window(priv1).is_private_window());
        assert_eq!(core.model_for_window(priv1).spaces.len(), 1);
        assert_eq!(core.model_for_window(priv1).spaces[0].name, "Incognito");
        assert!(core.model_for_window(priv1).essential_tabs().is_empty());

        let priv_tab = core.model_for_window(priv1).active_tab.unwrap();
        assert!(core.model().private_tabs.contains(&priv_tab));

        // Pinning or adding to essentials is disabled in private windows.
        core.invoke_in(priv1, Command::TabPin { tab_id: Some(priv_tab) })
            .unwrap();
        assert_eq!(core.model().tab(priv_tab).unwrap().kind, TabKind::Normal);

        // Private visits never enter history; private tabs never enter session.json.
        let history_before = core.model().history.len();
        core.feed_visit(priv_tab, "https://secret.example.org/bank", Some("Bank"), false);
        assert_eq!(core.model().history.len(), history_before);
        core.feed_tab_updated(
            priv_tab,
            TabUpdate {
                url: Some("https://secret.example.org/bank".to_string()),
                title: Some("Bank".to_string()),
                ..Default::default()
            },
        );
        let session = core.session_file();
        assert!(
            session
                .windows
                .iter()
                .all(|w| { w.tabs.iter().all(|t| !t.url.contains("secret.example.org")) })
        );

        // Open second private window, close first: must NOT reset private browsing session yet.
        core.invoke(Command::Tabs(TabAction::WindowNewPrivate)).unwrap();
        let priv2 = core.model().windows.last().unwrap().id;
        while sub.try_recv().is_ok() {}

        core.invoke_in(priv1, Command::Tabs(TabAction::WindowClose)).unwrap();
        let mut saw_reset_after_first = false;
        while let Ok(ev) = sub.try_recv() {
            if matches!(ev, Event::ResetPrivateBrowsingSessionRequested) {
                saw_reset_after_first = true;
            }
        }
        assert!(!saw_reset_after_first);
        assert!(core.model().closed_windows.is_empty());

        // Closing the last private window MUST emit ResetPrivateBrowsingSessionRequested and skip closed_windows.
        core.invoke_in(priv2, Command::Tabs(TabAction::WindowClose)).unwrap();
        let mut saw_reset_after_last = false;
        while let Ok(ev) = sub.try_recv() {
            if matches!(ev, Event::ResetPrivateBrowsingSessionRequested) {
                saw_reset_after_last = true;
            }
        }
        assert!(saw_reset_after_last);
        assert!(core.model().closed_windows.is_empty());
    }

    #[test]
    fn close_window_with_last_tab_and_blank_window_rules() {
        let core = StubBackend::new_for_external_tabs();
        assert!(!core.model().settings.close_window_with_last_tab);
        let win1 = WindowId(1);
        core.invoke_in(
            win1,
            Command::TabNew {
                url: Some("https://win1.example.org/".to_string()),
                after: None,
                activate: true,
            },
        )
        .unwrap();

        // Blank window closes immediately when its last tab closes.
        core.invoke(Command::Tabs(TabAction::WindowNewBlank)).unwrap();
        let blank_win = core.model().windows.last().unwrap().id;
        let blank_tab = core.model_for_window(blank_win).active_tab.unwrap();
        core.invoke_in(
            blank_win,
            Command::TabClose {
                tab_id: Some(blank_tab),
                force: false,
            },
        )
        .unwrap();
        assert!(core.model().window(blank_win).is_none());

        // Normal window with default `close_window_with_last_tab = false` stays open on last tab close,
        // then closes on a second `tab.close` when the active space is empty (`zen.tabs.close-window-with-empty`).
        core.invoke(Command::Tabs(TabAction::WindowNew)).unwrap();
        let norm_win = core.model().windows.last().unwrap().id;
        let solo_tab = core.model_for_window(norm_win).active_tab.unwrap();
        core.invoke_in(
            norm_win,
            Command::TabClose {
                tab_id: Some(solo_tab),
                force: false,
            },
        )
        .unwrap();
        assert!(core.model().window(norm_win).is_some());
        assert_eq!(core.model_for_window(norm_win).active_tab, None);

        // Next Ctrl+W (`tab.close` with no active tab) closes the empty window.
        core.invoke_in(
            norm_win,
            Command::TabClose {
                tab_id: None,
                force: false,
            },
        )
        .unwrap();
        assert!(core.model().window(norm_win).is_none());

        // With `tabs.close_window_with_last_tab = true`, closing the last tab closes a normal window at once.
        core.invoke(Command::SettingsSet {
            key: "tabs.close_window_with_last_tab".to_string(),
            value: "true".to_string(),
        })
        .unwrap();
        core.invoke(Command::Tabs(TabAction::WindowNew)).unwrap();
        let norm_win2 = core.model().windows.last().unwrap().id;
        let last_tab = core.model_for_window(norm_win2).active_tab.unwrap();
        core.invoke_in(
            norm_win2,
            Command::TabClose {
                tab_id: Some(last_tab),
                force: false,
            },
        )
        .unwrap();
        assert!(core.model().window(norm_win2).is_none());
    }

    #[test]
    fn close_warnings_beforeunload_preflight_and_quit_shortcut() {
        #[derive(Default)]
        struct PreflightSource {
            preflight_requests: Mutex<Vec<(TabId, u64)>>,
            closed_immediately: Mutex<Vec<TabId>>,
            reset_private_count: Mutex<usize>,
        }
        impl TabSource for PreflightSource {
            fn new_tab(&self, _url: Option<&str>, _after: Option<TabId>, _activate: bool) -> CommandResult {
                Ok(())
            }
            fn close_tab(&self, _tab_id: TabId, _force: bool) -> CommandResult {
                Ok(())
            }
            fn activate_tab(&self, _tab_id: TabId) -> CommandResult {
                Ok(())
            }
            fn navigate_back(&self, _tab_id: TabId) -> CommandResult {
                Ok(())
            }
            fn navigate_forward(&self, _tab_id: TabId) -> CommandResult {
                Ok(())
            }
            fn reload(&self, _tab_id: TabId, _bypass_cache: bool) -> CommandResult {
                Ok(())
            }
            fn stop_loading(&self, _tab_id: TabId) -> CommandResult {
                Ok(())
            }
            fn load_url(&self, _tab_id: TabId, _input: &str) -> CommandResult {
                Ok(())
            }
            fn new_tab_in_window(
                &self,
                _window_id: WindowId,
                _url: Option<&str>,
                _after: Option<TabId>,
                _activate: bool,
                _is_private: bool,
            ) -> CommandResult {
                Ok(())
            }
            fn close_tab_immediately(&self, tab_id: TabId) -> CommandResult {
                self.closed_immediately.lock().unwrap().push(tab_id);
                Ok(())
            }
            fn request_close_preflight(&self, tab_id: TabId, request_id: u64) -> bool {
                self.preflight_requests.lock().unwrap().push((tab_id, request_id));
                true
            }
            fn reset_private_browsing_session(&self) {
                *self.reset_private_count.lock().unwrap() += 1;
            }
        }

        let core = StubBackend::new();
        let source = Arc::new(PreflightSource::default());
        core.attach_tab_source(Arc::clone(&source) as Arc<dyn TabSource>);

        // Enable `warn_on_close_tabs`, open a second window with 2 live tabs (view_id = Some).
        core.invoke(Command::SettingsSet {
            key: "tabs.warn_on_close".to_string(),
            value: "true".to_string(),
        })
        .unwrap();
        let win2 = core.open_window(WindowKind::Normal, None, None).unwrap();
        core.feed_tab_opened_in_window(
            win2,
            Tab {
                id: TabId(501),
                view_id: Some(501),
                space_id: Some(SpaceId(1)),
                folder_id: None,
                split_group_id: None,
                kind: TabKind::Normal,
                title: "Unsaved Form".to_string(),
                custom_title: None,
                url: "https://form.example.org/".to_string(),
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
            },
            None,
            true,
        );
        core.feed_tab_opened_in_window(
            win2,
            Tab {
                id: TabId(502),
                view_id: Some(502),
                space_id: Some(SpaceId(1)),
                folder_id: None,
                split_group_id: None,
                kind: TabKind::Normal,
                title: "Second Tab".to_string(),
                custom_title: None,
                url: "https://second.example.org/".to_string(),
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
            },
            None,
            true,
        );

        // Requesting close shows the multi-tab warning BEFORE firing beforeunload preflight!
        core.invoke_in(win2, Command::Tabs(TabAction::WindowClose)).unwrap();
        let warning = core.model().close_warning.clone().expect("close warning expected");
        assert!(matches!(warning.kind, CloseWarningKind::CloseWindowTabs { .. }));
        assert!(source.preflight_requests.lock().unwrap().is_empty());

        // Confirming with `ask_again: false` turns off the pref and starts beforeunload preflight.
        core.invoke_in(
            win2,
            Command::CloseWarningAnswer {
                action: CloseWarningAction::Confirm,
                ask_again: false,
            },
        )
        .unwrap();
        assert!(!core.model().settings.warn_on_close_tabs);
        let req1 = source.preflight_requests.lock().unwrap().pop().expect("preflight 1");

        // User chooses "Stay on page" -> cancels close and window stays open!
        core.feed_close_preflight_finished(req1.1, false);
        assert!(core.model().window(win2).is_some());

        // Second close skips warning (pref disabled) and runs preflight straight away; approving both closes win2.
        core.invoke_in(win2, Command::Tabs(TabAction::WindowClose)).unwrap();
        assert!(core.model().close_warning.is_none());
        let first_req = source
            .preflight_requests
            .lock()
            .unwrap()
            .pop()
            .expect("first preflight");
        core.feed_close_preflight_finished(first_req.1, true);
        let second_req = source
            .preflight_requests
            .lock()
            .unwrap()
            .pop()
            .expect("second preflight");
        core.feed_close_preflight_finished(second_req.1, true);
        assert!(core.model().window(win2).is_none());
        assert_eq!(source.closed_immediately.lock().unwrap().len(), 2);

        // Ctrl+Q (`AppQuitShortcut`) shows 3-button `QuitShortcutOrCloseTab` on Window 1.
        core.invoke(Command::AppQuitShortcut).unwrap();
        let quit_warn = core.model().close_warning.clone().expect("quit warning expected");
        assert_eq!(quit_warn.kind, CloseWarningKind::QuitShortcutOrCloseTab);
        core.invoke(Command::CloseWarningAnswer {
            action: CloseWarningAction::Cancel,
            ask_again: true,
        })
        .unwrap();
        assert!(core.model().close_warning.is_none());
    }

    #[test]
    fn recently_closed_windows_cap_menu_and_reopen_interleaving() {
        let core = StubBackend::new();
        assert_eq!(core.model().settings.max_windows_undo, 2);

        // Open and close 3 normal windows with real URLs: cap keeps the newest 2.
        for idx in 1..=3 {
            let wid = core
                .open_window(WindowKind::Normal, Some(format!("https://win{idx}.example.org/")), None)
                .unwrap();
            let tid = core.model_for_window(wid).active_tab.unwrap();
            core.feed_tab_updated(
                tid,
                TabUpdate {
                    title: Some(format!("Window {idx} Page")),
                    ..Default::default()
                },
            );
            core.invoke_in(wid, Command::Tabs(TabAction::WindowClose)).unwrap();
        }
        assert_eq!(core.model().closed_windows.len(), 2);
        assert_eq!(core.model().closed_windows[0].title, "Window 3 Page");
        assert_eq!(core.model().closed_windows[1].title, "Window 2 Page");

        // Verify History -> Recently Closed Windows menu lists both windows + Reopen All Windows.
        let app_menu = build_app_menu(&core.model(), None);
        let history = app_menu.iter().find(|i| i.id.as_str() == "zendia.app.history").unwrap();
        let closed_win_sub = history
            .children
            .iter()
            .find(|i| i.id.as_str() == "zendia.app.history.recently_closed_windows")
            .unwrap();
        assert!(closed_win_sub.enabled);
        assert!(
            closed_win_sub
                .children
                .iter()
                .any(|c| c.label.contains("Window 3 Page"))
        );
        assert!(
            closed_win_sub
                .children
                .iter()
                .any(|c| c.label.contains("Window 2 Page"))
        );
        assert!(
            closed_win_sub
                .children
                .iter()
                .any(|c| c.command == "window.reopen_all_closed")
        );

        // Ctrl+Shift+T (`TabReopenClosed`) restores the most recently closed window ("Window 3 Page").
        let windows_before = core.model().windows.len();
        core.invoke(Command::Tabs(TabAction::TabReopenClosed)).unwrap();
        assert_eq!(core.model().windows.len(), windows_before + 1);
        assert_eq!(core.model().closed_windows.len(), 1);
        let reopened_win = core.model().windows.last().unwrap().id;
        let reopened_tab = core.model_for_window(reopened_win).active_tab().unwrap().clone();
        assert_eq!(reopened_tab.url, "https://win3.example.org/");
    }

    #[test]
    fn ctrl_shift_p_opens_private_window_and_does_not_clash_with_vim() {
        let standard = zendia_keymap::KeyTable::standard();
        let seq = zendia_keymap::KeySequence::parse("<C-S-p>").expect("valid stroke");
        let stroke = seq.strokes()[0];
        let mut resolver = zendia_keymap::KeyResolver::new();
        let res = resolver.resolve(&standard, stroke);
        assert!(matches!(
            res,
            zendia_keymap::Resolution::Matched(inv) if inv.command == "window.new_private"
        ));

        // Verify vim.toml never binds <C-S-p> as a prefix or chord in any mode.
        let profile = crate::input_state::vim_profile();
        for binding in &profile.bindings {
            if let Some(first) = binding.keys.strokes().first() {
                assert_ne!(
                    *first, stroke,
                    "vim.toml binding `{}` clashes with Ctrl+Shift+P (window.new_private)",
                    binding.invocation.command
                );
            }
        }
    }
}
