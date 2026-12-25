/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What the page card shows: the active tab, or every pane of the active split group, with resize handles, the drop
//! zones a dragged tab can land on, Zendia's tab switch motion and Glance on top.
//!
//! Pane geometry comes from [`zendia_browser_core::split`]; this view adds gaps, rings and motion. Resizing, focusing
//! a pane and dropping a tab are commands. Only drag progress, zoom-in-view, and animation stay here.

use crate::ui::agent::AgentPageControlGlow;
use crate::ui::chrome::layout::PAGE_CARD_RADIUS;
use crate::ui::chrome::menus::{open_tab_context_menu, try_use_menu_state};
use crate::ui::chrome::sidebar::tab_row::DragGhostOverlay;
use crate::ui::chrome::sidebar::{PageDrop, SidebarDragState, try_use_sidebar_state};
use crate::ui::core_view::use_core;
use crate::ui::kit::surface_glass;
use crate::ui::kit::{Icon, IconSize};
use crate::ui::liquid_glass::motion::tokens as glass_motion;
use crate::ui::liquid_glass::spring::use_spring_spec;
use crate::ui::page::gestures::SwipeNavigationOverlay;
use crate::ui::page::glance::{GlanceLayer, GlancePhase};
use crate::ui::page::glance_motion::{self as gm, Box2, Spring, ease_in_out};
use crate::ui::page::load_bar::{LoadBarGap, PageLoadBar};
use crate::ui::page::reader_view::ReaderView;
use crate::ui::page::surface::PageSurface;
use crate::ui::page::surface_store::PageSurfaceContext;
use crate::ui::panels::{active_agent_accent, try_use_dock_state};
use crate::ui::theme::{ThemeRole, motion, use_theme};
use crate::ui::vim::RegionPickerOverlay;
use crate::ui::vim::window_mode::{WindowModeOverlay, active_pane_ring_role};
use freya::animation::*;
use freya::prelude::*;
use std::time::{Duration, Instant};
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::{ConversationStatus, SpaceId, SplitGroup, SplitGroupId, TabId};
use zendia_browser_core::split::{self, DropZone, Glance, GlanceTransition, HandleAxis, PaneRect, SplitNode};
use zendia_browser_core::split_actions::SplitAction;

/// Space between split panes, as in Zen.
pub const SPLIT_GAP: f32 = 6.0;
/// Px along the page's edges where a dragged tab offers no split.
const PAGE_SPLIT_MARGIN: f32 = 32.0;
/// The sidebar width a carried pane's drag preview is sized for, the same as a tab's from a sidebar this wide.
const CARRIED_PANE_WIDTH: f32 = 236.0;
/// A split pane's corners: rounder than a lone page's, so panes read as cards side by side.
const PANE_RADIUS: f32 = 12.0;
const ACTIVE_RING_WIDTH: f32 = 2.0;
const HANDLE_HIT: f32 = 10.0;
const DOUBLE_CLICK_MS: Duration = Duration::from_millis(350);

/// Whether panes show live Hub views or stand-in pages (the gallery has no Hub).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneMode {
    Live,
    Placeholder,
}

/// The page card's contents.
#[derive(Clone, PartialEq)]
pub struct PageArea {
    mode: PaneMode,
    glance_progress: Option<f32>,
    highlight_handle: bool,
    key: DiffKey,
}

impl KeyExt for PageArea {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl PageArea {
    pub fn new(mode: PaneMode) -> Self {
        Self {
            mode,
            glance_progress: None,
            highlight_handle: false,
            key: DiffKey::None,
        }
    }

    /// Pins Glance's open animation at `progress` (for gallery states).
    pub fn glance_progress(mut self, progress: f32) -> Self {
        self.glance_progress = Some(progress);
        self
    }

    /// Draws the first resize handle as if it were being dragged (for gallery states).
    pub fn highlight_handle(mut self, highlight: bool) -> Self {
        self.highlight_handle = highlight;
        self
    }
}

/// One pane on screen: its tab and where it sits, in fractions of the page card.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pane {
    tab_id: TabId,
    rect: PaneRect,
}

fn pane_pixels(rect: PaneRect, size: (f32, f32), in_split: bool) -> (f32, f32, f32, f32) {
    let (width, height) = size;
    if !in_split {
        return (0.0, 0.0, width, height);
    }
    let half = SPLIT_GAP / 2.0;
    let left = rect.x * width + if rect.x > 0.0 { half } else { 0.0 };
    let top = rect.y * height + if rect.y > 0.0 { half } else { 0.0 };
    let right = (rect.x + rect.width) * width - if rect.x + rect.width < 0.999 { half } else { 0.0 };
    let bottom = (rect.y + rect.height) * height - if rect.y + rect.height < 0.999 { half } else { 0.0 };
    (left, top, (right - left).max(0.0), (bottom - top).max(0.0))
}

/// The side of a pane a drop zone covers, in pixels.
fn zone_pixels(pane: (f32, f32, f32, f32), zone: DropZone) -> (f32, f32, f32, f32) {
    let (x, y, w, h) = pane;
    match zone {
        DropZone::Left => (x, y, w / 2.0, h),
        DropZone::Right => (x + w / 2.0, y, w / 2.0, h),
        DropZone::Top => (x, y, w, h / 2.0),
        DropZone::Bottom => (x, y + h / 2.0, w, h / 2.0),
    }
}

/// The pane side a tab carried to `point` (in the page area's own pixels) would land on. Its own pane takes no drop.
fn pane_drop_at(panes: &[Pane], size: (f32, f32), point: (f32, f32), carried: TabId) -> Option<PageDrop> {
    let (px, py) = point;
    panes.iter().find_map(|pane| {
        let (x, y, w, h) = pane_pixels(pane.rect, size, panes.len() > 1);
        let hit = px >= x && px <= x + w && py >= y && py <= y + h;
        (hit && pane.tab_id != carried).then(|| PageDrop {
            target_tab: pane.tab_id,
            zone: split::drop_zone_at((px - x) / w.max(1.0), (py - y) / h.max(1.0)),
        })
    })
}

/// Directional label shown in the accent drop-zone pill (matching Zen's split preview).
pub fn drop_zone_label(zone: DropZone) -> &'static str {
    match zone {
        DropZone::Left => "Split left",
        DropZone::Right => "Split right",
        DropZone::Top => "Split above",
        DropZone::Bottom => "Split below",
    }
}

/// What Glance is doing on screen, which the page area times.
#[derive(Clone, Debug, PartialEq)]
struct GlanceRun {
    glance: Glance,
    phase: RunPhase,
    /// The change that started it, so a new one restarts the clock.
    seq: u64,
    /// When it started: the clock below only asks for frames, as its value lags a frame behind a new run.
    started: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RunPhase {
    Opening,
    Open,
    Closing,
    /// The Glance became the tab: the page pulses once (`#animateFullOpen`).
    Expanding,
}

impl RunPhase {
    /// How long the phase's longest motion runs.
    fn duration_ms(self) -> f32 {
        match self {
            Self::Opening => gm::opening_spring()
                .duration_ms
                .max(gm::ANIMATION_MS - gm::BUTTONS_IN_MS + Spring::new(gm::BUTTONS_IN_MS, 0.0).duration_ms),
            Self::Open => 1.0,
            Self::Closing => gm::ANIMATION_MS
                .max(closing_background_spring().duration_ms)
                .max(Spring::new(gm::BUTTONS_OUT_MS, gm::BUTTONS_OUT_BOUNCE).duration_ms),
            Self::Expanding => gm::EXPAND_MS,
        }
    }
}

/// The page behind springs back over two thirds of Glance's duration (`#animateParentBackgroundClose`).
fn closing_background_spring() -> Spring {
    Spring::new(gm::ANIMATION_MS / 1.5, 0.0)
}

/// The next run after Glance changed for `transition`, `shown` being the Glance now over the active tab.
fn next_glance_run(
    previous: Option<GlanceRun>,
    shown: Option<Glance>,
    transition: GlanceTransition,
    seq: u64,
) -> Option<GlanceRun> {
    let started = Instant::now();
    let open = |glance: Glance| GlanceRun {
        glance,
        phase: RunPhase::Open,
        seq,
        started,
    };
    match transition {
        GlanceTransition::Opened => match shown {
            Some(glance) => Some(GlanceRun {
                glance,
                phase: RunPhase::Opening,
                seq,
                started,
            }),
            // It opened over a tab in the background.
            None => previous,
        },
        GlanceTransition::Closed => match (shown, previous) {
            (Some(glance), _) => Some(open(glance)),
            (None, Some(previous)) if previous.phase != RunPhase::Closing => Some(GlanceRun {
                glance: previous.glance,
                phase: RunPhase::Closing,
                seq,
                started,
            }),
            (None, previous) => previous,
        },
        GlanceTransition::Expanded => previous.map(|previous| GlanceRun {
            glance: previous.glance,
            phase: RunPhase::Expanding,
            seq,
            started,
        }),
        GlanceTransition::Split | GlanceTransition::Shown | GlanceTransition::Hidden => shown.map(open),
        GlanceTransition::Updated => match (shown, previous) {
            (Some(glance), Some(previous)) => Some(GlanceRun { glance, ..previous }),
            (shown, _) => shown.map(open),
        },
    }
}

impl Component for PageArea {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let sidebar_state = try_use_sidebar_state();
        let page_ctx = try_consume_context::<PageSurfaceContext>();
        let drag_ctx = crate::ui::dnd::try_use_drag_context();
        let mut area = use_state(|| (0.0f32, 0.0f32, 0.0f32, 0.0f32));
        // The download button over videos: the last video reported, kept while the pointer is on the button or its menu is open.
        let media_button_hovered = use_state(|| false);
        let media_button_menu_open = use_state(|| false);
        let mut last_media = use_state(|| None::<zendia_browser_core::downloads::video::MediaHover>);
        // The Picture-in-Picture hover toggle on the right edge of videos >= 45 s.
        let pip_toggle_hovered = use_state(|| false);
        let mut last_pip_hover = use_state(|| None::<zendia_browser_core::pip::PipHoverToggle>);
        let resize_preview = use_state(|| None::<(SplitGroupId, SplitNode)>);
        let rearrange_drag = use_state(|| None::<TabId>);
        // Where a pane carried by its handle is: the pointer, and the pane side it would land on. Unset until it moves.
        let rearrange_over = use_state(|| None::<((f32, f32), Option<PageDrop>)>);
        let mut last_key = use_state(|| None::<(bool, u64)>);
        let mut last_active = use_state(|| None::<TabId>);
        let mut last_space = use_state(|| None::<SpaceId>);
        let mut last_switch = use_state(|| None::<Instant>);
        let mut slide = use_state(|| (0u64, 0.0f32));
        // Pending live-tab switch waiting for the newly selected Hub view to paint within `motion::TAB_PENDING`.
        let mut pending_slide = use_state(|| None::<(u64, f32, Instant)>);

