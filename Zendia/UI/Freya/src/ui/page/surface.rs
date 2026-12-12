/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! [`PageSurface`]: self-measuring, self-routing Freya component displaying one Hub web view.

use crate::input;
use crate::ui::chrome::address_bar::try_use_address_bar_state;
use crate::ui::chrome::menus::try_use_menu_state;
use crate::ui::core_view::use_core;
use crate::ui::extensions::try_use_extension_popup_state;
use crate::ui::kit::surface_glass;
use crate::ui::page::find_bar::FindBarState;
use crate::ui::page::gestures::{gesture_phase_from_touch, try_use_page_gestures};
use crate::ui::page::keymap_context::use_keymap;
use crate::ui::page::page_dialog::PageDialogLayer;
use crate::ui::page::page_tips::{PageTips, PointerTrack};
use crate::ui::page::surface_store::{SurfaceRect, use_page_surfaces};
use crate::ui::panels::try_use_dock_state;
use crate::ui::theme::{ThemeRole, use_theme};
use crate::ui::vim::try_use_vim_statusline_state;
use freya::elements::image::image;
use freya::prelude::*;
use hub_protocol::Web_DevicePixelPoint;
use std::cell::RefCell;
use std::rc::Rc;
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::TabId;
use zendia_browser_core::vim_keys::VimCommand;

/// Identifies which Hub view a [`PageSurface`] displays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SurfaceTarget {
    /// Resolves the live Hub `view_id` from a tab in [`BrowserCore`](zendia_browser_core::BrowserCore).
    Tab(TabId),
    /// Binds directly to a Hub `view_id` (used for non-tab web views such as Glance and web chat panels).
    #[allow(dead_code)]
    View(u64),
}

/// The command a clipboard key runs on a page: cut, copy, paste, paste as plain text and select all, with Ctrl, or
/// with Cmd on macOS.
fn clipboard_command(e: &KeyboardEventData, tab_id: TabId) -> Option<Command> {
    let accel = e.modifiers.contains(Modifiers::CONTROL) || e.modifiers.contains(Modifiers::META);
    if !accel || e.modifiers.contains(Modifiers::ALT) {
        return None;
    }
    let shift = e.modifiers.contains(Modifiers::SHIFT);
    let tab_id = Some(tab_id);
    match (e.code, shift) {
        (Code::KeyZ, false) => Some(Command::PageUndo { tab_id }),
        (Code::KeyZ, true) | (Code::KeyY, false) => Some(Command::PageRedo { tab_id }),
        (Code::KeyX, false) => Some(Command::PageCut { tab_id }),
        (Code::KeyC, false) => Some(Command::PageCopy { tab_id }),
        (Code::KeyV, false) => Some(Command::PagePaste {
            tab_id,
            match_style: false,
        }),
        (Code::KeyV, true) => Some(Command::PagePaste {
            tab_id,
            match_style: true,
        }),
        (Code::KeyA, false) => Some(Command::PageSelectAll { tab_id }),
        _ => None,
    }
}

fn device_point(location: CursorPoint, device_pixel_ratio: f64) -> Web_DevicePixelPoint {
    Web_DevicePixelPoint {
        x: (location.x * device_pixel_ratio).round() as i32,
        y: (location.y * device_pixel_ratio).round() as i32,
    }
}

/// Displays a single Hub web view at its own measured layout rect, manages its visibility, and routes pointer, wheel,
/// and keyboard events exclusively to that view.
#[derive(Clone, PartialEq)]
pub struct PageSurface {
    target: SurfaceTarget,
    a11y_id: Option<AccessibilityId>,
    width: Size,
    height: Size,
    show_focus_ring: bool,
    accept_direct_file_drop: bool,
    key: DiffKey,
}

impl KeyExt for PageSurface {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl PageSurface {
    pub fn for_tab(tab_id: TabId) -> Self {
        Self {
            target: SurfaceTarget::Tab(tab_id),
            a11y_id: None,
            width: Size::fill(),
            height: Size::fill(),
            show_focus_ring: false,
            accept_direct_file_drop: true,
            key: DiffKey::None,
        }
    }

    #[allow(dead_code)]
    pub fn for_view(view_id: u64) -> Self {
        Self {
            target: SurfaceTarget::View(view_id),
            a11y_id: None,
            width: Size::fill(),
            height: Size::fill(),
            show_focus_ring: false,
            accept_direct_file_drop: true,
            key: DiffKey::None,
        }
    }

