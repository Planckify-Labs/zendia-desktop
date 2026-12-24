/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The settings window: one sheet of glass with a tile of pages beside the page's own tiles, laid out as Control Center
//! is (`LiquidGlassEverywhere.md`, "Settings"). Also what opens it as a window of its own
//! (`WinitPlatformExt::launch_window`).

pub mod controls;
pub mod extensions_and_services;
pub mod general;
pub mod languages;
pub mod look_and_feel;
pub mod passwords;
pub mod permissions;
pub mod privacy;
pub mod search;
pub mod search_results;
pub mod shortcuts;
pub mod sidebar;
pub mod sync;
pub mod tabs_and_spaces;
pub mod tiles;
pub mod zendia_groups;

use crate::ui::core_view::{use_core, use_provide_core_with_observer};
use crate::ui::kit::tile::well_color;
use crate::ui::kit::{Icon, IconButton, IconSize, TextField, try_use_text_focus, use_provide_text_focus};
use crate::ui::settings::controls::SettingsPalette;
use crate::ui::settings::extensions_and_services::ExtensionsAndServicesGroup;
use crate::ui::settings::look_and_feel::LookAndFeelGroup;
use crate::ui::settings::search_results::SettingsSearchResults;
use crate::ui::settings::sidebar::{SIDEBAR_EDGE, SettingsSidebar};
use crate::ui::settings::tabs_and_spaces::{GlanceGroup, SpacesGroup, TabManagementGroup};
use crate::ui::settings::tiles::{PAGE_WIDTH, PageStage, SettingsPage, SettingsRoom};
use crate::ui::settings::zendia_groups::{AgentsSettingsGroup, VimSettingsGroup, WebChatSettingsGroup};
use crate::ui::theme::{ThemeRole, use_provide_theme};
use crate::ui::vim::{StatuslineInput, VimStatusline, VimStatuslineState, use_provide_vim_statusline_state};
use freya::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::InputMode;
use zendia_browser_core::settings::SettingsGroupId;

/// Context exposing active `s` jump-label hints inside [`SettingsView`] (`PG-01`).
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct SettingsVimJumpContext {
    pub active: State<bool>,
}

const SETTINGS_GROUP_HINT_KEYS: &[(SettingsGroupId, &str)] = &[
    (SettingsGroupId::General, "c"),
    (SettingsGroupId::Privacy, "v"),
    (SettingsGroupId::Search, "a"),
    (SettingsGroupId::LookAndFeel, "s"),
    (SettingsGroupId::TabManagement, "d"),
    (SettingsGroupId::Spaces, "f"),
    (SettingsGroupId::Glance, "g"),
    (SettingsGroupId::Vim, "h"),
    (SettingsGroupId::Agents, "l"),
    (SettingsGroupId::WebChat, "q"),
    (SettingsGroupId::Downloads, "o"),
    (SettingsGroupId::Extensions, "e"),
    (SettingsGroupId::Passwords, "p"),
    (SettingsGroupId::Permissions, "n"),
    (SettingsGroupId::Shortcuts, "k"),
];

pub(crate) fn settings_vim_hint_for_group(group: SettingsGroupId) -> Option<String> {
    let ctx = try_consume_context::<SettingsVimJumpContext>()?;
    if !*ctx.active.read() {
        return None;
    }
    SETTINGS_GROUP_HINT_KEYS
        .iter()
        .find_map(|(g, key)| (*g == group).then(|| (*key).to_string()))
}

pub(crate) fn settings_vim_hint_for_link(link: &str) -> Option<String> {
    let ctx = try_consume_context::<SettingsVimJumpContext>()?;
    if !*ctx.active.read() {
        return None;
    }
    match link {
        "ladybird" => Some("r".to_string()),
        "about" => Some("u".to_string()),
        _ => None,
    }
}

/// Shared handle coordinating a second OS settings window opened from the main browser window.
#[derive(Clone)]
pub struct SettingsWindowHost {
    window_id: Arc<Mutex<Option<freya::winit::window::WindowId>>>,
    group_tx: Arc<Mutex<Option<async_channel::Sender<SettingsGroupId>>>>,
}

