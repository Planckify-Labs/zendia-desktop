/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Vertical sidebar frame and all phase 2 sidebar surfaces: essentials grid, space header, pinned tabs, collapsible
//! folders, pinned separator with "Clear", vertical tabs with inline renamer & drag reorder, sidebar notification
//! card, space switcher, and interactive width resize handle.

pub mod essentials;
pub mod favicon;
pub mod folder;
pub mod media_controls;
pub mod notification;
pub mod pinned_separator;
pub mod rename;
pub mod row_places;
pub mod sharing_card;
pub mod spaces;
pub mod split_group;
pub mod state;
pub mod tab_row;

pub use state::{
    FolderDrag, FolderDrop, PageDrop, SidebarDragState, SidebarViewState, try_use_sidebar_state,
    use_provide_sidebar_state,
};

use crate::ui::chrome::layout::{
    ChromePalette, FLOATING_SIDEBAR_COLLAPSED_WIDTH, FLOATING_SIDEBAR_EXPANDED_RADIUS, FLOATING_SIDEBAR_ISLAND_GAP,
    FLOATING_SPLIT_GAP, FLOATING_SPLIT_INNER_RADIUS, RESIZE_HANDLE_WIDTH, SIDEBAR_EXPAND_DURATION,
    SIDEBAR_PADDING_COLLAPSED, SIDEBAR_PADDING_EXPANDED, SIDEBAR_TOP_ROW_HEIGHT, TAB_ROW_GAP, TAB_ROW_HEIGHT,
    ToolbarSlots, compute_raw_resized_sidebar_width, compute_resized_sidebar_width_for_layout,
    show_window_controls_in_sidebar_top,
};
use crate::ui::chrome::menus::{open_sidebar_context_menu, try_use_menu_state};
use crate::ui::chrome::sidebar::essentials::EssentialsGrid;
use crate::ui::chrome::sidebar::folder::{
    FolderGroup, SidebarViewport, build_folder_tree, folder_node_height, folder_tree_row_offsets, virtual_spacer_height,
};
use crate::ui::chrome::sidebar::media_controls::SidebarMediaControls;
use crate::ui::chrome::sidebar::notification::SidebarNotificationCard;
use crate::ui::chrome::sidebar::pinned_separator::PinnedSeparator;
use crate::ui::chrome::sidebar::row_places::RowPlaces;
use crate::ui::chrome::sidebar::spaces::{SpaceHeader, SpaceSwitcher};
use crate::ui::chrome::sidebar::split_group::SplitGroupRow;
use crate::ui::chrome::sidebar::tab_row::{DragGhostOverlay, NewTabRow, VerticalTabRow};
use crate::ui::chrome::toolbar::{
    COMPACT_WINDOW_CONTROLS_WIDTH, OverflowMenuRow, ToolbarItemView, WindowControls, floating_bar_glass,
    partition_sidebar_top_row,
};
use crate::ui::core_view::use_core;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::surface_glass;
use crate::ui::kit::{Icon, IconSize, KitTooltip, use_interactive_feedback, use_smooth_scroll};
use crate::ui::liquid_glass::{Corners, SOFT_EDGE, SoftClip, soft_edge, use_provide_glass_presence};
use crate::ui::spaces::{
    SpaceAddSwipeOverlay, SpaceCreationForm, SpaceLibrarySwipeOverlay, SpaceSwipeMode, handle_sidebar_wheel,
    try_use_space_editing_state,
};
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, ThemeRole, motion, use_theme};
use freya::animation::*;
use freya::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use zendia_browser_core::commands::Command;
use zendia_browser_core::contributions::ToolbarItem;
use zendia_browser_core::focus::FocusTarget;
use zendia_browser_core::model::{
    InputMode, SIDEBAR_COLLAPSED_WIDTH, SIDEBAR_DEFAULT_WIDTH, SidebarSide, TabId, TabMoveTarget,
};
use zendia_browser_core::shell_layout::{
    effective_sidebar_width_for_window, min_sidebar_width_for_layout, should_drag_trigger_compact,
};

/// Space above and below the tab list inside its scroll view.
const TAB_LIST_PADDING_Y: f32 = 4.0;

const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(350);

/// Estimates the rendered width of one toolbar item inside the sidebar bottom bar for overflow partitioning.
fn estimate_bottom_item_width(item: &ToolbarItem, tight: bool) -> f32 {
    match item.id.as_str() {
        "zendia.chat" => {
            if tight {
                55.0
            } else {
                68.0
            }
        }
        "zendia.agents" => {
            if tight {
                26.0
            } else {
                30.0
            }
        }
        _ => {
            if tight {
                20.0
            } else {
                26.0
            }
        }
    }
}

/// Partitions sidebar bottom-bar middle items into `(visible_middle, overflow_items, switcher_budget_w)`.
///
/// Matches Zen + Zendia (`ZendiaChatButton.sys.mjs:109`, `ZendiaAgentsButton.sys.mjs:124`, `ZenSpaceManager.mjs:3678`):
/// `Agents` and `Chat` stay inline rather than spilling into an overflow button when spaces grow, while the middle
/// space switcher receives the remaining horizontal budget and collapses inactive spaces into compact dots.
fn partition_sidebar_bottom_row(
    bottom_items: &[ToolbarItem],
    show_space_switcher: bool,
    displayed_width: f32,
    tight: bool,
) -> (
    Option<ToolbarItem>,
    Vec<ToolbarItem>,
    Option<ToolbarItem>,
    Vec<ToolbarItem>,
    f32,
) {
    let gap = if tight { 2.0 } else { 4.0 };
    let available_w = (displayed_width - SIDEBAR_PADDING_EXPANDED * 2.0 - 2.0).max(80.0);

    let first_item = bottom_items.first().cloned();
    let last_item = (bottom_items.len() >= 2)
        .then(|| bottom_items.last().cloned())
        .flatten();
    let middle_items: Vec<ToolbarItem> = if bottom_items.len() > 2 {
        bottom_items[1..bottom_items.len() - 1].to_vec()
    } else {
        Vec::new()
    };

    // Reserve at least one active space slot so the space switcher never disappears, without letting many spaces push
    // Agents or Chat into overflow.
    let min_switcher_w = if show_space_switcher {
        if tight { 19.0 + gap } else { 24.0 + gap }
    } else {
        0.0
    };

    let mut fixed_w = 0.0;
    if let Some(ref f) = first_item {
        fixed_w += estimate_bottom_item_width(f, tight) + gap;
    }
    if let Some(ref l) = last_item {
        fixed_w += estimate_bottom_item_width(l, tight) + gap;
    }

    let mut visible_middle: Vec<ToolbarItem> = Vec::new();
    let mut overflow_items: Vec<ToolbarItem> = Vec::new();
    let overflow_btn_w = if tight { 22.0 } else { 24.0 } + gap;

    for (i, item) in middle_items.iter().enumerate() {
        let w = estimate_bottom_item_width(item, tight) + gap;
        let has_more_after = i + 1 < middle_items.len();
        let remaining_w: f32 = middle_items[i + 1..]
            .iter()
            .map(|m| estimate_bottom_item_width(m, tight) + gap)
            .sum();
        let used_with_min_switcher = fixed_w + min_switcher_w;
        let fits_all_rest = used_with_min_switcher + w + remaining_w <= available_w;
        let fits_with_overflow = used_with_min_switcher + w + overflow_btn_w <= available_w;
        if fits_all_rest
            || (fits_with_overflow && overflow_items.is_empty())
            || (!has_more_after && overflow_items.is_empty() && used_with_min_switcher + w <= available_w)
        {
            fixed_w += w;
            visible_middle.push(item.clone());
        } else {
            overflow_items.push(item.clone());
        }
    }

    let overflow_used = if overflow_items.is_empty() { 0.0 } else { overflow_btn_w };
    let switcher_budget_w = if show_space_switcher {
        (available_w - fixed_w - overflow_used - gap).max(18.0)
    } else {
        0.0
    };

    (first_item, visible_middle, last_item, overflow_items, switcher_budget_w)
}

/// Joins one or more vertical segments into a cohesive floating Liquid Glass split-pill cluster: outer ends are full
/// capsules (`width / 2`), inner facing corners soften to [`FLOATING_SPLIT_INNER_RADIUS`] (`6 px`), separated by a
/// crisp [`FLOATING_SPLIT_GAP`] (`3 px`) air gap. Vertical twin of [`crate::ui::chrome::toolbar::FloatingTopBar`]'s
/// horizontal split-pill clusters.
fn render_vertical_split_pill_cluster(segments: Vec<Element>) -> Element {
    let count = segments.len();
    let wrapped = segments.into_iter().enumerate().map(|(idx, body)| {
        let corners = if count <= 1 {
            Corners::Capsule
        } else if idx == 0 {
            Corners::split_top(FLOATING_SPLIT_INNER_RADIUS)
        } else if idx + 1 == count {
            Corners::split_bottom(FLOATING_SPLIT_INNER_RADIUS)
        } else {
            Corners::split_vertical_middle(FLOATING_SPLIT_INNER_RADIUS)
        };
        floating_bar_glass(corners)
            .width(Size::px(FLOATING_SIDEBAR_COLLAPSED_WIDTH))
            .child(body)
            .into_element()
    });
    rect()
        .width(Size::px(FLOATING_SIDEBAR_COLLAPSED_WIDTH))
        .cross_align(Alignment::center())
        .spacing(FLOATING_SPLIT_GAP)
        .children(wrapped)
        .into_element()
}

/// Floating Liquid Glass compact sidebar revealed on edge hover or pin in compact mode and browser fullscreen autohide.
///
/// Mirrors [`crate::ui::chrome::toolbar::FloatingTopBar`]: propagates Liquid Glass materialization via
/// [`use_provide_glass_presence`] instead of ancestor opacity, disables pointer hits while dematerialized, and renders
/// collapsed rails as floating Liquid Glass capsule & vertical split-pill islands.
#[derive(Clone, PartialEq)]
pub struct FloatingSidebar {
    pub slots: ToolbarSlots,
    pub location: State<String>,
    pub location_a11y_id: AccessibilityId,
    pub interactive_window_controls: bool,
    pub is_resizing: State<bool>,
    /// Liquid Glass materialization progress in `0.0..=1.0`, propagated via [`use_provide_glass_presence`].
    pub presence: f32,
}

impl Component for FloatingSidebar {
    fn render(&self) -> impl IntoElement {
        let _ = crate::ui::theme::ink::use_raw_theme_surface();
        let presence = self.presence.clamp(0.0, 1.0);
        use_provide_glass_presence(presence);
        let interactive = if presence > 0.1 {
            Interactive::Yes
        } else {
            Interactive::No
        };
        rect()
            .height(Size::fill())
            .interactive(interactive)
            .child(SidebarFrame {
                slots: self.slots.clone(),
                location: self.location,
                location_a11y_id: self.location_a11y_id,
                interactive_window_controls: self.interactive_window_controls,
                is_resizing: self.is_resizing,
                floating_compact: true,
            })
    }
}

/// Vertical sidebar frame hosting top controls (single toolbar), essentials, space header, pinned/folder/normal tabs,
/// sidebar notification card, space switcher, and bottom actions.
#[derive(Clone, PartialEq)]
pub struct SidebarFrame {
    pub slots: ToolbarSlots,
    pub location: State<String>,
    pub location_a11y_id: AccessibilityId,
    pub interactive_window_controls: bool,
    pub is_resizing: State<bool>,
    /// Rendered as floating Liquid Glass islands/card over the page in compact mode (`FloatingSidebar`).
    pub floating_compact: bool,
}

