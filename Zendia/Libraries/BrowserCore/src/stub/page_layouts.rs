/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Stub handling for phase 4's commands: split view, Glance, toasts, media controls, downloads and compact mode.

use super::{StubBackend, StubState};
use crate::commands::{Command, CommandError, CommandResult};
use crate::events::{Event, ViewRequest};
use crate::media;
use crate::model::{MediaSessionId, SidebarSide, SpaceId, SplitDirection, SplitGroup, SplitGroupId, TabId, TabKind};
use crate::split::{self, DropZone, Glance, GlanceOrigin, GlanceTransition, MAX_SPLIT_PANES};
use crate::tab_source::TabSource;
use crate::toasts::{self, DEFAULT_TOAST_TIMEOUT_MS, Toast, ToastAction, ToastId};
use std::sync::Arc;

impl StubBackend {
    /// Handles every phase 4 command. `invoke` routes them here.
    pub(super) fn handle_page_layout_command(
        &self,
        command: Command,
        tab_source: Option<Arc<dyn TabSource>>,
    ) -> CommandResult {
        let name = command.name().to_string();
        match command {
            Command::SplitTabs { tab_ids, direction } => {
                let first = tab_ids.first().copied();
                self.split_tabs(&name, tab_ids.clone(), direction, None)?;
                // Shown at once, as every split is: tabs split from the sidebar may not include the current one.
                let current = self.lock().model.active_tab;
                match first {
                    Some(first) if !current.is_some_and(|tab| tab_ids.contains(&tab)) => {
                        self.activate(first, tab_source.as_ref())
                    }
                    _ => Ok(()),
                }
            }
            Command::SplitNewEmpty => {
                let anchor = self.resolve_target_tab(None, &name)?;
                let new_tab = self.open_tab_for(&name, None, anchor, tab_source.as_ref())?;
                self.split_with(&name, anchor, new_tab, DropZone::Right)?;
                self.activate(new_tab, tab_source.as_ref())?;
                self.request_view(ViewRequest::AddressBarOpen {
                    new_tab: false,
                    initial_query: None,
                    filter: crate::address_bar::AddressBarFilter::All,
                });
                Ok(())
            }
            Command::SplitOpenUrl { tab_id, url, zone } => {
                let anchor = self.resolve_target_tab(tab_id, &name)?;
                let new_tab = self.open_tab_for(&name, Some(&url), anchor, tab_source.as_ref())?;
                self.split_with(&name, anchor, new_tab, zone.unwrap_or(DropZone::Right))?;
                self.activate(new_tab, tab_source.as_ref())
            }
            Command::SplitDrop {
                tab_id,
                target_tab_id,
                zone,
            } => {
                self.resolve_target_tab(Some(tab_id), &name)?;
                self.resolve_target_tab(Some(target_tab_id), &name)?;
                if tab_id == target_tab_id {
                    return Err(CommandError::InvalidArgument {
                        command: name,
                        message: "cannot split a tab with itself".to_string(),
                    });
                }
                self.split_with(&name, target_tab_id, tab_id, zone)?;
                self.activate(tab_id, tab_source.as_ref())
            }
            Command::SplitRemoveTab { tab_id } => self.close_split_pane(tab_id, tab_source.as_ref()),
            Command::SplitUnsplit { group_id } => {
                // `wo` (`splits.only`) on an empty URL pane drops the empty pane and returns to the split tab (`WIN-20`).
                let empty_pane_tab = {
                    let state = self.lock();
                    if group_id.is_none() {
                        state
                            .model
                            .active_tab
                            .filter(|&active| state.vim.empty_split_pane.is_some_and(|e| e.empty_tab == active))
                    } else {
                        None
                    }
                };
                if let Some(active) = empty_pane_tab {
                    return self.close_split_pane(active, tab_source.as_ref());
                }
                let event = {
                    let mut state = self.lock();
                    let group_id = group_id
                        .or_else(|| state.model.active_split_group().map(|group| group.id))
                        .ok_or_else(|| not_found(&name, "split group"))?;
                    remove_group(&mut state, group_id).ok_or_else(|| not_found(&name, "split group"))?
                };
                self.bus.publish(event);
                Ok(())
            }
            Command::SplitSetLayout { group_id, direction } => self.update_group(&name, group_id, |group| {
                group.direction = direction;
                group.ratios = split::default_ratios(direction, group.tab_ids.len());
                group.tree = split::build_tree(direction, &group.tab_ids, &group.ratios);
                group.zoomed_tab = None;
            }),
            Command::SplitResize { group_id, ratios } => self.update_group(&name, Some(group_id), |group| {
                group.ratios = split::normalized_ratios(group.direction, group.tab_ids.len(), &ratios);
                group.tree = split::build_tree(group.direction, &group.tab_ids, &group.ratios);
                group.zoomed_tab = None;
            }),
            Command::GlanceOpen {
                url,
                parent_tab_id,
                origin,
            } => {
                // While a Glance is shown, another link does not open one (Zen's `openGlance` gives back the shown
                // one), the Glance page's own links included.
                if self.lock().model.glance.is_some() {
                    return Ok(());
                }
                let parent = match parent_tab_id.and_then(|id| self.resolve_target_tab(Some(id), &name).ok()) {
                    Some(parent) => parent,
                    None => self.resolve_target_tab(None, &name)?,
                };
                let (parent, existing, origin) = {
                    let state = self.lock();
                    let parent = state.model.tab_or_glance_parent(parent);
                    let existing = state.model.glance_of(parent).is_some();
                    // Opened from a menu, it grows out of the link the menu was opened on (`lastLinkClickData`).
                    let origin = origin.or_else(|| state.glance_link_boxes.get(&parent).copied());
                    (parent, existing, origin)
                };
                if existing {
                    return self.activate(parent, tab_source.as_ref());
                }
                let tab_id = self.open_tab_for(&name, Some(&url), parent, tab_source.as_ref())?;
                let glance = Glance {
                    tab_id,
                    parent_tab_id: Some(parent),
                    origin,
                    confirming: false,
                };
                let prev_effective = self.effective_keyed_tab();
                {
                    let mut state = self.lock();
                    state.model.glances.push(glance.clone());
                    if state.model.active_tab == Some(parent) {
                        state.model.glance = Some(glance);
                    }
                }
                self.publish_glances(GlanceTransition::Opened);
                self.on_effective_page_changed(prev_effective);
                Ok(())
            }
            Command::GlanceClose { has_focused } => {
                let (confirming, vim) = {
                    let state = self.lock();
                    let Some(glance) = state.model.glance.as_ref() else {
                        return Ok(());
                    };
                    (glance.confirming, state.model.vim_mode_enabled)
                };
                // An `<Esc>` from a field asks first (`#handleConfirmationTimeout`). In vim mode the `<Esc>` that left
                // the field went to insert mode, so the one that reaches Glance already means close.
                if has_focused && !vim && !confirming {
                    self.set_glance_confirming(true);
                    return Ok(());
                }
                self.close_glance(tab_source.as_ref())
            }
            Command::GlanceCancelConfirm => {
                self.set_glance_confirming(false);
                Ok(())
            }
            Command::GlanceExpand => {
                let Some(glance) = self.take_glance(GlanceTransition::Expanded) else {
                    return Ok(());
                };
                self.activate(glance.tab_id, tab_source.as_ref())
            }
            Command::GlanceSplit => {
                let Some(glance) = self.take_glance(GlanceTransition::Split) else {
                    return Ok(());
                };
                let parent = glance
                    .parent_tab_id
                    .ok_or_else(|| not_found(&name, "Glance parent tab"))?;
                // The Glance goes on the side away from the sidebar (`splitGlance`).
                let zone = match self.lock().model.layout.sidebar_side {
                    SidebarSide::Right => DropZone::Left,
                    SidebarSide::Left => DropZone::Right,
                };
                self.split_with(&name, parent, glance.tab_id, zone)?;
                self.activate(glance.tab_id, tab_source.as_ref())
            }
            Command::ToastShow {
                message,
                timeout_ms,
                action_label,
                action_command,
            } => {
                let action = action_label.zip(action_command).map(|(label, command)| ToastAction {
                    label,
                    command,
                    command_args: Vec::new(),
                });
                self.show_toast(message, action, timeout_ms);
                Ok(())
            }
            Command::ToastDismiss { toast_id } => {
                let removed = {
                    let mut state = self.lock();
                    let before = state.model.toasts.len();
                    state.model.toasts.retain(|toast| toast.id != toast_id);
                    state.model.toasts.len() != before
                };
                if removed {
                    self.bus.publish(Event::ToastDismissed { toast_id });
                }
                Ok(())
            }
            Command::MediaSessionControl { session_id, control } => {
                self.handle_media_session_control(&name, session_id, control, tab_source.as_ref())
            }
            Command::LayoutSetCompactHide { hide } => {
                let layout = {
                    let mut state = self.lock();
                    state.user_customized_compact = true;
                    state.model.layout.compact_hide = hide;
                    state.model.layout.normalize_compact_state();
                    state.model.layout.clone()
                };
                self.bus.publish(Event::LayoutSettingsChanged { layout });
                Ok(())
            }
            Command::LayoutCompactRevealSidebar => {
                self.request_view(ViewRequest::CompactSidebarReveal);
                Ok(())
            }
            Command::LayoutSetTabSwitchMotion { enabled } => {
                let layout = {
                    let mut state = self.lock();
                    state.model.layout.tab_switch_motion = enabled;
                    state.model.layout.clone()
                };
                self.bus.publish(Event::LayoutSettingsChanged { layout });
                Ok(())
            }
            Command::DebugSampleDownload => self.start_sample_download(),
            Command::DebugSampleMedia => {
                let sessions = {
                    let mut state = self.lock();
                    let active = state.model.active_tab;
                    let order = state.model.tabs_in_active_space_order();
                    let tab_id = order
                        .iter()
                        .copied()
                        .find(|id| Some(*id) != active)
                        .or(active)
                        .ok_or_else(|| not_found(&name, "tab to play media in"))?;
                    let id = MediaSessionId(state.model.media_sessions.iter().map(|s| s.id.0).max().unwrap_or(0) + 1);
                    state.model.media_sessions.retain(|session| session.tab_id != tab_id);
                    state.model.media_sessions.push(media::sample_session(id, tab_id));
                    state.model.media_sessions.clone()
                };
                self.bus.publish(Event::MediaSessionsChanged { sessions });
                Ok(())
            }
            other => Err(CommandError::UnknownCommand(other.name().to_string())),
        }
    }

