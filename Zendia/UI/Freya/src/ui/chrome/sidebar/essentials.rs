/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Shared Essentials tile grid and empty-essentials promo card (`ZenEssentialsPromo`) above the active space.

use crate::ui::chrome::layout::ChromePalette;
use crate::ui::chrome::menus::{AnchorRect, open_tab_context_menu, try_use_menu_state};
use crate::ui::chrome::sidebar::favicon::TabFavicon;
use crate::ui::chrome::sidebar::state::{SidebarDragState, SidebarFlyout, favicon_badge_colors, try_use_sidebar_state};
use crate::ui::chrome::sidebar::tab_row::VerticalDropIndicatorBar;
use crate::ui::core_view::use_core;
use crate::ui::kit::liquid::{use_glass_linger, use_liquid_press};
use crate::ui::kit::{AnimatedIcon, Icon, IconSize, KitTooltip, Spinner, surface_glass, use_interactive_feedback};
use crate::ui::liquid_glass::{Corners, use_inside_glass};
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, ResolvedScheme, Rgba, ThemeRole, use_theme};
use crate::ui::vim::explorer::{
    apply_explorer_background, apply_explorer_border, is_explorer_active, is_explorer_cursor as is_explorer_cursor_on,
};
use crate::ui::vim::hints::hint_badge_for_corner;
use freya::animation::*;
use freya::engine::prelude as sk;
use freya::prelude::*;
use std::time::Duration;
use zendia_browser_core::commands::Command;
use zendia_browser_core::focus::FocusTarget;
use zendia_browser_core::model::{Tab, TabId, TabMoveTarget};
use zendia_browser_core::onboarding::SITE_MARK;
use zendia_browser_core::vim_keys::VimCommand;

/// Height of an essential icon tile in expanded sidebar mode (`ESS-03`, matching `vertical-tabs.css`).
pub const ESSENTIAL_TILE_HEIGHT: f32 = 46.0;
/// Corner radius of an essential icon tile (`ESS-03`, matching `--border-radius-medium: 14px`).
pub const ESSENTIAL_TILE_RADIUS: f32 = 14.0;
const DRAG_THRESHOLD_PX: f32 = 6.0;

/// Computes responsive Essentials grid column count (`2..=4`) from the expanded sidebar width (`ESS-03`).
pub fn compute_essential_columns(sidebar_width: f32, tab_count: usize) -> usize {
    let inner = (sidebar_width - 16.0).max(80.0);
    // Matches `minmax(max(23.7%, 48px), 1fr)` with 4px gap: up to 4 columns when wide enough.
    let max_by_width = ((inner + 4.0) / 52.0).floor() as usize;
    let clamped = max_by_width.clamp(2, 4);
    if tab_count > 0 && tab_count < clamped {
        tab_count
    } else {
        clamped
    }
}

/// Grid of shared essential tab tiles (or the empty-essentials promo card) rendered above the active space.
#[derive(Clone, PartialEq)]
pub struct EssentialsGrid {
    pub tabs: Vec<Tab>,
    pub active_tab: Option<TabId>,
    pub collapsed: bool,
    pub floating: bool,
    pub show_promo: bool,
    pub sidebar_width: f32,
}

impl Component for EssentialsGrid {
    fn render(&self) -> impl IntoElement {
        let sidebar_state = try_use_sidebar_state();
        let drag_ctx = crate::ui::dnd::try_use_drag_context();
        let theme = use_theme();
        let is_dragging = sidebar_state.is_some_and(|s| s.drag_state.read().is_some());
        let dnd_hovered = drag_ctx.as_ref().is_some_and(|d| d.is_essentials_hovered());
        let drop_targeted = dnd_hovered
            || sidebar_state.is_some_and(|s| {
                matches!(
                    s.drag_state.read().as_ref().and_then(|d| d.target),
                    Some(TabMoveTarget::Essential { .. })
                )
            });
        let ess_count = self.tabs.len();

        if self.tabs.is_empty() {
            if !self.collapsed && (self.show_promo || is_dragging || dnd_hovered) {
                return rect()
                    .width(Size::fill())
                    .padding(Gaps::new(4.0, 2.0, 6.0, 2.0))
                    .on_sized({
                        let drag_ctx = drag_ctx.clone();
                        move |e: Event<SizedEventData>| {
                            if let Some(ref dnd) = drag_ctx {
                                dnd.register_essentials(crate::ui::dnd::RectBounds::from_area(e.area), 0);
                            }
                        }
                    })
                    .on_pointer_over(move |_| {
                        if let Some(state) = sidebar_state {
                            state.set_drag_target(TabMoveTarget::Essential { index: 0 });
                        }
                    })
                    .child(EssentialsPromoCard {
                        drag_over: drop_targeted,
                    })
                    .into_element();
            }
            return rect().into_element();
        }

        let dnd_border = if dnd_hovered {
            Border::new()
                .width(1.5)
                .alignment(BorderAlignment::Inner)
                .fill(theme.color(ThemeRole::Accent))
        } else {
            Border::new().width(0.0).fill(Color::TRANSPARENT)
        };

        if self.collapsed {
            return CollapsedEssentialsButton {
                tabs: self.tabs.clone(),
                active_tab: self.active_tab,
                floating: self.floating,
                dnd_border,
            }
            .into_element();
        }

        let active_tab = self.active_tab;
        let cols = compute_essential_columns(self.sidebar_width, self.tabs.len()).max(1);
        let rows = self.tabs.chunks(cols).enumerate().map(move |(row_idx, chunk)| {
            rect()
                .key(row_idx)
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .spacing(4.0)
                .children(chunk.iter().enumerate().map(|(col_idx, tab)| {
                    let index = row_idx * cols + col_idx;
                    EssentialTile {
                        tab: tab.clone(),
                        active: active_tab == Some(tab.id),
                        collapsed: false,
                        index,
                        close_popup: None,
                        key: DiffKey::from(&tab.id.0),
                    }
                    .into_element()
                }))
        });

        rect()
            .width(Size::fill())
            .padding(Gaps::new(4.0, 2.0, 4.0, 2.0))
            .spacing(4.0)
            .corner_radius(CornerRadius::new_all(8.0))
            .border(dnd_border)
            .on_sized({
                let drag_ctx = drag_ctx.clone();
                move |e: Event<SizedEventData>| {
                    if let Some(ref dnd) = drag_ctx {
                        dnd.register_essentials(crate::ui::dnd::RectBounds::from_area(e.area), ess_count);
                    }
                }
            })
            .children(rows)
            .into_element()
    }
}

