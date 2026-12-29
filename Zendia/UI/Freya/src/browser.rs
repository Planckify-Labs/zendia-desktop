/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Top-level browser OS window host (`BrowserWindowApp`): each Normal, Blank, or Private OS window renders this
//! component bound to its own [`WindowId`], sharing the single process-wide [`BrowserRuntime`](crate::runtime::BrowserRuntime).

use crate::input;
use crate::runtime::{WindowInboxMsg, runtime};
use crate::ui::agent::{DictationDebugOverlay, use_provide_agent_ui_views, use_provide_dictation_ui};
use crate::ui::chrome::address_bar::{AddressBarLayer, use_provide_address_bar_state};
use crate::ui::chrome::menus::{MenuLayer, open_hub_context_menu, open_hub_select_dropdown, use_provide_menu_state};
use crate::ui::chrome::sidebar::use_provide_sidebar_state;
use crate::ui::chrome::{CloseWarningOverlay, PrivateWindowEmptySurface, UpdatePromptOverlay, WindowShell};
use crate::ui::core_view::use_provide_core_for_window;
use crate::ui::extensions::{
    ExtensionPopupOverlay, ExtensionPromptOverlay, match_extension_shortcut, use_provide_extension_popup_state,
};
use crate::ui::kit::{is_text_editing_key, use_provide_text_focus};
use crate::ui::library::media_preview::{MediaPreviewOverlay, use_provide_media_preview_state};
use crate::ui::library::sections::space_routing::use_provide_space_routing_view_state;
use crate::ui::library::sections::spaces::use_provide_spaces_view_state;
use crate::ui::library::use_provide_library_state;
use crate::ui::onboarding::{OnboardingLayer, use_provide_onboarding};
use crate::ui::page::download_arc::{DownloadArcLayer, use_provide_download_arc};
use crate::ui::page::gestures::{
    RawPinchGesture, emit_pinch_gesture, gesture_phase_from_touch, use_provide_page_gestures,
};
use crate::ui::page::{PageArea, PageStage, PaneMode, VimOverlayLayer, use_provide_keymap, use_provide_page_surfaces};
use crate::ui::panels::use_provide_dock_state;
use crate::ui::share::{ShareConfirmOverlay, use_provide_share_state};
use crate::ui::spaces::{GradientGeneratorOverlay, SpaceIconPickerOverlay, use_provide_space_editing_state};
use crate::ui::theme::{ThemeRole, use_provide_theme, use_theme};
use crate::ui::vim::use_provide_vim_statusline_state;
use crate::ui::vim::{VimPickerOverlay, use_provide_region_picker_state, use_provide_vim_picker_state};
use crate::ui::webchat::use_provide_webchat_views;
use freya::prelude::*;
use hub_protocol::{Web_DevicePixelPoint, Web_KeyEvent_Type, Web_UIEvents_KeyCode, Web_UIEvents_KeyModifier};
use std::sync::{Arc, Mutex};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::commands::Command;
use zendia_browser_core::events::{Event as CoreEvent, ViewRequest};
use zendia_browser_core::model::{TabId, WindowId};
use zendia_browser_core::tab_source::TabSource;
use zendia_browser_core::vim_keys::VimCommand;
use zendia_browser_core::windows::{CloseWarningAction, WindowKind};

/// Where the browser waits while onboarding covers it, px: past the edge of any window.
const OUT_OF_SIGHT: f32 = -100_000.0;

/// Flushes profile state and shuts down background services after Freya exits.
pub fn shutdown_runtime() {
    crate::runtime::shutdown_runtime();
}

/// Builds the [`WindowConfig`] for the primary browser OS window (`WindowId(1)`).
pub fn primary_window_config() -> WindowConfig {
    crate::setup_handoff::place(browser_window_config(WindowId(1), WindowKind::Normal))
}

/// Builds the [`WindowConfig`] for any top-level browser OS window (Normal, Blank, or Private), attaching an
/// `on_close` hook that routes OS window close requests through the core's close-warning + `beforeunload` preflight.
pub fn browser_window_config(window_id: WindowId, kind: WindowKind) -> WindowConfig {
    let title = match kind {
        WindowKind::Normal => "Zendia",
        WindowKind::Blank => "Zendia — Blank Window",
        WindowKind::Private => "Zendia — Private Window",
        WindowKind::Popup => "Zendia",
    };
    crate::ui::identity::window_config(BrowserWindowApp { window_id })
        .with_title(title)
        .with_size(1280., 860.)
        // Zendia draws its own Liquid Glass window controls; hide the duplicate native Win32 titlebar.
        .with_decorations(!cfg!(target_os = "windows"))
        // See-through, so the window is glass over the desktop (`ui::liquid_glass::window`).
        .with_transparency(crate::ui::chrome::window_glass_enabled())
        .with_background(Color::TRANSPARENT)
        .with_on_close(move |_, _| {
            let rt = runtime();
            if rt.core.model().window(window_id).is_none() {
                return CloseDecision::Close;
            }
            let _ = rt.core.invoke_in(
                window_id,
                Command::Tabs(zendia_browser_core::tab_actions::TabAction::WindowClose),
            );
            CloseDecision::KeepOpen
        })
}

/// Builds the [`WindowConfig`] of a popup window: the page's viewport at the size it asked for (else a common popup size),
/// plus the popup's bar and margins, at the position it asked for. Winit places it there on X11; a Wayland compositor
/// decides itself.
pub fn popup_window_config(
    window_id: WindowId,
    placement: zendia_browser_core::windows::PopupPlacement,
) -> WindowConfig {
    use crate::ui::chrome::popup_window::POPUP_CHROME_SIZE;
    // Firefox clamps a popup's size to 100 CSS px at least (`nsGlobalWindowOuter::CheckSecurityWidthAndHeight`).
    let width = f64::from(placement.width.unwrap_or(800).clamp(100, 4096)) + f64::from(POPUP_CHROME_SIZE.0);
    let height = f64::from(placement.height.unwrap_or(600).clamp(100, 4096)) + f64::from(POPUP_CHROME_SIZE.1);
    let position = placement
        .x
        .zip(placement.y)
        .or_else(|| placement.x.map(|x| (x, 0)))
        .or_else(|| placement.y.map(|y| (0, y)));
    browser_window_config(window_id, WindowKind::Popup)
        .with_size(width, height)
        .with_min_size(
            100.0 + f64::from(POPUP_CHROME_SIZE.0),
            100.0 + f64::from(POPUP_CHROME_SIZE.1),
        )
        .with_window_attributes(move |attributes, _| match position {
            Some((x, y)) => {
                attributes.with_position(freya::winit::dpi::LogicalPosition::new(f64::from(x), f64::from(y)))
            }
            None => attributes,
        })
}

/// Freya [`App`] mounted inside every top-level browser OS window.
pub struct BrowserWindowApp {
    pub window_id: WindowId,
}

impl App for BrowserWindowApp {
    fn render(&self) -> impl IntoElement {
        browser_window(self.window_id)
    }
}

