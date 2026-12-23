/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Vim mode indicator / statusline and per-mode window frame tint.
//!
//! Renders Zendia's animated mascot in the bottom corner opposite the sidebar alongside typed keys/count and short
//! transient announcements. Rests shrunk to a corner badge after the quiet timeout (`zendia.statusline.show = "shrink"`),
//! ducks while the page scrolls, and slides clear of which-key and Zendia side panels.

use crate::ui::chrome::layout::BackdropEndpoints;
use crate::ui::core_view::use_core;
use crate::ui::kit::surface_glass;
use crate::ui::liquid_glass::spring::{EASE, use_transition};
use crate::ui::liquid_glass::{GlassVariant, use_glass_appearance};
use crate::ui::theme::{CHROME_OVERLAY_LEVEL, ResolvedScheme, ResolvedTheme, Rgba, ThemeRole, motion, use_theme};
use crate::ui::vim::mascot::{
    MASCOT_FULL_SIZE, MASCOT_REST_SCALE, SPRING_WHOLE, VimMascot, mascot_mode_color, spring_response,
};
use freya::animation::*;
use freya::prelude::*;
use std::time::{Duration, Instant};
use zendia_browser_core::commands::Command;
use zendia_browser_core::input_state::{StatuslineShow, mode_name};
use zendia_browser_core::model::{ConversationStatus, InputMode, SidebarSide};

/// Margin from the page card's bottom and side edges in logical pixels.
pub const STATUSLINE_CORNER_GAP: f32 = 12.0;
/// Clearance kept between the statusline and any floating panel (which-key, side panels).
pub const STATUSLINE_CLEARANCE: f32 = 12.0;
/// Quiet timeout before shrinking to a badge (`zendia.statusline.show = "shrink"`) or hiding (`"never"`).
pub const STATUSLINE_ACTIVE_MS: Duration = Duration::from_millis(2000);
/// Time after page wheel scrolling stops before the statusline returns from ducking.
pub const STATUSLINE_SCROLL_SETTLE: Duration = Duration::from_millis(500);
/// Distance from the resting corner within which the pointer wakes the shrunk badge.
const POINTER_NEAR_PX: f32 = 64.0;
/// Pointer-hover step-aside hysteresis margin (`8 px`, matching `ZendiaStatusline.sys.mjs:549`).
const STEP_ASIDE_HYSTERESIS: f32 = 8.0;
/// Stage width threshold below which the statusline auto-shrinks even under `show = "always"` (`VIM-SL-07`).
pub const SMALL_WINDOW_WIDTH: f32 = 700.0;
/// How long nothing must be touched before the mascot dozes off.
const DOZE_AFTER: Duration = Duration::from_secs(90);
/// Upward rise in pixels while a key sequence is being typed.
const TYPING_RISE_PX: f32 = -4.0;

/// Window-local view state shared between the statusline, which-key popup, page scroll events, and side panels.
#[derive(Clone, Copy, PartialEq)]
pub struct VimStatuslineState {
    /// True while the active page is scrolling (ducks the statusline out of sight).
    pub scrolling: State<bool>,
    scroll_seq: State<u64>,
    /// Measured `(width, height)` of the active which-key popup at the statusline's corner (`(0, 0)` when closed).
    pub which_key_rect: State<(f32, f32)>,
    /// Width reserved on the statusline's corner edge by floating/sliding side panels (`ZendiaDockFrame`).
    pub side_panel_clearance: State<f32>,
    /// Optional floating overlay rect `(x, y, w, h)` in stage coordinates (e.g. picker or model card) to dodge in 2D.
    pub overlay_obstacle: State<Option<(f32, f32, f32, f32)>>,
    /// True while the window is in DOM fullscreen (`VIM-SL-07`).
    pub fullscreen: State<bool>,
    /// Monotonic counter bumped on external wake events (e.g. window activation, `VIM-SL-07`).
    pub wake_bump: State<u64>,
    /// Counts how often somebody arrived at this window from another profile's, which has it say whose it is.
    pub arrivals: State<u64>,
    /// Whether the view-level "all keymaps" (`<leader>?`) popup is open in this window.
    pub all_keymaps_open: State<bool>,
    /// Mode captured when `WhichKeyAllRequested` fired.
    pub all_keymaps_mode: State<InputMode>,
    /// Measured `(width, height)` of the page stage overlay in logical pixels.
    pub stage_size: State<(f32, f32)>,
}

impl VimStatuslineState {
    /// Marks the active page as scrolling so the statusline ducks until scrolling settles.
    /// Spawns at most one active settle task per scroll session rather than one per wheel tick.
    pub fn notify_page_scroll(&self) {
        let mut scrolling = self.scrolling;
        let mut scroll_seq = self.scroll_seq;
        let was_scrolling = *scrolling.peek();
        let seq = scroll_seq.peek().wrapping_add(1);
        scroll_seq.set(seq);
        if was_scrolling {
            return;
        }
        scrolling.set_if_modified(true);
        spawn(async move {
            loop {
                let observed = *scroll_seq.peek();
                timer(STATUSLINE_SCROLL_SETTLE).await;
                if *scroll_seq.peek() == observed {
                    scrolling.set_if_modified(false);
                    break;
                }
            }
        });
    }

    /// Updates the width occupied by the which-key popup at the statusline's corner (`0.0` when closed).
    pub fn set_which_key_width(&self, width: f32) {
        self.set_which_key_rect(width, 0.0);
    }

    /// Updates the width and height occupied by the which-key popup at the statusline's corner (`0.0, 0.0` when closed).
    pub fn set_which_key_rect(&self, width: f32, height: f32) {
        let mut wk_rect = self.which_key_rect;
        let w = if width.is_finite() && width > 0.0 { width } else { 0.0 };
        let h = if height.is_finite() && height > 0.0 {
            height
        } else {
            0.0
        };
        let (pw, ph) = *wk_rect.peek();
        if (pw - w).abs() > 0.5 || (ph - h).abs() > 0.5 {
            wk_rect.set((w, h));
        }
    }

