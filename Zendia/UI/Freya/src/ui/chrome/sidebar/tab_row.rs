/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Vertical tab rows, inline tab/folder renamer, drag-reorder preview, and the New Tab row.

use crate::ui::chrome::address_bar::try_use_address_bar_state;
use crate::ui::chrome::fade_text::FadeText;
use crate::ui::chrome::layout::{ChromePalette, TAB_ROW_HEIGHT, TAB_ROW_RADIUS};
use crate::ui::chrome::menus::{open_tab_context_menu, open_tab_context_menu_for_tabs, try_use_menu_state};
use crate::ui::chrome::sidebar::favicon::TabFavicon;
use crate::ui::chrome::sidebar::rename::{RenameTarget, commit_rename, use_inline_rename_presence};
use crate::ui::chrome::sidebar::row_places::try_use_row_places;
use crate::ui::chrome::sidebar::state::{SidebarDragState, try_use_sidebar_state};
use crate::ui::core_view::use_core;
use crate::ui::kit::surface_glass;
use crate::ui::kit::{AnimatedIcon, Icon, IconSize, KitTooltip, Spinner, TextField, use_interactive_feedback};
use crate::ui::liquid_glass::GlassVariant;
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, ResolvedScheme, ThemeRole, motion, use_theme};
use crate::ui::vim::explorer::{apply_explorer_background, apply_explorer_border, is_explorer_cursor};
use crate::ui::vim::hints::hint_badge_for_row;
use freya::animation::*;
use freya::engine::prelude as sk;
use freya::prelude::*;
use std::time::{Duration, Instant};
use zendia_browser_core::commands::Command;
use zendia_browser_core::focus::FocusTarget;
use zendia_browser_core::model::{Tab, TabId, TabKind, TabMoveTarget};
use zendia_browser_core::settings::PinnedTabCloseBehavior;

const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(400);
const DRAG_THRESHOLD_PX: f32 = 6.0;

fn extract_host_label(url: &str) -> String {
    let trimmed = url.trim();
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    let host = without_scheme.split('/').next().unwrap_or(without_scheme);
    if host.is_empty() {
        trimmed.to_string()
    } else {
        host.to_string()
    }
}

/// Vertical tab row in Zen's sidebar style with favicon, title, inline renamer, audio/mute toggle, loading indicator,
/// morphing pinned reset/close button, URL-drift reset button, multi-select, tooltips, context menu, and drag-reorder.
#[derive(Clone, PartialEq)]
pub struct VerticalTabRow {
    pub tab: Tab,
    pub active: bool,
    pub collapsed: bool,
    pub floating: bool,
    pub indent: f32,
    pub drop_target: TabMoveTarget,
    key: DiffKey,
}

impl KeyExt for VerticalTabRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl VerticalTabRow {
    pub fn new(tab: Tab, active: bool, collapsed: bool, indent: f32, drop_target: TabMoveTarget) -> Self {
        let key = DiffKey::from(&tab.id.0);
        Self {
            tab,
            active,
            collapsed,
            floating: false,
            indent,
            drop_target,
            key,
        }
    }

    pub fn floating(mut self, floating: bool) -> Self {
        self.floating = floating;
        self
    }
}

impl Component for VerticalTabRow {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let palette = ChromePalette::for_theme(&theme);
        let menu_state = try_use_menu_state();
        let sidebar_state = try_use_sidebar_state();
        let address_bar_state = try_use_address_bar_state();
        let drag_ctx = crate::ui::dnd::try_use_drag_context();
        let mut hovered = use_state(|| false);
        let mut close_hovered = use_state(|| false);
        let mut audio_hovered = use_state(|| false);
        let mut last_click = use_state(|| None::<Instant>);
        let mut press_origin = use_state(|| None::<(f32, f32)>);
        let mut row_height = use_state(|| TAB_ROW_HEIGHT);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let tab_id = self.tab.id;
        use_drop({
            let drag_ctx = drag_ctx.clone();
            move || {
                if let Some(ref dnd) = drag_ctx {
                    dnd.unregister_tab_row(tab_id);
                }
            }
        });
        let tab_space_id = self.tab.space_id.unwrap_or(zendia_browser_core::model::SpaceId(1));
        let is_dnd_load_target = drag_ctx.as_ref().is_some_and(|d| d.hovered_tab_load() == Some(tab_id));
        let tab_kind = self.tab.kind;
        let drop_target = self.drop_target;
        let can_rename = !self.collapsed && tab_kind != TabKind::Essential;

        let is_renaming = sidebar_state.is_some_and(|s| *s.renaming_tab.read() == Some(tab_id));
        let force_hovered = sidebar_state.is_some_and(|s| *s.preview_hovered_tab.read() == Some(tab_id));
        let is_hovered = hovered() || force_hovered;
        let is_multi_selected = sidebar_state.is_some_and(|s| s.is_tab_selected(tab_id));
        let is_recently_renamed = sidebar_state.is_some_and(|s| *s.recently_renamed_tab.read() == Some(tab_id));