impl Default for SettingsWindowHost {
    fn default() -> Self {
        Self::new()
    }
}

impl SettingsWindowHost {
    pub fn new() -> Self {
        Self {
            window_id: Arc::new(Mutex::new(None)),
            group_tx: Arc::new(Mutex::new(None)),
        }
    }

    /// Opens the native Settings window as a real second OS window via Freya 0.5.4's `WinitPlatformExt::launch_window`,
    /// or focuses the already-open Settings window and switches it to `group`.
    pub fn open_os_window(&self, core: Arc<dyn BrowserCore>, group: Option<SettingsGroupId>) {
        let target_group = group.unwrap_or(SettingsGroupId::LookAndFeel);
        let existing = *self.window_id.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(win_id) = existing {
            if let Some(tx) = self.group_tx.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                let _ = tx.try_send(target_group);
            }
            Platform::get().focus_window(win_id);
            return;
        }

        let (tx, rx) = async_channel::unbounded();
        *self.group_tx.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);

        let window_id_slot = Arc::clone(&self.window_id);
        let window_id_on_close = Arc::clone(&self.window_id);
        let group_tx_on_close = Arc::clone(&self.group_tx);
        let closed = Arc::new(AtomicBool::new(false));
        let closed_for_app = Arc::clone(&closed);
        let closed_on_close = Arc::clone(&closed);

        spawn_global(async move {
            let app = SettingsOsWindowApp {
                core,
                initial_group: target_group,
                group_rx: rx,
                window_id_slot: Arc::clone(&window_id_slot),
                group_tx_slot: Arc::clone(&group_tx_on_close),
                closed: closed_for_app,
            };
            let glass = crate::ui::chrome::window_glass_enabled();
            let config = crate::ui::identity::window_config(app)
                // See-through, so the window is glass over the desktop as the main window is.
                .with_transparency(glass)
                .with_background(if glass { Color::TRANSPARENT } else { Color::WHITE })
                .with_title("Zendia Settings")
                .with_size(1080.0, 800.0)
                .with_min_size(760.0, 520.0)
                .with_on_close(move |_, _| {
                    closed_on_close.store(true, Ordering::Release);
                    *window_id_on_close.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    *group_tx_on_close.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    CloseDecision::Close
                });
            let launched_id = Platform::get().launch_window(config).await;
            let mut slot = window_id_slot.lock().unwrap_or_else(|e| e.into_inner());
            if !closed.load(Ordering::Acquire) {
                *slot = Some(launched_id);
            }
        });
    }

    /// Closes the secondary Settings OS window if it is currently open.
    pub fn close_os_window(&self) {
        let existing = self.window_id.lock().unwrap_or_else(|e| e.into_inner()).take();
        *self.group_tx.lock().unwrap_or_else(|e| e.into_inner()) = None;
        if let Some(win_id) = existing {
            Platform::get().close_window(win_id);
        }
    }
}

/// Installs [`SettingsWindowHost`] into Freya context for the browser window.
pub fn use_provide_settings_host() -> SettingsWindowHost {
    let host = use_hook(SettingsWindowHost::new);
    use_provide_context({
        let host = host.clone();
        move || host
    })
}

/// Standalone Freya `App` mounted inside the secondary OS Settings window.
struct SettingsOsWindowApp {
    core: Arc<dyn BrowserCore>,
    initial_group: SettingsGroupId,
    group_rx: async_channel::Receiver<SettingsGroupId>,
    /// The host's record of the open window, cleared when this window goes however it closes: Escape closes it with
    /// `Platform::close_window`, which runs no `with_on_close`, and a stale id would make Settings never open again.
    window_id_slot: Arc<Mutex<Option<freya::winit::window::WindowId>>>,
    group_tx_slot: Arc<Mutex<Option<async_channel::Sender<SettingsGroupId>>>>,
    closed: Arc<AtomicBool>,
}

