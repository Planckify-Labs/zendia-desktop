/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! View-local sidebar state: inline rename drafts, active drag-reorder preview, and gallery hover preview.
//!
//! Only transient UI state lives here. Tabs, spaces, essentials, pinned tabs, folders, and notifications live in
//! [`zendia_browser_core`].

use crate::ui::chrome::menus::AnchorRect;
use crate::ui::core_view::CoreView;
use crate::ui::kit::TooltipKeepClear;
use crate::ui::theme::{ResolvedScheme, ResolvedTheme, Rgba, motion};
use freya::prelude::*;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::{BrowserModel, FolderId, SpaceId, TabId, TabMoveTarget};
use zendia_browser_core::split::DropZone;

/// Where a dragged tab lands when it is released over the page: beside `target_tab`'s pane, on side `zone`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageDrop {
    pub target_tab: TabId,
    pub zone: DropZone,
}

/// Active tab drag-and-drop reorder state kept strictly in the Freya view.
#[derive(Clone, Debug, PartialEq)]
pub struct SidebarDragState {
    pub tab_id: TabId,
    pub tab_title: String,
    pub tab_favicon: Option<String>,
    pub tab_favicon_image: Option<zendia_browser_core::model::FaviconImage>,
    pub pointer_x: f32,
    pub pointer_y: f32,
    pub target: Option<TabMoveTarget>,
    /// Set by the page area while the pointer is over the page; releasing then splits instead of reordering.
    pub page_drop: Option<PageDrop>,
    /// Set while the pointer is over the agent or web chat panel: releasing asks there about the tab's page
    /// (`dnd.ask`) instead of reordering.
    pub panel_drop: Option<(zendia_browser_core::dnd::DropAskTarget, Option<String>)>,
    /// When true, renders a deterministic static drag preview (used by the UI gallery).
    pub is_preview: bool,
}

/// Where a dragged folder lands, relative to the folder header under the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderDrop {
    /// Just above the folder, in the same parent.
    Before(FolderId),
    /// Just below the folder, in the same parent.
    After(FolderId),
    /// Inside the folder, after its own subfolders.
    Into(FolderId),
}

impl FolderDrop {
    pub fn folder(self) -> FolderId {
        match self {
            Self::Before(id) | Self::After(id) | Self::Into(id) => id,
        }
    }
}

/// A folder being dragged by its header (`FLD-05`/`DND-01`).
#[derive(Clone, Debug, PartialEq)]
pub struct FolderDrag {
    pub folder_id: FolderId,
    pub name: String,
    pub pointer_x: f32,
    pub pointer_y: f32,
    /// Where releasing now would put it; `None` where it cannot go (into itself, too deep).
    pub drop: Option<FolderDrop>,
}

/// A popover that floats out of the sidebar. Only one is up at a time: opening another takes its place, so their
/// glass never stacks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SidebarFlyout {
    /// The collapsed sidebar's Essentials grid, opened by a click or the explorer.
    Essentials,
    /// A folder's searchable tabs list, opened by resting the pointer on its header.
    Folder(FolderId),
    /// The floating rename box, for an item whose row draws no field.
    Rename,
}

