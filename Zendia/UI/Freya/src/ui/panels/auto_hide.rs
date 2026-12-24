/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! When a Slide-mode side panel hides (`DF-13`, `Documentation/SidePanels.md`).
//!
//! A panel only hides for a pointer that left it, so one opened by a key, a button or an agent waits until the pointer
//! has been in it. A click on the page hides it at any time, except while [`panel_is_busy`]; when the panel had the
//! keyboard, that click doesn't reach the website ([`DockHostState::hold_page_press`]). While something is dragged no
//! panel hides ([`DragWatch`]).

use super::state::DockHostState;
use super::{FLOAT_INSET, SLIDE_WINDOW_EDGE_GAP};
use crate::ui::chrome::sidebar::{SidebarViewState, try_use_sidebar_state};
use crate::ui::core_view::CoreView;
use crate::ui::dnd::{DragContextState, try_use_drag_context};
use crate::ui::page::PageSurfaceContext;
use crate::ui::theme::motion;
use freya::prelude::*;
use zendia_browser_core::agent::{AGENT_PANEL_ID, AGENTS_PANEL_ID};
use zendia_browser_core::contributions::{SidePanelId, SidePanelSide};
use zendia_browser_core::model::{BrowserModel, StepKind};
use zendia_browser_core::webchat::WEBCHAT_PANEL_ID;

use super::DictationState;

/// How far past its page-facing edge the pointer may stray and still count as in the panel.
const LEAVE_SLACK: f32 = 24.0;
/// The most a press on the page may move and still be a click; more is a selection or a drag.
pub const CLICK_TRAVEL: f32 = 6.0;

/// Where a floating or sliding panel rests, in window coordinates. The entrance animation doesn't move it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanelZone {
    /// `(x, y, width, height)` of the card.
    pub rect: (f32, f32, f32, f32),
    pub side: SidePanelSide,
    /// Distance from the side's edge past the panels already docked there.
    pub offset: f32,
}

impl PanelZone {
    /// Whether the point is on the card, or in the gap between it and its window edge.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        self.contains_with_slack(x, y, 0.0)
    }

    /// Whether a pointer that was in the panel still counts as there.
    pub fn keeps(&self, x: f32, y: f32) -> bool {
        self.contains_with_slack(x, y, LEAVE_SLACK)
    }

    fn contains_with_slack(&self, x: f32, y: f32, slack: f32) -> bool {
        let (left, top, width, height) = self.rect;
        if width <= 1.0 || height <= 1.0 {
            return false;
        }
        let edge_gap = if self.offset <= 0.5 {
            FLOAT_INSET + SLIDE_WINDOW_EDGE_GAP
        } else {
            FLOAT_INSET
        };
        let (before, after) = match self.side {
            SidePanelSide::Right => (slack, edge_gap),
            SidePanelSide::Left => (edge_gap, slack),
        };
        let in_x = x >= left - before && x <= left + width + after;
        let in_y = y >= top - FLOAT_INSET && y <= top + height + FLOAT_INSET + SLIDE_WINDOW_EDGE_GAP;
        in_x && in_y
    }
}

/// Whether a press and release on the page is a click there, rather than a selection or a drag.
pub fn is_page_click(down: (f32, f32), up: (f32, f32)) -> bool {
    (down.0 - up.0).hypot(down.1 - up.1) <= CLICK_TRAVEL
}

/// Whether something in the panel needs it open, whatever the pointer does.
pub fn panel_is_busy(model: &BrowserModel, ds: DockHostState, panel_id: &SidePanelId) -> bool {
    if ds.is_slide_resizing(panel_id) || *ds.file_picker_depth.peek() > 0 {
        return true;
    }
    match panel_id.0.as_str() {
        AGENT_PANEL_ID => {
            let pending_confirm = model
                .active_tab
                .and_then(|tid| model.active_conversation_for_tab(tid))
                .is_some_and(|conv| {
                    conv.steps
                        .iter()
                        .any(|s| matches!(s.kind, StepKind::Confirmation { resolved: None, .. }))
                });
            *ds.slide_keep_open.peek()
                || *ds.model_card_open.peek()
                || *ds.agent_picker_open.peek()
                || *ds.others_picker_open.peek()
                || *ds.instructions_open.peek()
                || *ds.dictation.peek() != DictationState::Idle
                || pending_confirm
        }
        AGENTS_PANEL_ID => *ds.agents_new_picker_open.peek(),
        WEBCHAT_PANEL_ID => *ds.webchat_accounts_open.peek() || *ds.webchat_add_site_open.peek(),
        _ => false,
    }
}

/// The drags going on in the window, whoever runs them: Zendia's own and those of other applications, a sidebar tab's or
/// folder's, and a button held since a press on the page (a selection, or a drag only the page knows of).
#[derive(Clone)]
pub struct DragWatch {
    drags: Option<DragContextState>,
    sidebar: Option<SidebarViewState>,
}

impl DragWatch {
    pub fn from_context() -> Self {
        Self {
            drags: try_use_drag_context(),
            sidebar: try_use_sidebar_state(),
        }
    }

    /// Whether anything is being dragged.
    pub fn is_dragging(&self) -> bool {
        self.drags.as_ref().is_some_and(|drags| {
            drags.is_page_held()
                || drags
                    .session
                    .peek()
                    .as_ref()
                    .is_some_and(|drag| !drag.is_gallery_preview)
        }) || self.sidebar.is_some_and(|sidebar| {
            sidebar.drag_state.peek().as_ref().is_some_and(|drag| !drag.is_preview)
                || sidebar.dragging_folder.peek().is_some()
        })
    }