    /// Shows a toast and publishes it, along with any toasts it pushed out.
    pub fn show_toast(&self, message: String, action: Option<ToastAction>, timeout_ms: Option<u64>) -> ToastId {
        self.show_toast_with_description(message, None, action, timeout_ms)
    }

    /// Shows a toast with an optional second-line description and publishes it (reusing an active duplicate).
    pub fn show_toast_with_description(
        &self,
        message: String,
        description: Option<String>,
        action: Option<ToastAction>,
        timeout_ms: Option<u64>,
    ) -> ToastId {
        let (toast, dropped) = {
            let mut state = self.lock();
            let id = ToastId(
                state
                    .model
                    .toasts
                    .iter()
                    .map(|toast| toast.id.0)
                    .max()
                    .unwrap_or(0)
                    .max(state.last_toast_id)
                    + 1,
            );
            state.last_toast_id = id.0;
            let toast = Toast {
                id,
                message,
                description,
                action,
                timeout_ms: timeout_ms.unwrap_or(DEFAULT_TOAST_TIMEOUT_MS),
                bounce_seq: 0,
            };
            toasts::push_or_reuse_toast(&mut state.model.toasts, toast)
        };
        let id = toast.id;
        for toast_id in dropped {
            self.bus.publish(Event::ToastDismissed { toast_id });
        }
        self.bus.publish(Event::ToastShown { toast });
        id
    }

