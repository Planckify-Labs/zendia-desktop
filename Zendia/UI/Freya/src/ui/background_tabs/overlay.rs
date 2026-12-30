/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Glance-inspired floating Background Tabs workspace (`Ctrl+Shift+B`) with separated Liquid Glass cards, capsules,
//! and circular action controls over Glance's untinted recessed background container, plus the quiet sidebar ambient
//! chip.

use crate::ui::agent::{OrbPhase, WorkingOrb};
use crate::ui::background_tabs::rail::{BackgroundTabsRail, resolve_selected_tab};
use crate::ui::background_tabs::stage::{BackgroundTabsPageCard, BackgroundTabsTopBar, SelectedOwnerDisplay};
use crate::ui::background_tabs::state::{
    BG_RAIL_MAX_WIDTH, BG_RAIL_MIN_WIDTH, BackgroundTabsViewState, use_background_tabs_state,
};
use crate::ui::core_view::{SliceMask, use_core};
use crate::ui::kit::tile::{Plate, plate_color, plate_edge};
use crate::ui::kit::{
    AnimatedIcon, Icon, IconSize, KitTooltip, try_use_text_focus, use_interactive_feedback, use_surface_theme,
};
use crate::ui::liquid_glass::motion::SpringSpec;
use crate::ui::liquid_glass::spring::use_spring_spec;
use crate::ui::liquid_glass::{
    Corners, Glass, GlassTune, GlassVariant, use_glass_appearance, use_provide_glass_presence,
};
use crate::ui::page::page_area::PaneMode;
use crate::ui::page::surface_store::PageSurfaceContext;
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, ResolvedScheme, ThemeRole, motion, use_theme};
use freya::animation::*;
use freya::prelude::*;
use zendia_browser_core::background_tabs::{
    BackgroundTabOwner, BackgroundTabsScope, background_tabs_summary, build_background_tabs_view,
};
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::SidebarSide;

/// Outer floating inset margin on desktop windows (bigger than Glance's 80% card while leaving crisp perimeter air).
const FLOATING_INSET_DESKTOP: f32 = 16.0;
/// Outer floating inset margin on narrow windows (`< 960 px`).
const FLOATING_INSET_NARROW: f32 = 12.0;
/// Width below which the outer margin tightens cleanly.
const NARROW_WINDOW_WIDTH: f32 = 960.0;
/// Crisp air gap between separated floating Liquid Glass islands, the page card, and the side card stack.
pub(crate) const ISLAND_GAP: f32 = 12.0;
/// Width of the interactive resize gutter between the big floating page card and the side floating cards column.
const RAIL_GUTTER_WIDTH: f32 = 12.0;

/// Elevated Liquid Glass material for every separated Background Tabs floating card, capsule, and circular button.
///
/// Matches the crisp neutral frosted clarity of Zendia's floating top bar (`clarity(0.48)`, `saturate(1.9)`) while
/// tracing a bright specular rim around every separated island and omitting outer drop shadows so cards inside
/// `SoftScroll` never clip. Inherits [`GlassPresence`] from [`BackgroundTabsShell`] instead of using ancestor opacity.
pub(crate) fn floating_card_glass(corners: Corners) -> Glass {
    Glass::new()
        .variant(GlassVariant::Regular)
        .corners(corners)
        .flips(false)
        .elevated(false)
        .drop_shadow(false)
        .pops_in(false)
        .clarity(0.48)
        .tune(GlassTune {
            blur: Some(14.0),
            saturate: Some(1.9),
            rim_shine: Some(0.62),
            ..GlassTune::default()
        })
}

/// Paints a neutral frosted glass backdrop veil with a light, theme-independent tint directly over the opaque browser
/// page (never exposing the Space theme color or Space texture behind Background Tabs).
pub(crate) fn paint_backdrop_veil(
    canvas: &skia_safe::Canvas,
    width: f32,
    height: f32,
    presence: f32,
    is_dark: bool,
    blur_sigma: f32,
) {
    use skia_safe::canvas::SaveLayerRec;
    if width <= 0.0 || height <= 0.0 || presence <= 0.0 {
        return;
    }
    let area = skia_safe::Rect::from_wh(width, height);
    let count = canvas.save();
    canvas.clip_rect(area, None, false);
    if blur_sigma > 0.2
        && let Some(blur) =
            skia_safe::image_filters::blur((blur_sigma, blur_sigma), skia_safe::TileMode::Clamp, None, None)
    {
        canvas.save_layer(&SaveLayerRec::default().bounds(&area).backdrop(&blur));
        canvas.restore();
    }
    let (alpha, r, g, b) = if blur_sigma <= 0.2 {
        if is_dark {
            (165.0, 14, 16, 22)
        } else {
            (120.0, 232, 235, 242)
        }
    } else if is_dark {
        (68.0, 10, 12, 18)
    } else {
        (34.0, 18, 22, 32)
    };
    let tint = skia_safe::Color::from_argb((alpha * presence).round().clamp(0.0, 255.0) as u8, r, g, b);
    let mut paint = skia_safe::Paint::default();
    paint.set_anti_alias(true);
    paint.set_color(tint);
    canvas.draw_rect(area, &paint);
    canvas.restore_to_count(count);
}