    /// Seam for Phase 6 side panels to declare horizontal clearance on the statusline's corner edge.
    #[allow(dead_code)]
    pub fn set_side_panel_clearance(&self, width: f32) {
        let mut clearance = self.side_panel_clearance;
        let clamped = if width.is_finite() && width > 0.0 { width } else { 0.0 };
        if (*clearance.peek() - clamped).abs() > 0.5 {
            clearance.set(clamped);
        }
    }

    /// Declares an active floating overlay rect `(x, y, w, h)` in stage coordinates to dodge in 2D (`VIM-SL-05`).
    #[allow(dead_code)]
    pub fn set_overlay_obstacle(&self, rect: Option<(f32, f32, f32, f32)>) {
        let mut obstacle = self.overlay_obstacle;
        if *obstacle.peek() != rect {
            obstacle.set(rect);
        }
    }

    /// Updates fullscreen visibility suppression (`VIM-SL-07`).
    #[allow(dead_code)]
    pub fn set_fullscreen(&self, fullscreen: bool) {
        let mut fs = self.fullscreen;
        fs.set_if_modified(fullscreen);
    }

    /// Bumps the wake counter so the statusline rises to full size for `STATUSLINE_ACTIVE_MS` (`VIM-SL-07`).
    #[allow(dead_code)]
    pub fn wake(&self) {
        let mut bump = self.wake_bump;
        let next = *bump.peek() + 1;
        bump.set(next);
    }

    /// Opens the view-level all-keymaps popup (`<leader>?`) for `mode`.
    pub fn open_all_keymaps(&self, mode: InputMode) {
        let mut open = self.all_keymaps_open;
        let mut saved_mode = self.all_keymaps_mode;
        saved_mode.set_if_modified(mode);
        open.set_if_modified(true);
    }

    /// Closes the view-level all-keymaps popup.
    pub fn close_all_keymaps(&self) {
        let mut open = self.all_keymaps_open;
        open.set_if_modified(false);
    }

    /// Updates the measured `(width, height)` of the vim overlay stage.
    pub fn set_stage_size(&self, width: f32, height: f32) {
        if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
            return;
        }
        let mut size = self.stage_size;
        let (prev_w, prev_h) = *size.peek();
        if (prev_w - width).abs() > 0.5 || (prev_h - height).abs() > 0.5 {
            size.set((width, height));
        }
    }
}

/// Installs [`VimStatuslineState`] into Freya context for the current window or gallery.
pub fn use_provide_vim_statusline_state() -> VimStatuslineState {
    let scrolling = use_state(|| false);
    let scroll_seq = use_state(|| 0u64);
    let which_key_rect = use_state(|| (0.0f32, 0.0f32));
    let side_panel_clearance = use_state(|| 0.0f32);
    let overlay_obstacle = use_state(|| None::<(f32, f32, f32, f32)>);
    let fullscreen = use_state(|| false);
    let wake_bump = use_state(|| 0u64);
    let arrivals = use_state(|| 0u64);
    let all_keymaps_open = use_state(|| false);
    let all_keymaps_mode = use_state(|| InputMode::Normal);
    let stage_size = use_state(|| (0.0f32, 0.0f32));
    use_provide_context(|| VimStatuslineState {
        scrolling,
        scroll_seq,
        which_key_rect,
        side_panel_clearance,
        overlay_obstacle,
        fullscreen,
        wake_bump,
        arrivals,
        all_keymaps_open,
        all_keymaps_mode,
        stage_size,
    })
}

/// Reads [`VimStatuslineState`] from Freya context when installed.
pub fn try_use_vim_statusline_state() -> Option<VimStatuslineState> {
    try_consume_context::<VimStatuslineState>()
}

/// Computes the per-mode window frame backdrop gradient when vim mode is enabled, inheriting `opacity` from the active
/// space (`ZendiaStatusline.sys.mjs`, `SL-04`).
pub fn vim_mode_backdrop_endpoints_with_opacity(
    mode: InputMode,
    scheme: ResolvedScheme,
    opacity: f32,
) -> BackdropEndpoints {
    use zendia_browser_core::space_appearance::{
        DotColorMode, GradientDot, PAD_COORD_SIZE, SpaceAppearance, compute_gradient,
    };
    let mode_rgb = mascot_mode_color(mode);
    let app = SpaceAppearance {
        dots: vec![GradientDot {
            id: 0,
            x: PAD_COORD_SIZE * 0.5,
            y: PAD_COORD_SIZE * 0.5,
            rgb: (mode_rgb.r, mode_rgb.g, mode_rgb.b),
            is_primary: true,
            mode: DotColorMode::ExplicitLightness,
            lightness: if scheme == ResolvedScheme::Dark { 72.0 } else { 88.0 },
        }],
        opacity: opacity.clamp(0.25, 0.80),
        ..SpaceAppearance::default()
    };
    let resolved = compute_gradient(&app, scheme == ResolvedScheme::Dark);
    let first = resolved.stops.first().copied().unwrap_or((19, 19, 19));
    let last = resolved.stops.last().copied().unwrap_or(first);
    BackdropEndpoints {
        start: Rgba::rgb(first.0, first.1, first.2),
        end: Rgba::rgb(last.0, last.1, last.2),
        angle_deg: resolved.angle_deg,
    }
}

/// The window's glass tint for a vim mode: the mode indicator's own colour (the statusline mascot's), washed with
/// white on a light page and with near-black on a dark one, a little stronger at the start than at the end. Glass needs
/// the colour itself: the space gradient's pastel would vanish under the glass's wash.
pub fn vim_mode_glass_endpoints(mode: InputMode, scheme: ResolvedScheme) -> BackdropEndpoints {
    let indicator = mascot_mode_color(mode);
    let (base, weight) = match scheme {
        ResolvedScheme::Light => (Rgba::rgb(252, 252, 253), 0.55),
        ResolvedScheme::Dark => (Rgba::rgb(22, 22, 28), 0.38),
    };
    BackdropEndpoints {
        start: base.mix(indicator, weight),
        end: base.mix(indicator, weight * 0.75),
        angle_deg: 135.0,
    }
}