    pub(super) fn lock(&self) -> std::sync::MutexGuard<'_, StubState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn publish_all(&self, events: Vec<Event>) {
        for event in events {
            self.bus.publish(event);
        }
    }

    fn activate(&self, tab_id: TabId, tab_source: Option<&Arc<dyn TabSource>>) -> CommandResult {
        match tab_source {
            Some(source) => source.activate_tab(tab_id),
            None => {
                self.feed_tab_activated(Some(tab_id));
                Ok(())
            }
        }
    }

    /// Opens a background tab after `anchor` and returns its id.
    ///
    /// The engine opens tabs synchronously, so the tab it feeds back during the call is the new one.
    fn open_tab_for(
        &self,
        command: &str,
        url: Option<&str>,
        anchor: TabId,
        tab_source: Option<&Arc<dyn TabSource>>,
    ) -> Result<TabId, CommandError> {
        {
            let mut state = self.lock();
            state.last_opened_tab = None;
            state.suppress_bg_tab_toast = true;
        }
        let open_result = match tab_source {
            Some(source) => source.new_tab(url, Some(anchor), false),
            None => self.handle_stub_tab_new(url.map(str::to_string), Some(anchor), false),
        };
        let mut state = self.lock();
        state.suppress_bg_tab_toast = false;
        open_result?;
        state
            .last_opened_tab
            .take()
            .ok_or_else(|| CommandError::Failed(format!("{command}: the engine opened no tab")))
    }

    /// Puts `tab_id` beside `target` on the side `zone` names, dividing `target`'s leaf when it is already in a group.
    pub(super) fn split_with(&self, command: &str, target: TabId, tab_id: TabId, zone: DropZone) -> CommandResult {
        let target_group = self.lock().model.split_group_for_tab(target).cloned();
        let Some(group) = target_group else {
            let tab_ids = if zone.places_first() {
                vec![tab_id, target]
            } else {
                vec![target, tab_id]
            };
            return self.split_tabs(command, tab_ids, zone.direction(), None);
        };

        if !group.tab_ids.contains(&tab_id) && group.tab_ids.len() >= MAX_SPLIT_PANES {
            self.show_toast(toasts::messages::SPLIT_VIEW_LIMIT.to_string(), None, None);
            return Err(CommandError::InvalidArgument {
                command: command.to_string(),
                message: format!("a split view holds at most {MAX_SPLIT_PANES} tabs"),
            });
        }

        let events = {
            let mut state = self.lock();
            if state.model.tab(tab_id).is_none() {
                return Err(not_found(command, &format!("tab {}", tab_id.0)));
            }
            let mut events = detach_from_groups(&mut state, &[tab_id], Some(group.id));
            if let Some(existing) = state.model.split_groups.iter_mut().find(|g| g.id == group.id) {
                let mut tree = split::effective_group_tree(existing).unwrap_or_else(|| {
                    split::build_tree(existing.direction, &existing.tab_ids, &existing.ratios).unwrap()
                });
                if tree.leaves().contains(&tab_id) {
                    split::remove_leaf(&mut tree, tab_id);
                }
                split::split_into_leaf(&mut tree, target, tab_id, zone, 0.5);
                split::sync_group_from_tree(existing, tree);
                existing.zoomed_tab = None;
                let updated = existing.clone();
                if let Some(tab) = state.model.tabs.iter_mut().find(|t| t.id == tab_id) {
                    tab.split_group_id = Some(group.id);
                }
                events.push(Event::SplitGroupUpdated { group: updated });
            }
            events
        };
        self.publish_all(events);
        Ok(())
    }

    /// Makes `tab_ids` one group (reusing `reuse` as its id when given) and takes them out of every other group.
    pub(super) fn split_tabs(
        &self,
        command: &str,
        tab_ids: Vec<TabId>,
        direction: SplitDirection,
        reuse: Option<SplitGroupId>,
    ) -> CommandResult {
        let mut unique = Vec::new();
        for id in tab_ids {
            if !unique.contains(&id) {
                unique.push(id);
            }
        }
        if unique.len() < 2 {
            return Err(CommandError::InvalidArgument {
                command: command.to_string(),
                message: "a split view needs at least two tabs".to_string(),
            });
        }
        if unique.len() > MAX_SPLIT_PANES {
            self.show_toast(toasts::messages::SPLIT_VIEW_LIMIT.to_string(), None, None);
            return Err(CommandError::InvalidArgument {
                command: command.to_string(),
                message: format!("a split view holds at most {MAX_SPLIT_PANES} tabs"),
            });
        }

        let events = {
            let mut state = self.lock();
            if let Some(missing) = unique.iter().find(|id| state.model.tab(**id).is_none()) {
                return Err(not_found(command, &format!("tab {}", missing.0)));
            }
            let id = reuse.unwrap_or_else(|| {
                let id = SplitGroupId(state.next_split_id);
                state.next_split_id += 1;
                id
            });
            let mut events = detach_from_groups(&mut state, &unique, Some(id));
            let space_id = state
                .model
                .tab(unique[0])
                .and_then(|tab| tab.space_id)
                .or(state.model.active_space)
                .unwrap_or(SpaceId(1));
            let ratios = split::default_ratios(direction, unique.len());
            let tree = split::build_tree(direction, &unique, &ratios);
            let group = SplitGroup {
                id,
                space_id,
                direction,
                ratios,
                tab_ids: unique.clone(),
                tree,
                zoomed_tab: None,
            };
            for tab in &mut state.model.tabs {
                if unique.contains(&tab.id) {
                    tab.split_group_id = Some(id);
                }
            }
            match state.model.split_groups.iter_mut().find(|existing| existing.id == id) {
                Some(existing) => *existing = group.clone(),
                None => state.model.split_groups.push(group.clone()),
            }
            events.push(Event::SplitGroupUpdated { group });
            events
        };
        self.publish_all(events);
        Ok(())
    }

    fn update_group(
        &self,
        command: &str,
        group_id: Option<SplitGroupId>,
        change: impl FnOnce(&mut SplitGroup),
    ) -> CommandResult {
        let group = {
            let mut state = self.lock();
            let group_id = group_id
                .or_else(|| state.model.active_split_group().map(|group| group.id))
                .ok_or_else(|| not_found(command, "split group"))?;
            let group = state
                .model
                .split_groups
                .iter_mut()
                .find(|group| group.id == group_id)
                .ok_or_else(|| not_found(command, &format!("split group {}", group_id.0)))?;
            change(group);
            group.clone()
        };
        self.bus.publish(Event::SplitGroupUpdated { group });
        Ok(())
    }

    /// Publishes the shown Glance and every open one.
    pub(super) fn publish_glances(&self, transition: GlanceTransition) {
        // NB: The transition is kept in the core's model: views replace their copy of the model on events such as
        //     `TabClosed`, which would drop a transition only their copy had, and Glance would stay on screen.
        let (glance, glances, seq) = {
            let mut state = self.lock();
            let seq = state.model.glance_transition.map_or(0, |(seq, _)| seq) + 1;
            state.model.glance_transition = Some((seq, transition));
            (state.model.glance.clone(), state.model.glances.clone(), seq)
        };
        self.bus.publish(Event::GlanceChanged {
            glance,
            glances,
            transition,
            seq,
        });
    }

    /// Whether a page `opener` opens in a new tab may go to Glance (`shouldOpenTabInGlance`): its opener is a pinned
    /// tab or an Essential with no Glance of its own, and Glance is on. The address decides the rest, see
    /// [`Self::await_glance_url`].
    pub fn opener_opens_in_glance(&self, opener: TabId) -> bool {
        let state = self.lock();
        state.model.settings.glance_enabled
            && state
                .model
                .tab(opener)
                .is_some_and(|tab| matches!(tab.kind, TabKind::Pinned | TabKind::Essential))
            && !state.model.is_glance_tab(opener)
            && state.model.glance_of(opener).is_none()
    }

    /// Holds `tab_id`, which `opener` opened, until its address comes: a page of another site becomes `opener`'s
    /// Glance, any other is shown as a tab when `activate` is set.
    pub fn await_glance_url(&self, tab_id: TabId, opener: TabId, activate: bool) {
        self.lock().glance_candidates.insert(tab_id, (opener, activate));
    }

    pub(super) fn settle_glance_candidate(&self, tab_id: TabId, url: &str) {
        if url.is_empty() || url == "about:blank" {
            return;
        }
        let (opener, activate, differ) = {
            let mut state = self.lock();
            let Some((opener, activate)) = state.glance_candidates.remove(&tab_id) else {
                return;
            };
            let opener_url = state.model.tab(opener).map(|tab| tab.url.clone());
            let differ = opener_url.is_some_and(|opener_url| glance_domains_differ(&opener_url, url))
                && state.model.glance_of(opener).is_none();
            (opener, activate, differ)
        };
        let tab_source = self.current_tab_source();
        if !differ {
            if activate {
                let _ = self.activate(tab_id, tab_source.as_ref());
            }
            return;
        }
        let glance = {
            let state = self.lock();
            Glance {
                tab_id,
                parent_tab_id: Some(opener),
                origin: state.glance_link_boxes.get(&opener).copied(),
                confirming: false,
            }
        };
        let prev_effective = self.effective_keyed_tab();
        let opener_active = {
            let mut state = self.lock();
            state.model.glances.push(glance.clone());
            let opener_active = state.model.active_tab == Some(opener);
            if opener_active {
                state.model.glance = Some(glance);
            }
            opener_active
        };
        self.publish_glances(GlanceTransition::Opened);
        self.on_effective_page_changed(prev_effective);
        if !opener_active {
            let _ = self.activate(opener, tab_source.as_ref());
        }
    }

    /// Records the box of the element last pressed on `tab_id`'s page, for a Glance opened from its menu.
    pub fn record_glance_link_box(&self, tab_id: TabId, origin: GlanceOrigin) {
        self.lock().glance_link_boxes.insert(tab_id, origin);
    }

    fn set_glance_confirming(&self, confirming: bool) {
        {
            let mut state = self.lock();
            let Some(glance) = state.model.glance.as_mut() else {
                return;
            };
            if glance.confirming == confirming {
                return;
            }
            glance.confirming = confirming;
            let tab_id = glance.tab_id;
            for each in &mut state.model.glances {
                if each.tab_id == tab_id {
                    each.confirming = confirming;
                }
            }
        }
        self.publish_glances(GlanceTransition::Updated);
    }

    /// Removes the shown Glance, whose tab stays open, and publishes why.
    fn take_glance(&self, transition: GlanceTransition) -> Option<Glance> {
        let prev_effective = self.effective_keyed_tab();
        let glance = {
            let mut state = self.lock();
            let glance = state.model.glance.take()?;
            state.model.glances.retain(|each| each.tab_id != glance.tab_id);
            glance
        };
        self.publish_glances(transition);
        self.on_effective_page_changed(prev_effective);
        Some(glance)
    }

    fn close_glance(&self, tab_source: Option<&Arc<dyn TabSource>>) -> CommandResult {
        let Some(glance) = self.take_glance(GlanceTransition::Closed) else {
            return Ok(());
        };
        self.on_tab_removed_for_fullscreen(glance.tab_id);
        match tab_source {
            Some(source) => source.close_tab(glance.tab_id, true),
            None => self.handle_stub_tab_close(glance.tab_id),
        }
    }
}

