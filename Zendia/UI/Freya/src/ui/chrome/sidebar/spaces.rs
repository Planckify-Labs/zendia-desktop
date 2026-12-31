/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Space header above the active space's tabs (`REN-04`, `SPC-04`) and the space switcher icon strip in the sidebar
//! foot row (`SPC-01`, `SPC-02`, `SPC-06`, `DND-01`, `DND-02`).

use crate::ui::chrome::layout::ChromePalette;
use crate::ui::chrome::menus::{open_space_context_menu, try_use_menu_state};
use crate::ui::chrome::sidebar::rename::{RenameTarget, commit_rename};
use crate::ui::chrome::sidebar::state::{alt_scroll_space_step, try_use_sidebar_state};
use crate::ui::chrome::sidebar::tab_row::InlineRenameField;
use crate::ui::core_view::use_core;
use crate::ui::kit::{Icon, IconSize, KitTooltip, SpaceIcon, icon_exists};
use crate::ui::liquid_glass::motion::SpringSpec;
use crate::ui::liquid_glass::spring::use_spring_spec;
use crate::ui::liquid_glass::use_glass_appearance;
use crate::ui::theme::{ResolvedScheme, Rgba, ThemeRole, motion, use_theme};
use crate::ui::vim::explorer::{apply_explorer_border, is_explorer_cursor};
use freya::animation::*;
use freya::prelude::*;
use std::time::{Duration, Instant};
use zendia_browser_core::commands::Command;
use zendia_browser_core::focus::FocusTarget;
use zendia_browser_core::model::{Space, SpaceId};

const SLIDE: SpringSpec = SpringSpec::new(0.3, 0.0);
const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(400);
const SPACE_DRAG_THRESHOLD_PX: f32 = 5.0;

fn is_emoji_str(s: &str) -> bool {
    !s.is_empty() && !s.is_ascii()
}

/// Header above the space's pinned tabs and folders displaying the active space's icon, name, collapsible pinned-tabs
/// chevron, and hover-revealed `...` space actions button (`REN-04`, `SPC-04`).
#[derive(Clone, PartialEq)]
pub struct SpaceHeader {
    pub space: Option<Space>,
    pub collapsed: bool,
    pub floating: bool,
    pub has_pinned_tabs: bool,
}

impl Component for SpaceHeader {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let palette = ChromePalette::for_theme(&theme);
        let menu_state = try_use_menu_state();
        let sidebar_state = try_use_sidebar_state();
        let mut hovered = use_state(|| false);
        let mut actions_hovered = use_state(|| false);
        let mut actions_pos = use_state(|| (140.0_f32, 180.0_f32));
        let mut last_click = use_state(|| None::<Instant>);
        let a11y_id = use_a11y();

        let space_id = self.space.as_ref().map(|s| s.id);
        let name = self
            .space
            .as_ref()
            .map(|s| s.name.clone())
            .unwrap_or_else(|| "Space".to_string());
        let icon = self.space.as_ref().map(|s| s.icon.clone()).unwrap_or_default();
        let is_renaming = space_id.is_some() && sidebar_state.is_some_and(|s| *s.renaming_space.read() == space_id);
        let (pinned_collapsed, is_private_window) = {
            let model = core.read_slices(crate::ui::core_view::SliceMask::TABS);
            (
                space_id.is_some_and(|id| model.collapsed_pinned_spaces.contains(&id)),
                model.is_private_window(),
            )
        };