/// Single collapsed-sidebar trigger tile showing a 2×2 mini-favicon mosaic of the essentials; clicking opens a
/// floating Liquid Glass grid popover of every essential tab.
#[derive(Clone, PartialEq)]
struct CollapsedEssentialsButton {
    tabs: Vec<Tab>,
    active_tab: Option<TabId>,
    floating: bool,
    dnd_border: Border,
}

impl Component for CollapsedEssentialsButton {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let palette = ChromePalette::for_theme(&theme);
        let drag_ctx = crate::ui::dnd::try_use_drag_context();
        let sidebar_state = try_use_sidebar_state();
        let mut popup_open = use_state(|| false);
        let mut prev_explorer_open = use_state(|| false);
        let mut trigger_anchor = use_state(AnchorRect::default);
        let mut popup_area = use_state(|| (0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32));
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let focus_target = FocusTarget::EssentialsButton;
        let (explorer_popover_open, is_explorer_cursor) = {
            let model = core.read_slices(crate::ui::core_view::SliceMask::VIM);
            let active = is_explorer_active(&model);
            (
                active && model.focus.essentials_popover_open,
                active && model.focus.is_cursor(&focus_target),
            )
        };
        if *prev_explorer_open.peek() != explorer_popover_open {
            prev_explorer_open.set(explorer_popover_open);
            if !explorer_popover_open {
                popup_open.set_if_modified(false);
            } else if let Some(state) = sidebar_state {
                state.claim_flyout(SidebarFlyout::Essentials);
            }
        }

        // Another flyout took the place: close, and tell the explorer if it had opened this one.
        let displaced_core = core.clone();
        use_side_effect(move || {
            let Some(state) = sidebar_state else {
                return;
            };
            if !state.flyout.read().is_some_and(|f| f != SidebarFlyout::Essentials) {
                return;
            }
            popup_open.set_if_modified(false);
            let exp_open = {
                let m = displaced_core.model().peek();
                is_explorer_active(&m) && m.focus.essentials_popover_open
            };
            if exp_open {
                displaced_core.invoke_or_log(Command::Vim(VimCommand::SetExplorerEssentialsPopover { open: false }));
            }
        });

        let is_open = *popup_open.read() || explorer_popover_open;
        if let Some(state) = sidebar_state {
            if is_open {
                let area = *popup_area.read();
                if area.2 > 0.0 && *state.flyout.read() == Some(SidebarFlyout::Essentials) {
                    let mut keep_clear = state.flyout_area.0;
                    keep_clear.set_if_modified(Some(AnchorRect {
                        x: area.0,
                        y: area.1,
                        width: area.2,
                        height: area.3,
                    }));
                }
            } else {
                state.release_flyout(SidebarFlyout::Essentials);
            }
        }
        use_drop(move || {
            if let Some(state) = sidebar_state {
                state.release_flyout(SidebarFlyout::Essentials);
            }
        });
        let popup_mounted = use_glass_linger(is_open);
        let ess_count = self.tabs.len();
        let any_active = self.tabs.iter().any(|t| self.active_tab == Some(t.id));

        let (rest_bg, hover_bg, border_color) = if self.floating {
            match theme.scheme {
                ResolvedScheme::Dark => (
                    if is_open || any_active {
                        Rgba::from_rgb_alpha(255, 255, 255, 0.16).to_color()
                    } else {
                        Color::TRANSPARENT
                    },
                    palette.surface_pill,
                    if is_open || any_active {
                        Rgba::from_rgb_alpha(255, 255, 255, 0.24).to_color()
                    } else {
                        Color::TRANSPARENT
                    },
                ),
                ResolvedScheme::Light => (
                    if is_open || any_active {
                        Rgba::from_rgb_alpha(255, 255, 255, 0.72).to_color()
                    } else {
                        Color::TRANSPARENT
                    },
                    palette.surface_pill,
                    if is_open || any_active {
                        Rgba::from_rgb_alpha(0, 0, 0, 0.10).to_color()
                    } else {
                        Color::TRANSPARENT
                    },
                ),
            }
        } else {
            match theme.scheme {
                ResolvedScheme::Dark => (
                    if is_open || any_active {
                        Rgba::from_rgb_alpha(255, 255, 255, 0.16).to_color()
                    } else {
                        Rgba::from_rgb_alpha(255, 255, 255, 0.085).to_color()
                    },
                    Rgba::from_rgb_alpha(255, 255, 255, 0.18).to_color(),
                    if is_open || any_active {
                        Rgba::from_rgb_alpha(255, 255, 255, 0.24).to_color()
                    } else {
                        Color::TRANSPARENT
                    },
                ),
                ResolvedScheme::Light => (
                    if is_open || any_active {
                        Rgba::from_rgb_alpha(255, 255, 255, 0.78).to_color()
                    } else {
                        Rgba::from_rgb_alpha(0, 0, 0, 0.055).to_color()
                    },
                    Rgba::from_rgb_alpha(255, 255, 255, 0.68).to_color(),
                    if is_open || any_active {
                        Rgba::from_rgb_alpha(0, 0, 0, 0.12).to_color()
                    } else {
                        Color::TRANSPARENT
                    },
                ),
            }
        };
        let active_press = theme.rgba(ThemeRole::Text).with_alpha(0.22).to_color();
        let base_tile_bg = feedback.background(rest_bg, hover_bg, active_press);
        let (tile_bg, trigger_border, hint_badge) = {
            let model = core.read_slices(crate::ui::core_view::SliceMask::VIM);
            let base_border = if focus() == Focus::Keyboard {
                Border::new()
                    .width(1.5)
                    .alignment(BorderAlignment::Inner)
                    .fill(theme.color(ThemeRole::FocusRing))
            } else {
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(border_color)
            };
            (
                apply_explorer_background(base_tile_bg, &model, &focus_target, &theme),
                apply_explorer_border(base_border, &model, &focus_target, &theme),
                hint_badge_for_corner(&model, &focus_target, &theme),
            )
        };

