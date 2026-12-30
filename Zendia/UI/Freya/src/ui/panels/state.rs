/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Per-window reactive state for Zendia's side panel dock host (`DockHostState`).
//!
//! Tracks which side panels are open (or animating closed) in this window, keyboard focus, per-panel hover/slide
//! auto-hide state, live resize drag preview, and view-local overlays for the agent and web chat panels.

use super::auto_hide::PanelZone;
use super::resolve_open_dock_panels;
use crate::ui::theme::motion;
use freya::prelude::*;
use std::collections::{BTreeMap, BTreeSet};
use zendia_browser_core::agent::{AGENT_PANEL_ID, AGENTS_PANEL_ID, InstructionAttachment};
use zendia_browser_core::contributions::{SidePanelId, SidePanelLayout, SidePanelSide};
use zendia_browser_core::events::ViewRequest;
use zendia_browser_core::mention::MentionBook;
use zendia_browser_core::model::{BrowserModel, TabId};
use zendia_browser_core::webchat::WEBCHAT_PANEL_ID;

/// How far around a closed Slide panel's stick something dragged still opens it.
const SLIDE_HANDLE_DRAG_REACH: f32 = 16.0;

/// Microphone dictation state inside the agent composer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DictationState {
    #[default]
    Idle,
    Listening,
    Processing,
}

/// Window-local reactive state shared between [`WindowShell`], [`DockFrame`], [`AgentPanel`], and toolbar chrome.
#[derive(Clone, Copy, PartialEq)]
pub struct DockHostState {
    /// Side panels currently open in this window (in open order; last is most recently focused).
    pub open_panels: State<Vec<SidePanelId>>,
    /// Side panels currently playing their `180ms` close animation before unmounting (`DF-01`).
    pub closing_panels: State<BTreeMap<SidePanelId, u64>>,
    /// Sequence counter for cancelling stale close-unmount timers when a panel re-opens mid-close.
    pub closing_seq: State<u64>,
    /// Side panel that currently holds keyboard focus (shows the 2px inner accent ring).
    pub focused_panel: State<Option<SidePanelId>>,
    /// Whether the floating Model & Effort card popover is open inside the agent panel.
    pub model_card_open: State<bool>,
    /// Whether the Model card is showing the searchable model list sub-view instead of Effort + Context.
    pub model_card_list_view: State<bool>,
    /// Whether a provider sub-menu inside the Model card list sub-view is currently open.
    pub model_card_submenu_open: State<bool>,
    /// Whether the Agent switcher popover is open inside the agent panel header.
    pub agent_picker_open: State<bool>,
    /// Whether the Other chats popover is open inside the agent panel header.
    pub others_picker_open: State<bool>,
    /// Whether the New Agent chat popover is open inside the cross-window Agents panel header.
    pub agents_new_picker_open: State<bool>,
    /// Whether the full-panel Instructions overlay page is open inside the agent panel.
    pub instructions_open: State<bool>,
    /// Count of currently open native OS file picker dialogs so Slide-mode panels stay pinned open while picking.
    pub file_picker_depth: State<u32>,
    /// Whether the Accounts dropdown menu is open inside the web chat panel.
    pub webchat_accounts_open: State<bool>,
    /// Whether the inline Add custom site bar is open inside the web chat panel.
    pub webchat_add_site_open: State<bool>,
    /// Live dictation button state in the composer.
    pub dictation: State<DictationState>,
    /// Live width override while the user is dragging a panel's edge resize grip.
    pub resize_preview: State<Option<(SidePanelId, f32)>>,
    /// Set of slide-mode panels whose pointer is currently inside their frame (`DF-13`).
    pub slide_pointer_inside: State<BTreeSet<SidePanelId>>,
    /// Slide-mode panels the pointer has been in since they opened: only these hide when it leaves (`DF-13`).
    pub slide_visited: State<BTreeSet<SidePanelId>>,
    /// Slide-mode panels whose web page was typed into since they opened.
    pub slide_typed: State<BTreeSet<SidePanelId>>,
    /// Whether the primary button is down on the page from a press that took the keyboard from a Slide-mode panel.
    pub page_press_held: State<bool>,
    /// Where each mounted floating or sliding panel rests.
    pub panel_zones: State<BTreeMap<SidePanelId, PanelZone>>,
    /// Per-panel sequence counters for cancelling stale slide-hide or slide-handle-open timers (`DF-13`).
    pub slide_timer_seq: State<BTreeMap<SidePanelId, u64>>,
    /// Set of panels currently being edge-resized so Slide auto-hide stays paused (`DF-08`, `DF-13`).
    pub slide_resizing: State<BTreeSet<SidePanelId>>,
    /// True while a text input or sub-overlay inside the agent panel requests slide auto-hide to stay paused.
    pub slide_keep_open: State<bool>,
    /// Measured global `(min_x, min_y, width, height)` hit-rect of each currently mounted closed Slide handle stick,
    /// keyed by `(panel_id, side == SidePanelSide::Right)`. Read with `.peek()` in pointer handlers so hovering a
    /// stick suppresses compact-sidebar edge reveal without causing re-renders.
    #[allow(clippy::type_complexity)]
    pub slide_handle_rects: State<BTreeMap<(SidePanelId, bool), (f32, f32, f32, f32)>>,
    /// Measured width of the window's page stage (body excluding sidebar), used for Split fallback checks.
    pub stage_width: State<f32>,
    /// Measured global `(x, y, width, height)` of the model chip trigger for anchoring the model card.
    pub model_chip_anchor: State<Option<(f32, f32, f32, f32)>>,
    /// Freezes agent motion on a fixed frame for deterministic gallery snapshots (`false` = live).
    pub freeze_motion: State<bool>,
    /// Optional pre-populated composer text override (used by gallery fixtures and live editing).
    pub composer_text: State<String>,
    /// Optional sample attachments currently staged in the composer.
    pub staged_attachments: State<Vec<InstructionAttachment>>,
    /// The tabs behind the `@name` tokens of every composer draft in this window.
    pub mention_book: State<MentionBook>,
    /// Tabs asked to be mentioned (a drop, the tab menu), written into the composer by the agent panel.
    pub pending_mentions: State<Vec<TabId>>,
    /// Where the composer's caret goes next (a byte offset), set with new composer text and taken by the field.
    pub composer_caret: State<Option<usize>>,
    /// Timestamp of the last Escape key consumed by a side-panel overlay or dock frame, preventing
    /// multiple Escape handlers from dismissing two layers in a single keypress.
    pub last_escape_handled: State<Option<std::time::Instant>>,
    /// Timestamp of the last pointer press inside selectable panel text (e.g. an Agent reply), preventing the
    /// panel's focus-change effect from immediately stealing keyboard focus back to the composer input.
    pub last_panel_text_selection: State<Option<std::time::Instant>>,
}