/// Window-root overlay rendering the Glance-like floating Background Tabs workspace above all window chrome.
#[derive(Clone, PartialEq)]
pub struct BackgroundTabsOverlay;

impl Component for BackgroundTabsOverlay {
    fn render(&self) -> impl IntoElement {
        let _ = crate::ui::theme::ink::use_raw_theme_surface();
        let state = use_background_tabs_state();
        let page_ctx = try_consume_context::<PageSurfaceContext>();
        let drag_ctx = crate::ui::dnd::try_use_drag_context();
        let theme = use_theme();
        let appearance = use_glass_appearance();
        let is_open = *state.open.read();
        let open_seq = *state.open_seq.read();

        if let Some(ref dnd) = drag_ctx {
            dnd.set_background_tabs_open(is_open);
        }
        use_drop({
            let drag_ctx = drag_ctx.clone();
            move || {
                if let Some(ref dnd) = drag_ctx {
                    dnd.set_background_tabs_open(false);
                }
            }
        });

        let entrance = use_animation_with_dependencies(&(is_open, open_seq), move |conf, (open, _)| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            if *open {
                AnimNum::new(0.0, 1.0)
                    .duration(motion::FLOAT_IN)
                    .ease(Ease::Out)
                    .function(motion::spring_fn())
            } else {
                AnimNum::new(1.0, 0.0)
                    .duration(motion::FLOAT_OUT)
                    .ease(Ease::In)
                    .function(motion::ease_in_fn())
            }
        });

        let progress = entrance.get().value().clamp(0.0, 1.02);
        let presence = progress.clamp(0.0, 1.0);
        if !is_open && presence <= 0.01 {
            return rect().into_element();
        }

        let root_size = *Platform::get().current_window().root_size.read();
        let window_w = root_size.width.max(480.0);
        let window_h = root_size.height.max(360.0);
        let inset = if window_w < NARROW_WINDOW_WIDTH {
            FLOATING_INSET_NARROW
        } else {
            FLOATING_INSET_DESKTOP
        };

        let is_dark = theme.scheme == ResolvedScheme::Dark;
        let blur_sigma = if appearance.reduces_transparency() {
            0.0
        } else {
            (10.0 * presence * appearance.blur_scale.clamp(0.0, 2.0)).clamp(0.0, 20.0)
        };
        let backdrop_paint = RenderCallback::new(move |ctx| {
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                paint_backdrop_veil(canvas, ctx.size.width, ctx.size.height, presence, is_dark, blur_sigma);
            }
        });

        let close_backdrop = {
            let page_ctx = page_ctx.clone();
            move |e: Event<MouseEventData>| {
                e.stop_propagation();
                state.close();
                if let Some(ctx) = &page_ctx {
                    ctx.request_focus_active_surface();
                }
            }
        };

        // NB: Never wrap Liquid Glass descendants in `.opacity(...)` or `.scale(...)` (LiquidGlassEverywhere.md):
        // Freya would isolate them into an offscreen layer where Skia's backdrop filter sees nothing to refract.
        // Instead, `BackgroundTabsShell` propagates `presence` via `use_provide_glass_presence`.
        rect()
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
            .position(Position::new_global().left(0.0).top(0.0))
            .width(Size::px(window_w))
            .height(Size::px(window_h))
            .background(Fill::Callback(backdrop_paint))
            .padding(Gaps::new_all(inset))
            .on_mouse_down(close_backdrop)
            .child(BackgroundTabsShell {
                state,
                mode: PaneMode::Live,
                static_snapshot: false,
                viewport_w: window_w - inset * 2.0,
                presence,
            })
            .into_element()
    }
}

/// Reusable floating Background Tabs workspace composed of separated Liquid Glass islands + big Glance-style page card.
/// Rendered both inside [`BackgroundTabsOverlay`] and inline in `zendia-gallery`.
#[derive(Clone, PartialEq)]
pub struct BackgroundTabsShell {
    pub state: BackgroundTabsViewState,
    pub mode: PaneMode,
    pub static_snapshot: bool,
    pub viewport_w: f32,
    pub presence: f32,
}