/// Computes the per-mode window frame backdrop gradient when vim mode is enabled (`SL-04`).
pub fn vim_mode_backdrop_endpoints(
    mode: InputMode,
    scheme: ResolvedScheme,
    _theme: &ResolvedTheme,
) -> BackdropEndpoints {
    vim_mode_backdrop_endpoints_with_opacity(
        mode,
        scheme,
        zendia_browser_core::space_appearance::DEFAULT_GRADIENT_OPACITY,
    )
}

/// Resting/active visual presence of the statusline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatuslinePresence {
    Active,
    Resting,
    Tucked,
    Gone,
}

/// Resolves the effective statusline & window-tint mode: Explorer with active multi-row selection renders as purple
/// `Visual` (`v`), matching `ZendiaStatusline.sys.mjs:743` (`VIM-SL-06`).
pub fn effective_statusline_mode(mode: InputMode, explorer_selected_empty: bool) -> InputMode {
    effective_statusline_mode_with_library(mode, explorer_selected_empty, false)
}

/// Resolves the effective statusline & window-tint mode including Library search/field insert state (`LIB-07`).
pub fn effective_statusline_mode_with_library(
    mode: InputMode,
    explorer_selected_empty: bool,
    library_inserting: bool,
) -> InputMode {
    if mode == InputMode::Explorer && !explorer_selected_empty {
        InputMode::Visual
    } else if mode == InputMode::Library && library_inserting {
        InputMode::Insert
    } else {
        mode
    }
}

/// Reads whether a field inside the open Library currently owns keyboard focus (`LIB-07`).
pub fn current_library_inserting() -> bool {
    let spaces_renaming = crate::ui::library::sections::spaces::try_use_spaces_view_state()
        .is_some_and(|s| s.renaming_space.read().is_some());
    crate::ui::library::try_use_library_state().is_some_and(|lib| {
        if !*lib.open.read() || !*lib.nav.keyboard_focused.read() {
            return false;
        }
        let flag = *lib.nav.inserting.read();
        let live = spaces_renaming || lib.nav.is_search_focused() || lib.nav.is_form_input_focused();
        lib.nav.sync_inserting(spaces_renaming);
        flag || live
    })
}

/// Resolves the statusline's presence from settings, activity, scroll ducking, pointer proximity, stage width, and
/// fullscreen state (`VIM-SL-07`).
#[allow(clippy::too_many_arguments)]
pub fn resolve_presence_with_window(
    vim_enabled: bool,
    statusline_enabled: bool,
    show: StatuslineShow,
    scrolling: bool,
    is_typing_or_announcing: bool,
    recently_active: bool,
    pointer_near: bool,
    stage_width: f32,
    fullscreen: bool,
) -> StatuslinePresence {
    if !vim_enabled || !statusline_enabled || fullscreen {
        return StatuslinePresence::Gone;
    }
    if scrolling {
        return StatuslinePresence::Tucked;
    }
    if is_typing_or_announcing || recently_active || pointer_near {
        return StatuslinePresence::Active;
    }
    let effective_show = if stage_width > 0.0 && stage_width < SMALL_WINDOW_WIDTH && show == StatuslineShow::Always {
        StatuslineShow::Shrink
    } else {
        show
    };
    match effective_show {
        StatuslineShow::Always => StatuslinePresence::Active,
        StatuslineShow::Shrink => StatuslinePresence::Resting,
        StatuslineShow::Never => StatuslinePresence::Gone,
    }
}

/// Resolves the statusline's presence from settings, activity, scroll ducking, and pointer proximity.
pub fn resolve_presence(
    vim_enabled: bool,
    statusline_enabled: bool,
    show: StatuslineShow,
    scrolling: bool,
    is_typing_or_announcing: bool,
    recently_active: bool,
    pointer_near: bool,
) -> StatuslinePresence {
    resolve_presence_with_window(
        vim_enabled,
        statusline_enabled,
        show,
        scrolling,
        is_typing_or_announcing,
        recently_active,
        pointer_near,
        1280.0,
        false,
    )
}

/// Returns whether the pointer `(px, py)` is inside the home zone with `8px` hysteresis (`VIM-SL-03`).
pub fn should_step_aside(px: f32, py: f32, home_box: (f32, f32, f32, f32), currently_dodged: bool) -> bool {
    let (x0, y0, w, h) = home_box;
    if w <= 0.0 || h <= 0.0 {
        return false;
    }
    let margin = if currently_dodged { STEP_ASIDE_HYSTERESIS } else { 0.0 };
    px >= x0 - margin && px <= x0 + w + margin && py >= y0 - margin && py <= y0 + h + margin
}

/// Computes the horizontal dodge offset (always `>= 0.0`, applied inward from the corner) so the statusline stays
/// clear of which-key and any docked side panel.
pub fn horizontal_dodge_offset(which_key_width: f32, side_panel_clearance: f32, extra_dodge: f32) -> f32 {
    let wk = if which_key_width > 1.0 {
        which_key_width + STATUSLINE_CLEARANCE
    } else {
        0.0
    };
    let panel = if side_panel_clearance > 1.0 {
        side_panel_clearance + STATUSLINE_CLEARANCE
    } else {
        0.0
    };
    wk.max(panel).max(extra_dodge.max(0.0))
}