impl DockHostState {
    /// Returns whether `panel_id` is currently open in this window (excludes panels animating closed).
    pub fn is_open(&self, panel_id: &SidePanelId) -> bool {
        self.open_panels.read().iter().any(|id| id == panel_id)
    }

    /// Returns whether the built-in agent panel (`zendia.agent`) is currently open.
    pub fn is_agent_open(&self) -> bool {
        self.open_panels.read().iter().any(|id| id.0 == AGENT_PANEL_ID)
    }

    /// Returns whether the built-in cross-window agents panel (`zendia.agents`) is currently open.
    pub fn is_agents_open(&self) -> bool {
        self.open_panels.read().iter().any(|id| id.0 == AGENTS_PANEL_ID)
    }

    /// Returns whether the built-in web chat panel (`zendia.webchat`) is currently open.
    pub fn is_webchat_open(&self) -> bool {
        self.open_panels.read().iter().any(|id| id.0 == WEBCHAT_PANEL_ID)
    }

    /// Returns every mounted panel in render order as `(panel_id, is_closing)`.
    pub fn visible_panels(&self) -> Vec<(SidePanelId, bool)> {
        let open = self.open_panels.read();
        let closing = self.closing_panels.read();
        let mut out: Vec<(SidePanelId, bool)> = open.iter().cloned().map(|id| (id, false)).collect();
        for id in closing.keys() {
            if !open.contains(id) {
                out.push((id.clone(), true));
            }
        }
        out
    }

    /// Returns whether `panel_id` currently holds keyboard focus.
    pub fn is_focused(&self, panel_id: &SidePanelId) -> bool {
        self.focused_panel.read().as_ref() == Some(panel_id)
    }