impl Component for BackgroundTabsShell {
    fn render(&self) -> impl IntoElement {
        let presence = self.presence.clamp(0.0, 1.0);
        use_provide_glass_presence(presence);

        let core = use_core();
        let reduce_motion = use_glass_appearance().reduce_motion;
        let state = self.state;
        let text_focus = try_use_text_focus();
        let mut is_resizing = use_state(|| false);
        let mut shell_left = use_state(|| 0.0f32);
        let mut shell_right = use_state(|| self.viewport_w);

        // Request keyboard focus on the overlay root once it has actually mounted (so single-key shortcuts work right
        // away without needing an initial click).
        let open_seq = *state.open_seq.read();
        let is_static = self.static_snapshot;
        use_side_effect_with_deps(&open_seq, move |_| {
            if !is_static && *state.open.peek() {
                state.overlay_a11y_id.request_focus();
            }
        });

        let collapsed_groups = state.collapsed_groups.read().clone();
        let rail_collapsed = *state.rail_collapsed.read();
        let rail_width = *state.rail_width.read();
        let raw_selected = *state.selected_tab.read();

        let (view, selected_tab, selected_unloaded, selected_pinned, owner_display, sidebar_side) = {
            let model = core.read_slices(SliceMask::TABS | SliceMask::LAYOUT | SliceMask::PANELS);
            let view = build_background_tabs_view(&model, BackgroundTabsScope::All, "");
            let resolved_id = resolve_selected_tab(raw_selected, &view, &collapsed_groups);
            let tab = resolved_id.and_then(|id| model.tab(id).cloned());
            let unloaded = resolved_id.is_some_and(|id| model.is_tab_unloaded(id));
            let pinned = resolved_id.is_some_and(|id| model.is_background_tab_pinned(id));
            let owner = resolved_id.map(|id| SelectedOwnerDisplay::from_model(&model, id));
            (view, tab, unloaded, pinned, owner, model.layout.sidebar_side)
        };

        let resolved_id = selected_tab.as_ref().map(|t| t.id);
        if resolved_id != raw_selected {
            state.select(resolved_id);
        }

        // True empty launch hub when no background tabs exist at all (avoids showing a dead empty rail + dead URL bar).
        let is_empty_hub = view.total_count == 0 && selected_tab.is_none();

        let rail_open = !rail_collapsed && !is_empty_hub;
        let rail_target = if rail_open { 1.0 } else { 0.0 };
        let instant = self.static_snapshot || reduce_motion;
        let rail_spec = if rail_open {
            SpringSpec::new(0.38, 0.08)
        } else {
            SpringSpec::new(0.30, 0.0)
        }
        .motion(reduce_motion);
        let mut rail_spring = use_spring_spec(rail_target, rail_spec);
        rail_spring.spec(rail_spec);
        if (rail_spring.peek().target - rail_target).abs() > 0.001
            || (instant && (rail_spring.peek().value - rail_target).abs() > 0.001)
        {
            rail_spring.set(rail_target, instant, None);
        }
        let rail_factor = if instant {
            rail_target
        } else {
            rail_spring.value().clamp(0.0, 1.0)
        };
        let displayed_rail_w = (rail_width * rail_factor).round();
        let displayed_gutter_w = (RAIL_GUTTER_WIDTH * rail_factor).round();
        let show_rail = !is_empty_hub && (displayed_rail_w >= 2.0 || rail_open);
        let rail_animating = rail_factor < 0.995;

        // Arrow-key list navigation only when the overlay shell itself has focus (never interferes with typing inside
        // live web pages or text inputs). Window-level shortcuts (`Ctrl+Shift+B`, `Esc`, `Ctrl+L`, `Ctrl+T`, `Ctrl+W`)
        // are handled once in `browser.rs`'s `on_global_key_down`.
        let ordered_ids = view.ordered_tab_ids(&collapsed_groups);
        let page_ordered_ids = ordered_ids.clone();
        let core_keys = core.clone();
        let on_key_down = move |e: Event<KeyboardEventData>| {
            let accel = e.modifiers.contains(Modifiers::CONTROL) || e.modifiers.contains(Modifiers::META);
            let typing_in_field = text_focus.is_some_and(|tf| tf.is_any_focused());
            if typing_in_field || accel || !state.overlay_a11y_id.is_focused() {
                return;
            }

            match &e.key {
                Key::Named(NamedKey::ArrowDown) => {
                    e.stop_propagation();
                    step_selection(&ordered_ids, resolved_id, 1, state);
                }
                Key::Named(NamedKey::ArrowUp) => {
                    e.stop_propagation();
                    step_selection(&ordered_ids, resolved_id, -1, state);
                }
                Key::Named(NamedKey::Enter) => {
                    if let Some(tid) = resolved_id
                        && selected_unloaded
                    {
                        e.stop_propagation();
                        core_keys.invoke_or_log(Command::BackgroundTabWake { tab_id: tid });
                    }
                }
                _ => {}
            }
        };

        // Interactive 12 px resize gutter separating the big floating page card from the floating cards column,
        // animating smoothly with the rail instead of snapping 12 px on toggle.
        let resize_gutter = (show_rail && displayed_gutter_w >= 1.0).then(|| {
            let mut gutter = rect().width(Size::px(displayed_gutter_w)).height(Size::fill());
            if rail_open && !rail_animating {
                gutter = gutter
                    .cursor(CursorIcon::ColResize)
                    .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                    .on_pointer_down(move |e: Event<PointerEventData>| {
                        e.stop_propagation();
                        is_resizing.set(true);
                    });
            }
            gutter
        });

        let rail_presence = (presence * (rail_factor * 1.15).clamp(0.0, 1.0)).clamp(0.0, 1.0);
        let slide_dir = if sidebar_side == SidebarSide::Right { 1.0 } else { -1.0 };
        let rail_slide_x = if rail_animating {
            slide_dir * (1.0 - rail_factor) * 28.0
        } else {
            0.0
        };
        let rail_el = show_rail.then(|| {
            let mut inner_rail = rect()
                .width(Size::px(rail_width))
                .height(Size::fill())
                .child(RailGlassPresence {
                    presence: rail_presence,
                    child: BackgroundTabsRail {
                        state,
                        view: view.clone(),
                        selected_tab: resolved_id,
                        width: rail_width,
                        static_snapshot: self.static_snapshot,
                    },
                });
            if rail_slide_x.abs() > 0.05 {
                inner_rail = inner_rail.offset_x(rail_slide_x);
            }
            let mut rail_slot = rect()
                .width(Size::px(displayed_rail_w))
                .height(Size::fill())
                .child(inner_rail);
            if rail_animating {
                rail_slot = rail_slot.overflow(Overflow::Clip);
            }
            rail_slot
        });

        let page_el = rect()
            .width(Size::flex(1.0))
            .height(Size::fill())
            .child(BackgroundTabsPageCard {
                state,
                selected_tab: selected_tab.clone(),
                selected_unloaded,
                owner: owner_display.clone(),
                ordered_ids: page_ordered_ids,
                mode: self.mode,
                static_snapshot: self.static_snapshot,
                presence,
            });

        let mut body_row = rect()
            .width(Size::fill())
            .height(Size::flex(1.0))
            .direction(Direction::Horizontal)
            .content(Content::Flex);

        if sidebar_side == SidebarSide::Right {
            body_row = body_row.child(page_el).maybe_child(resize_gutter).maybe_child(rail_el);
        } else {
            body_row = body_row.maybe_child(rail_el).maybe_child(resize_gutter).child(page_el);
        }

        // No enclosing box: separated floating Liquid Glass top islands + big floating page card + separated side cards.
        rect()
            .a11y_id(state.overlay_a11y_id)
            .a11y_focusable(true)
            .a11y_role(AccessibilityRole::Dialog)
            .a11y_alt("Background Tabs")
            .width(Size::fill())
            .height(Size::fill())
            .content(Content::Flex)
            .spacing(ISLAND_GAP)
            .on_sized(move |e: Event<SizedEventData>| {
                shell_left.set_if_modified(e.area.min_x());
                shell_right.set_if_modified(e.area.max_x());
            })
            .on_global_pointer_move(move |e: Event<PointerEventData>| {
                if !*is_resizing.peek() {
                    return;
                }
                let x = e.global_location().x as f32;
                let raw = if sidebar_side == SidebarSide::Right {
                    *shell_right.peek() - x
                } else {
                    x - *shell_left.peek()
                };
                state.set_rail_width(raw.clamp(BG_RAIL_MIN_WIDTH, BG_RAIL_MAX_WIDTH));
            })
            .on_global_pointer_up(move |_| {
                if *is_resizing.peek() {
                    is_resizing.set(false);
                }
            })
            .on_key_down(on_key_down)
            .child(BackgroundTabsTopBar {
                state,
                view,
                selected_tab,
                selected_unloaded,
                selected_pinned,
                owner: owner_display,
                rail_collapsed,
                is_empty_hub,
                static_snapshot: self.static_snapshot,
            })
            .child(body_row)
    }
}