    /// Controls whether an auxiliary `SurfaceTarget::View` handles `PlatformEvent::File` drops directly.
    /// Panels that route drops through `DragContextState` (e.g. Web Chat) set this to `false` to prevent
    /// double-dispatching external file drops to the underlying Hub view.
    pub fn accept_direct_file_drop(mut self, accept: bool) -> Self {
        self.accept_direct_file_drop = accept;
        self
    }

    #[allow(dead_code)]
    pub fn a11y_id(mut self, a11y_id: AccessibilityId) -> Self {
        self.a11y_id = Some(a11y_id);
        self
    }

    pub fn width(mut self, width: Size) -> Self {
        self.width = width;
        self
    }

    pub fn height(mut self, height: Size) -> Self {
        self.height = height;
        self
    }

    pub fn show_focus_ring(mut self, show: bool) -> Self {
        self.show_focus_ring = show;
        self
    }
}

impl Component for PageSurface {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let keymap = use_keymap();
        let page_ctx = use_page_surfaces();
        let dock_state = try_use_dock_state();
        let vim_state = try_use_vim_statusline_state();
        let page_gestures = try_use_page_gestures();
        let menu_state = try_use_menu_state();
        let address_bar_state = try_use_address_bar_state();
        let find_bar_state = try_consume_context::<FindBarState>();
        let extension_popup_state = try_use_extension_popup_state();

        let fallback_a11y_id = use_hook(AccessibilityId::new_unique);
        let a11y_id = self.a11y_id.unwrap_or(fallback_a11y_id);
        page_ctx.register_surface_a11y(a11y_id);

        let view_id = match self.target {
            SurfaceTarget::Tab(tab_id) => core.model().read().tab(tab_id).and_then(|tab| tab.view_id),
            SurfaceTarget::View(view_id) => Some(view_id),
        };

        let mounted_view: Rc<RefCell<Option<u64>>> = use_hook(|| Rc::new(RefCell::new(None)));
        let pointer = use_hook(PointerTrack::default);
        // The tab's page waits on a dialog: it takes no input until the dialog is answered (`page_dialog.rs`).
        let dialog_tab = match self.target {
            SurfaceTarget::Tab(tab_id) => Some(tab_id),
            // NB: A panel's page (web chat, an extension popup) keeps its dialogs under its view's id.
            SurfaceTarget::View(view_id) => Some(TabId(view_id)),
        };
        let page_blocked = move |model: &zendia_browser_core::model::BrowserModel| {
            dialog_tab.is_some_and(|tab_id| {
                model
                    .page_dialogs
                    .get(&tab_id)
                    .is_some_and(|dialog| dialog.kind.is_modal())
                    || model.http_auth_prompts.contains_key(&tab_id)
                    || model.web_share_prompts.contains_key(&tab_id)
                    || model
                        .tab_crash_overlays
                        .get(&tab_id)
                        .is_some_and(|overlay| overlay.active)
            })
        };
        let node_picker_active_in = move |model: &zendia_browser_core::model::BrowserModel| {
            dialog_tab.is_some_and(|tab_id| model.tab(tab_id).is_some_and(|tab| tab.is_node_picker_active))
        };
        // Acting on the page again closes a validation bubble, as the old Zendia's did.
        let dismiss_validation = {
            let page_ctx = page_ctx.clone();
            move || {
                let Some(view_id) = view_id else { return };
                let surfaces = page_ctx.surfaces();
                let has = surfaces.peek().get(&view_id).is_some_and(|s| s.validation.is_some());
                if has {
                    let mut surfaces = surfaces;
                    if let Some(surface) = surfaces.write().get_mut(&view_id) {
                        surface.validation = None;
                    }
                }
            }
        };
        let last_rect: Rc<RefCell<Option<SurfaceRect>>> = use_hook(|| Rc::new(RefCell::new(None)));

        // Sync visibility/viewport lifecycle when this component mounts or switches to a different view_id.
        {
            let mut current_mounted = mounted_view.borrow_mut();
            if *current_mounted != view_id {
                if let Some(old_id) = *current_mounted {
                    page_ctx.unregister_view_surface(old_id, a11y_id);
                    page_ctx.tracker().borrow_mut().unmount_surface(old_id);
                }
                if let Some(new_id) = view_id {
                    let cached_rect = *last_rect.borrow();
                    {
                        let mut tracker = page_ctx.tracker().borrow_mut();
                        tracker.mount_surface(new_id);
                        if let Some(rect) = cached_rect {
                            tracker.set_surface_rect(new_id, rect);
                        }
                    }
                    page_ctx.register_view_surface(new_id, a11y_id);
                }
                *current_mounted = view_id;
            }
        }