/// Takes `tab_ids` out of every group except `keep`, preserving remaining panes' relative shares (`WIN-17`).
/// Groups left with fewer than two tabs are dissolved.
pub(super) fn detach_from_groups(state: &mut StubState, tab_ids: &[TabId], keep: Option<SplitGroupId>) -> Vec<Event> {
    let mut events = Vec::new();
    let mut emptied = Vec::new();
    for group in &mut state.model.split_groups {
        if Some(group.id) == keep || !group.tab_ids.iter().any(|id| tab_ids.contains(id)) {
            continue;
        }
        let mut tree = split::effective_group_tree(group);
        group.tab_ids.retain(|id| !tab_ids.contains(id));
        if group.tab_ids.len() < 2 {
            emptied.push(group.id);
        } else {
            if let Some(ref mut t) = tree {
                for &rm_id in tab_ids {
                    split::remove_leaf(t, rm_id);
                }
            }
            if let Some(t) = tree {
                split::sync_group_from_tree(group, t);
            } else {
                group.ratios = split::default_ratios(group.direction, group.tab_ids.len());
            }
            if group.zoomed_tab.is_some_and(|z| tab_ids.contains(&z)) {
                group.zoomed_tab = None;
            }
            events.push(Event::SplitGroupUpdated { group: group.clone() });
        }
    }
    for tab in &mut state.model.tabs {
        if tab_ids.contains(&tab.id) && tab.split_group_id != keep {
            tab.split_group_id = None;
        }
    }
    for group_id in emptied {
        if let Some(event) = remove_group(state, group_id) {
            events.push(event);
        }
    }
    events
}