        // Stacked fan of up to 3 essential favicons, placing the active essential on top when present.
        let fanned = feedback.is_hovered() || is_open || is_explorer_cursor;
        let fan_anim = use_animation_with_dependencies(&fanned, move |conf, open| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *open { (0.0, 1.0) } else { (1.0, 0.0) };
            AnimNum::new(from, to)
                .duration(Duration::from_millis(160))
                .ease(Ease::Out)
                .function(Function::Quad)
        });
        let spread = fan_anim.get().value().clamp(0.0, 1.0);

        // Order up to 3 preview tabs with the active essential first (front), then remaining essentials behind it.
        let mut ordered: Vec<&Tab> = Vec::with_capacity(3);
        if let Some(active_id) = self.active_tab
            && let Some(active) = self.tabs.iter().find(|t| t.id == active_id)
        {
            ordered.push(active);
        }
        for tab in &self.tabs {
            if ordered.len() >= 3 {
                break;
            }
            if !ordered.iter().any(|t| t.id == tab.id) {
                ordered.push(tab);
            }
        }

        let (stage_w, stage_h, card_sz) = if self.floating {
            (38.0_f32, 34.0_f32, 20.0_f32)
        } else {
            (34.0_f32, 30.0_f32, 18.0_f32)
        };
        let cx = (stage_w - card_sz) * 0.5;
        let cy = (stage_h - card_sz) * 0.5;

        let (card_bg, card_border_rest, card_shadow) = match theme.scheme {
            ResolvedScheme::Dark => (
                Rgba::from_rgb_alpha(44, 44, 52, 0.94).to_color(),
                Rgba::from_rgb_alpha(255, 255, 255, 0.16).to_color(),
                Shadow::new()
                    .x(0.0)
                    .y(1.5)
                    .blur(4.0)
                    .color(Color::from_argb(115, 0, 0, 0)),
            ),
            ResolvedScheme::Light => (
                Rgba::from_rgb_alpha(255, 255, 255, 0.95).to_color(),
                Rgba::from_rgb_alpha(0, 0, 0, 0.10).to_color(),
                Shadow::new()
                    .x(0.0)
                    .y(1.5)
                    .blur(4.0)
                    .color(Color::from_argb(46, 0, 0, 0)),
            ),
        };

        let render_card = |tab: &Tab, dx: f32, dy: f32, deg: f32, scale: f32, alpha: f32| {
            let is_tab_active = self.active_tab == Some(tab.id);
            let border_col = if is_tab_active {
                theme.rgba(ThemeRole::Accent).with_alpha(0.75).to_color()
            } else {
                card_border_rest
            };
            rect()
                .key(("ess-stack", tab.id.0))
                .position(Position::new_absolute().left(cx + dx).top(cy + dy))
                .width(Size::px(card_sz))
                .height(Size::px(card_sz))
                .corner_radius(CornerRadius::new_all(6.0))
                .background(card_bg)
                .border(
                    Border::new()
                        .width(if is_tab_active { 1.25 } else { 0.75 })
                        .alignment(BorderAlignment::Inner)
                        .fill(border_col),
                )
                .shadow(card_shadow.clone())
                .rotate(deg)
                .scale(scale)
                .opacity(alpha)
                .center()
                .interactive(Interactive::No)
                .child(TabFavicon::new(tab.favicon_image.clone(), tab.favicon.clone()).tile(
                    card_sz - 4.0,
                    card_sz - 7.0,
                    4.0,
                ))
                .into_element()
        };

        // Paint back-to-front so the front card sits cleanly on top of the fanned stack.
        let mut stack_cards: Vec<Element> = Vec::with_capacity(ordered.len());
        match ordered.len() {
            1 => {
                stack_cards.push(render_card(ordered[0], 0.0, 0.0, 0.0, 1.04 + 0.04 * spread, 1.0));
            }
            2 => {
                stack_cards.push(render_card(
                    ordered[1],
                    -4.5 - 1.8 * spread,
                    -2.0 - 0.5 * spread,
                    -11.0 - 4.0 * spread,
                    0.90,
                    0.94,
                ));
                stack_cards.push(render_card(
                    ordered[0],
                    4.0 + 1.5 * spread,
                    2.0 - 0.5 * spread,
                    6.0 + 2.5 * spread,
                    1.0,
                    1.0,
                ));
            }
            _ => {
                stack_cards.push(render_card(
                    ordered[2],
                    -6.5 - 2.0 * spread,
                    -2.5 - 0.5 * spread,
                    -14.0 - 4.5 * spread,
                    0.86,
                    0.90,
                ));
                stack_cards.push(render_card(
                    ordered[1],
                    6.5 + 2.0 * spread,
                    -1.5 - 0.5 * spread,
                    13.0 + 4.5 * spread,
                    0.90,
                    0.94,
                ));
                stack_cards.push(render_card(ordered[0], 0.0, 3.0 - 1.0 * spread, 0.0, 1.0, 1.0));
            }
        }

        let mosaic = rect()
            .width(Size::px(stage_w))
            .height(Size::px(stage_h))
            .interactive(Interactive::No)
            .children(stack_cards);

        let tooltip = if ess_count == 1 {
            "Essentials (1)".to_string()
        } else {
            format!("Essentials ({ess_count})")
        };

        let (tile_size, tile_radius, lift_corners) = if self.floating {
            (44.0, CornerRadius::new(22.0, 22.0, 4.0, 4.0), Corners::split_top(4.0))
        } else {
            (38.0, CornerRadius::new_all(10.0), Corners::Fixed(10.0))
        };

        let press_core = core.clone();
        let trigger = KitTooltip::new(tooltip.clone())
            .beside(true)
            .enabled(!is_open)
            .pointed(is_explorer_cursor)
            .child(
                liquid.attach(
                    rect()
                        .child(liquid.lift(lift_corners))
                        .a11y_id(a11y_id)
                        .a11y_focusable(true)
                        .a11y_role(AccessibilityRole::Button)
                        .a11y_alt(tooltip)
                        .width(Size::px(tile_size))
                        .height(Size::px(tile_size))
                        .corner_radius(tile_radius)
                        .background(tile_bg)
                        .border(trigger_border)
                        .center()
                        .cursor(CursorIcon::Pointer)
                        .on_sized(move |e: Event<SizedEventData>| {
                            trigger_anchor.set_if_modified(AnchorRect::from_area(e.area));
                        })
                        .on_pointer_over(move |e: Event<PointerEventData>| {
                            feedback.on_pointer_over()(e);
                            if let Some(state) = sidebar_state {
                                state.set_drag_target(TabMoveTarget::Essential { index: ess_count });
                            }
                        })
                        .on_pointer_out(feedback.on_pointer_out())
                        .on_press(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            let (in_explorer, exp_open) = {
                                let m = press_core.model().peek();
                                let active = is_explorer_active(&m);
                                (active, active && m.focus.essentials_popover_open)
                            };
                            let next = !(*popup_open.peek() || exp_open);
                            if next && let Some(state) = sidebar_state {
                                state.claim_flyout(SidebarFlyout::Essentials);
                            }
                            popup_open.set(next);
                            if in_explorer {
                                press_core.invoke_or_log(Command::Vim(VimCommand::SetExplorerEssentialsPopover {
                                    open: next,
                                }));
                            }
                        })
                        .child(mosaic)
                        .maybe_child(hint_badge),
                    Some(feedback),
                ),
            );

        let popover = popup_mounted.then(|| {
            let anchor = *trigger_anchor.read();
            let root_size = *Platform::get().current_window().root_size.read();
            let win_w = root_size.width.max(400.0);
            let win_h = root_size.height.max(300.0);
            let cols: usize = match ess_count {
                0 | 1 => 1,
                2 => 2,
                3 => 3,
                4 => 2,
                5 | 6 => 3,
                _ => 4,
            };
            let tile_w = 56.0_f32;
            let gap = 6.0_f32;
            let pad = 10.0_f32;
            let grid_w = (cols as f32) * tile_w + ((cols.saturating_sub(1)) as f32) * gap;
            let popup_w = (grid_w + 2.0 * pad).max(156.0);
            let row_count = ess_count.div_ceil(cols).max(1);
            let est_h = 34.0 + (row_count as f32) * (ESSENTIAL_TILE_HEIGHT + gap) + 2.0 * pad;
            let anchor_right = anchor.x + anchor.width;
            let side_x = if anchor_right + 12.0 + popup_w <= win_w - 8.0 {
                anchor_right + 12.0
            } else if anchor.x - 12.0 - popup_w >= 8.0 {
                anchor.x - 12.0 - popup_w
            } else {
                anchor.x.clamp(8.0, (win_w - popup_w - 8.0).max(8.0))
            };
            let side_y = anchor.y.clamp(8.0, (win_h - est_h - 8.0).max(8.0));
            let active_tab = self.active_tab;

            let rows = self.tabs.chunks(cols).enumerate().map(move |(row_idx, chunk)| {
                let mut cells: Vec<Element> = chunk
                    .iter()
                    .enumerate()
                    .map(|(col_idx, tab)| {
                        let index = row_idx * cols + col_idx;
                        EssentialTile {
                            tab: tab.clone(),
                            active: active_tab == Some(tab.id),
                            collapsed: false,
                            index,
                            close_popup: Some(popup_open),
                            key: DiffKey::from(&("ess-pop", tab.id.0)),
                        }
                        .into_element()
                    })
                    .collect();
                // Keep incomplete final row aligned to the same column widths as full rows.
                while cells.len() < cols {
                    cells.push(rect().width(Size::flex(1.0)).into_element());
                }
                rect()
                    .key(("ess-pop-row", row_idx))
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .spacing(gap)
                    .children(cells)
            });

            rect()
                .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
                .position(Position::new_global().left(side_x).top(side_y))
                .width(Size::px(popup_w))
                .child(
                    surface_glass(16.0).shown(is_open).child(
                        rect()
                            .width(Size::px(popup_w))
                            .padding(Gaps::new(pad, pad, pad, pad))
                            .spacing(8.0)
                            .on_sized(move |e: Event<SizedEventData>| {
                                popup_area.set_if_modified((
                                    e.area.min_x(),
                                    e.area.min_y(),
                                    e.area.width(),
                                    e.area.height(),
                                ));
                            })
                            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                            .on_global_pointer_down({
                                let dismiss_core = core.clone();
                                move |e: Event<PointerEventData>| {
                                    let exp_open = {
                                        let m = dismiss_core.model().peek();
                                        is_explorer_active(&m) && m.focus.essentials_popover_open
                                    };
                                    if !*popup_open.peek() && !exp_open {
                                        return;
                                    }
                                    let at = (e.global_location().x as f32, e.global_location().y as f32);
                                    let inside = |(x, y, w, h): (f32, f32, f32, f32)| {
                                        (x..=x + w).contains(&at.0) && (y..=y + h).contains(&at.1)
                                    };
                                    let a = *trigger_anchor.peek();
                                    let trig_box = (a.x, a.y, a.width, a.height);
                                    if !inside(*popup_area.peek()) && !inside(trig_box) {
                                        popup_open.set_if_modified(false);
                                        if exp_open {
                                            dismiss_core.invoke_or_log(Command::Vim(
                                                VimCommand::SetExplorerEssentialsPopover { open: false },
                                            ));
                                        }
                                    }
                                }
                            })
                            .on_global_key_down({
                                let esc_core = core.clone();
                                move |e: Event<KeyboardEventData>| {
                                    if *popup_open.peek() && matches!(e.key, Key::Named(NamedKey::Escape)) {
                                        let (in_explorer, has_selection) = {
                                            let m = esc_core.model().peek();
                                            (is_explorer_active(&m), !m.focus.selection.is_empty())
                                        };
                                        if !in_explorer || !has_selection {
                                            popup_open.set_if_modified(false);
                                        }
                                    }
                                }
                            })
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .padding(Gaps::new(0.0, 2.0, 0.0, 2.0))
                                    .direction(Direction::Horizontal)
                                    .content(Content::Flex)
                                    .main_align(Alignment::SpaceBetween)
                                    .cross_align(Alignment::center())
                                    .child(
                                        label()
                                            .text("Essentials")
                                            .font_size(12.0)
                                            .font_weight(FontWeight::SEMI_BOLD)
                                            .color(palette.text),
                                    )
                                    .child(
                                        label()
                                            .text(ess_count.to_string())
                                            .font_size(11.0)
                                            .font_weight(FontWeight::MEDIUM)
                                            .color(palette.text_muted),
                                    ),
                            )
                            .child(rect().width(Size::fill()).spacing(gap).children(rows)),
                    ),
                )
        });

        rect()
            .width(Size::fill())
            .padding(Gaps::new(4.0, 0.0, 4.0, 0.0))
            .corner_radius(CornerRadius::new_all(8.0))
            .border(self.dnd_border.clone())
            .cross_align(Alignment::center())
            .on_sized({
                let drag_ctx = drag_ctx.clone();
                move |e: Event<SizedEventData>| {
                    if let Some(ref dnd) = drag_ctx {
                        dnd.register_essentials(crate::ui::dnd::RectBounds::from_area(e.area), ess_count);
                    }
                }
            })
            .child(trigger)
            .maybe_child(popover)
    }
}