/// 2D obstacle solver (`step = 8px`, `clearance = 12px`, `1.5x` horizontal preference with vertical fallback)
/// returning `(inward_x, upward_y)` offsets from the resting bottom corner (`VIM-SL-05`).
pub fn solve_2d_dodge(
    stage_w: f32,
    stage_h: f32,
    box_w: f32,
    box_h: f32,
    on_right: bool,
    obstacles: &[(f32, f32, f32, f32)],
) -> (f32, f32) {
    if obstacles.is_empty() || stage_w <= 0.0 || stage_h <= 0.0 || box_w <= 0.0 || box_h <= 0.0 {
        return (0.0, 0.0);
    }
    let overlaps = |ix: f32, uy: f32| -> bool {
        let bx = if on_right {
            stage_w - STATUSLINE_CORNER_GAP - ix - box_w
        } else {
            STATUSLINE_CORNER_GAP + ix
        };
        let by = stage_h - STATUSLINE_CORNER_GAP - uy - box_h;
        obstacles.iter().any(|&(ox, oy, ow, oh)| {
            ow > 0.5
                && oh > 0.5
                && bx < ox + ow + STATUSLINE_CLEARANCE
                && bx + box_w + STATUSLINE_CLEARANCE > ox
                && by < oy + oh + STATUSLINE_CLEARANCE
                && by + box_h + STATUSLINE_CLEARANCE > oy
        })
    };
    if !overlaps(0.0, 0.0) {
        return (0.0, 0.0);
    }
    let max_ix = (stage_w - 2.0 * STATUSLINE_CORNER_GAP - box_w).max(0.0);
    let max_uy = (stage_h - 2.0 * STATUSLINE_CORNER_GAP - box_h).max(0.0);
    let mut best: Option<(f32, f32, f32)> = None;
    let step = 8.0f32;
    let mut uy = 0.0f32;
    while uy <= max_uy + 0.1 {
        let mut ix = 0.0f32;
        while ix <= max_ix + 0.1 {
            if !overlaps(ix, uy) {
                // Prefer horizontal shift by 1.5x over vertical shift, matching `ZendiaStatusline.sys.mjs:631-736`.
                let cost = ix + uy * 1.5;
                if best.is_none_or(|(c, _, _)| cost < c) {
                    best = Some((cost, ix, uy));
                }
                break;
            }
            ix += step;
        }
        uy += step;
    }
    best.map(|(_, ix, uy)| (ix, uy)).unwrap_or((0.0, 0.0))
}

/// Formats the typed count + pending keys pill string (e.g. `3g`, `<Space>`, `<Space>a`).
pub fn format_typed_keys(count: Option<u32>, pending_keys: &[String]) -> String {
    let mut out = String::new();
    if let Some(n) = count {
        out.push_str(&n.to_string());
    }
    for token in pending_keys {
        out.push_str(token);
    }
    out
}

/// Formats typed keys plus an optional `+group` suffix from the open which-key group (`VIM-SL-08`).
pub fn format_typed_keys_with_group(count: Option<u32>, pending_keys: &[String], group_title: Option<&str>) -> String {
    let mut base = format_typed_keys(count, pending_keys);
    if !base.is_empty()
        && let Some(raw) = group_title.map(str::trim)
    {
        let group = raw.rsplit_once(' ').map(|(_, tail)| tail).unwrap_or(raw);
        if group.starts_with('+') && group.len() > 1 {
            base.push(' ');
            base.push_str(group);
        }
    }
    base
}

/// What the statusline shows in a window that handles its own keys (Settings), in place of the browser window's mode
/// and the keys pending there.
#[derive(Clone, Debug, PartialEq)]
pub struct StatuslineInput {
    pub mode: InputMode,
    /// The count and the keys typed so far.
    pub typed: String,
}

/// Vim mode indicator and mascot floated above the page at [`CHROME_OVERLAY_LEVEL`].
#[derive(Clone, PartialEq)]
pub struct VimStatusline {
    /// Forces shrunk badge state (deterministic gallery preview).
    pub force_shrunk: bool,
    /// Forces scroll-ducked state (deterministic gallery preview).
    pub force_ducked: bool,
    /// Additional horizontal panel clearance (e.g. simulating a Phase 6 side panel in the gallery).
    pub extra_panel_clearance: f32,
    /// Disables auto-timers and blinking for deterministic gallery screenshots.
    pub static_preview: bool,
    /// The window's own mode and keys. The mascot is then in the bottom right corner.
    pub input: Option<StatuslineInput>,
    pub key: DiffKey,
}

impl Default for VimStatusline {
    fn default() -> Self {
        Self::new()
    }
}

impl KeyExt for VimStatusline {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl VimStatusline {
    pub fn new() -> Self {
        Self {
            force_shrunk: false,
            force_ducked: false,
            extra_panel_clearance: 0.0,
            static_preview: false,
            input: None,
            key: DiffKey::None,
        }
    }

    pub fn input(mut self, input: StatuslineInput) -> Self {
        self.input = Some(input);
        self
    }

    pub fn force_shrunk(mut self, shrunk: bool) -> Self {
        self.force_shrunk = shrunk;
        self
    }

    pub fn force_ducked(mut self, ducked: bool) -> Self {
        self.force_ducked = ducked;
        self
    }

    pub fn static_preview(mut self, static_preview: bool) -> Self {
        self.static_preview = static_preview;
        self
    }
}

impl Component for VimStatusline {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let vim_state = try_use_vim_statusline_state();

        // Hooks always run unconditionally at the top of render.
        let mut recently_active = use_state(|| true);
        let mut wake_seq = use_state(|| 0u64);
        let mut last_activity_key = use_state(|| {
            None::<(
                InputMode,
                Option<u32>,
                Vec<String>,
                bool,
                Option<zendia_browser_core::model::TabId>,
                u64,
            )>
        });
        let mut last_announcement_id = use_state(|| None::<u64>);
        let mut pointer_near = use_state(|| false);
        let mut pointer_dodged = use_state(|| false);
        let mut pointer_at = use_state(|| None::<(f32, f32)>);
        let mut statusline_box = use_state(|| (0.0f32, 0.0f32, 0.0f32, 0.0f32));
        let mut home_box = use_state(|| (0.0f32, 0.0f32, 0.0f32, 0.0f32));
        let mut asleep = use_state(|| false);
        let mut doze_seq = use_state(|| 0u64);
        let mut last_input = use_state(Instant::now);
        let mut taps = use_state(|| 0u64);
        let mut last_typed = use_state(String::new);
        let mut hops = use_state(|| 0u64);
        let mut last_finished = use_state(|| None::<usize>);

