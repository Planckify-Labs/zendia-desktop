/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Top-level window shell: space gradient backdrop, optional top toolbar, sidebar frame, resize handle, and rounded
//! inset page card.
//!
//! In compact mode the page card fills the window and the sidebar and top toolbar hide. Moving the pointer to the
//! window edge where they live slides them out over the page with Zen's 0.25 s spring; they slide back after Zen's
//! keep-hover delay (`150 ms` sidebar, `1000 ms` outside-window leave fallback) with a non-overshooting `150 ms` hide
//! transition, unless pinned out (`layout.compact_reveal_sidebar`), flashing on tab switch (`800 ms`), or kept open by
//! an active popup, rename, drag, or focused location bar.

use crate::ui::agent::{AgentPageControlGlow, AgentPanel, AgentsPanel};
use crate::ui::chrome::address_bar::try_use_address_bar_state;
use crate::ui::chrome::layout::{
    BackdropEndpoints, ChromePalette, ELEMENT_SEPARATION, FLOATING_SIDEBAR_COLLAPSED_WIDTH,
    FLOATING_SIDEBAR_ISLAND_GAP, FLOATING_TOP_BAR_HEIGHT, FLOATING_TOP_BAR_SIDE_INSET, FLOATING_TOP_BAR_TOP_INSET,
    PAGE_CARD_RADIUS, RESIZE_HANDLE_WIDTH, SPACE_GRADIENT_CROSSFADE, TOP_TOOLBAR_HEIGHT, ToolbarSlots,
    page_card_margins, private_window_backdrop_endpoints, window_backdrop_endpoints_for_appearance,
    window_backdrop_extra_stops,
};
use crate::ui::chrome::menus::try_use_menu_state;
use crate::ui::chrome::notification_toasts::WebNotificationHost;
use crate::ui::chrome::sidebar::{FloatingSidebar, SidebarFrame, SidebarResizeHandle, try_use_sidebar_state};
use crate::ui::chrome::toasts::ToastHost;
use crate::ui::chrome::toolbar::{FloatingTopBar, TopToolbar, WindowControls, floating_bar_glass};
use crate::ui::core_view::use_core;
use crate::ui::extensions::ExtensionInstallCard;
use crate::ui::library::{LIBRARY_SLIDE_DURATION, Library, try_use_library_state};
use crate::ui::liquid_glass::{
    Corners, GlassTokens, WindowGlass, motion as liquid_motion, spring::use_spring_spec, spring::use_transition,
    use_glass_appearance, window_glass_alpha, window_pane_alpha,
};
use crate::ui::page::{FullscreenNoticeLayer, LoadBarGap, PageLoadBar};
use crate::ui::panels::auto_hide::{is_page_click, panel_is_busy};
use crate::ui::panels::{
    DockClosedPill, DockFrame, SPLIT_GAP, SlideGutter, active_agent_accent, build_dock_slide_handles,
    resolve_open_dock_panels, try_use_dock_state,
};
use crate::ui::spaces::{SpaceSwipeMode, SpaceTextureOverlay, try_use_space_editing_state};
use crate::ui::theme::ink::RawThemeScope;
use crate::ui::theme::{CHROME_OVERLAY_LEVEL, ResolvedScheme, Rgba, ThemeRole, motion};
use crate::ui::vim::statusline::try_use_vim_statusline_state;
use crate::ui::webchat::WebChatPanel;
use freya::animation::*;
use freya::prelude::*;
use std::time::Duration;
use zendia_browser_core::agent::{AGENT_PANEL_ID, AGENTS_PANEL_ID};
use zendia_browser_core::commands::Command;
use zendia_browser_core::contributions::{SidePanelId, SidePanelLayout, SidePanelSide};
use zendia_browser_core::input_state::VimWindowColour;
use zendia_browser_core::model::{ConversationStatus, InputMode, SidebarSide, SpaceId, TabId};
use zendia_browser_core::shell_layout::effective_sidebar_width_for_window;
use zendia_browser_core::webchat::WEBCHAT_PANEL_ID;

/// How close to the window edge the pointer must come to slide hidden chrome out.
const COMPACT_EDGE: f32 = 8.0;
/// How far past the revealed chrome the pointer may stray before it slides back.
const COMPACT_SLACK: f32 = 24.0;
/// Hover delay before revealing hidden top-edge window controls in Single + Left mode (`vertical-tabs-topbar.inc.css:19`).
const TOP_WINDOW_CONTROLS_DELAY: Duration = Duration::from_millis(200);
/// Overlay level for compact floating chrome: sits above dock panels (`DOCK_OVERLAY_LEVEL = 1`) and below popups
/// (`POPUP_OVERLAY_LEVEL = 3`) (`XIX-02`).
const COMPACT_CHROME_OVERLAY_LEVEL: u8 = CHROME_OVERLAY_LEVEL;

/// Composes Zendia's complete browser window shell around a caller-supplied page element (real [`PageStage`] in the
/// live window, or a placeholder card in the UI gallery).
#[derive(Clone, PartialEq)]
pub struct WindowShell {
    location: State<String>,
    location_a11y_id: AccessibilityId,
    page: Element,
    interactive_window_controls: bool,
    pin_fullscreen_notice: Option<bool>,
    pin_toolbar_revealed: Option<bool>,
    key: DiffKey,
}

impl KeyExt for WindowShell {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl WindowShell {
    pub fn new(location: State<String>, location_a11y_id: AccessibilityId, page: impl IntoElement) -> Self {
        Self {
            location,
            location_a11y_id,
            page: page.into_element(),
            interactive_window_controls: true,
            pin_fullscreen_notice: None,
            pin_toolbar_revealed: None,
            key: DiffKey::None,
        }
    }

    /// Pins the compact floating top bar reveal state for deterministic UI gallery previews.
    pub fn pin_toolbar_revealed(mut self, revealed: bool) -> Self {
        self.pin_toolbar_revealed = Some(revealed);
        self
    }

    /// Disables OS window minimize/maximize/close actions (used when previewing the shell inside `zendia-gallery`).
    pub fn interactive_window_controls(mut self, interactive: bool) -> Self {
        self.interactive_window_controls = interactive;
        self
    }

    /// Pins the DOM fullscreen / pointer lock notice visibility for deterministic UI gallery previews.
    pub fn pin_fullscreen_notice(mut self, visible: bool) -> Self {
        self.pin_fullscreen_notice = Some(visible);
        self
    }
}

impl Component for WindowShell {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        // The theme as the user set it: this shell provides the window's ink surface, and a component sees what it
        // provides itself, so reading the adapted theme here would let the window's glass chase its own ink.
        let theme = crate::ui::theme::ink::use_raw_theme();
        let palette = ChromePalette::for_scheme(theme.scheme);
        let is_resizing = use_state(|| false);
        let sidebar_state = try_use_sidebar_state();
        let menu_state = try_use_menu_state();
        let address_bar_state = try_use_address_bar_state();
        let space_editing = try_use_space_editing_state();
        let dock_state = try_use_dock_state();
        let library_state = try_use_library_state();
        let drag_ctx = crate::ui::dnd::try_use_drag_context();
        let page_ctx = try_consume_context::<crate::ui::page::surface_store::PageSurfaceContext>();
        let library_open = library_state.is_some_and(|state| state.is_open());
        let library_pinned_progress = library_state.and_then(|state| *state.pinned_progress.read());
        let library_slide = use_animation_with_dependencies(&library_open, move |conf, open| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *open { (0.0, 1.0) } else { (1.0, 0.0) };
            AnimNum::new(from, to)
                .duration(LIBRARY_SLIDE_DURATION)
                .ease(Ease::Out)
                .function(motion::spring_fn())
        });
        let library_progress = library_pinned_progress
            .unwrap_or_else(|| library_slide.get().value().clamp(0.0, 1.02))
            .clamp(0.0, 1.02);
        let statusline_state = try_use_vim_statusline_state();
        let mut shell_area = use_state(|| (0.0f32, 0.0f32, 0.0f32, 0.0f32));
        let mut stage_width = use_state(|| 1120.0f32);
        // Where the primary button went down on the page, while it is held.
        let mut page_press = use_state(|| None::<(f32, f32)>);
        let mut toolbar_revealed = use_state(|| false);
        let mut toolbar_hide_seq = use_state(|| 0u64);
        let mut last_compact_mode = use_state(|| false);
        let mut last_browser_fs = use_state(|| false);
        let mut last_pointer_in_sidebar = use_state(|| false);
        // A sidebar tab drag that has left the floating sidebar: it slides away, so what it covered can take the drop.
        let mut tab_drag_away = use_state(|| false);
        let mut last_active_tab = use_state(|| None::<TabId>);
        let mut top_controls_revealed = use_state(|| false);
        let mut top_controls_seq = use_state(|| 0u64);
        let load_bar_gap = LoadBarGap::provide();

        let library_inserting = crate::ui::vim::statusline::current_library_inserting();
        let (
            layout,
            settings,
            fullscreen,
            active_tab_id,
            active_in_split,
            glance_open,
            active_space,
            active_appearance,
            swipe_target_space,
            swipe_target_appearance,
            toolbar_items,
            vim_mode_enabled,
            raw_input_mode,
            toolbar_from_sidebar,
            input_mode,
            resolved_panels,
            agent_accent,
            agent_driving_active,
            is_private_window,
            vim_window_colour,
        ) = {
            use crate::ui::core_view::SliceMask;
            let model = core.read_slices(
                SliceMask::TABS
                    | SliceMask::SPACES
                    | SliceMask::LAYOUT
                    | SliceMask::SETTINGS
                    | SliceMask::VIM
                    | SliceMask::PANELS,
            );
            let cur_stage_w = *stage_width.read();
            let resolved_panels = dock_state
                .map(|ds| resolve_open_dock_panels(&model, ds, cur_stage_w))
                .unwrap_or_default();
            let accent = active_agent_accent(&model, &theme);
            let active_space = model.active_space().cloned();
            let active_app = active_space
                .as_ref()
                .and_then(|s| model.space_appearances.get(&s.id).cloned());
            let swipe_target_id = space_editing.and_then(|se| {
                let sw = se.swipe.read();
                (sw.mode == SpaceSwipeMode::SwitchSpace)
                    .then_some(sw.target_space_id)
                    .flatten()
            });
            let swipe_target_space = swipe_target_id.and_then(|id| model.space(id).cloned());
            let swipe_target_app = swipe_target_id.and_then(|id| model.space_appearances.get(&id).cloned());
            let active_in_split = model.active_split_group().is_some();
            let agent_driving_active = model.active_tab.is_some_and(|tab_id| {
                model.driving_tabs.contains_key(&tab_id)
                    || model
                        .conversations
                        .iter()
                        .any(|conv| conv.tab_id == Some(tab_id) && conv.status == ConversationStatus::Working)
            });
            (
                model.layout.clone(),
                model.settings.clone(),
                model.fullscreen.clone(),
                model.active_tab,
                active_in_split,
                model.glance.is_some(),
                active_space,
                active_app,
                swipe_target_space,
                swipe_target_app,
                model.toolbar_items_here(),
                model.vim_mode_enabled,
                model.input_mode,
                model.focus.toolbar_from_sidebar,
                crate::ui::vim::statusline::effective_statusline_mode_with_library(
                    model.input_mode,
                    model.focus.selection.is_empty(),
                    library_inserting,
                ),
                resolved_panels,
                accent,
                agent_driving_active,
                model.is_private_window(),
                model.statusline.window_colour,
            )
        };