        // Unmount on component drop so off-screen views transition to Hidden and stop producing frames.
        use_drop({
            let mounted_view = Rc::clone(&mounted_view);
            let page_ctx = page_ctx.clone();
            move || {
                let prev_id = mounted_view.borrow_mut().take();
                if let Some(old_id) = prev_id {
                    page_ctx.unregister_view_surface(old_id, a11y_id);
                    page_ctx.tracker().borrow_mut().unmount_surface(old_id);
                }
            }
        });

        // Keep Hub system focus and core keyed_page aligned with Freya focus for this surface (`RT-02`, `EXT-02`).
        let focus = use_focus(a11y_id);
        let is_focused = focus() != Focus::Not;
        if let Some(view_id) = view_id {
            if is_focused {
                page_ctx.record_focused_surface(a11y_id, view_id);
                let desired_keyed = match self.target {
                    SurfaceTarget::View(vid) => Some(TabId(vid)),
                    SurfaceTarget::Tab(_) => None,
                };
                if core.model().peek().keyed_page != desired_keyed {
                    core.invoke_or_log(Command::Vim(VimCommand::KeyedPageChanged { tab_id: desired_keyed }));
                }
            } else {
                page_ctx.clear_focused_view_if(view_id);
            }
        }

        let on_sized = {
            let page_ctx = page_ctx.clone();
            let last_rect = Rc::clone(&last_rect);
            move |e: Event<SizedEventData>| {
                let dpr = *Platform::get().current_window().scale_factor.peek();
                let measured = SurfaceRect::from_area(e.area, dpr);
                *last_rect.borrow_mut() = Some(measured);
                if let Some(view_id) = view_id {
                    page_ctx.tracker().borrow_mut().set_surface_rect(view_id, measured);
                    page_ctx.on_surface_rect_updated(view_id);
                }
            }
        };

        let target = self.target;
        let drag_ctx = crate::ui::dnd::try_use_drag_context();
        let page_drop_hint = match target {
            SurfaceTarget::Tab(tab_id) => drag_ctx.as_ref().and_then(|ctx| ctx.hovered_page_drop(tab_id)),
            SurfaceTarget::View(_) => None,
        };
        // Auxiliary web views (`SurfaceTarget::View`) still take direct file drops; main tab surfaces route
        // enter/move/leave/drop through `DragContextState` -> `PageSurfaceTracker` so hover feedback and drops run once.
        let accept_direct_file_drop = self.accept_direct_file_drop;
        let on_file_drop = {
            let page_ctx = page_ctx.clone();
            move |e: Event<FileEventData>| {
                if !accept_direct_file_drop || !matches!(target, SurfaceTarget::View(_)) {
                    return;
                }
                let Some(view_id) = view_id else {
                    return;
                };
                let mut tracker = page_ctx.tracker().borrow_mut();
                let Some(rect) = tracker.surface_rect(view_id) else {
                    return;
                };
                let dpr = rect.device_pixel_ratio;
                let local = CursorPoint::new(e.cursor.x - rect.x as f64, e.cursor.y - rect.y as f64);
                tracker.send_file_drop(
                    view_id,
                    device_point(local, dpr),
                    device_point(e.cursor, dpr),
                    &e.file_paths,
                );
            }
        };
        let on_mouse_down = {
            let page_ctx = page_ctx.clone();
            let core = core.clone();
            let dismiss_validation = dismiss_validation.clone();
            move |e: Event<MouseEventData>| {
                if dock_state.is_some_and(|ds| ds.is_any_panel_resizing()) {
                    return;
                }
                dismiss_validation();
                a11y_id.request_focus();
                if let Some(view_id) = view_id {
                    page_ctx.record_focused_surface(a11y_id, view_id);
                }
                match target {
                    SurfaceTarget::Tab(tab_id) => {
                        if core.model().peek().keyed_page.is_some() {
                            core.invoke_or_log(Command::Vim(VimCommand::KeyedPageChanged { tab_id: None }));
                        }
                        if core.model().peek().active_tab != Some(tab_id) {
                            core.invoke_or_log(Command::TabActivate { tab_id });
                        }
                    }
                    SurfaceTarget::View(vid) => {
                        if core.model().peek().keyed_page != Some(TabId(vid)) {
                            core.invoke_or_log(Command::Vim(VimCommand::KeyedPageChanged {
                                tab_id: Some(TabId(vid)),
                            }));
                        }
                    }
                }
                // A click ends a jump, unless it is staying inside a CAPTCHA challenge (`ZendiaJumpContent:1009`, `CAP-03`).
                if core
                    .model()
                    .peek()
                    .page_hints
                    .as_ref()
                    .is_some_and(|hints| !hints.staying)
                {
                    core.invoke_or_log(Command::Page(
                        zendia_browser_core::page_actions::PageAction::PageHintCancel,
                    ));
                }
                let (Some(view_id), Some(button)) = (view_id, e.button) else {
                    return;
                };
                let dpr = *Platform::get().current_window().scale_factor.peek();
                let pt = device_point(e.element_location, dpr);
                if node_picker_active_in(&core.model().peek()) {
                    if button == MouseButton::Left {
                        let tracker = page_ctx.tracker().borrow();
                        if tracker.has_ctrl_or_meta() {
                            tracker.send_node_picker_preview(view_id, pt);
                        } else {
                            tracker.send_node_picker_pick(view_id, pt);
                        }
                    }
                    return;
                }
                page_ctx.tracker().borrow_mut().send_mouse_down(
                    view_id,
                    pt,
                    device_point(e.global_location, dpr),
                    input::mouse_button(button),
                );
            }
        };