    /// Opens `panel_id` (moving it to the top of open panels) and optionally gives it focus (`XPN-05`).
    ///
    /// When `focus` is `false` (for example, opening a Slide panel via edge hover), any existing focus on another
    /// panel is preserved rather than cleared.
    pub fn open_panel_with_focus(&mut self, panel_id: SidePanelId, focus: bool) {
        if self.closing_panels.peek().contains_key(&panel_id) {
            let mut closing = self.closing_panels.peek().clone();
            closing.remove(&panel_id);
            self.closing_panels.set(closing);
        }
        let mut open = self.open_panels.peek().clone();
        // Asked for on purpose, or asked for again: it waits for the pointer. A hovered stick opens without focus and has
        // already marked the panel visited.
        if (focus || open.contains(&panel_id)) && !self.is_slide_pointer_inside(&panel_id) {
            self.summon_slide_panel(&panel_id);
        }
        open.retain(|id| id != &panel_id);
        open.push(panel_id.clone());
        self.open_panels.set(open);
        if focus {
            self.focused_panel.set_if_modified(Some(panel_id));
        }
    }

    /// Opens `panel_id` (moving it to the top of open panels) and gives it focus.
    pub fn open_panel(&mut self, panel_id: SidePanelId) {
        self.open_panel_with_focus(panel_id, true);
    }

    /// Closes `panel_id` (keeping it mounted for its `180ms` exit animation) and returns `true` if it held focus.
    pub fn close_panel(&mut self, panel_id: &SidePanelId) -> bool {
        let mut open = self.open_panels.peek().clone();
        let before = open.len();
        open.retain(|id| id != panel_id);
        let was_open = open.len() != before;
        if was_open {
            self.open_panels.set(open);
            // Keep mounted briefly for the 180ms ease-in exit animation (DF-01), except in static gallery snapshots.
            if !*self.freeze_motion.peek() {
                let seq = self.closing_seq.peek().wrapping_add(1);
                self.closing_seq.set(seq);
                let mut closing = self.closing_panels.peek().clone();
                closing.insert(panel_id.clone(), seq);
                self.closing_panels.set(closing);
                let mut closing_state = self.closing_panels;
                let pid = panel_id.clone();
                spawn(async move {
                    timer(motion::DOCK_CLOSE).await;
                    if closing_state.peek().get(&pid) == Some(&seq) {
                        let mut next = closing_state.peek().clone();
                        next.remove(&pid);
                        closing_state.set(next);
                    }
                });
            }
        }

        let was_focused = self.focused_panel.peek().as_ref() == Some(panel_id);
        if was_focused {
            self.focused_panel.set(None);
        }

        self.set_slide_pointer_inside(panel_id, false);
        self.set_slide_resizing(panel_id, false);
        self.summon_slide_panel(panel_id);
        if self.slide_typed.peek().contains(panel_id) {
            self.slide_typed.write().remove(panel_id);
        }

        if panel_id.0 == AGENT_PANEL_ID {
            self.model_card_open.set_if_modified(false);
            self.model_card_list_view.set_if_modified(false);
            self.model_card_submenu_open.set_if_modified(false);
            self.agent_picker_open.set_if_modified(false);
            self.others_picker_open.set_if_modified(false);
            self.instructions_open.set_if_modified(false);
            self.slide_keep_open.set_if_modified(false);
        } else if panel_id.0 == AGENTS_PANEL_ID {
            self.agents_new_picker_open.set_if_modified(false);
        } else if panel_id.0 == WEBCHAT_PANEL_ID {
            self.webchat_accounts_open.set_if_modified(false);
            self.webchat_add_site_open.set_if_modified(false);
        }
        was_focused
    }

    /// Toggles `panel_id` open or closed, returning `true` if it is now open. Other open panels stay open beside it.
    pub fn toggle_panel(&mut self, panel_id: SidePanelId) -> bool {
        if self.open_panels.peek().contains(&panel_id) {
            self.close_panel(&panel_id);
            false
        } else {
            self.open_panel(panel_id);
            true
        }
    }

    /// Focuses `panel_id` (or clears focus when `None`).
    pub fn set_focus(&mut self, panel_id: Option<SidePanelId>) {
        self.focused_panel.set_if_modified(panel_id);
    }