        let (
            panes,
            active_tree,
            group,
            active_tab,
            active_tab_url,
            active_tab_view_id,
            active_space,
            order,
            motion_enabled,
            glance,
            glance_parents,
            glance_transition,
            sidebar_side,
            dom_fullscreen_tab,
        ) = {
            use crate::ui::core_view::SliceMask;
            let model = core.read_slices(SliceMask::TABS | SliceMask::SPACES | SliceMask::LAYOUT);
            let dom_fullscreen_tab = model.fullscreen.dom_fullscreen_tab;
            if let Some(fs_tab) = dom_fullscreen_tab {
                let (fs_url, fs_view_id) = model
                    .tab(fs_tab)
                    .map(|t| (t.url.clone(), t.view_id))
                    .unwrap_or_default();
                (
                    vec![Pane {
                        tab_id: fs_tab,
                        rect: PaneRect {
                            x: 0.0,
                            y: 0.0,
                            width: 1.0,
                            height: 1.0,
                        },
                    }],
                    None,
                    None,
                    Some(fs_tab),
                    fs_url,
                    fs_view_id,
                    model.active_space,
                    model.tabs_in_active_space_order(),
                    false,
                    None,
                    Vec::new(),
                    None,
                    model.layout.sidebar_side,
                    Some(fs_tab),
                )
            } else {
                let group = model.active_split_group().cloned();
                let active_tree: Option<SplitNode> = group.as_ref().and_then(|grp| match &*resize_preview.read() {
                    Some((id, preview_tree)) if *id == grp.id => Some(preview_tree.clone()),
                    _ => split::effective_group_tree(grp),
                });
                let panes: Vec<Pane> = match (&group, &active_tree) {
                    (Some(_), Some(tree)) => split::tree_pane_rects(tree)
                        .into_iter()
                        .map(|(tab_id, rect)| Pane { tab_id, rect })
                        .collect(),
                    _ => model
                        .active_tab
                        .map(|tab_id| Pane {
                            tab_id,
                            rect: PaneRect {
                                x: 0.0,
                                y: 0.0,
                                width: 1.0,
                                height: 1.0,
                            },
                        })
                        .into_iter()
                        .collect(),
                };
                let (active_url, active_view_id) = model
                    .active_tab()
                    .map(|t| (t.url.clone(), t.view_id))
                    .unwrap_or_default();
                (
                    panes,
                    active_tree,
                    group,
                    model.active_tab,
                    active_url,
                    active_view_id,
                    model.active_space,
                    model.tabs_in_active_space_order(),
                    model.layout.tab_switch_motion,
                    model.glance.clone(),
                    model
                        .glances
                        .iter()
                        .filter_map(|glance| glance.parent_tab_id)
                        .collect::<Vec<TabId>>(),
                    model.glance_transition,
                    model.layout.sidebar_side,
                    None,
                )
            }
        };
        let in_dom_fullscreen = dom_fullscreen_tab.is_some();

        // Glance's runs: what changed decides how it moves (`ZenGlanceManager.mjs`), and each run has its own clock.
        let mut glance_run = use_state(|| {
            glance.clone().map(|glance| GlanceRun {
                glance,
                phase: RunPhase::Open,
                seq: 0,
                started: Instant::now(),
            })
        });
        let mut glance_seen = use_state(|| glance_transition.map(|(seq, _)| seq));
        let glance_changed_now = glance_transition.map(|(seq, _)| seq) != *glance_seen.peek();
        if glance_changed_now && let Some((seq, transition)) = glance_transition {
            let next = next_glance_run(glance_run.peek().clone(), glance.clone(), transition, seq);
            glance_run.set(next);
            glance_seen.set(Some(seq));
        }
        let run = glance_run.read().clone();
        let run_key = run.as_ref().map(|run| (run.seq, run.phase as u8));
        let glance_clock = use_animation_with_dependencies(&run_key, move |conf, key| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let total = key
                .map(|(_, phase)| match phase {
                    0 => RunPhase::Opening,
                    2 => RunPhase::Closing,
                    3 => RunPhase::Expanding,
                    _ => RunPhase::Open,
                })
                .map_or(1.0, RunPhase::duration_ms);
            AnimNum::new(0.0, total)
                .duration(Duration::from_secs_f32(total / 1000.0))
                .function(Function::Linear)
        });
        // Reading the clock keeps the frames coming while a run moves.
        let _ = glance_clock.get().value();
        let glance_elapsed = run
            .as_ref()
            .map_or(0.0, |run| run.started.elapsed().as_secs_f32() * 1000.0);
        // A finished run settles: an opened Glance is open, a closed one and an expanded one are gone.
        let run = run.and_then(|run| {
            let done = glance_elapsed >= run.phase.duration_ms();
            match (run.phase, done) {
                (RunPhase::Opening, true) => Some(GlanceRun {
                    phase: RunPhase::Open,
                    ..run
                }),
                (RunPhase::Closing | RunPhase::Expanding, true) => None,
                _ => Some(run),
            }
        });
        let glance_moving = run.as_ref().is_some_and(|run| run.phase != RunPhase::Open);

        let active_zoom = group
            .as_ref()
            .and_then(|g| g.zoomed_tab.filter(|z| g.tab_ids.contains(z)));
        let is_resizing = resize_preview.read().is_some();

        let is_empty_url = |url: &str| url.is_empty() || url == "about:blank" || url == "about:newtab";

        // Zendia's tab switch motion: the page slides in from below when the new tab sits below the old one in the
        // sidebar, and from above otherwise. Suppressed on intra-split switches, key repeat (<90ms), space switches,
        // empty/newtab pages, or while Glance is open. Live tabs without a painted frame wait up to `TAB_PENDING`.
        let shown_key = group
            .as_ref()
            .map(|g| (true, g.id.0))
            .or(active_tab.map(|t| (false, t.0)));
        if *last_key.peek() != shown_key {
            let now = Instant::now();
            let repeat = last_switch
                .peek()
                .is_some_and(|at| now.duration_since(at) < motion::TAB_REPEAT);
            let same_space = *last_space.peek() == active_space;
            let previous = *last_active.peek();
            // Glance moves its own way into and out of its tab, as the old Zendia's tab motion left it to.
            let glance_involved = glance.is_some()
                || glance_changed_now
                || glance_moving
                || previous.is_some_and(|tab| glance_parents.contains(&tab));
            let suppress = !motion_enabled || repeat || !same_space || glance_involved || is_empty_url(&active_tab_url);
            pending_slide.set_if_modified(None);
            if !suppress
                && last_key.peek().is_some()
                && let (Some(from), Some(to)) = (previous, active_tab)
                && let (Some(from_index), Some(to_index)) = (
                    order.iter().position(|id| *id == from),
                    order.iter().position(|id| *id == to),
                )
                && from_index != to_index
            {
                let direction = if to_index > from_index { 1.0 } else { -1.0 };
                let needs_paint_wait = self.mode == PaneMode::Live
                    && active_tab_view_id.is_some_and(|vid| {
                        !crate::frames::has_presented_frame(vid)
                            && page_ctx
                                .as_ref()
                                .is_some_and(|ctx| ctx.surfaces().peek().get(&vid).is_none_or(|s| !s.has_frame))
                    });
                if needs_paint_wait && let Some(vid) = active_tab_view_id {
                    let started_at = now;
                    pending_slide.set(Some((vid, direction, started_at)));
                    spawn(async move {
                        timer(motion::TAB_PENDING).await;
                        if pending_slide
                            .peek()
                            .is_some_and(|(id, _, at)| id == vid && at == started_at)
                        {
                            pending_slide.set(None);
                        }
                    });
                } else {
                    let seq = slide.peek().0 + 1;
                    slide.set((seq, direction));
                }
            }
            last_switch.set(Some(now));
            last_key.set(shown_key);
        }
        if *last_active.peek() != active_tab {
            last_active.set(active_tab);
            let mut media_hovered = media_button_hovered;
            media_hovered.set_if_modified(false);
            let mut media_menu_open = media_button_menu_open;
            media_menu_open.set_if_modified(false);
            let mut pip_hovered = pip_toggle_hovered;
            pip_hovered.set_if_modified(false);
        }
        if *last_space.peek() != active_space {
            last_space.set(active_space);
        }