        let on_mouse_up = {
            let tracker = Rc::clone(page_ctx.tracker());
            move |e: Event<MouseEventData>| {
                if dock_state.is_some_and(|ds| ds.is_any_panel_resizing()) {
                    return;
                }
                let (Some(view_id), Some(button)) = (view_id, e.button) else {
                    return;
                };
                let dpr = *Platform::get().current_window().scale_factor.peek();
                tracker.borrow_mut().send_mouse_up(
                    view_id,
                    device_point(e.element_location, dpr),
                    device_point(e.global_location, dpr),
                    input::mouse_button(button),
                );
            }
        };

        let on_mouse_move = {
            let tracker = Rc::clone(page_ctx.tracker());
            let pointer = pointer.clone();
            let core = core.clone();
            move |e: Event<MouseEventData>| {
                if dock_state.is_some_and(|ds| ds.is_any_panel_resizing()) {
                    return;
                }
                pointer.moved(e.element_location.x as f32, e.element_location.y as f32);
                if page_blocked(&core.model().peek()) {
                    return;
                }
                let Some(view_id) = view_id else { return };
                let dpr = *Platform::get().current_window().scale_factor.peek();
                let pt = device_point(e.element_location, dpr);
                if node_picker_active_in(&core.model().peek()) {
                    tracker.borrow().send_node_picker_hover(view_id, pt);
                    return;
                }
                let screen = device_point(e.global_location, dpr);
                tracker.borrow_mut().send_mouse_move(view_id, pt, screen.clone());
                // Under the pointer lock the pointer is put back where the lock began once it strays, so it never
                // reaches the window's edge (only its motion counts).
                let anchor = tracker.borrow().pointer_lock_anchor(view_id);
                if let Some((ax, ay)) = anchor
                    && ((screen.x - ax).abs() > 120 || (screen.y - ay).abs() > 120)
                {
                    Platform::get().with_window(Platform::window_id(), move |window| {
                        let _ = window.set_cursor_position(freya::winit::dpi::PhysicalPosition::new(ax, ay));
                    });
                    tracker.borrow_mut().rebase_pointer_lock((ax, ay));
                }
            }
        };

        let on_pointer_leave = {
            let tracker = Rc::clone(page_ctx.tracker());
            let core = core.clone();
            move |_: Event<PointerEventData>| {
                let Some(view_id) = view_id else { return };
                if node_picker_active_in(&core.model().peek()) {
                    tracker.borrow().send_node_picker_clear(view_id);
                    return;
                }
                tracker.borrow_mut().send_mouse_leave(view_id);
            }
        };