impl App for SettingsOsWindowApp {
    fn render(&self) -> impl IntoElement {
        let core = use_provide_core_with_observer(Arc::clone(&self.core), |_| {});
        let _theme_state = use_provide_theme(&core);
        // Desktop & persisted Liquid Glass appearance (LiquidGlassPort.md).
        let _appearance = crate::ui::theme::use_browser_glass_appearance(&core);
        let _text_focus = use_provide_text_focus();
        let mut active_group = use_state(|| self.initial_group);
        let search_query = use_state(String::new);
        use_drop({
            let window_id_slot = Arc::clone(&self.window_id_slot);
            let group_tx_slot = Arc::clone(&self.group_tx_slot);
            let closed = Arc::clone(&self.closed);
            let own_id = Platform::window_id();
            move || {
                closed.store(true, Ordering::Release);
                let mut slot = window_id_slot.lock().unwrap_or_else(|e| e.into_inner());
                if *slot == Some(own_id) {
                    *slot = None;
                    *group_tx_slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
                }
            }
        });

        use_hook({
            let rx = self.group_rx.clone();
            move || {
                spawn_in_window(async move {
                    while let Ok(next_group) = rx.recv().await {
                        active_group.set_if_modified(next_group);
                    }
                });
            }
        });

        SettingsView::new(active_group, search_query).closable_os_window(true)
    }
}

/// Whether the Settings view is drawn as its own glass window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SettingsGlassWindow(pub bool);

/// Complete native Settings UI surface usable both inside its own OS window and embedded in `zendia-gallery`.
#[derive(Clone, PartialEq)]
pub struct SettingsView {
    pub active_group: State<SettingsGroupId>,
    pub search_query: State<String>,
    pub closable_os_window: bool,
    key: DiffKey,
}

impl KeyExt for SettingsView {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl SettingsView {
    pub fn new(active_group: State<SettingsGroupId>, search_query: State<String>) -> Self {
        Self {
            active_group,
            search_query,
            closable_os_window: false,
            key: DiffKey::None,
        }
    }

    pub fn closable_os_window(mut self, closable: bool) -> Self {
        self.closable_os_window = closable;
        self
    }
}

impl Component for SettingsView {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        // The theme as it is set. `use_theme` would read the ink this component provides below, which follows the canvas,
        // which follows the theme: a page that is light would stay light when the scheme turns dark.
        let raw_theme = crate::ui::theme::ink::use_raw_theme();
        let text_focus = try_use_text_focus();
        let palette = SettingsPalette::for_scheme(raw_theme.scheme);
        // In its own window Settings is glass over the desktop, as the main window is: one sheet of it, frosted as a
        // content pane, with every tile a fill on it (LiquidGlassEverywhere.md).
        let glass_window = self.closable_os_window && crate::ui::chrome::window_glass_enabled();
        let glass_appearance = crate::ui::liquid_glass::use_glass_appearance();
        let glass_tokens = crate::ui::theme::glass_tokens_for(raw_theme.scheme);
        let pane_alpha = if glass_window {
            crate::ui::liquid_glass::window_pane_alpha(&glass_appearance)
        } else {
            1.0
        };
        // Everything on it reads ink solved against the sheet over anything at all (InkSystem.md, section 5).
        let canvas = crate::ui::theme::ink::rgb(crate::ui::theme::Rgba::rgb(
            palette.canvas_bg.r(),
            palette.canvas_bg.g(),
            palette.canvas_bg.b(),
        ));
        let surface = crate::ui::theme::ink::use_optional_ink_surface(
            crate::ui::theme::ink::window_ink_enabled()
                .then(|| crate::ui::liquid_glass::ink::Backdrop::coat(&[canvas], pane_alpha)),
        );
        let theme = surface.theme.clone();
        let search_a11y_id = use_hook(AccessibilityId::new_unique);
        let search_focus = use_focus(search_a11y_id);
        let mut search_focus_seq = use_state(|| 0u64);
        let mut view_width = use_state(|| 1080.0_f32);
        let mut view_height = use_state(|| 800.0_f32);
        let mut page_width = use_state(|| PAGE_WIDTH);
        use_provide_context(move || SettingsRoom(page_width));
        let mut content_height = use_state(|| 1200.0_f32);
        let mut scroll_controller = use_scroll_controller(ScrollConfig::default);
        let mut active_group = self.active_group;
        let mut search_query = self.search_query;
        use_provide_context(move || SettingsPage(active_group));