        let dom_fs = fullscreen.is_dom_fullscreen();
        let browser_fs = fullscreen.is_browser_fullscreen_only();
        let fs_autohide = browser_fs && settings.fullscreen_autohide;

        if *last_browser_fs.peek() != browser_fs {
            last_browser_fs.set(browser_fs);
            if !browser_fs && !layout.compact_mode {
                toolbar_revealed.set_if_modified(false);
                if let Some(state) = sidebar_state {
                    let mut revealed = state.compact_revealed;
                    revealed.set_if_modified(false);
                }
            }
        }

        // Keep the vim statusline clear of any floating/sliding side panel on its resting corner edge.
        if let Some(sl) = statusline_state {
            let statusline_on_right = layout.sidebar_side == SidebarSide::Left;
            let clearance = resolved_panels
                .iter()
                .filter(|p| {
                    let panel_on_right = p.prefs.side == SidePanelSide::Right;
                    panel_on_right == statusline_on_right
                })
                .map(|p| p.overlay_clearance())
                .fold(0.0, f32::max);
            sl.set_side_panel_clearance(clearance);
        }

        // Clear stale compact-mode transient flags whenever compact mode turns off (XCM-07 / XIX-05). When it turns on
        // with the pointer over the sidebar, ignore hover only while the sidebar collapses, as the fork does (XCM-04).
        if *last_compact_mode.peek() != layout.compact_mode {
            last_compact_mode.set(layout.compact_mode);
            if !layout.compact_mode {
                toolbar_revealed.set_if_modified(false);
                if let Some(state) = sidebar_state {
                    let mut revealed = state.compact_revealed;
                    revealed.set_if_modified(false);
                    let mut pinned = state.compact_pinned;
                    pinned.set_if_modified(false);
                    let mut flash = state.compact_flash;
                    flash.set_if_modified(false);
                    let mut ignore = state.compact_ignore_next_hover;
                    ignore.set_if_modified(false);
                }
            } else if *last_pointer_in_sidebar.peek()
                && let Some(state) = sidebar_state
            {
                let mut ignore = state.compact_ignore_next_hover;
                ignore.set_if_modified(true);
                spawn(async move {
                    timer(motion::COMPACT_MODE_MARGIN).await;
                    ignore.set_if_modified(false);
                });
            }
        }

        // Compact mode tab-switch flash (CM-01 / XCM-06): flash sidebar for 800ms on tab switch when enabled,
        // suppressed during split view or Glance.
        if *last_active_tab.peek() != active_tab_id {
            let had_prev = last_active_tab.peek().is_some();
            last_active_tab.set(active_tab_id);
            if had_prev
                && layout.compact_hides_sidebar()
                && settings.compact_toolbar_flash_popup
                && !active_in_split
                && !glance_open
                && let Some(state) = sidebar_state
            {
                let mut flash = state.compact_flash;
                let mut seq_state = state.compact_flash_seq;
                let seq = seq_state.peek().wrapping_add(1);
                seq_state.set(seq);
                flash.set_if_modified(true);
                spawn(async move {
                    timer(motion::COMPACT_FLASH_DURATION).await;
                    if *seq_state.peek() == seq {
                        flash.set_if_modified(false);
                    }
                });
            }
        }

        let draft_appearance = space_editing.and_then(|se| se.active_draft_appearance());
        let effective_appearance = draft_appearance.as_ref().or(active_appearance.as_ref());
        let space_opacity = effective_appearance
            .map(|a| a.opacity)
            .or_else(|| active_space.as_ref().map(|s| s.gradient.opacity))
            .unwrap_or(zendia_browser_core::space_appearance::DEFAULT_GRADIENT_OPACITY);

        // The window is glass over the desktop (`liquid_glass::window`): its backdrop gradient becomes the glass's
        // tint, at the alpha the person's transparency setting gives it, over the compositor's blur. The gradient is
        // the space's with vim mode off, and with vim mode on the mode's colour, the one its indicator (the statusline
        // mascot) shows, so a mode change recolours the glass. Settings can leave it the space's in vim mode too, and
        // whoever picks a colour for a space sees that one meanwhile.
        let by_mode = vim_mode_enabled
            && vim_window_colour == VimWindowColour::Mode
            && !space_editing.is_some_and(|spaces| spaces.picks_colour());
        let window_glass = window_glass_enabled();
        let glass_tokens = match theme.scheme {
            ResolvedScheme::Dark => GlassTokens::DARK,
            ResolvedScheme::Light => GlassTokens::LIGHT,
        };
        let glass_appearance = use_glass_appearance();
        let glass_alpha = window_glass_alpha(&glass_tokens, &glass_appearance);
        let pane_alpha = window_pane_alpha(&glass_appearance);
        let glassy = |endpoints: BackdropEndpoints| {
            if window_glass {
                BackdropEndpoints {
                    start: endpoints.start.with_alpha(glass_alpha),
                    end: endpoints.end.with_alpha(glass_alpha),
                    ..endpoints
                }
            } else {
                endpoints
            }
        };

        let base_target_endpoints = if by_mode && window_glass {
            glassy(crate::ui::vim::statusline::vim_mode_glass_endpoints(
                input_mode,
                theme.scheme,
            ))
        } else if by_mode {
            crate::ui::vim::statusline::vim_mode_backdrop_endpoints_with_opacity(
                input_mode,
                theme.scheme,
                space_opacity,
            )
        } else if is_private_window {
            glassy(private_window_backdrop_endpoints(theme.scheme))
        } else {
            glassy(window_backdrop_endpoints_for_appearance(
                active_space.as_ref(),
                effective_appearance,
                theme.scheme,
            ))
        };
        let target_endpoints = if let (Some(se), Some(target_sp)) = (space_editing, swipe_target_space.as_ref()) {
            let sw = se.swipe.read();
            let blend = (sw.offset_x.abs() / layout.effective_sidebar_width().max(120.0)).clamp(0.0, 1.0);
            let neighbor = glassy(window_backdrop_endpoints_for_appearance(
                Some(target_sp),
                swipe_target_appearance.as_ref(),
                theme.scheme,
            ));
            base_target_endpoints.lerp(&neighbor, blend)
        } else {
            base_target_endpoints
        };
        let gradient_key: (Option<SpaceId>, ResolvedScheme, Option<InputMode>, bool) = (
            active_space.as_ref().map(|s| s.id),
            theme.scheme,
            by_mode.then_some(input_mode),
            is_private_window,
        );

        let mut from_endpoints = use_state(|| target_endpoints);
        let mut to_endpoints = use_state(|| target_endpoints);
        let mut last_gradient_key = use_state(|| gradient_key);

        if *last_gradient_key.peek() != gradient_key {
            let prev = *to_endpoints.peek();
            from_endpoints.set(prev);
            to_endpoints.set(target_endpoints);
            last_gradient_key.set(gradient_key);
        } else if *to_endpoints.peek() != target_endpoints {
            // Live appearance edits or mid-swipe blending update immediately without restarting a space crossfade.
            from_endpoints.set(target_endpoints);
            to_endpoints.set(target_endpoints);
        }

        let texture_overlay = effective_appearance.and_then(|app| {
            (app.texture_amount > 0.005 && app.texture_kind != zendia_browser_core::space_appearance::TextureKind::None)
                .then_some(SpaceTextureOverlay {
                    kind: app.texture_kind,
                    amount: app.texture_amount,
                })
        });