        // SPC-04: Hover fades in the `...` actions button over 100ms (`zen-workspaces.css:280-322`).
        let show_actions = hovered() && !is_renaming && !self.collapsed && !is_private_window && space_id.is_some();
        let actions_fade = use_animation_with_dependencies(&show_actions, move |conf, shown| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *shown { (0.0, 1.0) } else { (1.0, 0.0) };
            AnimNum::new(from, to)
                .duration(Duration::from_millis(100))
                .ease(Ease::InOut)
                .function(Function::Quad)
        });

        // SPC-04: Chevron rotates 90deg (expanded) <-> 0deg (collapsed) over 100ms.
        let chevron_rot = use_animation_with_dependencies(&pinned_collapsed, move |conf, col| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *col { (90.0, 0.0) } else { (0.0, 90.0) };
            AnimNum::new(from, to)
                .duration(Duration::from_millis(100))
                .ease(Ease::Out)
                .function(Function::Quad)
        });

        let menu_core = core.clone();
        let on_mouse_down = move |e: Event<MouseEventData>| {
            if !is_private_window
                && e.button == Some(MouseButton::Right)
                && let Some(id) = space_id
            {
                e.stop_propagation();
                if let Some(menu_state) = &menu_state {
                    let model = menu_core.model().peek().clone();
                    let position = (e.global_location.x as f32, e.global_location.y as f32);
                    open_space_context_menu(menu_state, &model, id, position);
                }
            }
        };

        if self.collapsed {
            let glyph: Element = if is_emoji_str(&icon) {
                label().text(icon).font_size(13.0).color(palette.text).into_element()
            } else if icon_exists(&icon) {
                Icon::new(icon)
                    .size(IconSize::Regular)
                    .role(if self.floating {
                        ThemeRole::Text
                    } else {
                        ThemeRole::TextMuted
                    })
                    .into_element()
            } else {
                Icon::new("spaces")
                    .size(IconSize::Regular)
                    .role(if self.floating {
                        ThemeRole::Text
                    } else {
                        ThemeRole::TextMuted
                    })
                    .into_element()
            };
            let btn = rect()
                .a11y_id(a11y_id)
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(format!("Space: {name}"))
                .width(if self.floating { Size::px(38.0) } else { Size::fill() })
                .height(Size::px(if self.floating { 34.0 } else { 32.0 }))
                .corner_radius(CornerRadius::new_all(if self.floating { 999.0 } else { 8.0 }))
                .background(if hovered() {
                    if self.floating {
                        palette.surface_pill
                    } else {
                        palette.tab_hover_bg
                    }
                } else {
                    Color::TRANSPARENT
                })
                .center()
                .on_pointer_over(move |_| hovered.set_if_modified(true))
                .on_pointer_out(move |_| hovered.set_if_modified(false))
                .on_mouse_down(on_mouse_down)
                .child(glyph);
            return rect()
                .width(Size::fill())
                .center()
                .child(KitTooltip::new(name).beside(true).child(btn))
                .into_element();
        }

        let name_for_dbl = name.clone();
        let on_press = move |_: Event<PressEventData>| {
            if is_renaming || is_private_window {
                return;
            }
            let now = Instant::now();
            let is_double = last_click
                .peek()
                .is_some_and(|prev| now.duration_since(prev) <= DOUBLE_CLICK_WINDOW);
            if is_double && let (Some(id), Some(state)) = (space_id, sidebar_state) {
                last_click.set(None);
                state.start_space_rename(id, name_for_dbl.clone());
            } else {
                last_click.set(Some(now));
            }
        };

        // SPC-04: Leading icon / collapsible pinned-tabs chevron on hover when pinned tabs exist.
        let show_chevron = self.has_pinned_tabs && (hovered() || pinned_collapsed);
        let leading_el: Option<Element> = if show_chevron && let Some(id) = space_id {
            let deg = chevron_rot.get().value();
            let toggle_core = core.clone();
            Some(
                KitTooltip::new(if pinned_collapsed {
                    "Show pinned tabs"
                } else {
                    "Hide pinned tabs"
                })
                .child(
                    rect()
                        .a11y_role(AccessibilityRole::Button)
                        .a11y_alt("Toggle pinned tabs")
                        .width(Size::px(18.0))
                        .height(Size::px(18.0))
                        .corner_radius(CornerRadius::new_all(4.0))
                        .center()
                        .cursor(CursorIcon::Pointer)
                        .on_pointer_down(|e: Event<PointerEventData>| e.stop_propagation())
                        .on_press(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            toggle_core.invoke_or_log(Command::SidebarSetPinnedCollapsed {
                                space_id: id,
                                collapsed: None,
                            });
                        })
                        .child(
                            rect().rotate(deg).center().child(
                                Icon::new("chevron-right")
                                    .size(IconSize::Regular)
                                    .role(ThemeRole::TextMuted),
                            ),
                        ),
                )
                .into_element(),
            )
        } else if is_emoji_str(&icon) {
            Some(label().text(icon).font_size(13.0).color(palette.text).into_element())
        } else if icon_exists(&icon) {
            Some(
                Icon::new(icon)
                    .size(IconSize::Regular)
                    .role(ThemeRole::Text)
                    .into_element(),
            )
        } else {
            None
        };

        let title_el: Element = if is_renaming && let (Some(id), Some(state)) = (space_id, sidebar_state) {
            InlineRenameField {
                draft: state.rename_draft,
                placeholder: "Space name",
                on_commit: EventHandler::new({
                    let core = core.clone();
                    move |text: String| commit_rename(&core, state, RenameTarget::Space(id), text)
                }),
                on_cancel: EventHandler::new(move |_| {
                    state.cancel_rename();
                }),
                key: DiffKey::from(&("space-rename", id.0)),
            }
            .into_element()
        } else {
            label()
                .text(name.clone())
                .width(Size::flex(1.0))
                .font_size(12.5)
                .font_weight(FontWeight::SEMI_BOLD)
                .color(palette.text)
                .max_lines(1)
                .text_overflow(TextOverflow::Ellipsis)
                .into_element()
        };

        let actions_opacity = actions_fade.get().value().clamp(0.0, 1.0);
        let actions_core = core.clone();
        let actions_btn = (actions_opacity > 0.02 && space_id.is_some()).then(|| {
            let id = space_id.expect("checked");
            rect()
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt("Space actions")
                .width(Size::px(22.0))
                .height(Size::px(22.0))
                .corner_radius(CornerRadius::new_all(5.0))
                .background(if actions_hovered() {
                    palette.surface_pill
                } else {
                    Color::TRANSPARENT
                })
                .opacity(actions_opacity)
                .center()
                .cursor(CursorIcon::Pointer)
                .on_sized(move |e: Event<SizedEventData>| {
                    actions_pos.set_if_modified((e.area.min_x(), e.area.max_y() + 4.0));
                })
                .on_pointer_over(move |_| actions_hovered.set_if_modified(true))
                .on_pointer_out(move |_| actions_hovered.set_if_modified(false))
                .on_pointer_down(|e: Event<PointerEventData>| e.stop_propagation())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    if let Some(ms) = &menu_state {
                        let model = actions_core.model().peek().clone();
                        open_space_context_menu(ms, &model, id, *actions_pos.peek());
                    }
                })
                .child(Icon::new("more").size(IconSize::Regular).role(if actions_hovered() {
                    ThemeRole::Text
                } else {
                    ThemeRole::TextMuted
                }))
        });

        rect()
            .a11y_id(a11y_id)
            .a11y_focusable(!is_renaming)
            .a11y_role(AccessibilityRole::Heading)
            .a11y_alt(format!("Space: {name}"))
            .width(Size::fill())
            .height(Size::px(32.0))
            .padding(Gaps::new(0.0, 6.0, 0.0, 8.0))
            .spacing(6.0)
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .corner_radius(CornerRadius::new_all(8.0))
            .background(if hovered() || is_renaming {
                palette.tab_hover_bg
            } else {
                Color::TRANSPARENT
            })
            .on_pointer_over(move |_| hovered.set_if_modified(true))
            .on_pointer_out(move |_| hovered.set_if_modified(false))
            .on_press(on_press)
            .on_mouse_down(on_mouse_down)
            .maybe_child(leading_el)
            .child(title_el)
            .maybe_child(is_private_window.then(crate::ui::chrome::PrivateWindowBadge::new))
            .maybe_child(actions_btn)
            .into_element()
    }
}