    /// Follows what is dragged. Reactive. On Wayland the compositor has the pointer during a drag, so pointer events don't
    /// tell where it is.
    pub fn follow(&self) -> DragPlace {
        if let Some(drags) = &self.drags
            && let Some(drag) = drags.session.read().as_ref()
            && !drag.is_gallery_preview
        {
            return if drag.outside_source_window {
                DragPlace::Outside
            } else {
                DragPlace::At(drag.pointer_x, drag.pointer_y)
            };
        }
        if let Some(sidebar) = &self.sidebar
            && let Some(drag) = sidebar.drag_state.read().as_ref()
            && !drag.is_preview
        {
            return DragPlace::At(drag.pointer_x, drag.pointer_y);
        }
        DragPlace::Nowhere
    }

    /// Where the pointer was last seen, by its own events or a drag's.
    pub fn last_pointer(&self) -> Option<(f32, f32)> {
        self.drags.as_ref().map(DragContextState::last_pointer)
    }

    /// The primary button went up. Heard before anything that may cancel the release.
    pub fn button_released(&self) {
        if let Some(drags) = &self.drags {
            drags.set_primary_held(false);
        }
    }
}

/// Where a dragged item is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DragPlace {
    /// Nothing is dragged.
    Nowhere,
    /// It left the window and may come back.
    Outside,
    At(f32, f32),
}

/// Follows the pointer for one Slide-mode panel and hides the panel once the pointer has left it.
#[derive(Clone)]
pub struct SlideWatch {
    pub core: CoreView,
    pub dock: DockHostState,
    pub page: Option<PageSurfaceContext>,
    pub panel_id: SidePanelId,
    /// The panel's timer sequence number while a hide is waiting.
    pub pending: State<Option<u64>>,
    /// Whether a mouse button pressed in the panel is still down.
    pub held: State<bool>,
    pub drags: DragWatch,
}

impl SlideWatch {
    /// Takes the pointer's place in the window: cancels a waiting hide, or starts one.
    pub fn pointer_at(&self, x: f32, y: f32) {
        let mut ds = self.dock;
        let id = &self.panel_id;
        let Some(zone) = ds.panel_zone(id) else {
            return;
        };
        if zone.contains(x, y) {
            ds.mark_slide_visited(id);
        }
        // The panels stacked on one side count as one: hiding the outer one would pull the others from under the pointer.
        let inside = zone.keeps(x, y) || ds.is_point_in_panel_beside(id, x, y);
        ds.set_slide_pointer_inside(id, inside);
        if inside || *self.held.peek() || self.drags.is_dragging() {
            if self.is_pending() {
                ds.bump_slide_timer_seq(id);
            }
            return;
        }
        if ds.is_typing_in_panel(id) {
            // Still open when the message is sent: the pointer has to come back before leaving counts again.
            ds.summon_slide_panel(id);
            return;
        }
        if !self.is_pending() && self.may_hide() {
            self.hide_soon();
        }
    }

    fn is_pending(&self) -> bool {
        *self.pending.peek() == Some(self.dock.slide_timer_seq_for(&self.panel_id))
    }

    fn may_hide(&self) -> bool {
        let ds = self.dock;
        ds.is_slide_visited(&self.panel_id)
            && !ds.is_slide_pointer_inside(&self.panel_id)
            && !ds.is_typing_in_panel(&self.panel_id)
            && !*self.held.peek()
            && !self.drags.is_dragging()
            && !panel_is_busy(&self.core.model().peek(), ds, &self.panel_id)
    }

    fn hide_soon(&self) {
        let watch = self.clone();
        let mut ds = self.dock;
        let seq = ds.bump_slide_timer_seq(&self.panel_id);
        let mut pending = self.pending;
        pending.set(Some(seq));
        spawn(async move {
            timer(motion::DOCK_KEEP_HOVER).await;
            if !watch.is_pending() || *pending.peek() != Some(seq) {
                return;
            }
            pending.set(None);
            // A panel that had the keyboard gives it back to the page.
            if watch.may_hide()
                && ds.close_panel(&watch.panel_id)
                && let Some(page) = &watch.page
            {
                page.request_focus_active_surface();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RIGHT: PanelZone = PanelZone {
        rect: (1100.0, 18.0, 480.0, 964.0),
        side: SidePanelSide::Right,
        offset: 0.0,
    };
    const LEFT: PanelZone = PanelZone {
        rect: (18.0, 18.0, 340.0, 964.0),
        side: SidePanelSide::Left,
        offset: 0.0,
    };

    #[test]
    fn zone_is_the_card_and_its_edge_gap() {
        assert!(RIGHT.contains(1300.0, 500.0));
        assert!(RIGHT.contains(1598.0, 500.0));
        assert!(!RIGHT.contains(1095.0, 500.0));
        assert!(!RIGHT.contains(1300.0, 4.0));

        assert!(LEFT.contains(0.0, 500.0));
        assert!(!LEFT.contains(365.0, 500.0));
    }

    #[test]
    fn a_small_overshoot_onto_the_page_is_not_leaving() {
        assert!(RIGHT.keeps(1080.0, 500.0));
        assert!(!RIGHT.keeps(1070.0, 500.0));
        assert!(LEFT.keeps(380.0, 500.0));
        assert!(!LEFT.keeps(390.0, 500.0));
    }

    #[test]
    fn an_unmeasured_panel_holds_no_pointer() {
        let zone = PanelZone {
            rect: (0.0, 0.0, 0.0, 0.0),
            ..LEFT
        };
        assert!(!zone.keeps(0.0, 0.0));
    }

    #[test]
    fn a_drag_on_the_page_is_not_a_click() {
        assert!(is_page_click((400.0, 300.0), (403.0, 302.0)));
        assert!(!is_page_click((400.0, 300.0), (440.0, 300.0)));
    }
}