/// View-local state shared across sidebar components for inline renaming, selection, hover, and drag reordering.
#[derive(Clone, Copy, PartialEq)]
pub struct SidebarViewState {
    pub renaming_tab: State<Option<TabId>>,
    pub renaming_folder: State<Option<FolderId>>,
    pub renaming_space: State<Option<SpaceId>>,
    pub rename_draft: State<String>,
    pub drag_state: State<Option<SidebarDragState>>,
    pub preview_hovered_tab: State<Option<TabId>>,
    pub preview_hovered_separator: State<bool>,
    /// Pointer is currently inside the sidebar frame (`#navigator-toolbox[zen-has-implicit-hover="true"]`).
    pub sidebar_hovered: State<bool>,
    /// Measured logical bounds `(x, y, width, height)` of the currently mounted sidebar frame, used to keep
    /// `PageArea` behind a floating compact sidebar from claiming tab drags.
    pub sidebar_bounds: State<Option<(f32, f32, f32, f32)>>,
    /// Multi-selected vertical tab IDs (`Ctrl+Click` / `Shift+Click`).
    pub selected_tabs: State<Vec<TabId>>,
    /// Anchor tab for `Shift+Click` range selection.
    pub selection_anchor: State<Option<TabId>>,
    /// Tab currently playing its rename commit confirmation pulse (`250ms`).
    pub recently_renamed_tab: State<Option<TabId>>,
    pub rename_pulse_seq: State<u64>,
    /// Live keyboard modifier tracking for pointer clicks (`Ctrl+Click`, `Shift+Click`) and `Alt+Scroll`.
    pub ctrl_held: State<bool>,
    pub shift_held: State<bool>,
    pub alt_held: State<bool>,
    /// Accumulated smooth-scroll delta and last timestamp for `Alt+Scroll` space snapping.
    pub alt_wheel_acc: State<(f64, Option<Instant>)>,
    /// The folder being dragged, if any (`FLD-05`/`DND-01`).
    pub dragging_folder: State<Option<FolderDrag>>,
    /// Target tab highlighted for immediate tab-onto-tab grouping into a new folder during tab drag.
    pub group_merge_target: State<Option<TabId>>,
    /// True after a right-click or Escape aborts an active drag while the left button may still be held down,
    /// preventing pointer movement from restarting the drag before release.
    pub drag_aborted_until_release: State<bool>,
    /// Timestamp of the last drag abort so any right-click context menu handler in the same click is suppressed.
    pub last_drag_abort: State<Option<Instant>>,
    /// True when the active tab drag pointer has moved outside window bounds (`DND-04` tear-off preview).
    pub detached_out_of_bounds: State<bool>,
    /// Active space switcher drag-to-reorder state `(space_id, target_index)` (`SPC-01`).
    pub dragging_space: State<Option<(SpaceId, usize)>>,
    /// Spaces whose pinned tabs section is currently collapsed via the SpaceHeader chevron (`SPC-04`).
    pub collapsed_pinned_spaces: State<Vec<SpaceId>>,
    /// Gallery preview: draw the media controls as if hovered (title, artist and progress shown).
    pub preview_media_expanded: State<bool>,
    /// Compact mode: the hidden sidebar is slid out over the page.
    pub compact_revealed: State<bool>,
    /// Compact mode: the user pinned the sidebar out with `layout.compact_reveal_sidebar`.
    pub compact_pinned: State<bool>,
    /// Compact mode: brief tab-switch flash keeping the sidebar visible (`800ms`).
    pub compact_flash: State<bool>,
    /// Compact mode: no hover-reveal while the sidebar is collapsing after compact mode was turned on.
    pub compact_ignore_next_hover: State<bool>,
    /// Sequence counter cancelling stale sidebar hide timers.
    pub compact_hide_seq: State<u64>,
    /// Sequence counter cancelling stale tab-switch flash timers.
    pub compact_flash_seq: State<u64>,
    /// Measured bounds of sidebar tab rows for anchoring `m` context menus (`EXP-11`).
    pub tab_anchors: State<HashMap<TabId, AnchorRect>>,
    /// Measured bounds of sidebar folder headers for anchoring `m` context menus (`EXP-11`).
    pub folder_anchors: State<HashMap<FolderId, AnchorRect>>,
    /// Rename fields mounted in rows; with none, a pending rename goes to the floating box.
    pub inline_rename_fields: State<u32>,
    /// Measured bounds of the space switcher's buttons, for the rename box to stand beside.
    pub space_anchors: State<HashMap<SpaceId, AnchorRect>>,
    /// Folder whose tab list search has the keyboard.
    pub folder_search: State<Option<FolderId>>,
    /// The flyout that is up, if any (keeps compact sidebar revealed).
    pub flyout: State<Option<SidebarFlyout>>,
    /// Where that flyout is drawn, so tooltips from the rail don't land on it.
    pub flyout_area: TooltipKeepClear,
}

impl SidebarViewState {
    /// Makes `flyout` the one that is up; whichever held that place closes itself.
    pub fn claim_flyout(&self, flyout: SidebarFlyout) {
        let mut current = self.flyout;
        if *current.peek() != Some(flyout) {
            current.set(Some(flyout));
            let mut area = self.flyout_area.0;
            area.set_if_modified(None);
        }
    }

    /// Gives the place up, if `flyout` still holds it.
    pub fn release_flyout(&self, flyout: SidebarFlyout) {
        let mut current = self.flyout;
        if *current.peek() == Some(flyout) {
            current.set(None);
            let mut area = self.flyout_area.0;
            area.set_if_modified(None);
        }
    }

    pub fn set_tab_anchor(&self, tab_id: TabId, rect: AnchorRect) {
        let mut anchors = self.tab_anchors;
        if anchors.peek().get(&tab_id).copied() != Some(rect) {
            anchors.write().insert(tab_id, rect);
        }
    }

    pub fn tab_anchor(&self, tab_id: TabId) -> Option<AnchorRect> {
        self.tab_anchors.peek().get(&tab_id).copied()
    }

    pub fn set_space_anchor(&self, space_id: SpaceId, rect: AnchorRect) {
        let mut anchors = self.space_anchors;
        if anchors.peek().get(&space_id).copied() != Some(rect) {
            anchors.write().insert(space_id, rect);
        }
    }

    pub fn space_anchor(&self, space_id: SpaceId) -> Option<AnchorRect> {
        self.space_anchors.peek().get(&space_id).copied()
    }

    pub fn set_folder_anchor(&self, folder_id: FolderId, rect: AnchorRect) {
        let mut anchors = self.folder_anchors;
        if anchors.peek().get(&folder_id).copied() != Some(rect) {
            anchors.write().insert(folder_id, rect);
        }
    }

    pub fn folder_anchor(&self, folder_id: FolderId) -> Option<AnchorRect> {
        self.folder_anchors.peek().get(&folder_id).copied()
    }

    pub fn remove_tab_anchor(&self, tab_id: TabId) {
        let mut anchors = self.tab_anchors;
        if anchors.peek().contains_key(&tab_id) {
            anchors.write().remove(&tab_id);
        }
    }

    pub fn remove_folder_anchor(&self, folder_id: FolderId) {
        let mut anchors = self.folder_anchors;
        if anchors.peek().contains_key(&folder_id) {
            anchors.write().remove(&folder_id);
        }
    }