        // TAB-05: 120ms tab entrance animation (opacity 0->1, scale 0.95->1) + :active 0.98 press feedback.
        let feedback = use_interactive_feedback(!is_renaming);
        let enter_anim = use_animation(|conf| {
            conf.on_creation(OnCreation::Run);
            (
                AnimNum::new(0.0, 1.0)
                    .duration(motion::TAB_OPEN)
                    .ease(Ease::Out)
                    .function(motion::ease_out_fn()),
                AnimNum::new(0.95, 1.0)
                    .duration(motion::TAB_OPEN)
                    .ease(Ease::Out)
                    .function(motion::ease_out_fn()),
            )
        });
        // REN-03: 250ms confirmation pulse (1.0 -> 0.98 -> 1.0) on rename commit.
        let rename_pulse = use_animation_with_dependencies(&is_recently_renamed, move |conf, pulsing| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            if *pulsing {
                AnimNum::new(0.98, 1.0)
                    .duration(motion::TAB_RENAME_PULSE)
                    .ease(Ease::Out)
                    .function(Function::Quad)
            } else {
                AnimNum::new(1.0, 1.0).duration(Duration::from_millis(1))
            }
        });

        let group_merge_target = sidebar_state.and_then(|s| *s.group_merge_target.read());
        let (is_being_dragged, is_drop_before, drag_active) =
            match sidebar_state.and_then(|s| s.drag_state.read().clone()) {
                Some(drag) => (
                    drag.tab_id == tab_id,
                    drag.tab_id != tab_id
                        && group_merge_target.is_none()
                        && drag.page_drop.is_none()
                        && drag.panel_drop.is_none()
                        && drag.target == Some(drop_target),
                    !drag.is_preview,
                ),
                None => (false, false, false),
            };
        let is_group_merge_target = group_merge_target == Some(tab_id);

        let new_tab_urlbar_open = address_bar_state.is_some_and(|s| s.is_new_tab_open());
        let visually_active = self.active && !new_tab_urlbar_open;
        let multi_select_bg = {
            let accent = theme.rgba(ThemeRole::Accent);
            accent
                .with_alpha(if theme.scheme == ResolvedScheme::Dark {
                    0.22
                } else {
                    0.16
                })
                .to_color()
        };
        // The active tab stands on a piece of liquid glass that materializes when it becomes active and dissolves when
        // it stops (LiquidGlassEverywhere.md); the row itself draws no fill under it.
        let mut plate_mounted = use_state(|| visually_active);
        if visually_active && !*plate_mounted.peek() {
            plate_mounted.set(true);
        }
        let inside_glass = crate::ui::liquid_glass::use_inside_glass();
        let plate_tint = {
            let c = palette.tab_selected_bg;
            crate::ui::liquid_glass::tokens::rgba(c.r() as f32, c.g() as f32, c.b() as f32, c.a() as f32 / 255.0)
        };
        // Avoid glass-on-glass inside floating Liquid Glass sidebars: active rows use a crisp frosted pill fill.
        let use_glass_plate = !inside_glass && !self.collapsed;
        let active_plate_glass = (use_glass_plate && *plate_mounted.read()).then(|| {
            surface_glass(TAB_ROW_RADIUS)
                .elevated(false)
                .variant(GlassVariant::Default)
                .tint(plate_tint)
                .optical(true)
                .adaptive(false)
                .width(Size::percent(100.0))
                .height(Size::percent(100.0))
                .pops_in(false)
                .shown(visually_active && !is_renaming)
        });
        let rest_bg = if is_renaming {
            palette.tab_selected_bg
        } else if visually_active {
            if use_glass_plate {
                Color::TRANSPARENT
            } else {
                palette.tab_selected_bg
            }
        } else if is_multi_selected {
            multi_select_bg
        } else {
            Color::TRANSPARENT
        };
        let hover_bg = if is_renaming {
            palette.tab_selected_bg
        } else if visually_active {
            if use_glass_plate {
                Color::TRANSPARENT
            } else {
                palette.tab_selected_bg
            }
        } else if is_multi_selected {
            multi_select_bg
        } else {
            palette.tab_hover_bg
        };
        let press_bg = palette.tab_press_bg;
        let bg = if force_hovered {
            hover_bg
        } else {
            feedback.background(rest_bg, hover_bg, press_bg)
        };

        let focus_target = match tab_kind {
            TabKind::Pinned if self.tab.folder_id.is_none() => FocusTarget::PinnedTab(tab_id),
            TabKind::Essential => FocusTarget::Essential(tab_id),
            _ => FocusTarget::Tab(tab_id),
        };
        let row_places = try_use_row_places();
        let (
            bg,
            explorer_hint_badge,
            explorer_border_override,
            agent_driving_tab,
            glance_favicon,
            (is_unloaded, is_discarded),
            pinned_drift_origin,
            pinned_close_behavior,
            tab_sharing,
        ) = {
            let model = core.model().read();
            let base_border = if is_group_merge_target {
                Border::new()
                    .width(1.5)
                    .alignment(BorderAlignment::Inner)
                    .fill(theme.color(ThemeRole::Accent))
            } else if focus() == Focus::Keyboard {
                Border::new()
                    .width(1.5)
                    .alignment(BorderAlignment::Inner)
                    .fill(theme.color(ThemeRole::FocusRing))
            } else if is_multi_selected && !self.active {
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(theme.rgba(ThemeRole::Accent).with_alpha(0.45).to_color())
            } else {
                Border::new().width(0.0).fill(Color::TRANSPARENT)
            };
            let driving = model.driving_tabs.contains_key(&tab_id)
                || model.conversations.iter().any(|conv| {
                    conv.tab_id == Some(tab_id)
                        && conv.status == zendia_browser_core::model::ConversationStatus::Working
                });
            // The tab's Glance sits in its row, shown or not (Zen nests the Glance's tab in its parent's).
            let glance_favicon = model
                .glance_of(tab_id)
                .and_then(|g| model.tab(g.tab_id))
                .map(|tab| (tab.favicon_image.clone(), tab.favicon.clone()));
            let unloaded = model.is_tab_unloaded(tab_id);
            let discarded = model.is_tab_discarded(tab_id);
            let drift_origin = model
                .has_pinned_url_drift(tab_id)
                .then(|| model.pinned_url_for(tab_id).map(extract_host_label))
                .flatten();
            (
                apply_explorer_background(bg, &model, &focus_target, &theme),
                hint_badge_for_row(&model, &focus_target, TAB_ROW_HEIGHT, &theme),
                apply_explorer_border(base_border, &model, &focus_target, &theme),
                driving,
                glance_favicon,
                (unloaded, discarded),
                drift_origin,
                model.settings.pinned_tab_close_behavior,
                model.tab_sharing.get(&tab_id).cloned().filter(|s| s.is_any_in_use()),
            )
        };

        // PIN-02: Smoothly shift title up -5px on hover when pinned URL drifted so origin subtitle shows underneath.
        let drift_hover = pinned_drift_origin.is_some() && is_hovered && !is_renaming;
        let drift_shift_anim = use_animation_with_dependencies(&drift_hover, move |conf, shifted| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *shifted { (0.0, 1.0) } else { (1.0, 0.0) };
            AnimNum::new(from, to)
                .duration(motion::PINNED_CLOSE_MORPH)
                .ease(Ease::Out)
                .function(Function::Quad)
        });

        let title_for_click = self.tab.display_title();
        let activate_core = core.clone();
        let on_press = move |_: Event<PressEventData>| {
            if is_renaming || sidebar_state.is_some_and(|s| s.suppress_context_menu_after_drag_abort()) {
                return;
            }
            if let Some(state) = sidebar_state {
                let (ctrl, shift) =
                    match crate::ui::page::surface_store::current_os_window_modifiers(Platform::window_id()) {
                        Some(mods) => (mods.contains(Modifiers::CONTROL), mods.contains(Modifiers::SHIFT)),
                        None => (*state.ctrl_held.peek(), *state.shift_held.peek()),
                    };
                if ctrl {
                    let active_tab = activate_core.model().peek().active_tab;
                    state.toggle_tab_selection(tab_id, active_tab);
                    return;
                }
                if shift {
                    let model = activate_core.model().peek();
                    let active_tab = model.active_tab;
                    let ordered = model
                        .active_space
                        .map(|sp| model.ordered_vertical_tab_ids_in_space(sp))
                        .unwrap_or_default();
                    drop(model);
                    state.select_tab_range(tab_id, active_tab, &ordered);
                    return;
                }
                state.clear_tab_selection();
            }
            let now = Instant::now();
            let is_double = last_click
                .peek()
                .is_some_and(|prev| now.duration_since(prev) <= DOUBLE_CLICK_WINDOW);
            if is_double && can_rename {
                last_click.set(None);
                if let Some(state) = sidebar_state {
                    state.start_tab_rename(tab_id, title_for_click.clone());
                }
            } else {
                last_click.set(Some(now));
                activate_core.invoke_or_log(Command::TabActivate { tab_id });
            }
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
                    let selected = sidebar_state
                        .map(|s| s.selected_tabs.peek().clone())
                        .unwrap_or_default();
                    if selected.len() > 1 && selected.contains(&tab_id) {
                        // Preserve sidebar order while ensuring the clicked tab anchors folder context when mixed.
                        let ordered_all = model
                            .active_space
                            .map(|sp| model.ordered_vertical_tab_ids_in_space(sp))
                            .unwrap_or_default();
                        let mut tabs: Vec<TabId> = ordered_all.into_iter().filter(|id| selected.contains(id)).collect();
                        for id in selected {
                            if !tabs.contains(&id) {
                                tabs.push(id);
                            }
                        }
                        let clicked_in_folder = model.tab(tab_id).and_then(|t| t.folder_id);
                        let all_same_folder = tabs
                            .first()
                            .and_then(|id| model.tab(*id))
                            .and_then(|t| t.folder_id)
                            .is_some_and(|fid| {
                                tabs.iter()
                                    .all(|id| model.tab(*id).and_then(|t| t.folder_id) == Some(fid))
                            });
                        if !all_same_folder
                            && clicked_in_folder.is_some()
                            && let Some(pos) = tabs.iter().position(|id| *id == tab_id)
                        {
                            tabs.remove(pos);
                            tabs.insert(0, tab_id);
                        }
                        open_tab_context_menu_for_tabs(menu_state, &model, &tabs, position);
                    } else {
                        open_tab_context_menu(menu_state, &model, tab_id, position);
                    }
                }
            } else if e.button == Some(MouseButton::Middle) {
                // TAB-01: Middle-click closes normal tabs or runs pinned-tab close/reset/unload behavior.
                e.stop_propagation();
                if matches!(tab_kind, TabKind::Pinned | TabKind::Essential) {
                    menu_core.invoke_or_log(Command::TabPinnedCloseAction { tab_id: Some(tab_id) });
                } else {
                    menu_core.invoke_or_log(Command::TabClose {
                        tab_id: Some(tab_id),
                        force: false,
                    });
                }
            }
        };

        let drag_title = self.tab.display_title();
        let drag_favicon = self.tab.favicon.clone();
        let drag_favicon_image = self.tab.favicon_image.clone();
        let mut fb_down = feedback.on_pointer_down();
        let on_pointer_down = move |e: Event<PointerEventData>| {
            let is_left = e.button() == Some(MouseButton::Left);
            let loc = (e.global_location().x as f32, e.global_location().y as f32);
            fb_down(e);
            if !is_renaming && is_left {
                if let Some(state) = sidebar_state {
                    state.clear_drag_abort_latch();
                }
                press_origin.set(Some(loc));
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
                let already_dragging_this = drag
                    .peek()
                    .as_ref()
                    .is_some_and(|d| d.tab_id == tab_id && !d.is_preview);
                if already_dragging_this {
                    if let Some(current) = drag.write().as_mut() {
                        current.pointer_x = px;
                        current.pointer_y = py;
                    }
                    // DND-04: Detect pointer outside window bounds for tear-off preview (`200x130`).
                    let win_sz = *Platform::get().current_window().root_size.peek();
                    let out = px < 2.0 || py < 2.0 || px > win_sz.width - 2.0 || py > win_sz.height - 2.0;
                    let mut det = state.detached_out_of_bounds;
                    det.set_if_modified(out);
                } else if !state.is_drag_aborted_until_release() && dist >= DRAG_THRESHOLD_PX {
                    state.clear_drag_extras();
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
        let mut fb_up = feedback.on_pointer_up();
        let on_global_pointer_up = move |e: Event<PointerEventData>| {
            let is_right = e.button() == Some(MouseButton::Right);
            fb_up(e);
            if press_origin.peek().is_none() {
                return;
            }
            if is_right {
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

        let is_crashed = core
            .model()
            .read()
            .tab_crash_overlays
            .get(&tab_id)
            .is_some_and(|o| o.active);
        let favicon_tile: Element = if is_crashed {
            rect()
                .width(Size::px(18.0))
                .height(Size::px(18.0))
                .corner_radius(CornerRadius::new_all(4.0))
                .center()
                .child(
                    Icon::new("page-crashed")
                        .size(IconSize::Regular)
                        .role(ThemeRole::Danger),
                )
                .into_element()
        } else if self.tab.is_loading {
            rect()
                .width(Size::px(18.0))
                .height(Size::px(18.0))
                .corner_radius(CornerRadius::new_all(4.0))
                .center()
                .child(Spinner::new(14.0, theme.color(ThemeRole::Accent)))
                .into_element()
        } else {
            TabFavicon::new(self.tab.favicon_image.clone(), self.tab.favicon.clone())
                .faded(is_discarded)
                .into_element()
        };
        // A page in the background waiting on a dialog asks for attention, as the old Zendia's tabs did
        // (`tab.attention`): a dot on its icon until the tab is shown.
        let wants_attention = !self.active && core.model().read().page_dialogs.contains_key(&tab_id);
        let favicon_tile: Element = if wants_attention {
            let [dot] = crate::ui::theme::fill_roles(&core.model().read().theme, theme.scheme, [ThemeRole::Accent]);
            // NB: Sized like the icon, so the dot's place is measured from the icon and not from the row.
            rect()
                .width(Size::px(18.0))
                .height(Size::px(18.0))
                .child(favicon_tile)
                .child(
                    rect()
                        .position(Position::new_absolute().top(-2.0).right(-2.0))
                        .width(Size::px(7.0))
                        .height(Size::px(7.0))
                        .corner_radius(CornerRadius::new_all(999.0))
                        .background(dot.to_color())
                        .border(
                            Border::new()
                                .width(1.0)
                                .alignment(BorderAlignment::Outer)
                                .fill(palette.tab_selected_border),
                        ),
                )
                .into_element()
        } else {
            favicon_tile
        };

        // A soft, wide shadow lifts the active pill off the sidebar without the hard edge of a tight one.
        let selected_shadow = visually_active.then(|| match theme.scheme {
            ResolvedScheme::Light => Shadow::new()
                .x(0.0)
                .y(1.0)
                .blur(8.0)
                .color(Color::from_argb(22, 40, 20, 60)),
            ResolvedScheme::Dark => Shadow::new()
                .x(0.0)
                .y(1.0)
                .blur(6.0)
                .color(Color::from_argb(40, 0, 0, 0)),
        });

        // Drag-to-load ring wins during DnD; then keyboard focus, explorer and selection rings; then active hairline.
        let focus_border = if is_dnd_load_target {
            Border::new()
                .width(1.5)
                .alignment(BorderAlignment::Inner)
                .fill(theme.color(ThemeRole::Accent))
        } else if visually_active && !explorer_border_override.is_visible() {
            Border::new()
                .width(1.0)
                .alignment(BorderAlignment::Inner)
                .fill(palette.tab_selected_border)
        } else {
            explorer_border_override
        };
        let bg = if is_dnd_load_target || is_group_merge_target {
            theme.rgba(ThemeRole::Accent).with_alpha(0.18).to_color()
        } else {
            bg
        };
        let (enter_opacity, enter_scale) = {
            let anim = enter_anim.get();
            (anim.0.value().clamp(0.0, 1.0), anim.1.value())
        };
        // An unloaded tab keeps its title as is; only the favicon of one the user unloaded fades (`TabFavicon::faded`).
        let row_opacity = enter_opacity * if is_being_dragged { 0.42 } else { 1.0 };
        let row_scale = enter_scale * feedback.scale() * rename_pulse.get().value();

        let key_pointed = is_explorer_cursor(&core.model().read(), &focus_target);
        let title = self.tab.display_title();
        let tooltip_label = if !self.tab.url.is_empty() && self.tab.url != "about:blank" {
            format!("{title}\n{}", self.tab.url)
        } else {
            title.clone()
        };
        // No tooltips while a tab is being dragged: they'd cover the rows it's dropped on.
        let tooltip_enabled = !is_renaming && !is_being_dragged && !drag_active;

        let in_folder = self.tab.folder_id.is_some();
        let update_row_drag_hover = move |local_y: f32| {
            let Some(state) = sidebar_state else {
                return;
            };
            let drag = state.drag_state.peek().clone();
            let Some(drag) = drag.filter(|d| !d.is_preview && d.tab_id != tab_id) else {
                return;
            };
            let is_part_of_dragged_selection = {
                let selected = state.selected_tabs.peek();
                selected.len() > 1 && selected.contains(&drag.tab_id) && selected.contains(&tab_id)
            };
            let height = (*row_height.peek()).max(1.0);
            let rel = (local_y / height).clamp(0.0, 1.0);
            match resolve_tab_row_drop_hit(
                rel,
                tab_id,
                tab_kind,
                in_folder || is_part_of_dragged_selection,
                drop_target,
            ) {
                TabRowDropHit::GroupWith(target_tab) => {
                    state.set_group_merge_target(Some(target_tab));
                }
                TabRowDropHit::Move(target) => {
                    state.set_drag_target(target);
                }
            }
        };

        let mut fb_enter = feedback.on_pointer_over();
        let mut fb_leave = feedback.on_pointer_out();

        if self.collapsed {
            let audio_dot = (self.tab.is_audible || self.tab.is_muted).then(|| {
                rect()
                    .position(Position::new_absolute().top(3.0).right(3.0))
                    .width(Size::px(7.0))
                    .height(Size::px(7.0))
                    .corner_radius(CornerRadius::new_all(999.0))
                    .background(if self.tab.is_muted {
                        theme.color(ThemeRole::TextMuted)
                    } else {
                        theme.color(ThemeRole::Accent)
                    })
            });
            let sharing_dot = tab_sharing.as_ref().map(|sharing| {
                let role = if sharing.is_live_capture() {
                    ThemeRole::Danger
                } else if sharing.location && !sharing.is_sharing_devices() {
                    ThemeRole::Accent
                } else {
                    ThemeRole::TextMuted
                };
                rect()
                    .position(Position::new_absolute().top(3.0).left(3.0))
                    .width(Size::px(7.0))
                    .height(Size::px(7.0))
                    .corner_radius(CornerRadius::new_all(999.0))
                    .background(theme.color(role))
            });
            let tile = rect()
                .a11y_id(a11y_id)
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Tab)
                .a11y_alt(title)
                .width(Size::px(38.0))
                .height(Size::px(TAB_ROW_HEIGHT))
                .corner_radius(CornerRadius::new_all(if self.floating {
                    999.0
                } else {
                    TAB_ROW_RADIUS
                }))
                .background(bg)
                .border(focus_border)
                .opacity(row_opacity)
                .scale(row_scale)
                .center()
                .cursor(CursorIcon::Pointer)
                .on_sized({
                    let drag_ctx = drag_ctx.clone();
                    let row_places = row_places.clone();
                    let row_target = focus_target.clone();
                    move |e: Event<SizedEventData>| {
                        if let Some(ref places) = row_places {
                            places.set_row(row_target.clone(), e.area);
                        }
                        row_height.set_if_modified(e.area.height().max(1.0));
                        if let Some(state) = sidebar_state {
                            state.set_tab_anchor(tab_id, crate::ui::chrome::menus::AnchorRect::from_area(e.area));
                        }
                        if let Some(ref dnd) = drag_ctx {
                            dnd.register_tab_row(
                                tab_id,
                                crate::ui::dnd::TabRowDropRect {
                                    bounds: crate::ui::dnd::RectBounds::from_area(e.area),
                                    space_id: tab_space_id,
                                    drop_target,
                                },
                            );
                        }
                    }
                })
                .on_pointer_over(move |e: Event<PointerEventData>| {
                    hovered.set_if_modified(true);
                    let local_y = e.element_location().y as f32;
                    fb_enter(e);
                    update_row_drag_hover(local_y);
                })
                .on_pointer_move(move |e: Event<PointerEventData>| {
                    update_row_drag_hover(e.element_location().y as f32);
                })
                .on_pointer_out(move |e| {
                    hovered.set_if_modified(false);
                    fb_leave(e);
                    if let Some(state) = sidebar_state
                        && *state.group_merge_target.peek() == Some(tab_id)
                    {
                        state.clear_group_merge();
                    }
                })
                .on_pointer_down(on_pointer_down)
                .on_global_pointer_move(on_global_pointer_move)
                .on_global_pointer_up(on_global_pointer_up)
                .on_press(on_press)
                .on_mouse_down(on_mouse_down)
                .child(favicon_tile)
                .maybe_child(sharing_dot)
                .maybe_child(audio_dot)
                .maybe_child(explorer_hint_badge);
            let styled_tile = match selected_shadow {
                Some(shadow) => tile.shadow(shadow),
                None => tile,
            };
            return rect()
                .width(Size::fill())
                .cross_align(Alignment::center())
                .maybe_child(is_drop_before.then_some(DropIndicatorBar { indent: 6.0 }))
                .child(
                    KitTooltip::new(tooltip_label)
                        .beside(true)
                        .enabled(tooltip_enabled)
                        .pointed(key_pointed)
                        .child(styled_tile),
                )
                .into_element();
        }

        // Steady privacy "in use" badge on the tab row (camera / microphone / screen / location; never pulsing).
        let sharing_badge = (!is_renaming)
            .then_some(tab_sharing.as_ref())
            .flatten()
            .and_then(|sharing| {
                let icon = sharing.primary_icon()?;
                let tip = sharing.tooltip();
                let role = if sharing.is_live_capture() {
                    ThemeRole::Danger
                } else if sharing.location && !sharing.is_sharing_devices() {
                    ThemeRole::Accent
                } else {
                    ThemeRole::TextMuted
                };
                Some(
                    KitTooltip::new(tip).child(
                        rect()
                            .width(Size::px(18.0))
                            .height(Size::px(18.0))
                            .corner_radius(CornerRadius::new_all(999.0))
                            .background(theme.rgba(role).with_alpha(0.14).to_color())
                            .center()
                            .interactive(Interactive::No)
                            .child(Icon::new(icon).size(IconSize::Small).role(role)),
                    ),
                )
            });

        let show_audio = !is_renaming && (self.tab.is_audible || self.tab.is_muted);
        // TAB-02: Close button is shown ONLY on hover (or when multi-selected & active), never permanently on active tab.
        let show_close = !is_renaming && (is_hovered || (is_multi_selected && self.active));

        let mute_core = core.clone();
        let audio_button = show_audio.then(|| {
            let icon = if self.tab.is_muted { "sound-off" } else { "sound" };
            let alt = if self.tab.is_muted { "Unmute Tab" } else { "Mute Tab" };
            rect()
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(alt)
                .width(Size::px(20.0))
                .height(Size::px(20.0))
                .corner_radius(CornerRadius::new_all(999.0))
                .background(if audio_hovered() {
                    palette.surface_pill
                } else {
                    Color::TRANSPARENT
                })
                .center()
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(move |_| audio_hovered.set_if_modified(true))
                .on_pointer_out(move |_| audio_hovered.set_if_modified(false))
                .on_pointer_down(|e: Event<PointerEventData>| e.stop_propagation())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    mute_core.invoke_or_log(Command::TabToggleMute { tab_id: Some(tab_id) });
                })
                // Sound playing: its waves spread while it plays; muting morphs to the slash (IconGuide.md, section 6).
                .child(
                    AnimatedIcon::new(icon)
                        .size(IconSize::Regular)
                        .role(if self.tab.is_muted {
                            ThemeRole::TextMuted
                        } else {
                            ThemeRole::Accent
                        })
                        .active(!self.tab.is_muted),
                )
        });

        // PIN-01: Pinned tabs show Zen's morphing `—` <-> `×` reset/unload button; normal tabs show `×` close.
        let close_core = core.clone();
        let close_button: Option<Element> = show_close.then(|| {
            if tab_kind == TabKind::Pinned {
                let show_cross = is_unloaded || pinned_close_behavior == PinnedTabCloseBehavior::Close;
                PinnedResetCloseButton {
                    tab_id,
                    show_cross,
                    key: DiffKey::from(&("pin-reset", tab_id.0)),
                }
                .into_element()
            } else {
                rect()
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt("Close Tab")
                    .width(Size::px(20.0))
                    .height(Size::px(20.0))
                    .corner_radius(CornerRadius::new_all(999.0))
                    .background(if close_hovered() {
                        palette.surface_pill
                    } else {
                        Color::TRANSPARENT
                    })
                    .center()
                    .cursor(CursorIcon::Pointer)
                    .on_pointer_over(move |_| close_hovered.set_if_modified(true))
                    .on_pointer_out(move |_| close_hovered.set_if_modified(false))
                    .on_pointer_down(|e: Event<PointerEventData>| e.stop_propagation())
                    .on_press(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        if let Some(state) = sidebar_state {
                            let sel = state.selected_tabs.peek().clone();
                            if sel.len() > 1 && sel.contains(&tab_id) {
                                state.clear_tab_selection();
                                close_core.invoke_or_log(Command::TabCloseMultiple { tab_ids: sel });
                                return;
                            }
                        }
                        let force = close_core.model().peek().tab(tab_id).is_some_and(|t| t.closing);
                        close_core.invoke_or_log(Command::TabClose {
                            tab_id: Some(tab_id),
                            force,
                        });
                    })
                    .child(Icon::new("close").size(IconSize::Small).role(if close_hovered() {
                        ThemeRole::Text
                    } else {
                        ThemeRole::TextMuted
                    }))
                    .into_element()
            }
        });

        // The Glance's tab inside its parent's row: a 24px tile with its 14px favicon, 4px after the title
        // (`vertical-tabs.css`, nested `.tabbrowser-tab`).
        let glance_badge = glance_favicon.map(|(favicon_image, favicon)| {
            let chip_bg = match theme.scheme {
                ResolvedScheme::Dark => theme.rgba(ThemeRole::Text).with_alpha(0.15),
                ResolvedScheme::Light => theme.rgba(ThemeRole::Text).with_alpha(0.08),
            };
            rect()
                .a11y_role(AccessibilityRole::Status)
                .a11y_alt("Glance open")
                .width(Size::px(24.0))
                .height(Size::px(24.0))
                .margin(Gaps::new(0.0, 0.0, 0.0, 4.0))
                .corner_radius(CornerRadius::new_all(6.0))
                .background(chip_bg.to_color())
                .interactive(Interactive::No)
                .center()
                .child(TabFavicon::new(favicon_image, favicon).tile(14.0, 9.0, 3.5))
        });

        // PIN-02: Left-edge Reset Pin button with 15deg slanted divider when pinned tab drifted from its pinned URL.
        let reset_pin_button = pinned_drift_origin.as_ref().map(|origin| ResetPinButton {
            tab_id,
            origin_label: origin.clone(),
            key: DiffKey::from(&("reset-pin-url", tab_id.0)),
        });

        let drift_progress = drift_shift_anim.get().value().clamp(0.0, 1.0);
        let title_color = if visually_active {
            palette.text
        } else {
            palette.text_muted
        };
        let title_weight = if visually_active {
            FontWeight::MEDIUM
        } else {
            FontWeight::NORMAL
        };
        let center_el: Element = if is_renaming && let Some(state) = sidebar_state {
            InlineRenameField {
                draft: state.rename_draft,
                placeholder: "Tab title",
                on_commit: EventHandler::new({
                    let core = core.clone();
                    move |text: String| commit_rename(&core, state, RenameTarget::Tab(tab_id), text)
                }),
                on_cancel: EventHandler::new(move |_| {
                    state.cancel_rename();
                }),
                key: DiffKey::from(&("tab-rename", tab_id.0)),
            }
            .into_element()
        } else if let Some(origin) = &pinned_drift_origin {
            rect()
                .width(Size::flex(1.0))
                .height(Size::fill())
                .overflow(Overflow::Clip)
                .child(
                    FadeText::new(title.clone(), 12.5, title_weight, title_color)
                        .fade_px(18.0)
                        .y_offset(-5.5 * drift_progress),
                )
                .maybe_child((drift_progress > 0.05).then(|| {
                    rect()
                        .position(Position::new_absolute().left(0.0).right(0.0).bottom(2.0))
                        .opacity(drift_progress * 0.8)
                        .interactive(Interactive::No)
                        .child(
                            label()
                                .width(Size::fill())
                                .text(origin.clone())
                                .font_size(9.5)
                                .color(palette.text_muted)
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis),
                        )
                }))
                .into_element()
        } else {
            FadeText::new(title.clone(), 12.5, title_weight, title_color)
                .fade_px(18.0)
                .into_element()
        };

        let agent_badge = (!is_renaming && agent_driving_tab).then(|| {
            let accent = theme.color(ThemeRole::Accent);
            rect()
                .width(Size::px(14.0))
                .height(Size::px(14.0))
                .corner_radius(CornerRadius::new_all(999.0))
                .background(Color::from_argb(48, accent.r(), accent.g(), accent.b()))
                .border(Border::new().width(1.2).alignment(BorderAlignment::Inner).fill(accent))
                .center()
                // An agent is working in this tab: the agent icon's activity, not sparkles (those mark what an AI made).
                .child(
                    AnimatedIcon::new("agent")
                        .size(IconSize::Small)
                        .role(ThemeRole::Accent)
                        .active(true),
                )
        });

        let row_padding = Gaps::new(0.0, 5.0, 0.0, if reset_pin_button.is_some() { 3.0 } else { 8.0 });
        let row = rect()
            .child(
                crate::ui::kit::full_box(row_padding)
                    .interactive(Interactive::No)
                    .layer(crate::ui::kit::liquid::UNDER_CONTENT)
                    .maybe_child(active_plate_glass),
            )
            .a11y_id(a11y_id)
            .a11y_focusable(!is_renaming)
            .a11y_role(AccessibilityRole::Tab)
            .a11y_alt(title)
            .width(Size::fill())
            .height(Size::px(TAB_ROW_HEIGHT))
            .padding(Gaps::new(
                0.0,
                5.0,
                0.0,
                if reset_pin_button.is_some() { 3.0 } else { 8.0 },
            ))
            .spacing(if reset_pin_button.is_some() { 6.0 } else { 8.0 })
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .corner_radius(CornerRadius::new_all(TAB_ROW_RADIUS))
            .background(bg)
            .border(focus_border)
            .opacity(row_opacity)
            .scale(row_scale)
            .cursor(if is_renaming {
                CursorIcon::Text
            } else {
                CursorIcon::Pointer
            })
            .on_sized({
                let drag_ctx = drag_ctx.clone();
                let row_target = focus_target.clone();
                move |e: Event<SizedEventData>| {
                    if let Some(ref places) = row_places {
                        places.set_row(row_target.clone(), e.area);
                    }
                    row_height.set_if_modified(e.area.height().max(1.0));
                    if let Some(state) = sidebar_state {
                        state.set_tab_anchor(tab_id, crate::ui::chrome::menus::AnchorRect::from_area(e.area));
                    }
                    if let Some(ref dnd) = drag_ctx {
                        dnd.register_tab_row(
                            tab_id,
                            crate::ui::dnd::TabRowDropRect {
                                bounds: crate::ui::dnd::RectBounds::from_area(e.area),
                                space_id: tab_space_id,
                                drop_target,
                            },
                        );
                    }
                }
            })
            .on_pointer_over(move |e: Event<PointerEventData>| {
                hovered.set_if_modified(true);
                let local_y = e.element_location().y as f32;
                fb_enter(e);
                update_row_drag_hover(local_y);
            })
            .on_pointer_move(move |e: Event<PointerEventData>| {
                // Top/bottom 25% reorders before/after; middle 50% on an ungrouped tab immediately offers grouping
                // into a new folder. Split view is triggered only by dragging onto the page area.
                update_row_drag_hover(e.element_location().y as f32);
            })
            .on_pointer_out(move |e| {
                hovered.set_if_modified(false);
                // The close button unmounts with the row's hover and never sees its own pointer-out.
                close_hovered.set_if_modified(false);
                audio_hovered.set_if_modified(false);
                fb_leave(e);
                if let Some(state) = sidebar_state
                    && *state.group_merge_target.peek() == Some(tab_id)
                {
                    state.clear_group_merge();
                }
            })
            .on_pointer_down(on_pointer_down)
            .on_global_pointer_move(on_global_pointer_move)
            .on_global_pointer_up(on_global_pointer_up)
            .on_press(on_press)
            .on_mouse_down(on_mouse_down)
            .maybe_child(reset_pin_button)
            .child(favicon_tile)
            .child(center_el)
            .maybe_child(agent_badge)
            .maybe_child(glance_badge)
            .maybe_child(sharing_badge)
            .maybe_child(audio_button)
            .maybe_child(close_button)
            .maybe_child(explorer_hint_badge);

        let styled_row = match selected_shadow {
            Some(shadow) => row.shadow(shadow),
            None => row,
        };

        rect()
            .width(Size::fill())
            .padding(Gaps::new(0.0, 0.0, 0.0, self.indent))
            .maybe_child(is_drop_before.then_some(DropIndicatorBar { indent: 0.0 }))
            .child(
                KitTooltip::new(tooltip_label)
                    .enabled(tooltip_enabled)
                    .pointed(key_pointed)
                    .child(styled_row),
            )
            .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// PIN-01: Zen's morphing pinned tab reset/unload button (`—` `0deg` `12px` <-> `×` `±45deg` `15px` over `120ms`).