        let on_wheel = {
            let tracker = Rc::clone(page_ctx.tracker());
            let core = core.clone();
            let dismiss_validation = dismiss_validation.clone();
            let page_gestures = page_gestures.clone();
            move |e: Event<WheelEventData>| {
                if page_blocked(&core.model().peek()) {
                    return;
                }
                dismiss_validation();
                if let Some(state) = vim_state {
                    state.notify_page_scroll();
                }
                crate::ui::vim::follow_page_scroll(&core);
                let Some(view_id) = view_id else { return };
                let dpr = *Platform::get().current_window().scale_factor.peek();
                let scroll_phase = input::scroll_gesture_phase(e.source, e.phase);
                let input_id = if !matches!(e.source, WheelSource::Line)
                    && let SurfaceTarget::Tab(tab_id) = target
                    && let Some(gestures) = &page_gestures
                {
                    let ctx = {
                        let model = core.model().peek();
                        let tab = model.tab(tab_id);
                        zendia_browser_core::gestures::SwipeContext {
                            tab_id,
                            view_id,
                            can_go_back: tab.is_some_and(|t| t.can_navigate_back),
                            can_go_forward: tab.is_some_and(|t| t.can_navigate_forward),
                            in_glance: model.glance.as_ref().is_some_and(|g| g.tab_id == tab_id),
                            enabled: model.settings.touchpad_swipe_navigation && !model.fullscreen.is_dom_fullscreen(),
                        }
                    };
                    gestures.record_touchpad_wheel(
                        ctx,
                        (e.element_location.x, e.element_location.y),
                        e.delta_x,
                        e.delta_y,
                        gesture_phase_from_touch(e.phase),
                        &core,
                    )
                } else {
                    0
                };
                tracker.borrow_mut().send_wheel(
                    view_id,
                    device_point(e.element_location, dpr),
                    device_point(e.global_location, dpr),
                    (e.delta_x, e.delta_y),
                    e.source,
                    scroll_phase,
                    input_id,
                    dpr,
                );
            }
        };

        let on_key_down = {
            let keymap = keymap.clone();
            let core = core.clone();
            let tracker = Rc::clone(page_ctx.tracker());
            let dismiss_validation = dismiss_validation.clone();
            move |e: Event<KeyboardEventData>| {
                // Chrome menus, popups, floating address bar, and find bar own keyboard input while open so keys like
                // Escape never leak to the focused page (e.g. exiting F11 browser fullscreen while closing a menu).
                if menu_state.is_some_and(|m| m.has_open_overlay_peek())
                    || address_bar_state.is_some_and(|a| a.has_open_overlay())
                    || find_bar_state.is_some_and(|f| f.is_open())
                    || extension_popup_state.is_some_and(|p| p.is_open())
                {
                    keymap.consume_key_up(e.code);
                    return;
                }
                let model = core.model().peek();
                if page_blocked(&model) {
                    keymap.consume_key_up(e.code);
                    return;
                }
                // An open passkey prompt takes the keys (Return picks, Escape cancels), unless it is offered for the
                // page's field the user is typing in.
                if dialog_tab
                    .and_then(|tab| model.passkey_prompts.get(&tab))
                    .is_some_and(|prompt| prompt.open && !prompt.leaves_keyboard_to_page())
                {
                    keymap.consume_key_up(e.code);
                    return;
                }
                // DOM fullscreen (without keyboard lock) and pointer lock always intercept Escape at the browser level.
                if e.key == Key::Named(NamedKey::Escape)
                    && e.modifiers.is_empty()
                    && ((model.fullscreen.is_dom_fullscreen() && !model.fullscreen.keyboard_locked)
                        || model.fullscreen.is_pointer_locked())
                {
                    keymap.consume_key_up(e.code);
                    return;
                }
                if node_picker_active_in(&model) && e.code == Code::Escape {
                    drop(model);
                    keymap.consume_key_up(e.code);
                    e.stop_propagation();
                    if let Some(view_id) = view_id {
                        tracker.borrow().send_node_picker_cancel(view_id);
                    }
                    return;
                }
                // The list under a login field takes the arrows, Enter and Escape while it is open.
                if let Some(command) = model
                    .login_dropdown
                    .as_ref()
                    .filter(|dropdown| Some(dropdown.tab_id) == dialog_tab)
                    .and_then(|dropdown| {
                        crate::ui::page::login_dropdown::dropdown_key_command(
                            dropdown,
                            &e.key,
                            e.modifiers.contains(Modifiers::SHIFT),
                        )
                    })
                {
                    drop(model);
                    keymap.consume_key_up(e.code);
                    e.stop_propagation();
                    core.invoke_or_log(command);
                    return;
                }
                if !e
                    .modifiers
                    .intersects(Modifiers::CONTROL | Modifiers::ALT | Modifiers::META)
                {
                    dismiss_validation();
                }
                // Never let Vim keymaps or chrome shortcuts steal keys while an IME preedit session is active.
                if !model.ime.is_composing {
                    if crate::ui::vim::surface_keeps_keys(&model) || model.mode_transition_pending {
                        keymap.consume_key_up(e.code);
                        return;
                    }
                    if crate::ui::extensions::popup_hints_will_consume(&e, &model) {
                        keymap.consume_key_up(e.code);
                        return;
                    }
                    // A fullscreen page that locked the keyboard takes its keys before the browser's shortcuts
                    // (`navigator.keyboard.lock()`); only a held Escape still leaves.
                    let locked_by_page = model.fullscreen.page_takes_key(&format!("{:?}", e.code));
                    if !locked_by_page && keymap.will_consume_key_down(&e, &model) {
                        return;
                    }
                }
                drop(model);
                let Some(view_id) = view_id else { return };
                // The page leaves the clipboard keys to the browser, as Ladybird's own windows bind them to their Edit
                // actions: they act on the page that has the keys, in any mode a keymap leaves them to. A tab's page is
                // named by its tab id, a panel's page by its view id (`dialog_tab`).
                if let Some(command) = dialog_tab.and_then(|tab_id| clipboard_command(&e, tab_id)) {
                    keymap.consume_key_up(e.code);
                    core.invoke_or_log(command);
                    return;
                }
                let event = input::key_event(true, &e.key, e.code, e.modifiers);
                tracker.borrow().send_key(view_id, event);
            }
        };