        // Native Settings vim state (`PG-01`): `s` jump labels, `gg`/`gt`/`gT` prefix, count buffer, and statusline.
        let jump_active = use_state(|| false);
        use_provide_context(move || SettingsVimJumpContext { active: jump_active });
        let extension_sites = crate::ui::extensions::sites::use_provide_extension_sites_state();
        let mut pending_g = use_state(|| false);
        let mut count_buf = use_state(String::new);
        let statusline = use_provide_vim_statusline_state();
        let vim_enabled = core.model().read().vim_mode_enabled;

        let current_group = *active_group.read();
        let current_query = search_query.read().clone();
        let is_searching = !current_query.trim().is_empty();
        let closable = self.closable_os_window;

        // Reset scroll to top whenever the active group or search-active state changes (`SET-04`).
        let mut last_scroll_key = use_state(|| (current_group, is_searching));
        if *last_scroll_key.peek() != (current_group, is_searching) {
            last_scroll_key.set((current_group, is_searching));
            scroll_controller.scroll_to_y(0);
        }

        let compact = *view_width.read() < 880.0;
        let search_focused = search_focus() != Focus::Not;
        let any_field_focused = search_focused || text_focus.is_some_and(|tf| tf.is_any_focused());

        let wake_statusline = move || statusline.wake();