        // Release a pending live-tab slide once the newly selected view presents a frame within `motion::TAB_PENDING`.
        let current_pending = *pending_slide.read();
        if let Some((target_vid, direction, started_at)) = current_pending
            && let Some(ctx) = &page_ctx
        {
            let has_frame = crate::frames::has_presented_frame(target_vid)
                || ctx
                    .surfaces()
                    .read()
                    .get(&target_vid)
                    .is_some_and(|surface| surface.has_frame);
            if has_frame {
                pending_slide.set(None);
                if started_at.elapsed() <= motion::TAB_PENDING {
                    let seq = slide.peek().0 + 1;
                    slide.set((seq, direction));
                }
            }
        }

        let (slide_seq, slide_direction) = *slide.read();
        let slide_anim = use_animation_with_dependencies(&slide_seq, move |conf, _| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            AnimNum::new(0.0, 1.0)
                .duration(motion::TAB_SLIDE)
                .ease(Ease::Out)
                .function(motion::ease_out_fn())
        });
        let fade_anim = use_animation_with_dependencies(&slide_seq, move |conf, _| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            AnimNum::new(motion::TAB_FADE_FROM, 1.0)
                .duration(motion::TAB_FADE)
                .ease(Ease::Out)
                .function(motion::ease_out_fn())
        });
        let slide_t = slide_anim.get().value().clamp(0.0, 1.0);
        let slide_offset = slide_direction * motion::TAB_SLIDE_PX * (1.0 - slide_t);
        let slide_opacity = fade_anim.get().value().clamp(0.0, 1.0);

        // The page behind Glance shrinks and fades on the opening spring, and springs back on close.
        let pinned_progress = (!in_dom_fullscreen)
            .then_some(self.glance_progress)
            .flatten()
            .filter(|_| glance.is_some());
        let (behind_scale, behind_opacity, expand_scale) = if in_dom_fullscreen {
            (1.0, 1.0, 1.0)
        } else {
            match (pinned_progress, run.as_ref().map(|run| run.phase)) {
                (Some(progress), _) => {
                    let p = progress.clamp(0.0, 1.0);
                    (
                        1.0 + (gm::BACKGROUND_SCALE - 1.0) * p,
                        1.0 + (gm::BACKGROUND_OPACITY - 1.0) * p,
                        1.0,
                    )
                }
                (None, Some(RunPhase::Opening)) => {
                    let p = gm::opening_spring().at(glance_elapsed);
                    (
                        1.0 + (gm::BACKGROUND_SCALE - 1.0) * p,
                        (1.0 + (gm::BACKGROUND_OPACITY - 1.0) * p).clamp(0.0, 1.0),
                        1.0,
                    )
                }
                (None, Some(RunPhase::Open)) => (gm::BACKGROUND_SCALE, gm::BACKGROUND_OPACITY, 1.0),
                (None, Some(RunPhase::Closing)) => {
                    let p = closing_background_spring().at(glance_elapsed);
                    (
                        gm::BACKGROUND_SCALE + (1.0 - gm::BACKGROUND_SCALE) * p,
                        (gm::BACKGROUND_OPACITY + (1.0 - gm::BACKGROUND_OPACITY) * p).clamp(0.0, 1.0),
                        1.0,
                    )
                }
                (None, Some(RunPhase::Expanding)) => {
                    let p = ease_in_out((glance_elapsed / gm::EXPAND_MS).clamp(0.0, 1.0));
                    let pulse = if p < 0.5 {
                        1.0 + (gm::EXPAND_SCALE - 1.0) * (p * 2.0)
                    } else {
                        gm::EXPAND_SCALE + (1.0 - gm::EXPAND_SCALE) * ((p - 0.5) * 2.0)
                    };
                    (1.0, 1.0, pulse)
                }
                (None, None) => (1.0, 1.0, 1.0),
            }
        };
        let glance_layer_phase = if in_dom_fullscreen {
            None
        } else {
            match (pinned_progress, run.as_ref().map(|run| run.phase)) {
                (Some(progress), _) if progress >= 1.0 => Some((GlancePhase::Open, 0.0)),
                (Some(progress), _) => Some((GlancePhase::Opening, progress * gm::opening_spring().duration_ms)),
                (None, Some(RunPhase::Opening)) => Some((GlancePhase::Opening, glance_elapsed)),
                (None, Some(RunPhase::Open)) => Some((GlancePhase::Open, 0.0)),
                (None, Some(RunPhase::Closing)) => Some((GlancePhase::Closing, glance_elapsed)),
                _ => None,
            }
        };
        let show_glance_layer = glance_layer_phase.is_some();

        let (origin_x, origin_y, width, height) = *area.read();
        let size = (width, height);
        let in_split = group.is_some();

        // While a sidebar tab is dragged directly over the visible page area (never through an overlaid floating
        // sidebar or panel), work out which pane side it would land on.
        let drag_panes = panes.clone();
        let update_page_drop = move |gx: f32, gy: f32| {
            let Some(state) = sidebar_state else {
                return;
            };
            let mut drag = state.drag_state;
            let Some(current) = drag.peek().clone() else {
                return;
            };
            if current.is_preview {
                return;
            }
            if state.is_over_sidebar(gx, gy) {
                state.clear_page_drop();
                return;
            }
            let (ox, oy, w, h) = *area.peek();
            let px = gx - ox;
            let py = gy - oy;
            // A margin along the page's edges offers no split, so a tab dragged a little past the sidebar (on its way
            // to a folder, or back) isn't split by accident: a split asks for the pointer well onto the page.
            let m = PAGE_SPLIT_MARGIN;
            let inside = w > 2.0 * m && h > 2.0 * m && (m..=w - m).contains(&px) && (m..=h - m).contains(&py);
            let next = inside
                .then(|| pane_drop_at(&drag_panes, (w, h), (px, py), current.tab_id))
                .flatten();
            if next.is_some() {
                state.clear_group_merge();
            }
            if current.page_drop != next
                && let Some(current) = drag.write().as_mut()
            {
                current.page_drop = next;
            }
        };
        let update_page_drop_over = update_page_drop.clone();
        let on_pointer_over = move |e: Event<PointerEventData>| {
            update_page_drop_over(e.global_location().x as f32, e.global_location().y as f32);
        };
        let on_pointer_move = move |e: Event<PointerEventData>| {
            update_page_drop(e.global_location().x as f32, e.global_location().y as f32);
        };
        let on_pointer_out = move |_: Event<PointerEventData>| {
            if let Some(state) = sidebar_state {
                state.clear_page_drop();
            }
        };

        // A pane carried by its handle previews and lands as a sidebar tab dragged onto the page does.
        let carry_panes = panes.clone();
        let carry_zoomed = active_zoom.is_some();
        let on_global_pointer_move = move |e: Event<PointerEventData>| {
            let mut over = rearrange_over;
            let Some(source) = *rearrange_drag.peek() else {
                return;
            };
            let (gx, gy) = (e.global_location().x as f32, e.global_location().y as f32);
            let (ox, oy, w, h) = *area.peek();
            let covered = carry_zoomed || sidebar_state.is_some_and(|state| state.is_over_sidebar(gx, gy));
            let drop = (!covered)
                .then(|| pane_drop_at(&carry_panes, (w, h), (gx - ox, gy - oy), source))
                .flatten();
            over.set_if_modified(Some(((gx, gy), drop)));
        };
        let drop_core = core.clone();
        let on_global_pointer_up = move |_: Event<PointerEventData>| {
            let (mut source, mut over) = (rearrange_drag, rearrange_over);
            let Some(tab_id) = source.write().take() else {
                return;
            };
            if let Some((_, Some(drop))) = over.write().take() {
                drop_core.invoke_or_log(Command::SplitDrop {
                    tab_id,
                    target_tab_id: drop.target_tab,
                    zone: drop.zone,
                });
            }
        };
        let on_global_key_down = move |e: Event<KeyboardEventData>| {
            let (mut source, mut over) = (rearrange_drag, rearrange_over);
            if matches!(e.key, Key::Named(NamedKey::Escape)) && source.peek().is_some() {
                source.set(None);
                over.set(None);
            }
        };

        let mut content = rect().width(Size::fill()).height(Size::fill());
        if slide_offset.abs() > 0.01 {
            content = content.offset_y(slide_offset);
        }
        let total_opacity = slide_opacity * behind_opacity;
        if (total_opacity - 1.0).abs() > 0.001 {
            content = content.opacity(total_opacity);
        }
        let total_scale = behind_scale * expand_scale;
        if (total_scale - 1.0).abs() > 0.001 {
            content = content.scale((total_scale, total_scale));
        }
        if show_glance_layer {
            // `.zen-glance-background`: the page behind is its own rounded, shadowed card while it shrinks.
            content = content
                .corner_radius(CornerRadius::new_all(PAGE_CARD_RADIUS))
                .overflow(Overflow::Clip)
                .shadow(
                    Shadow::new()
                        .x(0.0)
                        .y(3.0)
                        .blur(8.0)
                        .color(Color::from_argb(61, 0, 0, 0)),
                );
        }

        for pane in &panes {
            let is_zoomed = active_zoom == Some(pane.tab_id);
            if active_zoom.is_some() && !is_zoomed {
                continue;
            }
            let (x, y, w, h) = if is_zoomed {
                (0.0, 0.0, width, height)
            } else {
                pane_pixels(pane.rect, size, in_split)
            };
            content = content.child(SplitPaneView {
                tab_id: pane.tab_id,
                group: group.clone(),
                left: x,
                top: y,
                width: if width > 0.0 { w } else { 0.0 },
                height: if height > 0.0 { h } else { 0.0 },
                fill: width <= 0.0,
                active: Some(pane.tab_id) == active_tab,
                in_split,
                is_resizing,
                zoomed: is_zoomed,
                rearrange_drag,
                mode: self.mode,
            });
        }

        if let (Some(group), Some(tree)) = (&group, &active_tree)
            && width > 0.0
            && active_zoom.is_none()
        {
            for (position, handle) in split::tree_split_handles(tree).into_iter().enumerate() {
                content = content.child(SplitHandleView {
                    group_id: group.id,
                    tree: tree.clone(),
                    handle,
                    area: (origin_x, origin_y, width, height),
                    preview: resize_preview,
                    highlight: self.highlight_handle && position == 0,
                    slot: position,
                });
            }
        }

        // Each pane says how its own load goes, in the gap above it: the window's gap for the top row, the gap
        // between panes lower down. The panes that are not active say it more quietly.
        if in_split && width > 0.0 {
            let top_gap = LoadBarGap::current();
            for pane in &panes {
                let is_zoomed = active_zoom == Some(pane.tab_id);
                if active_zoom.is_some() && !is_zoomed {
                    continue;
                }
                let (x, y, w, _) = if is_zoomed {
                    (0.0, 0.0, width, height)
                } else {
                    pane_pixels(pane.rect, size, in_split)
                };
                content = content.child(PageLoadBar {
                    tab_id: pane.tab_id,
                    left: x,
                    right: (width - x - w).max(0.0),
                    top: y,
                    gap: if y > 0.5 { SPLIT_GAP } else { top_gap },
                    dim: Some(pane.tab_id) != active_tab,
                });
            }
        }

        let dnd_split_drop = drag_ctx
            .as_ref()
            .and_then(|ctx| ctx.hovered_split_edge())
            .map(|(target_tab, zone)| PageDrop { target_tab, zone });
        let drop_target = sidebar_state
            .and_then(|state| state.drag_state.read().clone())
            .and_then(|drag| drag.page_drop)
            .or(dnd_split_drop)
            .or_else(|| (*rearrange_over.read()).and_then(|(_, drop)| drop))
            .and_then(|drop| {
                let pane = panes.iter().find(|pane| pane.tab_id == drop.target_tab)?;
                Some((
                    zone_pixels(pane_pixels(pane.rect, size, in_split), drop.zone),
                    drop.zone,
                ))
            });
        let drop_overlay = drop_target.map(|(bounds, zone)| SplitDropZoneOverlay { bounds, zone }.into_element());

        // The carried pane follows the pointer as a dragged sidebar tab does, saying what releasing will do.
        let carried_pane = (*rearrange_over.read()).and_then(|((pointer_x, pointer_y), page_drop)| {
            let tab_id = (*rearrange_drag.read())?;
            let model = core.read_slices(crate::ui::core_view::SliceMask::TABS);
            let tab = model.tab(tab_id)?;
            Some(DragGhostOverlay {
                drag: SidebarDragState {
                    tab_id,
                    tab_title: tab.display_title(),
                    tab_favicon: tab.favicon.clone(),
                    tab_favicon_image: tab.favicon_image.clone(),
                    pointer_x,
                    pointer_y,
                    target: None,
                    page_drop,
                    panel_drop: None,
                    is_preview: false,
                },
                sidebar_width: CARRIED_PANE_WIDTH,
            })
        });

        // Keep DragContextState updated with global logical bounds of every visible pane (and its live Hub view_id).
        if let Some(ref dnd) = drag_ctx {
            let (ox, oy, w, h) = *area.peek();
            if w > 1.0 && h > 1.0 {
                let model = core.model().peek();
                let pane_rects: Vec<crate::ui::dnd::PagePaneDropRect> = panes
                    .iter()
                    .map(|pane| {
                        let (px, py, pw, ph) = pane_pixels(pane.rect, (w, h), in_split);
                        let view_id = model.tab(pane.tab_id).and_then(|t| t.view_id);
                        crate::ui::dnd::PagePaneDropRect {
                            tab_id: pane.tab_id,
                            view_id,
                            bounds: crate::ui::dnd::RectBounds {
                                x: ox + px,
                                y: oy + py,
                                width: pw,
                                height: ph,
                            },
                        }
                    })
                    .collect();
                dnd.register_page_area(
                    crate::ui::dnd::RectBounds {
                        x: ox,
                        y: oy,
                        width: w,
                        height: h,
                    },
                    pane_rects,
                );
            }
        }

        // NB: Zen's share links get no preview card: without a share server there is nothing true to show (the card
        //     showed a sample space), so the link's own page loads (`ShareReceiveOverlay` stays in the gallery).

        let media_button_menu_hint = try_consume_context::<crate::ui::page::media_button::MediaButtonMenuHint>()
            .map(|h| *h.0.read())
            .unwrap_or(false);
        let media_button = {
            let now = core
                .read_slices(crate::ui::core_view::SliceMask::DOWNLOADS)
                .media_hover
                .clone();
            if now.is_some() && *last_media.peek() != now {
                last_media.set(now.clone());
            }
            let shown = now.or_else(|| {
                if *media_button_hovered.read() || *media_button_menu_open.read() {
                    last_media.peek().clone()
                } else {
                    None
                }
            });
            shown.and_then(|h| {
                let pane = panes.iter().find(|pane| pane.tab_id == h.tab_id)?;
                let (x, y, w, ph) = pane_pixels(pane.rect, size, in_split);
                let (lookup, feedback) = {
                    let m = core.read_slices(crate::ui::core_view::SliceMask::DOWNLOADS);
                    (m.media_lookup.clone(), m.media_feedback.clone())
                };
                Some(
                    crate::ui::page::media_button::MediaButton {
                        video: (x + h.x * w, y + h.y * ph, h.width * w, h.height * ph),
                        file_label: h.src.is_some().then(|| h.label()),
                        is_video: h.is_video,
                        protected: h.protected,
                        page_dark: h.page_dark,
                        corner: h.corner.clone().unwrap_or_else(|| "top-right".into()),
                        area_width: size.0,
                        area_height: size.1,
                        lookup,
                        feedback,
                        hovered: media_button_hovered,
                        menu_open: media_button_menu_open,
                        initial_menu_open: media_button_menu_hint,
                    }
                    .into_element(),
                )
            })
        };
        let pip_toggle = {
            let now = core
                .read_slices(crate::ui::core_view::SliceMask::MEDIA)
                .pip_hover_toggle
                .clone();
            if now.is_some() && *last_pip_hover.peek() != now {
                last_pip_hover.set(now.clone());
            }
            let shown = now.or_else(|| {
                if *pip_toggle_hovered.read() {
                    last_pip_hover.peek().clone()
                } else {
                    None
                }
            });
            shown.and_then(|h| {
                let pane = panes.iter().find(|pane| pane.tab_id == h.tab_id)?;
                let (x, y, w, ph) = pane_pixels(pane.rect, size, in_split);
                let (vx, vy, vw, vh) = h.video_rect;
                Some(
                    crate::ui::page::pip_toggle::PipVideoToggle {
                        tab_id: h.tab_id,
                        video_ref: h.video_ref,
                        video: (x + vx * w, y + vy * ph, vw * w, vh * ph),
                        page_dark: h.page_dark,
                        hovered: pip_toggle_hovered,
                        force_expanded: false,
                    }
                    .into_element(),
                )
            })
        };
        let glance_layer = glance_layer_phase.and_then(|(phase, elapsed_ms)| {
            let glance = match &run {
                Some(run) if pinned_progress.is_none() => {
                    // The shown Glance's latest state (its confirmation), while it is the one running.
                    glance
                        .clone()
                        .filter(|shown| shown.tab_id == run.glance.tab_id)
                        .unwrap_or_else(|| run.glance.clone())
                }
                _ => glance.clone()?,
            };
            let parent = glance.parent_tab_id;
            let parent_box = panes
                .iter()
                .find(|pane| Some(pane.tab_id) == parent)
                .map(|pane| {
                    let (x, y, w, h) = pane_pixels(pane.rect, size, in_split);
                    Box2 {
                        x,
                        y,
                        width: w,
                        height: h,
                    }
                })
                .unwrap_or(Box2 {
                    x: 0.0,
                    y: 0.0,
                    width,
                    height,
                });
            let parent_view = parent.and_then(|parent| core.model().peek().tab(parent).and_then(|tab| tab.view_id));
            let window_height = Platform::get().current_window().root_size.peek().height;
            Some(
                GlanceLayer {
                    glance,
                    phase,
                    elapsed_ms,
                    area: size,
                    parent_box,
                    parent_view,
                    window_height,
                    sidebar_side,
                    mode: self.mode,
                }
                .into_element(),
            )
        });

        rect()
            .width(Size::fill())
            .height(Size::fill())
            .on_sized(move |e: Event<SizedEventData>| {
                let next = (e.area.min_x(), e.area.min_y(), e.area.width(), e.area.height());
                if *area.peek() != next {
                    area.set(next);
                }
            })
            .on_pointer_over(on_pointer_over)
            .on_pointer_move(on_pointer_move)
            .on_pointer_out(on_pointer_out)
            .on_global_pointer_move(on_global_pointer_move)
            .on_global_pointer_up(on_global_pointer_up)
            .on_global_key_down(on_global_key_down)
            .child(content)
            .maybe_child((!in_dom_fullscreen).then_some(drop_overlay).flatten())
            .maybe_child((!in_dom_fullscreen).then_some(WindowModeOverlay { area: size }))
            .maybe_child(glance_layer)
            .child(RegionPickerOverlay)
            .maybe_child((!in_dom_fullscreen).then_some(media_button).flatten())
            .maybe_child((!in_dom_fullscreen).then_some(pip_toggle).flatten())
            .maybe_child(carried_pane)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Animated drop-zone highlight and directional accent pill (`SV-03`, `SV-04`).
