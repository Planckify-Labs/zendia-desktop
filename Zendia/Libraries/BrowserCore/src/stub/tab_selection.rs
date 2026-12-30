/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Tab actions that take several tabs: what the tab menu does to every selected tab, and its rows for closing the
//! other tabs, moving tabs and selecting them.

use super::{InvokingWindowScope, StubBackend, loaded_list_tab, page_layouts};
use crate::BrowserCore;
use crate::commands::{Command, CommandError, CommandResult};
use crate::events::{Event, ViewRequest};
use crate::model::{Bookmark, BookmarkId, SpaceId, TabId, TabKind, TabMoveTarget};
use crate::tab_source::TabSource;
use crate::windows::WindowKind;
use std::sync::Arc;

impl StubBackend {
    /// `tab_ids` as they are, or the active tab when there are none.
    fn tabs_or_active(&self, command: &str, tab_ids: Vec<TabId>) -> Result<Vec<TabId>, CommandError> {
        if tab_ids.is_empty() {
            return Ok(vec![self.resolve_target_tab(None, command)?]);
        }
        for tab_id in &tab_ids {
            self.resolve_target_tab(Some(*tab_id), command)?;
        }
        Ok(tab_ids)
    }

    fn show_tab(&self, tab_id: TabId, tab_source: Option<&Arc<dyn TabSource>>) -> CommandResult {
        match tab_source {
            Some(source) => source.activate_tab(tab_id),
            None => {
                self.feed_tab_activated(Some(tab_id));
                Ok(())
            }
        }
    }