        let core_keys = core.clone();
        let on_global_key_down = move |e: Event<KeyboardEventData>| {
            // Keyboard Shortcuts is recording a key: every key belongs to it (Escape cancels the recording).
            if crate::ui::settings::shortcuts::is_recording() {
                return;
            }
            let modal_open = {
                let m = core_keys.model().peek();
                (m.privacy.clear_dialog.open && m.privacy.clear_dialog.opened_from_settings)
                    || m.privacy.certificates_open
                    || extension_sites.0.peek().is_some()
            };
            if modal_open {
                return;
            }
            if e.modifiers.intersects(Modifiers::CONTROL | Modifiers::META) && e.code == Code::KeyF {
                e.stop_propagation();
                e.prevent_default();
                let mut ja = jump_active;
                ja.set_if_modified(false);
                pending_g.set_if_modified(false);
                count_buf.set_if_modified(String::new());
                let next = search_focus_seq.peek().wrapping_add(1);
                search_focus_seq.set(next);
                search_a11y_id.request_focus();
                wake_statusline();
                return;
            }

            let field_focused_now = search_a11y_id.is_focused() || text_focus.is_some_and(|tf| tf.is_any_focused());

            if matches!(e.key, Key::Named(NamedKey::Escape)) {
                e.stop_propagation();
                let mut ja = jump_active;
                if *ja.peek() {
                    ja.set(false);
                    wake_statusline();
                    return;
                }
                if *pending_g.peek() || !count_buf.peek().is_empty() {
                    pending_g.set_if_modified(false);
                    count_buf.set_if_modified(String::new());
                    wake_statusline();
                    return;
                }
                if field_focused_now {
                    search_a11y_id.request_unfocus();
                    if let Some(tf) = text_focus {
                        tf.blur_all();
                    }
                    wake_statusline();
                    return;
                }
                if !search_query.peek().is_empty() {
                    search_query.set(String::new());
                } else if closable {
                    Platform::get().close_window(Platform::window_id());
                }
                return;
            }

            if !vim_enabled || field_focused_now {
                return;
            }

            // Active `s` jump labels inside Settings (`PG-01`).
            if *jump_active.peek() {
                if crate::input::key_stroke_from_event(&e.key, e.code, e.modifiers).is_none() {
                    return;
                }
                e.stop_propagation();
                e.prevent_default();
                let mut ja = jump_active;
                ja.set(false);
                wake_statusline();
                if !e
                    .modifiers
                    .intersects(Modifiers::CONTROL | Modifiers::ALT | Modifiers::META)
                    && let Key::Character(ch) = &e.key
                {
                    let lower = ch.to_ascii_lowercase();
                    if lower == "a" {
                        let next = search_focus_seq.peek().wrapping_add(1);
                        search_focus_seq.set(next);
                        search_a11y_id.request_focus();
                    } else if lower == "r" {
                        core_keys.invoke_or_log(Command::TabNew {
                            url: Some("about:settings".to_string()),
                            after: None,
                            activate: true,
                        });
                    } else if lower == "u" {
                        core_keys.invoke_or_log(Command::AppAbout);
                    } else if let Some(&(grp, _)) = SETTINGS_GROUP_HINT_KEYS.iter().find(|(_, k)| *k == lower) {
                        search_query.set(String::new());
                        active_group.set(grp);
                    }
                }
                return;
            }

            let ctrl_only = e.modifiers == Modifiers::CONTROL;
            let plain = !e
                .modifiers
                .intersects(Modifiers::CONTROL | Modifiers::ALT | Modifiers::META);

            let take_count = |buf: &mut State<String>| -> i32 {
                let raw = buf.peek().clone();
                buf.set_if_modified(String::new());
                raw.parse::<i32>().unwrap_or(1).clamp(1, 999)
            };
            let scroll_by = |sc: &mut ScrollController, dy: i32, view_h: f32, content_h: f32| {
                let (_, raw_y): (i32, i32) = (*sc).into();
                let cur_y = (-raw_y).max(0);
                let max_y = (content_h - view_h).max(0.0).round() as i32;
                let next_y = (cur_y + dy).clamp(0, max_y);
                let _ = sc.scroll_to_y(-next_y);
            };
            let step_group = |delta: isize, grp_state: &mut State<SettingsGroupId>, sq: &mut State<String>| {
                let all = SettingsGroupId::ALL;
                let idx = all.iter().position(|g| *g == *grp_state.peek()).unwrap_or(0) as isize;
                let next = (idx + delta).rem_euclid(all.len() as isize) as usize;
                sq.set(String::new());
                grp_state.set(all[next]);
            };

            if ctrl_only {
                let vh = (*view_height.peek()).max(240.0);
                let ch = (*content_height.peek()).max(vh);
                let is_key = |code: Code, c: &str| {
                    e.code == code || matches!(&e.key, Key::Character(k) if k.eq_ignore_ascii_case(c))
                };
                if is_key(Code::KeyD, "d") {
                    e.stop_propagation();
                    e.prevent_default();
                    pending_g.set_if_modified(false);
                    let n = take_count(&mut count_buf);
                    scroll_by(&mut scroll_controller, ((vh * 0.5) as i32) * n, vh, ch);
                    wake_statusline();
                } else if is_key(Code::KeyU, "u") {
                    e.stop_propagation();
                    e.prevent_default();
                    pending_g.set_if_modified(false);
                    let n = take_count(&mut count_buf);
                    scroll_by(&mut scroll_controller, -((vh * 0.5) as i32) * n, vh, ch);
                    wake_statusline();
                } else if is_key(Code::KeyF, "f") {
                    // Handled above when Ctrl+F focuses search.
                } else if is_key(Code::KeyB, "b") {
                    e.stop_propagation();
                    e.prevent_default();
                    pending_g.set_if_modified(false);
                    let n = take_count(&mut count_buf);
                    scroll_by(&mut scroll_controller, -((vh * 0.9) as i32) * n, vh, ch);
                    wake_statusline();
                }
                return;
            }

            if !plain {
                return;
            }

            let vh = (*view_height.peek()).max(240.0);
            let ch = (*content_height.peek()).max(vh);

            if *pending_g.peek() {
                pending_g.set(false);
                if let Key::Character(k) = &e.key {
                    e.stop_propagation();
                    e.prevent_default();
                    let n = take_count(&mut count_buf);
                    match k.as_str() {
                        "g" => {
                            let _ = scroll_controller.scroll_to_y(0);
                        }
                        "t" => step_group(n as isize, &mut active_group, &mut search_query),
                        "T" => step_group(-(n as isize), &mut active_group, &mut search_query),
                        _ => {}
                    }
                    wake_statusline();
                }
                return;
            }

            match &e.key {
                Key::Character(d) if d.len() == 1 && d.as_bytes()[0].is_ascii_digit() => {
                    let digit = d.as_bytes()[0] as char;
                    if digit != '0' || !count_buf.peek().is_empty() {
                        e.stop_propagation();
                        e.prevent_default();
                        let mut cur = count_buf.peek().clone();
                        if cur.len() < 3 {
                            cur.push(digit);
                            count_buf.set(cur);
                        }
                        wake_statusline();
                    }
                }
                Key::Character(k) if k == "j" => {
                    e.stop_propagation();
                    e.prevent_default();
                    let n = take_count(&mut count_buf);
                    scroll_by(&mut scroll_controller, 60 * n, vh, ch);
                    wake_statusline();
                }
                Key::Named(NamedKey::ArrowDown) => {
                    e.stop_propagation();
                    e.prevent_default();
                    let n = take_count(&mut count_buf);
                    scroll_by(&mut scroll_controller, 60 * n, vh, ch);
                }
                Key::Character(k) if k == "k" => {
                    e.stop_propagation();
                    e.prevent_default();
                    let n = take_count(&mut count_buf);
                    scroll_by(&mut scroll_controller, -60 * n, vh, ch);
                    wake_statusline();
                }
                Key::Named(NamedKey::ArrowUp) => {
                    e.stop_propagation();
                    e.prevent_default();
                    let n = take_count(&mut count_buf);
                    scroll_by(&mut scroll_controller, -60 * n, vh, ch);
                }
                Key::Character(k) if k == "G" => {
                    e.stop_propagation();
                    e.prevent_default();
                    let _ = take_count(&mut count_buf);
                    let max_y = (ch - vh).max(0.0).round() as i32;
                    scroll_controller.scroll_to_y(-max_y);
                    wake_statusline();
                }
                Key::Character(k) if k == "g" => {
                    e.stop_propagation();
                    e.prevent_default();
                    pending_g.set(true);
                    wake_statusline();
                }
                Key::Character(k) if k == "J" => {
                    e.stop_propagation();
                    e.prevent_default();
                    let n = take_count(&mut count_buf);
                    step_group(n as isize, &mut active_group, &mut search_query);
                    wake_statusline();
                }
                Key::Character(k) if k == "K" => {
                    e.stop_propagation();
                    e.prevent_default();
                    let n = take_count(&mut count_buf);
                    step_group(-(n as isize), &mut active_group, &mut search_query);
                    wake_statusline();
                }
                Key::Character(k) if k == "/" || k == "i" => {
                    e.stop_propagation();
                    e.prevent_default();
                    count_buf.set_if_modified(String::new());
                    let next = search_focus_seq.peek().wrapping_add(1);
                    search_focus_seq.set(next);
                    search_a11y_id.request_focus();
                    wake_statusline();
                }
                Key::Character(k) if k == "s" => {
                    e.stop_propagation();
                    e.prevent_default();
                    count_buf.set_if_modified(String::new());
                    let mut ja = jump_active;
                    ja.set(true);
                    wake_statusline();
                }
                Key::Character(k) if k == "q" => {
                    e.stop_propagation();
                    e.prevent_default();
                    count_buf.set_if_modified(String::new());
                    if closable {
                        Platform::get().close_window(Platform::window_id());
                    }
                }
                _ => {}
            }
        };