impl Component for SidebarFrame {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let raw_or_adapted_theme = use_theme();
        let glass_tokens = crate::ui::liquid_glass::use_glass_tokens();
        let glass_appearance = crate::ui::liquid_glass::use_glass_appearance();
        // In floating compact mode `SidebarFrame` builds a few controls (overflow buttons, space-swipe preview)
        // before entering `floating_bar_glass(...)`, so solve its own theme against that glass's steady ink to match
        // every child component mounted inside `floating_bar_glass`.
        let theme = if self.floating_compact && crate::ui::liquid_glass::ink::ink_enabled() {
            let tokens = if glass_appearance.increase_contrast {
                glass_tokens.contrasted()
            } else {
                glass_tokens
            };
            let ink = floating_bar_glass(Corners::Capsule).steady_ink(&tokens, &glass_appearance);
            crate::ui::theme::ink::adapted_for(&raw_or_adapted_theme, &ink)
        } else {
            raw_or_adapted_theme
        };
        let palette = ChromePalette::for_theme(&theme);
        let menu_state = try_use_menu_state();
        let sidebar_state = try_use_sidebar_state();
        use_drop(move || {
            if let Some(state) = sidebar_state {
                let mut hov = state.sidebar_hovered;
                hov.set_if_modified(false);
                let mut bounds = state.sidebar_bounds;
                bounds.set_if_modified(None);
            }
        });
        let space_editing = try_use_space_editing_state();
        let drag_ctx = crate::ui::dnd::try_use_drag_context();
        let create_form_open = space_editing.is_some_and(|s| *s.create_form_open.read());
        let swipe = space_editing.map(|s| s.swipe.read().clone()).unwrap_or_default();
        let tab_scroll = use_scroll_controller(ScrollConfig::default);
        let mut tab_glide = use_smooth_scroll(tab_scroll);
        let row_places = use_provide_context(RowPlaces::default);
        let mut tab_viewport_h = use_state(|| 420.0f32);
        // Height of the rows themselves, so the empty space below them can be sized to what's left.
        let mut tab_rows_h = use_state(|| 0.0f32);
        let mut last_scrolled_tab = use_state(|| None::<TabId>);
        let mut last_scrolled_focus = use_state(|| None::<FocusTarget>);
        let mut last_space_idx = use_state(|| 0usize);
        let mut space_slide_dir = use_state(|| 0.0_f32);
        let mut bottom_overflow_open = use_state(|| false);
        let mut top_overflow_open = use_state(|| false);
        let mut last_reported_vp = use_state(|| (0usize, 0usize, 0usize));
        // Where the `»` menu and its button are, as `(x, y, width, height)`.
        let mut top_overflow_area = use_state(|| (0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32));
        let mut top_overflow_button_area = use_state(|| (0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32));
        // Tracks tabs already present in this sidebar so restored tabs and virtualized rows scrolling
        // back into view do not replay the 120 ms new-tab entrance animation.
        let seen_tabs = use_hook(|| {
            std::rc::Rc::new(std::cell::RefCell::new(
                None::<(Option<zendia_browser_core::model::SpaceId>, HashSet<TabId>)>,
            ))
        });
        let top_overflow_fb = use_interactive_feedback(true);
        let top_overflow_fb_liquid = use_liquid_press(true);
        let overflow_btn_feedback = use_interactive_feedback(true);
        let overflow_btn_feedback_liquid = use_liquid_press(true);

        let (
            layout,
            settings,
            active_space,
            spaces,
            essentials,
            pinned_tabs,
            folder_tree,
            normal_tabs,
            active_tab_id,
            notifications,
            show_essentials_promo,
            split_groups,
            explorer_cursor,
            pinned_collapsed_for_space,
            explorer_targets_list,
            is_private_window,
        ) = {
            use crate::ui::core_view::SliceMask;
            let model = core.read_slices(
                SliceMask::TABS
                    | SliceMask::SPACES
                    | SliceMask::LAYOUT
                    | SliceMask::SETTINGS
                    | SliceMask::VIM
                    | SliceMask::OVERLAYS,
            );
            let active_space_id = model.active_space;
            let active_space = model.active_space().cloned();
            let essentials = model.essential_tabs().into_iter().cloned().collect::<Vec<_>>();
            let pinned_tabs: Vec<_> = active_space_id
                .map(|id| model.pinned_tabs_in_space(id).into_iter().cloned().collect())
                .unwrap_or_default();
            let folder_tree = active_space_id
                .map(|id| build_folder_tree(&model, id))
                .unwrap_or_default();
            let normal_tabs: Vec<_> = active_space_id
                .map(|id| model.normal_tabs_in_space(id).into_iter().cloned().collect())
                .unwrap_or_default();
            let ex_cursor = (model.vim_mode_enabled && model.input_mode == InputMode::Explorer)
                .then(|| model.focus.cursor.clone())
                .flatten();
            let pinned_col = active_space_id.is_some_and(|sid| model.collapsed_pinned_spaces.contains(&sid));
            let ex_targets = if model.vim_mode_enabled {
                zendia_browser_core::focus::explorer_targets(&model)
            } else {
                Vec::new()
            };
            (
                model.layout.clone(),
                model.settings.clone(),
                active_space,
                model.spaces.clone(),
                essentials,
                pinned_tabs,
                folder_tree,
                normal_tabs,
                model.active_tab,
                model.sidebar_notifications.clone(),
                model.show_essentials_promo,
                model.split_groups.clone(),
                ex_cursor,
                pinned_col,
                ex_targets,
                model.is_private_window(),
            )
        };

        let root_window_w = Platform::get().current_window().root_size.read().width;
        let expanded = layout.sidebar_expanded;
        let expanded_width = effective_sidebar_width_for_window(
            &zendia_browser_core::model::LayoutSettings {
                sidebar_expanded: true,
                ..layout.clone()
            },
            root_window_w,
        );
        let resizing = *self.is_resizing.read();