    /// Closes all transient side-panel popovers (model card, agent/chat pickers, web chat accounts menu).
    pub fn close_popovers(&mut self) {
        self.model_card_open.set_if_modified(false);
        self.model_card_list_view.set_if_modified(false);
        self.model_card_submenu_open.set_if_modified(false);
        self.agent_picker_open.set_if_modified(false);
        self.others_picker_open.set_if_modified(false);
        self.agents_new_picker_open.set_if_modified(false);
        self.webchat_accounts_open.set_if_modified(false);
    }

    /// Marks the current Escape keypress as already handled by a side-panel overlay or frame.
    pub fn mark_escape_handled(&mut self) {
        self.last_escape_handled.set(Some(std::time::Instant::now()));
    }

    /// Returns whether an Escape keypress was already consumed within the current event dispatch.
    pub fn escape_recently_handled(&self) -> bool {
        self.last_escape_handled
            .peek()
            .is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(30))
    }

    /// Marks that the user just interacted with selectable text inside a side panel so the composer does not
    /// immediately steal focus away from that selection when the panel gains focus.
    pub fn mark_panel_text_selection(&mut self) {
        self.last_panel_text_selection.set(Some(std::time::Instant::now()));
    }

    /// Returns whether the user interacted with selectable panel text within the last 250 ms.
    pub fn recently_selected_panel_text(&self) -> bool {
        self.last_panel_text_selection
            .peek()
            .is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(250))
    }

    /// Records whether the pointer is inside slide-mode `panel_id`.
    pub fn set_slide_pointer_inside(&mut self, panel_id: &SidePanelId, inside: bool) {
        let already = self.slide_pointer_inside.peek().contains(panel_id);
        if already != inside {
            let mut next = self.slide_pointer_inside.peek().clone();
            if inside {
                next.insert(panel_id.clone());
            } else {
                next.remove(panel_id);
            }
            self.slide_pointer_inside.set(next);
        }
    }

    /// Returns whether the pointer is currently inside slide-mode `panel_id`.
    pub fn is_slide_pointer_inside(&self, panel_id: &SidePanelId) -> bool {
        self.slide_pointer_inside.peek().contains(panel_id)
    }

    /// Notes that the pointer reached slide-mode `panel_id`, so that leaving it hides it.
    pub fn mark_slide_visited(&mut self, panel_id: &SidePanelId) {
        if !self.slide_visited.peek().contains(panel_id) {
            self.slide_visited.write().insert(panel_id.clone());
        }
    }

    /// Returns whether the pointer has been in slide-mode `panel_id` since it opened.
    pub fn is_slide_visited(&self, panel_id: &SidePanelId) -> bool {
        self.slide_visited.peek().contains(panel_id)
    }

    /// Has slide-mode `panel_id` wait for the pointer before leaving hides it, dropping any hide already waiting.
    pub fn summon_slide_panel(&mut self, panel_id: &SidePanelId) {
        if self.slide_visited.peek().contains(panel_id) {
            self.slide_visited.write().remove(panel_id);
            self.bump_slide_timer_seq(panel_id);
        }
    }

    /// Notes that the web page in slide-mode `panel_id` was typed into.
    pub fn mark_slide_typed(&mut self, panel_id: &SidePanelId) {
        if !self.slide_typed.peek().contains(panel_id) {
            self.slide_typed.write().insert(panel_id.clone());
        }
    }

    /// Returns whether `panel_id` has the keyboard and something is being written in it: a draft or an attachment
    /// in the agent's composer, or a web chat that was typed into (its page doesn't tell what is still unsent).
    pub fn is_typing_in_panel(&self, panel_id: &SidePanelId) -> bool {
        if self.focused_panel.peek().as_ref() != Some(panel_id) {
            return false;
        }
        if panel_id.0 == AGENT_PANEL_ID {
            !self.composer_text.peek().trim().is_empty() || !self.staged_attachments.peek().is_empty()
        } else {
            self.slide_typed.peek().contains(panel_id)
        }
    }

    /// Takes the keyboard from the focused panel for a press of the primary button on the page, and returns whether the
    /// website must not get the click: it only puts a Slide-mode panel away. The page card and the page's surface both
    /// hear the press, in no fixed order, so the answer stays the same until [`Self::release_page_press`].
    pub fn hold_page_press(&mut self, model: &BrowserModel) -> bool {
        let from_slide = resolve_open_dock_panels(model, *self, *self.stage_width.peek())
            .iter()
            .any(|panel| panel.focused && panel.effective_layout == SidePanelLayout::Slide);
        if from_slide {
            self.page_press_held.set(true);
        }
        self.set_focus(None);
        *self.page_press_held.peek()
    }

    /// Returns whether the press on the page is one the website must not get.
    pub fn is_page_press_held(&self) -> bool {
        *self.page_press_held.peek()
    }

    /// Ends the press on the page.
    pub fn release_page_press(&mut self) {
        self.page_press_held.set_if_modified(false);
    }

    /// Records where `panel_id` rests. One that moved to the other side left the pointer behind, so it waits for it.
    pub fn set_panel_zone(&mut self, panel_id: &SidePanelId, zone: PanelZone) {
        let previous = self.panel_zones.peek().get(panel_id).copied();
        if previous == Some(zone) {
            return;
        }
        if previous.is_some_and(|prev| prev.side != zone.side) {
            self.summon_slide_panel(panel_id);
        }
        self.panel_zones.write().insert(panel_id.clone(), zone);
    }

    /// Forgets where `panel_id` rested when its frame unmounts.
    pub fn remove_panel_zone(&mut self, panel_id: &SidePanelId) {
        if self.panel_zones.peek().contains_key(panel_id) {
            self.panel_zones.write().remove(panel_id);
        }
    }

    /// Returns where `panel_id` rests, once it was laid out.
    pub fn panel_zone(&self, panel_id: &SidePanelId) -> Option<PanelZone> {
        self.panel_zones.peek().get(panel_id).copied()
    }

    /// Returns whether the point is in another open panel on the same side as `panel_id`.
    pub fn is_point_in_panel_beside(&self, panel_id: &SidePanelId, x: f32, y: f32) -> bool {
        let zones = self.panel_zones.peek();
        let Some(side) = zones.get(panel_id).map(|zone| zone.side) else {
            return false;
        };
        let open = self.open_panels.peek();
        zones
            .iter()
            .any(|(id, zone)| id != panel_id && zone.side == side && open.contains(id) && zone.keeps(x, y))
    }

    /// Increments and returns the per-panel slide timer sequence number for `panel_id`.
    pub fn bump_slide_timer_seq(&mut self, panel_id: &SidePanelId) -> u64 {
        let mut map = self.slide_timer_seq.peek().clone();
        let next = map.get(panel_id).copied().unwrap_or(0).wrapping_add(1);
        map.insert(panel_id.clone(), next);
        self.slide_timer_seq.set(map);
        next
    }

    /// Returns the current per-panel slide timer sequence number for `panel_id`.
    pub fn slide_timer_seq_for(&self, panel_id: &SidePanelId) -> u64 {
        self.slide_timer_seq.peek().get(panel_id).copied().unwrap_or(0)
    }

    /// Records whether `panel_id` is actively being resized.
    pub fn set_slide_resizing(&mut self, panel_id: &SidePanelId, active: bool) {
        let already = self.slide_resizing.peek().contains(panel_id);
        if already != active {
            let mut next = self.slide_resizing.peek().clone();
            if active {
                next.insert(panel_id.clone());
            } else {
                next.remove(panel_id);
            }
            self.slide_resizing.set(next);
        }
    }

    /// Returns whether `panel_id` is currently being resized.
    pub fn is_slide_resizing(&self, panel_id: &SidePanelId) -> bool {
        self.slide_resizing.peek().contains(panel_id)
    }

    /// Returns whether any side panel is currently being dragged/resized.
    pub fn is_any_panel_resizing(&self) -> bool {
        !self.slide_resizing.peek().is_empty()
    }

    /// Records the measured global hit-rect `(min_x, min_y, width, height)` of a mounted closed Slide handle stick.
    pub fn set_slide_handle_rect(&mut self, panel_id: &SidePanelId, side: SidePanelSide, rect: (f32, f32, f32, f32)) {
        let key = (panel_id.clone(), side == SidePanelSide::Right);
        let unchanged = self.slide_handle_rects.peek().get(&key).is_some_and(|prev| {
            (prev.0 - rect.0).abs() <= 0.5
                && (prev.1 - rect.1).abs() <= 0.5
                && (prev.2 - rect.2).abs() <= 0.5
                && (prev.3 - rect.3).abs() <= 0.5
        });
        if !unchanged {
            let mut next = self.slide_handle_rects.peek().clone();
            next.insert(key, rect);
            self.slide_handle_rects.set(next);
        }
    }

    /// Removes a closed Slide handle stick's measured hit-rect when its handle unmounts.
    pub fn remove_slide_handle_rect(&mut self, panel_id: &SidePanelId, side: SidePanelSide) {
        let key = (panel_id.clone(), side == SidePanelSide::Right);
        if self.slide_handle_rects.peek().contains_key(&key) {
            let mut next = self.slide_handle_rects.peek().clone();
            next.remove(&key);
            self.slide_handle_rects.set(next);
        }
    }

    /// Returns whether global window point `(gx, gy)` lies over any mounted closed Slide handle stick on `side`.
    pub fn is_point_in_slide_handle(&self, side: SidePanelSide, gx: f32, gy: f32) -> bool {
        let side_is_right = side == SidePanelSide::Right;
        let open = self.open_panels.peek();
        self.slide_handle_rects
            .peek()
            .iter()
            .any(|((panel_id, is_right), &rect)| {
                *is_right == side_is_right && !open.contains(panel_id) && slide_handle_rect_contains(rect, gx, gy)
            })
    }

    /// Returns whether something dragged to the point (`gx`, `gy`) is at `panel_id`'s closed stick. A drag is hard to steer
    /// into the narrow gutter without leaving the window, so the page right beside the stick counts too.
    pub fn is_drag_at_slide_handle(&self, panel_id: &SidePanelId, side: SidePanelSide, gx: f32, gy: f32) -> bool {
        let key = (panel_id.clone(), side == SidePanelSide::Right);
        self.slide_handle_rects
            .peek()
            .get(&key)
            .is_some_and(|&rect| slide_handle_takes_drag(rect, gx, gy))
    }

    /// Returns whether something dragged to the point (`gx`, `gy`) is at any closed stick on `side`.
    pub fn is_drag_at_any_slide_handle(&self, side: SidePanelSide, gx: f32, gy: f32) -> bool {
        let side_is_right = side == SidePanelSide::Right;
        self.slide_handle_rects
            .peek()
            .iter()
            .any(|((_, is_right), &rect)| *is_right == side_is_right && slide_handle_takes_drag(rect, gx, gy))
    }

    /// Returns `true` when any side panel surface is actively capturing text input (composer, model search,
    /// instructions editor, or web chat add-site field). Used by the window key handler so vim/global bindings do not
    /// intercept typing.
    pub fn captures_text_input(&self) -> bool {
        if *self.webchat_add_site_open.peek() {
            return true;
        }
        if self.open_panels.peek().is_empty() {
            return false;
        }
        self.focused_panel.peek().is_some()
            || *self.model_card_open.peek()
            || *self.instructions_open.peek()
            || *self.slide_keep_open.peek()
    }

    /// Returns the effective display width for `panel_id`, using any live resize-drag preview first.
    pub fn preview_width_for(&self, panel_id: &SidePanelId) -> Option<f32> {
        let preview = self.resize_preview.read();
        preview
            .as_ref()
            .and_then(|(id, width)| (id == panel_id).then_some(*width))
    }

    /// Applies a view request that opens or closes side panels or the agent panel's model card and instructions page.
    ///
    /// Returns `true` when a previously focused panel was closed so the caller can return keyboard focus to the
    /// active page surface (`XPN-01`).
    pub fn apply_request(&mut self, request: &ViewRequest) -> bool {
        match request {
            ViewRequest::PanelOpen { panel_id, focus } => {
                self.open_panel_with_focus(panel_id.clone(), *focus);
                false
            }
            ViewRequest::PanelClose { panel_id } => self.close_panel(panel_id),
            ViewRequest::PanelToggle { panel_id } => {
                if self.open_panels.peek().contains(panel_id) {
                    self.close_panel(panel_id)
                } else {
                    self.open_panel(panel_id.clone());
                    false
                }
            }
            ViewRequest::AgentModelCard => {
                let agent_id = SidePanelId::new(AGENT_PANEL_ID);
                if !self.is_open(&agent_id) {
                    self.open_panel(agent_id);
                }
                let next = !*self.model_card_open.peek();
                self.model_card_open.set(next);
                if next {
                    self.model_card_list_view.set_if_modified(false);
                    self.model_card_submenu_open.set_if_modified(false);
                    self.agent_picker_open.set_if_modified(false);
                    self.others_picker_open.set_if_modified(false);
                }
                false
            }
            ViewRequest::AgentMention { tab_ids } => {
                let agent_id = SidePanelId::new(AGENT_PANEL_ID);
                self.open_panel_with_focus(agent_id, true);
                self.instructions_open.set_if_modified(false);
                self.pending_mentions.write().extend(tab_ids.iter().copied());
                false
            }
            ViewRequest::AgentInstructions => {
                let agent_id = SidePanelId::new(AGENT_PANEL_ID);
                if !self.is_open(&agent_id) {
                    self.open_panel(agent_id);
                }
                self.instructions_open.set_if_modified(true);
                self.model_card_open.set_if_modified(false);
                self.model_card_submenu_open.set_if_modified(false);
                self.agent_picker_open.set_if_modified(false);
                self.others_picker_open.set_if_modified(false);
                false
            }
            ViewRequest::WebChatAccountsToggle => {
                let wc_id = SidePanelId::new(WEBCHAT_PANEL_ID);
                if !self.is_open(&wc_id) {
                    self.open_panel(wc_id);
                }
                let next = !*self.webchat_accounts_open.peek();
                self.webchat_accounts_open.set(next);
                if next {
                    self.webchat_add_site_open.set_if_modified(false);
                }
                false
            }
            _ => false,
        }
    }
}