        let crossfade_duration = if by_mode {
            motion::VIM_MODE_TINT
        } else {
            SPACE_GRADIENT_CROSSFADE
        };
        let crossfade = use_animation_with_dependencies(&gradient_key, move |conf, _| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            AnimNum::new(0.0, 1.0)
                .duration(crossfade_duration)
                .ease(Ease::Out)
                .function(motion::ease_out_fn())
        });

        let compact_sidebar = !dom_fs && (layout.compact_hides_sidebar() || fs_autohide);
        let compact_toolbar = !dom_fs && (layout.compact_hides_toolbar() || fs_autohide) && layout.has_top_toolbar();
        let compact_single_top_bar =
            !dom_fs && (layout.has_compact_top_bar() || (fs_autohide && !layout.has_top_toolbar()));
        let has_collapsible_top_bar = compact_toolbar || compact_single_top_bar;
        let animate_sidebar = settings.compact_animate_sidebar;

        // Read keep-open conditions across popups, menus, rename, drag, space editors, and URL bar (CM-02 / XCM-03).
        let menu_open = menu_state.is_some_and(|m| m.has_open_overlay());
        let app_or_ext_menu_open =
            menu_state.is_some_and(|m| *m.app_menu_open.read() || *m.extensions_menu_open.read());
        let create_new_open = menu_state.is_some_and(|m| *m.create_new_open.read());
        let context_menu_open = menu_state.is_some_and(|m| m.context_menu.read().is_some());
        let address_bar_open = address_bar_state.is_some_and(|a| *a.open.read());
        let site_panel_open = address_bar_state.is_some_and(|a| *a.site_panel_open.read());
        let extension_popup_open =
            crate::ui::extensions::try_use_extension_popup_state().is_some_and(|p| p.open.read().is_some());
        let space_editor_open = space_editing.is_some_and(|se| {
            *se.create_form_open.read() || *se.theme_picker_open.read() || se.live_icon_picker_space.read().is_some()
        });
        let sidebar_renaming = sidebar_state.is_some_and(|s| {
            s.renaming_tab.read().is_some() || s.renaming_folder.read().is_some() || s.renaming_space.read().is_some()
        });
        let sidebar_dragging = sidebar_state.is_some_and(|s| s.drag_state.read().is_some());
        let sidebar_popover_open = sidebar_state.is_some_and(|s| s.flyout.read().is_some());
        let dnd_active = drag_ctx.as_ref().is_some_and(|d| d.is_active());

        // Anchored sidebar/toolbar popups, renames, and drags force the surface open; context menus only keep an
        // already-revealed surface open so right-clicking the page never pops a hidden compact sidebar out.
        let sidebar_force_open = sidebar_renaming
            || (sidebar_dragging && !*tab_drag_away.read())
            || space_editor_open
            || create_new_open
            || (!layout.has_top_toolbar() && (app_or_ext_menu_open || site_panel_open || extension_popup_open));
        let sidebar_keep_open = sidebar_force_open || sidebar_popover_open || context_menu_open || dnd_active;
        let toolbar_force_open = self.location_a11y_id.is_focused()
            || (layout.has_top_toolbar() && (app_or_ext_menu_open || site_panel_open || extension_popup_open));
        let toolbar_keep_open = toolbar_force_open || context_menu_open || dnd_active;

        let sidebar_pinned = sidebar_state.is_some_and(|state| *state.compact_pinned.read());
        let sidebar_flashing = sidebar_state.is_some_and(|state| *state.compact_flash.read());
        let sidebar_hovered = sidebar_state.is_some_and(|state| *state.compact_revealed.read());
        // Auto-reveal compact sidebar/toolbar while Explorer or Toolbar focus mode is active (`VIM-EX-05`, `VIM-TB-02`).
        let focus_reveals_sidebar = vim_mode_enabled
            && (raw_input_mode == InputMode::Explorer
                || (raw_input_mode == InputMode::Toolbar
                    && !layout.has_top_toolbar()
                    && (!compact_single_top_bar || toolbar_from_sidebar)));
        let focus_reveals_toolbar = vim_mode_enabled && raw_input_mode == InputMode::Toolbar;
        let sidebar_out = compact_sidebar
            && !library_open
            && (focus_reveals_sidebar || sidebar_hovered || sidebar_pinned || sidebar_flashing || sidebar_force_open);
        let toolbar_out = has_collapsible_top_bar
            && self.pin_toolbar_revealed.unwrap_or_else(|| {
                (compact_toolbar && (focus_reveals_toolbar || *toolbar_revealed.read() || toolbar_force_open))
                    || (compact_single_top_bar && (focus_reveals_toolbar || *toolbar_revealed.read()))
            });

        // CM-06: animate docked sidebar margin collapse/expand over 100ms when toggling compact mode.
        let compact_margin_anim = use_animation_with_dependencies(&compact_sidebar, move |conf, is_compact| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *is_compact { (1.0, 0.0) } else { (0.0, 1.0) };
            let dur = if animate_sidebar {
                motion::COMPACT_MODE_MARGIN
            } else {
                Duration::ZERO
            };
            AnimNum::new(from, to)
                .duration(dur)
                .ease(Ease::Out)
                .function(motion::ease_out_fn())
        });

        // Floating compact sidebar geometry runs on Liquid Glass's MORPH_OPEN / MORPH_CLOSE springs (matching
        // FloatingTopBar: retargetable mid-flight with velocity; Reduce Motion / compact_animate_sidebar=false removes
        // travel), while materialization runs on a non-bouncing curve fed into `GlassPresence`.
        let sidebar_animated = animate_sidebar && !glass_appearance.reduce_motion;
        let mut sidebar_spring = use_spring_spec(
            if sidebar_out { 1.0 } else { 0.0 },
            liquid_motion::tokens::MORPH_OPEN.motion(!sidebar_animated),
        );
        let sidebar_spring_spec = if sidebar_out {
            liquid_motion::tokens::MORPH_OPEN
        } else {
            liquid_motion::tokens::MORPH_CLOSE
        }
        .motion(!sidebar_animated);
        sidebar_spring.spec(sidebar_spring_spec);
        let sidebar_target = if sidebar_out { 1.0 } else { 0.0 };
        if sidebar_spring.peek().target != sidebar_target {
            sidebar_spring.set(sidebar_target, !sidebar_animated, None);
        }
        let mut sidebar_presence_tr = use_transition(if sidebar_out { 1.0 } else { 0.0 });
        if sidebar_presence_tr.target() != sidebar_target {
            if !animate_sidebar {
                sidebar_presence_tr.set(sidebar_target, 0.0, [0.0, 0.0, 1.0, 1.0]);
            } else if sidebar_out {
                sidebar_presence_tr.set(1.0, 0.32, [0.2, 0.8, 0.2, 1.0]);
            } else {
                sidebar_presence_tr.set(0.0, 0.22, [0.4, 0.0, 1.0, 1.0]);
            }
        }
        let sidebar_spring_val = sidebar_spring.value();
        let sidebar_presence = sidebar_presence_tr.value().clamp(0.0, 1.0);

        // Floating compact top bar geometry runs on Liquid Glass's MORPH_OPEN / MORPH_CLOSE springs (retargetable
        // mid-flight with velocity; Reduce Motion removes bounce), while materialization runs on a non-bouncing curve
        // fed into `GlassPresence` so backdrop refraction stays intact throughout.
        let mut toolbar_spring = use_spring_spec(
            if toolbar_out { 1.0 } else { 0.0 },
            liquid_motion::tokens::MORPH_OPEN.motion(glass_appearance.reduce_motion),
        );
        let toolbar_spring_spec = if toolbar_out {
            liquid_motion::tokens::MORPH_OPEN
        } else {
            liquid_motion::tokens::MORPH_CLOSE
        }
        .motion(glass_appearance.reduce_motion);
        toolbar_spring.spec(toolbar_spring_spec);
        let toolbar_target = if toolbar_out { 1.0 } else { 0.0 };
        if toolbar_spring.peek().target != toolbar_target {
            toolbar_spring.set(toolbar_target, false, None);
        }
        let mut toolbar_presence_tr = use_transition(if toolbar_out { 1.0 } else { 0.0 });
        if toolbar_presence_tr.target() != toolbar_target {
            if toolbar_out {
                toolbar_presence_tr.set(1.0, 0.32, [0.2, 0.8, 0.2, 1.0]);
            } else {
                toolbar_presence_tr.set(0.0, 0.22, [0.4, 0.0, 1.0, 1.0]);
            }
        }
        let toolbar_spring_val = toolbar_spring.value();
        let toolbar_presence = toolbar_presence_tr.value().clamp(0.0, 1.0);

        // DF-03: 2px accent ring on page card when any side panel is open and page holds focus.
        let any_panel_focused = resolved_panels.iter().any(|p| p.focused);
        let page_has_panel_focus_ring = !resolved_panels.is_empty() && !any_panel_focused;
        let page_focus_ring_anim = use_animation_with_dependencies(&page_has_panel_focus_ring, move |conf, on| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *on { (0.0, 1.0) } else { (1.0, 0.0) };
            AnimNum::new(from, to)
                .duration(motion::DOCK_UI_TRANSITION)
                .ease(Ease::Out)
                .function(motion::ease_out_fn())
        });

        // WIN-05: top-edge hover window controls in Single + Left layout outside compact mode (in compact mode the
        // collapsible CompactTopBar holds Agents, Chat, and the window controls).
        let needs_hover_window_controls = !dom_fs
            && !browser_fs
            && !layout.has_top_toolbar()
            && !compact_single_top_bar
            && layout.sidebar_side == SidebarSide::Left
            && !compact_toolbar;
        let top_controls_shown = needs_hover_window_controls && *top_controls_revealed.read();
        let top_controls_anim = use_animation_with_dependencies(&top_controls_shown, move |conf, shown| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *shown { (0.0, 1.0) } else { (1.0, 0.0) };
            AnimNum::new(from, to)
                .duration(motion::COMPACT_TOOLBAR_TOGGLE)
                .ease(Ease::InOut)
                .function(Function::Quad)
        });

        let bg_tabs_open = crate::ui::background_tabs::try_use_background_tabs_state().is_some_and(|s| *s.open.read());
        let mut bg_neutral_tr = use_transition(if bg_tabs_open { 1.0 } else { 0.0 });
        let bg_neutral_target = if bg_tabs_open { 1.0 } else { 0.0 };
        if bg_neutral_tr.target() != bg_neutral_target {
            if glass_appearance.reduce_motion {
                bg_neutral_tr.set(bg_neutral_target, 0.0, [0.0, 0.0, 1.0, 1.0]);
            } else if bg_tabs_open {
                bg_neutral_tr.set(1.0, 0.22, [0.2, 0.8, 0.2, 1.0]);
            } else {
                bg_neutral_tr.set(0.0, 0.18, [0.4, 0.0, 1.0, 1.0]);
            }
        }
        let bg_neutral_t = bg_neutral_tr.value().clamp(0.0, 1.0);

        let t = crossfade.get().value().clamp(0.0, 1.0);
        let (mid_stop, overlay_stop) = if by_mode || is_private_window {
            (None, None)
        } else {
            let (mid, overlay) = window_backdrop_extra_stops(effective_appearance, theme.scheme);
            (
                mid.map(|m| if window_glass { m.with_alpha(glass_alpha) } else { m }),
                overlay,
            )
        };
        // Everything on the window's glass reads ink solved against what the glass can show (InkSystem.md section 5):
        // its tint at its alpha over anything at all, since the desktop behind it is never read. Solved against the
        // space's colours as they will be, not mid-crossfade.
        let ink_surface = crate::ui::theme::ink::use_optional_ink_surface(
            crate::ui::theme::ink::window_ink_enabled()
                .then(|| window_ink_backdrop(base_target_endpoints, mid_stop, overlay_stop)),
        );
        let window_focused =
            !self.interactive_window_controls || *Platform::get().current_window().is_app_focused.read();
        if !window_focused && let Some(state) = sidebar_state {
            let mut alt = state.alt_held;
            alt.set_if_modified(false);
            let mut ctrl = state.ctrl_held;
            ctrl.set_if_modified(false);
            let mut shift = state.shift_held;
            shift.set_if_modified(false);
        }
        // A glass window keeps its colour (the space's, or the vim mode's) when another window takes focus: the user
        // wants the window to look the same whether it's focused or not.
        let inactive_dim = !window_focused && settings.grey_out_inactive_windows && !window_glass;
        let bg_neutral_base = {
            let base = match theme.scheme {
                ResolvedScheme::Dark => Rgba::rgb(24, 26, 32),
                ResolvedScheme::Light => Rgba::rgb(236, 238, 244),
            };
            if window_glass {
                base.with_alpha(glass_alpha)
            } else {
                base
            }
        };
        let bg_neutral_endpoints = BackdropEndpoints {
            start: bg_neutral_base,
            end: bg_neutral_base,
            angle_deg: 135.0,
        };
        let backdrop = if inactive_dim {
            let grey = match theme.scheme {
                ResolvedScheme::Dark => Rgba::rgb(34, 34, 38),
                ResolvedScheme::Light => Rgba::rgb(228, 228, 232),
            };
            // Glass greys out by tinting more, staying glass.
            let grey = if window_glass {
                grey.with_alpha((glass_alpha + 0.2).min(0.94))
            } else {
                grey
            };
            BackdropEndpoints {
                start: grey,
                end: grey,
                angle_deg: 135.0,
            }
            .to_gradient()
        } else {
            let raw_endpoints = BackdropEndpoints::lerp(&from_endpoints.read(), &to_endpoints.read(), t);
            let effective_endpoints = if bg_neutral_t > 0.001 {
                raw_endpoints.lerp(&bg_neutral_endpoints, bg_neutral_t)
            } else {
                raw_endpoints
            };
            let effective_mid = mid_stop.map(|m| {
                if bg_neutral_t > 0.001 {
                    m.mix(bg_neutral_base, bg_neutral_t)
                } else {
                    m
                }
            });
            effective_endpoints.to_gradient_with_mid(effective_mid)
        };
        let third_stop_overlay = (!inactive_dim && bg_neutral_t < 0.995)
            .then_some(overlay_stop)
            .flatten()
            .map(|tint| {
                let tint = tint.with_alpha((tint.a as f32 / 255.0) * (1.0 - bg_neutral_t));
                let grad = LinearGradient::new()
                    .angle(180.0)
                    .stop((Color::from(tint), 0.0))
                    .stop((Color::from(tint.with_alpha(0.0)), 100.0));
                rect()
                    .position(Position::new_absolute().left(0.0).top(0.0))
                    .width(Size::percent(100.0))
                    .height(Size::percent(100.0))
                    .interactive(Interactive::No)
                    .background(grad)
            });
        let slots = ToolbarSlots::resolve(&toolbar_items, &layout);
        let (mut card_top, mut card_right, mut card_bottom, mut card_left) = page_card_margins(&layout);
        if dom_fs || fs_autohide {
            card_top = 0.0;
            card_right = 0.0;
            card_bottom = 0.0;
            card_left = 0.0;
        } else {
            if compact_sidebar {
                card_left = ELEMENT_SEPARATION;
                card_right = ELEMENT_SEPARATION;
            }
            if has_collapsible_top_bar {
                // Compact top bars float over the page card on hover instead of pushing layout down, so the page card
                // keeps a steady `ELEMENT_SEPARATION` top frame strip at all times.
                card_top = ELEMENT_SEPARATION;
            }
        }
        let card_radius = if dom_fs || fs_autohide { 0.0 } else { PAGE_CARD_RADIUS };

        let make_top_bar = || TopToolbar {
            slots: slots.clone(),
            location: self.location,
            location_a11y_id: self.location_a11y_id,
            interactive_window_controls: self.interactive_window_controls,
        };
        let (in_flow_top_bar, in_flow_top_bar_height): (Option<Element>, f32) = if dom_fs {
            (None, 0.0)
        } else if layout.has_top_toolbar() && !compact_toolbar {
            (Some(make_top_bar().into_element()), TOP_TOOLBAR_HEIGHT)
        } else {
            (None, 0.0)
        };
        let floating_bar_top_y = card_top + FLOATING_TOP_BAR_TOP_INSET;
        let floating_bar_bottom_y = floating_bar_top_y + FLOATING_TOP_BAR_HEIGHT;
        let floating_top_bar: Option<Element> = (has_collapsible_top_bar && (toolbar_out || toolbar_presence > 0.002))
            .then(|| {
                let offset_y = if glass_appearance.reduce_motion {
                    0.0
                } else {
                    -18.0 * (1.0 - toolbar_spring_val)
                };
                let inner = FloatingTopBar {
                    slots: slots.clone(),
                    location: self.location,
                    location_a11y_id: self.location_a11y_id,
                    interactive_window_controls: self.interactive_window_controls,
                    single_toolbar: compact_single_top_bar,
                    presence: toolbar_presence,
                };
                if compact_single_top_bar {
                    rect()
                        .key("shell-floating-top-bar")
                        .layer(Layer::OverlayLevel(COMPACT_CHROME_OVERLAY_LEVEL))
                        .position(
                            Position::new_absolute()
                                .top(floating_bar_top_y)
                                .right(card_right + FLOATING_TOP_BAR_SIDE_INSET),
                        )
                        .offset_y(offset_y)
                        .child(inner)
                        .into_element()
                } else {
                    rect()
                        .key("shell-floating-top-bar")
                        .layer(Layer::OverlayLevel(COMPACT_CHROME_OVERLAY_LEVEL))
                        .position(Position::new_absolute().top(floating_bar_top_y).left(0.0).right(0.0))
                        .padding(Gaps::new(0.0, card_right, 0.0, card_left))
                        .offset_y(offset_y)
                        .child(inner)
                        .into_element()
                }
            });

        let window_w = shell_area.read().2;
        let sidebar_width = effective_sidebar_width_for_window(&layout, window_w);

        let sidebar = SidebarFrame {
            slots: slots.clone(),
            location: self.location,
            location_a11y_id: self.location_a11y_id,
            interactive_window_controls: self.interactive_window_controls,
            is_resizing,
            floating_compact: false,
        };

        let resize_handle = SidebarResizeHandle {
            side: layout.sidebar_side,
            expanded: layout.sidebar_expanded,
            current_width: layout.sidebar_width,
            is_resizing,
        };

        // WIN-02: `--zen-big-shadow: rgba(0, 0, 0, 0.24) 0px 3px 8px` unified across dark and light.
        let card_shadow = Shadow::new()
            .x(0.0)
            .y(3.0)
            .blur(8.0)
            .color(Color::from_argb(61, 0, 0, 0));

        let has_open_agent_panel = resolved_panels.iter().any(|p| p.panel_id.0 == AGENT_PANEL_ID);
        if !has_open_agent_panel && let Some(ref dnd) = drag_ctx {
            dnd.register_agent_panel(None);
        }
        let has_open_webchat_panel = resolved_panels.iter().any(|p| p.panel_id.0 == WEBCHAT_PANEL_ID);
        if !has_open_webchat_panel && let Some(ref dnd) = drag_ctx {
            dnd.register_webchat_panel(None);
        }

        let dnd_for_agent = drag_ctx.clone();
        let build_panel_content = |resolved: &crate::ui::panels::ResolvedDockPanel| -> Element {
            match resolved.panel_id.0.as_str() {
                AGENT_PANEL_ID => {
                    let dnd = dnd_for_agent.clone();
                    rect()
                        .width(Size::fill())
                        .height(Size::fill())
                        .on_sized(move |e: Event<SizedEventData>| {
                            if let Some(ref dnd) = dnd {
                                dnd.register_agent_panel(Some(crate::ui::dnd::RectBounds::from_area(e.area)));
                            }
                        })
                        .child(AgentPanel::new(resolved.clone()))
                        .into_element()
                }
                AGENTS_PANEL_ID => AgentsPanel::new(resolved.clone()).into_element(),
                WEBCHAT_PANEL_ID => WebChatPanel::new(resolved.clone()).into_element(),
                _ => crate::ui::panels::GenericSidePanel::new(resolved.clone(), agent_accent).into_element(),
            }
        };

        // Every open panel shows at once. Split panels sit in the row beside the page, the first opened nearest the
        // window edge; floating and sliding panels float over the stage at their side.
        let split_el = |p: &crate::ui::panels::ResolvedDockPanel| {
            DockFrame::new(p.clone(), agent_accent, build_panel_content(p))
                .key(format!("split:{}", p.panel_id.0))
                .into_element()
        };
        let split_left: Vec<Element> = resolved_panels
            .iter()
            .filter(|p| p.effective_layout == SidePanelLayout::Split && p.prefs.side == SidePanelSide::Left)
            .map(split_el)
            .collect();
        let split_right: Vec<Element> = resolved_panels
            .iter()
            .rev()
            .filter(|p| p.effective_layout == SidePanelLayout::Split && p.prefs.side == SidePanelSide::Right)
            .map(split_el)
            .collect();
        let overlay_panel_els: Vec<Element> = resolved_panels
            .iter()
            .filter(|p| p.effective_layout != SidePanelLayout::Split)
            .map(|p| {
                DockFrame::new(p.clone(), agent_accent, build_panel_content(p))
                    .key(format!("overlay:{}", p.panel_id.0))
                    .into_element()
            })
            .collect();

        let page_focus_t = page_focus_ring_anim.get().value().clamp(0.0, 1.0);
        let page_border = if page_focus_t > 0.02 {
            let accent_rgba = theme.rgba(ThemeRole::Accent);
            Border::new()
                .width(1.0 + page_focus_t)
                .alignment(BorderAlignment::Inner)
                .fill(accent_rgba.with_alpha(page_focus_t).to_color())
        } else {
            Border::new()
                .width(1.0)
                .alignment(BorderAlignment::Inner)
                .fill(palette.page_card_border)
        };

        // With Glance open, the page behind it is the card that shrinks, with its own corners and shadow, and the
        // Glance card may spring past the card's edges, as in the old Zendia (`.zen-glance-background`). In a split,
        // each pane is its own card with its own ring and shadow (`page_area.rs`), not one around them all.
        let page_border = if dom_fs || glance_open || active_in_split || (fs_autohide && page_focus_t <= 0.02) {
            Border::new().width(0.0).fill(Color::TRANSPARENT)
        } else {
            page_border
        };
        let page_border_overlay = rect()
            .layer(Layer::Relative(36))
            .position(Position::new_absolute().left(0.0).top(0.0))
            .width(Size::percent(100.0))
            .height(Size::percent(100.0))
            .corner_radius(CornerRadius::new_all(card_radius))
            .interactive(Interactive::No)
            .border(page_border);

        // An empty tab shows the glass through its card; a shadow under a see-through card would show through too.
        let glass_page = !dom_fs && !active_in_split && {
            let model = core.read_slices(crate::ui::core_view::SliceMask::TABS);
            let shown = model.active_tab.and_then(|tab| model.tab(tab));
            page_shows_window_glass(shown.map_or("", |tab| tab.url.as_str()))
        };
        let page_card_inner = rect()
            .key("shell-page-card-inner")
            .width(Size::flex(1.0))
            .height(Size::fill())
            .corner_radius(CornerRadius::new_all(card_radius))
            .overflow(if glance_open || active_in_split {
                Overflow::None
            } else {
                Overflow::Clip
            })
            .shadow(
                if dom_fs || fs_autohide || glance_open || glass_page || active_in_split {
                    Shadow::new().color(Color::TRANSPARENT)
                } else {
                    card_shadow
                },
            )
            .on_pointer_down({
                let page_click_core = core.clone();
                let page_click_drags = drag_ctx.clone();
                move |e: Event<PointerEventData>| {
                    if e.button().is_none_or(|button| button == MouseButton::Left) {
                        if let Some(drags) = &page_click_drags {
                            drags.set_page_held();
                        }
                        let at = e.global_location();
                        page_press.set(Some((at.x as f32, at.y as f32)));
                        if let Some(mut ds) = dock_state {
                            ds.hold_page_press(&page_click_core.model().peek());
                        }
                    }
                    if let Some(mut ds) = dock_state {
                        ds.set_focus(None);
                        ds.close_popovers();
                    }
                    if let Some(lib) = library_state
                        && *lib.open.peek()
                    {
                        lib.suspend_keyboard_focus();
                        page_click_core.invoke_or_log(Command::LibraryFocusSet { focused: false });
                    }
                    // Clicking outside sidebar/toolbar/chips closes active Explorer, Toolbar, or Window focus mode
                    // (`VIM-EX-02`, `VIM-TB-02`, `VIM-WM-06`).
                    let (vim_on, active_mode) = {
                        let m = page_click_core.model().peek();
                        (m.vim_mode_enabled, m.input_mode)
                    };
                    if vim_on {
                        match active_mode {
                            InputMode::Explorer => {
                                page_click_core.invoke_or_log(Command::ExplorerClose);
                            }
                            InputMode::Toolbar => {
                                page_click_core.invoke_or_log(Command::ToolbarFocusClose);
                            }
                            InputMode::Window => {
                                page_click_core.invoke_or_log(Command::WindowModeClose);
                            }
                            _ => {}
                        }
                    }
                }
            })
            // On an empty tab the card is a whiter frost over the window's glass: a material, not glass of its own, as
            // content never is glass and glass never sits on glass (LiquidGlassResearch.md section 1).
            .background(if glass_page {
                // Whiter than the chrome, but carrying its tint (the space's, or the vim mode's), neutralized while
                // Background Tabs is open so the Space theme colour does not bleed behind its floating backdrop.
                let tint = BackdropEndpoints::lerp(&from_endpoints.read(), &to_endpoints.read(), t).start;
                let base = match theme.scheme {
                    ResolvedScheme::Dark => Rgba::rgb(40, 40, 44),
                    ResolvedScheme::Light => Rgba::rgb(255, 255, 255),
                };
                base.mix(tint.with_alpha(1.0), 0.3 * (1.0 - bg_neutral_t))
                    .with_alpha(pane_alpha)
                    .to_color()
            } else {
                Color::TRANSPARENT
            })
            .color(theme.color(ThemeRole::Text))
            .child(RawThemeScope::new(self.page.clone()).key("shell-page-theme-scope"))
            .child(
                AgentPageControlGlow::new(
                    !dom_fs && !active_in_split && agent_driving_active,
                    agent_accent,
                    card_radius,
                )
                .layer_z(37)
                .static_snapshot(dock_state.is_some_and(|ds| *ds.freeze_motion.read())),
            )
            .child(page_border_overlay);

        let stage_inner = if dom_fs {
            rect()
                .width(Size::fill())
                .height(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .child(page_card_inner)
        } else {
            rect()
                .width(Size::fill())
                .height(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .spacing(SPLIT_GAP)
                .children(split_left)
                .child(page_card_inner)
                .children(split_right)
        };

        // Closed Slide panels' sticks sit in the gutter beside the card: the card's own margin, or on the sidebar's side
        // the sidebar's resize strip.
        let gutter_for = |margin: f32| SlideGutter {
            width: if margin > 0.0 { margin } else { RESIZE_HANDLE_WIDTH },
        };
        let slide_handle_els = if dom_fs {
            Vec::new()
        } else {
            dock_state
                .map(|ds| {
                    use crate::ui::core_view::SliceMask;
                    let model = core.read_slices(SliceMask::PANELS | SliceMask::SETTINGS | SliceMask::LAYOUT);
                    build_dock_slide_handles(
                        &model,
                        ds,
                        &theme,
                        *stage_width.read(),
                        [gutter_for(card_left), gutter_for(card_right)],
                    )
                })
                .unwrap_or_default()
        };

        // The load bar sits in the gap over the card's top edge, centred on the page between any Split panels. A split
        // draws one per pane (`page_area.rs`), from the same gap.
        let load_gap = if dom_fs || fs_autohide {
            0.0
        } else if has_collapsible_top_bar {
            ELEMENT_SEPARATION
        } else {
            card_top
        };
        load_bar_gap.set(load_gap);
        let split_inset = |side: SidePanelSide| -> f32 {
            resolved_panels
                .iter()
                .filter(|p| p.effective_layout == SidePanelLayout::Split && p.prefs.side == side)
                .map(|p| p.width + SPLIT_GAP)
                .sum()
        };
        let load_bar = (!dom_fs && !active_in_split && load_gap > 0.5)
            .then_some(active_tab_id)
            .flatten()
            .map(|tab_id| PageLoadBar {
                tab_id,
                left: split_inset(SidePanelSide::Left),
                right: split_inset(SidePanelSide::Right),
                top: 0.0,
                gap: load_gap,
                dim: false,
            });

        let page_card = rect()
            .width(Size::flex(1.0))
            .height(Size::fill())
            .padding(Gaps::new(card_top, card_right, card_bottom, card_left))
            .on_sized(move |e: Event<SizedEventData>| {
                let w = e.area.width();
                if (*stage_width.peek() - w).abs() > 1.0 {
                    stage_width.set(w);
                    if let Some(mut ds) = dock_state {
                        ds.stage_width.set(w);
                    }
                }
            })
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::fill())
                    .child(stage_inner)
                    .children(if dom_fs { Vec::new() } else { overlay_panel_els })
                    .maybe_child(
                        (!dom_fs && dock_state.is_some())
                            .then(|| RawThemeScope::new(DockClosedPill).key("shell-dock-closed-pill")),
                    )
                    .children(slide_handle_els)
                    .maybe_child(load_bar),
            );

        let chrome_opacity = if inactive_dim { 0.8 } else { 1.0 };
        let library_visible = !dom_fs && library_state.is_some() && (library_open || library_progress > 0.001);
        if let Some(ref dnd) = drag_ctx {
            dnd.set_library_open(library_visible);
            if !library_visible {
                dnd.register_library_panel(None);
            }
        }
        // With multiple toolbars and the sidebar in place, the top toolbar belongs to the page's column, so the sidebar
        // keeps the window's full height beside it. The library takes the sidebar's place and runs edge to edge as
        // well, so while it shows, the top bar (even compact mode's resting strip) stays over the page.
        let (window_top_bar, column_top_bar) = if layout.top_toolbar_beside_sidebar() || library_visible {
            (None, in_flow_top_bar)
        } else {
            (in_flow_top_bar, None)
        };
        let (devtools_dock_side, devtools_dock_open) = {
            let dt = &core.read_slices(crate::ui::core_view::SliceMask::DEVTOOLS).devtools;
            (dt.dock_side, !dom_fs && dt.dock_open)
        };
        let page_and_devtools = if devtools_dock_open {
            use zendia_browser_core::devtools::DevToolsDockSide;
            let page_slot = page_card
                .key("shell-page-slot")
                .width(Size::flex(1.0))
                .height(Size::flex(1.0));
            let dock_slot = RawThemeScope::new(crate::ui::devtools::DevToolsDockPane::new()).key("shell-devtools-dock");
            let row_or_col = rect()
                .key("shell-page-and-devtools")
                .width(Size::fill())
                .height(Size::flex(1.0))
                .content(Content::Flex)
                .direction(if devtools_dock_side == DevToolsDockSide::Bottom {
                    Direction::Vertical
                } else {
                    Direction::Horizontal
                });
            if devtools_dock_side == DevToolsDockSide::Left {
                row_or_col.child(dock_slot).child(page_slot)
            } else {
                row_or_col.child(page_slot).child(dock_slot)
            }
        } else {
            rect()
                .key("shell-page-and-devtools")
                .width(Size::fill())
                .height(Size::flex(1.0))
                .content(Content::Flex)
                .direction(Direction::Horizontal)
                .child(
                    page_card
                        .key("shell-page-slot")
                        .width(Size::fill())
                        .height(Size::flex(1.0)),
                )
        };
        let page_card = rect()
            .key("shell-page-card")
            .width(Size::flex(1.0))
            .height(Size::fill())
            .content(Content::Flex)
            .maybe_child(column_top_bar.map(|bar| {
                rect()
                    .key("shell-col-top-bar")
                    .width(Size::fill())
                    .opacity(chrome_opacity)
                    .child(bar)
            }))
            .maybe_child(
                (!dom_fs)
                    .then(|| RawThemeScope::new(crate::ui::devtools::DevToolsBanner::new()).key("shell-devtools-bar")),
            )
            .maybe_child((!dom_fs).then(|| {
                RawThemeScope::new(crate::ui::devtools::PerformanceMonitorBar::new()).key("shell-perf-monitor-bar")
            }))
            .maybe_child(
                (!dom_fs).then(|| RawThemeScope::new(crate::ui::page::DrmNotificationBar::new()).key("shell-drm-bar")),
            )
            .child(page_and_devtools)
            .maybe_child(floating_top_bar);

        let sidebar_side = layout.sidebar_side;
        // Align floating compact sidebar insets with `FloatingTopBar`: same `FLOATING_TOP_BAR_SIDE_INSET` from the
        // page card's side edge, `FLOATING_TOP_BAR_TOP_INSET` from top/bottom edges, and an 8 px gap cleanly below
        // any revealed floating top bar pills.
        let floating_sidebar_side_inset = match sidebar_side {
            SidebarSide::Left => card_left + FLOATING_TOP_BAR_SIDE_INSET,
            SidebarSide::Right => card_right + FLOATING_TOP_BAR_SIDE_INSET,
        };
        let floating_sidebar_top_inset = if layout.has_top_toolbar() && !compact_toolbar {
            TOP_TOOLBAR_HEIGHT + FLOATING_TOP_BAR_TOP_INSET
        } else if has_collapsible_top_bar {
            let base_top = card_top + FLOATING_TOP_BAR_TOP_INSET;
            let overlaps_sidebar = compact_toolbar || (compact_single_top_bar && sidebar_side == SidebarSide::Right);
            if overlaps_sidebar {
                base_top + (FLOATING_TOP_BAR_HEIGHT + FLOATING_SIDEBAR_ISLAND_GAP) * toolbar_spring_val.clamp(0.0, 1.0)
            } else {
                base_top
            }
        } else {
            card_top + FLOATING_TOP_BAR_TOP_INSET
        };
        let floating_sidebar_bottom_inset = card_bottom + FLOATING_TOP_BAR_TOP_INSET;
        let floating_sidebar = (compact_sidebar && (sidebar_out || sidebar_presence > 0.002)).then(|| {
            let travel = if !sidebar_animated {
                0.0
            } else {
                18.0 * (1.0 - sidebar_spring_val)
            };
            let (position, offset) = match sidebar_side {
                SidebarSide::Left => (
                    Position::new_absolute().left(floating_sidebar_side_inset).top(0.0),
                    -travel,
                ),
                SidebarSide::Right => (
                    Position::new_absolute().right(floating_sidebar_side_inset).top(0.0),
                    travel,
                ),
            };
            rect()
                .key("shell-floating-sidebar")
                .layer(Layer::OverlayLevel(COMPACT_CHROME_OVERLAY_LEVEL))
                .position(position)
                .height(Size::percent(100.0))
                .padding(Gaps::new(
                    floating_sidebar_top_inset,
                    0.0,
                    floating_sidebar_bottom_inset,
                    0.0,
                ))
                .offset_x(offset)
                .child(FloatingSidebar {
                    slots: slots.clone(),
                    location: self.location,
                    location_a11y_id: self.location_a11y_id,
                    interactive_window_controls: self.interactive_window_controls,
                    is_resizing,
                    presence: sidebar_presence,
                })
        });

        // WIN-05: top-right hover window controls in Single + Left layout, styled as a floating Liquid Glass capsule.
        let top_controls_t = top_controls_anim.get().value().clamp(0.0, 1.0);
        let floating_window_controls = (needs_hover_window_controls && top_controls_t > 0.01).then(|| {
            rect()
                .key("shell-floating-win-ctrls")
                .layer(Layer::OverlayLevel(COMPACT_CHROME_OVERLAY_LEVEL))
                .position(
                    Position::new_absolute()
                        .right(card_right + FLOATING_TOP_BAR_SIDE_INSET)
                        .top(card_top + FLOATING_TOP_BAR_TOP_INSET),
                )
                .offset_y(-12.0 * (1.0 - top_controls_t))
                .child(RawThemeScope::new(
                    floating_bar_glass(Corners::Capsule)
                        .height(Size::px(FLOATING_TOP_BAR_HEIGHT))
                        .presence(top_controls_t)
                        .child(
                            rect()
                                .height(Size::px(FLOATING_TOP_BAR_HEIGHT))
                                .padding(Gaps::new(0.0, 8.0, 0.0, 8.0))
                                .direction(Direction::Horizontal)
                                .cross_align(Alignment::center())
                                .child(WindowControls {
                                    interactive: self.interactive_window_controls,
                                    compact: false,
                                }),
                        ),
                ))
        });

        // XIX-04: offset toasts clear of any open side panels on the toast's corner side so panel header buttons stay clickable.
        let toast_panel_side = match sidebar_side {
            SidebarSide::Left => SidePanelSide::Right,
            SidebarSide::Right => SidePanelSide::Left,
        };
        let toast_panel_clearance: f32 = resolved_panels
            .iter()
            .filter(|p| p.prefs.side == toast_panel_side)
            .map(|p| match p.effective_layout {
                SidePanelLayout::Split => p.width + SPLIT_GAP,
                SidePanelLayout::Float | SidePanelLayout::Slide => p.overlay_clearance(),
            })
            .fold(0.0f32, f32::max);

        let floating_toast_clearance = if has_collapsible_top_bar {
            (FLOATING_TOP_BAR_TOP_INSET + FLOATING_TOP_BAR_HEIGHT) * toolbar_spring_val.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let toasts = RawThemeScope::new(
            rect()
                .layer(Layer::OverlayLevel(CHROME_OVERLAY_LEVEL))
                .position(match sidebar_side {
                    SidebarSide::Left => Position::new_absolute()
                        .right(card_right + 12.0 + toast_panel_clearance)
                        .top(card_top + 12.0 + in_flow_top_bar_height + floating_toast_clearance),
                    SidebarSide::Right => Position::new_absolute()
                        .left(card_left + 12.0 + toast_panel_clearance)
                        .top(card_top + 12.0 + in_flow_top_bar_height + floating_toast_clearance),
                })
                .spacing(6.0)
                .cross_align(if sidebar_side == SidebarSide::Right {
                    Alignment::Start
                } else {
                    Alignment::End
                })
                .child(ExtensionInstallCard)
                .child(WebNotificationHost {
                    align_left: sidebar_side == SidebarSide::Right,
                })
                .child(ToastHost {
                    align_left: sidebar_side == SidebarSide::Right,
                }),
        )
        .key("shell-toasts");

        let docked_margin_factor = compact_margin_anim.get().value().clamp(0.0, 1.0);
        // Keep `side_slot` and `page_card` at stable keyed positions across normal, compact-animating,
        // compact-collapsed, library-open, and DOM fullscreen states so toggling Library or Compact Mode
        // never unmounts/remounts `PageCard` or `SidebarFrame`.
        let full_w = sidebar_width + RESIZE_HANDLE_WIDTH;
        let is_collapsed_slot = dom_fs || (!library_visible && compact_sidebar && docked_margin_factor <= 0.005);
        let is_normal_docked = !dom_fs && !library_visible && !compact_sidebar && docked_margin_factor >= 0.995;

        let (
            slot_w,
            slot_overflow,
            show_docked_sidebar,
            sidebar_opacity,
            sidebar_offset_x,
            sidebar_interactive,
            library_el,
        ) = if library_visible {
            let space_count = core.read_slices(crate::ui::core_view::SliceMask::SPACES).spaces.len();
            let shell_w = shell_area.read().2.max(800.0);
            if let Some(lib) = library_state {
                let mut vw = lib.viewport_width;
                if (*vw.peek() - shell_w).abs() > 1.0 {
                    vw.set(shell_w);
                }
            }
            let total_lib_w = library_state
                .map(|state| state.total_width_for(space_count, shell_w))
                .unwrap_or(420.0);
            let base_w = if compact_sidebar { 0.0 } else { full_w };
            let clamped_progress = library_progress.clamp(0.0, 1.0);
            let slot_w = (base_w + (total_lib_w - base_w) * library_progress).max(0.0);
            // Keep the library's inner edge flush against the moving page card as it slides in.
            let slide_offset = (slot_w - total_lib_w).min(0.0);
            let lib_pos = match layout.sidebar_side {
                SidebarSide::Left => Position::new_absolute().top(0.0).left(slide_offset),
                SidebarSide::Right => Position::new_absolute().top(0.0).right(slide_offset),
            };
            let toolbox_opacity = (1.0 - clamped_progress * 4.0).clamp(0.0, 1.0);
            let lib_opacity = ((clamped_progress - 0.15) * 3.0).clamp(0.0, 1.0);
            let lib_overlay = rect()
                .key("shell-library-overlay")
                .position(lib_pos)
                .width(Size::px(total_lib_w))
                .height(Size::percent(100.0))
                .opacity(lib_opacity)
                .child(Library);
            (
                slot_w,
                Overflow::Clip,
                !compact_sidebar && toolbox_opacity > 0.01,
                toolbox_opacity,
                0.0,
                false,
                Some(lib_overlay),
            )
        } else if is_collapsed_slot {
            (0.0, Overflow::Clip, false, 0.0, 0.0, false, None)
        } else if docked_margin_factor < 0.995 {
            // CM-06: 100ms margin collapse/expand transition between docked and compact layouts.
            let slot_w = (full_w * docked_margin_factor).max(0.0);
            let slide_x = match layout.sidebar_side {
                SidebarSide::Left => -(full_w - slot_w),
                SidebarSide::Right => full_w - slot_w,
            };
            (slot_w, Overflow::Clip, true, 1.0, slide_x, false, None)
        } else {
            (full_w, Overflow::None, true, 1.0, 0.0, true, None)
        };

        let docked_sidebar_el = show_docked_sidebar.then(|| {
            let sb_pos = match layout.sidebar_side {
                SidebarSide::Left => Position::new_absolute().top(0.0).left(0.0),
                SidebarSide::Right => Position::new_absolute().top(0.0).right(0.0),
            };
            let sidebar_slot = rect().key("shell-sidebar-slot").height(Size::fill()).child(sidebar);
            let resize_slot = if is_normal_docked {
                rect()
                    .key("shell-resize-slot")
                    .height(Size::fill())
                    .child(resize_handle)
            } else {
                rect()
                    .key("shell-resize-slot")
                    .width(Size::px(RESIZE_HANDLE_WIDTH))
                    .height(Size::fill())
                    .interactive(Interactive::No)
            };
            let mut container = rect()
                .key("shell-docked-sidebar")
                .position(sb_pos)
                .width(Size::px(full_w))
                .height(Size::percent(100.0))
                .direction(Direction::Horizontal)
                .offset_x(sidebar_offset_x)
                .interactive(if sidebar_interactive {
                    Interactive::Yes
                } else {
                    Interactive::No
                });
            if sidebar_opacity < 0.999 {
                container = container.opacity(sidebar_opacity);
            }
            match layout.sidebar_side {
                SidebarSide::Left => container.child(sidebar_slot).child(resize_slot),
                SidebarSide::Right => container.child(resize_slot).child(sidebar_slot),
            }
        });

        let dnd_for_lib = drag_ctx.clone();
        let side_slot = rect()
            .key("shell-side-slot")
            .width(Size::px(slot_w))
            .height(Size::fill())
            .overflow(slot_overflow)
            .interactive(if is_collapsed_slot {
                Interactive::No
            } else {
                Interactive::Yes
            })
            .on_sized(move |e: Event<SizedEventData>| {
                if library_visible && let Some(ref dnd) = dnd_for_lib {
                    dnd.register_library_panel(Some(crate::ui::dnd::RectBounds::from_area(e.area)));
                }
            })
            .maybe_child(docked_sidebar_el)
            .maybe_child(library_el);

        let body = match layout.sidebar_side {
            SidebarSide::Left => rect()
                .key("shell-body")
                .width(Size::fill())
                .height(Size::flex(1.0))
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .child(side_slot)
                .child(page_card),
            SidebarSide::Right => rect()
                .key("shell-body")
                .width(Size::fill())
                .height(Size::flex(1.0))
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .child(page_card)
                .child(side_slot),
        };

        // Compact mode & top-edge hover controller:
        // - Edge reveal respects `compact_show_on_hover` and suppresses while floating overlays cover the edge.
        // - Sidebar uses Zen's 150ms keep-hover delay (`CM-01`) and stays open while keep-open conditions hold (`CM-02`).
        // - Top toolbar hides when pointer moves down into page (staying open when keep-open conditions hold, `XCM-03`).
        let panel_resizing = dock_state.is_some_and(|ds| ds.is_any_panel_resizing());
        let suppress_compact_reveal = dom_fs
            || (!settings.compact_show_on_hover && !fs_autohide)
            || address_bar_open
            || menu_open
            || site_panel_open
            || glance_open
            || bg_tabs_open
            || library_open
            || panel_resizing;

        let floating_sidebar_width = if !layout.sidebar_expanded {
            FLOATING_SIDEBAR_COLLAPSED_WIDTH
        } else {
            sidebar_width
        };
        let floating_sidebar_reach = floating_sidebar_side_inset + floating_sidebar_width + COMPACT_SLACK;
        let sidebar_panel_side = match sidebar_side {
            SidebarSide::Left => SidePanelSide::Left,
            SidebarSide::Right => SidePanelSide::Right,
        };
        let slide_panel_open_on_sidebar_side = resolved_panels
            .iter()
            .any(|p| !p.closing && p.effective_layout == SidePanelLayout::Slide && p.prefs.side == sidebar_panel_side);
        let drag_ctx_move = drag_ctx.clone();
        let drag_core_move = core.clone();
        let drag_page_move = page_ctx.clone();
        let sidebar_move = crate::ui::chrome::sidebar::try_use_sidebar_state();
        let on_global_pointer_move = move |e: Event<PointerEventData>| {
            let gx = e.global_location().x as f32;
            let gy = e.global_location().y as f32;
            if let Some(ref dnd) = drag_ctx_move {
                let wid = drag_core_move.window_id();
                dnd.update_internal_pointer(wid, gx, gy, &drag_core_move, drag_page_move.as_ref());
                // A sidebar tab dragged over the agent or web chat asks there about its page (or each page).
                if let Some(state) = sidebar_move {
                    let dragging = state
                        .drag_state
                        .peek()
                        .as_ref()
                        .filter(|d| !d.is_preview)
                        .map(|d| d.tab_id);
                    if let Some(tab_id) = dragging {
                        let selected = state.selected_tabs.peek().clone();
                        let tab_ids = if selected.len() > 1 && selected.contains(&tab_id) {
                            selected
                        } else {
                            vec![tab_id]
                        };
                        let payload = zendia_browser_core::dnd::DragPayload::Tabs {
                            tab_ids: tab_ids.clone(),
                        };
                        let next = dnd
                            .update_tab_panel_hover(gx, gy, tab_ids, &drag_core_move)
                            .and_then(|hit| crate::ui::dnd::ask_for_hit(&hit, &payload));
                        let mut drag = state.drag_state;
                        if drag.peek().as_ref().is_some_and(|d| d.panel_drop != next)
                            && let Some(current) = drag.write().as_mut()
                        {
                            if next.is_some() {
                                current.page_drop = None;
                            }
                            current.panel_drop = next;
                        }
                    } else {
                        dnd.clear_tab_panel_hover();
                    }
                }
            }
            let (x0, y0, width, _) = *shell_area.peek();
            let x = gx - x0;
            let y = gy - y0;
            let in_sidebar_zone = match sidebar_side {
                SidebarSide::Left => x >= 0.0 && x <= floating_sidebar_reach,
                SidebarSide::Right => x <= width && x >= width - floating_sidebar_reach,
            };
            last_pointer_in_sidebar.set_if_modified(in_sidebar_zone);

            // A sidebar tab drag: once it leaves the floating sidebar, the sidebar slides away (the panels and page it
            // covered take drops) and comes back at the screen edge, as on hover. Away from the sidebar no place in
            // the list holds, so releasing over nothing cancels the drag.
            if let Some(state) = sidebar_state {
                let dragging = state.drag_state.peek().as_ref().is_some_and(|d| !d.is_preview);
                if dragging {
                    let mut drag = state.drag_state;
                    // Once away, only the screen edge brings the floating sidebar back (as hovering does), so what it
                    // covered stays reachable. Not at a sliding panel's stick or beside the panel, where the tab is on
                    // its way into the panel.
                    let at_edge = match sidebar_side {
                        SidebarSide::Left => x <= COMPACT_EDGE,
                        SidebarSide::Right => x >= width - COMPACT_EDGE,
                    } && !slide_panel_open_on_sidebar_side
                        && !dock_state.is_some_and(|ds| ds.is_drag_at_any_slide_handle(sidebar_panel_side, gx, gy));
                    let away = compact_sidebar
                        && if !in_sidebar_zone {
                            true
                        } else if at_edge {
                            false
                        } else {
                            *tab_drag_away.peek()
                        };
                    tab_drag_away.set_if_modified(away);
                    if away {
                        // The hidden sidebar never sees the pointer leave it.
                        let mut hovered = state.sidebar_hovered;
                        hovered.set_if_modified(false);
                    }
                    let over_list = !away && state.is_over_sidebar(gx, gy) && (!compact_sidebar || in_sidebar_zone);
                    let stale = drag
                        .peek()
                        .as_ref()
                        .is_some_and(|d| d.pointer_x != gx || d.pointer_y != gy || (!over_list && d.target.is_some()));
                    // The dragged row may be gone with the hidden sidebar: the window keeps the drag where the pointer is.
                    if stale && let Some(current) = drag.write().as_mut() {
                        current.pointer_x = gx;
                        current.pointer_y = gy;
                        if !over_list {
                            current.target = None;
                        }
                    }
                } else {
                    tab_drag_away.set_if_modified(false);
                }
            }

            if needs_hover_window_controls {
                let controls_bottom = card_top + FLOATING_TOP_BAR_TOP_INSET + FLOATING_TOP_BAR_HEIGHT;
                let in_controls_zone =
                    (0.0..=controls_bottom + COMPACT_SLACK).contains(&y) && x >= (width - 140.0).max(0.0) && x <= width;
                let at_top_edge = (0.0..=COMPACT_EDGE).contains(&y) && x >= (width - 140.0).max(0.0) && x <= width;
                if at_top_edge && !*top_controls_revealed.peek() && !suppress_compact_reveal {
                    let seq = top_controls_seq.peek().wrapping_add(1);
                    top_controls_seq.set(seq);
                    spawn(async move {
                        timer(TOP_WINDOW_CONTROLS_DELAY).await;
                        if *top_controls_seq.peek() == seq {
                            top_controls_revealed.set_if_modified(true);
                        }
                    });
                } else if !in_controls_zone {
                    let seq = top_controls_seq.peek().wrapping_add(1);
                    top_controls_seq.set(seq);
                    top_controls_revealed.set_if_modified(false);
                }
            }

            if !compact_sidebar && !has_collapsible_top_bar {
                return;
            }

            if compact_sidebar && let Some(state) = sidebar_state {
                let reach = floating_sidebar_reach;
                let (at_edge, inside_zone, away) = match sidebar_side {
                    SidebarSide::Left => (x <= COMPACT_EDGE, x <= reach, x > reach),
                    SidebarSide::Right => (x >= width - COMPACT_EDGE, x >= width - reach, x < width - reach),
                };
                let mut revealed = state.compact_revealed;
                let mut hide_seq = state.compact_hide_seq;
                let ignore_next = state.compact_ignore_next_hover;

                let over_slide_handle =
                    dock_state.is_some_and(|ds| ds.is_point_in_slide_handle(sidebar_panel_side, gx, gy));

                if at_edge
                    && x >= 0.0
                    && x <= width
                    && !suppress_compact_reveal
                    && !over_slide_handle
                    && !slide_panel_open_on_sidebar_side
                    && !*ignore_next.peek()
                {
                    // Cancel any pending hide timer and reveal.
                    let seq = hide_seq.peek().wrapping_add(1);
                    hide_seq.set(seq);
                    revealed.set_if_modified(true);
                } else if inside_zone && *revealed.peek() {
                    // Pointer returned inside revealed sidebar: cancel pending 150ms hide timer.
                    let seq = hide_seq.peek().wrapping_add(1);
                    hide_seq.set(seq);
                } else if away && *revealed.peek() && !sidebar_pinned && !sidebar_keep_open {
                    // CM-01: keep sidebar open for 150ms before hiding.
                    let seq = hide_seq.peek().wrapping_add(1);
                    hide_seq.set(seq);
                    spawn(async move {
                        timer(motion::COMPACT_SIDEBAR_KEEP_HOVER).await;
                        if *hide_seq.peek() == seq {
                            revealed.set_if_modified(false);
                        }
                    });
                }
            }

            if has_collapsible_top_bar {
                let expanded_bar_h = floating_bar_bottom_y;
                if (0.0..=COMPACT_EDGE).contains(&y) && !suppress_compact_reveal {
                    let seq = toolbar_hide_seq.peek().wrapping_add(1);
                    toolbar_hide_seq.set(seq);
                    toolbar_revealed.set_if_modified(true);
                } else if y <= expanded_bar_h + COMPACT_SLACK && *toolbar_revealed.peek() {
                    let seq = toolbar_hide_seq.peek().wrapping_add(1);
                    toolbar_hide_seq.set(seq);
                } else if y > expanded_bar_h + COMPACT_SLACK && !toolbar_keep_open {
                    let seq = toolbar_hide_seq.peek().wrapping_add(1);
                    toolbar_hide_seq.set(seq);
                    toolbar_revealed.set_if_modified(false);
                }
            }
        };

        // XCM-07: When the pointer leaves the window, hold any revealed compact edge open for Linux's 1000ms fallback
        // (`zen.view.compact.toolbar-hide-after-hover.duration`) before collapsing if it did not re-enter.
        let on_pointer_out = move |_: Event<PointerEventData>| {
            if compact_sidebar
                && let Some(state) = sidebar_state
                && *state.compact_revealed.peek()
                && !sidebar_pinned
                && !sidebar_keep_open
            {
                let mut revealed = state.compact_revealed;
                let mut hide_seq = state.compact_hide_seq;
                let seq = hide_seq.peek().wrapping_add(1);
                hide_seq.set(seq);
                spawn(async move {
                    timer(motion::COMPACT_WINDOW_LEAVE_HIDE).await;
                    if *hide_seq.peek() == seq {
                        revealed.set_if_modified(false);
                    }
                });
            }
            if has_collapsible_top_bar && *toolbar_revealed.peek() && !toolbar_keep_open {
                let seq = toolbar_hide_seq.peek().wrapping_add(1);
                toolbar_hide_seq.set(seq);
                spawn(async move {
                    timer(motion::COMPACT_WINDOW_LEAVE_HIDE).await;
                    if *toolbar_hide_seq.peek() == seq {
                        toolbar_revealed.set_if_modified(false);
                    }
                });
            }
            if *top_controls_revealed.peek() {
                top_controls_revealed.set_if_modified(false);
            }
        };

        // WIN-04: Top-edge chrome drag strip above the page card when no top toolbar is shown.
        let top_drag_strip = (self.interactive_window_controls && card_top > 0.0 && settings.window_drag_from_content)
            .then(|| {
                rect()
                    .layer(Layer::Relative(2))
                    .position(Position::new_absolute().left(0.0).top(0.0))
                    .width(Size::percent(100.0))
                    .height(Size::px(card_top))
                    .window_drag()
            });

        let slide_panels: Vec<SidePanelId> = resolved_panels
            .iter()
            .filter(|p| !p.closing && p.effective_layout == SidePanelLayout::Slide)
            .map(|p| p.panel_id.clone())
            .collect();
        let drag_ctx_up = drag_ctx.clone();
        let drag_core_up = core.clone();
        let drag_page_up = page_ctx.clone();
        let sidebar_up = crate::ui::chrome::sidebar::try_use_sidebar_state();
        let on_global_pointer_up = move |e: Event<PointerEventData>| {
            if let Some(mut ds) = dock_state {
                ds.release_page_press();
            }
            if let (Some(btn), Some(page_ctx)) = (e.button(), drag_page_up.as_ref()) {
                let mapped = crate::input::mouse_button(btn);
                if mapped != hub_protocol::Web_UIEvents_MouseButton::None {
                    let dpr = *Platform::get().current_window().scale_factor.peek();
                    page_ctx
                        .tracker()
                        .borrow_mut()
                        .release_orphaned_button(mapped, e.global_location(), dpr);
                }
            }
            if e.button() == Some(MouseButton::Right) {
                return;
            }
            // A click on the page puts the Slide panels away; a selection or a drag there may be meant for one of them.
            if let Some(down) = page_press.take()
                && is_page_click(down, (e.global_location().x as f32, e.global_location().y as f32))
                && let Some(mut ds) = dock_state
            {
                for id in &slide_panels {
                    let busy = panel_is_busy(&drag_core_up.model().peek(), ds, id);
                    if !busy {
                        ds.close_panel(id);
                    }
                }
            }
            if let Some(ref dnd) = drag_ctx_up {
                let wid = drag_core_up.window_id();
                dnd.finish_internal_drag(wid, false, &drag_core_up, drag_page_up.as_ref());
                dnd.clear_tab_panel_hover();
            }
            // A sidebar tab drag is its row's to drop; one still open a moment after the release lost its row and
            // drops here instead of staying stuck on screen.
            if let Some(state) = sidebar_up
                && state.drag_state.peek().as_ref().is_some_and(|d| !d.is_preview)
            {
                let core = drag_core_up.clone();
                spawn(async move {
                    timer(std::time::Duration::from_millis(30)).await;
                    state.finish_orphaned_tab_drag(&core, false);
                });
            }
        };

        // Right-clicking while dragging aborts the active drag without opening a context menu; any other press when
        // a drag was left open (lost release) also cancels it cleanly.
        let drag_ctx_down = drag_ctx.clone();
        let drag_core_down = core.clone();
        let drag_page_down = page_ctx.clone();
        let sidebar_down = crate::ui::chrome::sidebar::try_use_sidebar_state();
        let on_global_pointer_down_drag = move |e: Event<PointerEventData>| {
            let is_right = e.button() == Some(MouseButton::Right);
            let mut aborted_any = false;
            if let Some(ref dnd) = drag_ctx_down
                && dnd.is_active()
            {
                let wid = drag_core_down.window_id();
                dnd.finish_internal_drag(wid, true, &drag_core_down, drag_page_down.as_ref());
                aborted_any = true;
            }
            if let Some(state) = sidebar_down
                && state.abort_active_drag()
            {
                aborted_any = true;
                if let Some(ref dnd) = drag_ctx_down {
                    dnd.clear_tab_panel_hover();
                }
            }
            if is_right && aborted_any {
                e.stop_propagation();
                if let Some(ms) = menu_state {
                    ms.suppress_context_menu_briefly();
                }
            }
        };

        let drag_ctx_key = drag_ctx.clone();
        let drag_core_key = core.clone();
        let drag_page_key = page_ctx.clone();
        let sidebar_key_down = sidebar_state;
        let on_global_key_down = move |e: Event<KeyboardEventData>| {
            if let Some(state) = sidebar_key_down {
                let mods = crate::input::modifiers_after_key(true, &e.key, e.modifiers);
                let mut alt = state.alt_held;
                alt.set_if_modified(mods.contains(Modifiers::ALT));
                if matches!(e.key, Key::Named(NamedKey::Escape)) {
                    state.abort_active_drag();
                }
            }
            if matches!(e.key, Key::Named(NamedKey::Escape))
                && let Some(ref dnd) = drag_ctx_key
            {
                let wid = drag_core_key.window_id();
                dnd.finish_internal_drag(wid, true, &drag_core_key, drag_page_key.as_ref());
                dnd.clear_tab_panel_hover();
            }
        };

        let sidebar_key_up = sidebar_state;
        let on_global_key_up = move |e: Event<KeyboardEventData>| {
            if let Some(state) = sidebar_key_up {
                let mods = crate::input::modifiers_after_key(false, &e.key, e.modifiers);
                let mut alt = state.alt_held;
                alt.set_if_modified(mods.contains(Modifiers::ALT));
            }
        };

        let alt_wheel_core = core.clone();
        let on_window_wheel = move |e: Event<WheelEventData>| {
            if sidebar_state.is_some_and(|s| s.handle_alt_space_scroll(&e, &alt_wheel_core)) {
                e.stop_propagation();
                e.prevent_default();
            }
        };

        rect()
            .width(Size::fill())
            .height(Size::fill())
            .content(Content::Flex)
            .background(backdrop)
            .color(if ink_surface.enabled {
                ink_surface.text_colour()
            } else {
                palette.text
            })
            .on_sized(move |e: Event<SizedEventData>| {
                let next = (e.area.min_x(), e.area.min_y(), e.area.width(), e.area.height());
                if *shell_area.peek() != next {
                    shell_area.set(next);
                    // XCM-07: clear transient hover reveals on window resize.
                    if let Some(state) = sidebar_state
                        && !*state.compact_pinned.peek()
                    {
                        let mut revealed = state.compact_revealed;
                        revealed.set_if_modified(false);
                    }
                    toolbar_revealed.set_if_modified(false);
                }
            })
            .on_global_pointer_move(on_global_pointer_move)
            .on_global_pointer_up(on_global_pointer_up)
            .on_global_pointer_down(on_global_pointer_down_drag)
            .on_global_key_down(on_global_key_down)
            .on_global_key_up(on_global_key_up)
            .on_wheel(on_window_wheel)
            .on_pointer_out(on_pointer_out)
            .maybe_child(third_stop_overlay.map(|r| r.key("shell-third-stop")))
            .maybe_child((bg_neutral_t < 0.995).then_some(texture_overlay).flatten().map(|t| {
                let mut el = rect()
                    .key("shell-texture")
                    .position(Position::new_absolute().left(0.0).top(0.0))
                    .width(Size::percent(100.0))
                    .height(Size::percent(100.0))
                    .interactive(Interactive::No)
                    .child(t);
                if bg_neutral_t > 0.001 {
                    el = el.opacity(1.0 - bg_neutral_t);
                }
                el
            }))
            .maybe_child(top_drag_strip.map(|r| r.key("shell-top-drag")))
            .maybe_child(window_top_bar.map(|tb| {
                rect()
                    .key("shell-win-top-bar")
                    .width(Size::fill())
                    .opacity(chrome_opacity)
                    .child(tb)
            }))
            .child(body)
            .child(toasts)
            .maybe_child(floating_sidebar)
            .maybe_child(floating_window_controls)
            .child(
                RawThemeScope::new(match self.pin_fullscreen_notice {
                    Some(v) => FullscreenNoticeLayer::new().pinned(v),
                    None => FullscreenNoticeLayer::new(),
                })
                .key("shell-fullscreen-notice"),
            )
            .child(RawThemeScope::new(crate::ui::dnd::DragOverlayLayer).key("shell-drag-overlay"))
            // A floating sidebar's tab drag is drawn here, so it stays with the pointer while the sidebar is away.
            .child(SidebarTabDragGhost {
                floating: compact_sidebar,
                sidebar_width: floating_sidebar_width,
            })
            .maybe_child(
                (cfg!(target_os = "windows") && self.interactive_window_controls && !dom_fs)
                    .then_some(WindowsResizeEdges),
            )
            // Shallow, so it paints under the chrome; last, so mounting it never shifts its siblings.
            .maybe_child(window_glass.then(|| WindowGlass::new(glass_tokens)))
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Invisible outer edge and corner resize grips for undecorated Windows browser windows, letting the user
/// drag-resize from any edge/corner once the native Win32 frame is hidden.
#[derive(Clone, Copy, PartialEq)]
struct WindowsResizeEdges;

impl Component for WindowsResizeEdges {
    fn render(&self) -> impl IntoElement {
        use freya::winit::window::ResizeDirection;

        const EDGE: f32 = 5.0;
        const CORNER: f32 = 10.0;

        let grip = |layer: i16, pos: Position, w: Size, h: Size, cursor: CursorIcon, dir: ResizeDirection| {
            rect()
                .layer(Layer::Relative(layer))
                .position(pos)
                .width(w)
                .height(h)
                .cursor(cursor)
                .on_pointer_down(move |e: Event<PointerEventData>| {
                    if e.button() != Some(MouseButton::Left) {
                        return;
                    }
                    Platform::get().with_window(Platform::window_id(), move |window| {
                        if !window.is_maximized() {
                            freya_winit::backdrop::start_windows_drag_resize(window, dir);
                        }
                    });
                })
        };

        rect()
            .position(Position::new_absolute().left(0.0).top(0.0))
            .width(Size::percent(100.0))
            .height(Size::percent(100.0))
            .interactive(Interactive::No)
            // Edges (corners sit one layer above so diagonal resize wins at corners).
            .child(grip(
                94,
                Position::new_absolute().left(0.0).top(0.0),
                Size::percent(100.0),
                Size::px(EDGE),
                CursorIcon::NsResize,
                ResizeDirection::North,
            ))
            .child(grip(
                94,
                Position::new_absolute().left(0.0).bottom(0.0),
                Size::percent(100.0),
                Size::px(EDGE),
                CursorIcon::NsResize,
                ResizeDirection::South,
            ))
            .child(grip(
                94,
                Position::new_absolute().left(0.0).top(0.0),
                Size::px(EDGE),
                Size::percent(100.0),
                CursorIcon::EwResize,
                ResizeDirection::West,
            ))
            .child(grip(
                94,
                Position::new_absolute().right(0.0).top(0.0),
                Size::px(EDGE),
                Size::percent(100.0),
                CursorIcon::EwResize,
                ResizeDirection::East,
            ))
            // Corners
            .child(grip(
                95,
                Position::new_absolute().left(0.0).top(0.0),
                Size::px(CORNER),
                Size::px(CORNER),
                CursorIcon::NwseResize,
                ResizeDirection::NorthWest,
            ))
            .child(grip(
                95,
                Position::new_absolute().right(0.0).top(0.0),
                Size::px(CORNER),
                Size::px(CORNER),
                CursorIcon::NeswResize,
                ResizeDirection::NorthEast,
            ))
            .child(grip(
                95,
                Position::new_absolute().left(0.0).bottom(0.0),
                Size::px(CORNER),
                Size::px(CORNER),
                CursorIcon::NeswResize,
                ResizeDirection::SouthWest,
            ))
            .child(grip(
                95,
                Position::new_absolute().right(0.0).bottom(0.0),
                Size::px(CORNER),
                Size::px(CORNER),
                CursorIcon::NwseResize,
                ResizeDirection::SouthEast,
            ))
    }
}

/// What ink on a window's backdrop can end up on: each of the gradient's colours (and the third stop's overlay over
/// it) at its alpha, over black and over white when the window is see-through.
pub fn window_ink_backdrop(
    endpoints: BackdropEndpoints,
    mid: Option<Rgba>,
    overlay: Option<Rgba>,
) -> crate::ui::liquid_glass::ink::Backdrop {
    use crate::ui::liquid_glass::ink::{Backdrop, Rgb};
    use crate::ui::theme::ink::rgb;
    let alpha = endpoints.start.a as f32 / 255.0;
    let mut stops = vec![endpoints.start, endpoints.end];
    stops.extend(mid);
    let unders: &[Rgb] = if alpha >= 0.999 {
        &[Rgb::new(0.5, 0.5, 0.5)]
    } else {
        &[Rgb::new(0.0, 0.0, 0.0), Rgb::new(1.0, 1.0, 1.0)]
    };
    let mut samples = Vec::new();
    for stop in stops {
        for under in unders {
            let seen = under.under(rgb(stop), stop.a as f32 / 255.0);
            samples.push(seen);
            if let Some(overlay) = overlay {
                samples.push(seen.under(rgb(overlay), overlay.a as f32 / 255.0));
            }
        }
    }
    Backdrop::of(&samples)
}

/// Whether the main window is glass over the desktop. `ZENDIA_WINDOW_GLASS=0` keeps the old
/// opaque backdrop (for desktops whose compositor doesn't blur what's behind a see-through window).
pub fn window_glass_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("ZENDIA_WINDOW_GLASS").map_or(true, |value| value != "0"))
}