#[derive(Clone, PartialEq)]
struct EssentialTile {
    tab: Tab,
    active: bool,
    collapsed: bool,
    index: usize,
    /// When rendered inside the collapsed Essentials grid popover, selecting a tile closes the popover.
    close_popup: Option<State<bool>>,
    key: DiffKey,
}

impl KeyExt for EssentialTile {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for EssentialTile {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let menu_state = try_use_menu_state();
        let sidebar_state = try_use_sidebar_state();
        let mut hovered = use_state(|| false);
        let mut press_origin = use_state(|| None::<(f32, f32)>);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let tab_id = self.tab.id;
        let index = self.index;
        let drop_target = TabMoveTarget::Essential { index };

        let group_merge_active = sidebar_state.is_some_and(|s| s.group_merge_target.read().is_some());
        let (is_being_dragged, is_drop_target) = match sidebar_state.and_then(|s| s.drag_state.read().clone()) {
            Some(d) => (
                d.tab_id == tab_id,
                !group_merge_active
                    && d.page_drop.is_none()
                    && d.panel_drop.is_none()
                    && d.target == Some(drop_target)
                    && d.tab_id != tab_id,
            ),
            None => (false, false),
        };

        // The active essential stands on a piece of liquid glass, tinted as its tile was, that materializes when it
        // becomes active and dissolves when it stops (LiquidGlassEverywhere.md).
        let active_tint = match theme.scheme {
            ResolvedScheme::Dark => crate::ui::liquid_glass::tokens::rgba(68.0, 64.0, 72.0, 0.85),
            ResolvedScheme::Light => crate::ui::liquid_glass::tokens::rgba(255.0, 255.0, 255.0, 0.88),
        };
        let mut plate_mounted = use_state(|| self.active);
        if self.active && !*plate_mounted.peek() {
            plate_mounted.set(true);
        }
        let inside_glass = use_inside_glass();
        let (tile_bg, tile_border) = match theme.scheme {
            ResolvedScheme::Dark => {
                let bg = if self.active {
                    if inside_glass {
                        Rgba::from_rgb_alpha(255, 255, 255, 0.18).to_color()
                    } else {
                        Color::TRANSPARENT
                    }
                } else if hovered() {
                    Rgba::from_rgb_alpha(255, 255, 255, 0.14).to_color()
                } else {
                    Rgba::from_rgb_alpha(255, 255, 255, 0.085).to_color()
                };
                let border = if is_drop_target || focus() == Focus::Keyboard {
                    theme.color(ThemeRole::Accent)
                } else if self.active {
                    Rgba::from_rgb_alpha(255, 255, 255, 0.22).to_color()
                } else {
                    Color::TRANSPARENT
                };
                (bg, border)
            }
            ResolvedScheme::Light => {
                let bg = if self.active {
                    if inside_glass {
                        Rgba::from_rgb_alpha(255, 255, 255, 0.82).to_color()
                    } else {
                        Color::TRANSPARENT
                    }
                } else if hovered() {
                    Rgba::from_rgb_alpha(255, 255, 255, 0.62).to_color()
                } else {
                    Rgba::from_rgb_alpha(0, 0, 0, 0.055).to_color()
                };
                let border = if is_drop_target || focus() == Focus::Keyboard {
                    theme.color(ThemeRole::Accent)
                } else if self.active {
                    Rgba::from_rgb_alpha(0, 0, 0, 0.10).to_color()
                } else {
                    Color::TRANSPARENT
                };
                (bg, border)
            }
        };