fn slide_handle_takes_drag((x, y, w, h): (f32, f32, f32, f32), gx: f32, gy: f32) -> bool {
    let reach = SLIDE_HANDLE_DRAG_REACH;
    slide_handle_rect_contains((x - reach, y - reach, w + reach * 2.0, h + reach * 2.0), gx, gy)
}

/// Installs [`DockHostState`] into Freya context for the current window or gallery fixture.
pub fn use_provide_dock_state() -> DockHostState {
    let state = DockHostState {
        open_panels: use_state(Vec::new),
        closing_panels: use_state(BTreeMap::new),
        closing_seq: use_state(|| 0u64),
        focused_panel: use_state(|| None),
        model_card_open: use_state(|| false),
        model_card_list_view: use_state(|| false),
        model_card_submenu_open: use_state(|| false),
        agent_picker_open: use_state(|| false),
        others_picker_open: use_state(|| false),
        agents_new_picker_open: use_state(|| false),
        instructions_open: use_state(|| false),
        file_picker_depth: use_state(|| 0u32),
        webchat_accounts_open: use_state(|| false),
        webchat_add_site_open: use_state(|| false),
        dictation: use_state(|| DictationState::Idle),
        resize_preview: use_state(|| None),
        slide_pointer_inside: use_state(BTreeSet::new),
        slide_visited: use_state(BTreeSet::new),
        slide_typed: use_state(BTreeSet::new),
        page_press_held: use_state(|| false),
        panel_zones: use_state(BTreeMap::new),
        slide_timer_seq: use_state(BTreeMap::new),
        slide_resizing: use_state(BTreeSet::new),
        slide_keep_open: use_state(|| false),
        slide_handle_rects: use_state(BTreeMap::new),
        stage_width: use_state(|| 1120.0f32),
        model_chip_anchor: use_state(|| None),
        freeze_motion: use_state(|| false),
        composer_text: use_state(String::new),
        staged_attachments: use_state(Vec::new),
        mention_book: use_state(MentionBook::default),
        pending_mentions: use_state(Vec::new),
        composer_caret: use_state(|| None),
        last_escape_handled: use_state(|| None),
        last_panel_text_selection: use_state(|| None),
    };
    use_provide_context(move || state);
    state
}

/// Looks up [`DockHostState`] if a parent window or gallery fixture provided one.
pub fn try_use_dock_state() -> Option<DockHostState> {
    try_consume_context::<DockHostState>()
}

/// Returns whether global window point `(gx, gy)` hits a measured Slide handle stick rect `(rx, ry, rw, rh)`.
///
/// Includes a `1px` horizontal tolerance so subpixel rounding at the outer window edge (`x = 0` or `x = width`)
/// never leaks a stick hover through to the compact sidebar edge trigger.
pub fn slide_handle_rect_contains(rect: (f32, f32, f32, f32), gx: f32, gy: f32) -> bool {
    let (rx, ry, rw, rh) = rect;
    rw > 0.5 && rh > 0.5 && gx >= rx - 1.0 && gx <= rx + rw + 1.0 && gy >= ry && gy <= ry + rh
}