    pub fn prune_space_anchors(&self, live_spaces: &[zendia_browser_core::model::Space]) {
        let mut anchors = self.space_anchors;
        let has_stale = anchors.peek().keys().any(|id| !live_spaces.iter().any(|s| s.id == *id));
        if has_stale {
            anchors.write().retain(|id, _| live_spaces.iter().any(|s| s.id == *id));
        }
    }
    /// Begins inline renaming for `tab_id` seeded with its current display title.
    pub fn start_tab_rename(&self, tab_id: TabId, initial_title: String) {
        let mut folder = self.renaming_folder;
        folder.set_if_modified(None);
        let mut space = self.renaming_space;
        space.set_if_modified(None);
        let mut draft = self.rename_draft;
        draft.set(initial_title);
        let mut tab = self.renaming_tab;
        tab.set(Some(tab_id));
    }

    /// Begins inline renaming for `folder_id` seeded with its current name.
    pub fn start_folder_rename(&self, folder_id: FolderId, initial_name: String) {
        let mut tab = self.renaming_tab;
        tab.set_if_modified(None);
        let mut space = self.renaming_space;
        space.set_if_modified(None);
        let mut draft = self.rename_draft;
        draft.set(initial_name);
        let mut folder = self.renaming_folder;
        folder.set(Some(folder_id));
    }

    /// Begins inline renaming for `space_id` seeded with its current name.
    pub fn start_space_rename(&self, space_id: SpaceId, initial_name: String) {
        let mut tab = self.renaming_tab;
        tab.set_if_modified(None);
        let mut folder = self.renaming_folder;
        folder.set_if_modified(None);
        let mut draft = self.rename_draft;
        draft.set(initial_name);
        let mut space = self.renaming_space;
        space.set(Some(space_id));
    }

    /// Whether an inline tab, folder, or space rename field is currently active.
    pub fn is_renaming(&self) -> bool {
        self.renaming_tab.peek().is_some()
            || self.renaming_folder.peek().is_some()
            || self.renaming_space.peek().is_some()
    }

    /// Whether a sidebar field has the keyboard, so vim keys and browser shortcuts stand aside.
    pub fn takes_typing(&self) -> bool {
        self.is_renaming() || self.folder_search.peek().is_some()
    }

    pub fn start_folder_search(&self, folder_id: FolderId) {
        let mut search = self.folder_search;
        search.set_if_modified(Some(folder_id));
    }

    /// Gives the keyboard back, if `folder_id`'s search still has it.
    pub fn end_folder_search(&self, folder_id: FolderId) {
        let mut search = self.folder_search;
        if *search.peek() == Some(folder_id) {
            search.set(None);
        }
    }

    /// Cancels any active inline tab, folder, or space rename without invoking a core command.
    pub fn cancel_rename(&self) {
        let mut tab = self.renaming_tab;
        tab.set_if_modified(None);
        let mut folder = self.renaming_folder;
        folder.set_if_modified(None);
        let mut space = self.renaming_space;
        space.set_if_modified(None);
    }

    /// Plays the 250ms confirmation scale pulse on `tab_id` after rename commit (`REN-03`).
    pub fn trigger_rename_pulse(&self, tab_id: TabId) {
        let mut seq_state = self.rename_pulse_seq;
        let next_seq = seq_state.peek().wrapping_add(1);
        seq_state.set(next_seq);
        let mut renamed = self.recently_renamed_tab;
        renamed.set(Some(tab_id));
        spawn(async move {
            timer(motion::TAB_RENAME_PULSE).await;
            if *seq_state.peek() == next_seq {
                renamed.set_if_modified(None);
            }
        });
    }

    /// Whether `tab_id` is currently part of a multi-tab selection.
    pub fn is_tab_selected(&self, tab_id: TabId) -> bool {
        self.selected_tabs.read().contains(&tab_id)
    }

    /// Adds `tab_id` to the multi-selection set, or takes it out (`Ctrl+Click`). The active tab is in the set only when
    /// it was clicked too.
    pub fn toggle_tab_selection(&self, tab_id: TabId) {
        let mut selected = self.selected_tabs;
        let mut anchor = self.selection_anchor;
        toggle_in_selection(&mut selected.write(), tab_id);
        anchor.set(Some(tab_id));
    }

    /// Selects a contiguous range from the selection anchor (or `active_tab`) to `tab_id` (`Shift+Click`).
    pub fn select_tab_range(&self, tab_id: TabId, active_tab: Option<TabId>, ordered: &[TabId]) {
        let mut selected = self.selected_tabs;
        let mut anchor_state = self.selection_anchor;
        let anchor = (*anchor_state.peek()).or(active_tab).unwrap_or(tab_id);
        let range = compute_tab_selection_range(ordered, anchor, tab_id);
        selected.set(range);
        if anchor_state.peek().is_none() {
            anchor_state.set(Some(anchor));
        }
    }