        let library_inserting = current_library_inserting();
        let (
            vim_enabled,
            mode,
            pending_count,
            pending_keys,
            wk_group_title,
            statusline_settings,
            announcement,
            sidebar_side,
            active_tab,
            agent_working,
            agents_finished,
        ) = {
            let model = core.model().read();
            let eff_mode = effective_statusline_mode_with_library(
                model.input_mode,
                model.focus.selection.is_empty(),
                library_inserting,
            );
            let group_title = model.which_key.as_ref().map(|wk| wk.title.clone());
            let (mode, count, keys, group_title, announcement, side, tab) = match &self.input {
                // Announcements and tabs are the browser window's, and so is the side its sidebar is on.
                Some(input) => {
                    let typed = Some(input.typed.clone()).filter(|typed| !typed.is_empty());
                    let keys = typed.into_iter().collect();
                    (input.mode, None, keys, None, None, SidebarSide::Left, None)
                }
                None => (
                    eff_mode,
                    model.pending_count,
                    model.pending_keys.clone(),
                    group_title,
                    model.statusline_announcement.clone(),
                    model.layout.sidebar_side,
                    model.active_tab,
                ),
            };
            (
                model.vim_mode_enabled,
                mode,
                count,
                keys,
                group_title,
                model.statusline.clone(),
                announcement,
                side,
                tab,
                model
                    .conversations
                    .iter()
                    .any(|chat| chat.status == ConversationStatus::Working),
                model
                    .conversations
                    .iter()
                    .filter(|chat| chat.status == ConversationStatus::Finished)
                    .count(),
            )
        };

        let typed = format_typed_keys_with_group(pending_count, &pending_keys, wk_group_title.as_deref());
        let has_typing = !typed.is_empty();
        // The mascot bounces with each key of a chord, and hops when an agent finishes.
        if *last_typed.peek() != typed {
            if has_typing {
                let next = *taps.peek() + 1;
                taps.set(next);
            }
            last_typed.set(typed.clone());
        }
        if *last_finished.peek() != Some(agents_finished) {
            if last_finished.peek().is_some_and(|before| before < agents_finished) {
                let next = *hops.peek() + 1;
                hops.set(next);
            }
            last_finished.set(Some(agents_finished));
        }
        let wake_bump = vim_state.map(|s| *s.wake_bump.read()).unwrap_or(0);
        let arrivals = vim_state.map(|s| *s.arrivals.read()).unwrap_or(0);

        // Wake to full size for STATUSLINE_ACTIVE_MS on mode change, pending key completion, tab change, or vim toggle.
        let activity_key = (
            mode,
            pending_count,
            pending_keys.clone(),
            vim_enabled,
            active_tab,
            wake_bump + arrivals,
        );
        if *last_activity_key.peek() != Some(activity_key.clone()) {
            last_activity_key.set(Some(activity_key));
            if !self.static_preview && !self.force_shrunk {
                let seq = *wake_seq.peek() + 1;
                wake_seq.set(seq);
                recently_active.set_if_modified(true);
                spawn(async move {
                    timer(STATUSLINE_ACTIVE_MS).await;
                    if *wake_seq.peek() == seq {
                        recently_active.set_if_modified(false);
                    }
                });
            }
        }

        // Auto-clear transient announcements after their timeout (unless in static gallery preview).
        let current_announcement_id = announcement.as_ref().map(|a| a.id);
        if *last_announcement_id.peek() != current_announcement_id {
            last_announcement_id.set(current_announcement_id);
            if !self.static_preview
                && let Some(ref ann) = announcement
            {
                let clear_id = ann.id;
                let timeout = Duration::from_millis(ann.timeout_ms.max(400));
                let core = core.clone();
                spawn(async move {
                    timer(timeout).await;
                    if core.model().peek().statusline_announcement.as_ref().map(|a| a.id) == Some(clear_id) {
                        core.invoke_or_log(Command::StatuslineClearAnnouncement);
                    }
                });
            }
        }

        let scrolling = self.force_ducked || vim_state.is_some_and(|s| *s.scrolling.read());
        let (wk_width, wk_height) = vim_state.map(|s| *s.which_key_rect.read()).unwrap_or((0.0, 0.0));
        let panel_clearance = vim_state.map(|s| *s.side_panel_clearance.read()).unwrap_or(0.0);
        let overlay_obstacle = vim_state.and_then(|s| *s.overlay_obstacle.read());
        let (stage_w, stage_h) = vim_state.map(|s| *s.stage_size.read()).unwrap_or((0.0, 0.0));
        let onboarding_open = crate::ui::onboarding::try_use_onboarding().is_some_and(|onboarding| onboarding.is_open());
        let fullscreen = vim_state.is_some_and(|s| *s.fullscreen.read()) || onboarding_open;

        let presence = if self.force_shrunk && vim_enabled && statusline_settings.enabled && !fullscreen {
            StatuslinePresence::Resting
        } else if self.static_preview && vim_enabled && statusline_settings.enabled && !scrolling && !fullscreen {
            match statusline_settings.show {
                StatuslineShow::Never if !has_typing => StatuslinePresence::Gone,
                _ => StatuslinePresence::Active,
            }
        } else {
            resolve_presence_with_window(
                vim_enabled,
                statusline_settings.enabled,
                statusline_settings.show,
                scrolling,
                has_typing,
                *recently_active.read(),
                *pointer_near.read(),
                stage_w,
                fullscreen,
            )
        };

        // Per-part staggered jelly pop-in / pop-out (`VIM-SL-01`): keep mounted while popping out to scale 0.
        let popped_in = matches!(presence, StatuslinePresence::Active | StatuslinePresence::Resting);
        let mut last_pop_in = use_state(|| popped_in);
        let mut pop_entering = use_state(|| popped_in);
        if *last_pop_in.peek() != popped_in {
            last_pop_in.set(popped_in);
            pop_entering.set(popped_in);
        }
        let pop_anim = use_animation_with_dependencies(&popped_in, move |conf, entering| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            if *entering {
                AnimNum::new(0.0, 1.0)
                    .duration(motion::MASCOT_POP_IN)
                    .ease(Ease::Out)
                    .function(Function::Linear)
            } else {
                AnimNum::new(1.0, 0.0)
                    .duration(motion::MASCOT_POP_OUT)
                    .ease(Ease::In)
                    .function(Function::Linear)
            }
        });
        let pop_t = if self.force_ducked && self.static_preview {
            // Mid-pop-out snapshot for gallery preview so the staggered jelly collapse is clearly visible.
            0.35
        } else if self.static_preview {
            if popped_in { 1.0 } else { 0.0 }
        } else {
            pop_anim.get().value().clamp(0.0, 1.0)
        };

