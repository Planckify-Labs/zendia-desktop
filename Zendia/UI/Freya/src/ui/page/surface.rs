/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! [`PageSurface`]: self-measuring, self-routing Freya component displaying one Hub web view.

use crate::frames;
use crate::input;
use crate::ui::chrome::address_bar::try_use_address_bar_state;
use crate::ui::chrome::menus::try_use_menu_state;
use crate::ui::chrome::sidebar::try_use_sidebar_state;
use crate::ui::core_view::use_core;
use crate::ui::extensions::try_use_extension_popup_state;
use crate::ui::kit::{surface_glass, use_surface_theme};
use crate::ui::page::find_bar::FindBarState;
use crate::ui::page::gestures::{gesture_phase_from_touch, try_use_page_gestures};
use crate::ui::page::keymap_context::use_keymap;
use crate::ui::page::page_dialog::PageDialogLayer;
use crate::ui::page::page_tips::{PageTips, PointerTrack};
use crate::ui::page::surface_store::{SurfaceRect, use_page_surfaces};
use crate::ui::panels::auto_hide::CLICK_TRAVEL;
use crate::ui::panels::try_use_dock_state;
use crate::ui::theme::{ThemeRole, use_theme};
use crate::ui::vim::try_use_vim_statusline_state;
use freya::prelude::*;
use hub_protocol::Web_DevicePixelPoint;
use std::cell::{Cell, RefCell};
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

/// Isolated status pill for hovered links so `LinkHover` updates never re-render [`PageSurface`].
#[derive(Clone, Copy, PartialEq)]
struct PageHoveredLinkPill {
    view_id: Option<u64>,
}