    /// A left click on `tab_id` in the tab list. With Ctrl or Shift held it changes the selection and returns true;
    /// otherwise it clears the selection, and the click is the row's own.
    pub fn select_on_click(&self, tab_id: TabId, core: &CoreView) -> bool {
        let (ctrl, shift) = match crate::ui::page::surface_store::current_os_window_modifiers(Platform::window_id()) {
            Some(mods) => (mods.contains(Modifiers::CONTROL), mods.contains(Modifiers::SHIFT)),
            None => (*self.ctrl_held.peek(), *self.shift_held.peek()),
        };
        if ctrl {
            self.toggle_tab_selection(tab_id);
        } else if shift {
            let (active_tab, ordered) = {
                let model = core.model().peek();
                let ordered = model
                    .active_space
                    .map(|space| model.ordered_vertical_tab_ids_in_space(space))
                    .unwrap_or_default();
                (model.active_tab, ordered)
            };
            self.select_tab_range(tab_id, active_tab, &ordered);
        } else {
            self.clear_tab_selection();
        }
        ctrl || shift
    }

    /// The selected tabs a right click on `tab_id` is for, in the sidebar's order, or `None` when it is for that tab
    /// alone: it is not selected, or nothing else is.
    pub fn selection_with(&self, tab_id: TabId, model: &BrowserModel) -> Option<Vec<TabId>> {
        selected_tabs_for_menu(self.selected_tabs.peek().clone(), tab_id, model)
    }

    /// The close button of `tab_id`: closes every selected tab when it is one of several, and returns whether it did.
    pub fn close_selection_with(&self, tab_id: TabId, core: &CoreView) -> bool {
        let selected = self.selected_tabs.peek().clone();
        if selected.len() < 2 || !selected.contains(&tab_id) {
            return false;
        }
        self.clear_tab_selection();
        core.invoke_or_log(Command::TabCloseMultiple { tab_ids: selected });
        true
    }

    /// Selects exactly `tab_ids` (Select All Tabs).
    pub fn select_tabs(&self, tab_ids: Vec<TabId>) {
        let mut selected = self.selected_tabs;
        let mut anchor = self.selection_anchor;
        anchor.set_if_modified(tab_ids.first().copied());
        selected.set(tab_ids);
    }

    /// Clears the multi-tab selection set.
    pub fn clear_tab_selection(&self) {
        let mut selected = self.selected_tabs;
        if !selected.peek().is_empty() {
            selected.set(Vec::new());
        }
        let mut anchor = self.selection_anchor;
        anchor.set_if_modified(None);
    }

    /// Toggles collapsed pinned-tabs visibility for `space_id` (`SPC-04`).
    pub fn toggle_pinned_collapsed(&self, space_id: SpaceId) {
        let mut list = self.collapsed_pinned_spaces;
        let mut next = list.peek().clone();
        if let Some(pos) = next.iter().position(|id| *id == space_id) {
            next.remove(pos);
        } else {
            next.push(space_id);
        }
        list.set(next);
    }

    /// Whether pinned tabs are collapsed for `space_id` (`SPC-04`).
    pub fn is_pinned_collapsed(&self, space_id: SpaceId) -> bool {
        self.collapsed_pinned_spaces.read().contains(&space_id)
    }

    /// Clears transient drag flags (`group_merge_target`, `detached_out_of_bounds`).
    pub fn clear_drag_extras(&self) {
        let mut merge = self.group_merge_target;
        merge.set_if_modified(None);
        let mut detached = self.detached_out_of_bounds;
        detached.set_if_modified(false);
    }

    /// Clears all transient sidebar view state (rename, drag, selection, and gallery preview flags).
    pub fn reset(&self) {
        self.cancel_rename();
        self.clear_tab_selection();
        self.clear_drag_extras();
        let mut drag = self.drag_state;
        drag.set_if_modified(None);
        let mut df = self.dragging_folder;
        df.set_if_modified(None);
        let mut ds = self.dragging_space;
        ds.set_if_modified(None);
        let mut cp = self.collapsed_pinned_spaces;
        if !cp.peek().is_empty() {
            cp.set(Vec::new());
        }
        let mut hovered = self.preview_hovered_tab;
        hovered.set_if_modified(None);
        let mut sep = self.preview_hovered_separator;
        sep.set_if_modified(false);
        let mut sb_hov = self.sidebar_hovered;
        sb_hov.set_if_modified(false);
        let mut sb_bounds = self.sidebar_bounds;
        sb_bounds.set_if_modified(None);
        let mut renamed = self.recently_renamed_tab;
        renamed.set_if_modified(None);
        let mut ctrl = self.ctrl_held;
        ctrl.set_if_modified(false);
        let mut shift = self.shift_held;
        shift.set_if_modified(false);
        let mut alt = self.alt_held;
        alt.set_if_modified(false);
        let mut alt_acc = self.alt_wheel_acc;
        alt_acc.set((0.0, None));
        let mut aborted_latch = self.drag_aborted_until_release;
        aborted_latch.set_if_modified(false);
        let mut last_abort = self.last_drag_abort;
        last_abort.set_if_modified(None);
        let mut media = self.preview_media_expanded;
        media.set_if_modified(false);
        let mut revealed = self.compact_revealed;
        revealed.set_if_modified(false);
        let mut pinned = self.compact_pinned;
        pinned.set_if_modified(false);
        let mut flash = self.compact_flash;
        flash.set_if_modified(false);
        let mut ignore = self.compact_ignore_next_hover;
        ignore.set_if_modified(false);
        let mut folder_search = self.folder_search;
        folder_search.set_if_modified(None);
        let mut flyout = self.flyout;
        flyout.set_if_modified(None);
        let mut flyout_area = self.flyout_area.0;
        flyout_area.set_if_modified(None);
    }