        // Dozes off once nothing has been touched for a while, and wakes with the next key or pointer movement.
        let quiet = popped_in && !self.static_preview && !*recently_active.read();
        if *asleep.peek() && !quiet {
            asleep.set(false);
        }
        let doze_key = (quiet, *asleep.read());
        let mut last_doze_key = use_state(|| (false, false));
        if *last_doze_key.peek() != doze_key {
            last_doze_key.set(doze_key);
            let seq = *doze_seq.peek() + 1;
            doze_seq.set(seq);
            if doze_key == (true, false) {
                last_input.set(Instant::now());
                spawn(async move {
                    loop {
                        let left = DOZE_AFTER.saturating_sub(last_input.peek().elapsed());
                        if left.is_zero() {
                            break;
                        }
                        timer(left).await;
                    }
                    if *doze_seq.peek() == seq {
                        asleep.set(true);
                    }
                });
            }
        }
        let mut touched = move || {
            last_input.set(Instant::now());
            if *asleep.peek() {
                asleep.set(false);
            }
        };

        // Smooth shrink / grow spring between full mascot (1.0) and corner badge (0.4) (`VIM-SL-02`).
        let is_resting = presence == StatuslinePresence::Resting;
        let shrink_anim = use_animation_with_dependencies(&is_resting, move |conf, resting| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *resting { (0.0, 1.0) } else { (1.0, 0.0) };
            AnimNum::new(from, to)
                .duration(motion::MASCOT_SHRINK)
                .ease(Ease::Out)
                .function(Function::Linear)
        });
        let shrink_t = if self.static_preview {
            if is_resting { 1.0 } else { 0.0 }
        } else {
            shrink_anim.get().value().clamp(0.0, 1.0)
        };
        let shrunk = if is_resting {
            spring_response(shrink_t, SPRING_WHOLE, 0.52)
        } else {
            1.0 - spring_response(1.0 - shrink_t, SPRING_WHOLE, 0.52)
        };
        let animated_scale = (1.0 + (MASCOT_REST_SCALE - 1.0) * shrunk).clamp(0.25, 1.15);

        let mascot_size = (MASCOT_FULL_SIZE * animated_scale).round().max(32.0);
        let on_right = sidebar_side == SidebarSide::Left;

        // 2D obstacle dodging + pointer-hover step-aside to opposite corner (`VIM-SL-03`, `VIM-SL-05`).
        let is_stepped_aside = !self.static_preview && *pointer_dodged.read() && popped_in;
        let (target_dodge_x, target_dodge_y) = if is_stepped_aside && stage_w > mascot_size + 48.0 {
            let opposite_x = (stage_w - 2.0 * STATUSLINE_CORNER_GAP - mascot_size).max(0.0);
            (opposite_x, 0.0)
        } else if stage_w > 0.0 && stage_h > 0.0 {
            let mut obstacles = Vec::new();
            let edge_w = horizontal_dodge_offset(wk_width, panel_clearance, self.extra_panel_clearance);
            if edge_w > 1.0 {
                let edge_h = if wk_width > 1.0 && wk_height > 1.0 {
                    wk_height + STATUSLINE_CORNER_GAP
                } else {
                    stage_h
                };
                let ox = if on_right { (stage_w - edge_w).max(0.0) } else { 0.0 };
                let oy = (stage_h - edge_h).max(0.0);
                obstacles.push((ox, oy, (edge_w - STATUSLINE_CLEARANCE).max(1.0), edge_h));
            }
            if let Some(obs) = overlay_obstacle {
                obstacles.push(obs);
            }
            let (cur_bw, cur_bh) = {
                let (_, _, w, h) = *statusline_box.peek();
                if w > 1.0 && h > 1.0 {
                    (w, h)
                } else {
                    (mascot_size, mascot_size)
                }
            };
            solve_2d_dodge(stage_w, stage_h, cur_bw, cur_bh, on_right, &obstacles)
        } else {
            (
                horizontal_dodge_offset(wk_width, panel_clearance, self.extra_panel_clearance),
                0.0,
            )
        };

        let mut prev_dodge = use_state(|| (target_dodge_x, target_dodge_y));
        let mut from_dodge = use_state(|| (target_dodge_x, target_dodge_y));
        let mut dodge_seq = use_state(|| 0u64);
        let (pdx, pdy) = *prev_dodge.peek();
        if (pdx - target_dodge_x).abs() > 0.5 || (pdy - target_dodge_y).abs() > 0.5 {
            from_dodge.set((pdx, pdy));
            prev_dodge.set((target_dodge_x, target_dodge_y));
            let next = *dodge_seq.peek() + 1;
            dodge_seq.set(next);
        }
        let d_seq = *dodge_seq.read();
        let (dfx, dfy) = *from_dodge.read();
        let dodge_anim = use_animation_with_dependencies(
            &(
                d_seq,
                dfx.to_bits(),
                dfy.to_bits(),
                target_dodge_x.to_bits(),
                target_dodge_y.to_bits(),
            ),
            move |conf, _| {
                conf.on_creation(OnCreation::Finish);
                conf.on_change(OnChange::Rerun);
                AnimNum::new(0.0, 1.0)
                    .duration(Duration::from_millis(520))
                    .ease(Ease::Out)
                    .function(Function::Linear)
            },
        );
        let (dodge_x, dodge_y) = if self.static_preview {
            (target_dodge_x, target_dodge_y)
        } else {
            let dt = spring_response(dodge_anim.get().value(), SPRING_WHOLE, 0.52);
            (
                (dfx + (target_dodge_x - dfx) * dt).max(0.0),
                (dfy + (target_dodge_y - dfy) * dt).max(0.0),
            )
        };

        // Slight upward rise when typing a key chord (160 ms).
        let rise_anim = use_animation_with_dependencies(&has_typing, move |conf, typing| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *typing {
                (0.0, TYPING_RISE_PX)
            } else {
                (TYPING_RISE_PX, 0.0)
            };
            AnimNum::new(from, to)
                .duration(motion::STATUSLINE_DUCK)
                .ease(Ease::Out)
                .function(motion::ease_out_fn())
        });
        let typing_rise = if self.static_preview {
            if has_typing { TYPING_RISE_PX } else { 0.0 }
        } else {
            rise_anim.get().value()
        };

        if !popped_in && pop_t <= 0.01 {
            return rect().width(Size::px(0.0)).height(Size::px(0.0));
        }

        let position = if on_right {
            Position::new_absolute()
                .right(STATUSLINE_CORNER_GAP + dodge_x)
                .bottom(STATUSLINE_CORNER_GAP + dodge_y)
        } else {
            Position::new_absolute()
                .left(STATUSLINE_CORNER_GAP + dodge_x)
                .bottom(STATUSLINE_CORNER_GAP + dodge_y)
        };

        let pill_fg = theme.color(ThemeRole::StatuslineText);

        let keys_pill = has_typing.then(|| {
            rect().margin(Gaps::new(0.0, 0.0, 2.0, 0.0)).child(
                surface_glass(8.0).variant(GlassVariant::Regular).presence(pop_t).child(
                    rect()
                        .padding(Gaps::new(1.0, 8.0, 1.0, 8.0))
                        .corner_radius(CornerRadius::new_all(8.0))
                        .child(
                            label()
                                .text(typed)
                                .font_size(12.0)
                                .font_weight(FontWeight::BOLD)
                                .font_family("monospace")
                                .max_lines(1)
                                .color(pill_fg),
                        ),
                ),
            )
        });

        // Visually-hidden accessible live-region announcer for mode switches (`VIM-SL-09`, `SL-05`: no visible announcement pill).
        let sr_announcer = rect()
            .width(Size::px(1.0))
            .height(Size::px(1.0))
            .opacity(0.0)
            .overflow(Overflow::Clip)
            .interactive(Interactive::No)
            .a11y_role(AccessibilityRole::Status)
            .a11y_alt(format!("{} mode", mode_name(mode)));

        let mascot_el = rect().offset_y(typing_rise).child(
            VimMascot::new(statusline_settings.mascot, mode)
                .size(mascot_size)
                .pop(pop_t, *pop_entering.read())
                .awake(presence == StatuslinePresence::Active)
                .asleep(*asleep.read())
                .working(agent_working && popped_in)
                .hops(*hops.read())
                .taps(*taps.read())
                .follow_pointer(presence == StatuslinePresence::Active)
                .still(self.static_preview),
        );

        let arrival = ProfileArrival {
            arrivals,
            on_right,
            key: DiffKey::from(&"profile"),
        };
        let pills_group = keys_pill.map(|pill| {
            rect()
                .direction(Direction::Horizontal)
                .cross_align(Alignment::End)
                .spacing(6.0)
                .child(pill)
        });

        let static_preview = self.static_preview;
        let on_global_pointer_move = move |e: Event<PointerEventData>| {
            if static_preview {
                return;
            }
            touched();
            let current_box = *statusline_box.peek();
            let hb = *home_box.peek();
            let active_zone = if hb.2 > 0.0 && hb.3 > 0.0 { hb } else { current_box };
            let (x0, y0, w, h) = active_zone;
            if w <= 0.0 || h <= 0.0 {
                return;
            }
            let px = e.global_location().x as f32;
            let py = e.global_location().y as f32;
            pointer_at.set(Some((px, py)));
            let near = px >= x0 - POINTER_NEAR_PX
                && px <= x0 + w + POINTER_NEAR_PX
                && py >= y0 - POINTER_NEAR_PX
                && py <= y0 + h + POINTER_NEAR_PX;
            if *pointer_near.peek() != near {
                pointer_near.set(near);
                // Keep full mascot awake for 2000ms on pointer wake AND after pointer leaves (`VIM-SL-04`).
                let seq = *wake_seq.peek() + 1;
                wake_seq.set(seq);
                recently_active.set_if_modified(true);
                spawn(async move {
                    timer(STATUSLINE_ACTIVE_MS).await;
                    if *wake_seq.peek() == seq {
                        recently_active.set_if_modified(false);
                    }
                });
            }
            let dodged = should_step_aside(px, py, active_zone, *pointer_dodged.peek());
            if *pointer_dodged.peek() != dodged {
                pointer_dodged.set(dodged);
            }
        };

        // On its way back from a step aside it is not home yet.
        let is_home =
            !is_stepped_aside && (dodge_x - target_dodge_x).abs() < 1.0 && (dodge_y - target_dodge_y).abs() < 1.0;

        let mut container = rect()
            .layer(Layer::OverlayLevel(CHROME_OVERLAY_LEVEL))
            .position(position)
            .interactive(Interactive::No)
            .a11y_role(AccessibilityRole::Status)
            .a11y_alt(mode_name(mode))
            .direction(Direction::Horizontal)
            .cross_align(Alignment::End)
            .spacing(6.0)
            .on_sized(move |e: Event<SizedEventData>| {
                let next = (e.area.min_x(), e.area.min_y(), e.area.width(), e.area.height());
                if *statusline_box.peek() != next {
                    statusline_box.set(next);
                }
                if is_home && !*pointer_dodged.peek() && *home_box.peek() != next {
                    home_box.set(next);
                    // It wakes as the pointer comes near, and may grow over one that has stopped there.
                    let at = *pointer_at.peek();
                    if !static_preview && at.is_some_and(|(px, py)| should_step_aside(px, py, next, false)) {
                        pointer_dodged.set(true);
                    }
                }
            })
            .on_global_pointer_move(on_global_pointer_move)
            .on_global_key_down(move |_: Event<KeyboardEventData>| touched())
            .child(sr_announcer);

        if on_right {
            container = container.child(arrival).maybe_child(pills_group).child(mascot_el);
        } else {
            container = container.child(mascot_el).child(arrival).maybe_child(pills_group);
        }
        container
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// How long the profile's name stays beside the mascot.
const ARRIVAL_SHOWN: Duration = Duration::from_millis(1900);