/// Interactive space switcher icons in the sidebar bottom row (`SPC-01`, `SPC-02`, `SPC-06`, `DND-02`).
#[derive(Clone, PartialEq)]
pub struct SpaceSwitcher {
    pub spaces: Vec<Space>,
    pub active_space: Option<SpaceId>,
    pub compact: bool,
    pub vertical: bool,
    pub floating: bool,
    /// Horizontal width budget available between leading and trailing bottom-bar buttons.
    pub max_width: Option<f32>,
}

impl Component for SpaceSwitcher {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let active_space = self.active_space;
        let compact = self.compact;
        let count = self.spaces.len();
        // When the spaces don't all fit, the shown ones follow the explorer cursor, else the active space.
        let cursor_space = {
            let model = core.read_slices(crate::ui::core_view::SliceMask::VIM);
            self.spaces
                .iter()
                .position(|space| is_explorer_cursor(&model, &FocusTarget::Space(space.id)))
        };
        let active_index = cursor_space
            .or_else(|| self.spaces.iter().position(|space| Some(space.id) == active_space))
            .unwrap_or(0);

        // NB: The collapsed sidebar stacks the switcher above its foot buttons, so it gets a height budget the same way
        //     the foot row gives it a width budget. Past the budget, inactive spaces shrink to dots, and past what dots
        //     can hold, only the spaces around the active one show; the wheel steps through all of them.
        let layout = if self.vertical {
            switcher_layout(SwitcherMetrics {
                count,
                active_index,
                full: VERTICAL_ITEM_HEIGHT,
                gap: VERTICAL_GAP,
                min_dot: VERTICAL_MIN_DOT,
                max_dot: VERTICAL_MAX_DOT,
                budget: VERTICAL_BUDGET,
                force_overflow: false,
            })
        } else {
            let base_size = if compact { 19.0 } else { 24.0 };
            let gap = if compact { 2.0 } else { 4.0 };
            let full = if compact { 18.0 } else { base_size };
            let full_needed = count as f32 * base_size + count.saturating_sub(1) as f32 * gap;
            let wants_dots =
                self.max_width.is_some_and(|limit| full_needed > limit) || count > 3 || (compact && count > 2);
            let mut layout = switcher_layout(SwitcherMetrics {
                count,
                active_index,
                full: if wants_dots { full } else { base_size },
                gap: if wants_dots { 0.0 } else { gap },
                min_dot: 6.0,
                max_dot: 10.0,
                budget: self.max_width.unwrap_or(f32::INFINITY),
                force_overflow: wants_dots,
            });
            layout.gap = if layout.overflow { 0.0 } else { gap };
            layout
        };