    /// Commits (or cancels) a finished sidebar tab drag: detach out of bounds, split over the page area,
    /// group onto another tab into a folder, or reorder/move into a folder/section.
    pub fn commit_tab_drag(&self, drag: SidebarDragState, core: &crate::ui::core_view::CoreView, cancel: bool) {
        use zendia_browser_core::commands::Command;
        let group_target = *self.group_merge_target.peek();
        let detached = *self.detached_out_of_bounds.peek();
        let selected = self.selected_tabs.peek().clone();
        let dragged_tabs: Vec<TabId> = if selected.len() > 1 && selected.contains(&drag.tab_id) {
            selected
        } else {
            vec![drag.tab_id]
        };
        self.clear_drag_extras();
        if cancel {
            return;
        }
        if dragged_tabs.len() > 1 {
            self.clear_tab_selection();
        }
        let tab_id = drag.tab_id;
        if let Some((target, prompt_id)) = drag.panel_drop {
            core.invoke_or_log(Command::DndAsk {
                payload: zendia_browser_core::dnd::DragPayload::Tabs { tab_ids: dragged_tabs },
                target,
                prompt_id,
            });
        } else if detached {
            core.invoke_or_log(Command::TabDetachToNewWindow { tab_id });
        } else if let Some(page_drop) = drag.page_drop {
            core.invoke_or_log(Command::SplitDrop {
                tab_id,
                target_tab_id: page_drop.target_tab,
                zone: page_drop.zone,
            });
        } else if let Some(target_tab_id) = group_target.filter(|target| !dragged_tabs.contains(target)) {
            let mut tab_ids = Vec::with_capacity(dragged_tabs.len() + 1);
            tab_ids.push(target_tab_id);
            tab_ids.extend(dragged_tabs);
            core.invoke_or_log(Command::FolderGroupTabs {
                name: None,
                tab_ids,
                force_new: false,
                parent_folder_id: None,
            });
        } else if let Some(target) = drag.target {
            if dragged_tabs.len() == 1 {
                core.invoke_or_log(Command::TabMove { tab_id, target });
            } else {
                for (offset, id) in dragged_tabs.into_iter().enumerate() {
                    let step_target = match target {
                        TabMoveTarget::Essential { index } => TabMoveTarget::Essential {
                            index: index.saturating_add(offset),
                        },
                        TabMoveTarget::Pinned { space_id, index } => TabMoveTarget::Pinned {
                            space_id,
                            index: index.saturating_add(offset),
                        },
                        TabMoveTarget::Folder { folder_id, index } => TabMoveTarget::Folder {
                            folder_id,
                            index: index.saturating_add(offset),
                        },
                        TabMoveTarget::Normal { space_id, index } => TabMoveTarget::Normal {
                            space_id,
                            index: index.saturating_add(offset),
                        },
                    };
                    core.invoke_or_log(Command::TabMove {
                        tab_id: id,
                        target: step_target,
                    });
                }
            }
        }
    }

    /// Ends a tab drag whose own row is gone (e.g., lost release or unmounted row). Dropped as a row drops it
    /// (`cancel` drops nothing). A drag a row still holds is left to the row, which runs first.
    pub fn finish_orphaned_tab_drag(&self, core: &crate::ui::core_view::CoreView, cancel: bool) {
        let finished = {
            let mut drag = self.drag_state;
            if drag.peek().as_ref().is_some_and(|d| !d.is_preview) {
                drag.write().take()
            } else {
                None
            }
        };
        let Some(drag) = finished else {
            return;
        };
        self.commit_tab_drag(drag, core, cancel);
    }

    /// Updates the drag drop target while a live drag is in progress, clearing any active tab-to-tab group target
    /// and any stale page-area split target.
    pub fn set_drag_target(&self, target: TabMoveTarget) {
        let mut drag = self.drag_state;
        if !drag.peek().as_ref().is_some_and(|d| !d.is_preview) {
            return;
        }
        self.clear_group_merge();
        let needs_update = drag
            .peek()
            .as_ref()
            .is_some_and(|d| d.target != Some(target) || d.page_drop.is_some());
        if needs_update && let Some(current) = drag.write().as_mut() {
            current.target = Some(target);
            current.page_drop = None;
        }
    }

    /// Marks `target` as the tab that the dragged tab(s) will group with into a new folder on drop, clearing any
    /// page-area split target when arming a group.
    pub fn set_group_merge_target(&self, target: Option<TabId>) {
        if target.is_some() {
            self.clear_page_drop();
        }
        let mut merge = self.group_merge_target;
        merge.set_if_modified(target);
    }

    /// Clears any active page-area split drop target on the live tab drag.
    pub fn clear_page_drop(&self) {
        let mut drag = self.drag_state;
        if drag
            .peek()
            .as_ref()
            .is_some_and(|d| !d.is_preview && d.page_drop.is_some())
            && let Some(current) = drag.write().as_mut()
        {
            current.page_drop = None;
        }
    }