        let activate_core = core.clone();
        let close_popup = self.close_popup;
        let on_press = move |_: Event<PressEventData>| {
            if let Some(mut open) = close_popup {
                open.set_if_modified(false);
                let exp_open = {
                    let m = activate_core.model().peek();
                    is_explorer_active(&m) && m.focus.essentials_popover_open
                };
                if exp_open {
                    activate_core.invoke_or_log(Command::Vim(VimCommand::SetExplorerEssentialsPopover { open: false }));
                }
            }
            activate_core.invoke_or_log(Command::TabActivate { tab_id });
        };

        let menu_core = core.clone();
        let on_mouse_down = move |e: Event<MouseEventData>| {
            if e.button == Some(MouseButton::Right) {
                e.stop_propagation();
                if sidebar_state.is_some_and(|s| s.abort_active_drag() || s.suppress_context_menu_after_drag_abort()) {
                    if let Some(menu_state) = &menu_state {
                        menu_state.suppress_context_menu_briefly();
                    }
                    return;
                }
                if let Some(menu_state) = &menu_state {
                    let model = menu_core.model().peek().clone();
                    let position = (e.global_location.x as f32, e.global_location.y as f32);
                    open_tab_context_menu(menu_state, &model, tab_id, position);
                }
            } else if e.button == Some(MouseButton::Middle) {
                // ESS-02: Middle-click resets/unloads essential tile per pinned tab close behavior.
                e.stop_propagation();
                menu_core.invoke_or_log(Command::TabPinnedCloseAction { tab_id: Some(tab_id) });
            }
        };