fn remove_group(state: &mut StubState, group_id: SplitGroupId) -> Option<Event> {
    let before = state.model.split_groups.len();
    state.model.split_groups.retain(|group| group.id != group_id);
    if state.model.split_groups.len() == before {
        return None;
    }
    for tab in &mut state.model.tabs {
        if tab.split_group_id == Some(group_id) {
            tab.split_group_id = None;
        }
    }
    Some(Event::SplitGroupRemoved { group_id })
}

/// Whether `target` is on another site than `opener_url`, for a pinned tab's link to open in Glance
/// (`tabDomainsDiffer`): always from an `about:` page, never to anything but an `http`, `https` or `file` address.
fn glance_domains_differ(opener_url: &str, target: &str) -> bool {
    if opener_url.starts_with("about:") {
        return true;
    }
    if !(target.starts_with("http") || target.starts_with("file")) {
        return false;
    }
    match (
        crate::space_routing::extract_host(opener_url),
        crate::space_routing::extract_host(target),
    ) {
        (Some(opener_host), Some(target_host)) => opener_host != target_host,
        _ => true,
    }
}

fn not_found(command: &str, target: &str) -> CommandError {
    CommandError::TargetNotFound {
        command: command.to_string(),
        target: target.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use crate::BrowserCore;
    use crate::commands::Command;
    use crate::model::{CompactHide, SidebarSide, SplitDirection, TabId};
    use crate::split::{DropZone, GlanceOrigin};
    use crate::stub::StubBackend;

    fn core_with_tabs(count: usize) -> (StubBackend, Vec<TabId>) {
        let core = StubBackend::new_for_external_tabs();
        for _ in 0..count {
            core.invoke(Command::TabNew {
                url: Some("https://example.org/".to_string()),
                after: None,
                activate: true,
            })
            .unwrap();
        }
        let ids = core.model().tabs.iter().map(|tab| tab.id).collect();
        (core, ids)
    }

    #[test]
    fn splitting_tabs_makes_one_group() {
        let (core, ids) = core_with_tabs(3);
        core.invoke(Command::SplitTabs {
            tab_ids: vec![ids[0], ids[1]],
            direction: SplitDirection::Horizontal,
        })
        .unwrap();
        let model = core.model();
        assert_eq!(model.split_groups.len(), 1);
        assert_eq!(
            model.split_group_for_tab(ids[1]).map(|g| g.tab_ids.clone()),
            Some(vec![ids[0], ids[1]])
        );
        assert!(model.tab(ids[0]).unwrap().split_group_id.is_some());
    }

    #[test]
    fn splitting_other_tabs_shows_them_and_keeps_the_current_one_when_it_is_split() {
        let (core, ids) = core_with_tabs(4);
        let split = |a: usize, b: usize| {
            core.invoke(Command::SplitTabs {
                tab_ids: vec![ids[a], ids[b]],
                direction: SplitDirection::Horizontal,
            })
            .unwrap();
        };
        core.invoke(Command::TabActivate { tab_id: ids[1] }).unwrap();
        split(0, 1);
        assert_eq!(core.model().active_tab, Some(ids[1]));
        split(2, 3);
        assert_eq!(core.model().active_tab, Some(ids[2]));
    }

    #[test]
    fn a_tab_leaves_its_old_group_when_split_again() {
        let (core, ids) = core_with_tabs(4);
        core.invoke(Command::SplitTabs {
            tab_ids: vec![ids[0], ids[1]],
            direction: SplitDirection::Horizontal,
        })
        .unwrap();
        core.invoke(Command::SplitTabs {
            tab_ids: vec![ids[1], ids[2]],
            direction: SplitDirection::Vertical,
        })
        .unwrap();
        let model = core.model();
        assert_eq!(
            model.split_groups.len(),
            1,
            "the first group dissolved when left with one tab"
        );
        assert!(model.split_group_for_tab(ids[0]).is_none());
        assert!(model.tab(ids[0]).unwrap().split_group_id.is_none());
    }

    #[test]
    fn dropping_on_a_grouped_pane_joins_the_group_as_a_grid() {
        let (core, ids) = core_with_tabs(3);
        core.invoke(Command::SplitTabs {
            tab_ids: vec![ids[0], ids[1]],
            direction: SplitDirection::Horizontal,
        })
        .unwrap();
        core.invoke(Command::SplitDrop {
            tab_id: ids[2],
            target_tab_id: ids[0],
            zone: DropZone::Left,
        })
        .unwrap();
        let model = core.model();
        let group = model.split_group_for_tab(ids[2]).unwrap();
        assert_eq!(group.tab_ids, vec![ids[2], ids[0], ids[1]]);
        assert_eq!(group.direction, SplitDirection::Horizontal);
        assert_eq!(model.active_tab, Some(ids[2]));
    }

    #[test]
    fn dropping_a_pane_on_its_neighbour_moves_it_to_that_side() {
        let (core, ids) = core_with_tabs(2);
        core.invoke(Command::SplitTabs {
            tab_ids: ids.clone(),
            direction: SplitDirection::Horizontal,
        })
        .unwrap();
        core.invoke(Command::SplitDrop {
            tab_id: ids[0],
            target_tab_id: ids[1],
            zone: DropZone::Bottom,
        })
        .unwrap();
        let model = core.model();
        assert_eq!(model.split_groups.len(), 1);
        assert_eq!(model.split_groups[0].tab_ids, vec![ids[1], ids[0]]);
        assert_eq!(model.split_groups[0].direction, SplitDirection::Vertical);
    }

    #[test]
    fn a_group_holds_at_most_four_tabs() {
        let (core, ids) = core_with_tabs(5);
        assert!(
            core.invoke(Command::SplitTabs {
                tab_ids: ids.clone(),
                direction: SplitDirection::Grid,
            })
            .is_err()
        );
        assert!(core.model().split_groups.is_empty());
        assert_eq!(core.model().toasts.len(), 1, "the limit shows Zen's toast");
    }

    #[test]
    fn closing_a_tab_shrinks_or_dissolves_its_group() {
        let (core, ids) = core_with_tabs(3);
        core.invoke(Command::SplitTabs {
            tab_ids: ids.clone(),
            direction: SplitDirection::Grid,
        })
        .unwrap();
        core.invoke(Command::TabClose {
            tab_id: Some(ids[2]),
            force: true,
        })
        .unwrap();
        assert_eq!(core.model().split_groups[0].tab_ids.len(), 2);
        assert_eq!(
            core.model().split_groups[0].ratios,
            vec![0.5, 0.5],
            "a two-pane grid lays out side by side"
        );
        core.invoke(Command::TabClose {
            tab_id: Some(ids[1]),
            force: true,
        })
        .unwrap();
        assert!(core.model().split_groups.is_empty());
    }

    #[test]
    fn resize_and_layout_change_the_active_group() {
        let (core, ids) = core_with_tabs(2);
        core.invoke(Command::SplitTabs {
            tab_ids: ids.clone(),
            direction: SplitDirection::Horizontal,
        })
        .unwrap();
        let group_id = core.model().split_groups[0].id;
        core.invoke(Command::SplitResize {
            group_id,
            ratios: vec![3.0, 1.0],
        })
        .unwrap();
        assert_eq!(core.model().split_groups[0].ratios, vec![0.75, 0.25]);
        core.invoke(Command::SplitSetLayout {
            group_id: None,
            direction: SplitDirection::Vertical,
        })
        .unwrap();
        assert_eq!(core.model().split_groups[0].direction, SplitDirection::Vertical);
        assert_eq!(core.model().split_groups[0].ratios, vec![0.5, 0.5]);
        core.invoke(Command::SplitUnsplit { group_id: None }).unwrap();
        assert!(core.model().split_groups.is_empty());
    }

    #[test]
    fn new_empty_split_opens_a_tab_beside_the_active_one() {
        let (core, ids) = core_with_tabs(1);
        core.invoke(Command::SplitNewEmpty).unwrap();
        let model = core.model();
        let group = model.split_group_for_tab(ids[0]).unwrap();
        assert_eq!(group.tab_ids.len(), 2);
        assert_eq!(model.active_tab, Some(group.tab_ids[1]));
    }

    #[test]
    fn glance_opens_a_hidden_tab_and_expands_into_a_normal_one() {
        let (core, ids) = core_with_tabs(1);
        core.invoke(Command::GlanceOpen {
            url: "https://example.org/glance".to_string(),
            parent_tab_id: None,
            origin: Some(GlanceOrigin::point(0.5, 0.25)),
        })
        .unwrap();
        let model = core.model();
        let glance = model.glance.clone().unwrap();
        assert_eq!(glance.parent_tab_id, Some(ids[0]));
        assert_eq!(model.active_tab, Some(ids[0]), "Glance does not switch tabs");
        let space = model.active_space.unwrap();
        assert!(
            !model
                .normal_tabs_in_space(space)
                .iter()
                .any(|tab| tab.id == glance.tab_id)
        );

        core.invoke(Command::GlanceExpand).unwrap();
        let model = core.model();
        assert!(model.glance.is_none());
        assert_eq!(model.active_tab, Some(glance.tab_id));
        assert!(
            model
                .normal_tabs_in_space(space)
                .iter()
                .any(|tab| tab.id == glance.tab_id)
        );
    }

    #[test]
    fn glance_close_closes_its_tab_and_split_joins_the_parent() {
        let (core, ids) = core_with_tabs(1);
        let open = || {
            core.invoke(Command::GlanceOpen {
                url: "https://example.org/glance".to_string(),
                parent_tab_id: Some(ids[0]),
                origin: None,
            })
            .unwrap();
            core.model().glance.unwrap().tab_id
        };
        let first = open();
        core.invoke(Command::GlanceClose { has_focused: false }).unwrap();
        assert!(core.model().tab(first).is_none());
        assert!(core.model().glances.is_empty());

        // The default sidebar is on the right, so the Glance goes on the left (`splitGlance`).
        let second = open();
        core.invoke(Command::GlanceSplit).unwrap();
        let model = core.model();
        assert_eq!(
            model.split_group_for_tab(ids[0]).map(|g| g.tab_ids.clone()),
            Some(vec![second, ids[0]])
        );
        // As in Zen, the Glance commands do nothing when there is no Glance.
        assert!(core.invoke(Command::GlanceClose { has_focused: false }).is_ok());
        assert!(core.invoke(Command::GlanceExpand).is_ok());
    }

    #[test]
    fn glance_transitions_survive_a_replaced_model() {
        let (core, ids) = core_with_tabs(1);
        core.invoke(Command::GlanceOpen {
            url: "https://example.org/glance".to_string(),
            parent_tab_id: Some(ids[0]),
            origin: None,
        })
        .unwrap();
        let (opened_seq, _) = core.model().glance_transition.unwrap();

        // Closing also closes the tab, after which a window's view takes the core's model again.
        core.invoke(Command::GlanceClose { has_focused: false }).unwrap();
        let (seq, transition) = core.model().glance_transition.unwrap();
        assert_eq!(transition, crate::split::GlanceTransition::Closed);
        assert!(seq > opened_seq);
    }

    #[test]
    fn glance_splits_away_from_a_left_sidebar() {
        let (core, ids) = core_with_tabs(1);
        core.lock().model.layout.sidebar_side = SidebarSide::Left;
        core.invoke(Command::GlanceOpen {
            url: "https://example.org/glance".to_string(),
            parent_tab_id: Some(ids[0]),
            origin: None,
        })
        .unwrap();
        let glance = core.model().glance.unwrap().tab_id;
        core.invoke(Command::GlanceSplit).unwrap();
        assert_eq!(
            core.model().split_group_for_tab(ids[0]).map(|g| g.tab_ids.clone()),
            Some(vec![ids[0], glance])
        );
    }

    #[test]
    fn each_tab_keeps_its_glance_while_another_is_shown() {
        let (core, ids) = core_with_tabs(2);
        core.invoke(Command::TabActivate { tab_id: ids[0] }).unwrap();
        core.invoke(Command::GlanceOpen {
            url: "https://example.org/a".to_string(),
            parent_tab_id: None,
            origin: None,
        })
        .unwrap();
        let glance = core.model().glance.unwrap();
        assert_eq!(glance.parent_tab_id, Some(ids[0]));

        // Another link while it is shown opens nothing (Zen's `openGlance`).
        core.invoke(Command::GlanceOpen {
            url: "https://example.org/b".to_string(),
            parent_tab_id: Some(glance.tab_id),
            origin: None,
        })
        .unwrap();
        assert_eq!(core.model().glances.len(), 1);

        // Showing another tab hides it, and it stays open, out of the sidebar's lists.
        core.invoke(Command::TabActivate { tab_id: ids[1] }).unwrap();
        let model = core.model();
        assert!(model.glance.is_none());
        assert_eq!(model.glances.len(), 1);
        assert!(model.tab(glance.tab_id).is_some());
        assert!(model.is_glance_tab(glance.tab_id));
        assert_eq!(model.effective_keyed_tab(), Some(ids[1]));

        // Back on its parent, it shows again; activating the Glance page itself shows its parent.
        core.invoke(Command::TabActivate { tab_id: ids[0] }).unwrap();
        assert_eq!(core.model().glance.as_ref().map(|g| g.tab_id), Some(glance.tab_id));
        core.invoke(Command::TabActivate { tab_id: ids[1] }).unwrap();
        core.invoke(Command::TabActivate { tab_id: glance.tab_id }).unwrap();
        let model = core.model();
        assert_eq!(model.active_tab, Some(ids[0]));
        assert_eq!(model.effective_keyed_tab(), Some(glance.tab_id));
    }

    #[test]
    fn closing_the_tab_closes_the_shown_glance_and_a_parent_takes_its_glance_along() {
        let (core, ids) = core_with_tabs(2);
        core.invoke(Command::TabActivate { tab_id: ids[0] }).unwrap();
        let open = || {
            core.invoke(Command::GlanceOpen {
                url: "https://example.org/glance".to_string(),
                parent_tab_id: None,
                origin: None,
            })
            .unwrap();
            core.model().glance.unwrap().tab_id
        };
        // Ctrl+W closes the Glance in front, not its parent (`manageTabClose`).
        let glance = open();
        core.invoke(Command::TabClose {
            tab_id: None,
            force: false,
        })
        .unwrap();
        let model = core.model();
        assert!(model.tab(glance).is_none());
        assert!(model.tab(ids[0]).is_some());
        assert_eq!(model.active_tab, Some(ids[0]));

        // Closing a parent closes its Glance too, and the next tab is never a Glance page.
        let glance = open();
        core.invoke(Command::TabClose {
            tab_id: Some(ids[0]),
            force: false,
        })
        .unwrap();
        let model = core.model();
        assert!(model.tab(ids[0]).is_none());
        assert!(model.tab(glance).is_none());
        assert!(model.glances.is_empty() && model.glance.is_none());
        assert_eq!(model.active_tab, Some(ids[1]));
    }

    #[test]
    fn escape_from_a_field_asks_before_closing() {
        let (core, ids) = core_with_tabs(1);
        core.invoke(Command::GlanceOpen {
            url: "https://example.org/glance".to_string(),
            parent_tab_id: Some(ids[0]),
            origin: None,
        })
        .unwrap();
        let glance = core.model().glance.unwrap().tab_id;
        core.invoke(Command::GlanceClose { has_focused: true }).unwrap();
        assert!(core.model().glance.as_ref().is_some_and(|g| g.confirming));
        core.invoke(Command::GlanceCancelConfirm).unwrap();
        assert!(core.model().glance.as_ref().is_some_and(|g| !g.confirming));

        core.invoke(Command::GlanceClose { has_focused: true }).unwrap();
        core.invoke(Command::GlanceClose { has_focused: true }).unwrap();
        assert!(core.model().glance.is_none());
        assert!(core.model().tab(glance).is_none());

        // In vim mode, the `<Esc>` that reaches Glance already left the field: it closes at once.
        core.lock().model.vim_mode_enabled = true;
        core.invoke(Command::GlanceOpen {
            url: "https://example.org/glance".to_string(),
            parent_tab_id: Some(ids[0]),
            origin: None,
        })
        .unwrap();
        core.invoke(Command::GlanceClose { has_focused: true }).unwrap();
        assert!(core.model().glance.is_none());
    }

    #[test]
    fn a_pinned_tab_opens_other_sites_in_glance() {
        use crate::model::TabKind;
        use crate::tab_source::TabUpdate;
        let (core, ids) = core_with_tabs(3);
        core.invoke(Command::TabActivate { tab_id: ids[0] }).unwrap();
        core.lock().model.tabs.iter_mut().find(|t| t.id == ids[0]).unwrap().kind = TabKind::Pinned;
        assert!(core.opener_opens_in_glance(ids[0]));
        assert!(!core.opener_opens_in_glance(ids[1]), "only pinned tabs and Essentials");

        // Same site: an ordinary tab.
        core.await_glance_url(ids[1], ids[0], false);
        core.feed_tab_updated(
            ids[1],
            TabUpdate {
                url: Some("https://example.org/same".to_string()),
                ..Default::default()
            },
        );
        assert!(core.model().glances.is_empty());

        // Another site: the pinned tab's Glance.
        core.await_glance_url(ids[2], ids[0], true);
        core.feed_tab_updated(
            ids[2],
            TabUpdate {
                url: Some("https://other.example/".to_string()),
                ..Default::default()
            },
        );
        let model = core.model();
        assert_eq!(model.glance.as_ref().map(|g| g.tab_id), Some(ids[2]));
        assert_eq!(model.active_tab, Some(ids[0]));
        assert!(!core.opener_opens_in_glance(ids[0]), "one Glance at a time");
    }

    #[test]
    fn a_glance_from_a_menu_grows_out_of_the_last_link_pressed() {
        let (core, ids) = core_with_tabs(1);
        let link = GlanceOrigin {
            x: 0.1,
            y: 0.2,
            width: 0.3,
            height: 0.05,
        };
        core.record_glance_link_box(ids[0], link);
        core.invoke(Command::GlanceOpen {
            url: "https://example.org/glance".to_string(),
            parent_tab_id: Some(ids[0]),
            origin: None,
        })
        .unwrap();
        assert_eq!(core.model().glance.unwrap().origin, Some(link));
    }

    #[test]
    fn toasts_show_and_dismiss() {
        let core = StubBackend::new();
        core.invoke(Command::ToastShow {
            message: "Hello".to_string(),
            timeout_ms: None,
            action_label: Some("Undo".to_string()),
            action_command: Some("tab.reopen_closed".to_string()),
        })
        .unwrap();
        let toast = core.model().toasts[0].clone();
        assert_eq!(toast.timeout_ms, crate::toasts::DEFAULT_TOAST_TIMEOUT_MS);
        assert_eq!(toast.action.unwrap().label, "Undo");
        core.invoke(Command::ToastDismiss { toast_id: toast.id }).unwrap();
        assert!(core.model().toasts.is_empty());
    }

    #[test]
    fn copying_the_url_shows_zens_toast() {
        let core = StubBackend::new();
        core.invoke(Command::AddressBarCopyCurrentUrl).unwrap();
        assert_eq!(
            core.model().toasts.last().map(|t| t.message.clone()),
            Some(crate::toasts::messages::COPIED_CURRENT_URL.to_string())
        );
    }

    #[test]
    fn media_controls_change_the_session() {
        let (core, _) = core_with_tabs(2);
        core.invoke(Command::DebugSampleMedia).unwrap();
        let session = core.model().media_sessions[0].clone();
        assert_ne!(Some(session.tab_id), core.model().active_tab);
        let control = |control| {
            core.invoke(Command::MediaSessionControl {
                session_id: session.id,
                control,
            })
            .unwrap()
        };
        control(crate::media::MediaControl::TogglePlay);
        control(crate::media::MediaControl::ToggleMute);
        let updated = core.model().media_sessions[0].clone();
        assert!(!updated.is_playing && updated.is_muted);
        control(crate::media::MediaControl::Focus);
        assert_eq!(core.model().active_tab, Some(session.tab_id));
    }

    #[test]
    fn compact_mode_settings_round_trip() {
        let core = StubBackend::new();
        core.invoke(Command::LayoutToggleCompactMode).unwrap();
        core.invoke(Command::LayoutSetCompactHide {
            hide: CompactHide::Toolbar,
        })
        .unwrap();
        // In Single Toolbar layout there is no top toolbar, so compact mode still hides the sidebar.
        let single_layout = core.model().layout;
        assert!(
            single_layout.compact_mode
                && single_layout.compact_hides_sidebar()
                && !single_layout.compact_hides_toolbar()
        );

        // Switching to Multiple Toolbars lets CompactHide::Toolbar hide only the top toolbar.
        core.invoke(Command::LayoutSetToolbarLayout {
            layout: crate::model::ToolbarLayout::Multiple,
        })
        .unwrap();
        let multi_layout = core.model().layout;
        assert!(
            multi_layout.compact_mode && multi_layout.compact_hides_toolbar() && !multi_layout.compact_hides_sidebar()
        );
    }

    #[test]
    fn background_tab_in_compact_mode_shows_toast() {
        let core = StubBackend::new();
        core.invoke(Command::LayoutToggleCompactMode).unwrap();
        core.invoke(Command::TabNew {
            url: Some("https://example.org/bg".to_string()),
            after: None,
            activate: false,
        })
        .unwrap();
        let toasts = core.model().toasts;
        assert_eq!(
            toasts.last().map(|t| t.message.as_str()),
            Some(crate::toasts::messages::BACKGROUND_TAB_OPENED)
        );
        assert_eq!(
            toasts
                .last()
                .and_then(|t| t.action.as_ref())
                .map(|a| a.command.as_str()),
            Some("tab.activate")
        );
    }

    #[test]
    fn sample_download_is_published() {
        let core = StubBackend::new();
        let subscription = core.subscribe();
        core.invoke(Command::DebugSampleDownload).unwrap();
        let mut saw_start = false;
        while let Ok(event) = subscription.try_recv() {
            saw_start |= matches!(event, crate::events::Event::DownloadStarted { .. });
        }
        assert!(saw_start);
    }
}