        let content_el: Element = if is_searching {
            SettingsSearchResults {
                query: current_query.clone(),
                on_clear: EventHandler::new(move |_| search_query.set(String::new())),
                on_jump_group: EventHandler::new(move |group| {
                    search_query.set(String::new());
                    active_group.set(group);
                }),
            }
            .into_element()
        } else {
            match current_group {
                SettingsGroupId::General => crate::ui::settings::general::GeneralGroup.into_element(),
                SettingsGroupId::Privacy => crate::ui::settings::privacy::PrivacyGroup.into_element(),
                SettingsGroupId::Search => crate::ui::settings::search::SearchGroup.into_element(),
                SettingsGroupId::LookAndFeel => LookAndFeelGroup.into_element(),
                SettingsGroupId::TabManagement => TabManagementGroup.into_element(),
                SettingsGroupId::Spaces => SpacesGroup.into_element(),
                SettingsGroupId::Glance => GlanceGroup.into_element(),
                SettingsGroupId::Vim => VimSettingsGroup.into_element(),
                SettingsGroupId::Agents => AgentsSettingsGroup.into_element(),
                SettingsGroupId::WebChat => WebChatSettingsGroup.into_element(),
                SettingsGroupId::Downloads => {
                    crate::ui::downloads::settings::DownloadsSettingsGroup::default().into_element()
                }
                SettingsGroupId::Extensions => ExtensionsAndServicesGroup.into_element(),
                SettingsGroupId::Passwords => crate::ui::settings::passwords::PasswordsGroup.into_element(),
                SettingsGroupId::Permissions => crate::ui::settings::permissions::PermissionsGroup.into_element(),
                SettingsGroupId::Shortcuts => crate::ui::settings::shortcuts::ShortcutsGroup.into_element(),
                SettingsGroupId::Sync => crate::ui::settings::sync::SyncGroup.into_element(),
            }
        };