#[derive(Clone, PartialEq)]
struct PinnedResetCloseButton {
    tab_id: TabId,
    show_cross: bool,
    key: DiffKey,
}

impl KeyExt for PinnedResetCloseButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for PinnedResetCloseButton {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let palette = ChromePalette::for_theme(&theme);
        let mut hovered = use_state(|| false);

        // Morphs smoothly over 120ms between horizontal bar (0deg, 12px) and cross (±45deg, 15px).
        let morph = use_animation_with_dependencies(&self.show_cross, move |conf, cross| {
            conf.on_creation(OnCreation::Run);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *cross { (0.0, 1.0) } else { (1.0, 0.0) };
            AnimNum::new(from, to)
                .duration(motion::PINNED_CLOSE_MORPH)
                .ease(Ease::InOut)
                .function(Function::Quad)
        });

        let t = morph.get().value().clamp(0.0, 1.0);
        let angle_deg = 45.0 * t;
        let line_len = 12.0 + 3.0 * t;
        let stroke_color = if hovered() { palette.text } else { palette.text_muted };
        let tab_id = self.tab_id;
        let alt = if self.show_cross {
            "Close Pinned Tab"
        } else {
            "Unload / Reset Pinned Tab"
        };

        rect()
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt(alt)
            .width(Size::px(20.0))
            .height(Size::px(20.0))
            .corner_radius(CornerRadius::new_all(999.0))
            .background(if hovered() {
                palette.surface_pill
            } else {
                Color::TRANSPARENT
            })
            .center()
            .cursor(CursorIcon::Pointer)
            .on_pointer_over(move |_| hovered.set_if_modified(true))
            .on_pointer_out(move |_| hovered.set_if_modified(false))
            .on_pointer_down(|e: Event<PointerEventData>| e.stop_propagation())
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                core.invoke_or_log(Command::TabPinnedCloseAction { tab_id: Some(tab_id) });
            })
            .child(
                rect()
                    .width(Size::px(16.0))
                    .height(Size::px(16.0))
                    .interactive(Interactive::No)
                    .background(Fill::Callback(RenderCallback::new(move |ctx| {
                        let RenderTarget::Background { canvas, .. } = &mut ctx.target else {
                            return;
                        };
                        let cx = ctx.size.width * 0.5;
                        let cy = ctx.size.height * 0.5;
                        let mut paint = sk::Paint::default();
                        paint.set_anti_alias(true);
                        paint.set_style(sk::PaintStyle::Fill);
                        paint.set_color(sk::Color::from_argb(
                            stroke_color.a(),
                            stroke_color.r(),
                            stroke_color.g(),
                            stroke_color.b(),
                        ));

                        let draw_bar = |canvas: &sk::Canvas, deg: f32| {
                            canvas.save();
                            canvas.translate((cx, cy));
                            canvas.rotate(deg, None);
                            let rr = sk::RRect::new_rect_xy(
                                sk::Rect::from_xywh(-line_len * 0.5, -0.75, line_len, 1.5),
                                0.75,
                                0.75,
                            );
                            canvas.draw_rrect(rr, &paint);
                            canvas.restore();
                        };
                        draw_bar(canvas, angle_deg);
                        draw_bar(canvas, -angle_deg);
                    }))),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// PIN-02: Left-edge Reset Pin button with Zen's `2.5px` `15deg`-rotated slanted divider when a pinned tab has
/// navigated away from its original URL.
#[derive(Clone, PartialEq)]
struct ResetPinButton {
    tab_id: TabId,
    origin_label: String,
    key: DiffKey,
}

impl KeyExt for ResetPinButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ResetPinButton {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let palette = ChromePalette::for_theme(&theme);
        let mut hovered = use_state(|| false);
        let tab_id = self.tab_id;
        let is_hovered = hovered();
        let divider_color = match theme.scheme {
            ResolvedScheme::Dark => sk::Color::from_argb(if is_hovered { 0 } else { 77 }, 255, 255, 255),
            ResolvedScheme::Light => sk::Color::from_argb(if is_hovered { 0 } else { 77 }, 66, 61, 61),
        };

        KitTooltip::new(format!("Reset to {}", self.origin_label)).child(
            rect()
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt("Reset pinned tab URL")
                .width(Size::px(24.0))
                .height(Size::px(TAB_ROW_HEIGHT - 4.0))
                .padding(Gaps::new(0.0, 4.0, 0.0, 2.0))
                .corner_radius(CornerRadius::new(6.0, 0.0, 0.0, 6.0))
                .background(if is_hovered {
                    palette.surface_pill
                } else {
                    Color::TRANSPARENT
                })
                .center()
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(move |_| hovered.set_if_modified(true))
                .on_pointer_out(move |_| hovered.set_if_modified(false))
                .on_pointer_down(|e: Event<PointerEventData>| e.stop_propagation())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    core.invoke_or_log(Command::TabResetPin { tab_id: Some(tab_id) });
                })
                .background(Fill::Callback(RenderCallback::new(move |ctx| {
                    let RenderTarget::Background { canvas, .. } = &mut ctx.target else {
                        return;
                    };
                    if divider_color.a() == 0 {
                        return;
                    }
                    let cx = ctx.size.width - 2.0;
                    let cy = ctx.size.height * 0.5;
                    let mut paint = sk::Paint::default();
                    paint.set_anti_alias(true);
                    paint.set_style(sk::PaintStyle::Fill);
                    paint.set_color(divider_color);
                    canvas.save();
                    canvas.translate((cx, cy));
                    canvas.rotate(15.0, None);
                    let rr = sk::RRect::new_rect_xy(sk::Rect::from_xywh(-1.25, -7.0, 2.5, 14.0), 1.25, 1.25);
                    canvas.draw_rrect(rr, &paint);
                    canvas.restore();
                })))
                .child(Icon::new("reload").size(IconSize::Small).role(if is_hovered {
                    ThemeRole::Text
                } else {
                    ThemeRole::TextMuted
                })),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Inline text field mounted inside a tab, folder, or space row while renaming (Enter commits, Escape cancels).
///
/// Styled flush and borderless (`REN-05`) matching Zen's `#tab-label-input` (`vertical-tabs.css:1446-1456`).
#[derive(Clone, PartialEq)]
pub struct InlineRenameField {
    pub draft: State<String>,
    pub placeholder: &'static str,
    pub on_commit: EventHandler<String>,
    pub on_cancel: EventHandler<()>,
    pub key: DiffKey,
}

impl KeyExt for InlineRenameField {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for InlineRenameField {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let palette = ChromePalette::for_theme(&theme);
        let a11y_id = use_hook(AccessibilityId::new_unique);
        use_inline_rename_presence();

        let draft = self.draft;
        let on_commit_submit = self.on_commit.clone();
        let on_commit_key = self.on_commit.clone();
        let on_cancel_key = self.on_cancel.clone();
        let on_cancel_blur = self.on_cancel.clone();

        rect()
            .width(Size::flex(1.0))
            .height(Size::px(22.0))
            .background(Color::TRANSPARENT)
            .cross_align(Alignment::center())
            .on_pointer_down(|e: Event<PointerEventData>| e.stop_propagation())
            .on_press(|e: Event<PressEventData>| e.stop_propagation())
            .child(
                TextField::new(draft)
                    .a11y_id(a11y_id)
                    .auto_focus(true)
                    .select_all_on_open(true)
                    .placeholder(self.placeholder)
                    .width(Size::fill())
                    .color(palette.text)
                    .placeholder_color(palette.text_muted)
                    .padding(Gaps::new(0.0, 0.0, 0.0, 0.0))
                    .on_pre_key_down(move |e: Event<KeyboardEventData>| {
                        e.stop_propagation();
                        match &e.key {
                            Key::Named(NamedKey::Escape) => {
                                e.prevent_default();
                                on_cancel_key.call(());
                                false
                            }
                            Key::Named(NamedKey::Enter) => {
                                e.prevent_default();
                                on_commit_key.call(draft.peek().clone());
                                false
                            }
                            _ => true,
                        }
                    })
                    .on_submit(move |text: String| {
                        on_commit_submit.call(text);
                    })
                    .on_blur(move |_| {
                        on_cancel_blur.call(());
                    }),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Accent drop-target insertion line drawn where a dragged tab will land (`DND-07`: hollow circle + `2px` bar).
#[derive(Clone, Copy, PartialEq)]
pub struct DropIndicatorBar {
    pub indent: f32,
}

impl Component for DropIndicatorBar {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let accent = theme.color(ThemeRole::Accent);

        rect()
            .width(Size::fill())
            .height(Size::px(6.0))
            .padding(Gaps::new(0.0, 4.0, 0.0, 4.0 + self.indent))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .child(
                rect()
                    .width(Size::px(6.0))
                    .height(Size::px(6.0))
                    .corner_radius(CornerRadius::new_all(999.0))
                    .background(Color::TRANSPARENT)
                    .border(Border::new().width(2.0).alignment(BorderAlignment::Inner).fill(accent)),
            )
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .height(Size::px(2.0))
                    .corner_radius(CornerRadius::new_all(999.0))
                    .background(accent),
            )
    }
}

/// Vertical accent drop-target insertion bar between horizontal Essential tiles (`DND-07`).
#[derive(Clone, Copy, PartialEq)]
pub struct VerticalDropIndicatorBar {
    pub height: f32,
}

impl Component for VerticalDropIndicatorBar {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let accent = theme.color(ThemeRole::Accent);

        rect()
            .width(Size::px(6.0))
            .height(Size::px(self.height))
            .direction(Direction::Vertical)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .child(
                rect()
                    .width(Size::px(6.0))
                    .height(Size::px(6.0))
                    .corner_radius(CornerRadius::new_all(999.0))
                    .background(Color::TRANSPARENT)
                    .border(Border::new().width(2.0).alignment(BorderAlignment::Inner).fill(accent)),
            )
            .child(
                rect()
                    .width(Size::px(2.0))
                    .height(Size::flex(1.0))
                    .corner_radius(CornerRadius::new_all(999.0))
                    .background(accent),
            )
    }
}

/// Floating ghost pill shown while a tab drag reorder is in progress.
#[derive(Clone, PartialEq)]
pub struct DragGhostOverlay {
    pub drag: SidebarDragState,
    pub sidebar_width: f32,
}

impl Component for DragGhostOverlay {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let core = use_core();
        let palette = ChromePalette::for_theme(&theme);
        let sidebar_state = try_use_sidebar_state();
        let group_with = sidebar_state.and_then(|s| *s.group_merge_target.read());
        let chip_width = use_state(|| 160.0f32);
        let selected_count = sidebar_state
            .map(|s| {
                let list = s.selected_tabs.read();
                if list.len() > 1 && list.contains(&self.drag.tab_id) {
                    list.len()
                } else {
                    1
                }
            })
            .unwrap_or(1);

        let ghost_favicon = TabFavicon::new(self.drag.tab_favicon_image.clone(), self.drag.tab_favicon.clone());

        let ghost_width = (self.sidebar_width - 16.0).clamp(140.0, 220.0);
        let detached_window = sidebar_state.is_some_and(|s| *s.detached_out_of_bounds.read());

        if detached_window && !self.drag.is_preview {
            // DND-04: 200x130 tear-off detached window preview when pointer leaves window bounds.
            let card = surface_glass(12.0).child(
                rect()
                    .width(Size::px(200.0))
                    .height(Size::px(130.0))
                    .padding(Gaps::new_all(10.0))
                    .spacing(8.0)
                    .corner_radius(CornerRadius::new_all(10.0))
                    .child(
                        rect()
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(6.0)
                            .child(ghost_favicon.clone().tile(16.0, 11.5, 4.0))
                            .child(
                                label()
                                    .text(self.drag.tab_title.clone())
                                    .font_size(11.5)
                                    .font_weight(FontWeight::SEMI_BOLD)
                                    .color(palette.text)
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis),
                            ),
                    )
                    .child(
                        rect()
                            .width(Size::fill())
                            .height(Size::flex(1.0))
                            .corner_radius(CornerRadius::new_all(6.0))
                            .background(palette.surface_pill)
                            .center()
                            .child(label().text("New Window").font_size(11.0).color(palette.text_muted)),
                    ),
            );
            return rect()
                .position(
                    Position::new_global()
                        .left((self.drag.pointer_x - 100.0).max(4.0))
                        .top((self.drag.pointer_y - 24.0).max(4.0)),
                )
                .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
                .interactive(false)
                .child(card)
                .into_element();
        }

        let count_badge = (selected_count > 1).then(|| {
            rect()
                .min_width(Size::px(18.0))
                .height(Size::px(18.0))
                .padding(Gaps::new(0.0, 5.0, 0.0, 5.0))
                .corner_radius(CornerRadius::new_all(999.0))
                .background(theme.color(ThemeRole::Accent))
                .center()
                .child(
                    label()
                        .text(selected_count.to_string())
                        .font_size(10.5)
                        .font_weight(FontWeight::BOLD)
                        .color(theme.color(ThemeRole::TextOnAccent)),
                )
        });

        let pill = surface_glass(TAB_ROW_RADIUS).presence(0.94).child(
            rect()
                .width(Size::px(ghost_width))
                .height(Size::px(TAB_ROW_HEIGHT))
                .padding(Gaps::new(0.0, 8.0, 0.0, 8.0))
                .spacing(8.0)
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .corner_radius(CornerRadius::new_all(TAB_ROW_RADIUS))
                .child(ghost_favicon)
                .child(
                    label()
                        .text(self.drag.tab_title.clone())
                        .width(Size::flex(1.0))
                        .font_size(12.5)
                        .font_weight(FontWeight::MEDIUM)
                        .color(palette.text)
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis),
                )
                .maybe_child(count_badge),
        );

        // What releasing here will do, beside the dragged tab (to its right, or to its left where the window ends),
        // so a drop into a folder, a new group, or a split on the page never comes as a surprise. A solid chip in the
        // accent reads over any row.
        let intent = drop_intent(&self.drag, &core.model().read(), group_with);
        let window = *Platform::get().current_window().root_size.read();
        let window_w = if window.width > 1.0 { window.width } else { f32::MAX };
        let chip_w = *chip_width.read();
        let ghost_left = (self.drag.pointer_x - 24.0).clamp(4.0, (window_w - ghost_width - 4.0).max(4.0));
        let ghost_top = (self.drag.pointer_y - TAB_ROW_HEIGHT * 0.5).max(4.0);
        let right = ghost_left + ghost_width + DROP_CHIP_GAP;
        let chip_left = if right + chip_w <= window_w - 4.0 {
            right
        } else {
            (ghost_left - DROP_CHIP_GAP - chip_w).max(4.0)
        };
        let chip_top = ghost_top + (TAB_ROW_HEIGHT - DROP_CHIP_HEIGHT) / 2.0;
        let chip = intent.map(|(icon, text)| {
            DropIntentChip {
                icon,
                text: text.clone(),
                width: chip_width,
                key: DiffKey::None,
            }
            .key(format!("drop-intent:{icon}:{text}"))
        });

        if self.drag.is_preview {
            rect()
                .position(
                    Position::new_absolute()
                        .left(self.drag.pointer_x)
                        .top(self.drag.pointer_y),
                )
                .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
                .interactive(false)
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(DROP_CHIP_GAP)
                .child(pill)
                .maybe_child(chip)
                .into_element()
        } else {
            rect()
                .interactive(false)
                .child(
                    rect()
                        .position(Position::new_global().left(ghost_left).top(ghost_top))
                        .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
                        .interactive(false)
                        .child(pill),
                )
                .maybe_child(chip.map(|chip| {
                    rect()
                        .position(Position::new_global().left(chip_left).top(chip_top))
                        .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
                        .interactive(false)
                        .child(chip)
                }))
                .into_element()
        }
    }
}