/// Scopes the rail's Liquid Glass materialization presence independently from the shell while collapsing/expanding so
/// glass cards dissolve smoothly without introducing an offscreen opacity layer.
#[derive(Clone, PartialEq)]
struct RailGlassPresence {
    presence: f32,
    child: BackgroundTabsRail,
}

impl Component for RailGlassPresence {
    fn render(&self) -> impl IntoElement {
        use_provide_glass_presence(self.presence);
        self.child.clone()
    }
}

fn step_selection(
    ordered: &[zendia_browser_core::model::TabId],
    current: Option<zendia_browser_core::model::TabId>,
    delta: isize,
    state: BackgroundTabsViewState,
) {
    if ordered.is_empty() {
        return;
    }
    let idx = current
        .and_then(|id| ordered.iter().position(|&item| item == id))
        .unwrap_or(0);
    let len = ordered.len() as isize;
    let next = (idx as isize + delta).rem_euclid(len) as usize;
    state.select(Some(ordered[next]));
}

/// Quiet ambient chip rendered in the sidebar bottom utility bar ONLY when at least one Background Tab exists.
///
/// Zero chrome footprint when unused (`total == 0`). Displays truthful live state: count, a tiny `WorkingOrb` while an
/// agent is actively working on a background tab, and a warning dot only when a background tab needs attention.
#[derive(Clone, PartialEq)]
pub struct BackgroundTabsAmbientChip {
    pub compact: bool,
}