        // Where the shown window starts, sliding between spaces instead of jumping.
        let (start, end) = layout.window;
        let mut slide = use_spring_spec(start as f32, SLIDE);
        let reduce_motion = use_glass_appearance().reduce_motion;
        if slide.peek().target != start as f32 {
            slide.set(start as f32, reduce_motion, None);
        }
        let position = slide.value().clamp(0.0, count.saturating_sub(end - start) as f32);
        let sliding = position != start as f32;
        // Mid slide, the spaces leaving and arriving are both drawn.
        let first = (position.floor() as usize).min(start);
        let last = (position.ceil() as usize + (end - start)).clamp(end, count);
        let step = layout.dot + layout.gap;
        let shift = (first as f32 - position) * step;
        // The strip's size at rest, hovered dot and all, so the bar around it holds still while it slides.
        let mut rest_size = use_state(|| 0.0f32);
        let held_size = match *rest_size.peek() {
            size if size > 0.0 => size,
            _ => layout.full + (end - start).saturating_sub(1) as f32 * step,
        };

        let wheel_core = core.clone();
        let mut wheel_travel = use_state(|| 0.0f64);
        let on_wheel = move |e: Event<WheelEventData>| {
            e.stop_propagation();
            if matches!(e.phase, TouchPhase::Ended | TouchPhase::Cancelled) {
                wheel_travel.set(0.0);
                return;
            }
            // SPC-02: One space per wheel notch; a touchpad's fine deltas add up to a notch first.
            let delta = if e.delta_x.abs() >= e.delta_y.abs() {
                e.delta_x
            } else {
                e.delta_y
            };
            let mut travel = *wheel_travel.peek();
            let step = alt_scroll_space_step(delta, e.source, &mut travel);
            wheel_travel.set(travel);
            if let Some(direction) = step {
                wheel_core.invoke_or_log(if direction < 0 {
                    Command::SpacePrevious
                } else {
                    Command::SpaceNext
                });
            }
        };