#[derive(Clone, PartialEq)]
struct SplitDropZoneOverlay {
    bounds: (f32, f32, f32, f32),
    zone: DropZone,
}

impl Component for SplitDropZoneOverlay {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let target = self.bounds;
        let mut from = use_state(|| target);
        let start = *from.peek();
        let rect_key = (
            target.0.to_bits(),
            target.1.to_bits(),
            target.2.to_bits(),
            target.3.to_bits(),
        );
        let rect_anim = use_animation_with_dependencies(&rect_key, move |conf, _| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            AnimNum::new(0.0, 1.0)
                .duration(motion::SPLIT_DROP_ZONE)
                .ease(Ease::Out)
                .function(motion::ease_out_fn())
        });
        let pill_anim = use_animation(move |conf| {
            conf.on_creation(OnCreation::Run);
            AnimNum::new(0.0, 1.0)
                .duration(Duration::from_millis(150))
                .ease(Ease::Out)
                .function(motion::ease_out_fn())
        });
        if *from.peek() != target {
            from.set(target);
        }

        let t = rect_anim.get().value().clamp(0.0, 1.0);
        let lerp = |a: f32, b: f32| a + (b - a) * t;
        let (x, y, w, h) = (
            lerp(start.0, target.0),
            lerp(start.1, target.1),
            lerp(start.2, target.2),
            lerp(start.3, target.3),
        );
        let pt = pill_anim.get().value().clamp(0.0, 1.0);
        let pill_scale = 0.92 + 0.08 * pt;
        let accent = theme.rgba(ThemeRole::Accent);

        rect()
            .layer(Layer::Relative(14))
            .position(Position::new_absolute().left(x + 4.0).top(y + 4.0))
            .width(Size::px((w - 8.0).max(0.0)))
            .height(Size::px((h - 8.0).max(0.0)))
            .interactive(Interactive::No)
            .corner_radius(CornerRadius::new_all(PANE_RADIUS))
            .background(accent.with_alpha(0.18).to_color())
            .border(
                Border::new()
                    .width(2.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(accent.with_alpha(0.85).to_color()),
            )
            .center()
            .child(
                rect()
                    .scale(pill_scale)
                    .opacity(pt)
                    .padding(Gaps::new(6.0, 13.0, 6.0, 12.0))
                    .corner_radius(CornerRadius::new_all(999.0))
                    .background(theme.color(ThemeRole::Accent))
                    .shadow(Shadow::new().y(4.0).blur(14.0).color(Color::from_argb(72, 0, 0, 0)))
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(6.0)
                    .child(Icon::new("split").size(IconSize::Regular).role(ThemeRole::TextOnAccent))
                    .child(
                        label()
                            .text(drop_zone_label(self.zone))
                            .font_size(theme.font_sizes.sm)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(theme.color(ThemeRole::TextOnAccent)),
                    ),
            )
    }
}