fn browser_window(window_id: WindowId) -> impl IntoElement {
    let rt = use_hook(runtime);
    #[cfg(not(target_os = "linux"))]
    {
        let prefers_dark = matches!(
            *Platform::get().current_window().preferred_theme.read(),
            PreferredTheme::Dark
        );
        use_side_effect_with_deps(&prefers_dark, |&prefers_dark| {
            crate::hub::connection().post_or_log(
                hub_protocol::ipc_types::hub_server::messages::ZendiaSystemAppearanceChanged { prefers_dark },
            );
        });
    }
    use_hook({
        let rt = Arc::clone(&rt);
        move || {
            rt.ensure_global_tasks_started();
        }
    });

    let stub_core = Arc::clone(&rt.core);
    let hub_adapter = Arc::clone(&rt.hub_adapter);
    let ext_adapter = Arc::clone(&rt.ext_adapter);
    let dictation_controller = Arc::clone(&rt.dictation_controller);

    let mut viewport_known = use_state(|| false);
    let mut location = use_state(String::new);
    let location_a11y_id = use_hook(AccessibilityId::new_unique);

    let page_ctx = use_provide_page_surfaces();
    let keymap = use_provide_keymap();
    let (opens_onboarding, is_popup_window) = use_hook({
        let stub_core = Arc::clone(&stub_core);
        let page_ctx = page_ctx.clone();
        let keymap = keymap.clone();
        move || {
            page_ctx.set_core(Arc::clone(&stub_core) as Arc<dyn BrowserCore>);
            page_ctx.set_window_id(window_id);
            let initial = stub_core.model();
            if !initial.shortcut_overrides.is_empty() {
                keymap.reload_standard(&initial.shortcut_overrides);
            }
            keymap.reload_vim_profile(initial.settings.vim_timeoutlen);
            let opens_onboarding = window_id == WindowId(1) && !initial.onboarding.seen;
            let is_popup = initial.window(window_id).is_some_and(|w| w.kind.is_popup());
            (opens_onboarding, is_popup)
        }
    });
    let text_focus = use_provide_text_focus();
    let menu_state = use_provide_menu_state();
    let sidebar_state = use_provide_sidebar_state();
    let address_bar_state = use_provide_address_bar_state();
    let background_tabs_state = crate::ui::background_tabs::use_provide_background_tabs_state();
    let download_arc = use_provide_download_arc();
    let last_click_pos = use_hook(|| std::rc::Rc::new(std::cell::Cell::new(None::<(f32, f32)>)));
    let vim_statusline_state = use_provide_vim_statusline_state();
    let vim_picker_state = use_provide_vim_picker_state();
    let region_picker_state = use_provide_region_picker_state();
    let mut dock_state = use_provide_dock_state();
    let library_state = use_provide_library_state();
    let library_spaces_state = use_provide_spaces_view_state();
    let library_routing_state = use_provide_space_routing_view_state();
    let media_preview_state = use_provide_media_preview_state();
    let download_details_state = crate::ui::downloads::use_provide_download_details_state();
    let properties_state = crate::ui::downloads::properties::use_provide_download_properties_state();
    let archive_password_state = crate::ui::downloads::archive_password::use_provide_archive_password_state();
    let extension_sites_state = crate::ui::extensions::sites::use_provide_extension_sites_state();
    let grabber_open = crate::ui::library::sections::downloads::use_provide_grabber_open();
    let space_editing_state = use_provide_space_editing_state();
    let confirm_state = crate::ui::confirm::use_provide_confirm_state();
    let share_state = use_provide_share_state();
    let mut sync_ui_state = crate::ui::sync::use_provide_sync_ui_state();
    let extension_popup_state = use_provide_extension_popup_state();
    use_hook({
        let stub_core = Arc::clone(&stub_core);
        let hub_adapter = Arc::clone(&hub_adapter);
        let ext_adapter = Arc::clone(&ext_adapter);
        let page_ctx = page_ctx.clone();
        let keymap = keymap.clone();
        move || {
            let close_core = Arc::clone(&stub_core);
            let close_hub = Arc::clone(&hub_adapter);
            let close_ext = Arc::clone(&ext_adapter);
            let close_ctx = page_ctx.clone();
            let close_km = keymap.clone();
            extension_popup_state.set_close_callback(move |view_id| {
                close_core.clear_extension_popup_keyboard_mark();
                close_ext.set_popup_view(view_id, false);
                close_km.remove_page(TabId(view_id));
                close_ctx.remove_closed_view(view_id);
                close_hub.destroy_auxiliary_view(view_id);
                close_ctx.focus_effective_model_surface(&close_core.model_for_window(window_id));
            });
            let scan_hub = Arc::clone(&hub_adapter);
            extension_popup_state.set_scan_callback(move |view_id| {
                scan_hub.post_automation_request(
                    view_id,
                    zendia_automation::AutomationRequest::JumpScan {
                        jump: zendia_automation::JumpKind::Hints,
                        pattern: String::new(),
                        top_only: true,
                        include_fields: true,
                        watch_mutations: true,
                    },
                );
            });
            let act_hub = Arc::clone(&hub_adapter);
            extension_popup_state.set_activate_callback(move |view_id, target| {
                if target.kind == "field" {
                    act_hub.post_automation_request(
                        view_id,
                        zendia_automation::AutomationRequest::JumpPick {
                            id: target.id.clone(),
                            new_tab: false,
                            extend: false,
                        },
                    );
                } else {
                    use zendia_browser_core::tab_source::PointerStep;
                    let cx = f64::from(target.x + target.width * 0.5);
                    let cy = f64::from(target.y + target.height * 0.5);
                    let source: Arc<dyn TabSource> = Arc::clone(&act_hub) as Arc<dyn TabSource>;
                    let _ = source.dispatch_pointer_steps(
                        TabId(view_id),
                        &[
                            PointerStep::move_to(cx, cy),
                            PointerStep::press(cx, cy),
                            PointerStep::release(cx, cy),
                        ],
                    );
                }
            });
        }
    });
    let find_bar = crate::ui::page::find_bar::use_provide_find_bar();
    let page_gestures = use_provide_page_gestures(Some(std::rc::Rc::new({
        let adapter = Arc::clone(&hub_adapter);
        move |view_id, probe_id, x, y, delta_x| adapter.probe_horizontal_scrollability(view_id, probe_id, x, y, delta_x)
    })));
    let mut kb_lock_esc_gen = use_state(|| 0u64);
    let mut kb_lock_esc_held = use_state(|| false);
    let webchat_views = use_provide_webchat_views(Some(Arc::clone(&rt.webchat_controller)));
    let screenshot_tool = crate::ui::page::screenshot::use_provide_screenshot_tool(Some(Arc::clone(&hub_adapter)));
    let mut agent_ui_views = use_provide_agent_ui_views(Some(Arc::clone(&hub_adapter)));
    let onboarding = use_provide_onboarding(opens_onboarding, opens_onboarding);
    use_hook(move || {
        if window_id == WindowId(1) && crate::setup_handoff::waits() {
            spawn(async move {
                while onboarding.is_open() && !onboarding.is_drawn() {
                    timer(std::time::Duration::from_millis(50)).await;
                }
                // The first frames are drawn by then.
                timer(std::time::Duration::from_millis(200)).await;
                crate::setup_handoff::tell_ready(onboarding.is_open());
            });
        }
    });

    // Share the process-wide secondary OS window hosts with this browser window's descendants.
    use_provide_context({
        let host = rt.settings_host.clone();
        move || host
    });
    use_provide_context({
        let host = rt.page_info_host.clone();
        move || host
    });
    use_provide_context({
        let host = rt.task_manager_host.clone();
        move || host
    });
    use_provide_context({
        let host = rt.compositor_layers_host.clone();
        move || host
    });
    use_provide_context({
        let host = rt.pip_host.clone();
        move || host
    });
    let devtools_modals = crate::ui::devtools::use_provide_devtools_modals();
    let drag_ctx = crate::ui::dnd::use_provide_drag_context(true);
    use_hook({
        let drag_ctx = drag_ctx.clone();
        let rt = Arc::clone(&rt);
        move || {
            drag_ctx.set_agent_sink(crate::ui::dnd::AgentDropSink {
                composer_text: dock_state.composer_text,
                staged: dock_state.staged_attachments,
                attach_image: std::rc::Rc::new(move |image| rt.attach_agent_image(image)),
            });
        }
    });
    let core_slot: std::rc::Rc<std::cell::RefCell<Option<crate::ui::core_view::CoreView>>> =
        use_hook(|| std::rc::Rc::new(std::cell::RefCell::new(None)));

    // Register this OS window with the global runtime and listen for fanned-out frames & surface updates.
    use_hook({
        let rt = Arc::clone(&rt);
        let stub_core = Arc::clone(&stub_core);
        let page_ctx = page_ctx.clone();
        let page_gestures = page_gestures.clone();
        let keymap = keymap.clone();
        let drag_ctx = drag_ctx.clone();
        let core_slot = std::rc::Rc::clone(&core_slot);
        let os_wid = Platform::window_id();
        move || {
            let (tx, rx) = async_channel::unbounded();
            page_ctx.set_os_window_id(os_wid);
            crate::ui::page::gestures::register_window_pinch_handler(window_id, {
                let page_gestures = page_gestures.clone();
                let page_ctx = page_ctx.clone();
                let core_slot = std::rc::Rc::clone(&core_slot);
                move |pinch| {
                    if let Some(core_view) = core_slot.borrow().clone() {
                        page_gestures.on_pinch(pinch, &core_view, &page_ctx);
                    }
                }
            });
            let initial_surfaces = rt.register_window(window_id, os_wid, tx);
            #[cfg(target_os = "windows")]
            Platform::get().with_window(os_wid, |window| {
                if let Some(hwnd) = freya_winit::backdrop::native_win32_hwnd(window) {
                    zendia_browser_core::desktop::set_primary_window_hwnd(hwnd);
                    zendia_browser_core::mpris::set_windows_smtc_hwnd(hwnd);
                }
            });
            if !initial_surfaces.is_empty() {
                let mut surfaces = page_ctx.surfaces();
                let mut map = surfaces.write();
                for (vid, data) in initial_surfaces {
                    map.entry(vid).or_insert(data);
                }
            }
            spawn_in_window(async move {
                let mut surfaces = page_ctx.surfaces();
                while let Ok(msg) = rx.recv().await {
                    match msg {
                        WindowInboxMsg::FirstFrameReady { view_id } => {
                            let needs_write = !surfaces.peek().get(&view_id).is_some_and(|s| s.has_frame);
                            if needs_write {
                                surfaces.write().entry(view_id).or_default().has_frame = true;
                            }
                        }
                        WindowInboxMsg::Background { view_id, rgb } => {
                            let needs_write = surfaces.peek().get(&view_id).map(|s| s.background) != Some(rgb);
                            if needs_write {
                                surfaces.write().entry(view_id).or_default().background = rgb;
                            }
                        }
                        WindowInboxMsg::Cursor { view_id, cursor } => {
                            page_ctx.set_view_cursor(view_id, cursor);
                        }
                        WindowInboxMsg::LinkHover { view_id, url } => {
                            let needs_write = match surfaces.peek().get(&view_id) {
                                Some(s) => s.hovered_link != url,
                                None => url.is_some(),
                            };
                            if needs_write {
                                surfaces.write().entry(view_id).or_default().hovered_link = url;
                            }
                        }
                        WindowInboxMsg::Validation { view_id, bubble } => {
                            let needs_write = match surfaces.peek().get(&view_id) {
                                Some(s) => s.validation != bubble,
                                None => bubble.is_some(),
                            };
                            if needs_write {
                                surfaces.write().entry(view_id).or_default().validation = bubble;
                            }
                        }
                        WindowInboxMsg::Tooltip { view_id, text } => {
                            let needs_write = match surfaces.peek().get(&view_id) {
                                Some(s) => s.tooltip != text,
                                None => text.is_some(),
                            };
                            if needs_write {
                                surfaces.write().entry(view_id).or_default().tooltip = text;
                            }
                        }
                        WindowInboxMsg::ClearOverlays { view_id } => {
                            let needs_write = surfaces
                                .peek()
                                .get(&view_id)
                                .is_some_and(|s| s.validation.is_some() || s.tooltip.is_some());
                            if needs_write {
                                let mut map = surfaces.write();
                                let surface = map.entry(view_id).or_default();
                                surface.validation = None;
                                surface.tooltip = None;
                            }
                        }
                        WindowInboxMsg::ContextMenu {
                            view_id,
                            request,
                            can_view_source,
                            can_report_website_issue,
                            search_engine_name,
                            extension_items,
                            target_json,
                        } => {
                            open_hub_context_menu(
                                stub_core.as_ref(),
                                &page_ctx,
                                &menu_state,
                                view_id,
                                &request,
                                can_view_source,
                                can_report_website_issue,
                                search_engine_name,
                                extension_items,
                                &target_json,
                            );
                        }
                        WindowInboxMsg::SelectDropdown {
                            view_id,
                            content_position,
                            minimum_width,
                            items,
                        } => {
                            open_hub_select_dropdown(
                                stub_core.as_ref(),
                                &page_ctx,
                                &menu_state,
                                view_id,
                                &content_position,
                                minimum_width,
                                &items,
                            );
                        }
                        WindowInboxMsg::KeyEventFinished { event, .. } => {
                            // In F11 browser fullscreen, Escape leaves fullscreen only when the focused page did not
                            // consume it and no browser menu or find bar overlay is open.
                            if event.r#type == Web_KeyEvent_Type::KeyDown
                                && event.key == Web_UIEvents_KeyCode::Key_Escape
                                && event.modifiers == Web_UIEvents_KeyModifier::Mod_None
                                && stub_core
                                    .model_for_window(window_id)
                                    .fullscreen
                                    .is_browser_fullscreen_only()
                                && !menu_state.has_open_overlay_peek()
                                && !find_bar.is_open()
                            {
                                let _ = stub_core.invoke_in(window_id, Command::FullscreenExit);
                            }
                        }
                        WindowInboxMsg::WheelFinished {
                            view_id,
                            input_id,
                            result,
                        } => {
                            let core_view = core_slot.borrow().clone();
                            if let Some(core_view) = core_view {
                                page_gestures.on_wheel_finished(view_id, input_id, result, &core_view);
                            }
                        }
                        WindowInboxMsg::InputReleased { view_id, input_id } => {
                            let core_view = core_slot.borrow().clone();
                            if let Some(core_view) = core_view {
                                page_gestures.on_input_released(view_id, input_id, &core_view);
                            }
                        }
                        WindowInboxMsg::HorizontalScrollability {
                            view_id,
                            probe_id,
                            can_scroll,
                        } => {
                            let core_view = core_slot.borrow().clone();
                            if let Some(core_view) = core_view {
                                page_gestures.on_horizontal_scrollability(view_id, probe_id, can_scroll, &core_view);
                            }
                        }
                        WindowInboxMsg::FullscreenRequest { view_id } => {
                            let focused = *Platform::get().current_window().is_app_focused.peek();
                            if find_bar.is_open() {
                                find_bar.close();
                            }
                            menu_state.close_all();
                            page_gestures.cancel_active_swipe();
                            stub_core.feed_view_fullscreen_request(view_id, focused.then_some(window_id));
                        }
                        WindowInboxMsg::Pinch(pinch) => {
                            let core_view = core_slot.borrow().clone();
                            if let Some(core_view) = core_view {
                                page_gestures.on_pinch(pinch, &core_view, &page_ctx);
                            }
                        }
                        WindowInboxMsg::DoubleTap(tap) => {
                            let core_view = core_slot.borrow().clone();
                            if let Some(core_view) = core_view {
                                page_gestures.on_double_tap(tap, &core_view);
                            }
                        }
                        WindowInboxMsg::VerticalSwipe(swipe) => {
                            let core_view = core_slot.borrow().clone();
                            if let Some(core_view) = core_view {
                                page_gestures.on_vertical_swipe(swipe, &core_view, &page_ctx);
                            }
                        }
                        WindowInboxMsg::ExternalDnd(ev) => {
                            let core_view = core_slot.borrow().clone();
                            if let Some(core_view) = core_view {
                                drag_ctx.handle_external_dnd(ev, &core_view, &page_ctx);
                            }
                        }
                        WindowInboxMsg::OutgoingDragStatus(status) => {
                            let core_view = core_slot.borrow().clone();
                            if let Some(core_view) = core_view {
                                drag_ctx.handle_outgoing_drag_status(status, &core_view, &page_ctx);
                            }
                        }
                        WindowInboxMsg::PointerLockChanged { view_id, locked } => {
                            // The pointer is hidden and held in the window while the page has it, and its raw motion,
                            // clicks, and wheel events go directly to the page; Escape releases it.
                            if locked {
                                if find_bar.is_open() {
                                    find_bar.close();
                                }
                                menu_state.close_all();
                                address_bar_state.close();
                                page_gestures.cancel_active_swipe();
                                keymap.reset_vim();
                                page_ctx.tracker().borrow_mut().lock_pointer(view_id);
                            } else {
                                page_ctx.tracker().borrow_mut().unlock_pointer();
                            }
                            Platform::get().set_pointer_lock(Platform::window_id(), locked);
                            // The engine grants the page its lock once the window holds the pointer.
                            if locked {
                                rt.hub_adapter.did_capture_pointer(view_id);
                            }
                            let tab_id = rt.hub_adapter.tab_id_for_view(view_id);
                            if locked {
                                let url = stub_core
                                    .model()
                                    .tab(tab_id)
                                    .map(|tab| tab.url.clone())
                                    .unwrap_or_default();
                                stub_core.feed_pointer_lock_entered(tab_id, &url);
                            } else {
                                stub_core.exit_pointer_lock();
                            }
                        }
                        WindowInboxMsg::PageDragStarted { view_id, types, values } => {
                            let core_view = core_slot.borrow().clone();
                            if !drag_ctx.page_drag_still_held() {
                                // Reported after its release: the page took a release over it and the drag ended
                                // there. One let go elsewhere still runs in the page, and ends now. Starting it here
                                // would leave a drag nothing ends (on Wayland the compositor holds the pointer).
                                crate::hub_adapter::cancel_page_pointer(view_id);
                            } else if let Some(core_view) = core_view {
                                let tab_id = Some(rt.hub_adapter.tab_id_for_view(view_id));
                                if let Some(payload) =
                                    zendia_browser_core::dnd::payload_from_page_drag(&types, &values, tab_id)
                                {
                                    let (px, py) = drag_ctx.last_pointer();
                                    drag_ctx.start_page_drag(
                                        core_view.window_id(),
                                        Some(view_id),
                                        payload,
                                        px,
                                        py,
                                        &core_view,
                                        Some(&page_ctx),
                                    );
                                } else {
                                    // Nothing Zendia can carry (a `data:` image, an element with only the page's own
                                    // data): the page runs the drag by itself, and the release ends it.
                                    drag_ctx.start_page_only_drag(view_id);
                                }
                            } else {
                                crate::hub_adapter::cancel_page_pointer(view_id);
                            }
                        }
                        WindowInboxMsg::DragEventFinished {
                            view_id,
                            input_id,
                            event_type,
                        } => {
                            let core_view = core_slot.borrow().clone();
                            if let Some(core_view) = core_view {
                                drag_ctx
                                    .handle_page_drag_finished(view_id, input_id, event_type, &core_view, &page_ctx);
                            }
                        }
                        WindowInboxMsg::LinkToHighlight { tab_id, enabled } => {
                            menu_state.set_link_to_highlight_enabled(tab_id, enabled);
                        }
                        WindowInboxMsg::ContextMenuLinkText { tab_id, url, text } => {
                            menu_state.set_link_text(tab_id, &url, &text);
                        }
                        WindowInboxMsg::ExtensionPopupSize { view_id, width, height } => {
                            extension_popup_state.resize_popup(view_id, width, height);
                        }
                        WindowInboxMsg::ExtensionPopupReady { view_id } => {
                            extension_popup_state.mark_ready(view_id);
                        }
                        WindowInboxMsg::ExtensionPopupClose { view_id } => {
                            let matches_open = extension_popup_state
                                .open
                                .peek()
                                .as_ref()
                                .is_some_and(|p| p.view_id == view_id);
                            if matches_open {
                                extension_popup_state.request_close();
                            }
                        }
                        WindowInboxMsg::ExtensionServiceDisconnected => {
                            extension_popup_state.request_close();
                        }
                        WindowInboxMsg::AgentDropReady { text, paths, send } => {
                            let core_view = core_slot.borrow().clone();
                            if send {
                                // A quick action goes at once with only what was dropped; the draft stays.
                                if let Some(core_view) = core_view {
                                    let command = if paths.is_empty() {
                                        zendia_browser_core::commands::Command::AgentSend {
                                            conversation_id: None,
                                            agent_id: None,
                                            prompt: zendia_browser_core::mention::neutralize(&text),
                                        }
                                    } else {
                                        zendia_browser_core::commands::Command::AgentSendWithFiles {
                                            conversation_id: None,
                                            agent_id: None,
                                            prompt: zendia_browser_core::mention::neutralize(&text),
                                            files: paths,
                                        }
                                    };
                                    if let Err(err) = core_view.invoke(command) {
                                        stub_core.show_webchat_toast(&err.to_string());
                                    }
                                }
                            } else {
                                if !paths.is_empty() {
                                    let existing = dock_state.staged_attachments.peek().clone();
                                    let incoming: Vec<std::path::PathBuf> =
                                        paths.iter().map(std::path::PathBuf::from).collect();
                                    let (next_files, _) =
                                        crate::ui::agent::attachments::stage_attachment_paths(&existing, &incoming);
                                    let mut staged = dock_state.staged_attachments;
                                    staged.set(next_files);
                                }
                                let text = text.trim();
                                if !text.is_empty() {
                                    let mut composer = dock_state.composer_text;
                                    let current = composer.peek().clone();
                                    let joined = if current.trim().is_empty() {
                                        text.to_string()
                                    } else if current.ends_with(char::is_whitespace) {
                                        format!("{current}{text}")
                                    } else {
                                        format!("{current} {text}")
                                    };
                                    composer.set(joined);
                                }
                            }
                        }
                        WindowInboxMsg::AgentAttachFile { path } => {
                            let existing = dock_state.staged_attachments.peek().clone();
                            let (next_files, _) = crate::ui::agent::attachments::stage_attachment_paths(
                                &existing,
                                &[std::path::PathBuf::from(path)],
                            );
                            let mut staged = dock_state.staged_attachments;
                            staged.set(next_files);
                        }
                        WindowInboxMsg::ImeStateChanged { view_id, state } => {
                            page_ctx.set_view_ime_state(view_id, state);
                        }
                        WindowInboxMsg::ImeEvent(ime_event) => {
                            let focused_view = page_ctx.tracker().borrow().focused_view().or_else(|| {
                                let model = stub_core.model().project_for_window(window_id);
                                model.active_tab().and_then(|t| t.view_id)
                            });
                            if let Some(view_id) = focused_view {
                                let tab_id = rt.hub_adapter.tab_id_for_view(view_id);
                                match ime_event {
                                    freya_winit::page_ime::PageImeEvent::Enabled { .. } => {}
                                    freya_winit::page_ime::PageImeEvent::Preedit { text, cursor, .. } => {
                                        crate::hub::connection().post_or_log(
                                            hub_protocol::ipc_types::hub_server::messages::ViewSetMarkedTextFromInputMethod {
                                                view_id,
                                                text: libipc_rust::wire::Utf16String::from(text.as_str()),
                                            },
                                        );
                                        stub_core.set_ime_composition(Some(tab_id), text, cursor);
                                    }
                                    freya_winit::page_ime::PageImeEvent::Commit { text, .. } => {
                                        crate::hub::connection().post_or_log(
                                            hub_protocol::ipc_types::hub_server::messages::ViewCommitTextFromInputMethod {
                                                view_id,
                                                text: libipc_rust::wire::Utf16String::from(text.as_str()),
                                                replacement_start: 0,
                                                replacement_length: 0,
                                            },
                                        );
                                        stub_core.set_ime_composition(None, String::new(), None);
                                    }
                                    freya_winit::page_ime::PageImeEvent::Disabled { .. } => {
                                        if stub_core.ime_composition().is_composing {
                                            crate::hub::connection().post_or_log(
                                                hub_protocol::ipc_types::hub_server::messages::ViewSetMarkedTextFromInputMethod {
                                                    view_id,
                                                    text: libipc_rust::wire::Utf16String::from(""),
                                                },
                                            );
                                            stub_core.set_ime_composition(None, String::new(), None);
                                        }
                                    }
                                }
                            }
                        }
                        WindowInboxMsg::A11yTreeUpdated { view_id, tree } => {
                            page_ctx.set_view_a11y_tree(view_id, tree);
                        }
                        WindowInboxMsg::A11yFocusChanged {
                            view_id,
                            focused_node_id,
                        } => {
                            page_ctx.set_view_a11y_focus(view_id, focused_node_id);
                        }
                        WindowInboxMsg::A11yLifecycleChanged { active } => {
                            page_ctx.on_a11y_lifecycle_changed(active);
                        }
                        WindowInboxMsg::A11yFocusSurface { view_id } => {
                            page_ctx.focus_view(view_id);
                        }
                    }
                }
            });
        }
    });

    use_drop({
        let rt = Arc::clone(&rt);
        let mut agent_ui_views = agent_ui_views;
        let page_ctx = page_ctx.clone();
        move || {
            for view_id in agent_ui_views.destroy_all() {
                page_ctx.remove_closed_view(view_id);
            }
            if let Some(os_wid) = page_ctx.os_window_id() {
                crate::ui::page::surface_store::unregister_os_window_modifiers(os_wid);
            }
            crate::ui::page::gestures::unregister_window_pinch_handler(window_id);
            rt.unregister_window(window_id);
        }
    });

    let core = use_provide_core_for_window(Arc::clone(&stub_core) as Arc<dyn BrowserCore>, window_id, {
        let stub_core = Arc::clone(&stub_core);
        let hub_adapter = Arc::clone(&hub_adapter);
        let ext_adapter = Arc::clone(&ext_adapter);
        let page_ctx = page_ctx.clone();
        let page_gestures = page_gestures.clone();
        let keymap = keymap.clone();
        let core_slot = std::rc::Rc::clone(&core_slot);
        let last_click_pos = std::rc::Rc::clone(&last_click_pos);
        let prev_pointer_locked = std::rc::Rc::new(std::cell::Cell::new(false));
        let last_arc: Arc<Mutex<Option<std::time::Instant>>> = Arc::new(Mutex::new(None));
        move |event| match event {
            CoreEvent::TabClosed { tab_id } => {
                sidebar_state.remove_tab_anchor(*tab_id);
                keymap.remove_page(*tab_id);
                let view_id = hub_adapter.closed_view_id_for_tab(*tab_id).unwrap_or(tab_id.0);
                page_ctx.remove_closed_view(view_id);
            }
            CoreEvent::FolderDeleted { folder_id } => {
                sidebar_state.remove_folder_anchor(*folder_id);
            }
            CoreEvent::SpacesUpdated { spaces } => {
                sidebar_state.prune_space_anchors(spaces);
            }
            CoreEvent::DownloadStarted { .. } => {
                if stub_core.model().focused_window() == Some(window_id) {
                    let mut last = last_arc.lock().unwrap_or_else(|e| e.into_inner());
                    if last.is_none_or(|t| t.elapsed() > std::time::Duration::from_millis(400)) {
                        *last = Some(std::time::Instant::now());
                        let size = *Platform::get().current_window().root_size.peek();
                        let start = last_click_pos.get().unwrap_or((size.width / 2.0, size.height / 2.0));
                        download_arc.launch(start, (24.0, size.height - 24.0));
                    }
                }
            }
            CoreEvent::TabActivated { tab_id } => {
                let win_model = stub_core.model_for_window(window_id);
                if win_model.active_tab == *tab_id && win_model.focused_window() == Some(window_id) {
                    let _ = stub_core.invoke_in(window_id, Command::Vim(VimCommand::SyncPageMode));
                    page_ctx.focus_effective_model_surface(&win_model);
                }
            }
            CoreEvent::GlanceChanged { .. } => {
                let win_model = stub_core.model_for_window(window_id);
                if win_model.focused_window() == Some(window_id) {
                    page_ctx.focus_effective_model_surface(&win_model);
                }
            }
            CoreEvent::FocusChanged { focus } => {
                if focus.surface.is_none() {
                    let win_model = stub_core.model_for_window(window_id);
                    if win_model.focused_window() == Some(window_id) {
                        page_ctx.focus_effective_model_surface(&win_model);
                    }
                }
            }
            CoreEvent::PageMoved { tab_id, scrolled } => {
                if *scrolled {
                    vim_statusline_state.notify_page_scroll();
                }
                extension_popup_state.on_view_updated(tab_id.0);
            }
            CoreEvent::PopupTargetsUpdated { tab_id, targets } => {
                extension_popup_state.set_targets(tab_id.0, targets.clone());
            }
            CoreEvent::VimPageStateChanged {
                mode_transition_pending: false,
                ..
            } => {
                let maybe_cv = core_slot.borrow().clone();
                if let Some(cv) = maybe_cv {
                    keymap.replay_held_keys(&cv, &page_ctx);
                }
            }
            CoreEvent::RegionCaptured { .. } => {
                region_picker_state.stop();
            }
            CoreEvent::VimModeChanged { enabled: false } => {
                keymap.reset_vim();
                vim_statusline_state.close_all_keymaps();
                vim_picker_state.close();
                region_picker_state.stop();
            }
            CoreEvent::VimModeChanged { enabled: true }
            | CoreEvent::ModeChanged { .. }
            | CoreEvent::WhichKeyChanged { .. } => {
                vim_statusline_state.close_all_keymaps();
            }
            CoreEvent::ShortcutsChanged { overrides } => {
                keymap.reload_standard(overrides);
            }
            CoreEvent::BrowserSettingsChanged { settings } => {
                keymap.reload_vim_profile(settings.vim_timeoutlen);
            }
            CoreEvent::FullscreenChanged { state } => {
                let state = state.for_window(window_id);
                let is_pointer_locked = state.is_pointer_locked();
                let was_pointer_locked = prev_pointer_locked.replace(is_pointer_locked);
                vim_statusline_state.set_fullscreen(state.is_dom_fullscreen() || is_pointer_locked);
                if state.is_dom_fullscreen() || is_pointer_locked {
                    if find_bar.is_open() {
                        find_bar.close();
                    }
                    menu_state.close_all();
                    address_bar_state.close();
                    page_gestures.cancel_active_swipe();
                    keymap.reset_vim();
                }
                if was_pointer_locked && !is_pointer_locked {
                    page_ctx.tracker().borrow_mut().unlock_pointer();
                    Platform::get().set_pointer_lock(Platform::window_id(), false);
                    if !state.is_dom_fullscreen() && stub_core.model().vim_mode_enabled {
                        vim_statusline_state.wake();
                    }
                }
                if !state.keyboard_locked {
                    kb_lock_esc_held.set_if_modified(false);
                    let next_gen = kb_lock_esc_gen.peek().wrapping_add(1);
                    kb_lock_esc_gen.set(next_gen);
                }
                page_ctx.focus_effective_model_surface(&stub_core.model_for_window(window_id));
            }
            CoreEvent::ConversationRemoved { .. } | CoreEvent::ConversationUpdated { .. } => {
                let convs = stub_core.model().conversations;
                for view_id in agent_ui_views.prune_for_conversations(&convs) {
                    page_ctx.remove_closed_view(view_id);
                }
            }
            CoreEvent::ViewRequested { request, .. } => match request {
                ViewRequest::ExtensionsMenuToggle => {
                    address_bar_state.close();
                    menu_state.close_all();
                    share_state.close();
                    extension_popup_state.request_close();
                    address_bar_state.toggle_site_panel(None);
                }
                ViewRequest::ExtensionPopupOpen {
                    extension_id,
                    popup_url,
                    from_keyboard,
                } => {
                    menu_state.close_all();
                    address_bar_state.close();
                    address_bar_state.close_site_panel();
                    share_state.close();
                    extension_popup_state.request_close();
                    let ext_btn_id = format!("ext.{}", extension_id.0);
                    let anchor = menu_state
                        .toolbar_item_anchor(&ext_btn_id)
                        .map(|a| (a.x + a.width * 0.5, a.y + a.height))
                        .or_else(|| {
                            menu_state
                                .toolbar_item_anchor("builtin.extensions")
                                .or_else(|| menu_state.toolbar_item_anchor("builtin.url_bar"))
                                .map(|a| (a.x + a.width - 18.0, a.y + a.height))
                        })
                        .or_else(|| {
                            let a = *address_bar_state.site_panel_anchor.peek();
                            (a.width > 0.0).then_some((a.x + a.width * 0.5, a.y + a.height))
                        })
                        .or_else(|| last_click_pos.get());
                    let ext_ref = Arc::clone(&ext_adapter);
                    if let Some(view_id) = hub_adapter.create_extension_popup_view(popup_url, move |vid| {
                        ext_ref.set_popup_view(vid, true);
                    }) {
                        extension_popup_state.open_popup_with_hints(
                            extension_id.clone(),
                            view_id,
                            anchor,
                            *from_keyboard,
                        );
                        let _ = stub_core.invoke_in(
                            window_id,
                            Command::Vim(VimCommand::KeyedPageChanged {
                                tab_id: Some(TabId(view_id)),
                            }),
                        );
                        page_ctx.focus_view(view_id);
                    }
                }
                ViewRequest::ExtensionPopupClose => {
                    extension_popup_state.request_close();
                }
                ViewRequest::LibraryToggle { .. } | ViewRequest::LibraryOpen { .. } | ViewRequest::LibraryClose => {
                    library_state.handle_view_request(request);
                    let is_open = *library_state.open.peek();
                    let _ = stub_core.invoke_in(window_id, Command::LibraryFocusSet { focused: is_open });
                    if !is_open {
                        download_details_state.close();
                        page_ctx.focus_effective_model_surface(&stub_core.model_for_window(window_id));
                    }
                }
                ViewRequest::OpenDownloadDetails { .. } | ViewRequest::CloseDownloadDetails => {
                    if matches!(request, ViewRequest::OpenDownloadDetails { .. }) {
                        menu_state.close_all();
                        address_bar_state.close();
                        address_bar_state.close_site_panel();
                    }
                    download_details_state.handle_view_request(request);
                }
                ViewRequest::SpaceRename { space_id } => {
                    if let Some(space) = stub_core.model().space(*space_id) {
                        if library_state.is_open() {
                            library_spaces_state.start_rename(*space_id, space.name.clone());
                        } else {
                            sidebar_state.start_space_rename(*space_id, space.name.clone());
                        }
                    }
                }
                ViewRequest::SpaceIconPicker { space_id } => {
                    if library_state.is_open() {
                        library_spaces_state.open_icon_picker(*space_id, None);
                    } else {
                        let sidebar_w = stub_core.model().layout.effective_sidebar_width();
                        space_editing_state.open_live_icon_picker(*space_id, Some((sidebar_w + 10.0, 86.0)));
                    }
                }
                ViewRequest::Confirm { prompt } => {
                    menu_state.close_all();
                    address_bar_state.close();
                    address_bar_state.close_site_panel();
                    confirm_state.ask((**prompt).clone());
                }
                ViewRequest::SpaceRoutingEdit { rule_id } => {
                    if let Some(rule) = stub_core.model().space_routing.rules.iter().find(|r| r.id == *rule_id) {
                        library_routing_state.start_edit(rule);
                    }
                }
                ViewRequest::LibraryMediaPreviewOpen { .. }
                | ViewRequest::LibraryMediaPreviewClose
                | ViewRequest::LibraryMediaPreviewStep { .. } => {
                    let items = stub_core.model().library_media;
                    media_preview_state.handle_view_request(request, &items);
                }
                ViewRequest::LocationFocus => {
                    menu_state.close_all();
                    share_state.close();
                    let current_url = stub_core
                        .model_for_window(window_id)
                        .active_tab()
                        .map(|tab| tab.url.clone())
                        .filter(|url| {
                            !url.is_empty()
                                && url != "about:blank"
                                && url != "about:newtab"
                                && url != "about:privatebrowsing"
                        });
                    address_bar_state.open_floating(
                        false,
                        current_url,
                        zendia_browser_core::address_bar::AddressBarFilter::All,
                    );
                }
                ViewRequest::AddressBarOpen {
                    new_tab,
                    initial_query,
                    filter,
                } => {
                    menu_state.close_all();
                    share_state.close();
                    address_bar_state.open_floating(*new_tab, initial_query.clone(), *filter);
                }
                ViewRequest::PaletteOpen { initial_query } => {
                    menu_state.close_all();
                    share_state.close();
                    address_bar_state.open_actions(initial_query.clone());
                }
                ViewRequest::OpenDownloadProperties { download_id } => {
                    menu_state.close_all();
                    let mut open = properties_state.0;
                    open.set(Some(*download_id));
                }
                ViewRequest::OpenArchivePassword { download_id } => {
                    menu_state.close_all();
                    let mut open = archive_password_state.0;
                    open.set(Some(*download_id));
                }
                ViewRequest::OpenExtensionSites { extension_id } => {
                    menu_state.close_all();
                    let mut open = extension_sites_state.0;
                    open.set(Some(extension_id.clone()));
                }
                ViewRequest::OpenGrabber => {
                    menu_state.close_all();
                    let mut open = grabber_open.0;
                    open.set(true);
                    library_state.open(Some(zendia_browser_core::library::LibrarySection::Downloads));
                }
                ViewRequest::GrabberCollect { scope } => {
                    menu_state.close_all();
                    let (hub, core) = (Arc::clone(&hub_adapter), Arc::clone(&stub_core));
                    let scope = scope.clone();
                    std::thread::spawn(move || {
                        let Some(tab) = core.model_for_window(window_id).active_tab else {
                            return;
                        };
                        match hub.eval_automation_sync(
                            tab,
                            zendia_automation::AutomationRequest::CollectLinks { scope },
                            std::time::Duration::from_secs(5),
                        ) {
                            Ok(zendia_automation::AutomationResponse::Links { title, url, links }) => {
                                let source = if title.trim().is_empty() { url } else { title };
                                let text = links.into_iter().map(|l| l.href).collect::<Vec<_>>().join("\n");
                                if let Err(e) = core.invoke_in(
                                    window_id,
                                    Command::DownloadGrabberAdd {
                                        text,
                                        source: Some(source),
                                        expand: false,
                                    },
                                ) {
                                    eprintln!("zendia: grabbing links failed: {e}");
                                }
                            }
                            other => eprintln!("zendia: the page gave no links: {other:?}"),
                        }
                    });
                }
                ViewRequest::DownloadUrlPromptOpen => {
                    menu_state.close_all();
                    share_state.close();
                    address_bar_state.open_download_url(None);
                }
                ViewRequest::SitePanelToggle => {
                    menu_state.close_all();
                    share_state.close();
                    address_bar_state.toggle_site_panel(None);
                }
                ViewRequest::ScreenshotOpen { tab_id } => {
                    menu_state.close_all();
                    address_bar_state.close_site_panel();
                    let model = stub_core.model();
                    if let Some(tab) = model.tab(*tab_id)
                        && let Some(view_id) = tab.view_id
                    {
                        screenshot_tool.open(*tab_id, view_id, tab.display_title(), tab.url.clone());
                    }
                }
                ViewRequest::IdentityPopupOpen => {
                    menu_state.close_all();
                    address_bar_state.open_identity_popup();
                }
                ViewRequest::ClearSiteDataConfirm { base_domain } => {
                    let mut confirm = address_bar_state.clear_data_confirm;
                    confirm.set(Some(base_domain.clone()));
                }
                ViewRequest::BookmarkEditorOpen { bookmark_id, is_new } => {
                    menu_state.close_all();
                    share_state.close();
                    address_bar_state.open_bookmark_panel(*bookmark_id, *is_new);
                }
                ViewRequest::TranslationPanelOpen { tab_id, auto_opened } => {
                    menu_state.close_all();
                    share_state.close();
                    address_bar_state.open_translation_panel(*tab_id, *auto_opened);
                }
                ViewRequest::TranslationPanelClose => {
                    address_bar_state.close_translation_panel();
                }
                ViewRequest::AppMenuToggle => {
                    address_bar_state.close();
                    address_bar_state.close_site_panel();
                    share_state.close();
                    menu_state.toggle_app_menu(None);
                }
                ViewRequest::AboutDialog => {
                    address_bar_state.close();
                    address_bar_state.close_site_panel();
                    share_state.close();
                    menu_state.open_about();
                }
                ViewRequest::ProfileManagerOpen | ViewRequest::ProfileNameNew => {
                    address_bar_state.close();
                    address_bar_state.close_site_panel();
                    share_state.close();
                    menu_state.open_profiles(if matches!(request, ViewRequest::ProfileNameNew) {
                        crate::ui::profiles::ProfilesPage::Naming
                    } else {
                        crate::ui::profiles::ProfilesPage::List
                    });
                }
                ViewRequest::ProfileManagerClose => menu_state.close_profiles(),
                ViewRequest::ProfileLaunchRequested { .. } => {}
                ViewRequest::ClearDataDialogOpen => {
                    menu_state.close_all();
                    address_bar_state.close();
                    address_bar_state.close_site_panel();
                    share_state.close();
                }
                ViewRequest::ClearDataDialogClose => {}
                ViewRequest::TabRename { tab_id } => {
                    if let Some(tab) = stub_core.model().tab(*tab_id) {
                        sidebar_state.start_tab_rename(*tab_id, tab.display_title());
                    }
                }
                ViewRequest::CompactSidebarReveal => {
                    if stub_core.model().layout.compact_hides_sidebar() {
                        let mut pinned = sidebar_state.compact_pinned;
                        let next = !*pinned.peek();
                        pinned.set(next);
                        let mut revealed = sidebar_state.compact_revealed;
                        revealed.set(next);
                    }
                }
                ViewRequest::FolderSearch { folder_id } => {
                    sidebar_state.start_folder_search(*folder_id);
                }
                ViewRequest::FolderRename { folder_id } => {
                    if let Some(folder) = stub_core.model().folder(*folder_id) {
                        sidebar_state.start_folder_rename(*folder_id, folder.name.clone());
                    }
                }
                ViewRequest::PickerOpen { request } => {
                    menu_state.close_all();
                    address_bar_state.close();
                    address_bar_state.close_site_panel();
                    region_picker_state.stop();
                    vim_picker_state.open(request.clone());
                }
                ViewRequest::PickerClosed { .. } => {
                    vim_picker_state.close();
                    page_ctx.focus_effective_model_surface(&stub_core.model_for_window(window_id));
                }
                ViewRequest::RegionPick { tab_id } => {
                    menu_state.close_all();
                    address_bar_state.close();
                    address_bar_state.close_site_panel();
                    vim_picker_state.close();
                    region_picker_state.start(*tab_id);
                }
                ViewRequest::RegionPickCancelled => {
                    region_picker_state.stop();
                }
                ViewRequest::WhichKeyAll { mode } => {
                    vim_statusline_state.open_all_keymaps(*mode);
                }
                ViewRequest::PanelOpen { .. }
                | ViewRequest::PanelClose { .. }
                | ViewRequest::PanelToggle { .. }
                | ViewRequest::AgentModelCard
                | ViewRequest::AgentInstructions
                | ViewRequest::AgentMention { .. }
                | ViewRequest::WebChatAccountsToggle => {
                    if dock_state.apply_request(request) {
                        page_ctx.request_focus_active_surface();
                    }
                }
                ViewRequest::PanelFocusChanged { panel_id } => {
                    let mut ds = dock_state;
                    ds.set_focus(panel_id.clone());
                    if panel_id.is_none() {
                        page_ctx.request_focus_active_surface();
                    } else if panel_id
                        .as_ref()
                        .is_some_and(|p| p.0 == zendia_browser_core::webchat::WEBCHAT_PANEL_ID)
                    {
                        let model = stub_core.model();
                        if let Some(site) = model.active_chat_site()
                            && let Some(vid) = webchat_views.view_for_site(&site.id)
                        {
                            page_ctx.focus_view(vid);
                        }
                    }
                }
                ViewRequest::WebChatReload { site_id } => {
                    webchat_views.reload_site(site_id);
                }
                ViewRequest::WebChatNavigateHome { site_id } => {
                    if let Some(site) = stub_core.model().chat_sites.iter().find(|site| &site.id == site_id) {
                        webchat_views.navigate_home(site);
                    }
                }
                ViewRequest::WebChatAskRun { .. }
                | ViewRequest::WebChatAskPrepared { .. }
                | ViewRequest::WebChatNewChatAll
                | ViewRequest::WebChatMarkSeen { .. }
                | ViewRequest::WebChatPutReply { .. }
                | ViewRequest::WebChatPickImage { .. }
                | ViewRequest::WebChatAttach { .. }
                | ViewRequest::WebChatDropData { .. }
                | ViewRequest::DndAsk { .. }
                | ViewRequest::WebChatAccountRemoved { .. } => {
                    let mut wv = webchat_views;
                    wv.notify_changed();
                }
                ViewRequest::OnboardingOpen => {
                    menu_state.close_all();
                    address_bar_state.close();
                    address_bar_state.close_site_panel();
                    vim_picker_state.close();
                    region_picker_state.stop();
                    onboarding.open();
                }
                ViewRequest::OnboardingClose => {
                    onboarding.close();
                }
                ViewRequest::ImportDialogOpen | ViewRequest::DefaultBrowserPromptOpen => {
                    menu_state.close_all();
                    address_bar_state.close();
                    address_bar_state.close_site_panel();
                    share_state.close();
                }
                ViewRequest::ImportDialogClose | ViewRequest::DefaultBrowserPromptClose => {}
                ViewRequest::SpaceCreateFormOpen => {
                    menu_state.close_all();
                    address_bar_state.close();
                    address_bar_state.close_site_panel();
                    space_editing_state.open_create_form();
                }
                ViewRequest::SpaceCreateFormClose => {
                    space_editing_state.close_create_form();
                }
                ViewRequest::ThemePickerOpen { space_id } => {
                    menu_state.close_all();
                    address_bar_state.close();
                    address_bar_state.close_site_panel();
                    let sidebar_w = stub_core.model().layout.effective_sidebar_width();
                    space_editing_state.open_theme_picker(*space_id, Some((sidebar_w + 10.0, 86.0)));
                }
                ViewRequest::ThemePickerClose => {
                    space_editing_state.close_theme_picker();
                }
                ViewRequest::ShareConfirmOpen { payload } => {
                    menu_state.close_all();
                    address_bar_state.close();
                    address_bar_state.close_site_panel();
                    share_state.open(payload.clone());
                }
                ViewRequest::ShareConfirmClose => {
                    share_state.close();
                }
                ViewRequest::SettingsOpen { .. }
                | ViewRequest::SettingsClose
                | ViewRequest::TaskManagerOpen
                | ViewRequest::TaskManagerClose
                | ViewRequest::CompositorLayersOpen { .. }
                | ViewRequest::CompositorLayersClose
                | ViewRequest::PageInfoOpen { .. }
                | ViewRequest::PipWindowOpen { .. }
                | ViewRequest::PipWindowResize { .. }
                | ViewRequest::PipWindowHide { .. }
                | ViewRequest::PipWindowClose { .. }
                | ViewRequest::FocusMainWindow
                | ViewRequest::FocusWindow => {
                    // Handled once globally in `BrowserRuntime`.
                }
                ViewRequest::CrashReportsOpen => {
                    menu_state.close_all();
                    address_bar_state.close();
                    address_bar_state.close_site_panel();
                    share_state.close();
                    devtools_modals.open_crash_reports();
                }
                ViewRequest::WebCompatReportOpen => {
                    menu_state.close_all();
                    address_bar_state.close();
                    address_bar_state.close_site_panel();
                    share_state.close();
                    devtools_modals.open_webcompat();
                }
                // The runtime saves the page (it owns the Hub adapter); nothing to draw here.
                ViewRequest::SavePage { .. }
                | ViewRequest::ReaderSaveSimplified { .. }
                | ViewRequest::PrintRender { .. }
                | ViewRequest::PrintOutput { .. } => {}
                ViewRequest::ShortcutsOpen => {
                    menu_state.close_all();
                    address_bar_state.close();
                    address_bar_state.close_site_panel();
                    share_state.close();
                    devtools_modals.open_shortcuts();
                }
                ViewRequest::BackgroundTabsToggle => {
                    menu_state.close_all();
                    address_bar_state.close();
                    address_bar_state.close_site_panel();
                    vim_picker_state.close();
                    background_tabs_state.toggle();
                    if !background_tabs_state.is_open() {
                        page_ctx.request_focus_active_surface();
                    }
                }
                ViewRequest::BackgroundTabsOpen {
                    select_tab,
                    scope,
                    collapse_rail,
                } => {
                    menu_state.close_all();
                    address_bar_state.close();
                    address_bar_state.close_site_panel();
                    vim_picker_state.close();
                    background_tabs_state.open(*select_tab, *scope, *collapse_rail);
                }
                ViewRequest::BackgroundTabsClose => {
                    background_tabs_state.close();
                    page_ctx.request_focus_active_surface();
                }
                ViewRequest::TabMenu { tab_id } => {
                    address_bar_state.close();
                    address_bar_state.close_site_panel();
                    share_state.close();
                    let pos = sidebar_state
                        .tab_anchor(*tab_id)
                        .map(|a| (a.x + a.width.min(180.0) * 0.5, a.y + a.height))
                        .unwrap_or((240.0, 96.0));
                    crate::ui::chrome::menus::open_tab_context_menu(
                        &menu_state,
                        &stub_core.model_for_window(window_id),
                        *tab_id,
                        pos,
                    );
                }
                ViewRequest::TabSelect { tab_ids } => sidebar_state.select_tabs(tab_ids.clone()),
                ViewRequest::FolderMenu { folder_id } => {
                    address_bar_state.close();
                    address_bar_state.close_site_panel();
                    share_state.close();
                    let pos = sidebar_state
                        .folder_anchor(*folder_id)
                        .map(|a| (a.x + a.width.min(180.0) * 0.5, a.y + a.height))
                        .unwrap_or((240.0, 96.0));
                    crate::ui::chrome::menus::open_folder_context_menu(
                        &menu_state,
                        &stub_core.model_for_window(window_id),
                        *folder_id,
                        pos,
                    );
                }
                ViewRequest::CreateNewMenu => {
                    address_bar_state.close();
                    address_bar_state.close_site_panel();
                    share_state.close();
                    menu_state.toggle_create_new(None);
                }
                ViewRequest::ToolbarItemMenu { item_id } => {
                    let anchor = menu_state.toolbar_item_anchor(item_id.as_str());
                    let pos = anchor.map(|a| (a.x, a.y + a.height + 4.0)).unwrap_or((240.0, 48.0));
                    match item_id.as_str() {
                        "builtin.app_menu" => {
                            address_bar_state.close();
                            address_bar_state.close_site_panel();
                            share_state.close();
                            menu_state.toggle_app_menu(anchor);
                        }
                        "builtin.new_tab" => {
                            address_bar_state.close();
                            address_bar_state.close_site_panel();
                            share_state.close();
                            menu_state.toggle_create_new(anchor);
                        }
                        "builtin.extensions" | "builtin.url_bar" => {
                            menu_state.close_all();
                            share_state.close();
                            address_bar_state.toggle_site_panel(anchor);
                        }
                        "builtin.back" | "builtin.forward" => {
                            address_bar_state.close();
                            address_bar_state.close_site_panel();
                            share_state.close();
                            let direction = if item_id.as_str() == "builtin.back" { -1 } else { 1 };
                            let model = stub_core.model_for_window(window_id);
                            let history_entries = model
                                .active_tab
                                .map(|tid| hub_adapter.session_history_items(tid, direction))
                                .unwrap_or_default();
                            let items = zendia_browser_core::history::build_history_steps_menu(&history_entries);
                            menu_state.open_context_menu(crate::ui::chrome::menus::OpenContextMenu {
                                position: pos,
                                items,
                                tab_id: model.active_tab,
                                open_submenu: None,
                            });
                        }
                        _ => {
                            address_bar_state.close();
                            address_bar_state.close_site_panel();
                            share_state.close();
                            let model = stub_core.model_for_window(window_id);
                            let ext_id = model
                                .contributions
                                .toolbar_items
                                .iter()
                                .find(|it| it.id == *item_id)
                                .and_then(|it| match &it.source {
                                    zendia_browser_core::contributions::ContributionSource::Extension {
                                        extension_id,
                                    } => Some(extension_id.clone()),
                                    _ => None,
                                });
                            if let Some(extension_id) = ext_id {
                                crate::ui::chrome::menus::open_extension_context_menu(
                                    &menu_state,
                                    &model,
                                    &extension_id,
                                    pos,
                                );
                            } else {
                                crate::ui::chrome::menus::open_sidebar_context_menu(&menu_state, &model, pos);
                            }
                        }
                    }
                }
                ViewRequest::UrlPaste { new_tab } => {
                    if let Ok(raw) = freya::clipboard::Clipboard::get() {
                        let _ = stub_core.invoke_in(
                            window_id,
                            Command::Tabs(zendia_browser_core::tab_actions::TabAction::UrlPaste {
                                new_tab: *new_tab,
                                text: Some(raw),
                            }),
                        );
                    }
                }
                ViewRequest::PageFind => {
                    find_bar.open(&stub_core.model().page_find.query);
                }
                ViewRequest::WindowMinimize => {
                    Platform::get().with_window(Platform::window_id(), |window| {
                        window.set_minimized(true);
                    });
                }
                ViewRequest::WindowToggleFullscreen => {
                    Platform::get().with_window(Platform::window_id(), |window| {
                        let next = if window.fullscreen().is_some() {
                            None
                        } else {
                            Some(freya::winit::window::Fullscreen::Borderless(None))
                        };
                        window.set_fullscreen(next);
                    });
                }
                ViewRequest::WindowSetFullscreen { fullscreen } => {
                    let target = *fullscreen;
                    Platform::get().with_window(Platform::window_id(), move |window| {
                        if window.fullscreen().is_some() != target {
                            let next = target.then_some(freya::winit::window::Fullscreen::Borderless(None));
                            window.set_fullscreen(next);
                        }
                    });
                }
                ViewRequest::WindowToggleMaximize => {
                    Platform::get().with_window(Platform::window_id(), |window| {
                        window.set_maximized(!window.is_maximized());
                    });
                }
                ViewRequest::WindowClose => {
                    let _ = stub_core.invoke_in(
                        window_id,
                        Command::Tabs(zendia_browser_core::tab_actions::TabAction::WindowClose),
                    );
                }
                ViewRequest::WindowForceClose => {
                    Platform::get().close_window(Platform::window_id());
                }
                ViewRequest::LibraryVimAction { action, count } => {
                    use crate::ui::library::nav::NavMove;
                    use zendia_browser_core::chrome_actions::LibraryVimAction;
                    use zendia_browser_core::library::LibrarySection;
                    use zendia_browser_core::model::{DownloadId, FolderId, HistoryEntryId, LibraryMediaId, SpaceId};
                    use zendia_browser_core::space_routing::SpaceRouteId;

                    if !*library_state.open.peek() {
                        return;
                    }
                    let steps = (*count).max(1) as usize;
                    let active_section = *library_state.section.peek();
                    let cursor_key = library_state.nav.cursor.peek().clone();

                    let resolve_cursor_space = |model: &zendia_browser_core::model::BrowserModel| -> Option<SpaceId> {
                        if active_section != LibrarySection::Spaces {
                            return None;
                        }
                        let key = cursor_key.as_deref()?;
                        if let Some(sid) = key.strip_prefix("space:").and_then(|s| s.parse::<u64>().ok()) {
                            return Some(SpaceId(sid));
                        }
                        if let Some(fid) = key.strip_prefix("folder:").and_then(|s| s.parse::<u64>().ok()) {
                            return model.folder(FolderId(fid)).map(|f| f.space_id);
                        }
                        if let Some(tid) = key.strip_prefix("tab:").and_then(|s| s.parse::<u64>().ok()) {
                            let tab_id = TabId(tid);
                            return model.tab(tab_id).and_then(|t| t.space_id).or_else(|| {
                                model
                                    .pinned_tabs
                                    .iter()
                                    .find(|p| p.tab_id == tab_id)
                                    .map(|p| p.space_id)
                            });
                        }
                        None
                    };

                    match action {
                        LibraryVimAction::Down => library_state.nav.move_cursor_by(NavMove::Down, steps),
                        LibraryVimAction::Up => library_state.nav.move_cursor_by(NavMove::Up, steps),
                        LibraryVimAction::Left => library_state.nav.move_cursor_by(NavMove::Left, steps),
                        LibraryVimAction::Right => library_state.nav.move_cursor_by(NavMove::Right, steps),
                        LibraryVimAction::First => library_state.nav.move_cursor_by(NavMove::First, 1),
                        LibraryVimAction::Last => library_state.nav.move_cursor_by(NavMove::Last, 1),
                        LibraryVimAction::HalfPageDown => {
                            library_state.nav.move_cursor_by(NavMove::HalfPageDown, steps)
                        }
                        LibraryVimAction::HalfPageUp => library_state.nav.move_cursor_by(NavMove::HalfPageUp, steps),
                        LibraryVimAction::Activate => {
                            let maybe_cv = core_slot.borrow().clone();
                            if let Some(cv) = maybe_cv {
                                let _ = library_state.nav.activate_cursor(&cv);
                            }
                        }
                        LibraryVimAction::Quit => {
                            if library_spaces_state.icon_picker_space.peek().is_some() {
                                library_spaces_state.close_icon_picker();
                            } else if !library_state.nav.close_subview_if_open()
                                && !library_state.nav.close_filter_panel_if_open()
                            {
                                let _ = stub_core.invoke_in(window_id, Command::LibraryClose);
                            }
                        }
                        LibraryVimAction::Jump => {
                            let _ = library_state.nav.start_jump_hints();
                        }
                        LibraryVimAction::Search => {
                            let _ = library_state.nav.focus_search();
                        }
                        LibraryVimAction::Filter => {
                            let _ = library_state.nav.open_filter_panel();
                        }
                        LibraryVimAction::Menu => {
                            let Some(ref key) = cursor_key else {
                                return;
                            };
                            let pos = library_state.nav.menu_position_for(key);
                            let model = stub_core.model_for_window(window_id);
                            if let Some(id) = key.strip_prefix("history:").and_then(|s| s.parse::<u64>().ok()) {
                                if let Some(entry) = model
                                    .history
                                    .iter()
                                    .chain(model.closed_tabs.iter())
                                    .find(|e| e.id == HistoryEntryId(id))
                                {
                                    menu_state.open_context_menu(crate::ui::chrome::menus::OpenContextMenu {
                                        position: pos,
                                        items: zendia_browser_core::history::build_history_row_context_menu(entry),
                                        tab_id: None,
                                        open_submenu: None,
                                    });
                                }
                            } else if let Some(id) = key.strip_prefix("download:").and_then(|s| s.parse::<u64>().ok()) {
                                if let Some(dl) = model.downloads.iter().find(|d| d.id == DownloadId(id)) {
                                    menu_state.open_context_menu(crate::ui::chrome::menus::OpenContextMenu {
                                        position: pos,
                                        items: zendia_browser_core::downloads::build_download_context_menu_with_queues(
                                            dl,
                                            &model.download_queues.names(),
                                        ),
                                        tab_id: None,
                                        open_submenu: None,
                                    });
                                }
                            } else if let Some(id) = key.strip_prefix("bookmark:").and_then(|s| s.parse::<u64>().ok()) {
                                if let Some(bookmark) = model.bookmarks.iter().find(|b| b.id.0 == id) {
                                    menu_state.open_context_menu(crate::ui::chrome::menus::OpenContextMenu {
                                        position: pos,
                                        items: zendia_browser_core::bookmarks::build_bookmark_context_menu(bookmark),
                                        tab_id: None,
                                        open_submenu: None,
                                    });
                                }
                            } else if let Some(id) = key.strip_prefix("media:").and_then(|s| s.parse::<u64>().ok()) {
                                if let Some(item) = model.library_media.iter().find(|m| m.id == LibraryMediaId(id)) {
                                    menu_state.open_context_menu(crate::ui::chrome::menus::OpenContextMenu {
                                        position: pos,
                                        items: zendia_browser_core::library_media::build_media_context_menu(item),
                                        tab_id: None,
                                        open_submenu: None,
                                    });
                                }
                            } else if let Some(id) = key.strip_prefix("space:").and_then(|s| s.parse::<u64>().ok()) {
                                let key_table =
                                    zendia_browser_core::shortcuts::standard_key_table(&model.shortcut_overrides);
                                let items = zendia_browser_core::space_routing::build_library_space_menu(
                                    &model,
                                    SpaceId(id),
                                    Some(&key_table),
                                );
                                menu_state.open_context_menu(crate::ui::chrome::menus::OpenContextMenu {
                                    position: pos,
                                    items,
                                    tab_id: None,
                                    open_submenu: None,
                                });
                            } else if let Some(id) = key.strip_prefix("tab:").and_then(|s| s.parse::<u64>().ok()) {
                                crate::ui::chrome::menus::open_tab_context_menu(&menu_state, &model, TabId(id), pos);
                            } else if let Some(id) = key.strip_prefix("folder:").and_then(|s| s.parse::<u64>().ok()) {
                                crate::ui::chrome::menus::open_folder_context_menu(
                                    &menu_state,
                                    &model,
                                    FolderId(id),
                                    pos,
                                );
                            } else if let Some(id) = key.strip_prefix("rule:").and_then(|s| s.parse::<u64>().ok()) {
                                let items = zendia_browser_core::space_routing::build_route_context_menu(
                                    &model.space_routing.rules,
                                    SpaceRouteId(id),
                                );
                                if !items.is_empty() {
                                    menu_state.open_context_menu(crate::ui::chrome::menus::OpenContextMenu {
                                        position: pos,
                                        items,
                                        tab_id: None,
                                        open_submenu: None,
                                    });
                                }
                            }
                        }
                        LibraryVimAction::Delete => {
                            let Some(ref key) = cursor_key else {
                                return;
                            };
                            match active_section {
                                LibrarySection::History => {
                                    if let Some(id) = key.strip_prefix("history:").and_then(|s| s.parse::<u64>().ok()) {
                                        let _ = stub_core.invoke_in(
                                            window_id,
                                            Command::HistoryDelete {
                                                entry_id: HistoryEntryId(id),
                                            },
                                        );
                                    }
                                }
                                LibrarySection::Downloads => {
                                    if let Some(id) = key.strip_prefix("download:").and_then(|s| s.parse::<u64>().ok())
                                    {
                                        let _ = stub_core.invoke_in(
                                            window_id,
                                            Command::DownloadRemove {
                                                download_id: DownloadId(id),
                                            },
                                        );
                                    }
                                }
                                LibrarySection::Spaces => {
                                    if let Some(id) = key.strip_prefix("tab:").and_then(|s| s.parse::<u64>().ok()) {
                                        let _ = stub_core.invoke_in(
                                            window_id,
                                            Command::TabClose {
                                                tab_id: Some(TabId(id)),
                                                force: false,
                                            },
                                        );
                                    }
                                }
                                LibrarySection::SpaceRouting => {
                                    if let Some(id) = key.strip_prefix("rule:").and_then(|s| s.parse::<u64>().ok()) {
                                        let _ = stub_core.invoke_in(
                                            window_id,
                                            Command::SpaceRoutingDelete {
                                                rule_id: SpaceRouteId(id),
                                            },
                                        );
                                    }
                                }
                                LibrarySection::Media => {}
                                LibrarySection::Passwords => {
                                    if let Some(guid) = key.strip_prefix("login:") {
                                        let _ = stub_core
                                            .invoke_in(window_id, Command::LoginRemove { guid: guid.to_string() });
                                    }
                                }
                                LibrarySection::Bookmarks => {
                                    if let Some(id) = key.strip_prefix("bookmark:").and_then(|s| s.parse::<u64>().ok())
                                    {
                                        let _ = stub_core.invoke_in(
                                            window_id,
                                            Command::BookmarkRemove {
                                                bookmark_id: zendia_browser_core::model::BookmarkId(id),
                                                undoable: true,
                                            },
                                        );
                                    }
                                }
                                LibrarySection::SyncedTabs => {
                                    if let Some(rest) = key.strip_prefix("synced-tab:")
                                        && let Some((device_id, url)) = rest.split_once('\0')
                                    {
                                        let _ = stub_core.invoke_in(
                                            window_id,
                                            Command::TabCloseOnDevice {
                                                device_id: device_id.to_string(),
                                                url: url.to_string(),
                                            },
                                        );
                                    }
                                }
                            }
                        }
                        LibraryVimAction::Yank => {
                            let Some(ref key) = cursor_key else {
                                return;
                            };
                            match active_section {
                                LibrarySection::History => {
                                    if let Some(id) = key.strip_prefix("history:").and_then(|s| s.parse::<u64>().ok()) {
                                        let _ = stub_core.invoke_in(
                                            window_id,
                                            Command::HistoryCopyUrl {
                                                entry_id: HistoryEntryId(id),
                                            },
                                        );
                                    }
                                }
                                LibrarySection::Downloads => {
                                    if let Some(id) = key.strip_prefix("download:").and_then(|s| s.parse::<u64>().ok())
                                    {
                                        let _ = stub_core.invoke_in(
                                            window_id,
                                            Command::DownloadCopyLink {
                                                download_id: DownloadId(id),
                                            },
                                        );
                                    }
                                }
                                LibrarySection::Media => {
                                    if let Some(id) = key.strip_prefix("media:").and_then(|s| s.parse::<u64>().ok()) {
                                        let _ = stub_core.invoke_in(
                                            window_id,
                                            Command::LibraryMediaCopy {
                                                media_id: LibraryMediaId(id),
                                            },
                                        );
                                    }
                                }
                                LibrarySection::SpaceRouting => {
                                    if let Some(id) = key.strip_prefix("rule:").and_then(|s| s.parse::<u64>().ok())
                                        && let Some(rule) = stub_core
                                            .model()
                                            .space_routing
                                            .rules
                                            .iter()
                                            .find(|r| r.id == SpaceRouteId(id))
                                    {
                                        let text = rule.pattern.trim().to_string();
                                        if !text.is_empty() {
                                            let _ = stub_core.invoke_in(window_id, Command::PageCopyLink { url: text });
                                        }
                                    }
                                }
                                LibrarySection::Bookmarks => {
                                    if let Some(id) = key.strip_prefix("bookmark:").and_then(|s| s.parse::<u64>().ok())
                                        && let Some(bookmark) =
                                            stub_core.model().bookmarks.iter().find(|b| b.id.0 == id)
                                    {
                                        let _ = stub_core.invoke_in(
                                            window_id,
                                            Command::PageCopyLink {
                                                url: bookmark.url.clone(),
                                            },
                                        );
                                    }
                                }
                                LibrarySection::Passwords => {
                                    if let Some(guid) = key.strip_prefix("login:")
                                        && let Some(login) = stub_core.model().logins.iter().find(|l| l.guid == guid)
                                    {
                                        let _ = freya::clipboard::Clipboard::set(login.username.clone());
                                    }
                                }
                                LibrarySection::Spaces => {}
                                LibrarySection::SyncedTabs => {
                                    if let Some(rest) = key.strip_prefix("synced-tab:")
                                        && let Some((_device_id, url)) = rest.split_once('\0')
                                    {
                                        let _ = stub_core
                                            .invoke_in(window_id, Command::PageCopyLink { url: url.to_string() });
                                    }
                                }
                            }
                        }
                        LibraryVimAction::Add => match active_section {
                            LibrarySection::Spaces => {
                                let _ = stub_core.invoke_in(window_id, Command::SpaceCreate { name: None, icon: None });
                            }
                            LibrarySection::SpaceRouting => {
                                library_routing_state.start_new();
                            }
                            _ => {}
                        },
                        LibraryVimAction::RenameSpace => {
                            let model = stub_core.model();
                            if let Some(space_id) = resolve_cursor_space(&model)
                                && let Some(space) = model.space(space_id)
                            {
                                library_spaces_state.start_rename(space_id, space.name.clone());
                            }
                        }
                        LibraryVimAction::SpaceTheme => {
                            let model = stub_core.model();
                            if let Some(space_id) = resolve_cursor_space(&model) {
                                let _ = stub_core.invoke_in(window_id, Command::SpaceOpenThemePicker { space_id });
                            }
                        }
                        LibraryVimAction::SpaceIcon => {
                            let model = stub_core.model();
                            if let Some(space_id) = resolve_cursor_space(&model) {
                                let anchor = library_spaces_state
                                    .card_areas
                                    .peek()
                                    .get(&space_id)
                                    .map(|&(x, y, _, _)| (x + 12.0, y + 48.0));
                                library_spaces_state.open_icon_picker(space_id, anchor);
                            }
                        }
                        LibraryVimAction::MoveSpaceLeft | LibraryVimAction::MoveSpaceRight => {
                            let model = stub_core.model_for_window(window_id);
                            if let Some(space_id) = resolve_cursor_space(&model)
                                && let Some(pos) = model.spaces.iter().position(|s| s.id == space_id)
                            {
                                let delta: isize = if matches!(action, LibraryVimAction::MoveSpaceRight) {
                                    steps as isize
                                } else {
                                    -(steps as isize)
                                };
                                let target = (pos as isize + delta)
                                    .clamp(0, model.spaces.len().saturating_sub(1) as isize)
                                    as usize;
                                if target != pos
                                    && stub_core
                                        .invoke_in(
                                            window_id,
                                            Command::SpaceReorder {
                                                space_id,
                                                index: target,
                                            },
                                        )
                                        .is_ok()
                                {
                                    let mut cursor = library_state.nav.cursor;
                                    cursor.set_if_modified(Some(format!("space:{}", space_id.0)));
                                }
                            }
                        }
                        LibraryVimAction::NextSection | LibraryVimAction::PrevSection => {
                            let delta: isize = if matches!(action, LibraryVimAction::NextSection) {
                                steps as isize
                            } else {
                                -(steps as isize)
                            };
                            if let Some(next) = library_state.adjacent_visible_section(delta) {
                                library_state.open_keeping_list_focus(Some(next));
                            }
                        }
                        LibraryVimAction::GotoSection(section) => {
                            library_state.open_keeping_list_focus(Some(*section));
                        }
                    }
                }
                ViewRequest::AccountMenuToggle => {
                    menu_state.close_all();
                    address_bar_state.close();
                    address_bar_state.close_site_panel();
                    share_state.close();
                    sync_ui_state.toggle_account_menu();
                }
                ViewRequest::SyncSignOutPrompt => {
                    menu_state.close_all();
                    address_bar_state.close();
                    sync_ui_state.open_dialog(crate::ui::sync::SyncDialogKind::SignOut);
                }
                ViewRequest::SyncDisconnectPrompt => {
                    menu_state.close_all();
                    address_bar_state.close();
                    sync_ui_state.open_dialog(crate::ui::sync::SyncDialogKind::Disconnect);
                }
                ViewRequest::SyncMergeWarningPrompt => {
                    menu_state.close_all();
                    address_bar_state.close();
                    sync_ui_state.open_dialog(crate::ui::sync::SyncDialogKind::MergeWarning);
                }
                ViewRequest::SyncRemoteSpaceDeletePrompt => {
                    menu_state.close_all();
                    address_bar_state.close();
                    sync_ui_state.open_dialog(crate::ui::sync::SyncDialogKind::RemoteSpaceDelete);
                }
            },
            _ => {}
        }
    });
    *core_slot.borrow_mut() = Some(core.clone());
    let _theme = use_provide_theme(&core);
    let last_page_scheme_dark = use_hook(|| std::rc::Rc::new(std::cell::Cell::new(None::<bool>)));
    {
        let page_dark = _theme.read().scheme.is_dark();
        if last_page_scheme_dark.get() != Some(page_dark) {
            last_page_scheme_dark.set(Some(page_dark));
            hub_adapter.set_page_color_scheme(page_dark);
        }
    }
    let _appearance = crate::ui::theme::use_browser_glass_appearance(&core);
    let devtools_session = {
        let adapter_claim = Arc::clone(&hub_adapter);
        let adapter_release = Arc::clone(&hub_adapter);
        let controller = use_hook(move || {
            let ctrl = Arc::new(crate::devtools_client::DevToolsSessionController::new());
            ctrl.set_socket_hooks(
                Arc::new(move || adapter_claim.yield_devtools_for_dock()),
                Arc::new(move || adapter_release.resume_devtools_after_dock()),
            );
            ctrl
        });
        crate::ui::devtools::use_provide_devtools_session(controller)
    };
    let mut was_devtools_dock_open = use_state(|| false);
    {
        let dock_now = core
            .read_slices(crate::ui::core_view::SliceMask::DEVTOOLS)
            .devtools
            .dock_open;
        if *was_devtools_dock_open.peek() && !dock_now {
            devtools_session.detach();
        }
        if *was_devtools_dock_open.peek() != dock_now {
            was_devtools_dock_open.set(dock_now);
        }
    }
    let theme = use_theme();

    // The tabs the browser starts with, once the first page stage knows its size.
    if *viewport_known.read() {
        rt.open_initial_tabs_once();
        onboarding.begin();
    }

    // The location bar shows the address of the current tab, other than while the user edits it.
    let (active_url, active_tab_id, active_title, is_private_window, is_focused_window) = {
        let model = core.read_slices(crate::ui::core_view::SliceMask::TABS);
        let active = model.active_tab();
        (
            active.map(|tab| tab.url.clone()).unwrap_or_default(),
            model.active_tab,
            active.map(|tab| tab.display_title()).unwrap_or_default(),
            model.is_private_window(),
            model.focused_window() == Some(window_id),
        )
    };
    let shown_url = use_state(String::new);
    if *shown_url.peek() != active_url && !location_a11y_id.is_focused() {
        let mut shown_url = shown_url;
        shown_url.set(active_url.clone());
        location.set(active_url);
    }

    // Keep the OS window title informative (including Private Window distinction).
    let mut last_os_title = use_state(String::new);
    let desired_os_title = if is_private_window {
        if active_title.is_empty() || active_title == "New Tab" || active_title == "about:blank" {
            "Zendia — Private Window".to_string()
        } else {
            format!("{active_title} — Zendia (Private)")
        }
    } else if active_title.is_empty() || active_title == "New Tab" {
        "Zendia".to_string()
    } else {
        format!("{active_title} — Zendia")
    };
    if *last_os_title.peek() != desired_os_title {
        last_os_title.set(desired_os_title.clone());
        Platform::get().set_window_title(Platform::window_id(), desired_os_title);
    }

    // NB: Mouse events carry no modifiers; prefer live OS `ModifiersChanged` updates from `freya-winit` so
    //     compositor-grabbed shortcuts (e.g. Super+workspace) or buffered `KeyUp` events can never leave `Mod_Super`
    //     or other modifiers stuck, falling back to key events only in environments without OS modifier updates.
    let track_modifiers = {
        let page_ctx = page_ctx.clone();
        move |is_down: bool, e: &KeyboardEventData| {
            if page_ctx
                .os_window_id()
                .is_some_and(crate::ui::page::surface_store::has_os_window_modifiers)
            {
                return;
            }
            let modifiers = input::modifiers_after_key(is_down, &e.key, e.modifiers);
            page_ctx
                .tracker()
                .borrow_mut()
                .set_modifiers(input::key_modifiers(modifiers));
        }
    };
    let mut dictation_ui = use_provide_dictation_ui(
        Some(Arc::clone(&dictation_controller)),
        Some(Arc::clone(&hub_adapter)),
        dock_state,
        core.clone(),
    );

    let mut prev_agent_open = use_state(|| false);
    let agent_open_now = dock_state.is_agent_open();
    if *prev_agent_open.peek() && !agent_open_now && dictation_ui.is_active_peek() {
        dictation_ui.stop();
    }
    prev_agent_open.set_if_modified(agent_open_now);

    // Sync OS window focus with core's focused_window and release dictation hold on blur.
    // Optional synthetic touchpad gesture injector for headless QA (`ZENDIA_TEST_GESTURE_FILE`).
    use_hook({
        let core_view = core.clone();
        let page_ctx = page_ctx.clone();
        let page_gestures = page_gestures.clone();
        move || {
            // One injector per process: the first browser window reads the script.
            if window_id != WindowId(1) {
                return;
            }
            let Some(script_path) = std::env::var_os("ZENDIA_TEST_GESTURE_FILE").filter(|v| !v.is_empty()) else {
                return;
            };
            spawn_in_window(async move {
                let path = std::path::PathBuf::from(script_path);
                let mut processed_lines = 0usize;
                loop {
                    timer(std::time::Duration::from_millis(25)).await;
                    let Ok(contents) = std::fs::read_to_string(&path) else {
                        continue;
                    };
                    let lines: Vec<String> = contents.lines().map(str::to_string).collect();
                    if lines.len() <= processed_lines {
                        continue;
                    }
                    let pending = lines[processed_lines..].to_vec();
                    processed_lines = lines.len();
                    for raw in pending {
                        let line = raw.trim();
                        if line.is_empty() || line.starts_with('#') {
                            continue;
                        }
                        let parts: Vec<&str> = line.split_whitespace().collect();
                        match parts.as_slice() {
                            ["wait", ms_str] => {
                                if let Ok(ms) = ms_str.parse::<u64>() {
                                    timer(std::time::Duration::from_millis(ms)).await;
                                }
                            }
                            ["wheel", x_s, y_s, dx_s, dy_s, phase_s] => {
                                let (Ok(x), Ok(y), Ok(dx), Ok(dy)) = (
                                    x_s.parse::<f32>(),
                                    y_s.parse::<f32>(),
                                    dx_s.parse::<f64>(),
                                    dy_s.parse::<f64>(),
                                ) else {
                                    continue;
                                };
                                let phase = match *phase_s {
                                    "started" => TouchPhase::Started,
                                    "moved" => TouchPhase::Moved,
                                    "ended" => TouchPhase::Ended,
                                    "cancelled" => TouchPhase::Cancelled,
                                    _ => continue,
                                };
                                let hit = {
                                    let tracker = page_ctx.tracker().borrow();
                                    tracker.hit_test_view(x, y).or_else(|| {
                                        let vid = tracker.focused_view()?;
                                        let rect = tracker.surface_rect(vid)?;
                                        Some((vid, rect))
                                    })
                                };
                                let Some((view_id, rect)) = hit else {
                                    continue;
                                };
                                let tab_id = {
                                    let model = core_view.model().peek();
                                    model
                                        .tabs
                                        .iter()
                                        .find(|t| t.view_id == Some(view_id))
                                        .map(|t| t.id)
                                        .or(model.active_tab)
                                };
                                let Some(tab_id) = tab_id else {
                                    continue;
                                };
                                let ctx = {
                                    let model = core_view.model().peek();
                                    let tab = model.tab(tab_id);
                                    zendia_browser_core::gestures::SwipeContext {
                                        tab_id,
                                        view_id,
                                        can_go_back: tab.is_some_and(|t| t.can_navigate_back),
                                        can_go_forward: tab.is_some_and(|t| t.can_navigate_forward),
                                        in_glance: model.glance.as_ref().is_some_and(|g| g.tab_id == tab_id),
                                        enabled: model.settings.touchpad_swipe_navigation
                                            && !model.fullscreen.is_dom_fullscreen(),
                                    }
                                };
                                let local_x = (x - rect.x).clamp(0.0, rect.width) as f64;
                                let local_y = (y - rect.y).clamp(0.0, rect.height) as f64;
                                let input_id = page_gestures.record_touchpad_wheel(
                                    ctx,
                                    (local_x, local_y),
                                    dx,
                                    dy,
                                    gesture_phase_from_touch(phase),
                                    &core_view,
                                );
                                let dpr = rect.device_pixel_ratio;
                                let local_pt = Web_DevicePixelPoint {
                                    x: (local_x * dpr).round() as i32,
                                    y: (local_y * dpr).round() as i32,
                                };
                                let global_pt = Web_DevicePixelPoint {
                                    x: (x as f64 * dpr).round() as i32,
                                    y: (y as f64 * dpr).round() as i32,
                                };
                                page_ctx.tracker().borrow_mut().send_wheel(
                                    view_id,
                                    local_pt,
                                    global_pt,
                                    (dx, dy),
                                    WheelSource::Pixel,
                                    input::scroll_gesture_phase(WheelSource::Pixel, phase),
                                    input_id,
                                    dpr,
                                );
                            }
                            ["pinch", x_s, y_s, delta_s, phase_s, rest @ ..] => {
                                let (Ok(x), Ok(y), Ok(delta)) =
                                    (x_s.parse::<f64>(), y_s.parse::<f64>(), delta_s.parse::<f64>())
                                else {
                                    continue;
                                };
                                let phase = match *phase_s {
                                    "started" => TouchPhase::Started,
                                    "moved" => TouchPhase::Moved,
                                    "ended" => TouchPhase::Ended,
                                    "cancelled" => TouchPhase::Cancelled,
                                    _ => continue,
                                };
                                let modifiers = if rest.contains(&"shift") {
                                    Modifiers::SHIFT
                                } else {
                                    Modifiers::empty()
                                };
                                emit_pinch_gesture(RawPinchGesture {
                                    delta,
                                    phase,
                                    cursor: CursorPoint::new(x, y),
                                    cursor_is_physical: false,
                                    modifiers,
                                });
                            }
                            _ => {}
                        }
                    }
                }
            });
        }
    });

    let mut prev_app_focused = use_state(|| false);
    let app_focused_now = *Platform::get().current_window().is_app_focused.read();
    #[cfg(target_os = "windows")]
    if *prev_app_focused.peek() != app_focused_now {
        crate::idle_memory::app_focus_changed(window_id.0, app_focused_now);
    }
    if !*prev_app_focused.peek() && app_focused_now {
        core.invoke_or_log(Command::WindowFocus { window_id });
        if stub_core.note_window_used() {
            let mut arrival_due = vim_statusline_state.arrival_due;
            arrival_due.set(true);
        }
    } else if *prev_app_focused.peek() && !app_focused_now {
        let hold_spec = core.model().peek().settings.dictation_hold_key.clone();
        dictation_ui.on_window_blur(&hold_spec);
        kb_lock_esc_held.set_if_modified(false);
        let next_gen = kb_lock_esc_gen.peek().wrapping_add(1);
        kb_lock_esc_gen.set(next_gen);
        page_gestures.cancel_active_swipe();
        {
            let mut tracker = page_ctx.tracker().borrow_mut();
            tracker.unlock_pointer();
            tracker.set_modifiers(hub_protocol::Web_UIEvents_KeyModifier::Mod_None);
            tracker.release_all_pressed_buttons();
        }
        Platform::get().set_pointer_lock(Platform::window_id(), false);
        stub_core.on_window_blur_for_fullscreen();
        crate::ui::liquid_glass::purge_caches();
        crate::ui::chrome::sidebar::favicon::purge_dead_entries();
        crate::runtime::trim_process_memory();
    }
    prev_app_focused.set_if_modified(app_focused_now);

    let track_modifiers_on_up = track_modifiers.clone();
    let on_global_key_up = {
        let core = core.clone();
        let mut dictation_ui = dictation_ui;
        move |e: Event<KeyboardEventData>| {
            track_modifiers_on_up(false, &e);
            onboarding.key_up();
            if matches!(e.key, Key::Named(NamedKey::Escape)) && *kb_lock_esc_held.peek() {
                kb_lock_esc_held.set_if_modified(false);
                let next_gen = kb_lock_esc_gen.peek().wrapping_add(1);
                kb_lock_esc_gen.set(next_gen);
            }
            let hold_spec = core.model().peek().settings.dictation_hold_key.clone();
            if dictation_ui.on_hold_key_up(&e, &hold_spec) {
                e.stop_propagation();
                e.prevent_default();
            }
        }
    };

    // Keep core's panel-row focus state in sync with pointer clicks inside panels or on the page (`WIN-06`).
    let mut last_synced_panel = use_state(|| None::<zendia_browser_core::contributions::SidePanelId>);
    let current_focused_panel = dock_state.focused_panel.read().clone();
    if *last_synced_panel.peek() != current_focused_panel {
        last_synced_panel.set(current_focused_panel.clone());
        core.invoke_or_log(Command::Vim(
            zendia_browser_core::vim_keys::VimCommand::PanelFocusChanged {
                panel_id: current_focused_panel,
            },
        ));
    }

    let on_global_key_down = {
        let core = core.clone();
        let keymap = keymap.clone();
        let page_ctx = page_ctx.clone();
        move |e: Event<KeyboardEventData>| {
            track_modifiers(true, &e);
            if onboarding.is_open() && onboarding.key_down(&e) {
                return;
            }
            // Close / Quit warning modal intercepts Escape (cancel) and Enter (confirm) and blocks other shortcuts.
            let close_warning_for_me = core
                .model()
                .peek()
                .close_warning
                .as_ref()
                .is_some_and(|w| w.window_id == window_id);
            if close_warning_for_me {
                if matches!(e.key, Key::Named(NamedKey::Escape)) {
                    e.stop_propagation();
                    e.prevent_default();
                    core.invoke_or_log(Command::CloseWarningAnswer {
                        action: CloseWarningAction::Cancel,
                        ask_again: true,
                    });
                } else if matches!(e.key, Key::Named(NamedKey::Enter)) {
                    e.stop_propagation();
                    e.prevent_default();
                    core.invoke_or_log(Command::CloseWarningAnswer {
                        action: CloseWarningAction::Confirm,
                        ask_again: true,
                    });
                }
                return;
            }
            // Clear Recent History modal owns Escape/Enter and blocks browser shortcuts while open.
            let clear_dialog_for_me = {
                let m = core.model().peek();
                m.privacy.clear_dialog.open
                    && !m.privacy.clear_dialog.opened_from_settings
                    && m.focused_window() == Some(window_id)
            };
            if clear_dialog_for_me {
                return;
            }
            // AGK-03: Window-wide configurable dictation hold key (`zendia.dictation.hold-key`), taken before vim keys.
            let dictation_hold_spec = core.model().peek().settings.dictation_hold_key.clone();
            if dictation_ui.on_hold_key_down(&e, &dictation_hold_spec, &core, &dock_state) {
                e.stop_propagation();
                e.prevent_default();
                keymap.consume_key_up(e.code);
                return;
            }
            // Escape exits DOM fullscreen (press-and-hold 1.5s when keyboard lock is active) and pointer lock before
            // anything else can claim it, matching Firefox `browser-fullScreenAndPointerLock.js`.
            if matches!(e.key, Key::Named(NamedKey::Escape)) && e.modifiers.is_empty() {
                let fs_state = core.model().peek().fullscreen.clone();
                if fs_state.is_dom_fullscreen() {
                    if fs_state.keyboard_locked {
                        if !*kb_lock_esc_held.peek() {
                            kb_lock_esc_held.set(true);
                            let next_gen = kb_lock_esc_gen.peek().wrapping_add(1);
                            kb_lock_esc_gen.set(next_gen);
                            let exit_core = core.clone();
                            spawn(async move {
                                timer(std::time::Duration::from_millis(
                                    zendia_browser_core::fullscreen::KEYBOARD_LOCK_HOLD_ESC_MS,
                                ))
                                .await;
                                if *kb_lock_esc_held.peek() && *kb_lock_esc_gen.peek() == next_gen {
                                    kb_lock_esc_held.set_if_modified(false);
                                    if exit_core.model().peek().fullscreen.is_pointer_locked() {
                                        exit_core.invoke_or_log(Command::PointerLockExit);
                                    }
                                    exit_core.invoke_or_log(Command::FullscreenExitDom);
                                }
                            });
                        }
                    } else {
                        e.stop_propagation();
                        e.prevent_default();
                        keymap.consume_key_up(e.code);
                        if fs_state.is_pointer_locked() {
                            core.invoke_or_log(Command::PointerLockExit);
                        }
                        core.invoke_or_log(Command::FullscreenExitDom);
                        return;
                    }
                } else if fs_state.is_pointer_locked() {
                    e.stop_propagation();
                    e.prevent_default();
                    keymap.consume_key_up(e.code);
                    core.invoke_or_log(Command::PointerLockExit);
                    return;
                }
            }
            // A fullscreen page that locked the keyboard (`navigator.keyboard.lock()`) takes the keys it locked: the page
            // surface hands them over, and nothing of the browser's acts on them (the held Escape above aside).
            {
                let fullscreen = &core.model().peek().fullscreen;
                if fullscreen.is_dom_fullscreen()
                    && fullscreen.keyboard_locked
                    && fullscreen.page_takes_key(&format!("{:?}", e.code))
                {
                    return;
                }
            }
            // Escape dismisses any open site or dictation permission prompt.
            if matches!(e.key, Key::Named(NamedKey::Escape)) {
                let open_prompt = {
                    let model = core.model().peek();
                    let active_tab = model.active_tab;
                    model
                        .permission_prompts
                        .iter()
                        .find(|p| p.open && (p.is_dictation || p.tab_id == active_tab))
                        .map(|p| (p.view_id, p.answer_id, p.is_dictation))
                };
                if let Some((view_id, answer_id, is_dictation)) = open_prompt {
                    e.stop_propagation();
                    e.prevent_default();
                    if is_dictation {
                        let _ = core.invoke(Command::PermissionPromptAnswer {
                            view_id,
                            answer_id,
                            action: zendia_browser_core::permissions::PermissionDecisionAction::Dismiss,
                        });
                    } else {
                        let _ = core.invoke(Command::PermissionPromptShow {
                            view_id,
                            answer_id,
                            open: false,
                        });
                    }
                    return;
                }
            }
            // While the floating address bar or agent model card is open, let Ctrl+N / Ctrl+P navigate its list
            // instead of triggering window.new / page.print.
            if (address_bar_state.is_open() || *dock_state.model_card_open.peek())
                && e.modifiers == Modifiers::CONTROL
                && matches!(e.code, Code::KeyN | Code::KeyP)
            {
                return;
            }
            // Escape dismisses any open Sync account popover or Sync confirmation dialog.
            if matches!(e.key, Key::Named(NamedKey::Escape)) && sync_ui_state.has_open_overlay() {
                e.stop_propagation();
                e.prevent_default();
                if *sync_ui_state.active_dialog.peek() == Some(crate::ui::sync::SyncDialogKind::MergeWarning)
                    && let Some(warning) = core.model().peek().sync.pending_merge_warning.clone()
                {
                    core.invoke_or_log(Command::AccountConfirmLink {
                        request_id: warning.request_id,
                        allow: false,
                    });
                }
                sync_ui_state.close_all();
                return;
            }
            if background_tabs_state.is_open() {
                let accel = e.modifiers.contains(Modifiers::CONTROL) || e.modifiers.contains(Modifiers::META);
                let shift = e.modifiers.contains(Modifiers::SHIFT);
                if accel && shift && e.code == Code::KeyB {
                    e.stop_propagation();
                    e.prevent_default();
                    keymap.consume_key_up(e.code);
                    background_tabs_state.close();
                    page_ctx.request_focus_active_surface();
                    return;
                }
                if matches!(e.key, Key::Named(NamedKey::Escape))
                    && e.modifiers.is_empty()
                    && !text_focus.is_any_focused()
                {
                    e.stop_propagation();
                    e.prevent_default();
                    keymap.consume_key_up(e.code);
                    background_tabs_state.close();
                    page_ctx.request_focus_active_surface();
                    return;
                }
                if accel && !shift {
                    let has_any = !core.model().peek().background_tabs.is_empty();
                    match e.code {
                        Code::KeyL => {
                            e.stop_propagation();
                            e.prevent_default();
                            keymap.consume_key_up(e.code);
                            if has_any {
                                background_tabs_state.focus_url_bar();
                            } else {
                                background_tabs_state.focus_empty_input();
                            }
                            return;
                        }
                        Code::KeyT => {
                            e.stop_propagation();
                            e.prevent_default();
                            keymap.consume_key_up(e.code);
                            core.invoke_or_log(Command::BackgroundTabNew {
                                url: None,
                                open_ui: true,
                            });
                            background_tabs_state.focus_empty_input();
                            return;
                        }
                        Code::KeyW => {
                            if let Some(tid) = *background_tabs_state.selected_tab.peek() {
                                e.stop_propagation();
                                e.prevent_default();
                                keymap.consume_key_up(e.code);
                                core.invoke_or_log(Command::BackgroundTabClose { tab_id: tid });
                                return;
                            }
                        }
                        _ => {}
                    }
                }
                return;
            }
            if vim_picker_state.is_open()
                || region_picker_state.is_active()
                || media_preview_state.is_open()
                || share_state.is_open()
                || sync_ui_state.has_open_overlay()
                || space_editing_state.has_modal_open()
                || confirm_state.is_open()
                || core.model().peek().pending_extension_prompt.is_some()
            {
                return;
            }
            if core.model().peek().ime.is_composing {
                return;
            }
            let (vim_enabled, mode_transition_pending, game_passthrough) = {
                let model = core.model().peek();
                (
                    model.vim_mode_enabled,
                    model.mode_transition_pending,
                    model.is_pointer_lock_passthrough() || model.is_dom_fullscreen_vim_passthrough(),
                )
            };
            let try_extension_shortcut = |e: &Event<KeyboardEventData>| -> bool {
                if game_passthrough
                    || text_focus.is_any_focused()
                    || address_bar_state.is_open()
                    || menu_state.has_open_overlay()
                {
                    return false;
                }
                let matched_ext_cmd = {
                    let model = core.model().peek();
                    match_extension_shortcut(e, &model.extension_commands)
                        .map(|c| (c.extension_id.clone(), c.name.clone()))
                };
                if let Some((extension_id, name)) = matched_ext_cmd {
                    e.stop_propagation();
                    e.prevent_default();
                    core.invoke_or_log(Command::ExtensionInvokeCommand { extension_id, name });
                    return true;
                }
                false
            };
            if !vim_enabled && try_extension_shortcut(&e) {
                return;
            }
            if text_focus.is_any_focused() && is_text_editing_key(&e, vim_enabled) {
                return;
            }
            if (dock_state.captures_text_input() || space_editing_state.captures_text_input())
                && !e
                    .modifiers
                    .intersects(Modifiers::CONTROL | Modifiers::ALT | Modifiers::META)
            {
                return;
            }
            let library_space_renaming = library_state.is_open() && library_spaces_state.is_renaming();
            if !address_bar_state.is_open()
                && !sidebar_state.takes_typing()
                && !library_space_renaming
                && !menu_state.has_open_overlay()
                && crate::ui::library::nav::handle_library_key_down(&e, &core, &library_state)
            {
                return;
            }
            if !address_bar_state.is_open()
                && !sidebar_state.takes_typing()
                && !library_space_renaming
                && !dock_state.captures_text_input()
                && crate::ui::vim::handle_focus_key_down(&e, &core)
            {
                return;
            }
            if mode_transition_pending
                && !game_passthrough
                && !address_bar_state.is_open()
                && !menu_state.has_open_overlay()
            {
                keymap.hold_key_down(e.data().clone());
                return;
            }
            if library_state.is_open()
                && e.code == Code::KeyS
                && e.modifiers.intersects(Modifiers::CONTROL | Modifiers::META)
            {
                return;
            }
            let library_field_focused = library_state.is_open()
                && (library_state.nav.is_search_focused() || library_state.nav.is_form_input_focused());
            if library_field_focused
                && !e.modifiers.intersects(Modifiers::ALT | Modifiers::META)
                && !(e.modifiers.contains(Modifiers::CONTROL) && e.modifiers.contains(Modifiers::SHIFT))
            {
                return;
            }
            if address_bar_state.is_open()
                || find_bar.is_open()
                || sidebar_state.takes_typing()
                || library_space_renaming
                || menu_state.has_open_overlay()
                || devtools_modals.is_any_open()
                || space_editing_state.captures_text_input()
            {
                return;
            }
            if extension_popup_state.is_open() {
                let consumed = {
                    let model = core.model().peek();
                    extension_popup_state.handle_key_down(&e, &model)
                };
                if consumed {
                    e.stop_propagation();
                    e.prevent_default();
                    keymap.consume_key_up(e.code);
                    return;
                }
            }
            if !keymap.handle_global_key_down(&e, &core) {
                crate::ui::vim::leave_window_mode_on_unused_key(&e, &core, &keymap);
                // Reader View keyboard shortcuts (Firefox `AboutReader.sys.mjs` / `NarrateControls`):
                // `n` toggles Read Aloud, `ArrowLeft`/`ArrowRight` skip paragraphs while Narrate is active.
                if !game_passthrough && !library_state.is_open() && e.modifiers.is_empty() {
                    let reader_nav = {
                        let model = core.model().peek();
                        model.active_tab.and_then(|tid| {
                            model.reader_sessions.get(&tid).map(|s| {
                                let ready = matches!(s.status, zendia_browser_core::reader::ReaderSessionStatus::Ready);
                                let narrating =
                                    s.narrate.state != zendia_browser_core::reader::NarratePlaybackState::Stopped;
                                (tid, ready, narrating)
                            })
                        })
                    };
                    if let Some((tid, true, narrating)) = reader_nav {
                        let reader_cmd = match &e.key {
                            Key::Character(ch) if ch.eq_ignore_ascii_case("n") => {
                                Some(zendia_browser_core::reader::ReaderAction::NarrateToggle { tab_id: Some(tid) })
                            }
                            Key::Named(NamedKey::ArrowLeft) if narrating => {
                                Some(zendia_browser_core::reader::ReaderAction::NarratePrev { tab_id: Some(tid) })
                            }
                            Key::Named(NamedKey::ArrowRight) if narrating => {
                                Some(zendia_browser_core::reader::ReaderAction::NarrateNext { tab_id: Some(tid) })
                            }
                            _ => None,
                        };
                        if let Some(action) = reader_cmd {
                            e.stop_propagation();
                            e.prevent_default();
                            keymap.consume_key_up(e.code);
                            core.invoke_or_log(Command::Reader(action));
                            return;
                        }
                    }
                }
                if extension_popup_state.is_open() && e.code == Code::Escape {
                    e.stop_propagation();
                    e.prevent_default();
                    extension_popup_state.request_close();
                    return;
                }
                // In F11 browser fullscreen with no live page surface focused (e.g. empty space or chrome focus),
                // Escape exits fullscreen directly. When a live page is focused, Escape goes to the page first and
                // exits F11 on `ViewFinishHandlingKeyEvent` only if the page did not consume it.
                if matches!(e.key, Key::Named(NamedKey::Escape))
                    && e.modifiers.is_empty()
                    && core.model().peek().fullscreen.is_browser_fullscreen_only()
                    && page_ctx.tracker().borrow().focused_view().is_none()
                {
                    e.stop_propagation();
                    e.prevent_default();
                    core.invoke_or_log(Command::FullscreenExit);
                    return;
                }
                if vim_enabled {
                    let _ = try_extension_shortcut(&e);
                }
            }
        }
    };

    // Pages and Zendia's own interface draw at the display's native refresh rate (updated reactively from
    // winit display metadata), or capped to 60 FPS under Settings' limit.
    let last_fps_limit = use_hook(|| std::rc::Rc::new(std::cell::Cell::new(None::<bool>)));
    let limit_frame_rate_60 = core
        .read_slices(crate::ui::core_view::SliceMask::SETTINGS)
        .settings
        .limit_frame_rate_60;
    if last_fps_limit.get() != Some(limit_frame_rate_60) {
        last_fps_limit.set(Some(limit_frame_rate_60));
        rt.apply_frame_rate_limit(limit_frame_rate_60);
    }

    let current_window_dpr = (*Platform::get().current_window().scale_factor.read()).max(0.1);
    let last_stage_logical = use_hook(|| std::rc::Rc::new(std::cell::Cell::new((0.0_f32, 0.0_f32))));
    {
        let (lw, lh) = last_stage_logical.get();
        if lw > 0.0 && lh > 0.0 {
            let width = (f64::from(lw) * current_window_dpr).round() as i32;
            let height = (f64::from(lh) * current_window_dpr).round() as i32;
            if hub_adapter.set_default_viewport((width, height), current_window_dpr) && width > 0 && height > 0 {
                viewport_known.set_if_modified(true);
            }
        }
    }

    let last_observed_os_fullscreen = use_hook(|| std::rc::Rc::new(std::cell::Cell::new(false)));
    let on_stage_sized = {
        let adapter = Arc::clone(&hub_adapter);
        let stub_core_for_stage = Arc::clone(&stub_core);
        let last_os_fs = std::rc::Rc::clone(&last_observed_os_fullscreen);
        let last_stage_logical = std::rc::Rc::clone(&last_stage_logical);
        move |e: Event<SizedEventData>| {
            last_stage_logical.set((e.area.width(), e.area.height()));
            let dpr = (*Platform::get().current_window().scale_factor.peek()).max(0.1);
            let width = (e.area.width() as f64 * dpr).round() as i32;
            let height = (e.area.height() as f64 * dpr).round() as i32;
            if adapter.set_default_viewport((width, height), dpr) && width > 0 && height > 0 {
                viewport_known.set_if_modified(true);
            }
            let fullscreen_core = Arc::clone(&stub_core_for_stage);
            let last_os_fs = std::rc::Rc::clone(&last_os_fs);
            Platform::get().with_window(Platform::window_id(), move |window| {
                let os_fullscreen = window.fullscreen().is_some();
                if os_fullscreen != last_os_fs.get() {
                    last_os_fs.set(os_fullscreen);
                    fullscreen_core.reconcile_os_window_fullscreen(window_id, os_fullscreen);
                }
                vim_statusline_state.set_fullscreen(
                    fullscreen_core
                        .model_for_window(window_id)
                        .fullscreen
                        .is_dom_fullscreen(),
                );
            });
        }
    };

    // Toasts about downloads stay quiet while the library shows them.
    if is_focused_window {
        stub_core.set_library_open(library_state.is_open());
    }

    let page_content: Element = if active_tab_id.is_some() {
        PageArea::new(PaneMode::Live).into_element()
    } else if is_private_window {
        PrivateWindowEmptySurface.into_element()
    } else {
        // No tab is shown: it looks like an empty tab, whether or not the list has tabs waiting to be loaded.
        let glass = crate::ui::chrome::page_shows_window_glass("");
        let (is_first, is_home) = {
            use crate::ui::core_view::SliceMask;
            let model = core.read_slices(SliceMask::SETTINGS | SliceMask::PROFILES);
            (
                crate::ui::profiles::shows_first_tab(&model, None),
                crate::ui::profiles::shows_home_tab(&model, None),
            )
        };
        rect()
            .width(Size::fill())
            .height(Size::fill())
            .background(if glass {
                Color::TRANSPARENT
            } else {
                theme.color(ThemeRole::Surface)
            })
            .maybe_child(is_first.then_some(crate::ui::profiles::FirstTabSurface))
            .maybe_child((is_home && !is_first).then_some(crate::ui::profiles::HomeTabSurface { in_front: true }))
            .into_element()
    };

    let page_stage = PageStage::new()
        .on_sized(on_stage_sized)
        .page(page_content)
        .overlay(VimOverlayLayer::new())
        .overlay(crate::ui::page::find_bar::FindBar::default());

    // While onboarding covers the window, the browser stays as it is, moved out of sight: Freya draws the whole window
    // every frame, and nothing outside a clipped box is drawn.
    let covered = onboarding.covers_browser();
    let browser = rect()
        .width(Size::fill())
        .height(Size::fill())
        .maybe(covered, |element| {
            element.overflow(Overflow::Clip).offset_x(OUT_OF_SIGHT)
        })
        // Nor does a screen reader read out what isn't there to be seen. NB: Without a role of its own, AccessKit never
        // tells anyone what's in here again once it's no longer hidden.
        .a11y_role(AccessibilityRole::Group)
        .maybe(onboarding.hides_browser(), |element| {
            element.a11y_builder(|node| node.set_hidden())
        })
        .child(if is_popup_window {
            crate::ui::chrome::popup_window::PopupWindowShell::new(page_stage).into_element()
        } else {
            WindowShell::new(location, location_a11y_id, page_stage).into_element()
        })
        .child(crate::ui::background_tabs::BackgroundTabsOverlay)
        .child(MenuLayer)
        .child(crate::ui::devtools::DevToolsModalLayer)
        .child(AddressBarLayer)
        .child(crate::ui::page::screenshot::ScreenshotOverlay)
        .child(crate::ui::page::print_dialog::PrintDialogLayer)
        .child(crate::ui::chrome::toolbar_customizer::ToolbarCustomizerLayer)
        .child(VimPickerOverlay)
        .child(MediaPreviewOverlay)
        .child(crate::ui::downloads::DownloadDetailsLayer)
        .child(crate::ui::downloads::torrent_add::TorrentAddLayer)
        .child(crate::ui::downloads::add_dialog::AddDownloadLayer)
        .child(crate::ui::downloads::properties::DownloadPropertiesLayer)
        .child(crate::ui::downloads::archive_password::ArchivePasswordLayer)
        .child(crate::ui::extensions::sites::ExtensionSitesLayer)
        .child(crate::ui::downloads::click_n_load::ClickNLoadLayer)
        .child(crate::ui::downloads::video_panel::VideoPanelLayer)
        .child(GradientGeneratorOverlay)
        .child(SpaceIconPickerOverlay)
        .child(crate::ui::confirm::ConfirmOverlay)
        .child(ShareConfirmOverlay)
        .child(crate::ui::sync::SyncOverlayLayer)
        .child(crate::ui::import::ImportDialogOverlay)
        .child(crate::ui::import::DefaultBrowserPromptOverlay)
        .child(crate::ui::profiles::ProfilesPopup)
        .child(crate::ui::privacy::ClearDataDialogOverlay::for_browser())
        .child(UpdatePromptOverlay)
        .child(ExtensionPopupOverlay)
        .child(ExtensionPromptOverlay)
        .child(DictationDebugOverlay::new())
        .child(DownloadArcLayer { pinned_progress: None });

    // Every window kind (popups too) follows its primary button for page drags (`ui::dnd`).
    let primary_press = |e: &Event<PointerEventData>| e.button().is_none_or(|button| button == MouseButton::Left);
    let drag_ctx_down = drag_ctx.clone();
    let page_ctx_down = page_ctx.clone();
    let drag_ctx_up = drag_ctx.clone();
    let page_ctx_up = page_ctx.clone();
    let drag_ctx_released = drag_ctx.clone();
    rect()
        .width(Size::fill())
        .height(Size::fill())
        .on_global_pointer_down(move |e: Event<PointerEventData>| {
            let loc = e.global_location();
            last_click_pos.set(Some((loc.x as f32, loc.y as f32)));
            // A page's own drag still going at a new press lost its release.
            drag_ctx_down.end_page_only_drag(None, Some(&page_ctx_down));
            if primary_press(&e) {
                drag_ctx_down.set_primary_held(true);
            }
        })
        // The capture event: a control may cancel the plain one, and side panels stay open for as long as this is held.
        .on_capture_global_pointer_up(move |e: Event<PointerEventData>| {
            if primary_press(&e) {
                drag_ctx_released.set_primary_held(false);
            }
        })
        .on_global_pointer_up(move |e: Event<PointerEventData>| {
            if primary_press(&e) {
                let loc = e.global_location();
                drag_ctx_up.end_page_only_drag(Some((loc.x as f32, loc.y as f32)), Some(&page_ctx_up));
            }
        })
        .on_global_key_down(on_global_key_down)
        .on_global_key_up(on_global_key_up)
        .child(browser)
        .child(OnboardingLayer)
        .child(CloseWarningOverlay)
}