        let expand_anim = use_animation_with_dependencies(&expanded, move |conf, is_expanded| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *is_expanded { (0.0, 1.0) } else { (1.0, 0.0) };
            AnimNum::new(from, to)
                .duration(SIDEBAR_EXPAND_DURATION)
                .ease(Ease::Out)
                .function(motion::ease_out_fn())
        });

        let anim_factor = expand_anim.get().value().clamp(0.0, 1.0);
        let collapsed_base_width = if self.floating_compact {
            FLOATING_SIDEBAR_COLLAPSED_WIDTH
        } else {
            SIDEBAR_COLLAPSED_WIDTH
        };
        // SB-05: opening Space Creation while collapsed temporarily expands the sidebar so the form is never squished.
        let displayed_width = if create_form_open {
            expanded_width
        } else if resizing {
            effective_sidebar_width_for_window(&layout, root_window_w)
        } else {
            collapsed_base_width + (expanded_width - collapsed_base_width) * anim_factor
        };

        let is_collapsed_visual = !expanded && anim_factor < 0.35 && !create_form_open;
        let floating_collapsed = self.floating_compact && is_collapsed_visual;
        // With a top toolbar the sidebar has a top row only while it holds the Compact Mode button.
        let show_top_row =
            (!layout.has_top_toolbar() || !self.slots.sidebar_top_start.is_empty()) && !is_collapsed_visual;
        let show_url_bar = !self.slots.sidebar_url_bar.is_empty() && !is_collapsed_visual;
        let url_bar_fade = use_animation_with_dependencies(&create_form_open, move |conf, creating| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *creating { (1.0, 0.0) } else { (0.0, 1.0) };
            AnimNum::new(from, to)
                .duration(motion::SPACE_SWITCH_SLIDE)
                .ease(Ease::Out)
                .function(motion::ease_out_fn())
        });
        let url_bar_opacity = url_bar_fade.get().value().clamp(0.0, 1.0);
        let show_sidebar_window_controls = show_window_controls_in_sidebar_top(&layout);
        let active_space_id = active_space.as_ref().map(|s| s.id);
        if let Some(ref dnd) = drag_ctx {
            dnd.update_tab_list_meta(
                active_space_id.unwrap_or(zendia_browser_core::model::SpaceId(1)),
                normal_tabs.len(),
            );
        }

        let location = self.location;
        let location_a11y_id = self.location_a11y_id;

        let (top_vis_start, top_vis_end, top_overflow_items) = if show_top_row {
            partition_sidebar_top_row(
                &self.slots.sidebar_top_start,
                &self.slots.sidebar_top_end,
                show_sidebar_window_controls,
                displayed_width,
            )
        } else {
            (Vec::new(), Vec::new(), Vec::new())
        };
        if top_overflow_items.is_empty() && *top_overflow_open.peek() {
            top_overflow_open.set(false);
        }

        let sidebar_top_row = show_top_row.then(|| {
            let start_buttons = top_vis_start.iter().map(|item| {
                ToolbarItemView::new(item.clone(), location, location_a11y_id)
                    .dense(true)
                    .key(item.id.as_str().to_string())
                    .into_element()
            });
            let end_buttons = top_vis_end.iter().map(|item| {
                ToolbarItemView::new(item.clone(), location, location_a11y_id)
                    .dense(true)
                    .key(item.id.as_str().to_string())
                    .into_element()
            });
            let top_overflow_btn = (!top_overflow_items.is_empty()).then(|| {
                let open_now = *top_overflow_open.read();
                let bg = top_overflow_fb.background(
                    if open_now {
                        palette.surface_pill
                    } else {
                        Color::TRANSPARENT
                    },
                    palette.surface_pill,
                    palette.surface_pill_hover,
                );
                KitTooltip::new("More toolbar controls").enabled(!open_now).child(
                    top_overflow_fb_liquid.attach(
                        rect()
                            // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                            .child(top_overflow_fb_liquid.lift(Corners::Fixed(6.0)))
                            .a11y_role(AccessibilityRole::Button)
                            .a11y_alt("More toolbar controls")
                            .width(Size::px(26.0))
                            .height(Size::px(26.0))
                            .corner_radius(CornerRadius::new_all(6.0))
                            .background(bg)
                            .center()
                            .cursor(CursorIcon::Pointer)
                            .on_sized(move |e: Event<SizedEventData>| {
                                let area = (e.area.min_x(), e.area.min_y(), e.area.width(), e.area.height());
                                top_overflow_button_area.set_if_modified(area);
                            })
                            .on_pointer_over(top_overflow_fb.on_pointer_over())
                            .on_pointer_out(top_overflow_fb.on_pointer_out())
                            // Keep the sidebar from closing the menu on the way down, so this press can toggle it.
                            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                            .on_press(move |e: Event<PressEventData>| {
                                e.stop_propagation();
                                let next = !*top_overflow_open.peek();
                                top_overflow_open.set(next);
                            })
                            .child(label().text("»").font_size(18.0).color(palette.text_muted)),
                        Some(top_overflow_fb),
                    ),
                )
            });

            let row = rect()
                .width(Size::fill())
                .height(Size::px(SIDEBAR_TOP_ROW_HEIGHT))
                .padding(Gaps::new(2.0, 1.0, 0.0, 1.0))
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .main_align(Alignment::SpaceBetween)
                .cross_align(Alignment::center())
                .child(
                    rect()
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(2.0)
                        .children(start_buttons),
                )
                .child(
                    rect()
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(2.0)
                        .children(end_buttons)
                        .maybe_child(
                            top_overflow_btn.map(|button| rect().padding(Gaps::new(0.0, 5.0, 0.0, 0.0)).child(button)),
                        )
                        .maybe_child(show_sidebar_window_controls.then_some(WindowControls {
                            interactive: self.interactive_window_controls,
                            compact: true,
                        })),
                );
            if self.interactive_window_controls {
                row.window_drag()
            } else {
                row
            }
        });

        // Kept mounted while it closes, so its glass dematerializes (it pops in when it opens).
        let top_overflow_shown = *top_overflow_open.read() && !top_overflow_items.is_empty();
        let top_overflow_mounted = crate::ui::kit::liquid::use_glass_linger(top_overflow_shown);
        let top_overflow_popover = top_overflow_mounted.then(|| {
            rect()
                .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
                .position(
                    Position::new_absolute()
                        .top(SIDEBAR_TOP_ROW_HEIGHT - 4.0)
                        .right(COMPACT_WINDOW_CONTROLS_WIDTH + 7.0),
                )
                .child(crate::ui::theme::ink::RawThemeScope::new(
                    surface_glass(12.0).shown(top_overflow_shown).child(
                        rect()
                            .width(Size::px(202.0))
                            .padding(Gaps::new(8.0, 0.0, 8.0, 0.0))
                            .corner_radius(CornerRadius::new_all(2.0))
                            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                            .on_sized(move |e: Event<SizedEventData>| {
                                let area = (e.area.min_x(), e.area.min_y(), e.area.width(), e.area.height());
                                top_overflow_area.set_if_modified(area);
                            })
                            // A press anywhere else closes the menu; the `»` button toggles it itself.
                            .on_global_pointer_down(move |e: Event<PointerEventData>| {
                                let at = (e.global_location().x as f32, e.global_location().y as f32);
                                let inside = |(x, y, width, height): (f32, f32, f32, f32)| {
                                    (x..=x + width).contains(&at.0) && (y..=y + height).contains(&at.1)
                                };
                                if !inside(*top_overflow_area.peek()) && !inside(*top_overflow_button_area.peek()) {
                                    top_overflow_open.set_if_modified(false);
                                }
                            })
                            .children(top_overflow_items.into_iter().map(|item| {
                                OverflowMenuRow {
                                    item,
                                    menu_open: top_overflow_open,
                                }
                                .into_element()
                            })),
                    ),
                ))
        });

        let url_bar_row = (show_url_bar && url_bar_opacity > 0.02).then(|| {
            use zendia_browser_core::contributions::{ContributionSource, ToolbarItemKind};
            let url_bars: Vec<_> = self
                .slots
                .sidebar_url_bar
                .iter()
                .filter(|item| item.kind == ToolbarItemKind::UrlBar)
                .cloned()
                .collect();
            let pinned_exts: Vec<_> = self
                .slots
                .sidebar_url_bar
                .iter()
                .filter(|item| matches!(item.source, ContributionSource::Extension { .. }))
                .cloned()
                .collect();
            // Matches Zen's `#zen-overflow-extensions-list` (`zen-overflowing-addons.css`):
            // `display: grid; gap: 8px; padding: 8px 2px 0 2px; grid-template-columns: repeat(auto-fit, minmax(32px, 1fr))`
            // with single unified `height: 26px`, `border-radius: 6px`, `14px` icon pill buttons.
            let pinned_ext_strip = (!pinned_exts.is_empty()).then(|| {
                let avail_w = (displayed_width - 20.0).max(40.0);
                let max_cols = ((avail_w + 8.0) / 40.0).floor().clamp(1.0, 5.0) as usize;
                let rows: Vec<Element> = pinned_exts
                    .chunks(max_cols)
                    .enumerate()
                    .map(|(row_idx, chunk)| {
                        rect()
                            .key(format!("pinned-ext-row-{row_idx}"))
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .spacing(8.0)
                            .children(chunk.iter().map(|item| {
                                SidebarPinnedExtensionTile {
                                    item: item.clone(),
                                    key: DiffKey::from(&format!("sb-ext-{}", item.id.as_str())),
                                }
                                .into_element()
                            }))
                            .into_element()
                    })
                    .collect();
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(8.0, 2.0, 0.0, 2.0))
                    .spacing(8.0)
                    .children(rows)
            });
            rect()
                .width(Size::fill())
                .padding(Gaps::new(2.0, 2.0, 4.0, 2.0))
                .opacity(url_bar_opacity)
                .interactive(if create_form_open {
                    Interactive::No
                } else {
                    Interactive::Yes
                })
                .children(url_bars.into_iter().map(|item| {
                    ToolbarItemView::new(item.clone(), location, location_a11y_id)
                        .compact_urlbar(true)
                        .key(item.id.as_str().to_string())
                        .into_element()
                }))
                .maybe_child(pinned_ext_strip)
        });

        let has_essentials = !essentials.is_empty();
        let essentials_section = EssentialsGrid {
            tabs: essentials,
            active_tab: active_tab_id,
            collapsed: is_collapsed_visual,
            floating: floating_collapsed,
            show_promo: show_essentials_promo,
            sidebar_width: displayed_width,
        };

        // SPC-03: 250ms horizontal spring slide on the tab strip whenever active_space_id changes.
        let current_space_idx = active_space_id
            .and_then(|id| spaces.iter().position(|s| s.id == id))
            .unwrap_or(0);
        if *last_space_idx.peek() != current_space_idx {
            let dir = if current_space_idx > *last_space_idx.peek() {
                1.0
            } else {
                -1.0
            };
            last_space_idx.set(current_space_idx);
            space_slide_dir.set(dir);
        }
        let slide_from_x = *space_slide_dir.read() * 26.0;
        let space_switch_anim = use_animation_with_dependencies(&active_space_id, move |conf, _| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            AnimNum::new(slide_from_x, 0.0)
                .duration(motion::SPACE_SWITCH_SLIDE)
                .ease(Ease::Out)
                .function(motion::ease_out_fn())
        });
        let space_switch_offset_x = space_switch_anim.get().value();

        let space_header = SpaceHeader {
            space: active_space,
            collapsed: is_collapsed_visual,
            floating: floating_collapsed,
            has_pinned_tabs: !pinned_tabs.is_empty() || !folder_tree.is_empty(),
        };

        // XSB-02 & VIM-EX-05: Compute row Y-spans inside the vertical ScrollView so switching tabs, moving the
        // Explorer focus cursor, and viewport virtualization all share exact row coordinates.
        let (_, scroll_y_i32): (i32, i32) = tab_scroll.into();
        let scroll_top = (-scroll_y_i32 as f32).max(0.0);
        let viewport_h = (*tab_viewport_h.read()).max(120.0);
        let list_viewport = SidebarViewport::quantized(scroll_top, viewport_h);

        let newly_opened_tabs: Option<Arc<HashSet<TabId>>> = {
            let mut current_ids = HashSet::with_capacity(pinned_tabs.len() + normal_tabs.len());
            for tab in &pinned_tabs {
                current_ids.insert(tab.id);
            }
            for node in &folder_tree {
                node.collect_tab_ids(&mut current_ids);
            }
            for tab in &normal_tabs {
                current_ids.insert(tab.id);
            }
            let mut seen_guard = seen_tabs.borrow_mut();
            let newly = match seen_guard.as_ref() {
                Some((prev_space, prev_ids)) if *prev_space == active_space_id => {
                    let diff: HashSet<TabId> = current_ids.difference(prev_ids).copied().collect();
                    // Only animate genuine single/small tab opens, not bulk session restores or imports.
                    if !diff.is_empty() && diff.len() <= 4 {
                        Some(Arc::new(diff))
                    } else {
                        None
                    }
                }
                _ => None,
            };
            *seen_guard = Some((active_space_id, current_ids));
            newly
        };

        let (
            pinned_dragged_tab,
            pinned_renaming_tab,
            pinned_dragging_folder,
            pinned_renaming_folder,
            pinned_flyout_folder,
            pinned_searching_folder,
        ) = match sidebar_state {
            Some(state) => {
                let drag_tab = state
                    .drag_state
                    .read()
                    .as_ref()
                    .filter(|d| !d.is_preview)
                    .map(|d| d.tab_id);
                let rename_tab = *state.renaming_tab.read();
                let drag_folder = state.dragging_folder.read().as_ref().map(|d| d.folder_id);
                let rename_folder = *state.renaming_folder.read();
                let flyout_folder = match *state.flyout.read() {
                    Some(state::SidebarFlyout::Folder(id)) => Some(id),
                    _ => None,
                };
                let search_folder = *state.folder_search.read();
                (
                    drag_tab,
                    rename_tab,
                    drag_folder,
                    rename_folder,
                    flyout_folder,
                    search_folder,
                )
            }
            None => (None, None, None, None, None, None),
        };

        let show_new_tab_row = settings.show_new_tab_on_tab_list;
        let new_tab_on_top = settings.new_tab_button_top;
        let row_step = TAB_ROW_HEIGHT + TAB_ROW_GAP;
        // In floating collapsed mode `SpaceHeader` scrolls inside the concentric capsule viewport so both top and
        // bottom caps clip cleanly along the capsule curve.
        let mut cursor_y = if floating_collapsed { 38.0f32 } else { 2.0f32 };
        let mut active_tab_y: Option<f32> = None;
        let mut explorer_focus_y: Option<f32> = None;
        let mut scroll_target_ys: Vec<(FocusTarget, f32)> = Vec::new();
        let pinned_section_start_y = cursor_y;
        let mut folder_section_start_y = cursor_y;

        if !pinned_collapsed_for_space {
            for tab in &pinned_tabs {
                let target = FocusTarget::PinnedTab(tab.id);
                scroll_target_ys.push((target.clone(), cursor_y));
                if active_tab_id == Some(tab.id) {
                    active_tab_y = Some(cursor_y);
                }
                if explorer_cursor.as_ref() == Some(&target) {
                    explorer_focus_y = Some(cursor_y);
                }
                cursor_y += row_step;
            }
            folder_section_start_y = cursor_y;
            let mut folder_rows_y = Vec::new();
            folder_tree_row_offsets(
                &folder_tree,
                active_tab_id,
                is_collapsed_visual,
                floating_collapsed,
                &mut cursor_y,
                &mut folder_rows_y,
            );
            for (target, y) in folder_rows_y {
                if let FocusTarget::Tab(tab_id) = target
                    && active_tab_id == Some(tab_id)
                {
                    active_tab_y = Some(y);
                }
                if explorer_cursor.as_ref() == Some(&target) {
                    explorer_focus_y = Some(y);
                }
                scroll_target_ys.push((target, y));
            }
        }
        let has_normal_tabs = !normal_tabs.is_empty();
        if has_normal_tabs {
            cursor_y += if is_collapsed_visual { 14.0 } else { 22.0 } + TAB_ROW_GAP;
        }
        if show_new_tab_row && new_tab_on_top {
            cursor_y += row_step;
        }

        let pinned_count = pinned_tabs.len();
        let normal_count = normal_tabs.len();
        let active_tab_favicon = active_tab_id.and_then(|aid| {
            pinned_tabs
                .iter()
                .chain(normal_tabs.iter())
                .find(|t| t.id == aid)
                .and_then(|t| t.favicon.clone())
        });
        let pinned_rows: Vec<Element> = if pinned_collapsed_for_space {
            Vec::new()
        } else {
            let mut rows = Vec::new();
            let mut y = pinned_section_start_y;
            let mut skipped_count = 0usize;
            let mut skipped_sum = 0.0f32;
            let mut skip_run = 0usize;
            let flush = |rows: &mut Vec<Element>, count: &mut usize, sum: &mut f32, run: &mut usize| {
                if *count > 0 {
                    rows.push(
                        rect()
                            .key(("virt-pinned", *run))
                            .width(Size::fill())
                            .height(Size::px(virtual_spacer_height(*sum, *count)))
                            .interactive(Interactive::No)
                            .into_element(),
                    );
                    *count = 0;
                    *sum = 0.0;
                    *run += 1;
                }
            };
            for (idx, tab) in pinned_tabs.into_iter().enumerate() {
                let must_mount = pinned_dragged_tab == Some(tab.id) || pinned_renaming_tab == Some(tab.id);
                if must_mount || list_viewport.intersects(y, TAB_ROW_HEIGHT) {
                    flush(&mut rows, &mut skipped_count, &mut skipped_sum, &mut skip_run);
                    let animate_enter = newly_opened_tabs.as_ref().is_some_and(|set| set.contains(&tab.id));
                    rows.push(
                        VerticalTabRow::new(
                            tab.clone(),
                            active_tab_id == Some(tab.id),
                            is_collapsed_visual,
                            0.0,
                            TabMoveTarget::Pinned {
                                space_id: active_space_id,
                                index: idx,
                            },
                        )
                        .floating(floating_collapsed)
                        .animate_enter(animate_enter)
                        .into_element(),
                    );
                } else {
                    skipped_count += 1;
                    skipped_sum += TAB_ROW_HEIGHT;
                }
                y += row_step;
            }
            flush(&mut rows, &mut skipped_count, &mut skipped_sum, &mut skip_run);
            rows
        };

        let folder_rows: Vec<Element> = if pinned_collapsed_for_space {
            Vec::new()
        } else {
            let mut rows = Vec::new();
            let mut y = folder_section_start_y;
            let mut skipped_count = 0usize;
            let mut skipped_sum = 0.0f32;
            let mut skip_run = 0usize;
            let flush = |rows: &mut Vec<Element>, count: &mut usize, sum: &mut f32, run: &mut usize| {
                if *count > 0 {
                    rows.push(
                        rect()
                            .key(("virt-folder", *run))
                            .width(Size::fill())
                            .height(Size::px(virtual_spacer_height(*sum, *count)))
                            .interactive(Interactive::No)
                            .into_element(),
                    );
                    *count = 0;
                    *sum = 0.0;
                    *run += 1;
                }
            };
            for node in folder_tree {
                let fh = folder_node_height(&node, active_tab_id, is_collapsed_visual, floating_collapsed, 0);
                let must_mount = pinned_dragging_folder.is_some_and(|id| node.contains_folder(id))
                    || pinned_renaming_folder.is_some_and(|id| node.contains_folder(id))
                    || pinned_flyout_folder.is_some_and(|id| node.contains_folder(id))
                    || pinned_searching_folder.is_some_and(|id| node.contains_folder(id))
                    || pinned_dragged_tab.is_some_and(|id| node.contains_tab(id))
                    || pinned_renaming_tab.is_some_and(|id| node.contains_tab(id));
                if must_mount || list_viewport.intersects(y, fh) {
                    flush(&mut rows, &mut skipped_count, &mut skipped_sum, &mut skip_run);
                    let child_vp = (!node.folder.collapsed).then_some(list_viewport);
                    rows.push(
                        FolderGroup::new(node, active_tab_id, is_collapsed_visual)
                            .floating(floating_collapsed)
                            .viewport(if child_vp.is_some() { y } else { 0.0 }, child_vp)
                            .newly_opened_tabs(newly_opened_tabs.clone())
                            .into_element(),
                    );
                } else {
                    skipped_count += 1;
                    skipped_sum += fh;
                }
                y += fh + TAB_ROW_GAP;
            }
            flush(&mut rows, &mut skipped_count, &mut skipped_sum, &mut skip_run);
            rows
        };

        let separator = PinnedSeparator {
            space_id: active_space_id,
            has_normal_tabs,
            collapsed: is_collapsed_visual,
        };

        let new_tab_row_top = (show_new_tab_row && new_tab_on_top).then_some(NewTabRow {
            collapsed: is_collapsed_visual,
            floating: floating_collapsed,
        });
        let new_tab_row_bottom = (show_new_tab_row && !new_tab_on_top).then_some(NewTabRow {
            collapsed: is_collapsed_visual,
            floating: floating_collapsed,
        });

        // A split group draws as one row where its first tab sits; its other tabs are left out of the list.
        let mut drawn_groups = Vec::new();
        let mut normal_rows = Vec::new();
        let mut normal_skipped_count = 0usize;
        let mut normal_skipped_sum = 0.0f32;
        let mut normal_skip_run = 0usize;
        let flush_normal = |rows: &mut Vec<Element>, count: &mut usize, sum: &mut f32, run: &mut usize| {
            if *count > 0 {
                rows.push(
                    rect()
                        .key(("virt-normal", *run))
                        .width(Size::fill())
                        .height(Size::px(virtual_spacer_height(*sum, *count)))
                        .interactive(Interactive::No)
                        .into_element(),
                );
                *count = 0;
                *sum = 0.0;
                *run += 1;
            }
        };
        for (idx, tab) in normal_tabs.iter().enumerate() {
            if let Some(group) = split_groups.iter().find(|group| group.tab_ids.contains(&tab.id)) {
                if drawn_groups.contains(&group.id) {
                    continue;
                }
                drawn_groups.push(group.id);
                let g_target = FocusTarget::SplitGroup(group.id);
                scroll_target_ys.push((g_target.clone(), cursor_y));
                if active_tab_id.is_some_and(|aid| group.tab_ids.contains(&aid)) {
                    active_tab_y = Some(cursor_y);
                }
                if explorer_cursor.as_ref() == Some(&g_target) {
                    explorer_focus_y = Some(cursor_y);
                }
                cursor_y += row_step;
                flush_normal(
                    &mut normal_rows,
                    &mut normal_skipped_count,
                    &mut normal_skipped_sum,
                    &mut normal_skip_run,
                );
                let tabs = group
                    .tab_ids
                    .iter()
                    .filter_map(|id| normal_tabs.iter().find(|tab| tab.id == *id).cloned())
                    .collect();
                normal_rows.push(
                    SplitGroupRow {
                        group: group.clone(),
                        tabs,
                        active_tab: active_tab_id,
                        collapsed: is_collapsed_visual,
                        floating: floating_collapsed,
                    }
                    .into_element(),
                );
                continue;
            }
            let n_target = FocusTarget::Tab(tab.id);
            let row_y = cursor_y;
            scroll_target_ys.push((n_target.clone(), row_y));
            if active_tab_id == Some(tab.id) {
                active_tab_y = Some(row_y);
            }
            if explorer_cursor.as_ref() == Some(&n_target) {
                explorer_focus_y = Some(row_y);
            }
            cursor_y += row_step;
            let must_mount = pinned_dragged_tab == Some(tab.id) || pinned_renaming_tab == Some(tab.id);
            if must_mount || list_viewport.intersects(row_y, TAB_ROW_HEIGHT) {
                flush_normal(
                    &mut normal_rows,
                    &mut normal_skipped_count,
                    &mut normal_skipped_sum,
                    &mut normal_skip_run,
                );
                let animate_enter = newly_opened_tabs.as_ref().is_some_and(|set| set.contains(&tab.id));
                normal_rows.push(
                    VerticalTabRow::new(
                        tab.clone(),
                        active_tab_id == Some(tab.id),
                        is_collapsed_visual,
                        0.0,
                        TabMoveTarget::Normal {
                            space_id: active_space_id,
                            index: idx,
                        },
                    )
                    .floating(floating_collapsed)
                    .animate_enter(animate_enter)
                    .into_element(),
                );
            } else {
                normal_skipped_count += 1;
                normal_skipped_sum += TAB_ROW_HEIGHT;
            }
        }
        flush_normal(
            &mut normal_rows,
            &mut normal_skipped_count,
            &mut normal_skipped_sum,
            &mut normal_skip_run,
        );
        if show_new_tab_row && !new_tab_on_top {
            cursor_y += row_step;
        }
        let total_tab_content_h = cursor_y + 6.0;
        // Scrolls once this render is laid out, so a row that just moved or appeared is where it will stay. The sum of
        // row heights above stands in for a row that reports no place.
        let edge = if is_collapsed_visual { 0.0 } else { SOFT_EDGE };
        let reveal = |target: FocusTarget, expected_top: f32| {
            let target_is_first = scroll_target_ys.first().is_some_and(|(first, _)| *first == target);
            let places = row_places.clone();
            let mut glide = tab_glide;
            spawn(async move {
                timer(Duration::from_millis(16)).await;
                let (top, height) = places.row(&target).unwrap_or((expected_top, TAB_ROW_HEIGHT));
                // The first row also brings back what sits above it.
                // The row stops clear of the faded edges, whichever way the list moves. The first row also brings
                // back what sits above it.
                let bottom = top + height + edge;
                let top = if target_is_first { 0.0 } else { (top - edge).max(0.0) };
                let content_h = places.content_height().unwrap_or(total_tab_content_h);
                glide.reveal(top, bottom - top, viewport_h, content_h);
            });
        };
        if *last_scrolled_focus.peek() != explorer_cursor {
            last_scrolled_focus.set(explorer_cursor.clone());
            if let Some(target) = explorer_cursor.clone()
                && let Some(row_top) = explorer_focus_y
            {
                reveal(target, row_top);
            }
        }
        if *last_scrolled_tab.peek() != active_tab_id {
            last_scrolled_tab.set(active_tab_id);
            if explorer_focus_y.is_none()
                && let Some(item_y) = active_tab_y
                && let Some((target, _)) = scroll_target_ys.iter().find(|(_, y)| *y == item_y)
            {
                reveal(target.clone(), item_y);
            }
        }

        let notification_stack = (!is_collapsed_visual && !notifications.is_empty()).then(|| {
            rect()
                .width(Size::fill())
                .padding(Gaps::new(4.0, 2.0, 4.0, 2.0))
                .spacing(6.0)
                .children(
                    notifications
                        .into_iter()
                        .map(|notif| SidebarNotificationCard::new(notif).into_element()),
                )
        });

        let bottom_items = self.slots.sidebar_bottom.clone();
        let show_space_switcher = !is_private_window && spaces.len() > 1;
        let tight_bottom = !layout.has_top_toolbar() && displayed_width < 230.0;

        // SWP-01: Build adjacent incoming space preview strip when swiping between spaces.
        let swipe_incoming_space = (swipe.mode == SpaceSwipeMode::SwitchSpace)
            .then_some(swipe.target_space_id)
            .flatten()
            .and_then(|tid| {
                let model =
                    core.read_slices(crate::ui::core_view::SliceMask::TABS | crate::ui::core_view::SliceMask::SPACES);
                let sp = model.space(tid)?.clone();
                let p_tabs: Vec<_> = model.pinned_tabs_in_space(tid).into_iter().cloned().collect();
                let n_tabs: Vec<_> = model.normal_tabs_in_space(tid).into_iter().cloned().collect();
                Some((sp, p_tabs, n_tabs))
            });
        let side_factor = if layout.sidebar_side == SidebarSide::Right {
            -1.0
        } else {
            1.0
        };
        let track_width = (displayed_width - SIDEBAR_PADDING_EXPANDED * 2.0).max(100.0);
        let swipe_strip_offset = match swipe.mode {
            SpaceSwipeMode::SwitchSpace => swipe.offset_x,
            SpaceSwipeMode::AddSpace => -swipe.add_progress * displayed_width * 0.25 * side_factor,
            SpaceSwipeMode::OpenLibrary => swipe.add_progress * displayed_width * 0.25 * side_factor,
            SpaceSwipeMode::Idle => 0.0,
        };

        let wheel_core = core.clone();
        let on_sidebar_wheel = move |e: Event<WheelEventData>| {
            if sidebar_state.is_some_and(|s| s.handle_alt_space_scroll(&e, &wheel_core)) {
                e.stop_propagation();
                e.prevent_default();
                return;
            }
            if !is_private_window && let Some(editing) = space_editing {
                handle_sidebar_wheel(&e, &wheel_core, editing, displayed_width);
            }
        };
        let scroll_alt_core = core.clone();
        let on_tab_list_wheel = move |e: Event<WheelEventData>| {
            if sidebar_state.is_some_and(|s| s.handle_alt_space_scroll(&e, &scroll_alt_core)) {
                e.stop_propagation();
                e.prevent_default();
                return;
            }
            tab_glide.wheel(&e);
        };

        // XSB-07: Partition bottom bar items into visible + overflow (`»`) while keeping Agents & Chat whole at 186px.
        let mut overflow_items: Vec<ToolbarItem> = Vec::new();
        let bottom_bar: Element = if floating_collapsed {
            let has_bottom_items = !self.slots.sidebar_bottom.is_empty();
            let mut segments: Vec<Element> = Vec::new();
            if show_space_switcher {
                let pad = if has_bottom_items {
                    Gaps::new(8.0, 0.0, 6.0, 0.0)
                } else {
                    Gaps::new(8.0, 0.0, 8.0, 0.0)
                };
                segments.push(
                    rect()
                        .width(Size::px(FLOATING_SIDEBAR_COLLAPSED_WIDTH))
                        .padding(pad)
                        .cross_align(Alignment::center())
                        .child(SpaceSwitcher {
                            spaces,
                            active_space: active_space_id,
                            compact: false,
                            vertical: true,
                            floating: true,
                            max_width: None,
                        })
                        .into_element(),
                );
            }
            if has_bottom_items {
                let pad = if show_space_switcher {
                    Gaps::new(6.0, 0.0, 8.0, 0.0)
                } else {
                    Gaps::new(8.0, 0.0, 8.0, 0.0)
                };
                segments.push(
                    rect()
                        .width(Size::px(FLOATING_SIDEBAR_COLLAPSED_WIDTH))
                        .padding(pad)
                        .spacing(4.0)
                        .cross_align(Alignment::center())
                        .children(self.slots.sidebar_bottom.iter().map(|item| {
                            ToolbarItemView::new(item.clone(), location, location_a11y_id)
                                .dense(true)
                                .floating_bar(true)
                                .beside_tooltip(true)
                                .key(format!("floating-sb:{}", item.id.as_str()))
                                .into_element()
                        }))
                        .into_element(),
                );
            }
            if segments.is_empty() {
                rect().into_element()
            } else {
                render_vertical_split_pill_cluster(segments)
            }
        } else if is_collapsed_visual {
            rect()
                .width(Size::fill())
                .padding(Gaps::new(4.0, 0.0, 2.0, 0.0))
                .spacing(4.0)
                .cross_align(Alignment::center())
                .maybe_child(show_space_switcher.then_some(SpaceSwitcher {
                    spaces,
                    active_space: active_space_id,
                    compact: false,
                    vertical: true,
                    floating: false,
                    max_width: None,
                }))
                .children(self.slots.sidebar_bottom.iter().map(|item| {
                    ToolbarItemView::new(item.clone(), location, location_a11y_id)
                        .dense(true)
                        .beside_tooltip(true)
                        .key(item.id.as_str().to_string())
                        .into_element()
                }))
                .into_element()
        } else {
            let gap = if tight_bottom { 2.0 } else { 4.0 };
            let (first_item, visible_middle, last_item, next_overflow, switcher_budget_w) =
                partition_sidebar_bottom_row(&bottom_items, show_space_switcher, displayed_width, tight_bottom);
            overflow_items = next_overflow;

            let has_overflow = !overflow_items.is_empty();
            if !has_overflow && *bottom_overflow_open.peek() {
                bottom_overflow_open.set(false);
            }
            let explorer_cursor_in_overflow = matches!(
                explorer_cursor.as_ref(),
                Some(FocusTarget::SidebarFooter(id)) if overflow_items.iter().any(|item| &item.id == id)
            );

            let mut trailing_visible = visible_middle;
            if let Some(l) = last_item {
                trailing_visible.push(l);
            }

            let overflow_button = has_overflow.then(|| {
                let open_now = *bottom_overflow_open.read() || explorer_cursor_in_overflow;
                let rest_bg = if open_now {
                    palette.surface_pill
                } else {
                    Color::TRANSPARENT
                };
                let hover_bg = if open_now {
                    palette.surface_pill
                } else {
                    palette.tab_hover_bg
                };
                let bg = overflow_btn_feedback.background(rest_bg, hover_bg, palette.surface_pill_hover);
                let btn = overflow_btn_feedback_liquid.attach(
                    rect()
                        // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                        .child(overflow_btn_feedback_liquid.lift(Corners::Fixed(6.0)))
                        .a11y_role(AccessibilityRole::Button)
                        .a11y_alt("More sidebar tools")
                        .width(Size::px(if tight_bottom { 22.0 } else { 24.0 }))
                        .height(Size::px(if tight_bottom { 22.0 } else { 24.0 }))
                        .corner_radius(CornerRadius::new_all(6.0))
                        .background(bg)
                        .center()
                        .cursor(CursorIcon::Pointer)
                        .on_pointer_over(overflow_btn_feedback.on_pointer_over())
                        .on_pointer_out(overflow_btn_feedback.on_pointer_out())
                        .on_press(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            let next = !*bottom_overflow_open.peek();
                            bottom_overflow_open.set(next);
                        })
                        .child(Icon::new("more").size(IconSize::Regular).role(ThemeRole::TextMuted)),
                    Some(overflow_btn_feedback),
                );
                KitTooltip::new("More sidebar tools").enabled(!open_now).child(btn)
            });

            let leading_el = first_item.map(|item| {
                ToolbarItemView::new(item.clone(), location, location_a11y_id)
                    .dense(true)
                    .tight(tight_bottom)
                    .key(item.id.as_str().to_string())
            });
            let switcher_el = show_space_switcher.then_some(SpaceSwitcher {
                spaces,
                active_space: active_space_id,
                compact: tight_bottom,
                vertical: false,
                floating: false,
                max_width: Some(switcher_budget_w),
            });
            // Match Zen's `flex-direction: row-reverse` on `#zen-sidebar-foot-buttons` when the sidebar is on the
            // right: `[+] [Chat] [Agents]` — `[SpaceSwitcher]` — `[Library]` (`vertical-tabs.css:488`).
            let row = rect()
                .width(Size::fill())
                .height(Size::px(36.0))
                .padding(Gaps::new(2.0, 1.0, 0.0, 1.0))
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .main_align(Alignment::SpaceBetween)
                .cross_align(Alignment::center())
                .spacing(gap);

            if layout.sidebar_side == SidebarSide::Right {
                let trailing_group = rect()
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(gap)
                    .children(trailing_visible.into_iter().rev().map(|item| {
                        ToolbarItemView::new(item.clone(), location, location_a11y_id)
                            .dense(true)
                            .tight(tight_bottom)
                            .key(item.id.as_str().to_string())
                            .into_element()
                    }))
                    .child(crate::ui::background_tabs::BackgroundTabsAmbientChip { compact: tight_bottom })
                    .maybe_child(overflow_button);
                row.child(trailing_group)
                    .maybe_child(switcher_el)
                    .maybe_child(leading_el)
                    .into_element()
            } else {
                let trailing_group = rect()
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(gap)
                    .maybe_child(overflow_button)
                    .child(crate::ui::background_tabs::BackgroundTabsAmbientChip { compact: tight_bottom })
                    .children(trailing_visible.into_iter().map(|item| {
                        ToolbarItemView::new(item.clone(), location, location_a11y_id)
                            .dense(true)
                            .tight(tight_bottom)
                            .key(item.id.as_str().to_string())
                            .into_element()
                    }));
                row.maybe_child(leading_el)
                    .maybe_child(switcher_el)
                    .child(trailing_group)
                    .into_element()
            }
        };

        let explorer_cursor_in_overflow = matches!(
            explorer_cursor.as_ref(),
            Some(FocusTarget::SidebarFooter(id)) if overflow_items.iter().any(|item| &item.id == id)
        );
        let overflow_shown =
            (*bottom_overflow_open.read() || explorer_cursor_in_overflow) && !overflow_items.is_empty();
        let overflow_mounted = crate::ui::kit::liquid::use_glass_linger(overflow_shown);
        let overflow_popover = overflow_mounted.then(|| {
            rect()
                .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
                .position(Position::new_absolute().bottom(42.0).right(6.0))
                .child(crate::ui::theme::ink::RawThemeScope::new(
                    surface_glass(12.0).shown(overflow_shown).child(
                        rect()
                            .padding(Gaps::new(6.0, 8.0, 6.0, 8.0))
                            .corner_radius(CornerRadius::new_all(10.0))
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(6.0)
                            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                            .children(overflow_items.into_iter().map(|item| {
                                ToolbarItemView::new(item.clone(), location, location_a11y_id)
                                    .dense(true)
                                    .key(format!("overflow:{}", item.id.as_str()))
                                    .into_element()
                            })),
                    ),
                ))
        });

        let active_drag = sidebar_state.and_then(|s| s.drag_state.read().clone());

        let pad = if is_collapsed_visual {
            SIDEBAR_PADDING_COLLAPSED
        } else {
            SIDEBAR_PADDING_EXPANDED
        };
        // In docked collapsed mode the 8px resize handle sits on the inner (page-card) side of the rail while
        // the window edge sits flush on the outer side. Shift horizontal padding by half the handle width so the
        // collapsed rail's icons and folder cards sit dead-center between the window edge and the page card.
        let (pad_left, pad_right) = if is_collapsed_visual && !layout.compact_hides_sidebar() {
            let half = RESIZE_HANDLE_WIDTH * 0.5;
            match layout.sidebar_side {
                SidebarSide::Left => (pad + half, (pad - half).max(0.0)),
                SidebarSide::Right => ((pad - half).max(0.0), pad + half),
            }
        } else {
            (pad, pad)
        };
        let top_pad = if layout.has_top_toolbar() && !layout.compact_hides_toolbar() && !show_top_row {
            0.0
        } else {
            4.0
        };

        // XSB-03 & XCM-04: Right-clicking empty sidebar space opens the sidebar/toolbar context menu.
        let ctx_core = core.clone();
        let on_sidebar_mouse_down = move |e: Event<MouseEventData>| {
            if *bottom_overflow_open.peek() {
                bottom_overflow_open.set(false);
            }
            if *top_overflow_open.peek() {
                top_overflow_open.set(false);
            }
            if e.button == Some(MouseButton::Right) {
                if sidebar_state.is_some_and(|s| s.abort_active_drag() || s.suppress_context_menu_after_drag_abort()) {
                    e.stop_propagation();
                    if let Some(ms) = &menu_state {
                        ms.suppress_context_menu_briefly();
                    }
                    return;
                }
                if let Some(ms) = &menu_state {
                    e.stop_propagation();
                    let model = ctx_core.model().peek().clone();
                    let position = (e.global_location.x as f32, e.global_location.y as f32);
                    open_sidebar_context_menu(ms, &model, position);
                }
            }
        };

        // EXP-06 & EXP-15: Report measured visible row capacity and visible target slice to BrowserCore (O(N) lookup).
        if !explorer_targets_list.is_empty() {
            let visible_rows = ((viewport_h / row_step).floor() as usize).max(1);
            let target_y_map: HashMap<&FocusTarget, f32> = scroll_target_ys.iter().map(|(t, y)| (t, *y)).collect();
            let mut first_vis = None;
            let mut last_vis = None;
            for (idx, target) in explorer_targets_list.iter().enumerate() {
                let is_vis = match target {
                    FocusTarget::EssentialsButton | FocusTarget::Essential(_) => true,
                    _ => target_y_map
                        .get(target)
                        .is_some_and(|y| *y + TAB_ROW_HEIGHT > scroll_top + 2.0 && *y < scroll_top + viewport_h - 2.0),
                };
                if is_vis {
                    if first_vis.is_none() {
                        first_vis = Some(idx);
                    }
                    last_vis = Some(idx + 1);
                }
            }
            let first_visible = first_vis.unwrap_or(0);
            let end_visible = last_vis.unwrap_or(explorer_targets_list.len());
            let next_vp = (visible_rows, first_visible, end_visible);
            if *last_reported_vp.peek() != next_vp {
                last_reported_vp.set(next_vp);
                let vp_core = core.clone();
                spawn(async move {
                    vp_core.invoke_or_log(Command::Vim(
                        zendia_browser_core::vim_keys::VimCommand::ReportExplorerViewport {
                            visible_rows,
                            first_visible,
                            end_visible,
                        },
                    ));
                });
            }
        }
        // True Skia `clip_shader` alpha-mask feathering at the top and bottom of the expanded scrollable tab list:
        // dissolves scrolled rows/borders directly to transparent so the live Liquid Glass behind the list shows
        // through seamlessly with zero color mismatch or backdrop-layer black flash. Collapsed rails keep their clean
        // concentric capsule clip without edge fade.
        let soft_unless_collapsed = |hidden: f32| if is_collapsed_visual { 0.0 } else { soft_edge(hidden) };
        let top_scroll_fade = soft_unless_collapsed(scroll_top);
        let measured_rows_h = *tab_rows_h.read();
        let measured_vp_h = *tab_viewport_h.read();
        let scroll_content_h = measured_rows_h + TAB_LIST_PADDING_Y * 2.0;
        let bottom_scroll_fade = soft_unless_collapsed(scroll_content_h - (scroll_top + measured_vp_h));

        let scroll_to_tab_pill = (!is_collapsed_visual && total_tab_content_h > viewport_h + 4.0)
            .then(|| {
                let item_y = active_tab_y?;
                let dir_up = item_y + TAB_ROW_HEIGHT < scroll_top + 4.0;
                let dir_down = item_y > scroll_top + viewport_h - 4.0;
                if !dir_up && !dir_down {
                    return None;
                }
                let pill_pos = if dir_up {
                    Position::new_absolute().top(6.0).left(0.0).right(0.0)
                } else {
                    Position::new_absolute().bottom(6.0).left(0.0).right(0.0)
                };
                let target_scroll_y = item_y;
                Some(
                    rect()
                        .position(pill_pos)
                        .layer(Layer::Relative(25))
                        .width(Size::percent(100.0))
                        .main_align(Alignment::center())
                        .cross_align(Alignment::center())
                        .child(
                            surface_glass(999.0).child(
                                rect()
                                    .a11y_role(AccessibilityRole::Button)
                                    .a11y_alt("Scroll to active tab")
                                    .padding(Gaps::new(5.0, 9.0, 5.0, 8.0))
                                    .spacing(5.0)
                                    .direction(Direction::Horizontal)
                                    .cross_align(Alignment::center())
                                    .corner_radius(CornerRadius::new_all(999.0))
                                    .cursor(CursorIcon::Pointer)
                                    .on_press(move |e: Event<PressEventData>| {
                                        e.stop_propagation();
                                        tab_glide.reveal(
                                            target_scroll_y,
                                            TAB_ROW_HEIGHT,
                                            viewport_h,
                                            total_tab_content_h,
                                        );
                                    })
                                    .child(
                                        Icon::new(active_tab_favicon.clone().unwrap_or_else(|| "globe".to_string()))
                                            .size(IconSize::Regular)
                                            .role(ThemeRole::Text),
                                    )
                                    .child(
                                        Icon::new(if dir_up { "chevron-up" } else { "chevron-down" })
                                            .size(IconSize::Regular)
                                            .role(ThemeRole::Text),
                                    ),
                            ),
                        ),
                )
            })
            .flatten();

        let is_tab_dragging = active_drag.as_ref().is_some_and(|d| !d.is_preview);
        let suppress_insert_bars = sidebar_state.is_some_and(|s| s.group_merge_target.read().is_some())
            || active_drag.as_ref().is_some_and(|d| d.page_drop.is_some());
        let pinned_tail_drop = is_tab_dragging.then(|| {
            let tail_target = TabMoveTarget::Pinned {
                space_id: active_space_id,
                index: pinned_count,
            };
            let is_targeted =
                !suppress_insert_bars && active_drag.as_ref().is_some_and(|d| d.target == Some(tail_target));
            rect()
                .width(Size::fill())
                .height(Size::px(8.0))
                .on_pointer_over(move |_| {
                    if let Some(state) = sidebar_state {
                        state.set_drag_target(tail_target);
                    }
                })
                .maybe_child(
                    is_targeted.then_some(crate::ui::chrome::sidebar::tab_row::DropIndicatorBar { indent: 0.0 }),
                )
        });
        let normal_tail_drop = is_tab_dragging.then(|| {
            let tail_target = TabMoveTarget::Normal {
                space_id: active_space_id,
                index: normal_count,
            };
            let is_targeted =
                !suppress_insert_bars && active_drag.as_ref().is_some_and(|d| d.target == Some(tail_target));
            rect()
                .width(Size::fill())
                .height(Size::px(12.0))
                .on_pointer_over(move |_| {
                    if let Some(state) = sidebar_state {
                        state.set_drag_target(tail_target);
                    }
                })
                .maybe_child(
                    is_targeted.then_some(crate::ui::chrome::sidebar::tab_row::DropIndicatorBar { indent: 0.0 }),
                )
        });

        // Dragging a tab out of a folder (folders sit above the separator): the separator line means "the top of the
        // tabs below it", and the sidebar's empty space below the list means "the end of the list", so a release
        // there takes the tab out of its folder instead of keeping the last target the pointer passed (the folder).
        let normal_head_target = TabMoveTarget::Normal {
            space_id: active_space_id,
            index: 0,
        };
        let head_targeted = !suppress_insert_bars
            && active_drag
                .as_ref()
                .is_some_and(|d| d.target == Some(normal_head_target));
        let separator = rect()
            .width(Size::fill())
            .on_pointer_over(move |_| {
                if is_tab_dragging && let Some(state) = sidebar_state {
                    state.set_drag_target(normal_head_target);
                }
            })
            .child(separator)
            .maybe_child(
                (is_tab_dragging && head_targeted)
                    .then_some(crate::ui::chrome::sidebar::tab_row::DropIndicatorBar { indent: 0.0 }),
            );
        let end_target = TabMoveTarget::Normal {
            space_id: active_space_id,
            index: normal_count,
        };
        let empty_below = (self.interactive_window_controls || is_tab_dragging).then(|| {
            // What the rows leave of the sidebar, at least 48px. Not `Size::flex`: inside the scroll view a flex
            // child took the whole viewport's height on top of the rows, so the list scrolled every tab out of view
            // (and showed a scrollbar) with only a few tabs open.
            let rows_h = *tab_rows_h.read();
            let left = *tab_viewport_h.read() - rows_h - TAB_LIST_PADDING_Y * 2.0 - TAB_ROW_GAP;
            let filler = rect()
                .width(Size::fill())
                .height(Size::px(left.max(48.0)))
                .on_pointer_over(move |_| {
                    if is_tab_dragging && let Some(state) = sidebar_state {
                        state.set_drag_target(end_target);
                    }
                });
            // WIN-04: Empty sidebar space below tabs is window-draggable.
            if self.interactive_window_controls {
                filler.window_drag()
            } else {
                filler
            }
        });

        let incoming_space_pane = swipe_incoming_space.map(|(sp, p_tabs, n_tabs)| {
            let incoming_x = if swipe.offset_x < 0.0 {
                track_width + swipe_strip_offset
            } else {
                -track_width + swipe_strip_offset
            };
            let inc_header = SpaceHeader {
                space: Some(sp.clone()),
                collapsed: false,
                floating: false,
                has_pinned_tabs: !p_tabs.is_empty(),
            };
            let inc_tabs = p_tabs.into_iter().chain(n_tabs).take(8).map(|t| {
                rect()
                    .key(format!("inc-tab-{}", t.id.0))
                    .width(Size::fill())
                    .height(Size::px(TAB_ROW_HEIGHT))
                    .padding(Gaps::new(0.0, 8.0, 0.0, 8.0))
                    .spacing(8.0)
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .child(
                        Icon::new(t.favicon.clone().unwrap_or_else(|| "globe".to_string()))
                            .size(IconSize::Regular)
                            .role(ThemeRole::TextMuted),
                    )
                    .child(
                        rect().width(Size::flex(1.0)).overflow(Overflow::Clip).child(
                            label()
                                .width(Size::fill())
                                .text(t.display_title())
                                .font_size(12.5)
                                .color(palette.text_muted)
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis),
                        ),
                    )
                    .into_element()
            });
            rect()
                .position(Position::new_absolute().left(incoming_x).top(0.0))
                .width(Size::px(track_width))
                .height(Size::percent(100.0))
                .interactive(Interactive::No)
                .child(inc_header)
                .child(rect().width(Size::fill()).spacing(2.0).children(inc_tabs))
        });

        let sidebar_body: Element = if let Some(editing) = space_editing.filter(|_| create_form_open) {
            SpaceCreationForm { state: editing }.into_element()
        } else {
            let (sticky_space_header, scrolled_space_header) = if floating_collapsed {
                (None, Some(space_header))
            } else {
                (Some(space_header), None)
            };
            let tab_strip_viewport = rect()
                .width(Size::fill())
                .height(Size::flex(1.0))
                .content(Content::Flex)
                .overflow(if floating_collapsed {
                    Overflow::None
                } else {
                    Overflow::Clip
                })
                .on_wheel(move |e: Event<WheelEventData>| {
                    // SWP-05: Space swipe wheel listener attached ONLY to the expanded tab-list region.
                    if !is_collapsed_visual {
                        on_sidebar_wheel(e);
                    }
                })
                .child(
                    rect()
                        .width(Size::fill())
                        .height(Size::fill())
                        .content(Content::Flex)
                        .offset_x(swipe_strip_offset + space_switch_offset_x)
                        .maybe_child(sticky_space_header)
                        .child(
                            rect()
                                .width(Size::fill())
                                .height(Size::flex(1.0))
                                .on_sized({
                                    let drag_ctx = drag_ctx.clone();
                                    let list_space_id =
                                        active_space_id.unwrap_or(zendia_browser_core::model::SpaceId(1));
                                    let list_normal_count = normal_tabs.len();
                                    move |e: Event<SizedEventData>| {
                                        let h = e.area.height();
                                        if h > 20.0 && (*tab_viewport_h.peek() - h).abs() > 1.0 {
                                            tab_viewport_h.set(h);
                                        }
                                        if let Some(ref dnd) = drag_ctx {
                                            dnd.register_tab_list(
                                                crate::ui::dnd::RectBounds::from_area(e.area),
                                                list_space_id,
                                                list_normal_count,
                                            );
                                        }
                                    }
                                })
                                .child(
                                    SoftClip::new()
                                        .width(Size::fill())
                                        .height(Size::fill())
                                        .top_fade(top_scroll_fade)
                                        .bottom_fade(bottom_scroll_fade)
                                        .child(
                                            ScrollView::new_controlled(tab_scroll)
                                                .width(Size::fill())
                                                .height(Size::fill())
                                                // No scrollbar on the sidebar's glass (the user, 2026-12-06): the list
                                                // still scrolls by wheel, keys and the scroll-to-active pill.
                                                .show_scrollbar(false)
                                                .child(
                                                    rect()
                                                        .width(Size::fill())
                                                        // Ahead of the ScrollView: Alt+Scroll snaps between spaces without
                                                        // scrolling the list, and wheel notches glide.
                                                        .on_wheel(on_tab_list_wheel)
                                                        .on_sized({
                                                            let places = row_places.clone();
                                                            move |e: Event<SizedEventData>| places.set_content(e.area)
                                                        })
                                                        // The empty space below the tabs (`empty_below`) fills the rest of
                                                        // the sidebar, so it is all one drop target and window-draggable.
                                                        // No `min_height` here: on this auto-height box Freya added it to
                                                        // the content instead of using it as a floor, so a few tabs scrolled
                                                        // a whole sidebar's height.
                                                        .padding(if floating_collapsed {
                                                            Gaps::new(2.0, 0.0, 6.0, 0.0)
                                                        } else {
                                                            Gaps::new(TAB_LIST_PADDING_Y, 0.0, TAB_LIST_PADDING_Y, 0.0)
                                                        })
                                                        .spacing(TAB_ROW_GAP)
                                                        .child(
                                                            rect()
                                                                .width(Size::fill())
                                                                .spacing(TAB_ROW_GAP)
                                                                .cross_align(if is_collapsed_visual {
                                                                    Alignment::center()
                                                                } else {
                                                                    Alignment::Start
                                                                })
                                                                .on_sized(move |e: Event<SizedEventData>| {
                                                                    let h = e.area.height();
                                                                    if (*tab_rows_h.peek() - h).abs() > 0.5 {
                                                                        tab_rows_h.set(h);
                                                                    }
                                                                })
                                                                .maybe_child(scrolled_space_header)
                                                                .children(pinned_rows)
                                                                .maybe_child(pinned_tail_drop)
                                                                .children(folder_rows)
                                                                .child(separator)
                                                                .maybe_child(new_tab_row_top)
                                                                .children(normal_rows)
                                                                .maybe_child(normal_tail_drop)
                                                                .maybe_child(new_tab_row_bottom),
                                                        )
                                                        .maybe_child(empty_below),
                                                ),
                                        ),
                                )
                                .maybe_child(scroll_to_tab_pill),
                        ),
                )
                .maybe_child(incoming_space_pane)
                .maybe_child(
                    (swipe.mode == SpaceSwipeMode::AddSpace).then_some(SpaceAddSwipeOverlay {
                        progress: swipe.add_progress,
                        sidebar_side: layout.sidebar_side,
                    }),
                )
                .maybe_child(
                    (swipe.mode == SpaceSwipeMode::OpenLibrary).then_some(SpaceLibrarySwipeOverlay {
                        progress: swipe.add_progress,
                        sidebar_side: layout.sidebar_side,
                    }),
                );

            if floating_collapsed {
                let has_top_essentials = !is_private_window && has_essentials;
                let top_essentials_island = has_top_essentials.then(|| {
                    floating_bar_glass(Corners::split_top(FLOATING_SPLIT_INNER_RADIUS))
                        .size(FLOATING_SIDEBAR_COLLAPSED_WIDTH, FLOATING_SIDEBAR_COLLAPSED_WIDTH)
                        .child(
                            rect()
                                .width(Size::fill())
                                .height(Size::fill())
                                .center()
                                .child(essentials_section),
                        )
                });
                let outer_cap = FLOATING_SIDEBAR_COLLAPSED_WIDTH * 0.5;
                let inner_cap = outer_cap - 4.0;
                let (tabs_corners, tabs_clip_radius) = if has_top_essentials {
                    let inner_flat = (FLOATING_SPLIT_INNER_RADIUS - 4.0).max(2.0);
                    (
                        Corners::split_bottom(FLOATING_SPLIT_INNER_RADIUS),
                        CornerRadius::new(inner_flat, inner_flat, inner_cap, inner_cap),
                    )
                } else {
                    (Corners::Capsule, CornerRadius::new_all(inner_cap))
                };
                let middle_tabs_island = rect()
                    .width(Size::px(FLOATING_SIDEBAR_COLLAPSED_WIDTH))
                    .height(Size::flex(1.0))
                    .child(
                        floating_bar_glass(tabs_corners)
                            .width(Size::fill())
                            .height(Size::fill())
                            .child(
                                // Inset by 4 px on every side and clip to the exact concentric corner radii so
                                // scrolled rows and folder cards follow the container's contour smoothly.
                                rect()
                                    .width(Size::fill())
                                    .height(Size::fill())
                                    .padding(Gaps::new_all(4.0))
                                    .child(
                                        rect()
                                            .width(Size::fill())
                                            .height(Size::fill())
                                            .corner_radius(tabs_clip_radius)
                                            .content(Content::Flex)
                                            .overflow(Overflow::Clip)
                                            .child(tab_strip_viewport),
                                    ),
                            ),
                    );
                rect()
                    .width(Size::px(FLOATING_SIDEBAR_COLLAPSED_WIDTH))
                    .height(Size::flex(1.0))
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(FLOATING_SPLIT_GAP)
                    .maybe_child(top_essentials_island)
                    .child(middle_tabs_island)
                    .into_element()
            } else {
                // SWP-01: Keep EssentialsGrid anchored outside the horizontal space-swipe track.
                rect()
                    .width(Size::fill())
                    .height(Size::flex(1.0))
                    .content(Content::Flex)
                    .overflow(Overflow::Clip)
                    .maybe_child((!is_private_window).then_some(essentials_section))
                    .child(tab_strip_viewport)
                    .into_element()
            }
        };

        let outer = rect()
            .width(Size::px(displayed_width))
            .height(Size::fill())
            .content(Content::Flex)
            .on_sized(move |e: Event<SizedEventData>| {
                if let Some(state) = sidebar_state {
                    let mut bounds = state.sidebar_bounds;
                    bounds.set_if_modified(Some((e.area.min_x(), e.area.min_y(), e.area.width(), e.area.height())));
                }
            })
            .on_pointer_over(move |_| {
                if let Some(state) = sidebar_state {
                    let mut hov = state.sidebar_hovered;
                    hov.set_if_modified(true);
                    state.clear_page_drop();
                }
            })
            .on_pointer_move(move |_| {
                if let Some(state) = sidebar_state {
                    state.clear_page_drop();
                }
            })
            .on_pointer_out(move |_| {
                if let Some(state) = sidebar_state {
                    let mut hov = state.sidebar_hovered;
                    hov.set_if_modified(false);
                }
            })
            .on_global_key_down(move |e: Event<KeyboardEventData>| {
                if let Some(state) = sidebar_state {
                    let mut ctrl = state.ctrl_held;
                    ctrl.set_if_modified(
                        e.modifiers.contains(Modifiers::CONTROL) || matches!(e.key, Key::Named(NamedKey::Control)),
                    );
                    let mut shift = state.shift_held;
                    shift.set_if_modified(
                        e.modifiers.contains(Modifiers::SHIFT) || matches!(e.key, Key::Named(NamedKey::Shift)),
                    );
                    if matches!(e.key, Key::Named(NamedKey::Escape)) {
                        state.abort_active_drag();
                    }
                }
            })
            .on_global_key_up(move |e: Event<KeyboardEventData>| {
                if let Some(state) = sidebar_state {
                    let mut ctrl = state.ctrl_held;
                    if matches!(e.key, Key::Named(NamedKey::Control)) || !e.modifiers.contains(Modifiers::CONTROL) {
                        ctrl.set_if_modified(false);
                    }
                    let mut shift = state.shift_held;
                    if matches!(e.key, Key::Named(NamedKey::Shift)) || !e.modifiers.contains(Modifiers::SHIFT) {
                        shift.set_if_modified(false);
                    }
                }
            })
            .on_mouse_down(on_sidebar_mouse_down);

        // A floating sidebar's drag preview is drawn by the window, so it stays while the sidebar slides away.
        let drag_overlay = active_drag.filter(|_| !self.floating_compact).map(|drag| {
            crate::ui::theme::ink::RawThemeScope::new(DragGhostOverlay {
                drag,
                sidebar_width: displayed_width,
            })
        });

        if floating_collapsed {
            outer
                .cross_align(Alignment::center())
                .spacing(FLOATING_SIDEBAR_ISLAND_GAP)
                .child(sidebar_body)
                .child(bottom_bar)
                .maybe_child(drag_overlay)
                .child(rename::FloatingRename)
        } else if self.floating_compact {
            let expanded_inner = rect()
                .width(Size::fill())
                .height(Size::fill())
                .padding(Gaps::new(8.0, 8.0, 8.0, 8.0))
                .corner_radius(CornerRadius::new_all(FLOATING_SIDEBAR_EXPANDED_RADIUS))
                .content(Content::Flex)
                .overflow(Overflow::Clip)
                .maybe_child(sidebar_top_row.map(|row| {
                    if create_form_open {
                        rect()
                            .width(Size::fill())
                            .opacity(0.35)
                            .interactive(Interactive::No)
                            .child(row)
                    } else {
                        row
                    }
                }))
                .maybe_child(url_bar_row)
                .child(sidebar_body)
                .maybe_child((!create_form_open).then_some(sharing_card::SidebarSharingCard {
                    collapsed: is_collapsed_visual,
                }))
                .maybe_child((!create_form_open).then_some(SidebarMediaControls {
                    collapsed: is_collapsed_visual,
                }))
                .maybe_child((!create_form_open).then_some(notification_stack).flatten())
                .child(if create_form_open {
                    // CRF-04: Dim and disable conflicting bottom-bar controls while Space Creation Form is open.
                    rect()
                        .width(Size::fill())
                        .opacity(0.35)
                        .interactive(Interactive::No)
                        .child(bottom_bar)
                } else {
                    rect().width(Size::fill()).child(bottom_bar)
                });
            outer
                .child(
                    floating_bar_glass(Corners::Fixed(FLOATING_SIDEBAR_EXPANDED_RADIUS))
                        .width(Size::fill())
                        .height(Size::fill())
                        .child(expanded_inner),
                )
                .maybe_child(top_overflow_popover)
                .maybe_child(overflow_popover)
                .maybe_child(drag_overlay)
                .child(rename::FloatingRename)
        } else {
            outer
                .padding(Gaps::new(top_pad, pad_right, pad, pad_left))
                .overflow(Overflow::Clip)
                .maybe_child(sidebar_top_row.map(|row| {
                    if create_form_open {
                        rect()
                            .width(Size::fill())
                            .opacity(0.35)
                            .interactive(Interactive::No)
                            .child(row)
                    } else {
                        row
                    }
                }))
                .maybe_child(url_bar_row)
                .child(sidebar_body)
                .maybe_child((!create_form_open).then_some(sharing_card::SidebarSharingCard {
                    collapsed: is_collapsed_visual,
                }))
                .maybe_child((!create_form_open).then_some(SidebarMediaControls {
                    collapsed: is_collapsed_visual,
                }))
                .maybe_child((!create_form_open).then_some(notification_stack).flatten())
                .child(if create_form_open {
                    // CRF-04: Dim and disable conflicting bottom-bar controls while Space Creation Form is open.
                    rect()
                        .width(Size::fill())
                        .opacity(0.35)
                        .interactive(Interactive::No)
                        .child(bottom_bar)
                } else {
                    rect().width(Size::fill()).child(bottom_bar)
                })
                .maybe_child(top_overflow_popover)
                .maybe_child(overflow_popover)
                .maybe_child(drag_overlay)
                .child(crate::ui::theme::ink::RawThemeScope::new(rename::FloatingRename))
        }
    }
}

