/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Core handlers and state feeds for Background Tabs (strictly isolated from the main sidebar tab list).

use super::{
    StubBackend, loaded_list_tab, normalize_essential_orders, normalize_pinned_orders, resolve_navigation_url,
};
use crate::BrowserCore;
use crate::background_tabs::{BackgroundTabOwner, BackgroundTabsScope, display_host, is_agent_run_finished};
use crate::commands::{Command, CommandError, CommandResult};
use crate::events::{Event, ViewRequest};
use crate::model::{BrowserModel, Tab, TabId, TabKind, WindowId};
use crate::tab_source::TabSource;
use std::sync::Arc;

impl StubBackend {
    /// Registers a newly created engine or stub tab as a Background Tab owned by `owner`.
    ///
    /// Background tabs never attach to a space, folder, or split group, never appear in the sidebar, and never steal
    /// `active_tab` from any window. By default every newly opened background tab is ephemeral (unpinned) and bound
    /// to its opening window so closing that window flushes it immediately unless the user explicitly pins it.
    pub fn feed_background_tab_opened(&self, window_id: WindowId, mut tab: Tab, owner: BackgroundTabOwner) {
        tab.kind = TabKind::Background;
        tab.space_id = None;
        tab.folder_id = None;
        tab.split_group_id = None;
        let tab_id = tab.id;

        let (index, owners_snapshot, pinned_snapshot, windows_event) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let is_private = state.model.window(window_id).is_some_and(|w| w.is_private);
            if is_private {
                state.model.private_tabs.insert(tab_id);
            }
            state.model.pinned_background_tabs.remove(&tab_id);
            state.model.tab_windows.insert(tab_id, window_id);
            if let Some(existing) = state.model.tabs.iter_mut().find(|t| t.id == tab_id) {
                *existing = tab.clone();
            } else {
                state.model.tabs.push(tab.clone());
            }
            let index = state
                .model
                .tabs
                .iter()
                .position(|t| t.id == tab_id)
                .unwrap_or(state.model.tabs.len().saturating_sub(1));
            state.model.background_tabs.insert(tab_id, owner);
            let owners = state.model.background_tabs.clone();
            let pinned = state.model.pinned_background_tabs.clone();
            let windows_event = state.model.windows_changed_event();
            (index, owners, pinned, windows_event)
        };