        let direction = if self.vertical {
            Direction::Vertical
        } else {
            Direction::Horizontal
        };
        let track = rect()
            .direction(direction)
            .cross_align(Alignment::center())
            .spacing(layout.gap);
        let track = if self.vertical {
            track.offset_y(shift)
        } else {
            track.offset_x(shift)
        };
        // Only a sliding strip is held to its size and clipped: at rest a hovered dot may grow it.
        let vertical = self.vertical;
        let viewport = match (sliding, vertical) {
            (false, _) => rect(),
            (true, true) => rect().height(Size::px(held_size)).overflow(Overflow::Clip),
            (true, false) => rect().width(Size::px(held_size)).overflow(Overflow::Clip),
        };
        let viewport = viewport.on_sized(move |e: Event<SizedEventData>| {
            if !sliding {
                rest_size.set_if_modified(if vertical { e.area.height() } else { e.area.width() });
            }
        });
        // The foot row's switcher is not clipped: a hovered dot grows into the gaps beside it rather than being cut.
        let container = if self.vertical {
            rect().cross_align(Alignment::center())
        } else {
            rect()
                .width(Size::flex(1.0))
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .main_align(Alignment::center())
        };

        let floating = self.floating;
        container.on_wheel(on_wheel).child(
            viewport.child(
                track.children(
                    self.spaces
                        .iter()
                        .enumerate()
                        .skip(first)
                        .take(last - first)
                        .map(|(idx, space)| {
                            SpaceSwitcherButton {
                                space: space.clone(),
                                index: idx,
                                active: active_space == Some(space.id),
                                compact,
                                vertical,
                                floating,
                                overflow_mode: layout.overflow,
                                active_w: layout.full,
                                dot_w: layout.dot,
                                key: DiffKey::from(&space.id.0),
                            }
                            .into_element()
                        }),
                ),
            ),
        )
    }
}

/// Size of a space button in the collapsed sidebar's vertical switcher. It matches the dense foot buttons below it
/// (26px, 4px apart), so the whole column sits on one grid.
const VERTICAL_ITEM_HEIGHT: f32 = 26.0;
const VERTICAL_ITEM_WIDTH: f32 = 26.0;
const VERTICAL_GAP: f32 = 4.0;
/// Smallest dot row that is still easy to point at.
const VERTICAL_MIN_DOT: f32 = 10.0;
const VERTICAL_MAX_DOT: f32 = 14.0;
/// Room for six full buttons; beyond that the switcher shrinks rather than pushing the tabs up.
const VERTICAL_BUDGET: f32 = 6.0 * VERTICAL_ITEM_HEIGHT + 5.0 * VERTICAL_GAP;