        let show_search_jump_badge = *jump_active.read();
        let search_bar = rect()
            .width(Size::fill())
            .height(Size::px(36.0))
            .padding(Gaps::new(0.0, 7.0, 0.0, 12.0))
            .corner_radius(CornerRadius::new_all(18.0))
            .background(well_color(&theme))
            .border(
                Border::new()
                    .width(1.5)
                    .alignment(BorderAlignment::Inner)
                    .fill(if search_focused {
                        theme.color(ThemeRole::FocusRing)
                    } else {
                        Color::TRANSPARENT
                    }),
            )
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(8.0)
            .child(Icon::new("search").size(IconSize::Regular).role(ThemeRole::TextMuted))
            .child(
                rect().width(Size::flex(1.0)).font_size(13.0).child(
                    TextField::new(search_query)
                        .a11y_id(search_a11y_id)
                        .select_all_on_open(true)
                        .select_all_seq(*search_focus_seq.read())
                        .placeholder("Find in Settings")
                        .width(Size::fill())
                        .padding(Gaps::new(0.0, 2.0, 0.0, 2.0))
                        .background(Color::TRANSPARENT)
                        .focus_background(Color::TRANSPARENT)
                        .color(theme.color(ThemeRole::Text))
                        .placeholder_color(theme.color(ThemeRole::TextMuted)),
                ),
            )
            .maybe_child(show_search_jump_badge.then(|| {
                rect()
                    .height(Size::px(16.0))
                    .padding(Gaps::new(0.0, 5.0, 0.0, 5.0))
                    .corner_radius(CornerRadius::new_all(4.0))
                    .background(theme.color(ThemeRole::Hint))
                    .center()
                    .child(
                        label()
                            .text("a")
                            .font_size(11.0)
                            .font_weight(FontWeight::BOLD)
                            .font_family("monospace")
                            .color(theme.color(ThemeRole::HintText)),
                    )
            }))
            .maybe_child(is_searching.then(|| {
                IconButton::new("close", "Clear search")
                    .size(22.0)
                    .icon_size(IconSize::Regular)
                    .on_press(move |_| search_query.set(String::new()))
            }));