    /// Whether global window coordinates `(gx, gy)` lie inside the visible sidebar frame.
    pub fn is_over_sidebar(&self, gx: f32, gy: f32) -> bool {
        if *self.sidebar_hovered.peek() {
            return true;
        }
        self.sidebar_bounds
            .peek()
            .is_some_and(|(x, y, w, h)| w > 0.0 && h > 0.0 && gx >= x && gx <= x + w && gy >= y && gy <= y + h)
    }

    /// Clears any active tab-to-tab group merge target.
    pub fn clear_group_merge(&self) {
        let mut merge = self.group_merge_target;
        merge.set_if_modified(None);
    }

    /// Whether a live tab, folder, or space drag is currently in progress.
    pub fn is_any_drag_active(&self) -> bool {
        self.drag_state.peek().as_ref().is_some_and(|d| !d.is_preview)
            || self.dragging_folder.peek().is_some()
            || self.dragging_space.peek().is_some()
    }

    /// Aborts any active sidebar drag (tab, folder, or space) without committing it, latches abort until the
    /// primary button is released, and records the timestamp so the aborting right-click never opens a menu.
    pub fn abort_active_drag(&self) -> bool {
        let had_tab = {
            let mut drag = self.drag_state;
            if drag.peek().as_ref().is_some_and(|d| !d.is_preview) {
                drag.set(None);
                true
            } else {
                false
            }
        };
        let had_folder = {
            let mut df = self.dragging_folder;
            if df.peek().is_some() {
                df.set(None);
                true
            } else {
                false
            }
        };
        let had_space = {
            let mut ds = self.dragging_space;
            if ds.peek().is_some() {
                ds.set(None);
                true
            } else {
                false
            }
        };
        if had_tab || had_folder || had_space {
            self.clear_drag_extras();
            let mut latch = self.drag_aborted_until_release;
            latch.set_if_modified(true);
            let mut aborted = self.last_drag_abort;
            aborted.set(Some(Instant::now()));
            true
        } else {
            false
        }
    }

    /// Clears the post-abort latch when a fresh press starts or a drag press ends.
    pub fn clear_drag_abort_latch(&self) {
        let mut latch = self.drag_aborted_until_release;
        latch.set_if_modified(false);
    }

    /// True if the current press already had its drag aborted (e.g. via right-click or Escape).
    pub fn is_drag_aborted_until_release(&self) -> bool {
        *self.drag_aborted_until_release.peek()
    }

    /// True while a drag is active or was just aborted by a right-click within the last 250ms.
    pub fn suppress_context_menu_after_drag_abort(&self) -> bool {
        self.is_any_drag_active()
            || self
                .last_drag_abort
                .peek()
                .is_some_and(|at| at.elapsed() < Duration::from_millis(250))
    }

    /// Handles `Alt + mouse scroll up/down` anywhere in the window to snap directly to the previous/next space.
    ///
    /// Returns `true` when Alt is held and the event was consumed (preventing page or sidebar scrolling).
    pub fn handle_alt_space_scroll(&self, e: &Event<WheelEventData>, core: &crate::ui::core_view::CoreView) -> bool {
        let alt_held = crate::ui::page::surface_store::current_os_window_modifiers(Platform::window_id())
            .map_or_else(|| *self.alt_held.peek(), |mods| mods.contains(Modifiers::ALT));
        if !alt_held {
            return false;
        }
        let can_switch = {
            let model = core.model().peek();
            !model.is_private_window() && model.spaces.len() > 1
        };
        if !can_switch {
            return false;
        }
        let mut acc_state = self.alt_wheel_acc;
        if matches!(e.phase, TouchPhase::Ended | TouchPhase::Cancelled) {
            acc_state.set((0.0, None));
            return true;
        }
        let delta = if e.delta_y.abs() >= e.delta_x.abs() {
            e.delta_y
        } else {
            e.delta_x
        };
        let now = Instant::now();
        let (mut acc, last_at) = *acc_state.peek();
        if last_at.is_some_and(|prev| now.duration_since(prev) > Duration::from_millis(220)) {
            acc = 0.0;
        }
        let step = alt_scroll_space_step(delta, e.source, &mut acc);
        acc_state.set((acc, Some(now)));
        if let Some(dir) = step {
            use zendia_browser_core::commands::Command;
            core.invoke_or_log(if dir < 0 {
                Command::SpacePrevious
            } else {
                Command::SpaceNext
            });
        }
        true
    }
}

/// Resolves one `Alt + wheel` event into a space step (`-1` = previous space, `+1` = next space).
///
/// Every discrete mouse-wheel notch (`WheelSource::Line` with `|delta| >= 15.0`) snaps immediately to the previous
/// or next space; smooth pixel/fractional scrolls accumulate to one notch (`40.0` px) per snap.
pub fn alt_scroll_space_step(delta: f64, source: WheelSource, acc: &mut f64) -> Option<i8> {
    if delta.abs() < 0.01 {
        return None;
    }
    const DISCRETE_LINE_MIN: f64 = 15.0;
    const SMOOTH_STEP_THRESHOLD: f64 = 40.0;
    if matches!(source, WheelSource::Line) && delta.abs() >= DISCRETE_LINE_MIN {
        *acc = 0.0;
        return Some(if delta > 0.0 { -1 } else { 1 });
    }
    if (*acc > 0.0 && delta < 0.0) || (*acc < 0.0 && delta > 0.0) {
        *acc = 0.0;
    }
    *acc += delta;
    if acc.abs() >= SMOOTH_STEP_THRESHOLD {
        let dir = if *acc > 0.0 { -1 } else { 1 };
        *acc = 0.0;
        Some(dir)
    } else {
        None
    }
}