/// Whose window this is, said beside the mascot when somebody arrives at it: vim mode takes the window's colour for
/// its modes, so that doesn't tell one profile's window from another's.
#[derive(Clone, PartialEq)]
struct ProfileArrival {
    arrivals: u64,
    on_right: bool,
    key: DiffKey,
}

impl Component for ProfileArrival {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let still = use_glass_appearance().reduce_motion;
        let mut shown = use_state(|| false);
        let mut seen = use_state(|| 0u64);
        let mut life = use_transition(0.0);
        if *seen.peek() != self.arrivals {
            let arrival = self.arrivals;
            seen.set(arrival);
            shown.set(true);
            spawn(async move {
                timer(ARRIVAL_SHOWN).await;
                if *seen.peek() == arrival {
                    shown.set(false);
                }
            });
        }
        let target = if *shown.read() { 1.0 } else { 0.0 };
        if life.target() != target {
            life.set(target, if still { 0.0 } else { 0.3 }, EASE);
        }
        let there = life.value();
        let profile = core.model().read().profile_manager.active().cloned();
        let Some(profile) = profile.filter(|_| there > 0.01) else {
            return rect().width(Size::px(0.0)).height(Size::px(0.0)).into_element();
        };
        let slide = (1.0 - there) * if self.on_right { 14.0 } else { -14.0 };
        rect()
            .height(Size::px(MASCOT_FULL_SIZE))
            .center()
            .offset_x(slide)
            .child(
                surface_glass(20.0).presence(there).child(
                    rect()
                        .a11y_role(AccessibilityRole::Status)
                        .a11y_alt(format!("Profile: {}", profile.name))
                        .height(Size::px(40.0))
                        .max_width(Size::px(260.0))
                        .padding(Gaps::new(0.0, 16.0, 0.0, 9.0))
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(9.0)
                        .child(crate::ui::profiles::ProfileMark::of(&profile).size(22.0))
                        .child(
                            label()
                                .text(profile.name.clone())
                                .font_size(14.0)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis)
                                .color(theme.color(ThemeRole::Text)),
                        ),
                ),
            )
            .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_statusline_presence_across_settings_and_activity() {
        assert_eq!(
            resolve_presence(false, true, StatuslineShow::Always, false, false, true, false),
            StatuslinePresence::Gone
        );
        assert_eq!(
            resolve_presence(true, true, StatuslineShow::Shrink, true, true, true, true),
            StatuslinePresence::Tucked
        );
        assert_eq!(
            resolve_presence(true, true, StatuslineShow::Shrink, false, false, false, false),
            StatuslinePresence::Resting
        );
        assert_eq!(
            resolve_presence(true, true, StatuslineShow::Shrink, false, false, false, true),
            StatuslinePresence::Active
        );
        assert_eq!(
            resolve_presence(true, true, StatuslineShow::Always, false, false, false, false),
            StatuslinePresence::Active
        );
        assert_eq!(
            resolve_presence(true, true, StatuslineShow::Never, false, false, false, false),
            StatuslinePresence::Gone
        );
        assert_eq!(
            resolve_presence(true, true, StatuslineShow::Never, false, true, false, false),
            StatuslinePresence::Active
        );
    }

    #[test]
    fn horizontal_dodge_clears_which_key_and_panels() {
        assert_eq!(horizontal_dodge_offset(0.0, 0.0, 0.0), 0.0);
        assert_eq!(horizontal_dodge_offset(320.0, 0.0, 0.0), 332.0);
        assert_eq!(horizontal_dodge_offset(200.0, 360.0, 0.0), 372.0);
    }

    #[test]
    fn formats_count_and_pending_keys() {
        assert_eq!(format_typed_keys(Some(3), &["g".to_string()]), "3g");
        assert_eq!(
            format_typed_keys(None, &["<Space>".to_string(), "a".to_string()]),
            "<Space>a"
        );
        assert_eq!(format_typed_keys(None, &[]), "");
        assert_eq!(
            format_typed_keys_with_group(None, &["<Space>".to_string(), "a".to_string()], Some("+ai")),
            "<Space>a +ai"
        );
        assert_eq!(
            format_typed_keys_with_group(None, &["<Space>".to_string(), "a".to_string()], Some("SPC » a +ai")),
            "<Space>a +ai"
        );
        assert_eq!(
            format_typed_keys_with_group(None, &["<Space>".to_string()], Some("SPC")),
            "<Space>"
        );
        assert_eq!(effective_statusline_mode(InputMode::Explorer, false), InputMode::Visual);
        assert_eq!(
            effective_statusline_mode(InputMode::Explorer, true),
            InputMode::Explorer
        );
        assert_eq!(
            resolve_presence_with_window(
                true,
                true,
                StatuslineShow::Always,
                false,
                false,
                false,
                false,
                640.0,
                false
            ),
            StatuslinePresence::Resting
        );
        assert_eq!(
            resolve_presence_with_window(
                true,
                true,
                StatuslineShow::Always,
                false,
                false,
                true,
                false,
                1280.0,
                true
            ),
            StatuslinePresence::Gone
        );
        // Step aside with 8px hysteresis.
        assert!(should_step_aside(1050.0, 750.0, (1000.0, 700.0, 132.0, 132.0), false));
        assert!(should_step_aside(995.0, 750.0, (1000.0, 700.0, 132.0, 132.0), true));
        assert!(!should_step_aside(995.0, 750.0, (1000.0, 700.0, 132.0, 132.0), false));
        // 2D obstacle solver: prefers horizontal dodge, falls back vertically when horizontal is blocked.
        let (dx, dy) = solve_2d_dodge(1000.0, 700.0, 132.0, 132.0, true, &[(720.0, 420.0, 268.0, 268.0)]);
        assert!(dx > 200.0 && dy == 0.0, "expected horizontal dodge, got ({dx}, {dy})");
        let (dx2, dy2) = solve_2d_dodge(400.0, 700.0, 132.0, 132.0, true, &[(0.0, 500.0, 400.0, 200.0)]);
        assert!(dy2 > 150.0, "expected vertical fallback, got ({dx2}, {dy2})");
    }
}