    /// Before `leaving` tabs close or go elsewhere one by one: when the tab on screen is one of them, shows a loaded tab
    /// that stays, so the window does not step through the others on their way out.
    pub(super) fn show_a_tab_that_stays(&self, leaving: &[TabId], tab_source: Option<&Arc<dyn TabSource>>) {
        let next = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let model = &state.model;
            let window_id = Self::resolve_window_locked(model);
            let Some(window) = model.window(window_id) else {
                return;
            };
            let Some(active) = window.active_tab.filter(|id| leaving.contains(id)) else {
                return;
            };
            let split_pane = model.split_group_for_tab(active).and_then(|group| {
                group
                    .tab_ids
                    .iter()
                    .copied()
                    .find(|id| !leaving.contains(id) && !model.is_tab_unloaded(*id))
            });
            split_pane
                .or_else(|| loaded_list_tab(model, &state.vim.tab_recency, window_id, window.active_space, leaving))
        };
        if let Some(next) = next {
            let _ = self.show_tab(next, tab_source);
        }
    }

    pub(super) fn handle_tab_close_others(
        &self,
        keep: Vec<TabId>,
        tab_source: Option<&Arc<dyn TabSource>>,
    ) -> CommandResult {
        let (to_close, show) = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let model = &state.model;
            let window_id = Self::resolve_window_locked(model);
            let active = model.window(window_id).and_then(|window| window.active_tab);
            let keep = if keep.is_empty() {
                active.into_iter().collect()
            } else {
                keep
            };
            if keep.is_empty() {
                return Ok(());
            }
            let to_close = model.other_closable_tabs(&keep, window_id);
            let show = active
                .filter(|id| to_close.contains(id))
                .and_then(|_| keep.iter().copied().find(|id| !model.is_tab_unloaded(*id)));
            (to_close, show)
        };
        if let Some(show) = show {
            self.show_tab(show, tab_source)?;
        }
        self.handle_tab_close_multiple(to_close, tab_source)
    }

    pub(super) fn handle_tabs_each(
        &self,
        tab_ids: Vec<TabId>,
        commands: Vec<Command>,
        tab_source: Option<&Arc<dyn TabSource>>,
    ) -> CommandResult {
        if commands
            .iter()
            .any(|command| matches!(command, Command::TabUnload { .. } | Command::TabMoveToSpace { .. }))
        {
            self.show_a_tab_that_stays(&tab_ids, tab_source);
        }
        // One tab that refuses does not stop the others.
        let mut result = Ok(());
        for command in commands {
            let done = self.invoke(command);
            if result.is_ok() {
                result = done;
            }
        }
        result
    }

    pub(super) fn handle_tab_select_all(&self) -> CommandResult {
        let tab_ids = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let window_id = Self::resolve_window_locked(&state.model);
            let model = state.model.project_for_window(window_id);
            model
                .active_space
                .map(|space_id| model.ordered_vertical_tab_ids_in_space(space_id))
                .unwrap_or_default()
        };
        self.request_view(ViewRequest::TabSelect { tab_ids });
        Ok(())
    }

    pub(super) fn handle_tabs_bookmark(&self, tab_ids: Vec<TabId>) -> CommandResult {
        let tab_ids = self.tabs_or_active("tab.bookmark", tab_ids)?;
        let now = crate::history::current_unix_secs();
        let urls = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let mut urls = Vec::new();
            for tab_id in tab_ids {
                let Some(tab) = state.model.tab(tab_id).cloned() else {
                    continue;
                };
                if state.model.is_url_bookmarked(&tab.url) {
                    continue;
                }
                let id = BookmarkId(state.model.bookmarks.iter().map(|b| b.id.0).max().unwrap_or(0) + 1);
                state.model.bookmarks.push(Bookmark {
                    id,
                    url: tab.url.clone(),
                    title: tab.display_title(),
                    favicon: tab.favicon.clone(),
                    folder: Some("Bookmarks Toolbar".to_string()),
                    created_at_unix: now,
                    folder_id: crate::model::BOOKMARKS_TOOLBAR,
                    spaces: Vec::new(),
                });
                state.sync_ids.mark_bookmark_changed(id);
                urls.push(tab.url);
            }
            urls
        };
        if !urls.is_empty() {
            self.publish_bookmarks(&urls, false);
            let count = urls.len();
            let plural = if count == 1 { "bookmark" } else { "bookmarks" };
            self.show_toast(format!("{count} {plural} added"), None, None);
        }
        Ok(())
    }

    /// Moves each tab to the start or the end of the section it is in, keeping the order they have now.
    pub(super) fn handle_tabs_move_to_edge(&self, command: &str, tab_ids: Vec<TabId>, start: bool) -> CommandResult {
        let mut tab_ids = self.tabs_or_active(command, tab_ids)?;
        if start {
            tab_ids.reverse();
        }
        let index = if start { 0 } else { usize::MAX };
        for tab_id in tab_ids {
            let target = {
                let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                let Some(tab) = state.model.tab(tab_id) else {
                    continue;
                };
                match (tab.kind, tab.folder_id) {
                    (TabKind::Essential, _) => TabMoveTarget::Essential { index },
                    (_, Some(folder_id)) => TabMoveTarget::Folder { folder_id, index },
                    (TabKind::Pinned, None) => TabMoveTarget::Pinned {
                        space_id: tab.space_id,
                        index,
                    },
                    (TabKind::Normal, None) => TabMoveTarget::Normal {
                        space_id: tab.space_id,
                        index,
                    },
                    (TabKind::Background, None) => continue,
                }
            };
            self.handle_tab_move(tab_id, target)?;
        }
        Ok(())
    }

    /// Moves tabs to one new window of the same kind as theirs, and shows the first of them there. Pinned tabs and
    /// Essentials are in every normal window, so the new window shows them without taking them from the others.
    pub(super) fn handle_tabs_move_to_new_window(
        &self,
        command: &str,
        tab_ids: Vec<TabId>,
        tab_source: Option<&Arc<dyn TabSource>>,
    ) -> CommandResult {
        let tab_ids = self.tabs_or_active(command, tab_ids)?;
        let first = tab_ids[0];
        let (window, spaces, moved, split_events, windows_event) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let source = state.model.window_for_tab(first).and_then(|id| state.model.window(id));
            let kind = match source {
                Some(window) if window.is_private => WindowKind::Private,
                Some(window) if window.kind == WindowKind::Blank => WindowKind::Blank,
                _ => WindowKind::Normal,
            };

            // A split view goes along when all of its tabs do.
            let broken: Vec<TabId> = state
                .model
                .split_groups
                .iter()
                .filter(|group| !group.tab_ids.iter().all(|id| tab_ids.contains(id)))
                .flat_map(|group| group.tab_ids.iter().copied())
                .filter(|id| tab_ids.contains(id))
                .collect();
            let split_events = page_layouts::detach_from_groups(&mut state, &broken, None);

            // Each Glance is a tab of its own and goes with the tab it is open over.
            let mut going = tab_ids.clone();
            going.extend(
                state
                    .model
                    .glances
                    .iter()
                    .filter(|glance| glance.parent_tab_id.is_some_and(|parent| tab_ids.contains(&parent)))
                    .map(|glance| glance.tab_id),
            );

            let mut window = Self::add_window_locked(&mut state.model, kind);
            let window_id = window.id;
            let first_space = state.model.tab(first).and_then(|tab| tab.space_id);
            if let Some(space_id) = first_space.filter(|id| !state.model.space_owners.contains_key(id))
                && kind.is_synced()
            {
                window.active_space = Some(space_id);
            }
            window.active_tab = Some(first);
            if let Some(entry) = state.model.window_mut(window_id) {
                *entry = window.clone();
            }
            let new_space = window.active_space.unwrap_or(SpaceId(1));
            let mut moved = Vec::new();
            for tab_id in &going {
                let owned_elsewhere = state
                    .model
                    .tab(*tab_id)
                    .and_then(|tab| tab.space_id)
                    .is_some_and(|space_id| state.model.space_owners.contains_key(&space_id));
                let Some(tab) = state.model.tabs.iter_mut().find(|tab| tab.id == *tab_id) else {
                    continue;
                };
                if tab.kind != TabKind::Normal {
                    continue;
                }
                if !kind.is_synced() || owned_elsewhere {
                    tab.space_id = Some(new_space);
                    tab.folder_id = None;
                    moved.push(tab.clone());
                }
                state.model.tab_windows.insert(*tab_id, window_id);
            }
            if !kind.is_synced() {
                for group in &mut state.model.split_groups {
                    if group.tab_ids.iter().all(|id| going.contains(id)) {
                        group.space_id = new_space;
                    }
                }
            }
            state
                .model
                .window_space_last_active
                .retain(|(window, _), last| *window == window_id || !going.contains(last));
            state.model.active_space = window.active_space;
            state.model.active_tab = window.active_tab;

            // The windows they were on screen in show another tab.
            let left: Vec<_> = state
                .model
                .windows
                .iter()
                .filter(|w| w.id != window_id && w.active_tab.is_some_and(|id| going.contains(&id)))
                .map(|w| (w.id, w.active_space))
                .collect();
            for (left_id, space_id) in left {
                let next = loaded_list_tab(&state.model, &state.vim.tab_recency, left_id, space_id, &going);
                if let Some(window) = state.model.window_mut(left_id) {
                    window.active_tab = next;
                }
            }
            (
                window,
                (!kind.is_synced()).then(|| state.model.spaces.clone()),
                moved,
                split_events,
                state.model.windows_changed_event(),
            )
        };

        if let Some(spaces) = spaces {
            self.bus.publish(Event::SpacesUpdated { spaces });
        }
        for event in split_events {
            self.bus.publish(event);
        }
        for tab in moved {
            self.bus.publish(Event::TabUpdated { tab });
        }
        let _in_new_window = InvokingWindowScope::enter(window.id);
        self.bus.publish(Event::WindowOpened { window });
        self.bus.publish(windows_event);
        self.show_tab(first, tab_source)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menus::{ResolvedMenuItem, build_tab_context_menu, build_tab_context_menu_for_tabs};
    use crate::model::{BrowserModel, WindowId};

    fn find<'a>(items: &'a [ResolvedMenuItem], id: &str) -> &'a ResolvedMenuItem {
        fn walk<'a>(items: &'a [ResolvedMenuItem], id: &str) -> Option<&'a ResolvedMenuItem> {
            items.iter().find_map(|item| {
                if item.id.as_str() == id {
                    Some(item)
                } else {
                    walk(&item.children, id)
                }
            })
        }
        walk(items, id).unwrap_or_else(|| panic!("no row {id}"))
    }

    fn click(core: &StubBackend, items: &[ResolvedMenuItem], id: &str) {
        let item = find(items, id);
        assert!(item.enabled, "{id} is disabled");
        core.invoke(Command::from_name_and_args(&item.command, &item.command_args).unwrap())
            .unwrap();
    }

    /// A core whose active space lists `count` loose tabs, and those tabs.
    fn core_with_tabs(count: usize) -> (StubBackend, Vec<TabId>) {
        let core = StubBackend::new();
        let space = core.model().active_space.unwrap();
        while core.model().normal_tabs_in_space(space).len() < count {
            let index = core.model().tabs.len();
            core.invoke(Command::TabNew {
                url: Some(format!("https://tab{index}.example/")),
                after: None,
                activate: true,
            })
            .unwrap();
        }
        let tabs = loose_tabs(&core.model(), space);
        (core, tabs)
    }

    fn loose_tabs(model: &BrowserModel, space: SpaceId) -> Vec<TabId> {
        model.normal_tabs_in_space(space).iter().map(|tab| tab.id).collect()
    }

    #[test]
    fn close_tab_closes_every_selected_tab() {
        let (core, tabs) = core_with_tabs(5);
        core.invoke(Command::TabActivate { tab_id: tabs[1] }).unwrap();
        let before = core.model().tabs.len();
        let selected = [tabs[1], tabs[2], tabs[3]];
        let menu = build_tab_context_menu_for_tabs(&core.model(), &selected, None);
        assert_eq!(find(&menu, "zendia.tab.close").label, "Close 3 Tabs");
        click(&core, &menu, "zendia.tab.close");
        let after = core.model();
        assert_eq!(after.tabs.len(), before - 3);
        assert!(selected.iter().all(|id| after.tab(*id).is_none()));
        assert!(after.active_tab.is_some_and(|id| after.tab(id).is_some()));
    }

    #[test]
    fn closing_other_tabs_is_one_row_that_keeps_the_clicked_tabs() {
        let (core, tabs) = core_with_tabs(5);
        let space = core.model().active_space.unwrap();
        let essentials = core.model().essentials.len();
        let pinned = core.model().pinned_tabs.len();
        core.invoke(Command::TabActivate { tab_id: tabs[0] }).unwrap();

        let menu = build_tab_context_menu_for_tabs(&core.model(), &[tabs[2], tabs[3]], None);
        assert!(find(&menu, "zendia.tab.close_others").children.is_empty());
        click(&core, &menu, "zendia.tab.close_others");
        assert_eq!(loose_tabs(&core.model(), space), vec![tabs[2], tabs[3]]);
        assert_eq!(core.model().active_tab, Some(tabs[2]), "the closed tab was on screen");

        core.invoke(Command::TabActivate { tab_id: tabs[2] }).unwrap();
        let menu = build_tab_context_menu(&core.model(), tabs[3], None);
        click(&core, &menu, "zendia.tab.close_others");
        assert_eq!(loose_tabs(&core.model(), space), vec![tabs[3]]);
        assert_eq!(core.model().essentials.len(), essentials);
        assert_eq!(core.model().pinned_tabs.len(), pinned);

        let menu = build_tab_context_menu(&core.model(), tabs[3], None);
        assert!(!find(&menu, "zendia.tab.close_others").enabled, "nothing left to close");
    }

    #[test]
    fn close_others_leaves_the_tabs_of_other_windows() {
        let (core, tabs) = core_with_tabs(4);
        core.invoke(
            Command::from_name_and_args("tab.move_to_new_window", &[("tab_id".into(), tabs[3].0.to_string())]).unwrap(),
        )
        .unwrap();
        core.handle_window_focus(WindowId(1)).unwrap();
        core.invoke(Command::TabActivate { tab_id: tabs[0] }).unwrap();
        core.invoke(Command::from_name_and_args("tab.close_others", &[]).unwrap())
            .unwrap();
        let model = core.model();
        assert!(model.tab(tabs[0]).is_some());
        assert!(model.tab(tabs[1]).is_none());
        assert!(model.tab(tabs[3]).is_some(), "the tab in the other window stays");
    }

    #[test]
    fn several_tabs_leave_the_active_one_alone_and_show_no_keys() {
        let (core, tabs) = core_with_tabs(4);
        core.invoke(Command::TabActivate { tab_id: tabs[1] }).unwrap();
        let table = zendia_keymap::KeyTable::standard();
        let one = build_tab_context_menu_for_tabs(&core.model(), &[tabs[1]], Some(&table));
        assert!(find(&one, "zendia.tab.close").shortcut_hint.is_some());
        // The key would close the active tab, which is not one of these.
        let two = build_tab_context_menu_for_tabs(&core.model(), &[tabs[0], tabs[2]], Some(&table));
        let close = find(&two, "zendia.tab.close");
        assert_eq!((close.label.as_str(), &close.shortcut_hint), ("Close 2 Tabs", &None));
        click(&core, &two, "zendia.tab.close");
        let after = core.model();
        assert_eq!(after.active_tab, Some(tabs[1]));
        assert!(after.tab(tabs[0]).is_none() && after.tab(tabs[2]).is_none());
    }

    #[test]
    fn split_tabs_are_selected_where_their_row_is_and_act_with_the_others() {
        let (core, tabs) = core_with_tabs(5);
        // The row of this split is where the second tab was, with its panes in their own order.
        core.invoke(Command::SplitTabs {
            tab_ids: vec![tabs[3], tabs[1]],
            direction: crate::model::SplitDirection::Horizontal,
        })
        .unwrap();
        let space = core.model().active_space.unwrap();
        let order = core.model().ordered_vertical_tab_ids_in_space(space);
        assert!(
            order.ends_with(&[tabs[0], tabs[3], tabs[1], tabs[2], tabs[4]]),
            "{order:?}"
        );

        let both = build_tab_context_menu_for_tabs(&core.model(), &[tabs[3], tabs[1]], None);
        assert_eq!(find(&both, "zendia.tab.add_split").label, "Unsplit Tabs");
        let mixed = build_tab_context_menu_for_tabs(&core.model(), &[tabs[0], tabs[3]], None);
        assert_eq!(find(&mixed, "zendia.tab.add_split").label, "Split 2 Tabs");
        click(&core, &mixed, "zendia.tab.close");
        let after = core.model();
        assert_eq!(loose_tabs(&after, space), vec![tabs[1], tabs[2], tabs[4]]);
        assert!(after.split_groups.is_empty(), "one tab is no split");
    }

    #[test]
    fn sending_several_tabs_says_how_many_can_go() {
        let (core, tabs) = core_with_tabs(3);
        let label = |model: &BrowserModel| {
            let menu = build_tab_context_menu_for_tabs(model, &tabs[..3], None);
            menu.iter()
                .find(|item| item.id.as_str() == "zendia.tab.send_to_device")
                .map(|item| item.label.clone())
        };
        let blank = |model: &mut BrowserModel, id| {
            model.tabs.iter_mut().find(|tab| tab.id == id).unwrap().url = "about:blank".to_string();
        };
        let mut model = core.model().clone();
        assert_eq!(label(&model).as_deref(), Some("Send 3 Tabs to Device"));
        blank(&mut model, tabs[0]);
        assert_eq!(label(&model).as_deref(), Some("Send 2 of 3 Tabs to Device"));
        blank(&mut model, tabs[1]);
        blank(&mut model, tabs[2]);
        assert_eq!(label(&model), None, "no row when none can go, as for one tab");
    }

    #[test]
    fn the_rows_of_several_tabs_act_on_all_of_them() {
        let (core, tabs) = core_with_tabs(6);
        let space = core.model().active_space.unwrap();
        let selected = [tabs[1], tabs[2], tabs[3]];
        core.invoke(Command::TabToggleMute { tab_id: Some(tabs[1]) }).unwrap();

        let menu = build_tab_context_menu_for_tabs(&core.model(), &selected, None);
        assert_eq!(find(&menu, "zendia.tab.mute").label, "Mute 3 Tabs");
        click(&core, &menu, "zendia.tab.mute");
        let model = core.model();
        assert!(
            selected.iter().all(|id| model.tab(*id).unwrap().is_muted),
            "the muted one stays muted"
        );
        let menu = build_tab_context_menu_for_tabs(&model, &selected, None);
        assert_eq!(find(&menu, "zendia.tab.mute").label, "Unmute 3 Tabs");

        click(&core, &menu, "zendia.tab.bookmark");
        let model = core.model();
        assert!(
            selected
                .iter()
                .all(|id| model.is_url_bookmarked(&model.tab(*id).unwrap().url))
        );
        let menu = build_tab_context_menu_for_tabs(&model, &selected, None);
        assert!(!find(&menu, "zendia.tab.bookmark").enabled, "all have a bookmark");

        click(&core, &menu, "zendia.tab.unload");
        let model = core.model();
        assert!(selected.iter().all(|id| model.is_tab_unloaded(*id)));

        click(&core, &menu, "zendia.tab.pin");
        let model = core.model();
        assert!(
            selected
                .iter()
                .all(|id| model.tab(*id).unwrap().kind == TabKind::Pinned)
        );
        let menu = build_tab_context_menu_for_tabs(&model, &selected, None);
        assert_eq!(find(&menu, "zendia.tab.pin").label, "Unpin 3 Tabs");
        click(&core, &menu, "zendia.tab.pin");
        assert_eq!(loose_tabs(&core.model(), space).len(), 6);

        let before = core.model().tabs.len();
        click(&core, &menu, "zendia.tab.duplicate");
        assert_eq!(core.model().tabs.len(), before + 3);

        assert!(
            menu.iter().all(|item| item.id.as_str() != "zendia.tab.rename"),
            "a name is for one tab"
        );
    }

    #[test]
    fn move_to_start_and_end_keep_the_order_of_the_tabs() {
        let (core, tabs) = core_with_tabs(5);
        let space = core.model().active_space.unwrap();
        let menu = build_tab_context_menu_for_tabs(&core.model(), &[tabs[2], tabs[3]], None);
        click(&core, &menu, "zendia.tab.move.start");
        assert_eq!(loose_tabs(&core.model(), space)[..3], [tabs[2], tabs[3], tabs[0]]);
        let menu = build_tab_context_menu_for_tabs(&core.model(), &[tabs[2], tabs[3]], None);
        assert!(!find(&menu, "zendia.tab.move.start").enabled, "already there");
        click(&core, &menu, "zendia.tab.move.end");
        assert_eq!(loose_tabs(&core.model(), space)[3..], [tabs[2], tabs[3]]);

        let essentials: Vec<TabId> = core.model().essential_tabs().iter().map(|tab| tab.id).collect();
        if essentials.len() > 1 {
            let menu = build_tab_context_menu(&core.model(), essentials[1], None);
            click(&core, &menu, "zendia.tab.move.start");
            assert_eq!(core.model().essential_tabs()[0].id, essentials[1]);
        }
    }

    #[test]
    fn move_to_new_window_takes_the_tabs_and_leaves_the_window_another() {
        let (core, tabs) = core_with_tabs(5);
        core.invoke(Command::TabActivate { tab_id: tabs[1] }).unwrap();
        let menu = build_tab_context_menu_for_tabs(&core.model(), &[tabs[1], tabs[2]], None);
        click(&core, &menu, "zendia.tab.move.new_window");
        let model = core.model();
        assert_eq!(model.windows.len(), 2);
        let window = model.windows.last().unwrap();
        assert_eq!(window.active_tab, Some(tabs[1]));
        assert_eq!(model.focused_window(), Some(window.id));
        assert_eq!(model.active_tab, Some(tabs[1]));
        for id in [tabs[1], tabs[2]] {
            assert_eq!(model.window_for_tab(id), Some(window.id));
        }
        let left = model.window(WindowId(1)).unwrap().active_tab;
        assert!(left.is_some_and(|id| id != tabs[1] && id != tabs[2]));

        // Closing the new window must not take a pinned tab with it.
        core.handle_window_focus(WindowId(1)).unwrap();
        core.invoke(Command::TabPin { tab_id: Some(tabs[3]) }).unwrap();
        let menu = build_tab_context_menu(&core.model(), tabs[3], None);
        click(&core, &menu, "zendia.tab.move.new_window");
        let third = core.model().windows.last().unwrap().id;
        assert_eq!(core.model().window(third).unwrap().active_tab, Some(tabs[3]));
        core.complete_window_close(third).unwrap();
        assert!(core.model().tab(tabs[3]).is_some());
    }

    #[test]
    fn a_private_tab_moves_to_a_private_window() {
        let (core, _) = core_with_tabs(2);
        core.invoke(Command::from_name_and_args("window.new_private", &[]).unwrap())
            .unwrap();
        core.invoke(Command::TabNew {
            url: Some("https://secret.example/".into()),
            after: None,
            activate: true,
        })
        .unwrap();
        let tab = core.model().active_tab.unwrap();
        core.invoke(Command::from_name_and_args("tab.move_to_new_window", &[]).unwrap())
            .unwrap();
        let model = core.model();
        let window = model.windows.last().unwrap();
        assert!(window.is_private);
        assert_eq!(model.tab(tab).unwrap().space_id, window.active_space);
        assert!(model.private_tabs.contains(&tab));
    }

    #[test]
    fn select_all_asks_the_sidebar_to_select_every_listed_tab() {
        let (core, tabs) = core_with_tabs(3);
        let events = core.subscribe();
        let menu = build_tab_context_menu(&core.model(), tabs[0], None);
        click(&core, &menu, "zendia.tab.select_all");
        let mut selected = None;
        while let Ok(event) = events.try_recv() {
            if let Event::ViewRequested {
                request: ViewRequest::TabSelect { tab_ids },
                ..
            } = event
            {
                selected = Some(tab_ids);
            }
        }
        let selected = selected.expect("a selection request");
        assert!(tabs.iter().all(|id| selected.contains(id)));
    }

    #[test]
    fn tabs_each_refuses_a_command_that_does_not_exist() {
        let args = [
            ("command".to_string(), "tab.no_such_thing".to_string()),
            ("tab_ids".to_string(), "1,2".to_string()),
        ];
        assert!(Command::from_name_and_args("tabs.each", &args).is_err());
    }
}