/// Interactive resize handle positioned between the vertical sidebar and the inset page card.
///
/// Matches Zen's `#zen-sidebar-splitter`: full-height (`calc(100% - 16px)`), `5px` wide accent bar fading in
/// (`0 -> 0.8`) after `200ms` hover delay (`200ms ease-in-out`), double-click resets width to default (`XSB-01`),
/// and dragging past the narrow threshold enters compact mode (`XSB-06`).
#[derive(Clone, PartialEq)]
pub struct SidebarResizeHandle {
    pub side: SidebarSide,
    pub expanded: bool,
    pub current_width: f32,
    pub is_resizing: State<bool>,
}

impl Component for SidebarResizeHandle {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let mut hover_revealed = use_state(|| false);
        let mut hover_seq = use_state(|| 0u64);
        let mut drag_anchor = use_state(|| None::<(f32, f32)>);
        let mut drag_collapse_armed = use_state(|| false);
        let mut last_click = use_state(|| None::<Instant>);

        let expanded = self.expanded;
        let side = self.side;
        let current_width = self.current_width;
        let mut is_resizing = self.is_resizing;

        let active = drag_anchor.read().is_some();
        let bar_visible = expanded && (active || *hover_revealed.read());

        // SB-01: 200ms ease-in-out fade to 0.8 opacity after 200ms hover delay.
        let fade_anim = use_animation_with_dependencies(&bar_visible, move |conf, shown| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *shown { (0.0, 0.8) } else { (0.8, 0.0) };
            AnimNum::new(from, to)
                .duration(motion::SIDEBAR_SPLITTER_FADE)
                .ease(Ease::InOut)
                .function(Function::Quad)
        });

        let dbl_core = core.clone();
        let on_pointer_down = move |e: Event<PointerEventData>| {
            if !expanded || e.button() != Some(MouseButton::Left) {
                return;
            }
            let now = Instant::now();
            let is_double = last_click
                .peek()
                .is_some_and(|prev| now.duration_since(prev) <= DOUBLE_CLICK_WINDOW);
            if is_double {
                // XSB-01: double-click resets sidebar width to default (respecting layout min width).
                last_click.set(None);
                drag_anchor.set(None);
                drag_collapse_armed.set_if_modified(false);
                is_resizing.set_if_modified(false);
                let layout = dbl_core.model().peek().layout.clone();
                let default_w = SIDEBAR_DEFAULT_WIDTH.max(min_sidebar_width_for_layout(&layout));
                dbl_core.invoke_or_log(Command::SidebarSetWidth { width: default_w });
                return;
            }
            last_click.set(Some(now));
            drag_anchor.set(Some((e.global_location().x as f32, current_width)));
            drag_collapse_armed.set_if_modified(false);
            is_resizing.set_if_modified(true);
        };

        let move_core = core.clone();
        let on_global_pointer_move = move |e: Event<PointerEventData>| {
            let Some((start_x, start_width)) = *drag_anchor.peek() else {
                return;
            };
            let px = e.global_location().x as f32;
            let raw = compute_raw_resized_sidebar_width(start_width, start_x, px, side);
            drag_collapse_armed.set_if_modified(should_drag_trigger_compact(raw));
            let layout = move_core.model().peek().layout.clone();
            let next_width = compute_resized_sidebar_width_for_layout(&layout, start_width, start_x, px);
            if (layout.sidebar_width - next_width).abs() >= 0.5 {
                move_core.invoke_or_log(Command::SidebarSetWidth { width: next_width });
            }
        };

        let up_core = core.clone();
        let on_global_pointer_up = move |_: Event<PointerEventData>| {
            let anchor = *drag_anchor.peek();
            if let Some((_, start_width)) = anchor {
                drag_anchor.set(None);
                is_resizing.set_if_modified(false);
                if *drag_collapse_armed.peek() {
                    drag_collapse_armed.set(false);
                    up_core.invoke_or_log(Command::SidebarSetWidth { width: start_width });
                    up_core.invoke_or_log(Command::LayoutSetCompactMode { enabled: true });
                }
            }
        };

        let bar_opacity = fade_anim.get().value().clamp(0.0, 0.8);

        rect()
            .width(Size::px(RESIZE_HANDLE_WIDTH))
            .height(Size::fill())
            .padding(Gaps::new(8.0, 0.0, 8.0, 0.0))
            .center()
            .cursor(if expanded {
                CursorIcon::ColResize
            } else {
                CursorIcon::Default
            })
            .on_pointer_over(move |_| {
                let seq = hover_seq.peek().wrapping_add(1);
                hover_seq.set(seq);
                spawn(async move {
                    timer(motion::SIDEBAR_SPLITTER_DELAY).await;
                    if *hover_seq.peek() == seq {
                        hover_revealed.set_if_modified(true);
                    }
                });
            })
            .on_pointer_out(move |_| {
                let seq = hover_seq.peek().wrapping_add(1);
                hover_seq.set(seq);
                hover_revealed.set_if_modified(false);
            })
            .on_pointer_down(on_pointer_down)
            .on_global_pointer_move(on_global_pointer_move)
            .on_global_pointer_up(on_global_pointer_up)
            .maybe_child((bar_opacity > 0.01).then(|| {
                rect()
                    .width(Size::px(5.0))
                    .height(Size::fill())
                    .corner_radius(CornerRadius::new_all(999.0))
                    .background(theme.color(ThemeRole::Accent))
                    .opacity(bar_opacity)
            }))
    }
}