#[derive(Clone, Copy, Debug)]
struct SwitcherMetrics {
    count: usize,
    active_index: usize,
    /// Main-axis size of a full button.
    full: f32,
    gap: f32,
    min_dot: f32,
    max_dot: f32,
    /// Main-axis room the switcher may take.
    budget: f32,
    /// Use dots even when full buttons would fit (the foot row's Zen rule for more than three spaces).
    force_overflow: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct SwitcherLayout {
    /// Inactive spaces show as dots.
    overflow: bool,
    full: f32,
    dot: f32,
    gap: f32,
    /// The spaces shown, as `start..end` indices; always holds the active space.
    window: (usize, usize),
}

fn switcher_layout(m: SwitcherMetrics) -> SwitcherLayout {
    let count = m.count;
    let all = (0, count);
    let full_needed = count as f32 * m.full + count.saturating_sub(1) as f32 * m.gap;
    if count <= 1 || (!m.force_overflow && full_needed <= m.budget) {
        return SwitcherLayout {
            overflow: false,
            full: m.full,
            dot: m.max_dot,
            gap: m.gap,
            window: all,
        };
    }
    // NB: One full button for the active space, dots for the rest, each dot with its gap after it.
    let room_for_dots = (m.budget - m.full).max(0.0);
    let per_dot = room_for_dots / (count - 1) as f32 - m.gap;
    let dot = if per_dot.is_finite() {
        per_dot.floor().clamp(m.min_dot, m.max_dot)
    } else {
        m.max_dot
    };
    let fitting_dots = if m.budget.is_finite() {
        (room_for_dots / (dot + m.gap)).floor() as usize
    } else {
        count - 1
    };
    let shown = (fitting_dots + 1).clamp(1, count);
    let active = m.active_index.min(count - 1);
    let start = active.saturating_sub((shown - 1) / 2).min(count - shown);
    SwitcherLayout {
        overflow: true,
        full: m.full,
        dot,
        gap: m.gap,
        window: (start, start + shown),
    }
}

#[derive(Clone, PartialEq)]
struct SpaceSwitcherButton {
    space: Space,
    index: usize,
    active: bool,
    compact: bool,
    vertical: bool,
    floating: bool,
    overflow_mode: bool,
    /// Main-axis size of the button: its width in the foot row, its height in the vertical switcher.
    active_w: f32,
    dot_w: f32,
    key: DiffKey,
}

impl KeyExt for SpaceSwitcherButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for SpaceSwitcherButton {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let palette = ChromePalette::for_theme(&theme);
        let menu_state = try_use_menu_state();
        let sidebar_state = try_use_sidebar_state();
        let drag_ctx = crate::ui::dnd::try_use_drag_context();
        let mut hovered = use_state(|| false);
        let mut press_origin = use_state(|| None::<(f32, f32)>);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        // Space-icon hover no longer switches spaces when dragging tabs.

        let space_id = self.space.id;
        use_drop({
            let drag_ctx = drag_ctx.clone();
            move || {
                if let Some(ref dnd) = drag_ctx {
                    dnd.unregister_space_icon(space_id);
                }
            }
        });
        let index = self.index;
        let is_dnd_hovered = drag_ctx
            .as_ref()
            .is_some_and(|d| d.hovered_space_icon() == Some(space_id));
        let is_hovered = hovered() || is_dnd_hovered;

        let (reorder_active, is_dragged_space) = match sidebar_state.and_then(|s| *s.dragging_space.read()) {
            Some((drag_id, _)) => (true, drag_id == space_id),
            None => (false, false),
        };

        // SPC-06 & SPC-01: Smooth 180ms opacity transition (0.7 rest, 1.0 active/hover/dragged, 0.2 dimmed during reorder).
        let target_opacity = if reorder_active && !is_dragged_space {
            0.20
        } else if self.active || is_hovered || is_dragged_space {
            1.0
        } else {
            0.70
        };
        let opacity_anim = use_animation_with_dependencies(&((target_opacity * 100.0) as i32), move |conf, pct| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let to = (*pct as f32) / 100.0;
            AnimNum::new(to, to)
                .duration(motion::SPACE_ICON_TRANSITION)
                .ease(Ease::Out)
                .function(Function::Quad)
        });