/// One pane: a live page or a stand-in, with smooth layout transitions (`SV-03`), active ring, and hover-revealed
/// 3-dot nub + 150ms expandable action chip (`SV-01`, `SV-09`) lifted above live Hub `PageSurface`s.
#[derive(Clone, PartialEq)]
struct SplitPaneView {
    tab_id: TabId,
    group: Option<SplitGroup>,
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    /// Fill the page area before its size is known.
    fill: bool,
    active: bool,
    in_split: bool,
    is_resizing: bool,
    zoomed: bool,
    rearrange_drag: State<Option<TabId>>,
    mode: PaneMode,
}

impl Component for SplitPaneView {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let panel_focused = try_use_dock_state().is_some_and(|ds| ds.focused_panel.read().is_some());
        let tab_id = self.tab_id;
        let mut pane_hovered = use_state(|| false);
        let reduce_motion = crate::ui::liquid_glass::use_glass_appearance().reduce_motion;

        // While a split is resized every pane frosts over with its site's icon in the middle (the pages reflow
        // underneath), materializing on glass's morph springs and clearing when the drag ends.
        let veiled = self.in_split && self.is_resizing;
        let mut veil = use_spring_spec(
            if veiled { 1.0 } else { 0.0 },
            glass_motion::MORPH_OPEN.motion(reduce_motion),
        );
        let mut veil_target = use_state(|| veiled);
        if *veil_target.peek() != veiled {
            veil_target.set(veiled);
            veil.spec(
                if veiled {
                    glass_motion::MORPH_OPEN
                } else {
                    glass_motion::MORPH_CLOSE
                }
                .motion(reduce_motion),
            );
            veil.set(if veiled { 1.0 } else { 0.0 }, false, None);
        }
        let veil_t = veil.value();