fn toggle_in_selection(selected: &mut Vec<TabId>, tab_id: TabId) {
    match selected.iter().position(|id| *id == tab_id) {
        Some(index) => {
            selected.remove(index);
        }
        None => selected.push(tab_id),
    }
}

/// See [`SidebarViewState::selection_with`].
fn selected_tabs_for_menu(mut selected: Vec<TabId>, tab_id: TabId, model: &BrowserModel) -> Option<Vec<TabId>> {
    // Tabs closed since they were selected don't count.
    selected.retain(|id| model.tab(*id).is_some());
    if selected.len() < 2 || !selected.contains(&tab_id) {
        return None;
    }
    let ordered = model
        .active_space
        .map(|space| model.ordered_vertical_tab_ids_in_space(space))
        .unwrap_or_default();
    let mut tabs: Vec<TabId> = ordered.into_iter().filter(|id| selected.contains(id)).collect();
    for id in selected {
        if !tabs.contains(&id) {
            tabs.push(id);
        }
    }
    // The menu takes its folder from the first tab, so with tabs of several places that is the clicked one.
    let folder_of = |id: TabId| model.tab(id).and_then(|tab| tab.folder_id);
    let same_folder = folder_of(tabs[0]).is_some_and(|folder| tabs.iter().all(|id| folder_of(*id) == Some(folder)));
    if !same_folder
        && folder_of(tab_id).is_some()
        && let Some(index) = tabs.iter().position(|id| *id == tab_id)
    {
        tabs.remove(index);
        tabs.insert(0, tab_id);
    }
    Some(tabs)
}

/// Computes the inclusive slice of tab IDs between `anchor` and `target` in sidebar display order.
pub fn compute_tab_selection_range(ordered: &[TabId], anchor: TabId, target: TabId) -> Vec<TabId> {
    let Some(a) = ordered.iter().position(|id| *id == anchor) else {
        return vec![target];
    };
    let Some(b) = ordered.iter().position(|id| *id == target) else {
        return vec![target];
    };
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    ordered[lo..=hi].to_vec()
}

/// Installs [`SidebarViewState`] into Freya context for the current window.
pub fn use_provide_sidebar_state() -> SidebarViewState {
    let renaming_tab = use_state(|| None::<TabId>);
    let renaming_folder = use_state(|| None::<FolderId>);
    let renaming_space = use_state(|| None::<SpaceId>);
    let rename_draft = use_state(String::new);
    let drag_state = use_state(|| None::<SidebarDragState>);
    let preview_hovered_tab = use_state(|| None::<TabId>);
    let preview_hovered_separator = use_state(|| false);
    let sidebar_hovered = use_state(|| false);
    let sidebar_bounds = use_state(|| None::<(f32, f32, f32, f32)>);
    let selected_tabs = use_state(Vec::<TabId>::new);
    let selection_anchor = use_state(|| None::<TabId>);
    let recently_renamed_tab = use_state(|| None::<TabId>);
    let rename_pulse_seq = use_state(|| 0u64);
    let ctrl_held = use_state(|| false);
    let shift_held = use_state(|| false);
    let alt_held = use_state(|| false);
    let alt_wheel_acc = use_state(|| (0.0_f64, None::<Instant>));
    let dragging_folder = use_state(|| None::<FolderDrag>);
    let group_merge_target = use_state(|| None::<TabId>);
    let drag_aborted_until_release = use_state(|| false);
    let last_drag_abort = use_state(|| None::<Instant>);
    let detached_out_of_bounds = use_state(|| false);
    let dragging_space = use_state(|| None::<(SpaceId, usize)>);
    let collapsed_pinned_spaces = use_state(Vec::<SpaceId>::new);
    let preview_media_expanded = use_state(|| false);
    let compact_revealed = use_state(|| false);
    let compact_pinned = use_state(|| false);
    let compact_flash = use_state(|| false);
    let compact_ignore_next_hover = use_state(|| false);
    let compact_hide_seq = use_state(|| 0u64);
    let compact_flash_seq = use_state(|| 0u64);
    let tab_anchors = use_state(HashMap::<TabId, AnchorRect>::new);
    let folder_anchors = use_state(HashMap::<FolderId, AnchorRect>::new);
    let inline_rename_fields = use_state(|| 0u32);
    let space_anchors = use_state(HashMap::<SpaceId, AnchorRect>::new);
    let folder_search = use_state(|| None::<FolderId>);
    let flyout = use_state(|| None::<SidebarFlyout>);
    let flyout_area = TooltipKeepClear(use_state(|| None::<AnchorRect>));
    use_provide_context(|| flyout_area);

    use_provide_context(|| SidebarViewState {
        renaming_tab,
        renaming_folder,
        renaming_space,
        rename_draft,
        drag_state,
        preview_hovered_tab,
        preview_hovered_separator,
        sidebar_hovered,
        sidebar_bounds,
        selected_tabs,
        selection_anchor,
        recently_renamed_tab,
        rename_pulse_seq,
        ctrl_held,
        shift_held,
        alt_held,
        alt_wheel_acc,
        dragging_folder,
        group_merge_target,
        drag_aborted_until_release,
        last_drag_abort,
        detached_out_of_bounds,
        dragging_space,
        collapsed_pinned_spaces,
        preview_media_expanded,
        compact_revealed,
        compact_pinned,
        compact_flash,
        compact_ignore_next_hover,
        compact_hide_seq,
        compact_flash_seq,
        tab_anchors,
        folder_anchors,
        inline_rename_fields,
        space_anchors,
        folder_search,
        flyout,
        flyout_area,
    })
}