        // SPC-02: In overflow dot mode, inactive unhovered spaces collapse to compact dots and expand over 150ms.
        let collapsed_to_dot = self.overflow_mode && !self.active && !is_hovered && !is_dragged_space;
        let base_size = self.active_w;
        let dot_size = self.dot_w;
        let width_anim = use_animation_with_dependencies(&collapsed_to_dot, move |conf, dot_mode| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *dot_mode {
                (base_size, dot_size)
            } else {
                (dot_size, base_size)
            };
            AnimNum::new(from, to)
                .duration(Duration::from_millis(150))
                .ease(Ease::InOut)
                .function(Function::Quad)
        });

        let switch_core = core.clone();
        let on_press = move |_: Event<PressEventData>| {
            switch_core.invoke_or_log(Command::SpaceSwitch { space_id });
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
                    open_space_context_menu(menu_state, &model, space_id, position);
                }
            }
        };

        // SPC-01: Drag-to-reorder space icons (5px threshold).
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
            if dist >= SPACE_DRAG_THRESHOLD_PX
                && let Some(state) = sidebar_state
                && !state.is_drag_aborted_until_release()
            {
                let mut ds = state.dragging_space;
                if ds.peek().is_none() {
                    ds.set(Some((space_id, index)));
                }
            }
        };
        let reorder_core = core.clone();
        let on_global_pointer_up = move |e: Event<PointerEventData>| {
            if press_origin.peek().is_none() || e.button() == Some(MouseButton::Right) {
                return;
            }
            press_origin.set(None);
            if let Some(state) = sidebar_state {
                state.clear_drag_abort_latch();
                let mut ds = state.dragging_space;
                let current_drag = *ds.peek();
                if let Some((drag_id, target_idx)) = current_drag
                    && drag_id == space_id
                {
                    ds.set(None);
                    if target_idx != index {
                        reorder_core.invoke_or_log(Command::SpaceReorder {
                            space_id: drag_id,
                            index: target_idx,
                        });
                    }
                }
            }
        };

        let on_pointer_over = move |_| {
            hovered.set_if_modified(true);
            if let Some(state) = sidebar_state {
                let mut ds = state.dragging_space;
                let current_drag = *ds.peek();
                if let Some((drag_id, _)) = current_drag
                    && drag_id != space_id
                {
                    ds.set(Some((drag_id, index)));
                }
            }
        };

        let bg = if is_dnd_hovered {
            theme.rgba(ThemeRole::Accent).with_alpha(0.20).to_color()
        } else if self.active || is_dragged_space {
            palette.surface_pill
        } else if is_hovered {
            palette.tab_hover_bg
        } else {
            Color::TRANSPARENT
        };

        let dot_color = match theme.scheme {
            ResolvedScheme::Dark => {
                Rgba::from_rgb_alpha(255, 255, 255, if self.active { 0.90 } else { 0.45 }).to_color()
            }
            ResolvedScheme::Light => Rgba::from_rgb_alpha(24, 28, 42, if self.active { 0.85 } else { 0.40 }).to_color(),
        };

        let icon_el: Element = if collapsed_to_dot {
            rect()
                .width(Size::px(4.0))
                .height(Size::px(4.0))
                .corner_radius(CornerRadius::new_all(999.0))
                .background(dot_color)
                .into_element()
        } else if is_emoji_str(&self.space.icon) {
            label()
                .text(self.space.icon.clone())
                .font_size(if self.compact { 11.0 } else { 12.5 })
                .color(palette.text)
                .into_element()
        } else if !self.space.icon.is_empty() {
            SpaceIcon::new(self.space.icon.clone())
                .size(if self.compact {
                    IconSize::Small
                } else {
                    IconSize::Regular
                })
                .role(if self.active || is_hovered {
                    ThemeRole::Text
                } else {
                    ThemeRole::TextMuted
                })
                .into_element()
        } else {
            rect()
                .width(Size::px(if self.active { 7.0 } else { 6.0 }))
                .height(Size::px(if self.active { 7.0 } else { 6.0 }))
                .corner_radius(CornerRadius::new_all(999.0))
                .background(dot_color)
                .into_element()
        };

        let focus_border = if is_dnd_hovered {
            Border::new()
                .width(1.5)
                .alignment(BorderAlignment::Inner)
                .fill(theme.color(ThemeRole::Accent))
        } else if focus() == Focus::Keyboard {
            Border::new()
                .width(1.5)
                .alignment(BorderAlignment::Inner)
                .fill(theme.color(ThemeRole::FocusRing))
        } else {
            Border::new().width(0.0).fill(Color::TRANSPARENT)
        };

        let main_size = if self.overflow_mode {
            width_anim.get().value().clamp(dot_size.min(base_size), base_size)
        } else {
            base_size
        };
        let (rendered_w, rendered_h) = if self.vertical {
            (VERTICAL_ITEM_WIDTH, main_size)
        } else {
            (main_size, if self.compact { 20.0 } else { 24.0 })
        };
        let rendered_opacity = opacity_anim.get().value().clamp(0.15, 1.0);

        let focus_target = FocusTarget::Space(space_id);
        let (focus_border, key_pointed) = {
            let model = core.read_slices(crate::ui::core_view::SliceMask::VIM);
            (
                apply_explorer_border(focus_border, &model, &focus_target, &theme),
                is_explorer_cursor(&model, &focus_target),
            )
        };

        KitTooltip::new(self.space.name.clone())
            .beside(self.vertical)
            .enabled(!reorder_active)
            .pointed(key_pointed)
            .child(
                rect()
                    .a11y_id(a11y_id)
                    .a11y_focusable(true)
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt(format!("Switch to {} space", self.space.name))
                    .width(Size::px(rendered_w))
                    .height(Size::px(rendered_h))
                    .corner_radius(CornerRadius::new_all(if self.floating { 999.0 } else { 6.0 }))
                    .background(bg)
                    .border(focus_border)
                    .opacity(rendered_opacity)
                    .center()
                    .cursor(CursorIcon::Pointer)
                    .on_sized({
                        let drag_ctx = drag_ctx.clone();
                        move |e: Event<SizedEventData>| {
                            if let Some(state) = sidebar_state {
                                let rect = crate::ui::chrome::menus::AnchorRect::from_area(e.area);
                                state.set_space_anchor(space_id, rect);
                            }
                            if let Some(ref dnd) = drag_ctx {
                                dnd.register_space_icon(space_id, crate::ui::dnd::RectBounds::from_area(e.area));
                            }
                        }
                    })
                    .on_pointer_over(on_pointer_over)
                    .on_pointer_out(move |_| {
                        hovered.set_if_modified(false);
                    })
                    .on_pointer_down(on_pointer_down)
                    .on_global_pointer_move(on_global_pointer_move)
                    .on_global_pointer_up(on_global_pointer_up)
                    .on_press(on_press)
                    .on_mouse_down(on_mouse_down)
                    .child(icon_el),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vertical(count: usize, active_index: usize) -> SwitcherLayout {
        switcher_layout(SwitcherMetrics {
            count,
            active_index,
            full: VERTICAL_ITEM_HEIGHT,
            gap: VERTICAL_GAP,
            min_dot: VERTICAL_MIN_DOT,
            max_dot: VERTICAL_MAX_DOT,
            budget: VERTICAL_BUDGET,
            force_overflow: false,
        })
    }

    fn main_size(layout: &SwitcherLayout) -> f32 {
        let shown = layout.window.1 - layout.window.0;
        let dots = shown.saturating_sub(1) as f32;
        let full = if layout.overflow {
            layout.full + dots * layout.dot
        } else {
            shown as f32 * layout.full
        };
        full + shown.saturating_sub(1) as f32 * layout.gap
    }

    #[test]
    fn few_spaces_show_full_buttons() {
        let layout = vertical(3, 1);
        assert!(!layout.overflow);
        assert_eq!(layout.window, (0, 3));
    }

    #[test]
    fn many_spaces_stay_inside_the_budget_and_keep_the_active_space() {
        for count in [7, 12, 30, 200] {
            for active in [0, count / 2, count - 1] {
                let layout = vertical(count, active);
                assert!(layout.overflow, "{count} spaces");
                assert!(
                    main_size(&layout) <= VERTICAL_BUDGET + 0.5,
                    "{count} spaces: {layout:?}"
                );
                assert!(layout.dot >= VERTICAL_MIN_DOT);
                assert!(
                    layout.window.0 <= active && active < layout.window.1,
                    "{count}/{active}: {layout:?}"
                );
                assert!(layout.window.1 <= count);
            }
        }
    }

    #[test]
    fn foot_row_keeps_the_active_space_in_a_tight_budget() {
        let layout = switcher_layout(SwitcherMetrics {
            count: 50,
            active_index: 49,
            full: 18.0,
            gap: 0.0,
            min_dot: 6.0,
            max_dot: 10.0,
            budget: 80.0,
            force_overflow: true,
        });
        assert!(main_size(&layout) <= 80.0);
        assert_eq!(layout.window.1, 50);
    }
}