        let h_pad = if compact { 14.0 } else { 26.0 };

        let settings_mode = if any_field_focused {
            InputMode::Insert
        } else {
            InputMode::Normal
        };
        let mut typed = count_buf.read().clone();
        if *pending_g.read() {
            typed.push('g');
        }

        use_provide_context(|| SettingsGlassWindow(glass_window));
        let page_key = if is_searching { "search" } else { current_group.as_str() };
        rect()
            .width(Size::fill())
            .height(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .background(palette.canvas_bg.with_a((pane_alpha * 255.0).round() as u8))
            .color(surface.text_colour())
            .on_sized(move |e: Event<SizedEventData>| {
                let w = e.area.width();
                let h = e.area.height();
                if w > 0.0 && (*view_width.peek() - w).abs() > 1.0 {
                    view_width.set(w);
                }
                if h > 0.0 && (*view_height.peek() - h).abs() > 1.0 {
                    view_height.set(h);
                }
            })
            .on_global_key_down(on_global_key_down)
            .child(SettingsSidebar {
                active_group: current_group,
                searching: is_searching,
                compact,
                search: search_bar.into_element(),
                on_select_group: EventHandler::new(move |group| {
                    search_query.set(String::new());
                    active_group.set(group);
                }),
            })
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .height(Size::fill())
                    .child(
                        ScrollView::new_controlled(scroll_controller)
                            .width(Size::fill())
                            .height(Size::fill())
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .padding(Gaps::new(SIDEBAR_EDGE, h_pad, 32.0, h_pad))
                                    .cross_align(Alignment::center())
                                    .on_sized(move |e: Event<SizedEventData>| {
                                        let h = e.area.height();
                                        if h > 0.0 && (*content_height.peek() - h).abs() > 1.0 {
                                            content_height.set(h);
                                        }
                                    })
                                    .child(
                                        rect()
                                            .width(Size::fill())
                                            .max_width(Size::px(PAGE_WIDTH))
                                            .on_sized(move |e: Event<SizedEventData>| {
                                                let w = e.area.width();
                                                if w > 0.0 && (*page_width.peek() - w).abs() > 0.5 {
                                                    page_width.set(w);
                                                }
                                            })
                                            .child(PageStage {
                                                page: content_el,
                                                key: DiffKey::from(&page_key),
                                            }),
                                    ),
                            ),
                    )
                    // Over the page alone, so the mascot steps aside to the page's other corner, never onto the list.
                    .child(SettingsStatusline {
                        input: StatuslineInput {
                            mode: settings_mode,
                            typed,
                        },
                        state: statusline,
                        scroll: scroll_controller,
                    }),
            )
            .child(crate::ui::privacy::ClearDataDialogOverlay::for_settings())
            .child(crate::ui::privacy::CertificatesDialogOverlay)
            .child(crate::ui::extensions::sites::ExtensionSitesLayer)
            .maybe_child(glass_window.then(|| crate::ui::liquid_glass::WindowGlass::new(glass_tokens)))
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// The mascot over a page of Settings: the main window's, so it wakes, ducks and steps aside as it does there.
#[derive(Clone, PartialEq)]
struct SettingsStatusline {
    input: StatuslineInput,
    state: VimStatuslineState,
    scroll: ScrollController,
}

impl Component for SettingsStatusline {
    fn render(&self) -> impl IntoElement {
        let state = self.state;
        // It ducks while the page scrolls, by the wheel or by the keys.
        let at = self.scroll.position().y;
        let mut last_at = use_state(|| at);
        if *last_at.peek() != at {
            last_at.set(at);
            state.notify_page_scroll();
        }
        rect()
            .position(Position::new_absolute().top(0.0).left(0.0))
            .width(Size::percent(100.0))
            .height(Size::percent(100.0))
            .interactive(Interactive::No)
            .on_sized(move |e: Event<SizedEventData>| state.set_stage_size(e.area.width(), e.area.height()))
            .child(VimStatusline::new().input(self.input.clone()))
    }
}