/// Outcome of hovering a dragged tab over a sidebar tab row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TabRowDropHit {
    Move(TabMoveTarget),
    GroupWith(TabId),
}

fn next_move_target(target: TabMoveTarget) -> TabMoveTarget {
    match target {
        TabMoveTarget::Normal { space_id, index } => TabMoveTarget::Normal {
            space_id,
            index: index + 1,
        },
        TabMoveTarget::Pinned { space_id, index } => TabMoveTarget::Pinned {
            space_id,
            index: index + 1,
        },
        TabMoveTarget::Folder { folder_id, index } => TabMoveTarget::Folder {
            folder_id,
            index: index + 1,
        },
        TabMoveTarget::Essential { index } => TabMoveTarget::Essential { index: index + 1 },
    }
}

/// Resolves vertical pointer fraction `rel` (`0.0..=1.0`) over a tab row:
/// - For ungrouped non-essential tabs: top 25% inserts before, middle 50% immediately groups both tabs into a new
///   folder, bottom 25% inserts after.
/// - For tabs already in a folder (or essentials): top/bottom 50% reorders before/after in that container.
fn resolve_tab_row_drop_hit(
    rel: f32,
    tab_id: TabId,
    tab_kind: TabKind,
    in_folder: bool,
    drop_target: TabMoveTarget,
) -> TabRowDropHit {
    if !in_folder && tab_kind != TabKind::Essential && (0.25..=0.75).contains(&rel) {
        return TabRowDropHit::GroupWith(tab_id);
    }
    let after = if !in_folder && tab_kind != TabKind::Essential {
        rel > 0.75
    } else {
        rel >= 0.5
    };
    if after {
        TabRowDropHit::Move(next_move_target(drop_target))
    } else {
        TabRowDropHit::Move(drop_target)
    }
}