/// Single-toolbar pinned extension tile matching Zen's `#zen-overflow-extensions-list .unified-extensions-item-action-button`
/// (`zen-overflowing-addons.css`): equal-width stretched pill (`height: 26px`, `min-width: 32px`, `border-radius: 6px`),
/// centered `14px` extension icon, compact `3px`-radius badge, and right-click context menu.
#[derive(Clone, PartialEq)]
struct SidebarPinnedExtensionTile {
    item: zendia_browser_core::contributions::ToolbarItem,
    key: DiffKey,
}

impl KeyExt for SidebarPinnedExtensionTile {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for SidebarPinnedExtensionTile {
    fn render(&self) -> impl IntoElement {
        use zendia_browser_core::contributions::ContributionSource;
        use zendia_browser_core::model::{ServiceId, ServiceStatus};
        use zendia_browser_core::modules::{ExtensionId, service_status_in};

        let core = use_core();
        let theme = use_theme();
        let palette = ChromePalette::for_theme(&theme);
        let menu_state = crate::ui::chrome::menus::try_use_menu_state();
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let ext_id = match &self.item.source {
            ContributionSource::Extension { extension_id } => Some(extension_id.clone()),
            _ => None,
        };
        let (ext_info, off_here, paused, tb_bg_override, tb_border, hint_badge) = {
            use crate::ui::core_view::SliceMask;
            let model = core.read_slices(SliceMask::EXTENSIONS | SliceMask::PANELS | SliceMask::VIM | SliceMask::TABS);
            let info = ext_id
                .as_ref()
                .and_then(|id| model.extension(&ExtensionId::new(id.clone())).cloned());
            let off_here = info
                .as_ref()
                .and_then(|ext| crate::ui::extensions::sites::off_here(&model, ext));
            let is_paused = !matches!(
                service_status_in(&model.services, ServiceId::ExtensionServer),
                ServiceStatus::Running
            );
            let target = FocusTarget::ToolbarItem(self.item.id.clone());
            let base_border = crate::ui::kit::focus_ring_border(focus() == Focus::Keyboard, &theme, Border::new());
            (
                info,
                off_here,
                is_paused,
                crate::ui::vim::toolbar_focus::is_toolbar_cursor(&model, self.item.id.as_str()),
                crate::ui::vim::toolbar_focus::apply_toolbar_cursor_border(
                    base_border,
                    &model,
                    self.item.id.as_str(),
                    &theme,
                ),
                crate::ui::vim::hints::hint_badge_for_corner(&model, &target, &theme),
            )
        };

        let effective_enabled = self.item.enabled && !paused;
        let feedback = use_interactive_feedback(effective_enabled);
        let feedback_liquid = use_liquid_press(effective_enabled);

        let base_bg = feedback.background(
            palette.surface_pill,
            palette.surface_pill_hover,
            palette.surface_pill_hover,
        );
        let bg = if tb_bg_override {
            theme.rgba(ThemeRole::ModeToolbar).with_alpha(0.30).to_color()
        } else {
            base_bg
        };
        let icon_role = if paused {
            ThemeRole::Warning
        } else if effective_enabled {
            ThemeRole::Text
        } else {
            ThemeRole::TextMuted
        };

        let badge: Option<Element> = if paused {
            Some(
                rect()
                    .position(Position::new_absolute().top(-2.0).right(-5.0))
                    .min_width(Size::px(14.0))
                    .height(Size::px(13.0))
                    .padding(Gaps::new(0.0, 2.5, 0.0, 2.5))
                    .corner_radius(CornerRadius::new_all(3.0))
                    .background(theme.color(ThemeRole::Warning))
                    .center()
                    .interactive(Interactive::No)
                    .child(
                        label()
                            .text("II")
                            .font_size(8.5)
                            .font_weight(FontWeight::BOLD)
                            .color(theme.color(ThemeRole::Ink)),
                    )
                    .into_element(),
            )
        } else if let Some(ext) = &ext_info
            && let Some(text) = ext.badge_text.as_ref().filter(|t| !t.is_empty())
        {
            let badge_bg = ext
                .badge_bg
                .map(|[r, g, b, a]| Color::from_argb(a, r, g, b))
                .unwrap_or_else(|| theme.color(ThemeRole::Accent));
            let badge_fg = ext
                .badge_fg
                .map(|[r, g, b, a]| Color::from_argb(a, r, g, b))
                .unwrap_or_else(|| theme.color(ThemeRole::TextOnAccent));
            Some(
                rect()
                    .position(Position::new_absolute().top(-2.0).right(-5.0))
                    .min_width(Size::px(14.0))
                    .height(Size::px(13.0))
                    .padding(Gaps::new(0.0, 3.0, 0.0, 3.0))
                    .corner_radius(CornerRadius::new_all(3.0))
                    .background(badge_bg)
                    .center()
                    .interactive(Interactive::No)
                    .child(
                        label()
                            .text(text.clone())
                            .font_size(8.5)
                            .font_weight(FontWeight::BOLD)
                            .color(badge_fg),
                    )
                    .into_element(),
            )
        } else {
            None
        };

        let tooltip = off_here
            .as_ref()
            .map(|site| format!("{} is off on {site}", self.item.title))
            .or_else(|| self.item.tooltip.clone())
            .unwrap_or_else(|| self.item.title.clone());

        let press_core = core.clone();
        let press_ext_id = ext_id.clone();
        let ctx_core = core.clone();
        let ctx_ext_id = ext_id;

        let item_anchor_id = self.item.id.as_str().to_string();
        let tile = feedback_liquid.attach(
            rect()
                // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                .child(feedback_liquid.lift(Corners::Fixed(6.0)))
                .a11y_id(a11y_id)
                .a11y_focusable(effective_enabled)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(tooltip.clone())
                .width(Size::fill())
                .min_width(Size::px(32.0))
                .height(Size::px(26.0))
                .corner_radius(CornerRadius::new_all(6.0))
                .background(bg)
                .border(tb_border)
                .on_sized(move |e: Event<SizedEventData>| {
                    if let Some(state) = menu_state {
                        state.set_toolbar_item_anchor(
                            &item_anchor_id,
                            crate::ui::chrome::menus::AnchorRect::from_area(e.area),
                        );
                    }
                })
                .opacity(if paused {
                    0.58
                } else if effective_enabled {
                    1.0
                } else {
                    0.36
                })
                .center()
                .cursor(if effective_enabled {
                    CursorIcon::Pointer
                } else {
                    CursorIcon::Default
                })
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_mouse_down(move |e: Event<MouseEventData>| {
                    if e.button == Some(MouseButton::Right)
                        && let Some(id) = &ctx_ext_id
                        && let Some(ms) = &menu_state
                    {
                        e.stop_propagation();
                        let model = ctx_core.model().peek().clone();
                        let pos = (e.global_location.x as f32, e.global_location.y as f32);
                        crate::ui::chrome::menus::open_extension_context_menu(ms, &model, id, pos);
                    }
                })
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    if effective_enabled && let Some(id) = &press_ext_id {
                        press_core.invoke_or_log(Command::ExtensionInvokeAction {
                            extension_id: ExtensionId::new(id.clone()),
                        });
                    }
                })
                .child(
                    rect()
                        .width(Size::px(22.0))
                        .height(Size::px(18.0))
                        .center()
                        .child(rect().opacity(if off_here.is_some() { 0.4 } else { 1.0 }).child(
                            crate::ui::extensions::ExtensionIconView::new(
                                format!("sb-ext-{}", self.item.id.as_str()),
                                self.item.icon.clone(),
                                ext_info.as_ref().and_then(|e| e.icon_data.clone()),
                                14.0,
                                icon_role,
                            ),
                        ))
                        .maybe_child(badge),
                )
                .maybe_child(hint_badge),
            Some(feedback),
        );