impl Component for PageHoveredLinkPill {
    fn render(&self) -> impl IntoElement {
        let page_ctx = use_page_surfaces();
        let theme = use_surface_theme();
        let hovered_link = self
            .view_id
            .and_then(|id| page_ctx.surfaces().read().get(&id).and_then(|s| s.hovered_link.clone()));
        let Some(link) = hovered_link else {
            return rect().into_element();
        };
        rect()
            .position(Position::new_absolute().left(0.).bottom(0.))
            .interactive(Interactive::No)
            .child(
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
            .into_element()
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
        let sidebar_state = try_use_sidebar_state();
        let address_bar_state = try_use_address_bar_state();
        let find_bar_state = try_consume_context::<FindBarState>();
        let extension_popup_state = try_use_extension_popup_state();
        let background_tabs_state = crate::ui::background_tabs::try_use_background_tabs_state();
        let surface_tab = match self.target {
            SurfaceTarget::Tab(tab_id) => Some(tab_id),
            SurfaceTarget::View(_) => None,
        };

        let fallback_a11y_id = use_hook(AccessibilityId::new_unique);
        let a11y_id = self.a11y_id.unwrap_or(fallback_a11y_id);
        page_ctx.register_surface_a11y(a11y_id);

        let view_id = match self.target {
            SurfaceTarget::Tab(tab_id) => core
                .read_slices(crate::ui::core_view::SliceMask::TABS)
                .tab(tab_id)
                .and_then(|tab| tab.view_id),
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
        // Subscribe to the window's effective scale factor so Wayland HiDPI fractional scaling and
        // monitor switches immediately re-send `ViewSetViewport` with the exact physical resolution.
        let current_dpr = (*Platform::get().current_window().scale_factor.read()).max(0.1);
        if let Some(view_id) = view_id {
            let dpr_updated = {
                let mut rect_slot = last_rect.borrow_mut();
                if let Some(rect) = rect_slot.as_mut()
                    && (rect.device_pixel_ratio - current_dpr).abs() > 1e-4
                {
                    rect.device_pixel_ratio = current_dpr;
                    Some(*rect)
                } else {
                    None
                }
            };
            if let Some(updated) = dpr_updated {
                page_ctx.tracker().borrow_mut().set_surface_rect(view_id, updated);
                page_ctx.on_surface_rect_updated(view_id);
            }
        }

        // Sync visibility/viewport lifecycle when this component mounts or switches to a different view_id.
        {
            let mut current_mounted = mounted_view.borrow_mut();
            if *current_mounted != view_id {
                if let Some(old_id) = *current_mounted {
                    page_ctx.unregister_view_surface(old_id, a11y_id);
                    page_ctx.tracker().borrow_mut().unmount_surface(old_id);
                }
                if let Some(new_id) = view_id {
                    let cached_rect = last_rect.borrow_mut().map(|mut rect| {
                        rect.device_pixel_ratio = current_dpr;
                        rect
                    });
                    if let Some(rect) = cached_rect {
                        *last_rect.borrow_mut() = Some(rect);
                    }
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
                    page_ctx.drop_view_surface(old_id, a11y_id);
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
            let drag_ctx_down = drag_ctx.clone();
            move |e: Event<MouseEventData>| {
                if dock_state.is_some_and(|ds| ds.is_any_panel_resizing()) {
                    return;
                }
                if e.button == Some(MouseButton::Right) {
                    let mut aborted = sidebar_state
                        .is_some_and(|s| s.abort_active_drag() || s.suppress_context_menu_after_drag_abort());
                    if let Some(ref dnd) = drag_ctx_down
                        && dnd.is_active()
                    {
                        dnd.finish_internal_drag(core.window_id(), true, &core, Some(&page_ctx));
                        aborted = true;
                    }
                    if aborted {
                        e.stop_propagation();
                        if let Some(ms) = menu_state {
                            ms.suppress_context_menu_briefly();
                        }
                        return;
                    }
                }
                if *Platform::get().current_window().focused_accessibility_id.peek() != a11y_id {
                    a11y_id.request_focus();
                }
                if let Some(view_id) = view_id {
                    page_ctx.record_focused_surface(a11y_id, view_id);
                }
                if let (Some(view_id), Some(button)) = (view_id, e.button) {
                    let dpr = (*Platform::get().current_window().scale_factor.peek()).max(0.1);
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
                    } else {
                        let screen = device_point(e.global_location, dpr);
                        // The click that puts a focused Slide panel away isn't the website's. A panel's own page is a
                        // `View`. Background tabs live inside their own modal overlay above the main window, so a
                        // hidden Slide panel underneath never intercepts their clicks or drags.
                        let is_background_tab = matches!(
                            target,
                            SurfaceTarget::Tab(tab_id) if core.model().peek().is_background_tab(tab_id)
                        );
                        let held = button == MouseButton::Left
                            && matches!(target, SurfaceTarget::Tab(_))
                            && !is_background_tab
                            && dock_state.is_some_and(|mut ds| ds.hold_page_press(&core.model().peek()));
                        let mut tracker = page_ctx.tracker().borrow_mut();
                        if held {
                            tracker.hold_press(view_id, pt, screen, CLICK_TRAVEL as f64 * dpr);
                        } else {
                            tracker.send_mouse_down(view_id, pt, screen, input::mouse_button(button));
                        }
                    }
                }
                dismiss_validation();
                match target {
                    SurfaceTarget::Tab(tab_id) => {
                        let (keyed_some, should_activate) = {
                            let model = core.model().peek();
                            (
                                model.keyed_page.is_some(),
                                model.active_tab != Some(tab_id) && !model.is_background_tab(tab_id),
                            )
                        };
                        if keyed_some {
                            core.invoke_or_log(Command::Vim(VimCommand::KeyedPageChanged { tab_id: None }));
                        }
                        if should_activate {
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
            let drag_ctx_move = drag_ctx.clone();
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
                if drag_ctx_move.as_ref().is_some_and(|drags| !drags.is_page_held()) {
                    tracker.borrow_mut().forget_held_press();
                }
                tracker.borrow_mut().send_mouse_move(view_id, pt, screen.clone());
                // Under the pointer lock fallback (environments without OS locked grab or raw DeviceEvent::MouseMotion),
                // recenter the pointer once it strays so it never reaches the window's edge.
                let anchor = {
                    let guard = tracker.borrow();
                    if guard.is_pointer_lock_using_raw_motion(view_id) {
                        None
                    } else {
                        guard.pointer_lock_anchor(view_id)
                    }
                };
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
                if sidebar_state.is_some_and(|s| s.handle_alt_space_scroll(&e, &core)) {
                    e.stop_propagation();
                    e.prevent_default();
                    return;
                }
                let Some(view_id) = view_id else { return };
                let (blocked, notify_vim_statusline, swipe_ctx) = {
                    let model = core.model().peek();
                    let blocked = page_blocked(&model);
                    let notify_vim = model.vim_mode_enabled && model.statusline.enabled;
                    let swipe_ctx = if !blocked && !matches!(e.source, WheelSource::Line) {
                        if let SurfaceTarget::Tab(tab_id) = target {
                            let tab = model.tab(tab_id);
                            let can_go_back = tab.is_some_and(|t| t.can_navigate_back);
                            let can_go_forward = tab.is_some_and(|t| t.can_navigate_forward);
                            let in_glance = model.glance.as_ref().is_some_and(|g| g.tab_id == tab_id);
                            let enabled =
                                model.settings.touchpad_swipe_navigation && !model.fullscreen.is_dom_fullscreen();
                            (enabled && !in_glance && (can_go_back || can_go_forward)).then_some(
                                zendia_browser_core::gestures::SwipeContext {
                                    tab_id,
                                    view_id,
                                    can_go_back,
                                    can_go_forward,
                                    in_glance,
                                    enabled,
                                },
                            )
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    (blocked, notify_vim, swipe_ctx)
                };
                if blocked {
                    return;
                }
                let dpr = (*Platform::get().current_window().scale_factor.peek()).max(0.1);
                let scroll_phase = input::scroll_gesture_phase(e.source, e.phase);
                let input_id = if let (Some(ctx), Some(gestures)) = (swipe_ctx, &page_gestures) {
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
                dismiss_validation();
                if notify_vim_statusline && let Some(state) = vim_state {
                    state.notify_page_scroll();
                }
                crate::ui::vim::follow_page_scroll(&core);
            }
        };

        let on_key_down = {
            let keymap = keymap.clone();
            let core = core.clone();
            let tracker = Rc::clone(page_ctx.tracker());
            let dismiss_validation = dismiss_validation.clone();
            move |e: Event<KeyboardEventData>| {
                // Chrome overlays keep their keys away from the page behind them. The extension popup has its
                // own page, and the window handles Escape for it.
                if menu_state.is_some_and(|m| m.has_open_overlay_peek())
                    || address_bar_state.is_some_and(|a| a.has_open_overlay())
                    || find_bar_state.is_some_and(|f| f.is_open())
                    || extension_popup_state.is_some_and(|state| {
                        state
                            .open
                            .peek()
                            .as_ref()
                            .is_some_and(|popup| Some(popup.view_id) != view_id || e.code == Code::Escape)
                    })
                    || background_tabs_state.is_some_and(|bg| {
                        if !bg.is_open() {
                            return false;
                        }
                        let accel = e.modifiers.contains(Modifiers::CONTROL) || e.modifiers.contains(Modifiers::META);
                        let shift = e.modifiers.contains(Modifiers::SHIFT);
                        (accel && shift && e.code == Code::KeyB)
                            || (accel && !shift && matches!(e.code, Code::KeyL | Code::KeyT | Code::KeyW))
                            || surface_tab != *bg.selected_tab.peek()
                    })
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
                // Never let Vim keymaps or chrome shortcuts steal keys while an IME preedit session is active or
                // while the Background Tabs overlay is open (its own shortcuts are gated above and `browser.rs` skips
                // main-window keymaps while the overlay is open).
                let bg_tabs_open = background_tabs_state.is_some_and(|bg| bg.is_open());
                if !model.ime.is_composing && !bg_tabs_open {
                    let game_passthrough =
                        model.is_pointer_lock_passthrough() || model.is_dom_fullscreen_vim_passthrough();
                    if crate::ui::vim::surface_keeps_keys(&model)
                        || (!game_passthrough && model.mode_transition_pending)
                    {
                        keymap.consume_key_up(e.code);
                        return;
                    }
                    if !game_passthrough && crate::ui::extensions::popup_hints_will_consume(&e, &model) {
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

        // Read only `background` via `use_memo` so link hovers, tooltips, and validation updates in `surfaces`
        // never trigger a full `PageSurface` re-render.
        let background_rgb = use_memo(move || {
            let surfaces = page_ctx.surfaces();
            let surfaces = surfaces.read();
            view_id
                .and_then(|id| surfaces.get(&id).map(|s| s.background))
                .unwrap_or((255, 255, 255))
        })();

        let latest_frame = view_id.and_then(frames::latest_presented_frame);
        let frame_dpr = latest_frame
            .as_ref()
            .map(|f| f.device_pixel_ratio)
            .filter(|&d| d > 0.0)
            .unwrap_or(current_dpr);

        // The page's viewport in logical pixels, which jump labels and page dialogs stay inside.
        let viewport = last_rect
            .borrow()
            .map(|r| (r.width, r.height))
            .filter(|&(w, h)| w > 0.0 && h > 0.0)
            .or_else(|| {
                latest_frame.as_ref().map(|f| {
                    (
                        (f.size.0 as f64 / frame_dpr) as f32,
                        (f.size.1 as f64 / frame_dpr) as f32,
                    )
                })
            })
            .unwrap_or((0.0, 0.0));

        // An empty tab draws nothing: the window's glass shows through it (`page_shows_window_glass`).
        let (see_through, show_private_empty, show_first_tab, home_tab) = match self.target {
            SurfaceTarget::Tab(tab_id) => {
                use crate::ui::core_view::SliceMask;
                let model = core.read_slices(SliceMask::TABS | SliceMask::SETTINGS | SliceMask::PROFILES);
                let is_empty = model
                    .tab(tab_id)
                    .is_some_and(|tab| crate::ui::chrome::page_shows_window_glass(&tab.url));
                let is_private = model.private_tabs.contains(&tab_id) || model.is_private_window();
                let is_first = crate::ui::profiles::shows_first_tab(&model, Some(tab_id))
                    && model
                        .tab(tab_id)
                        .is_some_and(|tab| crate::ui::chrome::is_empty_page(&tab.url));
                let home_tab = (!is_first && crate::ui::profiles::shows_home_tab(&model, Some(tab_id))).then_some(
                    crate::ui::profiles::HomeTabSurface {
                        in_front: model.active_tab == Some(tab_id),
                    },
                );
                (is_empty, is_empty && is_private, is_first, home_tab)
            }
            SurfaceTarget::View(_) => (false, false, false, None),
        };
        let background = if see_through {
            Color::TRANSPARENT
        } else {
            Color::from_rgb(background_rgb.0, background_rgb.1, background_rgb.2)
        };

        // Stable RenderCallback that draws the latest Compositor backing store 1:1 in physical
        // device pixels (nearest-neighbor, integer-pixel-snapped, matching original Ladybird's
        // `WebContentView` / `VulkanRenderer`), bypassing `ImageElement` trilinear blur and
        // avoiding any Freya component re-render or layout pass when new web frames arrive.
        let draw_state = use_hook(|| Rc::new(Cell::new((view_id, background, see_through))));
        draw_state.set((view_id, background, see_through));
        let gpu_stage = use_hook(|| Rc::new(RefCell::new(frames::CpuFrameGpuStage::default())));
        let page_render_callback = use_hook(|| {
            let draw_state = Rc::clone(&draw_state);
            let gpu_stage = Rc::clone(&gpu_stage);
            RenderCallback::new(move |ctx| {
                let freya::prelude::RenderTarget::Background { canvas, .. } = &ctx.target else {
                    return;
                };
                let (view_id, bg, see_through) = draw_state.get();
                if bg != Color::TRANSPARENT {
                    let mut bg_paint = skia_safe::Paint::default();
                    bg_paint.set_color(skia_safe::Color::from_argb(bg.a(), bg.r(), bg.g(), bg.b()));
                    bg_paint.set_blend_mode(skia_safe::BlendMode::SrcOver);
                    canvas.draw_paint(&bg_paint);
                }
                if see_through {
                    return;
                }
                let Some(view_id) = view_id else {
                    return;
                };
                let Some(frame) = frames::latest_presented_frame(view_id) else {
                    return;
                };
                let (frame_w, frame_h) = frame.size;
                if frame_w <= 0 || frame_h <= 0 {
                    return;
                }
                let sk_image = frame.image_for_canvas(canvas, &mut gpu_stage.borrow_mut());
                let src = skia_safe::Rect::from_xywh(0.0, 0.0, frame_w as f32, frame_h as f32);
                let frame_dpr = if frame.device_pixel_ratio > 0.0 {
                    frame.device_pixel_ratio as f32
                } else {
                    ctx.scale_factor.max(0.1) as f32
                };

                let ctm = canvas.local_to_device().to_m33();
                let is_unrotated_1to1 = !ctm.has_perspective()
                    && ctm.skew_x().abs() < 1e-4
                    && ctm.skew_y().abs() < 1e-4
                    && (ctm.scale_x() - frame_dpr).abs() < 0.005
                    && (ctm.scale_y() - frame_dpr).abs() < 0.005;

                let mut paint = skia_safe::Paint::default();
                paint.set_anti_alias(false);
                if is_unrotated_1to1 {
                    let dst_x = ctm.translate_x().round();
                    let dst_y = ctm.translate_y().round();
                    let dst = skia_safe::Rect::from_xywh(dst_x, dst_y, frame_w as f32, frame_h as f32);
                    let sampling =
                        skia_safe::SamplingOptions::new(skia_safe::FilterMode::Nearest, skia_safe::MipmapMode::None);
                    canvas.save();
                    canvas.reset_matrix();
                    canvas.draw_image_rect_with_sampling_options(
                        &sk_image,
                        Some((&src, skia_safe::canvas::SrcRectConstraint::Strict)),
                        dst,
                        sampling,
                        &paint,
                    );
                    canvas.restore();
                } else {
                    let dst =
                        skia_safe::Rect::from_xywh(0.0, 0.0, frame_w as f32 / frame_dpr, frame_h as f32 / frame_dpr);
                    let sampling =
                        skia_safe::SamplingOptions::new(skia_safe::FilterMode::Linear, skia_safe::MipmapMode::None);
                    canvas.draw_image_rect_with_sampling_options(
                        &sk_image,
                        Some((&src, skia_safe::canvas::SrcRectConstraint::Strict)),
                        dst,
                        sampling,
                        &paint,
                    );
                }
                frame.record_drawn();
            })
        });

        let panel_resizing = dock_state.is_some_and(|ds| !ds.slide_resizing.read().is_empty());
        let is_node_picking = node_picker_active_in(&core.read_slices(crate::ui::core_view::SliceMask::DEVTOOLS));
        let cursor_override = if panel_resizing {
            Some(CursorIcon::ColResize)
        } else if is_node_picking {
            Some(CursorIcon::Crosshair)
        } else {
            None
        };

        let mut surface_rect = rect()
            .width(self.width.clone())
            .height(self.height.clone())
            .overflow(Overflow::Clip)
            .background(page_render_callback)
            .a11y_id(a11y_id)
            .a11y_focusable(true)
            .a11y_role(AccessibilityRole::Document);
        if let Some(cursor_override) = cursor_override {
            surface_rect = surface_rect.cursor(cursor_override);
        }
        let surface_rect = surface_rect
            .on_sized(on_sized)
            .on_mouse_down(on_mouse_down)
            .on_mouse_up(on_mouse_up)
            .on_mouse_move(on_mouse_move)
            .on_pointer_leave(on_pointer_leave)
            .on_wheel(on_wheel)
            .on_file_drop(on_file_drop)
            .on_key_down(on_key_down)
            .on_key_up(on_key_up)
            .maybe_child(show_private_empty.then_some(crate::ui::chrome::PrivateWindowEmptySurface))
            .maybe_child(show_first_tab.then_some(crate::ui::profiles::FirstTabSurface))
            .maybe_child(home_tab)
            // Labels are kept under the tab's id (a panel's page: its view's id, as its dialogs are), never the view's:
            // a tab's view id is a different number once tabs come back from a session, and its labels would not show.
            .child(crate::ui::vim::page_hints::PageHintsOverlay::new(dialog_tab, viewport))
            .child(PageTips::new(view_id, pointer.clone(), viewport, frame_dpr))
            .child(PageHoveredLinkPill { view_id })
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