        // Smooth 90ms inset transition on split layout switches (disabled during live resize drag for zero lag).
        let target_geom = (self.left, self.top, self.width, self.height);
        let mut prev_geom = use_state(|| target_geom);
        let start_geom = *prev_geom.peek();
        let geom_changed = !self.fill
            && !self.is_resizing
            && start_geom.2 > 0.0
            && target_geom.2 > 0.0
            && ((start_geom.0 - target_geom.0).abs() > 0.5
                || (start_geom.1 - target_geom.1).abs() > 0.5
                || (start_geom.2 - target_geom.2).abs() > 0.5
                || (start_geom.3 - target_geom.3).abs() > 0.5);
        let mut geom_seq = use_state(|| 0u64);
        let mut anim_from = use_state(|| target_geom);
        if geom_changed {
            anim_from.set(start_geom);
            let next = geom_seq.peek().wrapping_add(1);
            geom_seq.set(next);
        }
        if *prev_geom.peek() != target_geom {
            prev_geom.set(target_geom);
        }
        let current_seq = *geom_seq.read();
        let layout_anim = use_animation_with_dependencies(&current_seq, move |conf, _| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            AnimNum::new(0.0, 1.0)
                .duration(motion::SPLIT_LAYOUT)
                .ease(Ease::Out)
                .function(motion::ease_out_fn())
        });
        let lt = if self.is_resizing || self.fill {
            1.0
        } else {
            layout_anim.get().value().clamp(0.0, 1.0)
        };
        let from_g = *anim_from.read();
        let cur_left = from_g.0 + (target_geom.0 - from_g.0) * lt;
        let cur_top = from_g.1 + (target_geom.1 - from_g.1) * lt;
        let cur_width = from_g.2 + (target_geom.2 - from_g.2) * lt;
        let cur_height = from_g.3 + (target_geom.3 - from_g.3) * lt;

        let (
            title,
            url,
            favicon,
            favicon_image,
            active_ring_role,
            reader_status,
            pane_agent_driving,
            pane_agent_accent,
        ) = {
            use crate::ui::core_view::SliceMask;
            let model = core.read_slices(SliceMask::TABS | SliceMask::PAGE | SliceMask::PANELS);
            let (title, url, favicon, favicon_image) = model
                .tab(tab_id)
                .map(|tab| {
                    (
                        tab.display_title(),
                        tab.url.clone(),
                        tab.favicon.clone(),
                        tab.favicon_image.clone(),
                    )
                })
                .unwrap_or_default();
            let reader_status = model.reader_sessions.get(&tab_id).map(|s| s.status.clone());
            let working_conv_agent = model
                .conversations
                .iter()
                .find(|conv| conv.tab_id == Some(tab_id) && conv.status == ConversationStatus::Working)
                .map(|conv| conv.agent_id.0.as_str());
            let driving_agent = model
                .driving_tabs
                .get(&tab_id)
                .map(|id| id.0.as_str())
                .or(working_conv_agent);
            let pane_agent_driving = driving_agent.is_some();
            let pane_agent_accent = driving_agent
                .and_then(|aid| {
                    let key = match aid {
                        "claude-code" | "claude" => "claude",
                        other => other,
                    };
                    theme.agents.get(key).map(|c| c.to_color())
                })
                .unwrap_or_else(|| active_agent_accent(&model, &theme));
            (
                title,
                url,
                favicon,
                favicon_image,
                active_pane_ring_role(&model),
                reader_status,
                pane_agent_driving,
                pane_agent_accent,
            )
        };
        let static_snapshot = try_use_dock_state().is_some_and(|ds| *ds.freeze_motion.read());

        let base_page: Element = match self.mode {
            PaneMode::Live => PageSurface::for_tab(tab_id)
                .key(tab_id.0)
                .width(Size::fill())
                .height(Size::fill())
                .into_element(),
            PaneMode::Placeholder => PlaceholderPage {
                title: title.clone(),
                url,
            }
            .into_element(),
        };

        // Keep PageSurface mounted underneath only while Readability extraction is Loading so WebContent can measure
        // scrollY and paint images; once Ready or Error, swap cleanly to ReaderView so the hidden Hub view pauses.
        let page: Element = match reader_status {
            Some(zendia_browser_core::reader::ReaderSessionStatus::Ready)
            | Some(zendia_browser_core::reader::ReaderSessionStatus::Error(_)) => ReaderView::for_tab(tab_id)
                .key(format!("reader-pane-{}", tab_id.0))
                .width(Size::fill())
                .height(Size::fill())
                .into_element(),
            Some(zendia_browser_core::reader::ReaderSessionStatus::Loading) => rect()
                .width(Size::fill())
                .height(Size::fill())
                .child(base_page)
                .child(
                    rect()
                        .position(Position::new_absolute().left(0.0).top(0.0))
                        .width(Size::percent(100.0))
                        .height(Size::percent(100.0))
                        .layer(Layer::Relative(6))
                        .child(
                            ReaderView::for_tab(tab_id)
                                .key(format!("reader-loading-{}", tab_id.0))
                                .width(Size::fill())
                                .height(Size::fill()),
                        ),
                )
                .into_element(),
            None => base_page,
        };

        let focus_core = core.clone();
        let active = self.active;
        let on_mouse_down = move |_: Event<MouseEventData>| {
            if !active {
                focus_core.invoke_or_log(Command::TabActivate { tab_id });
            }
        };

        let position = if self.fill {
            Position::new_absolute().left(0.0).top(0.0)
        } else {
            Position::new_absolute().left(cur_left).top(cur_top)
        };
        let (width, height) = if self.fill {
            (Size::fill(), Size::fill())
        } else {
            (Size::px(cur_width), Size::px(cur_height))
        };

        // In a split, clip the page to the inner rounded radius inside the 2px ring padding so live web views never
        // paint over the straight edges or rounded corners of the active pane ring.
        let clipped_page: Element = if self.in_split {
            let inner_radius = (PANE_RADIUS - ACTIVE_RING_WIDTH).max(0.0);
            rect()
                .width(Size::fill())
                .height(Size::fill())
                .corner_radius(CornerRadius::new_all(inner_radius))
                .overflow(Overflow::Clip)
                .child(page)
                .child(
                    AgentPageControlGlow::new(pane_agent_driving, pane_agent_accent, inner_radius)
                        .layer_z(15)
                        .static_snapshot(static_snapshot),
                )
                .into_element()
        } else {
            page
        };
        let is_being_rearranged = *self.rearrange_drag.read() == Some(tab_id);

        let mut pane = rect()
            .position(position)
            .width(width)
            .height(height)
            .opacity(if is_being_rearranged { 0.4 } else { 1.0 })
            .overflow(Overflow::Clip)
            .on_pointer_over(move |_| pane_hovered.set_if_modified(true))
            .on_pointer_out(move |_| pane_hovered.set_if_modified(false))
            .on_mouse_down(on_mouse_down)
            .child(clipped_page);

        // In a split, the ring sits in a padding the page never covers, so focusing a pane does not resize its page.
        // DF-03 / XIX-07: Suppress the active split-pane accent ring while a side panel holds focus.
        if self.in_split {
            let ring = if self.active && !panel_focused {
                Border::new()
                    .width(ACTIVE_RING_WIDTH)
                    .alignment(BorderAlignment::Inner)
                    .fill(theme.color(active_ring_role))
            } else {
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(theme.color(ThemeRole::BorderSubtle))
            };
            pane = pane
                .padding(Gaps::new_all(ACTIVE_RING_WIDTH))
                .corner_radius(CornerRadius::new_all(PANE_RADIUS))
                .border(ring)
                // Each pane casts its own shadow, as a lone page's card does.
                .shadow(Shadow::new().y(3.0).blur(8.0).color(Color::from_argb(61, 0, 0, 0)));
        }

        // Lifted above `PageSurface`'s `image(frame)` via `Layer::Relative(12)` so it stays visible over live Hub pages.
        let veil_favicon = favicon.clone();
        let handle = (self.in_split && !self.is_resizing && cur_width > 60.0).then(|| {
            SplitPaneTopHandle {
                tab_id,
                title,
                favicon,
                pane_width: cur_width,
                active: self.active,
                pane_hovered: *pane_hovered.read(),
                zoomed: self.zoomed,
                rearrange_drag: self.rearrange_drag,
                can_unsplit: self.group.is_some(),
            }
            .into_element()
        });

        let resize_veil = (veil_t > 0.01).then(|| {
            let presence = veil_t.clamp(0.0, 1.0);
            // A plain backdrop frost, not refractive glass: glass draws its rim and lens maps for each size on the
            // CPU, and a pane being resized has a new size every frame.
            let tint = theme.color(ThemeRole::Surface);
            let tint = skia_safe::Color::from_argb(
                (f32::from(tint.a()) * 0.42 * presence) as u8,
                tint.r(),
                tint.g(),
                tint.b(),
            );
            let radius = (PANE_RADIUS - ACTIVE_RING_WIDTH).max(0.0);
            let frost = RenderCallback::new(move |ctx| {
                if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                    paint_resize_frost(canvas, ctx.size.width, ctx.size.height, radius, presence, tint);
                }
            });
            rect()
                .position(Position::new_absolute().left(0.0).top(0.0))
                .width(Size::percent(100.0))
                .height(Size::percent(100.0))
                // Over the page's frame, as the pane's top handle is.
                .layer(Layer::Relative(12))
                .interactive(Interactive::No)
                .background(Fill::Callback(frost))
                .center()
                .child(
                    rect()
                        .opacity(presence)
                        // The icon grows in with the spring (a little past full and back).
                        .scale(0.8 + 0.2 * veil_t)
                        .child(
                            crate::ui::chrome::sidebar::favicon::TabFavicon::new(
                                favicon_image.clone(),
                                veil_favicon.clone(),
                            )
                            .tile(44.0, 26.0, 12.0),
                        ),
                )
        });

        pane.child(SwipeNavigationOverlay::for_tab(tab_id))
            .maybe_child(handle)
            .maybe_child(resize_veil)
    }

    fn render_key(&self) -> DiffKey {
        DiffKey::from(&self.tab_id.0)
    }
}

/// The split resize veil: the pane's page frosted behind a wash of the surface colour, faded by `presence`.
fn paint_resize_frost(
    canvas: &skia_safe::Canvas,
    width: f32,
    height: f32,
    radius: f32,
    presence: f32,
    tint: skia_safe::Color,
) {
    use skia_safe::canvas::SaveLayerRec;
    if width <= 0.0 || height <= 0.0 || presence <= 0.0 {
        return;
    }
    let area = skia_safe::Rect::from_wh(width, height);
    let shape = skia_safe::RRect::new_rect_xy(area, radius, radius);
    let count = canvas.save();
    // A layer's bounds are only a hint to Skia: the clip keeps the frost inside the pane.
    canvas.clip_rrect(shape, None, true);
    let sigma = (26.0 * presence).max(0.01);
    if let Some(blur) = skia_safe::image_filters::blur((sigma, sigma), skia_safe::TileMode::Clamp, None, None) {
        canvas.save_layer(&SaveLayerRec::default().bounds(&area).backdrop(&blur));
        canvas.restore();
    }
    let mut paint = skia_safe::Paint::default();
    paint.set_anti_alias(true);
    paint.set_color(tint);
    canvas.draw_rect(area, &paint);
    canvas.restore_to_count(count);
}

/// Hover-revealed 3-dot nub (`120 ms`, accent dots on active pane) and `150 ms`-delayed expandable pane action chip
/// (rearrange drag handle, favicon, title, Fill View/Zoom, Move to Own Tab, Close) (`SV-01`, `SV-09`, `WIN-11`).
#[derive(Clone, PartialEq)]
struct SplitPaneTopHandle {
    tab_id: TabId,
    title: String,
    favicon: Option<String>,
    pane_width: f32,
    active: bool,
    pane_hovered: bool,
    zoomed: bool,
    rearrange_drag: State<Option<TabId>>,
    can_unsplit: bool,
}

impl Component for SplitPaneTopHandle {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let menu_state = try_use_menu_state();
        let mut handle_hovered = use_state(|| false);
        let mut chip_expanded = use_state(|| false);
        let mut chip_flashed = use_state(|| false);
        let mut last_flash_seq = use_state(|| core.model().peek().chip_flash.map(|(_, s)| s).unwrap_or(0));
        let mut hover_gen = use_state(|| 0u64);