        rect()
            .width(Size::flex(1.0))
            .min_width(Size::px(32.0))
            .child(crate::ui::kit::KitTooltip::new(tooltip).child(tile))
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zendia_browser_core::BrowserCore;
    use zendia_browser_core::model::{LayoutSettings, ToolbarLayout};
    use zendia_browser_core::stub::StubBackend;

    #[test]
    fn bottom_row_keeps_agents_and_chat_inline_at_default_width_with_spaces() {
        let core = StubBackend::new();
        let items = core.model().contributions.toolbar_items;
        let single = LayoutSettings {
            toolbar_layout: ToolbarLayout::Single,
            sidebar_expanded: true,
            ..LayoutSettings::default()
        };
        let slots = ToolbarSlots::resolve(&items, &single);
        assert_eq!(
            slots.sidebar_bottom.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
            vec!["builtin.library", "zendia.agents", "zendia.chat", "builtin.new_tab"]
        );

        for show_switcher in [false, true] {
            let (first, vis_mid, last, overflow, switcher_budget) =
                partition_sidebar_bottom_row(&slots.sidebar_bottom, show_switcher, SIDEBAR_DEFAULT_WIDTH, true);
            assert_eq!(first.as_ref().map(|i| i.id.as_str()), Some("builtin.library"));
            assert_eq!(last.as_ref().map(|i| i.id.as_str()), Some("builtin.new_tab"));
            assert_eq!(
                vis_mid.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
                vec!["zendia.agents", "zendia.chat"]
            );
            assert!(overflow.is_empty(), "Agents and Chat must never overflow at 186px");
            if show_switcher {
                assert!(
                    switcher_budget >= 40.0,
                    "space switcher needs >=40px budget at 186px, got {switcher_budget}"
                );
            }
        }
    }
}