/// Px between the dragged tab and the label of what dropping it does.
const DROP_CHIP_GAP: f32 = 8.0;
/// The drop label's height.
const DROP_CHIP_HEIGHT: f32 = 26.0;

/// The label of what dropping a dragged tab does: a solid accent chip that pops in on glass's spring each time the
/// outcome changes (it's keyed by it), and reports its width so it can flip to the dragged tab's other side.
#[derive(Clone, PartialEq)]
struct DropIntentChip {
    icon: &'static str,
    text: String,
    width: State<f32>,
    key: DiffKey,
}

impl KeyExt for DropIntentChip {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for DropIntentChip {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let reduce_motion = crate::ui::liquid_glass::appearance::use_glass_appearance().reduce_motion;
        let mut pop = crate::ui::liquid_glass::spring::use_spring_spec(
            if reduce_motion { 1.0 } else { 0.85 },
            crate::ui::liquid_glass::motion::tokens::MORPH_OPEN,
        );
        if pop.peek().target != 1.0 {
            pop.set(1.0, reduce_motion, None);
        }
        let mut width = self.width;
        rect()
            .height(Size::px(DROP_CHIP_HEIGHT))
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .spacing(6.0)
            .padding(Gaps::new(0.0, 11.0, 0.0, 9.0))
            .corner_radius(CornerRadius::new_all(999.0))
            .background(theme.color(ThemeRole::Accent))
            .shadow(Shadow::new().y(3.0).blur(10.0).color(Color::from_argb(70, 0, 0, 0)))
            .scale(pop.value())
            .on_sized(move |e: Event<SizedEventData>| {
                width.set_if_modified(e.area.width());
            })
            .child(Icon::new(self.icon).size(IconSize::Small).role(ThemeRole::TextOnAccent))
            .child(
                label()
                    .text(self.text.clone())
                    .font_size(12.0)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .color(theme.color(ThemeRole::TextOnAccent))
                    .max_lines(1)
                    .max_width(Size::px(260.0))
                    .text_overflow(TextOverflow::Ellipsis),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// What releasing a dragged tab does now, as an icon and a few words, in the order the drop handler decides it: a
/// split on the page, grouping with the tab it's over into a new folder, then the move its target makes.
fn drop_intent(
    drag: &SidebarDragState,
    model: &zendia_browser_core::model::BrowserModel,
    group_with: Option<TabId>,
) -> Option<(&'static str, String)> {
    let short = |title: String| {
        let mut chars = title.chars();
        let head: String = chars.by_ref().take(28).collect();
        if chars.next().is_some() {
            format!("{head}…")
        } else {
            head
        }
    };
    if let Some((target, prompt_id)) = drag.panel_drop.as_ref() {
        use zendia_browser_core::dnd::DropAskTarget;
        let where_to = match target {
            DropAskTarget::Agent => "the agent".to_string(),
            DropAskTarget::WebChat { all: true, .. } => "every chat site".to_string(),
            DropAskTarget::WebChat { site_id, .. } => site_id
                .as_ref()
                .and_then(|id| model.chat_sites.iter().find(|s| &s.id == id))
                .or_else(|| model.active_chat_site())
                .map(|s| s.name.clone())
                .unwrap_or_else(|| "web chat".to_string()),
        };
        return Some(match prompt_id {
            Some(id) => {
                let label = zendia_browser_core::webchat::builtin_prompts()
                    .into_iter()
                    .find(|p| &p.id == id)
                    .map(|p| {
                        let lang = model
                            .webchat_recent_languages
                            .first()
                            .map(String::as_str)
                            .unwrap_or("en");
                        p.label_for(&zendia_browser_core::webchat::language_name(lang))
                    })
                    .unwrap_or_else(|| "Ask".to_string());
                ("sparkles", format!("{label} with {where_to}"))
            }
            None if *target == DropAskTarget::Agent => ("agent", "Mention in the agent".to_string()),
            None => ("attach", format!("Add the page to {where_to}")),
        });
    }
    if let Some(page_drop) = drag.page_drop {
        use zendia_browser_core::split::DropZone;
        let side = match page_drop.zone {
            DropZone::Left => "left",
            DropZone::Right => "right",
            DropZone::Top => "top",
            DropZone::Bottom => "bottom",
        };
        return Some(("split", format!("Split view, on the {side}")));
    }
    if let Some(other) = group_with.filter(|other| *other != drag.tab_id) {
        let title = model.tab(other).map(|t| t.display_title()).unwrap_or_default();
        return Some(("folder", format!("Group with {}", short(title))));
    }
    let dragged = model.tab(drag.tab_id)?;
    // Over nothing that takes it (away from the list, the page and the panels): letting go puts it back.
    let Some(target) = drag.target else {
        return Some(("close", "Release to cancel \u{00b7} Esc".to_string()));
    };
    let intent = match target {
        TabMoveTarget::Folder { folder_id, .. } => {
            if dragged.folder_id == Some(folder_id) {
                ("move", "Move here".to_string())
            } else {
                let name = model.folder(folder_id).map(|f| f.name.clone()).unwrap_or_default();
                ("folder", format!("Move to {}", short(name)))
            }
        }
        TabMoveTarget::Essential { .. } if dragged.kind != TabKind::Essential => {
            ("add-to-essentials", "Add to Essentials".to_string())
        }
        TabMoveTarget::Normal { .. } | TabMoveTarget::Pinned { .. } if dragged.kind == TabKind::Essential => {
            ("remove-from-essentials", "Remove from Essentials".to_string())
        }
        TabMoveTarget::Pinned { .. } if dragged.kind != TabKind::Pinned => ("pin", "Pin".to_string()),
        TabMoveTarget::Normal { .. } if dragged.kind == TabKind::Pinned => ("unpin", "Unpin".to_string()),
        TabMoveTarget::Normal { .. } if dragged.folder_id.is_some() => ("move", "Move out of the folder".to_string()),
        _ => ("move", "Move here".to_string()),
    };
    Some(intent)
}

/// `+ New Tab` row rendered directly below the pinned separator.
#[derive(Clone, PartialEq)]
pub struct NewTabRow {
    pub collapsed: bool,
    pub floating: bool,
}

impl Component for NewTabRow {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let palette = ChromePalette::for_theme(&theme);
        let address_bar_state = try_use_address_bar_state();
        let drag_ctx = crate::ui::dnd::try_use_drag_context();
        let mut hovered = use_state(|| false);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let (active_space_id, normal_count) = {
            let model = core.model().read();
            let sid = model.active_space.unwrap_or(zendia_browser_core::model::SpaceId(1));
            let count = model.normal_tabs_in_space(sid).len();
            (sid, count)
        };

        let in_urlbar = address_bar_state.is_some_and(|s| s.is_new_tab_open());
        let bg = if in_urlbar {
            palette.tab_selected_bg
        } else if hovered() {
            palette.tab_hover_bg
        } else {
            Color::TRANSPARENT
        };
        let fg_role = if in_urlbar {
            ThemeRole::Text
        } else {
            ThemeRole::TextMuted
        };
        let label_color = if in_urlbar { palette.text } else { palette.text_muted };

        let focus_border = if focus() == Focus::Keyboard {
            Border::new()
                .width(1.5)
                .alignment(BorderAlignment::Inner)
                .fill(theme.color(ThemeRole::FocusRing))
        } else {
            Border::new().width(0.0).fill(Color::TRANSPARENT)
        };

        let on_press = move |_: Event<PressEventData>| {
            core.invoke_or_log(Command::TabNew {
                url: None,
                after: None,
                activate: true,
            });
        };

        if self.collapsed {
            let btn = rect()
                .a11y_id(a11y_id)
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt("New Tab")
                .width(Size::px(38.0))
                .height(Size::px(TAB_ROW_HEIGHT))
                .corner_radius(CornerRadius::new_all(if self.floating {
                    999.0
                } else {
                    TAB_ROW_RADIUS
                }))
                .background(bg)
                .border(focus_border)
                .center()
                .cursor(CursorIcon::Pointer)
                .on_sized({
                    let drag_ctx = drag_ctx.clone();
                    move |e: Event<SizedEventData>| {
                        if let Some(ref dnd) = drag_ctx {
                            dnd.register_new_tab_row(
                                crate::ui::dnd::RectBounds::from_area(e.area),
                                active_space_id,
                                normal_count,
                            );
                        }
                    }
                })
                .on_pointer_over(move |_| hovered.set_if_modified(true))
                .on_pointer_out(move |_| hovered.set_if_modified(false))
                .on_press(on_press)
                .child(Icon::new("add").size(IconSize::Regular).role(fg_role));
            rect()
                .width(Size::fill())
                .center()
                .padding(Gaps::new(2.0, 0.0, 2.0, 0.0))
                .child(KitTooltip::new("New Tab").beside(true).child(btn))
        } else {
            rect()
                .a11y_id(a11y_id)
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt("New Tab")
                .width(Size::fill())
                .height(Size::px(TAB_ROW_HEIGHT))
                .padding(Gaps::new(0.0, 8.0, 0.0, 8.0))
                .spacing(9.0)
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .corner_radius(CornerRadius::new_all(TAB_ROW_RADIUS))
                .background(bg)
                .border(focus_border)
                .cursor(CursorIcon::Pointer)
                .on_sized({
                    let drag_ctx = drag_ctx.clone();
                    move |e: Event<SizedEventData>| {
                        if let Some(ref dnd) = drag_ctx {
                            dnd.register_new_tab_row(
                                crate::ui::dnd::RectBounds::from_area(e.area),
                                active_space_id,
                                normal_count,
                            );
                        }
                    }
                })
                .on_pointer_over(move |_| hovered.set_if_modified(true))
                .on_pointer_out(move |_| hovered.set_if_modified(false))
                .on_press(on_press)
                .child(Icon::new("add").size(IconSize::Regular).role(fg_role))
                .child(
                    label()
                        .text("New Tab")
                        .font_size(12.5)
                        .font_weight(if in_urlbar {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .color(label_color)
                        .max_lines(1),
                )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zendia_browser_core::model::{FolderId, SpaceId};

    #[test]
    fn tab_row_drop_hit_groups_in_middle_and_reorders_at_edges() {
        let base = TabMoveTarget::Normal {
            space_id: Some(SpaceId(1)),
            index: 2,
        };
        assert_eq!(
            resolve_tab_row_drop_hit(0.10, TabId(5), TabKind::Normal, false, base),
            TabRowDropHit::Move(base)
        );
        assert_eq!(
            resolve_tab_row_drop_hit(0.50, TabId(5), TabKind::Normal, false, base),
            TabRowDropHit::GroupWith(TabId(5))
        );
        assert_eq!(
            resolve_tab_row_drop_hit(0.90, TabId(5), TabKind::Normal, false, base),
            TabRowDropHit::Move(TabMoveTarget::Normal {
                space_id: Some(SpaceId(1)),
                index: 3,
            })
        );

        // Tabs already inside a folder only reorder within that folder (top/bottom 50%).
        let folder_base = TabMoveTarget::Folder {
            folder_id: FolderId(1),
            index: 1,
        };
        assert_eq!(
            resolve_tab_row_drop_hit(0.45, TabId(6), TabKind::Normal, true, folder_base),
            TabRowDropHit::Move(folder_base)
        );
        assert_eq!(
            resolve_tab_row_drop_hit(0.55, TabId(6), TabKind::Normal, true, folder_base),
            TabRowDropHit::Move(TabMoveTarget::Folder {
                folder_id: FolderId(1),
                index: 2,
            })
        );
    }
}