/// Consumes [`SidebarViewState`] if installed in this window.
pub fn try_use_sidebar_state() -> Option<SidebarViewState> {
    try_consume_context::<SidebarViewState>()
}

/// Subtle colored badge tint for known sample favicon icon names, matching the crisp colored site favicons in the
/// reference screenshots while falling back to a neutral surface when a tab has no favicon.
pub fn favicon_badge_colors(favicon: Option<&str>, theme: &ResolvedTheme) -> (Color, Color) {
    let (badge_rgba, fg) = match favicon {
        Some("mail") => (Rgba::rgb(42, 166, 214), Color::WHITE),
        Some("code") => (Rgba::rgb(32, 174, 128), Color::WHITE),
        Some("sparkles") | Some("palette") => (Rgba::rgb(228, 72, 134), Color::WHITE),
        Some("flame") => (Rgba::rgb(236, 122, 36), Color::WHITE),
        Some("book") => (Rgba::rgb(52, 122, 232), Color::WHITE),
        Some("terminal") => (Rgba::rgb(112, 108, 212), Color::WHITE),
        Some("compass") => (Rgba::rgb(56, 152, 206), Color::WHITE),
        _ => {
            let bg = match theme.scheme {
                ResolvedScheme::Dark => Rgba::from_rgb_alpha(255, 255, 255, 0.10),
                ResolvedScheme::Light => Rgba::from_rgb_alpha(0, 0, 0, 0.08),
            };
            let icon_fg = match theme.scheme {
                ResolvedScheme::Dark => Rgba::from_rgb_alpha(255, 255, 255, 0.72).to_color(),
                ResolvedScheme::Light => Rgba::from_rgb_alpha(30, 34, 48, 0.72).to_color(),
            };
            return (bg.to_color(), icon_fg);
        }
    };
    (badge_rgba.to_color(), fg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_click_selects_only_the_clicked_tabs() {
        let mut selected = Vec::new();
        toggle_in_selection(&mut selected, TabId(3));
        toggle_in_selection(&mut selected, TabId(5));
        assert_eq!(selected, vec![TabId(3), TabId(5)]);
        toggle_in_selection(&mut selected, TabId(3));
        assert_eq!(selected, vec![TabId(5)]);
    }

    #[test]
    fn compute_tab_selection_range_handles_forward_and_backward() {
        let ordered = [TabId(1), TabId(2), TabId(3), TabId(4), TabId(5)];
        assert_eq!(
            compute_tab_selection_range(&ordered, TabId(2), TabId(4)),
            vec![TabId(2), TabId(3), TabId(4)]
        );
        assert_eq!(
            compute_tab_selection_range(&ordered, TabId(4), TabId(2)),
            vec![TabId(2), TabId(3), TabId(4)]
        );
        assert_eq!(
            compute_tab_selection_range(&ordered, TabId(99), TabId(3)),
            vec![TabId(3)]
        );
    }

    #[test]
    fn alt_scroll_snaps_every_discrete_notch_and_accumulates_smooth_pixels() {
        let mut acc = 0.0;
        // Discrete mouse wheel up (+53) snaps to previous space (-1) every notch.
        assert_eq!(alt_scroll_space_step(53.0, WheelSource::Line, &mut acc), Some(-1));
        assert_eq!(alt_scroll_space_step(53.0, WheelSource::Line, &mut acc), Some(-1));
        // Discrete mouse wheel down (-53) snaps to next space (+1) every notch.
        assert_eq!(alt_scroll_space_step(-53.0, WheelSource::Line, &mut acc), Some(1));
        assert_eq!(alt_scroll_space_step(-53.0, WheelSource::Line, &mut acc), Some(1));

        // Smooth pixel scroll accumulates until threshold (40px) before snapping once.
        assert_eq!(alt_scroll_space_step(-15.0, WheelSource::Pixel, &mut acc), None);
        assert_eq!(alt_scroll_space_step(-15.0, WheelSource::Pixel, &mut acc), None);
        assert_eq!(alt_scroll_space_step(-15.0, WheelSource::Pixel, &mut acc), Some(1));
        assert_eq!(acc, 0.0);

        // Reversing direction resets accumulated partial travel.
        assert_eq!(alt_scroll_space_step(-25.0, WheelSource::Pixel, &mut acc), None);
        assert_eq!(alt_scroll_space_step(20.0, WheelSource::Pixel, &mut acc), None);
        assert_eq!(alt_scroll_space_step(25.0, WheelSource::Pixel, &mut acc), Some(-1));
    }
}