        let on_key_up = {
            let keymap = keymap.clone();
            let tracker = Rc::clone(page_ctx.tracker());
            move |e: Event<KeyboardEventData>| {
                if keymap.take_consumed_key_up(e.code) {
                    return;
                }
                let Some(view_id) = view_id else { return };
                let event = input::key_event(false, &e.key, e.code, e.modifiers);
                tracker.borrow().send_key(view_id, event);
            }
        };

        let frame_dpr = {
            let surfaces = page_ctx.surfaces();
            let surfaces = surfaces.read();
            view_id
                .and_then(|id| surfaces.get(&id))
                .map_or(1.0, |surface| surface.frame_device_pixel_ratio)
        };
        let (background, cursor, frame, hovered_link) = {
            let surfaces = page_ctx.surfaces();
            let surfaces = surfaces.read();
            match view_id.and_then(|id| surfaces.get(&id)) {
                Some(surface) => (
                    surface.background,
                    surface.cursor,
                    surface
                        .frame
                        .clone()
                        .map(|frame| (frame, surface.frame_size, surface.frame_device_pixel_ratio)),
                    surface.hovered_link.clone(),
                ),
                None => ((255, 255, 255), CursorIcon::Default, None, None),
            }
        };

        // The page's viewport in logical pixels, which jump labels stay inside.
        let viewport = frame.as_ref().map_or((0.0, 0.0), |(_, (width, height), dpr)| {
            ((*width as f64 / dpr) as f32, (*height as f64 / dpr) as f32)
        });

        // An empty tab draws nothing: the window's glass shows through it (`page_shows_window_glass`).
        let (see_through, show_private_empty) = match self.target {
            SurfaceTarget::Tab(tab_id) => {
                let model = core.model().read();
                let is_empty = model
                    .tab(tab_id)
                    .is_some_and(|tab| crate::ui::chrome::page_shows_window_glass(&tab.url));
                let is_private = model.private_tabs.contains(&tab_id) || model.is_private_window();
                (is_empty, is_empty && is_private)
            }
            SurfaceTarget::View(_) => (false, false),
        };
        let background = if see_through {
            Color::TRANSPARENT
        } else {
            Color::from_rgb(background.0, background.1, background.2)
        };
        let frame = frame.filter(|_| !see_through);

        let panel_resizing = dock_state.is_some_and(|ds| !ds.slide_resizing.read().is_empty());
        let is_node_picking = node_picker_active_in(&core.model().read());
        let effective_cursor = if panel_resizing {
            CursorIcon::ColResize
        } else if is_node_picking {
            CursorIcon::Crosshair
        } else {
            cursor
        };