        // `1.2 s` pane-chip flash after keyboard split mutations outside Window mode (`WIN-11`).
        let model_flash = core.read_slices(crate::ui::core_view::SliceMask::TABS).chip_flash;
        if let Some((flashed_tab, seq)) = model_flash
            && seq != *last_flash_seq.peek()
        {
            last_flash_seq.set(seq);
            if flashed_tab == self.tab_id {
                chip_flashed.set_if_modified(true);
                let mut flash_state = chip_flashed;
                let observed_seq = last_flash_seq;
                spawn(async move {
                    timer(Duration::from_millis(1200)).await;
                    if *observed_seq.peek() == seq {
                        flash_state.set_if_modified(false);
                    }
                });
            } else {
                chip_flashed.set_if_modified(false);
            }
        }

        let expanded = *chip_expanded.read() || *chip_flashed.read();
        let show_nub = (self.pane_hovered || self.zoomed || self.active) && !expanded;
        let nub_anim = use_animation_with_dependencies(&show_nub, move |conf, shown| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *shown { (0.0, 1.0) } else { (1.0, 0.0) };
            AnimNum::new(from, to)
                .duration(motion::SPLIT_NUB_FADE)
                .ease(Ease::Out)
                .function(motion::ease_out_fn())
        });
        let chip_anim = use_animation_with_dependencies(&expanded, move |conf, open| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *open { (0.0, 1.0) } else { (1.0, 0.0) };
            AnimNum::new(from, to)
                .duration(motion::SPLIT_NUB_FADE)
                .ease(Ease::Out)
                .function(motion::ease_out_fn())
        });

        let nub_t = nub_anim.get().value().clamp(0.0, 1.0);
        let chip_t = chip_anim.get().value().clamp(0.0, 1.0);
        let tab_id = self.tab_id;
        let dot_color = if self.active {
            theme.color(ThemeRole::Accent)
        } else {
            theme.faded(ThemeRole::Text, 0.7)
        };

        let on_zone_enter = move |_| {
            handle_hovered.set_if_modified(true);
            let next_gen = hover_gen.peek().wrapping_add(1);
            hover_gen.set(next_gen);
            spawn(async move {
                timer(motion::SPLIT_CHIP_DELAY).await;
                if *hover_gen.peek() == next_gen && *handle_hovered.peek() {
                    chip_expanded.set_if_modified(true);
                }
            });
        };
        let on_zone_leave = move |_| {
            handle_hovered.set_if_modified(false);
            let next_gen = hover_gen.peek().wrapping_add(1);
            hover_gen.set(next_gen);
            chip_expanded.set_if_modified(false);
        };

        let nub = (nub_t > 0.01 && !expanded).then(|| {
            let menu_core = core.clone();
            let nub_scale = 0.85 + 0.15 * nub_t;
            rect().scale(nub_scale).child(
                surface_glass(6.0).presence(nub_t).child(
                    rect()
                        .width(Size::px(30.0))
                        .height(Size::px(11.0))
                        .corner_radius(CornerRadius::new_all(6.0))
                        .cursor(CursorIcon::Pointer)
                        .a11y_role(AccessibilityRole::Button)
                        .a11y_alt("Split pane options")
                        .direction(Direction::Horizontal)
                        .main_align(Alignment::center())
                        .cross_align(Alignment::center())
                        .spacing(3.0)
                        .on_mouse_down(move |e: Event<MouseEventData>| {
                            e.stop_propagation();
                            if e.button == Some(MouseButton::Right) {
                                if let Some(menu_state) = &menu_state {
                                    let model = menu_core.model().peek().clone();
                                    let position = (e.global_location.x as f32, e.global_location.y as f32);
                                    open_tab_context_menu(menu_state, &model, tab_id, position);
                                }
                            } else {
                                chip_expanded.set(true);
                            }
                        })
                        .children((0..3).map(|_| {
                            rect()
                                .width(Size::px(3.2))
                                .height(Size::px(3.2))
                                .corner_radius(CornerRadius::new_all(2.0))
                                .background(dot_color)
                                .into_element()
                        })),
                ),
            )
        });

        let chip = (chip_t > 0.01 || expanded).then(|| {
            let mut drag_state = self.rearrange_drag;
            let zoom_core = core.clone();
            let detach_core = core.clone();
            let close_core = core.clone();
            let zoomed = self.zoomed;
            let chip_scale = 0.96 + 0.04 * chip_t;
            let chip_y = -4.0 * (1.0 - chip_t);
            let max_title_w = (self.pane_width - 150.0).clamp(40.0, 180.0);

            rect().offset_y(chip_y).scale(chip_scale).child(
                surface_glass(10.0).presence(chip_t).child(
                    rect()
                        .padding(Gaps::new_all(3.0))
                        .spacing(2.0)
                        .corner_radius(CornerRadius::new_all(9.0))
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                        .child(
                            rect()
                                .width(Size::px(20.0))
                                .height(Size::px(24.0))
                                .corner_radius(CornerRadius::new_all(6.0))
                                .center()
                                .cursor(CursorIcon::Grab)
                                .a11y_role(AccessibilityRole::Button)
                                .a11y_alt("Drag to rearrange pane")
                                .on_pointer_down(move |e: Event<PointerEventData>| {
                                    e.stop_propagation();
                                    drag_state.set(Some(tab_id));
                                })
                                .child(Icon::new("drag").size(IconSize::Regular).role(ThemeRole::TextMuted)),
                        )
                        .child(
                            Icon::new(self.favicon.clone().unwrap_or_else(|| "globe".to_string()))
                                .size(IconSize::Regular)
                                .role(ThemeRole::Text),
                        )
                        .child(
                            rect()
                                .max_width(Size::px(max_title_w))
                                .padding(Gaps::new(0.0, 5.0, 0.0, 3.0))
                                .child(
                                    label()
                                        .text(self.title.clone())
                                        .font_size(12.0)
                                        .color(theme.color(ThemeRole::Text))
                                        .max_lines(1)
                                        .text_overflow(TextOverflow::Ellipsis),
                                ),
                        )
                        .child(SplitChipButton {
                            icon: if zoomed { "fullscreen-exit" } else { "fullscreen" },
                            label: if zoomed {
                                "Show all panes"
                            } else {
                                "Fill the view with this pane"
                            },
                            danger: false,
                            on_press: EventHandler::new(move |_| {
                                zoom_core.invoke_or_log(Command::Splits(SplitAction::Zoom { tab_id: Some(tab_id) }));
                            }),
                        })
                        .maybe_child(self.can_unsplit.then(|| SplitChipButton {
                            icon: "pop-out",
                            label: "Move to own tab",
                            danger: false,
                            on_press: EventHandler::new(move |_| {
                                detach_core.invoke_or_log(Command::SplitRemoveTab { tab_id });
                            }),
                        }))
                        .child(SplitChipButton {
                            icon: "close",
                            label: "Close pane",
                            danger: true,
                            on_press: EventHandler::new(move |_| {
                                close_core.invoke_or_log(Command::TabClose {
                                    tab_id: Some(tab_id),
                                    force: false,
                                });
                            }),
                        }),
                ),
            )
        });

        let zone_w = if expanded {
            self.pane_width.clamp(120.0, 350.0)
        } else {
            120.0_f32.min(self.pane_width)
        };

        rect()
            .layer(Layer::Relative(12))
            .position(Position::new_absolute().left((self.pane_width - zone_w) * 0.5).top(4.0))
            .width(Size::px(zone_w))
            .min_height(Size::px(if expanded { 32.0 } else { 20.0 }))
            .cross_align(Alignment::center())
            .on_pointer_over(on_zone_enter)
            .on_pointer_out(on_zone_leave)
            .maybe_child(nub)
            .maybe_child(chip)
    }
}

#[derive(Clone, PartialEq)]
struct SplitChipButton {
    icon: &'static str,
    label: &'static str,
    danger: bool,
    on_press: EventHandler<()>,
}

impl Component for SplitChipButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let mut hovered = use_state(|| false);
        let on_press = self.on_press.clone();

        let bg = if *hovered.read() {
            if self.danger {
                theme.rgba(ThemeRole::Danger).with_alpha(0.18).to_color()
            } else {
                theme.color(ThemeRole::Hover)
            }
        } else {
            Color::TRANSPARENT
        };
        let role = if *hovered.read() && self.danger {
            ThemeRole::Danger
        } else if *hovered.read() {
            ThemeRole::Text
        } else {
            ThemeRole::TextMuted
        };

        rect()
            .width(Size::px(24.0))
            .height(Size::px(24.0))
            .corner_radius(CornerRadius::new_all(6.0))
            .background(bg)
            .center()
            .cursor(CursorIcon::Pointer)
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt(self.label)
            .a11y_focusable(true)
            .on_pointer_over(move |_| hovered.set_if_modified(true))
            .on_pointer_out(move |_| hovered.set_if_modified(false))
            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                on_press.call(());
            })
            .child(Icon::new(self.icon).size(IconSize::Regular).role(role))
    }
}

/// A draggable boundary between panes. Dragging previews the new sizes; releasing commits `SplitAction::UpdateTree`.
/// Double-clicking equalizes panes under that container (`SV-02`). Grabber fades in over `100 ms` on hover (`SV-06`).
#[derive(Clone, PartialEq)]
struct SplitHandleView {
    group_id: SplitGroupId,
    tree: SplitNode,
    handle: split::SplitHandle,
    /// The page area in window coordinates: x, y, width, height.
    area: (f32, f32, f32, f32),
    preview: State<Option<(SplitGroupId, SplitNode)>>,
    highlight: bool,
    /// Position among the group's handles.
    slot: usize,
}