        self.bus.publish(Event::TabOpened { tab, index });
        self.bus.publish(Event::BackgroundTabsChanged {
            owners: owners_snapshot,
            pinned: pinned_snapshot,
        });
        self.bus.publish(windows_event);
    }

    /// Updates or assigns the owner of an existing Background Tab (for example, when an agent stamps a newly opened tab).
    pub fn feed_background_tab_owner(&self, tab_id: TabId, owner: BackgroundTabOwner) {
        let (updated_tab, owners_snapshot, pinned_snapshot) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(tab) = state.model.tabs.iter_mut().find(|t| t.id == tab_id) else {
                return;
            };
            tab.kind = TabKind::Background;
            tab.space_id = None;
            tab.folder_id = None;
            tab.split_group_id = None;
            let updated = tab.clone();
            state.model.background_tabs.insert(tab_id, owner);
            (
                updated,
                state.model.background_tabs.clone(),
                state.model.pinned_background_tabs.clone(),
            )
        };
        self.bus.publish(Event::TabUpdated { tab: updated_tab });
        self.bus.publish(Event::BackgroundTabsChanged {
            owners: owners_snapshot,
            pinned: pinned_snapshot,
        });
    }

    /// Sets whether an existing Background Tab is explicitly pinned to persist across window closes and restarts.
    pub fn feed_background_tab_pinned(&self, tab_id: TabId, pinned: bool) {
        let (owners_snapshot, pinned_snapshot, windows_event) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if !state.model.is_background_tab(tab_id) {
                return;
            }
            let wid = Self::resolve_window_locked(&state.model);
            Self::set_background_tab_pinned_locked(&mut state.model, tab_id, pinned, wid);
            (
                state.model.background_tabs.clone(),
                state.model.pinned_background_tabs.clone(),
                state.model.windows_changed_event(),
            )
        };
        self.bus.publish(Event::BackgroundTabsChanged {
            owners: owners_snapshot,
            pinned: pinned_snapshot,
        });
        self.bus.publish(windows_event);
    }

    /// Restores ONLY explicitly pinned `TabKind::Background` tabs from `file` as sleeping (unloaded) pinned `User`
    /// background tabs (used at startup when `continue_where_left_off` is disabled).
    pub fn restore_pinned_background_tabs_from_session(&self, file: &crate::session_store::SessionFile) {
        let (restored_tabs, restored_histories, owners, pinned, unloaded, discarded, windows_event) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let max_existing = state
                .model
                .tabs
                .iter()
                .map(|t| t.id.0)
                .max()
                .unwrap_or(0)
                .saturating_add(1);
            let next_tab = state.next_tab_id.max(super::RESTORED_TAB_IDS).max(max_existing);
            let base_index = state.model.tabs.len();
            let (tabs, next_tab) =
                crate::session_store::restore_pinned_background_tabs(&mut state.model, file, next_tab);
            if tabs.is_empty() {
                return;
            }
            state.next_tab_id = next_tab;
            let indexed_tabs: Vec<(Tab, usize)> = tabs
                .into_iter()
                .enumerate()
                .map(|(offset, tab)| (tab, base_index + offset))
                .collect();
            let histories: Vec<(TabId, crate::model::SessionHistoryBlob)> = indexed_tabs
                .iter()
                .filter_map(|(tab, _)| {
                    state
                        .model
                        .tab_session_history
                        .get(&tab.id)
                        .cloned()
                        .map(|blob| (tab.id, blob))
                })
                .collect();
            (
                indexed_tabs,
                histories,
                state.model.background_tabs.clone(),
                state.model.pinned_background_tabs.clone(),
                state.model.unloaded_tabs.clone(),
                state.model.discarded_tabs.clone(),
                state.model.windows_changed_event(),
            )
        };

        if let Some(source) = self.current_tab_source() {
            for (tab_id, blob) in restored_histories {
                source.set_restored_session_history(tab_id, blob);
            }
        }
        for (tab, index) in restored_tabs {
            self.bus.publish(Event::TabOpened { tab, index });
        }
        self.bus.publish(Event::BackgroundTabsChanged { owners, pinned });
        self.bus.publish(Event::TabUnloadedChanged {
            unloaded_tabs: unloaded,
            discarded_tabs: discarded,
        });
        self.bus.publish(windows_event);
    }

    fn set_background_tab_pinned_locked(model: &mut BrowserModel, tab_id: TabId, pinned: bool, fallback_wid: WindowId) {
        if pinned {
            model.pinned_background_tabs.insert(tab_id);
            let is_private = model.private_tabs.contains(&tab_id);
            let in_isolated_window = model
                .tab_windows
                .get(&tab_id)
                .and_then(|wid| model.window(*wid))
                .is_some_and(|w| !w.kind.is_synced());
            if !is_private && !in_isolated_window {
                model.tab_windows.remove(&tab_id);
            }
        } else {
            model.pinned_background_tabs.remove(&tab_id);
            let owner_wid = model
                .tab_windows
                .get(&tab_id)
                .copied()
                .filter(|wid| model.window(*wid).is_some())
                .unwrap_or(fallback_wid);
            model.tab_windows.insert(tab_id, owner_wid);
        }
    }

    pub(super) fn handle_background_tabs_command(
        &self,
        command: Command,
        tab_source: Option<Arc<dyn TabSource>>,
    ) -> CommandResult {
        match command {
            Command::BackgroundTabsToggle => {
                self.request_view(ViewRequest::BackgroundTabsToggle);
                Ok(())
            }
            Command::BackgroundTabsOpen {
                select_tab,
                scope,
                collapse_rail,
            } => {
                self.request_view(ViewRequest::BackgroundTabsOpen {
                    select_tab,
                    scope,
                    collapse_rail,
                });
                Ok(())
            }
            Command::BackgroundTabsClose => {
                self.request_view(ViewRequest::BackgroundTabsClose);
                Ok(())
            }
            Command::BackgroundTabNew { url, open_ui } => self.handle_background_tab_new(url, open_ui, tab_source),
            Command::BackgroundTabPromote { tab_id } => self.handle_background_tab_promote(tab_id, tab_source),
            Command::BackgroundTabDemote { tab_id } => self.handle_background_tab_demote(tab_id, tab_source),
            Command::BackgroundTabTogglePin { tab_id } => self.handle_background_tab_toggle_pin(tab_id),
            Command::BackgroundTabSleep { tab_id } => self.handle_background_tab_sleep(tab_id),
            Command::BackgroundTabWake { tab_id } => self.handle_background_tab_wake(tab_id, tab_source),
            Command::BackgroundTabClose { tab_id } => self.handle_background_tab_close(tab_id, tab_source),
            Command::BackgroundTabsCloseAgentRun { conversation_id } => {
                self.handle_background_tabs_close_agent_run(conversation_id, tab_source)
            }
            Command::BackgroundTabsCloseFinishedAgents => self.handle_background_tabs_close_finished(tab_source),
            _ => Ok(()),
        }
    }

    fn handle_background_tab_new(
        &self,
        url: Option<String>,
        open_ui: bool,
        tab_source: Option<Arc<dyn TabSource>>,
    ) -> CommandResult {
        let (wid, resolved_url) = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let wid = Self::resolve_window_locked(&state.model);
            let resolved = url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .and_then(|input| {
                    crate::search_engines::keyword_search_url(&state.model.settings, input)
                        .or_else(|| resolve_navigation_url(input, &state.model.search_engine))
                });
            (wid, resolved)
        };
        if let Some(command) = resolved_url.as_deref().and_then(Self::internal_page_command) {
            return self.invoke(command);
        }

        let owner = BackgroundTabOwner::User;
        let created_id = if let Some(source) = tab_source {
            source.new_background_tab(resolved_url.as_deref(), &owner)?
        } else {
            let tab_id = self.allocate_lazy_tab_id();
            let final_url = resolved_url.unwrap_or_else(|| "about:blank".to_string());
            let title = if final_url == "about:blank" {
                "New Background Tab".to_string()
            } else {
                display_host(&final_url)
            };
            let tab = Tab {
                id: tab_id,
                view_id: None,
                space_id: None,
                folder_id: None,
                split_group_id: None,
                kind: TabKind::Background,
                title,
                custom_title: None,
                url: final_url,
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
            self.feed_background_tab_opened(wid, tab, owner);
            tab_id
        };

        if open_ui {
            self.request_view(ViewRequest::BackgroundTabsOpen {
                select_tab: Some(created_id),
                scope: None,
                collapse_rail: false,
            });
        } else {
            self.show_toast("Opened in Background Tabs (Ctrl+Shift+B)".to_string(), None, None);
        }
        Ok(())
    }

    fn handle_background_tab_promote(&self, tab_id: TabId, tab_source: Option<Arc<dyn TabSource>>) -> CommandResult {
        let (updated_tab, owners_snapshot, pinned_snapshot, windows_event) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let tab_private = state.model.private_tabs.contains(&tab_id);
            let resolved_wid = Self::resolve_window_locked(&state.model);
            let wid = if state.model.windows.is_empty()
                || state
                    .model
                    .window(resolved_wid)
                    .is_some_and(|w| w.is_private == tab_private)
            {
                resolved_wid
            } else if let Some(compatible) = state.model.windows.iter().find(|w| w.is_private == tab_private) {
                compatible.id
            } else {
                return Err(CommandError::Failed(if tab_private {
                    "No private window is open for this private background tab".to_string()
                } else {
                    "Cannot promote a normal background tab into a private window".to_string()
                }));
            };
            let target_space = state
                .model
                .window(wid)
                .and_then(|w| w.active_space)
                .or(state.model.active_space)
                .or_else(|| state.model.spaces.first().map(|s| s.id));
            let Some(tab) = state.model.tabs.iter_mut().find(|t| t.id == tab_id) else {
                return Err(CommandError::TargetNotFound {
                    command: "background_tabs.promote".to_string(),
                    target: format!("tab {}", tab_id.0),
                });
            };
            if tab.kind != TabKind::Background {
                return Ok(());
            }
            tab.kind = TabKind::Normal;
            tab.space_id = target_space;
            tab.folder_id = None;
            tab.split_group_id = None;
            let updated = tab.clone();
            state.model.background_tabs.remove(&tab_id);
            state.model.pinned_background_tabs.remove(&tab_id);
            state.model.tab_windows.insert(tab_id, wid);
            let owners = state.model.background_tabs.clone();
            let pinned = state.model.pinned_background_tabs.clone();
            let windows_event = state.model.windows_changed_event();
            (updated, owners, pinned, windows_event)
        };

        self.bus.publish(Event::TabUpdated { tab: updated_tab });
        self.bus.publish(Event::BackgroundTabsChanged {
            owners: owners_snapshot,
            pinned: pinned_snapshot,
        });
        self.bus.publish(windows_event);
        self.request_view(ViewRequest::BackgroundTabsClose);

        if let Some(source) = tab_source {
            source.activate_tab(tab_id)?;
        } else {
            self.feed_tab_activated(Some(tab_id));
        }
        Ok(())
    }

    fn handle_background_tab_toggle_pin(&self, tab_id: TabId) -> CommandResult {
        let (owners_snapshot, pinned_snapshot, windows_event) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if !state.model.is_background_tab(tab_id) {
                return Err(CommandError::TargetNotFound {
                    command: "background_tabs.toggle_pin".to_string(),
                    target: format!("background tab {}", tab_id.0),
                });
            }
            let wid = Self::resolve_window_locked(&state.model);
            let next_pinned = !state.model.is_background_tab_pinned(tab_id);
            Self::set_background_tab_pinned_locked(&mut state.model, tab_id, next_pinned, wid);
            (
                state.model.background_tabs.clone(),
                state.model.pinned_background_tabs.clone(),
                state.model.windows_changed_event(),
            )
        };

        self.bus.publish(Event::BackgroundTabsChanged {
            owners: owners_snapshot,
            pinned: pinned_snapshot,
        });
        self.bus.publish(windows_event);
        Ok(())
    }

    fn handle_background_tab_demote(
        &self,
        tab_id: Option<TabId>,
        tab_source: Option<Arc<dyn TabSource>>,
    ) -> CommandResult {
        let target_id = self.resolve_target_tab(tab_id, "background_tabs.demote")?;
        let (
            updated_tab,
            owners_snapshot,
            pinned_snapshot,
            next_active_for_focused,
            split_events,
            reordered_event,
            windows_event,
        ) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.model.is_glance_tab(target_id) {
                return Err(CommandError::Failed(
                    "Expand Glance before moving it to Background Tabs".to_string(),
                ));
            }
            let Some(orig) = state.model.tab(target_id).cloned() else {
                return Err(CommandError::TargetNotFound {
                    command: "background_tabs.demote".to_string(),
                    target: format!("tab {}", target_id.0),
                });
            };
            if orig.kind == TabKind::Background {
                return Ok(());
            }
            let prev_space = orig.space_id;

            // Detach from essentials, pinned tabs, folders, glances, and split groups.
            state.model.essentials.retain(|e| e.tab_id != target_id);
            normalize_essential_orders(&mut state.model.essentials);
            state.model.pinned_tabs.retain(|p| p.tab_id != target_id);
            normalize_pinned_orders(&mut state.model.pinned_tabs);
            state.model.pinned_urls.remove(&target_id);
            state.model.glances.retain(|g| g.parent_tab_id != Some(target_id));
            if state
                .model
                .glance
                .as_ref()
                .is_some_and(|g| g.parent_tab_id == Some(target_id))
            {
                state.model.glance = None;
            }
            for folder in &mut state.model.folders {
                folder.tab_ids.retain(|id| *id != target_id);
            }
            for space in &mut state.model.spaces {
                if space.last_active_tab == Some(target_id) {
                    space.last_active_tab = None;
                }
            }
            state
                .model
                .window_space_last_active
                .retain(|_, last| *last != target_id);

            let mut split_events = Vec::new();
            let mut dissolved = Vec::new();
            for group in &mut state.model.split_groups {
                if group.tab_ids.contains(&target_id) {
                    let mut tree = crate::split::effective_group_tree(group);
                    group.tab_ids.retain(|id| *id != target_id);
                    if group.tab_ids.len() < 2 {
                        dissolved.push(group.id);
                    } else {
                        if let Some(ref mut t) = tree {
                            crate::split::remove_leaf(t, target_id);
                        }
                        if let Some(t) = tree {
                            crate::split::sync_group_from_tree(group, t);
                        } else {
                            group.ratios = crate::split::default_ratios(group.direction, group.tab_ids.len());
                        }
                        if group.zoomed_tab == Some(target_id) {
                            group.zoomed_tab = None;
                        }
                        split_events.push(Event::SplitGroupUpdated { group: group.clone() });
                    }
                }
            }
            for gid in dissolved {
                state.model.split_groups.retain(|g| g.id != gid);
                for t in &mut state.model.tabs {
                    if t.split_group_id == Some(gid) {
                        t.split_group_id = None;
                    }
                }
                split_events.push(Event::SplitGroupRemoved { group_id: gid });
            }

            // Convert tab into an ephemeral (unpinned) User Background Tab bound to its window.
            let Some(tab) = state.model.tabs.iter_mut().find(|t| t.id == target_id) else {
                return Ok(());
            };
            tab.kind = TabKind::Background;
            tab.space_id = None;
            tab.folder_id = None;
            tab.split_group_id = None;
            let updated = tab.clone();
            let wid = state
                .model
                .tab_windows
                .get(&target_id)
                .copied()
                .filter(|w| state.model.window(*w).is_some())
                .unwrap_or_else(|| Self::resolve_window_locked(&state.model));
            state.model.pinned_background_tabs.remove(&target_id);
            state.model.tab_windows.insert(target_id, wid);
            state.model.background_tabs.insert(target_id, BackgroundTabOwner::User);

            // If this tab was active in any window, switch that window to its next normal/loaded tab.
            let focused_wid = state.model.focused_window();
            let affected_windows: Vec<WindowId> = state
                .model
                .windows
                .iter()
                .filter(|w| w.active_tab == Some(target_id))
                .map(|w| w.id)
                .collect();
            let mut next_active_for_focused = None;
            for wid in affected_windows {
                let space = state.model.window(wid).and_then(|w| w.active_space).or(prev_space);
                let replacement = loaded_list_tab(&state.model, &state.vim.tab_recency, wid, space, &[target_id]);
                if let Some(window) = state.model.window_mut(wid) {
                    window.active_tab = replacement;
                }
                if focused_wid == Some(wid) {
                    next_active_for_focused = Some(replacement);
                }
            }
            if state.model.active_tab == Some(target_id) {
                let replacement = focused_wid
                    .and_then(|wid| state.model.window(wid).and_then(|w| w.active_tab))
                    .or_else(|| next_active_for_focused.flatten());
                state.model.active_tab = replacement;
                if next_active_for_focused.is_none() {
                    next_active_for_focused = Some(replacement);
                }
            }

            let reordered_event = Event::TabsReordered {
                tabs: state.model.tabs.clone(),
                essentials: state.model.essentials.clone(),
                pinned_tabs: state.model.pinned_tabs.clone(),
                folders: state.model.folders.clone(),
            };
            let owners = state.model.background_tabs.clone();
            let pinned = state.model.pinned_background_tabs.clone();
            let windows_event = state.model.windows_changed_event();
            (
                updated,
                owners,
                pinned,
                next_active_for_focused,
                split_events,
                reordered_event,
                windows_event,
            )
        };

        for ev in split_events {
            self.bus.publish(ev);
        }
        self.bus.publish(Event::TabUpdated { tab: updated_tab });
        self.bus.publish(reordered_event);
        self.bus.publish(Event::BackgroundTabsChanged {
            owners: owners_snapshot,
            pinned: pinned_snapshot,
        });
        self.bus.publish(windows_event);
        if let Some(replacement) = next_active_for_focused {
            if let (Some(source), Some(next_id)) = (tab_source, replacement) {
                let _ = source.activate_tab(next_id);
            } else {
                self.bus.publish(Event::TabActivated { tab_id: replacement });
            }
        }
        self.show_toast("Moved to Background Tabs (Ctrl+Shift+B)".to_string(), None, None);
        Ok(())
    }

    fn handle_background_tab_sleep(&self, tab_id: TabId) -> CommandResult {
        let is_bg = self
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .model
            .is_background_tab(tab_id);
        if !is_bg {
            return Err(CommandError::TargetNotFound {
                command: "background_tabs.sleep".to_string(),
                target: format!("background tab {}", tab_id.0),
            });
        }
        self.handle_tab_unload(tab_id)
    }

    fn handle_background_tab_wake(&self, tab_id: TabId, tab_source: Option<Arc<dyn TabSource>>) -> CommandResult {
        let is_bg = self
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .model
            .is_background_tab(tab_id);
        if !is_bg {
            return Err(CommandError::TargetNotFound {
                command: "background_tabs.wake".to_string(),
                target: format!("background tab {}", tab_id.0),
            });
        }
        if let Some(source) = tab_source {
            source.wake_tab(tab_id)?;
        }
        let (unloaded, discarded) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.unloaded_tabs.remove(&tab_id);
            state.model.discarded_tabs.remove(&tab_id);
            (state.model.unloaded_tabs.clone(), state.model.discarded_tabs.clone())
        };
        self.bus.publish(Event::TabUnloadedChanged {
            unloaded_tabs: unloaded,
            discarded_tabs: discarded,
        });
        Ok(())
    }

    fn handle_background_tab_close(&self, tab_id: TabId, tab_source: Option<Arc<dyn TabSource>>) -> CommandResult {
        let is_bg = self
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .model
            .is_background_tab(tab_id);
        if !is_bg {
            return Err(CommandError::TargetNotFound {
                command: "background_tabs.close_tab".to_string(),
                target: format!("background tab {}", tab_id.0),
            });
        }
        if let Some(source) = tab_source {
            source.close_tab(tab_id, true)
        } else {
            self.handle_stub_tab_close(tab_id)
        }
    }

    fn handle_background_tabs_close_agent_run(
        &self,
        conversation_id: crate::model::ConversationId,
        tab_source: Option<Arc<dyn TabSource>>,
    ) -> CommandResult {
        let to_close: Vec<TabId> = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state
                .model
                .tabs
                .iter()
                .filter(|t| {
                    t.kind == TabKind::Background
                        && state
                            .model
                            .background_tabs
                            .get(&t.id)
                            .and_then(BackgroundTabOwner::conversation_id)
                            == Some(conversation_id)
                })
                .map(|t| t.id)
                .collect()
        };
        for tid in to_close {
            if let Some(ref source) = tab_source {
                let _ = source.close_tab(tid, true);
            } else {
                let _ = self.handle_stub_tab_close(tid);
            }
        }
        Ok(())
    }

    fn handle_background_tabs_close_finished(&self, tab_source: Option<Arc<dyn TabSource>>) -> CommandResult {
        let to_close: Vec<TabId> = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let model: &BrowserModel = &state.model;
            model
                .tabs
                .iter()
                .filter(|t| {
                    t.kind == TabKind::Background
                        && !model.is_background_tab_pinned(t.id)
                        && model
                            .background_tabs
                            .get(&t.id)
                            .and_then(BackgroundTabOwner::conversation_id)
                            .is_some_and(|cid| is_agent_run_finished(model, cid))
                })
                .map(|t| t.id)
                .collect()
        };
        let count = to_close.len();
        for tid in to_close {
            if let Some(ref source) = tab_source {
                let _ = source.close_tab(tid, true);
            } else {
                let _ = self.handle_stub_tab_close(tid);
            }
        }
        if count > 0 {
            let word = if count == 1 { "tab" } else { "tabs" };
            self.show_toast(format!("Closed {count} finished agent {word}"), None, None);
        }
        Ok(())
    }

    /// Helper used by `TabActivate` / address bar when a caller targets a Background Tab: never activates it into the
    /// main sidebar tab strip; instead wakes it if sleeping and opens the floating Background Tabs view on it.
    pub(super) fn reveal_background_tab(&self, tab_id: TabId, tab_source: Option<Arc<dyn TabSource>>) -> CommandResult {
        let is_unloaded = self
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .model
            .is_tab_unloaded(tab_id);
        if is_unloaded {
            let _ = self.handle_background_tab_wake(tab_id, tab_source);
        }
        self.request_view(ViewRequest::BackgroundTabsOpen {
            select_tab: Some(tab_id),
            scope: Some(BackgroundTabsScope::All),
            collapse_rail: false,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BrowserCore;
    use crate::model::{Agent, AgentId, Conversation, ConversationId, ConversationStatus, ModelId};

    #[test]
    fn background_tabs_stay_out_of_sidebar_and_main_cycling() {
        let core = StubBackend::new();
        let initial_main_active = core.model().active_tab.unwrap();
        let initial_main_count = core.model().tabs_in_active_space_order().len();

        core.invoke(Command::BackgroundTabNew {
            url: Some("https://music.youtube.com".to_string()),
            open_ui: false,
        })
        .unwrap();

        let model = core.model();
        assert_eq!(model.active_tab, Some(initial_main_active));
        assert_eq!(model.tabs_in_active_space_order().len(), initial_main_count);
        let bg = model.background_tabs_ordered();
        assert_eq!(bg.len(), 1);
        assert_eq!(bg[0].kind, TabKind::Background);
        assert_eq!(model.background_tab_owner(bg[0].id), Some(&BackgroundTabOwner::User));
        assert!(model.tab_section(bg[0].id).is_empty());

        // Tab cycling never visits background tabs.
        core.invoke(Command::TabNext).unwrap();
        assert!(!core.model().is_background_tab(core.model().active_tab.unwrap()));

        // Promoting converts to normal tab in active space and activates it.
        let bg_id = bg[0].id;
        core.invoke(Command::BackgroundTabPromote { tab_id: bg_id }).unwrap();
        let after_promote = core.model();
        assert_eq!(after_promote.active_tab, Some(bg_id));
        assert_eq!(after_promote.tab(bg_id).unwrap().kind, TabKind::Normal);
        assert!(after_promote.background_tabs_ordered().is_empty());

        // Demoting moves it right back into My Background Tabs and switches main window off it.
        core.invoke(Command::BackgroundTabDemote { tab_id: Some(bg_id) })
            .unwrap();
        let after_demote = core.model();
        assert_ne!(after_demote.active_tab, Some(bg_id));
        assert_eq!(after_demote.tab(bg_id).unwrap().kind, TabKind::Background);
        assert_eq!(
            after_demote.background_tab_owner(bg_id),
            Some(&BackgroundTabOwner::User)
        );
    }

    #[test]
    fn close_finished_only_closes_finished_agent_background_tabs() {
        let core = StubBackend::new();
        let wid = core.model().windows[0].id;
        {
            let mut st = core.state.lock().unwrap();
            st.model.agents.push(Agent {
                id: AgentId::new("claude-code"),
                name: "Claude Code".to_string(),
                description: String::new(),
                icon: "agent-claude".to_string(),
                accent_rgb: (217, 119, 87),
                available: true,
            });
            st.model.conversations.push(Conversation {
                id: ConversationId(10),
                agent_id: AgentId::new("claude-code"),
                tab_id: None,
                title: "Finished task".to_string(),
                model_id: ModelId::new("sonnet"),
                status: ConversationStatus::Finished,
                steps: Vec::new(),
                unseen: false,
                elapsed_secs: 4,
            });
            st.model.conversations.push(Conversation {
                id: ConversationId(20),
                agent_id: AgentId::new("claude-code"),
                tab_id: None,
                title: "Active task".to_string(),
                model_id: ModelId::new("sonnet"),
                status: ConversationStatus::Working,
                steps: Vec::new(),
                unseen: false,
                elapsed_secs: 2,
            });
        }
        let mk = |id: u64, url: &str| Tab {
            id: TabId(id),
            view_id: None,
            space_id: None,
            folder_id: None,
            split_group_id: None,
            kind: TabKind::Background,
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
        core.feed_background_tab_opened(
            wid,
            mk(901, "https://finished.example"),
            BackgroundTabOwner::agent(AgentId::new("claude-code"), ConversationId(10), "Finished task"),
        );
        core.feed_background_tab_opened(
            wid,
            mk(902, "https://working.example"),
            BackgroundTabOwner::agent(AgentId::new("claude-code"), ConversationId(20), "Active task"),
        );
        core.feed_background_tab_opened(wid, mk(903, "https://user.example"), BackgroundTabOwner::User);

        core.invoke(Command::BackgroundTabsCloseFinishedAgents).unwrap();
        let m = core.model();
        assert!(m.tab(TabId(901)).is_none());
        assert!(m.tab(TabId(902)).is_some());
        assert!(m.tab(TabId(903)).is_some());
    }

    #[test]
    fn ephemeral_background_tabs_flush_on_window_close_and_quit_while_pinned_persist() {
        use crate::background_tabs::{BackgroundTabsScope, build_background_tabs_view};
        use crate::tab_actions::TabAction;
        use crate::windows::WindowKind;
        use std::sync::Mutex;

        #[derive(Default)]
        struct TrackingSource {
            closed_immediately: Mutex<Vec<TabId>>,
            preflight_requests: Mutex<Vec<TabId>>,
        }
        impl TabSource for TrackingSource {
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
            fn close_tab_immediately(&self, tab_id: TabId) -> CommandResult {
                self.closed_immediately.lock().unwrap().push(tab_id);
                Ok(())
            }
            fn request_close_preflight(&self, tab_id: TabId, _request_id: u64) -> bool {
                self.preflight_requests.lock().unwrap().push(tab_id);
                true
            }
        }

        let core = StubBackend::new();
        let source = Arc::new(TrackingSource::default());
        core.attach_tab_source(Arc::clone(&source) as Arc<dyn TabSource>);

        let win1 = WindowId(1);
        let win2 = core.open_window(WindowKind::Normal, None, None).unwrap();

        let mk_bg = |id: u64, url: &str, live: bool| Tab {
            id: TabId(id),
            view_id: live.then_some(id),
            space_id: None,
            folder_id: None,
            split_group_id: None,
            kind: TabKind::Background,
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

        // Open an unpinned user tab, an unpinned agent tab, and a soon-to-be-pinned user tab in Window 2.
        core.feed_background_tab_opened(
            win2,
            mk_bg(950, "https://ephemeral-user.example", true),
            BackgroundTabOwner::User,
        );
        core.feed_background_tab_opened(
            win2,
            mk_bg(951, "https://ephemeral-agent.example", true),
            BackgroundTabOwner::agent(AgentId::new("codex"), ConversationId(7), "Temp task"),
        );
        core.feed_background_tab_opened(
            win2,
            mk_bg(952, "https://pinned-music.example", true),
            BackgroundTabOwner::User,
        );

        // All three start unpinned and bound to Window 2.
        let m = core.model();
        for id in [TabId(950), TabId(951), TabId(952)] {
            assert!(!m.is_background_tab_pinned(id));
            assert_eq!(m.tab_windows.get(&id).copied(), Some(win2));
        }

        // Pin Tab 952: it becomes shared across synced windows (removed from tab_windows) and sorts first.
        core.invoke_in(win2, Command::BackgroundTabTogglePin { tab_id: TabId(952) })
            .unwrap();
        let after_pin = core.model();
        assert!(after_pin.is_background_tab_pinned(TabId(952)));
        assert!(!after_pin.tab_windows.contains_key(&TabId(952)));
        let view = build_background_tabs_view(&after_pin, BackgroundTabsScope::All, "");
        assert_eq!(view.pinned_count, 1);
        assert_eq!(view.user_tabs[0].tab_id, TabId(952));
        assert!(view.user_tabs[0].is_pinned);
        assert_eq!(view.user_tabs[1].tab_id, TabId(950));
        assert!(!view.user_tabs[1].is_pinned);

        // Closing Window 2 must NOT run beforeunload preflight on unpinned background tabs (950, 951),
        // must flush 950 & 951 immediately, and must preserve pinned shared background tab 952!
        core.invoke_in(win2, Command::Tabs(TabAction::WindowClose)).unwrap();
        assert!(
            source.preflight_requests.lock().unwrap().is_empty(),
            "ephemeral background tabs must skip beforeunload preflight"
        );
        let closed = source.closed_immediately.lock().unwrap().clone();
        assert!(closed.contains(&TabId(950)));
        assert!(closed.contains(&TabId(951)));
        assert!(!closed.contains(&TabId(952)));

        let after_win2_close = core.model();
        assert!(after_win2_close.tab(TabId(950)).is_none());
        assert!(after_win2_close.tab(TabId(951)).is_none());
        assert!(!after_win2_close.background_tabs.contains_key(&TabId(950)));
        assert!(!after_win2_close.background_tabs.contains_key(&TabId(951)));
        assert!(after_win2_close.tab(TabId(952)).is_some());
        assert!(after_win2_close.is_background_tab_pinned(TabId(952)));

        // Open another unpinned background tab in Window 1 before quitting.
        core.feed_background_tab_opened(
            win1,
            mk_bg(953, "https://ephemeral-on-quit.example", true),
            BackgroundTabOwner::User,
        );

        // Quitting flushes unpinned 953 (and closes its live view) while keeping pinned 952 for session save.
        core.complete_app_quit().unwrap();
        assert!(source.closed_immediately.lock().unwrap().contains(&TabId(953)));
        let after_quit = core.model();
        assert!(after_quit.tab(TabId(953)).is_none());
        assert!(after_quit.tab(TabId(952)).is_some());
        assert!(after_quit.is_background_tab_pinned(TabId(952)));

        let session = core.session_file();
        let saved_bg: Vec<&str> = session
            .windows
            .iter()
            .flat_map(|w| &w.tabs)
            .filter(|t| t.kind == "background")
            .map(|t| t.url.as_str())
            .collect();
        assert_eq!(saved_bg, vec!["https://pinned-music.example"]);

        // On next startup with `continue_where_left_off == false`, restoring only pinned background tabs brings
        // 952 back as a sleeping (unloaded), pinned, shared `User` background tab.
        let fresh = StubBackend::new_for_external_tabs();
        fresh.restore_pinned_background_tabs_from_session(&session);
        let fresh_model = fresh.model();
        let restored_bg = fresh_model.background_tabs_ordered();
        assert_eq!(restored_bg.len(), 1);
        assert_eq!(restored_bg[0].url, "https://pinned-music.example");
        assert!(fresh_model.is_background_tab_pinned(restored_bg[0].id));
        assert!(fresh_model.is_tab_unloaded(restored_bg[0].id));
        assert!(!fresh_model.tab_windows.contains_key(&restored_bg[0].id));
        assert_eq!(
            fresh_model.background_tab_owner(restored_bg[0].id),
            Some(&BackgroundTabOwner::User)
        );
        // Only the pinned background tab was restored (no normal tabs from the previous session).
        assert_eq!(fresh_model.tabs.len(), 1);
    }

    #[test]
    fn toggle_pin_unpin_rebinds_to_focused_window_and_promote_clears_pin() {
        let core = StubBackend::new();
        let win1 = WindowId(1);
        let win2 = core
            .open_window(crate::windows::WindowKind::Normal, None, None)
            .unwrap();

        core.invoke_in(
            win1,
            Command::BackgroundTabNew {
                url: Some("https://docs.rs".to_string()),
                open_ui: false,
            },
        )
        .unwrap();
        let bg_id = core.model().background_tabs_ordered()[0].id;
        assert_eq!(core.model().tab_windows.get(&bg_id).copied(), Some(win1));
        assert!(!core.model().is_background_tab_pinned(bg_id));

        // Pin via helper -> shared (no tab_windows entry).
        core.feed_background_tab_pinned(bg_id, true);
        assert!(core.model().is_background_tab_pinned(bg_id));
        assert!(!core.model().tab_windows.contains_key(&bg_id));

        // Unpin from Window 2 -> binds to Window 2 so closing Window 2 flushes it.
        core.invoke_in(win2, Command::BackgroundTabTogglePin { tab_id: bg_id })
            .unwrap();
        assert!(!core.model().is_background_tab_pinned(bg_id));
        assert_eq!(core.model().tab_windows.get(&bg_id).copied(), Some(win2));

        // Re-pin and promote -> clears both `background_tabs` and `pinned_background_tabs`.
        core.invoke_in(win2, Command::BackgroundTabTogglePin { tab_id: bg_id })
            .unwrap();
        assert!(core.model().is_background_tab_pinned(bg_id));
        core.invoke_in(win2, Command::BackgroundTabPromote { tab_id: bg_id })
            .unwrap();
        assert!(!core.model().is_background_tab_pinned(bg_id));
        assert!(!core.model().pinned_background_tabs.contains(&bg_id));
        assert!(!core.model().background_tabs.contains_key(&bg_id));

        // Toggling pin on a non-background tab returns TargetNotFound.
        assert!(matches!(
            core.invoke(Command::BackgroundTabTogglePin { tab_id: bg_id }),
            Err(CommandError::TargetNotFound { .. })
        ));
    }
}