        let surface_rect = rect()
            .width(self.width.clone())
            .height(self.height.clone())
            .overflow(Overflow::Clip)
            .background(background)
            .a11y_id(a11y_id)
            .a11y_focusable(true)
            .a11y_role(AccessibilityRole::Document)
            .cursor(effective_cursor)
            .on_sized(on_sized)
            .on_mouse_down(on_mouse_down)
            .on_mouse_up(on_mouse_up)
            .on_mouse_move(on_mouse_move)
            .on_pointer_leave(on_pointer_leave)
            .on_wheel(on_wheel)
            .on_file_drop(on_file_drop)
            .on_key_down(on_key_down)
            .on_key_up(on_key_up)
            .maybe_child(frame.map(|(frame, (width, height), frame_dpr)| {
                image(frame)
                    .width(Size::px((width as f64 / frame_dpr) as f32))
                    .height(Size::px((height as f64 / frame_dpr) as f32))
            }))
            .maybe_child(show_private_empty.then_some(crate::ui::chrome::PrivateWindowEmptySurface))
            // Labels are kept under the tab's id (a panel's page: its view's id, as its dialogs are), never the view's:
            // a tab's view id is a different number once tabs come back from a session, and its labels would not show.
            .child(crate::ui::vim::page_hints::PageHintsOverlay::new(dialog_tab, viewport))
            .child(PageTips::new(view_id, pointer.clone(), viewport, frame_dpr))
            .maybe_child(hovered_link.map(|link| {
                rect().position(Position::new_absolute().left(0.).bottom(0.)).child(
                    surface_glass(6.0).child(
                        rect()
                            .max_width(Size::percent(85.0))
                            .overflow(Overflow::Clip)
                            .padding(Gaps::new(3., 8., 3., 8.))
                            .color(theme.color(ThemeRole::Text))
                            .corner_radius(CornerRadius::new_all(4.))
                            .child(
                                label()
                                    .text(link)
                                    .font_size(12.)
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis),
                            ),
                    ),
                )
            }))
            .maybe_child(dialog_tab.map(|tab_id| PageDialogLayer::new(tab_id, viewport)))
            .maybe_child(
                dialog_tab.map(|tab_id| crate::ui::page::login_dropdown::LoginDropdownLayer::new(tab_id, viewport)),
            )
            .maybe_child(dialog_tab.map(crate::ui::page::crash_overlay::CrashOverlay::new))
            .maybe_child(page_drop_hint.map(|hint| {
                let accent = theme.color(ThemeRole::Accent);
                rect()
                    .position(Position::new_absolute().left(0.0).top(0.0))
                    .width(Size::percent(100.0))
                    .height(Size::percent(100.0))
                    .interactive(Interactive::No)
                    .border(
                        Border::new()
                            .width(2.0)
                            .alignment(BorderAlignment::Inner)
                            .fill(accent.with_a(180)),
                    )
                    .child(
                        rect()
                            .position(Position::new_absolute().left(0.0).bottom(24.0))
                            .width(Size::percent(100.0))
                            .direction(Direction::Horizontal)
                            .main_align(Alignment::center())
                            .cross_align(Alignment::center())
                            .interactive(Interactive::No)
                            .child(
                                surface_glass(999.0)
                                    .variant(crate::ui::liquid_glass::GlassVariant::Default)
                                    .elevated(true)
                                    .optical(true)
                                    .adaptive(false)
                                    .pops_in(false)
                                    .child(
                                        rect()
                                            .padding(Gaps::new(7.0, 14.0, 7.0, 14.0))
                                            .direction(Direction::Horizontal)
                                            .cross_align(Alignment::center())
                                            .spacing(8.0)
                                            .child(
                                                crate::ui::kit::Icon::new("downloads")
                                                    .size(crate::ui::kit::IconSize::Regular)
                                                    .role(ThemeRole::Accent),
                                            )
                                            .child(
                                                label()
                                                    .text(hint)
                                                    .font_size(12.5)
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .color(theme.color(ThemeRole::Text)),
                                            ),
                                    ),
                            ),
                    )
            }));

        if self.show_focus_ring && is_focused {
            surface_rect.border(
                Border::new()
                    .width(2.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(theme.color(ThemeRole::FocusRing)),
            )
        } else {
            surface_rect
        }
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