/// Whether a page shows the window's glass instead of itself: an empty tab (`about:newtab`, `about:blank`, no URL yet)
/// draws nothing, so the glass shows through its card rather than a sheet of white.
pub fn page_shows_window_glass(url: &str) -> bool {
    window_glass_enabled() && is_empty_page(url)
}

/// Whether nothing is open in a tab with this address yet.
pub fn is_empty_page(url: &str) -> bool {
    matches!(url, "" | "about:blank" | "about:newtab" | "about:privatebrowsing")
}

/// The preview of a tab dragged out of the floating sidebar, drawn by the window (the sidebar slides away during the
/// drag). Draws nothing otherwise; a docked sidebar draws its own.
#[derive(Clone, PartialEq)]
struct SidebarTabDragGhost {
    floating: bool,
    sidebar_width: f32,
}

impl Component for SidebarTabDragGhost {
    fn render(&self) -> impl IntoElement {
        let _ = crate::ui::theme::ink::use_raw_theme_surface();
        let drag = crate::ui::chrome::sidebar::try_use_sidebar_state()
            .and_then(|state| state.drag_state.read().clone())
            .filter(|drag| self.floating && !drag.is_preview);
        match drag {
            Some(drag) => crate::ui::chrome::sidebar::tab_row::DragGhostOverlay {
                drag,
                sidebar_width: self.sidebar_width,
            }
            .into_element(),
            None => rect().into_element(),
        }
    }
}