        // ESS-01 / DND-01: Drag initiation on EssentialTile hooked into SidebarDragState.
        let drag_title = self.tab.display_title();
        let drag_favicon = self.tab.favicon.clone();
        let drag_favicon_image = self.tab.favicon_image.clone();
        let on_pointer_down = move |e: Event<PointerEventData>| {
            if e.button() == Some(MouseButton::Left) {
                if let Some(state) = sidebar_state {
                    state.clear_drag_abort_latch();
                }
                press_origin.set(Some((e.global_location().x as f32, e.global_location().y as f32)));
            }
        };
        let on_global_pointer_move = move |e: Event<PointerEventData>| {
            let Some((ox, oy)) = *press_origin.peek() else {
                return;
            };
            let px = e.global_location().x as f32;
            let py = e.global_location().y as f32;
            let dist = ((px - ox).powi(2) + (py - oy).powi(2)).sqrt();
            if let Some(state) = sidebar_state {
                let mut drag = state.drag_state;
                let dragging_this = drag
                    .peek()
                    .as_ref()
                    .is_some_and(|d| d.tab_id == tab_id && !d.is_preview);
                if dragging_this {
                    if let Some(current) = drag.write().as_mut() {
                        current.pointer_x = px;
                        current.pointer_y = py;
                    }
                } else if !state.is_drag_aborted_until_release() && dist >= DRAG_THRESHOLD_PX {
                    drag.set(Some(SidebarDragState {
                        tab_id,
                        tab_title: drag_title.clone(),
                        tab_favicon: drag_favicon.clone(),
                        tab_favicon_image: drag_favicon_image.clone(),
                        pointer_x: px,
                        pointer_y: py,
                        target: Some(drop_target),
                        page_drop: None,
                        panel_drop: None,
                        is_preview: false,
                    }));
                }
            }
        };
        let drop_core = core.clone();
        let on_global_pointer_up = move |e: Event<PointerEventData>| {
            if press_origin.peek().is_none() || e.button() == Some(MouseButton::Right) {
                return;
            }
            press_origin.set(None);
            if let Some(state) = sidebar_state {
                state.clear_drag_abort_latch();
                let finished = {
                    let mut drag = state.drag_state;
                    if drag
                        .peek()
                        .as_ref()
                        .is_some_and(|d| d.tab_id == tab_id && !d.is_preview)
                    {
                        drag.write().take()
                    } else {
                        None
                    }
                };
                if let Some(drag) = finished {
                    state.commit_tab_drag(drag, &drop_core, false);
                }
            }
        };

        let center_glyph: Element = if self.tab.is_loading {
            // ESS-04: Animated loading spinner on essential tile.
            Spinner::new(16.0, theme.color(ThemeRole::Accent)).into_element()
        } else {
            let waits = self.tab.favicon_image.is_none()
                && self
                    .tab
                    .favicon
                    .as_deref()
                    .is_some_and(|icon| icon.starts_with(SITE_MARK));
            let (tile, radius) = if waits { (26.0, 8.0) } else { (18.0, 5.0) };
            TabFavicon::new(self.tab.favicon_image.clone(), self.tab.favicon.clone())
                .tile(tile, 12.0, radius)
                .faded(
                    core.read_slices(crate::ui::core_view::SliceMask::TABS)
                        .is_tab_discarded(tab_id),
                )
                .into_element()
        };

        let tile_width = if self.collapsed { Size::px(38.0) } else { Size::fill() };
        let tile_height_px = if self.collapsed { 38.0 } else { ESSENTIAL_TILE_HEIGHT };
        let tile_height = Size::px(tile_height_px);
        let focus_target = FocusTarget::Essential(tab_id);
        let (tile_bg, tile_border_style, hint_badge, key_pointed) = {
            let model = core.read_slices(crate::ui::core_view::SliceMask::VIM);
            let base_border = Border::new()
                .width(if is_drop_target || focus() == Focus::Keyboard {
                    1.5
                } else {
                    1.0
                })
                .alignment(BorderAlignment::Inner)
                .fill(tile_border);
            (
                apply_explorer_background(tile_bg, &model, &focus_target, &theme),
                apply_explorer_border(base_border, &model, &focus_target, &theme),
                hint_badge_for_corner(&model, &focus_target, &theme),
                is_explorer_cursor_on(&model, &focus_target),
            )
        };