impl Component for BackgroundTabsAmbientChip {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_surface_theme();
        let feedback = use_interactive_feedback(true);

        let (summary, working_accent) = {
            let model = core.read_slices(SliceMask::TABS | SliceMask::PANELS);
            let summary = background_tabs_summary(&model);
            let accent = (summary.working_agents > 0)
                .then(|| {
                    model.tabs.iter().find_map(|t| {
                        let owner = model.background_tab_owner(t.id)?;
                        if let BackgroundTabOwner::Agent { agent_id, .. } = owner
                            && model.driving_tabs.contains_key(&t.id)
                        {
                            model
                                .agent(agent_id)
                                .map(|a| Color::from_rgb(a.accent_rgb.0, a.accent_rgb.1, a.accent_rgb.2))
                        } else {
                            None
                        }
                    })
                })
                .flatten();
            (summary, accent)
        };

        if summary.total == 0 {
            return rect().into_element();
        }

        let bg = feedback.background(
            plate_color(&theme, Plate::Rest),
            plate_color(&theme, Plate::Hover),
            plate_color(&theme, Plate::Open),
        );

        let tooltip = format!(
            "Background Tabs ({} agent, {} mine) · Ctrl+Shift+B",
            summary.agent_tabs, summary.user_tabs
        );

        let lead: Element = if summary.working_agents > 0 {
            WorkingOrb::new(
                OrbPhase::Thinking,
                working_accent.unwrap_or_else(|| theme.color(ThemeRole::Accent)),
            )
            .size(12.0)
            .into_element()
        } else if summary.needs_attention > 0 {
            Icon::new("background-tabs")
                .size(IconSize::Small)
                .role(ThemeRole::Warning)
                .into_element()
        } else {
            AnimatedIcon::new("background-tabs")
                .size(IconSize::Small)
                .role(ThemeRole::TextMuted)
                .into_element()
        };

        let chip = rect()
            .height(Size::px(if self.compact { 22.0 } else { 24.0 }))
            .padding(Gaps::new(0.0, 6.0, 0.0, 6.0))
            .corner_radius(CornerRadius::new_all(12.0))
            .background(bg)
            .border(plate_edge(&theme))
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .spacing(4.0)
            .cursor(CursorIcon::Pointer)
            .on_pointer_over(feedback.on_pointer_over())
            .on_pointer_out(feedback.on_pointer_out())
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                core.invoke_or_log(Command::BackgroundTabsToggle);
            })
            .child(lead)
            .child(
                label()
                    .text(summary.total.to_string())
                    .font_size(11.0)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .color(theme.color(ThemeRole::Text))
                    .max_lines(1),
            )
            .maybe_child((summary.needs_attention > 0).then(|| {
                rect()
                    .width(Size::px(6.0))
                    .height(Size::px(6.0))
                    .corner_radius(CornerRadius::new_all(3.0))
                    .background(theme.color(ThemeRole::Warning))
            }));

        KitTooltip::new(tooltip).child(chip).into_element()
    }
}