impl Component for SplitHandleView {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let mut hovered = use_state(|| false);
        let mut dragging = use_state(|| false);
        let mut last_down = use_state(|| None::<Instant>);

        let (ox, oy, width, height) = self.area;
        let handle = self.handle;
        let (left, top, w, h) = match handle.axis {
            HandleAxis::Column => (
                handle.position * width - HANDLE_HIT / 2.0,
                handle.span_start * height,
                HANDLE_HIT,
                (handle.span_end - handle.span_start) * height,
            ),
            HandleAxis::Row => (
                handle.span_start * width,
                handle.position * height - HANDLE_HIT / 2.0,
                (handle.span_end - handle.span_start) * width,
                HANDLE_HIT,
            ),
        };

        let (tree, group_id) = (self.tree.clone(), self.group_id);
        let mut preview = self.preview;
        let on_global_pointer_move = {
            let tree = tree.clone();
            move |e: Event<PointerEventData>| {
                if !*dragging.peek() {
                    return;
                }
                let fraction = match handle.axis {
                    HandleAxis::Column => (e.global_location().x as f32 - ox) / width.max(1.0),
                    HandleAxis::Row => (e.global_location().y as f32 - oy) / height.max(1.0),
                };
                let next = split::resize_tree_handle(&tree, handle.index, fraction);
                preview.set(Some((group_id, next)));
            }
        };
        let up_core = core.clone();
        let on_global_pointer_up = move |_: Event<PointerEventData>| {
            if !*dragging.peek() {
                return;
            }
            dragging.set(false);
            let finished = preview.write().take();
            if let Some((group_id, next_tree)) = finished {
                up_core.invoke_or_log(Command::Splits(SplitAction::UpdateTree {
                    group_id,
                    tree: next_tree,
                }));
            }
        };

        let lit = *hovered.read() || *dragging.read() || self.highlight;
        let grip_anim = use_animation_with_dependencies(&lit, move |conf, shown| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *shown { (0.0, 1.0) } else { (1.0, 0.0) };
            AnimNum::new(from, to)
                .duration(motion::SPLIT_HANDLE_FADE)
                .ease(Ease::InOut)
                .function(motion::ease_out_fn())
        });
        let grip_opacity = grip_anim.get().value().clamp(0.0, 1.0);
        let (grip_w, grip_h) = match handle.axis {
            HandleAxis::Column => (2.5, 50.0),
            HandleAxis::Row => (50.0, 2.5),
        };

        let dbl_core = core.clone();
        let dbl_tree = tree;
        rect()
            .layer(Layer::Relative(10))
            .position(Position::new_absolute().left(left).top(top))
            .width(Size::px(w.max(0.0)))
            .height(Size::px(h.max(0.0)))
            .center()
            .cursor(match handle.axis {
                HandleAxis::Column => CursorIcon::ColResize,
                HandleAxis::Row => CursorIcon::RowResize,
            })
            .a11y_role(AccessibilityRole::Splitter)
            .a11y_alt("Resize split view")
            .on_pointer_over(move |_| hovered.set(true))
            .on_pointer_out(move |_| hovered.set(false))
            .on_pointer_down(move |e: Event<PointerEventData>| {
                e.stop_propagation();
                let now = Instant::now();
                let is_double = last_down
                    .peek()
                    .is_some_and(|prev| now.duration_since(prev) <= DOUBLE_CLICK_MS);
                if is_double {
                    last_down.set(None);
                    dragging.set(false);
                    preview.set(None);
                    let equalized = split::equalize_tree_at_handle(&dbl_tree, handle.index);
                    dbl_core.invoke_or_log(Command::Splits(SplitAction::UpdateTree {
                        group_id,
                        tree: equalized,
                    }));
                } else {
                    last_down.set(Some(now));
                    dragging.set(true);
                }
            })
            .on_global_pointer_move(on_global_pointer_move)
            .on_global_pointer_up(on_global_pointer_up)
            .child(
                rect()
                    .width(Size::px(grip_w))
                    .height(Size::px(grip_h))
                    .opacity(grip_opacity)
                    .corner_radius(CornerRadius::new_all(2.0))
                    .background(theme.color(ThemeRole::Accent)),
            )
    }

    fn render_key(&self) -> DiffKey {
        // The panes are its siblings and have their tab's number as key, so the key says which this is.
        DiffKey::from(&("split-handle", self.slot))
    }
}

/// A stand-in page for the gallery: a site header, a heading and a content card, in the page's own colors.
#[derive(Clone, PartialEq)]
pub struct PlaceholderPage {
    pub title: String,
    pub url: String,
}

impl Component for PlaceholderPage {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let dark = theme.scheme.is_dark();
        let (page_bg, card_bg, text, muted, line) = if dark {
            (
                Color::from_rgb(18, 20, 29),
                Color::from_rgb(28, 31, 46),
                Color::from_rgb(232, 234, 242),
                Color::from_rgb(150, 156, 178),
                Color::from_rgb(40, 44, 60),
            )
        } else {
            (
                Color::from_rgb(250, 250, 252),
                Color::from_rgb(255, 255, 255),
                Color::from_rgb(28, 30, 40),
                Color::from_rgb(98, 104, 124),
                Color::from_rgb(226, 228, 236),
            )
        };
        let title = if self.title.is_empty() {
            "New Tab".to_string()
        } else {
            self.title.clone()
        };
        let site = title.split(" — ").next().unwrap_or(&title).to_string();

        rect()
            .width(Size::fill())
            .height(Size::fill())
            .background(page_bg)
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::px(62.0))
                    .padding(Gaps::new(0.0, 28.0, 0.0, 28.0))
                    .spacing(12.0)
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .main_align(Alignment::SpaceBetween)
                    .overflow(Overflow::Clip)
                    .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(line))
                    .child(
                        label()
                            .text(title.clone())
                            .width(Size::flex(1.0))
                            .font_size(15.0)
                            .font_weight(FontWeight::BOLD)
                            .color(text)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    )
                    .child(rect().direction(Direction::Horizontal).spacing(18.0).children(
                        ["Documentation", "Architecture", "Releases"].into_iter().map(|item| {
                            label()
                                .text(item)
                                .font_size(13.0)
                                .max_lines(1)
                                .color(muted)
                                .into_element()
                        }),
                    )),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(48.0, 40.0, 0.0, 40.0))
                    .spacing(14.0)
                    .child(
                        label()
                            .width(Size::fill())
                            .text(site)
                            .font_size(30.0)
                            .font_weight(FontWeight::BOLD)
                            .color(text)
                            .max_lines(2)
                            .text_overflow(TextOverflow::Ellipsis),
                    )
                    .child(
                        label()
                            .width(Size::fill())
                            .text(self.url.clone())
                            .font_size(14.0)
                            .color(muted)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    )
                    .child(
                        rect()
                            .width(Size::fill())
                            .margin(Gaps::new(12.0, 0.0, 0.0, 0.0))
                            .padding(Gaps::new_all(24.0))
                            .spacing(12.0)
                            .corner_radius(CornerRadius::new_all(10.0))
                            .background(card_bg)
                            .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(line))
                            .child(
                                label()
                                    .text("Core Principles")
                                    .font_size(20.0)
                                    .font_weight(FontWeight::BOLD)
                                    .color(text),
                            )
                            .child(
                                label()
                                    .text(
                                        "Every browser action is a named, typed command in a single registry. The \
                                         native UI renders state and dispatches commands.",
                                    )
                                    .font_size(14.0)
                                    .color(text),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zendia_browser_core::model::SplitDirection;

    #[test]
    fn panes_leave_a_gap_between_them() {
        let rects = split::pane_rects(SplitDirection::Horizontal, 2, &[0.5, 0.5]);
        let left = pane_pixels(rects[0], (1000.0, 800.0), true);
        let right = pane_pixels(rects[1], (1000.0, 800.0), true);
        assert_eq!(left, (0.0, 0.0, 497.0, 800.0));
        assert_eq!(right.0 - (left.0 + left.2), SPLIT_GAP);
    }

    #[test]
    fn a_single_page_fills_the_card() {
        let full = PaneRect {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        };
        assert_eq!(pane_pixels(full, (900.0, 600.0), false), (0.0, 0.0, 900.0, 600.0));
    }

    #[test]
    fn drop_zones_cover_half_a_pane() {
        assert_eq!(
            zone_pixels((10.0, 0.0, 400.0, 300.0), DropZone::Right),
            (210.0, 0.0, 200.0, 300.0)
        );
        assert_eq!(
            zone_pixels((0.0, 0.0, 400.0, 300.0), DropZone::Top),
            (0.0, 0.0, 400.0, 150.0)
        );
    }

    #[test]
    fn drop_zone_labels_match_directions() {
        assert_eq!(drop_zone_label(DropZone::Left), "Split left");
        assert_eq!(drop_zone_label(DropZone::Right), "Split right");
        assert_eq!(drop_zone_label(DropZone::Top), "Split above");
        assert_eq!(drop_zone_label(DropZone::Bottom), "Split below");
    }
}