        // ESS-04: Clickable audio/mute corner badge when audible or muted.
        let mute_core = core.clone();
        let audio_badge = (self.tab.is_audible || self.tab.is_muted).then(|| {
            let icon = if self.tab.is_muted { "sound-off" } else { "sound" };
            rect()
                .position(Position::new_absolute().top(3.0).right(3.0))
                .width(Size::px(16.0))
                .height(Size::px(16.0))
                .corner_radius(CornerRadius::new_all(999.0))
                .background(if theme.scheme.is_dark() {
                    Color::from_argb(190, 22, 24, 34)
                } else {
                    Color::from_argb(215, 255, 255, 255)
                })
                .center()
                .cursor(CursorIcon::Pointer)
                .on_pointer_down(|e: Event<PointerEventData>| e.stop_propagation())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    mute_core.invoke_or_log(Command::TabToggleMute { tab_id: Some(tab_id) });
                })
                .child(
                    AnimatedIcon::new(icon)
                        .size(IconSize::Small)
                        .role(if self.tab.is_muted {
                            ThemeRole::TextMuted
                        } else {
                            ThemeRole::Accent
                        })
                        .active(!self.tab.is_muted),
                )
        });

        // ESS-04: Active essential blurred radial favicon glow aura behind a 2px-inset inner plate.
        let is_active = self.active;
        let (badge_bg, _) = favicon_badge_colors(self.tab.favicon.as_deref(), &theme);
        let glow_rgb = (badge_bg.r(), badge_bg.g(), badge_bg.b());
        let is_dark = theme.scheme == ResolvedScheme::Dark;
        let radius = if self.collapsed { 10.0 } else { ESSENTIAL_TILE_RADIUS };

        let inner_content = if is_active {
            let aura_cb = RenderCallback::new(move |ctx| {
                let RenderTarget::Background { canvas, .. } = &mut ctx.target else {
                    return;
                };
                let w = ctx.size.width;
                let h = ctx.size.height;
                if w <= 1.0 || h <= 1.0 {
                    return;
                }
                let cx = w * 0.5;
                let cy = h * 0.5;
                let r = w.max(h) * 0.95;
                let a_center: u8 = if is_dark { 175 } else { 130 };
                let colors = [
                    sk::Color4f::from(sk::Color::from_argb(a_center, glow_rgb.0, glow_rgb.1, glow_rgb.2)),
                    sk::Color4f::from(sk::Color::from_argb(a_center / 2, glow_rgb.0, glow_rgb.1, glow_rgb.2)),
                    sk::Color4f::from(sk::Color::from_argb(0, glow_rgb.0, glow_rgb.1, glow_rgb.2)),
                ];
                let positions = [0.0_f32, 0.55_f32, 1.0_f32];
                let grad = sk::gradient::Gradient::new(
                    sk::gradient::Colors::new(&colors, Some(&positions), sk::TileMode::Clamp, None),
                    sk::gradient::Interpolation::default(),
                );
                let mut paint = sk::Paint::default();
                paint.set_anti_alias(true);
                if let Some(shader) = sk::gradient::shaders::radial_gradient((sk::Point::new(cx, cy), r), &grad, None) {
                    paint.set_shader(shader);
                }
                canvas.draw_rect(sk::Rect::from_xywh(0.0, 0.0, w, h), &paint);
            });
            rect()
                .width(Size::fill())
                .height(Size::fill())
                .padding(Gaps::new_all(2.0))
                .background(Fill::Callback(aura_cb))
                .child(
                    rect()
                        .width(Size::fill())
                        .height(Size::fill())
                        .corner_radius(CornerRadius::new_all((radius - 2.0).max(4.0)))
                        .background(tile_bg)
                        .center()
                        .child(center_glyph),
                )
        } else {
            rect()
                .width(Size::fill())
                .height(Size::fill())
                .background(tile_bg)
                .center()
                .child(center_glyph)
        };

        let tile_opacity = if is_being_dragged { 0.42 } else { 1.0 };

        // The tile has no padding: the plate covers it as laid out. Inside a glass popover, skip nested glass.
        let active_plate = (!inside_glass).then(|| {
            crate::ui::kit::full_box(Gaps::new_all(0.0))
                .interactive(Interactive::No)
                .layer(crate::ui::kit::liquid::UNDER_CONTENT)
                .maybe_child((*plate_mounted.read()).then(|| {
                    crate::ui::kit::surface_glass(radius)
                        .elevated(false)
                        .variant(crate::ui::liquid_glass::GlassVariant::Default)
                        .tint(active_tint)
                        .optical(true)
                        .adaptive(false)
                        .width(Size::percent(100.0))
                        .height(Size::percent(100.0))
                        .pops_in(false)
                        .shown(self.active)
                }))
        });
        let tile = rect()
            .maybe_child(active_plate)
            .a11y_id(a11y_id)
            .a11y_focusable(true)
            .a11y_role(AccessibilityRole::Tab)
            .a11y_alt(format!("Essential: {}", self.tab.display_title()))
            .width(tile_width)
            .height(tile_height)
            .corner_radius(CornerRadius::new_all(radius))
            .overflow(Overflow::Clip)
            .border(tile_border_style)
            .opacity(tile_opacity)
            .on_sized(move |e: Event<SizedEventData>| {
                if let Some(state) = sidebar_state {
                    state.set_tab_anchor(tab_id, crate::ui::chrome::menus::AnchorRect::from_area(e.area));
                }
            })
            .center()
            .cursor(CursorIcon::Pointer)
            .on_pointer_over(move |_| {
                hovered.set_if_modified(true);
                if let Some(state) = sidebar_state {
                    state.set_drag_target(drop_target);
                }
            })
            .on_pointer_out(move |_| hovered.set_if_modified(false))
            .on_pointer_down(on_pointer_down)
            .on_global_pointer_move(on_global_pointer_move)
            .on_global_pointer_up(on_global_pointer_up)
            .on_press(on_press)
            .on_mouse_down(on_mouse_down)
            .child(inner_content)
            .maybe_child(audio_badge)
            .maybe_child(hint_badge);

        let styled_tile = if self.active && theme.scheme == ResolvedScheme::Light {
            tile.shadow(
                Shadow::new()
                    .x(0.0)
                    .y(1.0)
                    .blur(3.0)
                    .color(Color::from_argb(26, 0, 0, 0)),
            )
        } else {
            tile
        };

        let wrapped = KitTooltip::new(self.tab.display_title())
            .enabled(!is_being_dragged)
            .pointed(key_pointed)
            .child(styled_tile);

        if self.collapsed {
            wrapped.into_element()
        } else if is_drop_target {
            rect()
                .width(Size::flex(1.0))
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .spacing(2.0)
                .child(VerticalDropIndicatorBar {
                    height: tile_height_px - 6.0,
                })
                .child(rect().width(Size::flex(1.0)).child(wrapped))
                .into_element()
        } else {
            rect().width(Size::flex(1.0)).child(wrapped).into_element()
        }
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Promo card shown when there are no essentials (Zen's `ZenEssentialsPromo`, `ESS-05`).
///
/// Uses `14px` corner radius, a `1px` dashed outline switching to solid on `dragover`, and a `100ms` background transition.
#[derive(Clone, PartialEq)]
pub struct EssentialsPromoCard {
    pub drag_over: bool,
}

impl Component for EssentialsPromoCard {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let palette = ChromePalette::for_theme(&theme);
        let accent = theme.rgba(ThemeRole::Accent);
        let is_dark = theme.scheme.is_dark();

        let drag_anim = use_animation_with_dependencies(&self.drag_over, move |conf, over| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *over { (0.0, 1.0) } else { (1.0, 0.0) };
            AnimNum::new(from, to)
                .duration(Duration::from_millis(100))
                .ease(Ease::InOut)
                .function(Function::Quad)
        });

        let t = drag_anim.get().value().clamp(0.0, 1.0);
        let base_a = if is_dark { 0.18 } else { 0.13 };
        let over_a = if is_dark { 0.34 } else { 0.24 };
        let bg = accent.with_alpha(base_a + (over_a - base_a) * t).to_color();
        let drag_over = self.drag_over;
        let stroke_sk = if drag_over {
            let c = accent.with_alpha(0.90).to_color();
            sk::Color::from_argb(c.a(), c.r(), c.g(), c.b())
        } else if is_dark {
            sk::Color::from_argb(145, 255, 255, 255)
        } else {
            sk::Color::from_argb(135, 24, 28, 42)
        };

        let bg_sk = sk::Color::from_argb(bg.a(), bg.r(), bg.g(), bg.b());
        let promo_cb = RenderCallback::new(move |ctx| {
            let RenderTarget::Background { canvas, .. } = &mut ctx.target else {
                return;
            };
            let w = ctx.size.width;
            let h = ctx.size.height;
            if w <= 2.0 || h <= 2.0 {
                return;
            }
            let fill_rr = sk::RRect::new_rect_xy(
                sk::Rect::from_xywh(0.0, 0.0, w, h),
                ESSENTIAL_TILE_RADIUS,
                ESSENTIAL_TILE_RADIUS,
            );
            let mut fill_paint = sk::Paint::default();
            fill_paint.set_anti_alias(true);
            fill_paint.set_style(sk::PaintStyle::Fill);
            fill_paint.set_color(bg_sk);
            canvas.draw_rrect(fill_rr, &fill_paint);

            let mut stroke_paint = sk::Paint::default();
            stroke_paint.set_anti_alias(true);
            stroke_paint.set_style(sk::PaintStyle::Stroke);
            stroke_paint.set_stroke_width(1.1);
            stroke_paint.set_color(stroke_sk);
            if !drag_over && let Some(effect) = sk::PathEffect::dash(&[4.0, 3.0], 0.0) {
                stroke_paint.set_path_effect(effect);
            }
            let stroke_rr = sk::RRect::new_rect_xy(
                sk::Rect::from_xywh(0.75, 0.75, w - 1.5, h - 1.5),
                ESSENTIAL_TILE_RADIUS,
                ESSENTIAL_TILE_RADIUS,
            );
            canvas.draw_rrect(stroke_rr, &stroke_paint);
        });

        rect()
            .a11y_role(AccessibilityRole::GenericContainer)
            .a11y_alt("Add to Essentials — Keep your favorite tabs just a click away")
            .width(Size::fill())
            .padding(Gaps::new(14.0, 10.0, 14.0, 10.0))
            .spacing(4.0)
            .cross_align(Alignment::center())
            .main_align(Alignment::center())
            .corner_radius(CornerRadius::new_all(ESSENTIAL_TILE_RADIUS))
            .background(Fill::Callback(promo_cb))
            .child(
                Icon::new("add-to-essentials")
                    .size(IconSize::Regular)
                    .role(ThemeRole::Text),
            )
            .child(
                label()
                    .width(Size::fill())
                    .text("Add to Essentials")
                    .font_size(12.0)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .text_align(TextAlign::Center)
                    .color(palette.text),
            )
            .child(
                label()
                    .width(Size::fill())
                    .text("Keep your favorite tabs just a click away")
                    .font_size(10.5)
                    .text_align(TextAlign::Center)
                    .color(palette.text_muted),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn essential_columns_scale_responsively_up_to_four() {
        assert_eq!(compute_essential_columns(186.0, 6), 3);
        assert_eq!(compute_essential_columns(260.0, 6), 4);
        assert_eq!(compute_essential_columns(400.0, 8), 4);
        assert_eq!(compute_essential_columns(260.0, 2), 2);
    }
}
