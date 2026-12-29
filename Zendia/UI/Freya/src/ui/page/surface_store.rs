/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Per-view rendering data, Hub visibility/viewport/focus lifecycle tracking, and per-view mouse state.
//!
//! Each mounted [`PageSurface`](crate::ui::page::PageSurface) registers its `view_id` here so that:
//! - Mounted views become `Visible` and receive their own measured `ViewSetViewport`.
//! - Views not mounted on screen transition to `Hidden` so the Compositor stops presenting frames for them.
//! - Focus transitions update `ViewSetHasSystemFocus` and `ActiveViewChanged` for the focused surface only. Its page has
//!   the focus while the OS window has it.

use crate::frames::{PageBackingStores, Presentation};
use crate::hub;
use crate::input::MouseState;
use freya::prelude::*;
use hub_protocol::ipc_types::hub_server::messages as server;
use hub_protocol::{
    Gfx_Color, Gfx_FloatPoint, Gfx_IntSize, Gfx_SharedImage, Web_DevicePixelPoint, Web_DevicePixelSize, Web_DragEvent,
    Web_DragEvent_Type, Web_HTML_SelectedFile, Web_HTML_SelectedFileContents, Web_HTML_VisibilityState, Web_KeyEvent,
    Web_KeyEvent_Type, Web_MouseEvent, Web_MouseEvent_Type, Web_PinchEvent, Web_ScrollGesturePhase,
    Web_UIEvents_KeyModifier as KeyModifier, Web_UIEvents_MouseButton as WebMouseButton,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};

type PageInteractionHook = Arc<dyn Fn(u64) + Send + Sync>;

static PAGE_INTERACTION_HOOK: Mutex<Option<PageInteractionHook>> = Mutex::new(None);

/// Process-wide count of how many open OS windows currently display each Hub `view_id`, so closing or switching away
/// from a shared pinned/essential tab in one window never hides it while another window still displays it.
fn global_view_mounts() -> &'static Mutex<HashMap<u64, usize>> {
    static MOUNTS: OnceLock<Mutex<HashMap<u64, usize>>> = OnceLock::new();
    MOUNTS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Process-wide map of `view_id -> OS WindowId`s currently displaying a mounted `PageSurface` for that view,
/// used to trigger direct low-latency redraws on `ViewPresentBackingStore` without re-rendering Freya components.
fn global_view_os_windows() -> &'static Mutex<HashMap<u64, Vec<freya::winit::window::WindowId>>> {
    static WINDOWS: OnceLock<Mutex<HashMap<u64, Vec<freya::winit::window::WindowId>>>> = OnceLock::new();
    WINDOWS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn record_view_os_window(view_id: u64, os_wid: freya::winit::window::WindowId) {
    let mut map = global_view_os_windows()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let list = map.entry(view_id).or_default();
    if !list.contains(&os_wid) {
        list.push(os_wid);
    }
}

fn remove_view_os_window(view_id: u64, os_wid: freya::winit::window::WindowId) {
    let mut map = global_view_os_windows()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if let Some(list) = map.get_mut(&view_id) {
        list.retain(|&w| w != os_wid);
        if list.is_empty() {
            map.remove(&view_id);
        }
    }
}

/// Returns the OS windows currently mounting a [`PageSurface`](crate::ui::page::PageSurface) for `view_id`.
pub fn os_windows_for_view(view_id: u64) -> Vec<freya::winit::window::WindowId> {
    global_view_os_windows()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(&view_id)
        .cloned()
        .unwrap_or_default()
}

type ViewViewport = ((i32, i32), f64);

/// Process-wide map of `view_id -> ((device_width, device_height), dpr)` updated whenever `ViewSetViewport`
/// runs, so Split View panes, Glance overlays, and normal tabs all know their exact viewport geometry.
fn global_view_viewports() -> &'static Mutex<HashMap<u64, ViewViewport>> {
    static VIEWPORTS: OnceLock<Mutex<HashMap<u64, ViewViewport>>> = OnceLock::new();
    VIEWPORTS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Returns the latest `(device_size, device_pixel_ratio)` sent to Hub for `view_id`.
pub fn viewport_for_view(view_id: u64) -> Option<ViewViewport> {
    global_view_viewports()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(&view_id)
        .copied()
}

/// Drops any tracked process-wide mount count and OS window bindings for a destroyed Hub `view_id`.
pub fn clear_global_view_mounts(view_id: u64) {
    global_view_mounts()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .remove(&view_id);
    global_view_os_windows()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .remove(&view_id);
    global_view_viewports()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .remove(&view_id);
}

/// Installs a process-wide callback invoked whenever the user presses a mouse button or key inside a live Hub web view.
/// Used to track transient user interaction per tab for notification permission prompt timing.
pub fn set_page_interaction_hook(hook: impl Fn(u64) + Send + Sync + 'static) {
    *PAGE_INTERACTION_HOOK.lock().unwrap_or_else(|error| error.into_inner()) = Some(Arc::new(hook));
}

fn notify_page_interaction(view_id: u64) {
    let hook = PAGE_INTERACTION_HOOK
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    if let Some(hook) = hook {
        hook(view_id);
    }
}

/// Measured layout rectangle of a [`PageSurface`](crate::ui::page::PageSurface) in logical window coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub device_pixel_ratio: f64,
}

impl SurfaceRect {
    pub fn from_area(area: Area, device_pixel_ratio: f64) -> Self {
        Self {
            x: area.min_x(),
            y: area.min_y(),
            width: area.width(),
            height: area.height(),
            device_pixel_ratio,
        }
    }

    pub fn device_size(&self) -> (i32, i32) {
        (
            (self.width as f64 * self.device_pixel_ratio).round() as i32,
            (self.height as f64 * self.device_pixel_ratio).round() as i32,
        )
    }
}

/// Reactive view-local rendering state for a single Hub view.
///
/// Pixel frames themselves live in [`crate::frames`] so `ViewPresentBackingStore` triggers a direct
/// OS window redraw without mutating reactive Freya state or re-running layout on every frame.
#[derive(Clone, PartialEq)]
pub struct PageSurfaceData {
    pub has_frame: bool,
    pub background: (u8, u8, u8),
    pub cursor: CursorIcon,
    pub hovered_link: Option<String>,
    /// The `title` of what the pointer is over, shown as a tooltip once the pointer rests (`view_enter_tooltip_area`).
    pub tooltip: Option<String>,
    /// A form field's "Please fill out this field." bubble, until the user acts on the page again.
    pub validation: Option<ValidationBubble>,
}

/// A form validation message at its field.
#[derive(Clone, Debug, PartialEq)]
pub struct ValidationBubble {
    /// The field's bottom left in the page, in device pixels.
    pub position: (i32, i32),
    pub message: String,
    /// Grows with every message, so the same text shown again still animates in.
    pub seq: u64,
}

impl Default for PageSurfaceData {
    fn default() -> Self {
        Self {
            has_frame: false,
            background: (255, 255, 255),
            cursor: CursorIcon::Default,
            hovered_link: None,
            tooltip: None,
            validation: None,
        }
    }
}

impl PageSurfaceData {
    pub fn set_background_from_color(&mut self, color: &Gfx_Color) {
        self.background = (color.red(), color.green(), color.blue());
    }
}

/// Sink for Hub IPC calls made by [`PageSurfaceTracker`], abstracted so lifecycle and routing are unit-testable.
pub trait PageHubSink {
    fn set_viewport(&self, view_id: u64, size: (i32, i32), device_pixel_ratio: f64);
    fn set_visible(&self, view_id: u64, visible: bool);
    fn set_focused(&self, view_id: u64, focused: bool);
    fn set_active_view(&self, view_id: Option<u64>);
    fn enqueue_mouse_event(&self, view_id: u64, input_id: u64, event: Web_MouseEvent);
    fn enqueue_key_event(&self, view_id: u64, event: Web_KeyEvent);
    fn enqueue_drag_event(&self, _view_id: u64, _input_id: u64, _event: Web_DragEvent) {}
    fn enqueue_pinch_event(&self, _view_id: u64, _event: Web_PinchEvent) {}
    fn node_picker_hover(&self, _view_id: u64, _position: Web_DevicePixelPoint) {}
    fn node_picker_pick(&self, _view_id: u64, _position: Web_DevicePixelPoint) {}
    fn node_picker_preview(&self, _view_id: u64, _position: Web_DevicePixelPoint) {}
    fn node_picker_cancel(&self, _view_id: u64) {}
    fn node_picker_clear(&self, _view_id: u64) {}
}

/// Production [`PageHubSink`] backed by the live Hub IPC connection.
pub struct LiveHubSink;

impl PageHubSink for LiveHubSink {
    fn set_viewport(&self, view_id: u64, size: (i32, i32), device_pixel_ratio: f64) {
        global_view_viewports()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(view_id, (size, device_pixel_ratio));
        hub::connection().post_or_log(server::ViewSetViewport {
            view_id,
            size: Web_DevicePixelSize {
                width: size.0,
                height: size.1,
            },
            device_pixel_ratio,
        });
        crate::hub_adapter::flush_pending_viewport_fullscreen(view_id);
    }

    fn set_visible(&self, view_id: u64, visible: bool) {
        let should_send = {
            let mut mounts = global_view_mounts().lock().unwrap_or_else(|error| error.into_inner());
            if visible {
                *mounts.entry(view_id).or_insert(0) += 1;
                true
            } else if let Some(count) = mounts.get_mut(&view_id) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    mounts.remove(&view_id);
                    true
                } else {
                    false
                }
            } else {
                true
            }
        };
        if !should_send {
            return;
        }
        let hub = hub::connection();
        hub.post_or_log(server::ViewSetSystemVisibilityState {
            view_id,
            visibility_state: if visible {
                Web_HTML_VisibilityState::Visible
            } else {
                Web_HTML_VisibilityState::Hidden
            },
        });
        hub.post_or_log(server::ViewSetCurrentTabOfWindow {
            view_id,
            current_tab_of_window: visible,
        });
    }

    fn set_focused(&self, view_id: u64, focused: bool) {
        hub::connection().post_or_log(server::ViewSetHasSystemFocus {
            view_id,
            has_system_focus: focused,
        });
    }

    fn set_active_view(&self, view_id: Option<u64>) {
        hub::connection().post_or_log(server::ActiveViewChanged { view_id });
    }

    fn enqueue_mouse_event(&self, view_id: u64, input_id: u64, event: Web_MouseEvent) {
        if event.r#type == Web_MouseEvent_Type::MouseDown {
            notify_page_interaction(view_id);
        }
        hub::connection().post_or_log(server::ViewEnqueueMouseEvent {
            view_id,
            input_id,
            event,
        });
    }

    fn enqueue_key_event(&self, view_id: u64, event: Web_KeyEvent) {
        if event.r#type == Web_KeyEvent_Type::KeyDown {
            notify_page_interaction(view_id);
        }
        hub::connection().post_or_log(server::ViewEnqueueKeyEvent {
            view_id,
            input_id: 0,
            event,
        });
    }

    fn enqueue_drag_event(&self, view_id: u64, input_id: u64, event: Web_DragEvent) {
        if event.r#type == Web_DragEvent_Type::Drop {
            notify_page_interaction(view_id);
        }
        hub::connection().post_or_log(server::ViewEnqueueDragEvent {
            view_id,
            input_id,
            event,
        });
    }

    fn enqueue_pinch_event(&self, view_id: u64, event: Web_PinchEvent) {
        hub::connection().post_or_log(server::ViewEnqueuePinchEvent { view_id, event });
    }

    fn node_picker_hover(&self, view_id: u64, position: Web_DevicePixelPoint) {
        hub::connection().post_or_log(server::ViewNodePickerHover { view_id, position });
    }

    fn node_picker_pick(&self, view_id: u64, position: Web_DevicePixelPoint) {
        hub::connection().post_or_log(server::ViewNodePickerPick { view_id, position });
    }

    fn node_picker_preview(&self, view_id: u64, position: Web_DevicePixelPoint) {
        hub::connection().post_or_log(server::ViewNodePickerPreview { view_id, position });
    }

    fn node_picker_cancel(&self, view_id: u64) {
        hub::connection().post_or_log(server::ViewNodePickerCancel { view_id });
    }

    fn node_picker_clear(&self, view_id: u64) {
        hub::connection().post_or_log(server::ViewClearNodePicker { view_id });
    }
}

struct ActivePageDrag {
    view_id: u64,
    paths: Vec<PathBuf>,
    last_position: Web_DevicePixelPoint,
    last_screen_position: Web_DevicePixelPoint,
}

struct PendingPageDrop {
    view_id: u64,
    paths: Vec<PathBuf>,
}

/// Tracks per-view backing stores, measured rects, mount counts (visibility), focus, mouse states, and page drags.
pub struct PageSurfaceTracker {
    sink: Rc<dyn PageHubSink>,
    backing_stores: HashMap<u64, PageBackingStores>,
    mouse_states: HashMap<u64, MouseState>,
    modifiers: KeyModifier,
    mounted_counts: HashMap<u64, usize>,
    rects: HashMap<u64, SurfaceRect>,
    sent_viewports: HashMap<u64, ((i32, i32), f64)>,
    /// The view that takes the keys in this window, also while another window has the focus.
    focused_view: Option<u64>,
    /// Whether the OS window has the focus.
    window_focused: bool,
    next_drag_input_id: u64,
    active_drag: Option<ActivePageDrag>,
    pending_drops: HashMap<u64, PendingPageDrop>,
    /// The last pointer move sent to a page: (view, position in the page, position in the window), device pixels.
    last_move: Option<(u64, Web_DevicePixelPoint, Web_DevicePixelPoint)>,
    pointer_lock: Option<PointerLockState>,
    held_press: Option<HeldPress>,
}

/// A press of the primary button that the page hasn't been told of. It gets it once the pointer moves far enough for a
/// selection or a drag; a press released before that was a click, which the page never hears of.
struct HeldPress {
    view_id: u64,
    position: Web_DevicePixelPoint,
    screen_position: Web_DevicePixelPoint,
    /// The most the pointer may move, in device pixels, and still click.
    click_travel: f64,
}

/// A page holds the pointer lock: its mouse events keep the position where the lock began (so `clientX`/`clientY` stay
/// put and the locked element stays the target), with a virtual window position that follows the pointer's real
/// motion, from which the engine computes `movementX`/`movementY`.
#[derive(Clone, Debug)]
struct PointerLockState {
    view_id: u64,
    anchor: Web_DevicePixelPoint,
    anchor_screen: (i32, i32),
    virtual_screen: (f64, f64),
    last_real_screen: (i32, i32),
    /// True once OS raw relative motion (`DeviceEvent::MouseMotion`) has been delivered for this lock;
    /// prevents fallback `CursorMoved` deltas from double-counting motion.
    using_raw_motion: bool,
}

impl PageSurfaceTracker {
    /// The view's page took the pointer lock, where the pointer last was over it.
    pub fn lock_pointer(&mut self, view_id: u64) {
        self.held_press = None;
        let (anchor, screen) = match &self.last_move {
            Some((view, position, screen)) if *view == view_id => (position.clone(), (screen.x, screen.y)),
            _ => match self.rects.get(&view_id) {
                Some(rect) => {
                    let dpr = if rect.device_pixel_ratio > 0.0 {
                        rect.device_pixel_ratio
                    } else {
                        1.0
                    };
                    let cx = (rect.width as f64 * 0.5 * dpr).round() as i32;
                    let cy = (rect.height as f64 * 0.5 * dpr).round() as i32;
                    let sx = ((rect.x as f64 + rect.width as f64 * 0.5) * dpr).round() as i32;
                    let sy = ((rect.y as f64 + rect.height as f64 * 0.5) * dpr).round() as i32;
                    (Web_DevicePixelPoint { x: cx, y: cy }, (sx, sy))
                }
                None => (Web_DevicePixelPoint { x: 0, y: 0 }, (0, 0)),
            },
        };
        self.pointer_lock = Some(PointerLockState {
            view_id,
            anchor,
            anchor_screen: screen,
            virtual_screen: (f64::from(screen.0), f64::from(screen.1)),
            last_real_screen: screen,
            using_raw_motion: false,
        });
    }

    pub fn unlock_pointer(&mut self) {
        self.pointer_lock = None;
    }

    /// Whether `view_id` currently holds pointer lock and is receiving OS raw relative mouse motion.
    pub fn is_pointer_lock_using_raw_motion(&self, view_id: u64) -> bool {
        self.pointer_lock
            .as_ref()
            .is_some_and(|lock| lock.view_id == view_id && lock.using_raw_motion)
    }

    /// The pointer's window position (device pixels) to warp it back to, while `view_id` holds the lock.
    pub fn pointer_lock_anchor(&self, view_id: u64) -> Option<(i32, i32)> {
        self.pointer_lock
            .as_ref()
            .filter(|lock| lock.view_id == view_id)
            .map(|lock| lock.anchor_screen)
    }

    /// The real pointer was warped to `screen` (device pixels): motion counts from there.
    pub fn rebase_pointer_lock(&mut self, screen: (i32, i32)) {
        if let Some(lock) = self.pointer_lock.as_mut() {
            lock.last_real_screen = screen;
        }
    }

    /// Delivers raw OS relative mouse motion (`DeviceEvent::MouseMotion`) to the pointer-locked page.
    ///
    /// `delta` is in logical/raw pointer units (matching Wayland `zwp_relative_pointer_v1`, Windows `WM_INPUT`,
    /// and X11 `XI_RawMotion`); scaling by `dpr` produces device-pixel `locked_pointer_movement` so `EventLoop.cpp`
    /// divides back by `device_pixels_per_css_pixel` and reports exact `movementX`/`movementY` to JS.
    pub fn send_locked_raw_motion(&mut self, delta: (f64, f64), dpr: f64) {
        let Some(lock) = self.pointer_lock.as_mut() else {
            return;
        };
        if !delta.0.is_finite() || !delta.1.is_finite() || (delta.0 == 0.0 && delta.1 == 0.0) {
            return;
        }
        lock.using_raw_motion = true;
        let view_id = lock.view_id;
        let eff_dpr = self
            .rects
            .get(&view_id)
            .map(|rect| rect.device_pixel_ratio)
            .filter(|&r| r > 0.0)
            .unwrap_or(dpr)
            .max(0.1);
        let dx_dev = delta.0 * eff_dpr;
        let dy_dev = delta.1 * eff_dpr;
        lock.virtual_screen.0 += dx_dev;
        lock.virtual_screen.1 += dy_dev;
        let position = lock.anchor.clone();
        let screen_position = Web_DevicePixelPoint {
            x: lock.virtual_screen.0.round() as i32,
            y: lock.virtual_screen.1.round() as i32,
        };
        let movement = Gfx_FloatPoint {
            x: dx_dev as f32,
            y: dy_dev as f32,
        };
        let mut event = self.mouse_for(view_id).moved(position, screen_position);
        event.locked_pointer_movement = Some(movement);
        self.sink.enqueue_mouse_event(view_id, 0, event);
    }

    /// Delivers a mouse button press/release directly to the pointer-locked page at its lock anchor.
    pub fn send_locked_mouse_input(&mut self, button: WebMouseButton, is_pressed: bool) {
        let Some(lock) = self.pointer_lock.as_ref() else {
            return;
        };
        let view_id = lock.view_id;
        let position = lock.anchor.clone();
        let screen_position = Web_DevicePixelPoint {
            x: lock.virtual_screen.0.round() as i32,
            y: lock.virtual_screen.1.round() as i32,
        };
        self.held_press = None;
        let mut event = if is_pressed {
            self.mouse_for(view_id).down(position, screen_position, button)
        } else {
            self.mouse_for(view_id).up(position, screen_position, button)
        };
        event.locked_pointer_movement = Some(Gfx_FloatPoint { x: 0.0, y: 0.0 });
        self.sink.enqueue_mouse_event(view_id, 0, event);
    }

    /// Delivers a mouse wheel event directly to the pointer-locked page at its lock anchor.
    pub fn send_locked_wheel(
        &mut self,
        delta: (f64, f64),
        source: WheelSource,
        phase: Web_ScrollGesturePhase,
        dpr: f64,
    ) {
        let Some(lock) = self.pointer_lock.as_ref() else {
            return;
        };
        let view_id = lock.view_id;
        let position = lock.anchor.clone();
        let screen_position = Web_DevicePixelPoint {
            x: lock.virtual_screen.0.round() as i32,
            y: lock.virtual_screen.1.round() as i32,
        };
        let eff_dpr = self
            .rects
            .get(&view_id)
            .map(|rect| rect.device_pixel_ratio)
            .filter(|&r| r > 0.0)
            .unwrap_or(dpr)
            .max(0.1);
        let mut event =
            self.mouse_for(view_id)
                .wheel(position, screen_position, delta.0, delta.1, source, phase, eff_dpr);
        event.locked_pointer_movement = Some(Gfx_FloatPoint { x: 0.0, y: 0.0 });
        self.sink.enqueue_mouse_event(view_id, 0, event);
    }

    /// The position and window position to send while `view_id` holds the lock, after a real move to `screen`.
    fn locked_positions(
        &mut self,
        view_id: u64,
        screen: &Web_DevicePixelPoint,
    ) -> Option<(Web_DevicePixelPoint, Web_DevicePixelPoint, Gfx_FloatPoint)> {
        let lock = self.pointer_lock.as_mut().filter(|lock| lock.view_id == view_id)?;
        let movement = if lock.using_raw_motion {
            (0, 0)
        } else {
            let delta = (screen.x - lock.last_real_screen.0, screen.y - lock.last_real_screen.1);
            lock.virtual_screen.0 += f64::from(delta.0);
            lock.virtual_screen.1 += f64::from(delta.1);
            lock.last_real_screen = (screen.x, screen.y);
            delta
        };
        Some((
            lock.anchor.clone(),
            Web_DevicePixelPoint {
                x: lock.virtual_screen.0.round() as i32,
                y: lock.virtual_screen.1.round() as i32,
            },
            // The engine gives the page this as movementX/movementY (`MouseEvent::locked_pointer_movement`).
            Gfx_FloatPoint {
                x: movement.0 as f32,
                y: movement.1 as f32,
            },
        ))
    }

    /// The position, window position and locked movement of an event while `view_id` may hold the lock.
    fn positions_for_event(
        &mut self,
        view_id: u64,
        position: Web_DevicePixelPoint,
        screen_position: Web_DevicePixelPoint,
    ) -> (Web_DevicePixelPoint, Web_DevicePixelPoint, Option<Gfx_FloatPoint>) {
        match self.locked_positions(view_id, &screen_position) {
            Some((position, screen_position, movement)) => (position, screen_position, Some(movement)),
            None => (position, screen_position, None),
        }
    }

    pub fn new(sink: Rc<dyn PageHubSink>) -> Self {
        Self {
            sink,
            backing_stores: HashMap::new(),
            mouse_states: HashMap::new(),
            modifiers: KeyModifier::Mod_None,
            mounted_counts: HashMap::new(),
            rects: HashMap::new(),
            sent_viewports: HashMap::new(),
            focused_view: None,
            window_focused: true,
            last_move: None,
            pointer_lock: None,
            held_press: None,
            next_drag_input_id: 1,
            active_drag: None,
            pending_drops: HashMap::new(),
        }
    }

    /// Marks `view_id` as mounted on screen, making it `Visible` on its first mount.
    pub fn mount_surface(&mut self, view_id: u64) {
        let count = self.mounted_counts.entry(view_id).or_insert(0);
        let became_visible = *count == 0;
        *count += 1;
        if became_visible {
            self.sink.set_visible(view_id, true);
        }
    }

    /// Unmounts one surface showing `view_id`; when no surface shows it, hides it so frames stop arriving.
    pub fn unmount_surface(&mut self, view_id: u64) {
        let Some(count) = self.mounted_counts.get_mut(&view_id) else {
            return;
        };
        *count = count.saturating_sub(1);
        if *count == 0 {
            if let Some(pressed) = self.mouse_states.get(&view_id).map(MouseState::pressed_buttons) {
                let (local, screen) = if let Some((v, pos, screen)) = &self.last_move
                    && *v == view_id
                {
                    (pos.clone(), screen.clone())
                } else {
                    (Web_DevicePixelPoint { x: 0, y: 0 }, Web_DevicePixelPoint { x: 0, y: 0 })
                };
                for button in pressed {
                    self.send_mouse_up(view_id, local.clone(), screen.clone(), button);
                }
            }
            if self.last_move.as_ref().is_some_and(|(v, _, _)| *v == view_id) {
                self.last_move = None;
            }
            self.mounted_counts.remove(&view_id);
            self.rects.remove(&view_id);
            if self.focused_view == Some(view_id) {
                self.focused_view = None;
                self.sink.set_focused(view_id, false);
            }
            self.sink.set_visible(view_id, false);
        }
    }

    /// Records the measured layout rect of `view_id` and sends `ViewSetViewport` for that view only when changed.
    pub fn set_surface_rect(&mut self, view_id: u64, rect: SurfaceRect) -> bool {
        self.rects.insert(view_id, rect);
        let size = rect.device_size();
        if size.0 <= 0 || size.1 <= 0 {
            return false;
        }
        let next = (size, rect.device_pixel_ratio);
        if self.sent_viewports.get(&view_id) == Some(&next) {
            return false;
        }
        self.sent_viewports.insert(view_id, next);
        self.sink.set_viewport(view_id, size, rect.device_pixel_ratio);
        true
    }

    /// Returns the last measured logical rect of a mounted view (for overlays and hint positioning).
    #[allow(dead_code)]
    pub fn surface_rect(&self, view_id: u64) -> Option<SurfaceRect> {
        self.rects.get(&view_id).copied()
    }

    /// Finds the mounted view whose measured rect contains logical window coordinate `(x, y)`.
    pub fn hit_test_view(&self, x: f32, y: f32) -> Option<(u64, SurfaceRect)> {
        self.rects.iter().find_map(|(&view_id, &rect)| {
            let hit = x >= rect.x && x <= rect.x + rect.width && y >= rect.y && y <= rect.y + rect.height;
            hit.then_some((view_id, rect))
        })
    }

    /// Returns whether `view_id` is currently mounted on screen in at least one surface.
    #[allow(dead_code)]
    pub fn is_mounted(&self, view_id: u64) -> bool {
        self.mounted_counts.get(&view_id).copied().unwrap_or(0) > 0
    }

    /// The OS window got or lost the focus: so does the page that takes its keys.
    pub fn set_window_focused(&mut self, focused: bool) {
        if self.window_focused == focused {
            return;
        }
        self.window_focused = focused;
        if let Some(view_id) = self.focused_view {
            self.sink.set_focused(view_id, focused);
            if focused {
                self.sink.set_active_view(Some(view_id));
            }
        }
    }

    /// Moves system keyboard focus to `view_id` (or clears page focus when `None`).
    pub fn set_focused_view(&mut self, view_id: Option<u64>) {
        if self.focused_view == view_id {
            return;
        }
        if let Some(previous) = self.focused_view.take() {
            self.sink.set_focused(previous, false);
        }
        if let Some(next) = view_id {
            self.focused_view = Some(next);
            self.sink.set_focused(next, self.window_focused);
            self.sink.set_active_view(Some(next));
        }
    }

    /// Clears system focus only if `view_id` is currently the focused view.
    pub fn clear_focused_view_if(&mut self, view_id: u64) {
        if self.focused_view == Some(view_id) {
            self.set_focused_view(None);
        }
    }

    #[allow(dead_code)]
    pub fn focused_view(&self) -> Option<u64> {
        self.focused_view
    }

    /// Removes all resources for a closed Hub view without posting messages to the destroyed view.
    pub fn remove_closed_view(&mut self, view_id: u64) {
        self.backing_stores.remove(&view_id);
        self.mouse_states.remove(&view_id);
        self.mounted_counts.remove(&view_id);
        self.rects.remove(&view_id);
        self.sent_viewports.remove(&view_id);
        if self.focused_view == Some(view_id) {
            self.focused_view = None;
        }
        if self.active_drag.as_ref().is_some_and(|d| d.view_id == view_id) {
            self.active_drag = None;
        }
        self.pending_drops.retain(|_, p| p.view_id != view_id);
    }

    pub fn set_modifiers(&mut self, modifiers: KeyModifier) {
        self.modifiers = modifiers;
        for mouse in self.mouse_states.values_mut() {
            mouse.modifiers = modifiers;
        }
    }

    pub fn has_ctrl_or_meta(&self) -> bool {
        self.modifiers.contains(KeyModifier::Mod_Ctrl) || self.modifiers.contains(KeyModifier::Mod_Super)
    }

    fn mouse_for(&mut self, view_id: u64) -> &mut MouseState {
        let modifiers = self.modifiers;
        let mouse = self.mouse_states.entry(view_id).or_default();
        mouse.modifiers = modifiers;
        mouse
    }

    pub fn send_node_picker_hover(&self, view_id: u64, position: Web_DevicePixelPoint) {
        self.sink.node_picker_hover(view_id, position);
    }

    pub fn send_node_picker_pick(&self, view_id: u64, position: Web_DevicePixelPoint) {
        self.sink.node_picker_pick(view_id, position);
    }

    pub fn send_node_picker_preview(&self, view_id: u64, position: Web_DevicePixelPoint) {
        self.sink.node_picker_preview(view_id, position);
    }

    pub fn send_node_picker_cancel(&self, view_id: u64) {
        self.sink.node_picker_cancel(view_id);
    }

    pub fn send_node_picker_clear(&self, view_id: u64) {
        self.sink.node_picker_clear(view_id);
    }

    /// Keeps a press of the primary button from the page unless it turns into a selection or a drag.
    pub fn hold_press(
        &mut self,
        view_id: u64,
        position: Web_DevicePixelPoint,
        screen_position: Web_DevicePixelPoint,
        click_travel: f64,
    ) {
        self.held_press = Some(HeldPress {
            view_id,
            position,
            screen_position,
            click_travel,
        });
    }

    /// Forgets the press held back from the page: its button is up again and the page didn't hear the release.
    pub fn forget_held_press(&mut self) {
        self.held_press = None;
    }

    /// Gives the page the press held back from it if the pointer, now at `position`, is dragging.
    fn pass_on_dragged_press(&mut self, view_id: u64, position: &Web_DevicePixelPoint) {
        let dragged = self.held_press.take_if(|press| {
            let (dx, dy) = (position.x - press.position.x, position.y - press.position.y);
            press.view_id == view_id && f64::from(dx).hypot(f64::from(dy)) > press.click_travel
        });
        if let Some(press) = dragged {
            self.send_mouse_down(view_id, press.position, press.screen_position, WebMouseButton::Primary);
        }
    }

    pub fn send_mouse_down(
        &mut self,
        view_id: u64,
        position: Web_DevicePixelPoint,
        screen_position: Web_DevicePixelPoint,
        button: WebMouseButton,
    ) {
        let (position, screen_position, locked_pointer_movement) =
            self.positions_for_event(view_id, position, screen_position);
        let mut event = self.mouse_for(view_id).down(position, screen_position, button);
        event.locked_pointer_movement = locked_pointer_movement;
        self.sink.enqueue_mouse_event(view_id, 0, event);
    }

    pub fn send_mouse_up(
        &mut self,
        view_id: u64,
        position: Web_DevicePixelPoint,
        screen_position: Web_DevicePixelPoint,
        button: WebMouseButton,
    ) {
        if button == WebMouseButton::Primary {
            // Let go far from the press, with no move heard in between, it was a drag too.
            self.pass_on_dragged_press(view_id, &position);
            if self.held_press.take().is_some() {
                return;
            }
        }
        let (position, screen_position, locked_pointer_movement) =
            self.positions_for_event(view_id, position, screen_position);
        let mut event = self.mouse_for(view_id).up(position, screen_position, button);
        event.locked_pointer_movement = locked_pointer_movement;
        self.sink.enqueue_mouse_event(view_id, 0, event);
    }

    /// Clears a trailing right-button press when a context menu opens over `view_id` and swallows the release.
    pub fn clear_button_for_context_menu(&mut self, view_id: u64) {
        if let Some(mouse) = self.mouse_states.get_mut(&view_id) {
            mouse.clear_button(WebMouseButton::Secondary);
        }
    }

    /// Sends a synthetic `MouseUp` to any surface that still thinks `button` is held down when a global release lands
    /// outside the surface or after an overlay consumed `on_mouse_up`.
    pub fn release_orphaned_button(&mut self, button: WebMouseButton, global_pos: CursorPoint, dpr: f64) {
        if button == WebMouseButton::None {
            return;
        }
        if button == WebMouseButton::Primary {
            self.held_press = None;
        }
        let stuck_views: Vec<u64> = self
            .mouse_states
            .iter()
            .filter_map(|(&view_id, mouse)| mouse.has_button(button).then_some(view_id))
            .collect();
        for view_id in stuck_views {
            let (local, screen) = if let Some(rect) = self.rects.get(&view_id) {
                let eff_dpr = if rect.device_pixel_ratio > 0.0 {
                    rect.device_pixel_ratio
                } else {
                    dpr
                };
                (
                    Web_DevicePixelPoint {
                        x: ((global_pos.x - rect.x as f64) * eff_dpr).round() as i32,
                        y: ((global_pos.y - rect.y as f64) * eff_dpr).round() as i32,
                    },
                    Web_DevicePixelPoint {
                        x: (global_pos.x * eff_dpr).round() as i32,
                        y: (global_pos.y * eff_dpr).round() as i32,
                    },
                )
            } else if let Some((v, pos, screen)) = &self.last_move
                && *v == view_id
            {
                (pos.clone(), screen.clone())
            } else {
                (
                    Web_DevicePixelPoint {
                        x: (global_pos.x * dpr).round() as i32,
                        y: (global_pos.y * dpr).round() as i32,
                    },
                    Web_DevicePixelPoint {
                        x: (global_pos.x * dpr).round() as i32,
                        y: (global_pos.y * dpr).round() as i32,
                    },
                )
            };
            self.send_mouse_up(view_id, local, screen, button);
        }
    }

    /// Releases any mouse buttons still marked pressed across all surfaces when the OS window loses focus
    /// mid-drag (e.g. Alt+Tab or Super+workspace swallowing the OS button release).
    pub fn release_all_pressed_buttons(&mut self) {
        self.held_press = None;
        let stuck: Vec<(u64, Vec<WebMouseButton>)> = self
            .mouse_states
            .iter()
            .filter_map(|(&view_id, mouse)| {
                let buttons = mouse.pressed_buttons();
                (!buttons.is_empty()).then_some((view_id, buttons))
            })
            .collect();
        for (view_id, buttons) in stuck {
            let (local, screen) = if let Some((v, pos, screen)) = &self.last_move
                && *v == view_id
            {
                (pos.clone(), screen.clone())
            } else {
                (Web_DevicePixelPoint { x: 0, y: 0 }, Web_DevicePixelPoint { x: 0, y: 0 })
            };
            for button in buttons {
                self.send_mouse_up(view_id, local.clone(), screen.clone(), button);
            }
        }
    }

    pub fn send_mouse_move(
        &mut self,
        view_id: u64,
        position: Web_DevicePixelPoint,
        screen_position: Web_DevicePixelPoint,
    ) {
        if self.is_pointer_lock_using_raw_motion(view_id) {
            return;
        }
        self.pass_on_dragged_press(view_id, &position);
        self.last_move = Some((view_id, position.clone(), screen_position.clone()));
        let (position, screen_position, locked_pointer_movement) =
            self.positions_for_event(view_id, position, screen_position);
        let mut event = self.mouse_for(view_id).moved(position, screen_position);
        event.locked_pointer_movement = locked_pointer_movement;
        self.sink.enqueue_mouse_event(view_id, 0, event);
    }

    pub fn send_mouse_leave(&mut self, view_id: u64) {
        let event = self.mouse_for(view_id).left();
        self.sink.enqueue_mouse_event(view_id, 0, event);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn send_wheel(
        &mut self,
        view_id: u64,
        position: Web_DevicePixelPoint,
        screen_position: Web_DevicePixelPoint,
        delta: (f64, f64),
        source: WheelSource,
        phase: Web_ScrollGesturePhase,
        input_id: u64,
        device_pixel_ratio: f64,
    ) {
        let event = self.mouse_for(view_id).wheel(
            position,
            screen_position,
            delta.0,
            delta.1,
            source,
            phase,
            device_pixel_ratio,
        );
        self.sink.enqueue_mouse_event(view_id, input_id, event);
    }

    fn alloc_drag_input_id(&mut self) -> u64 {
        let id = self.next_drag_input_id;
        self.next_drag_input_id = self.next_drag_input_id.wrapping_add(1).max(1);
        id
    }

    fn build_hover_placeholder_files(paths: &[PathBuf], pending_mime_hint: Option<&str>) -> Vec<Web_HTML_SelectedFile> {
        use libipc_rust::wire::{ByteString, Utf16String};
        if !paths.is_empty() {
            return paths
                .iter()
                .filter(|path| path.is_file())
                .filter_map(|path| {
                    let name = path.file_name()?.to_string_lossy().into_owned();
                    Some(Web_HTML_SelectedFile {
                        name: Utf16String::from(name.as_str()),
                        contents: Web_HTML_SelectedFileContents::Bytes(ByteString(Vec::new())),
                        last_modified: None,
                    })
                })
                .collect();
        }
        let placeholder_name = match pending_mime_hint {
            Some("image/jpeg") => "image.jpg",
            Some("image/webp") => "image.webp",
            Some("image/gif") => "image.gif",
            Some(m) if m.starts_with("image/") => "image.png",
            _ => "",
        };
        vec![Web_HTML_SelectedFile {
            name: Utf16String::from(placeholder_name),
            contents: Web_HTML_SelectedFileContents::Bytes(ByteString(Vec::new())),
            last_modified: None,
        }]
    }

    fn build_selected_files(paths: &[PathBuf]) -> Vec<Web_HTML_SelectedFile> {
        use libipc_rust::wire::Utf16String;
        paths
            .iter()
            .filter(|path| path.is_file())
            .filter_map(|path| {
                let file = std::fs::File::open(path).ok()?;
                let name = path.file_name()?.to_string_lossy().into_owned();
                let last_modified = hub_protocol::file_last_modified_millis(&file);
                Some(Web_HTML_SelectedFile {
                    name: Utf16String::from(name.as_str()),
                    contents: Web_HTML_SelectedFileContents::File(hub_protocol::wire_file_from_std(file)),
                    last_modified,
                })
            })
            .collect()
    }

    fn make_drag_event(
        &self,
        r#type: Web_DragEvent_Type,
        position: Web_DevicePixelPoint,
        screen_position: Web_DevicePixelPoint,
        files: Vec<Web_HTML_SelectedFile>,
    ) -> Web_DragEvent {
        Web_DragEvent {
            r#type,
            position,
            screen_position,
            button: WebMouseButton(0),
            buttons: WebMouseButton(0),
            modifiers: self.modifiers,
            files,
            id: 0,
        }
    }

    /// Sends live file-drag enter/move feedback (`DragStart` + `DragMove`) to `view_id` so the page receives
    /// `dragenter` and `dragover` events while hovering. Uses lightweight metadata-only placeholders on `DragStart`
    /// (avoiding reading large files from disk during hover); real file descriptors are attached at `Drop` time.
    /// Switches views cleanly by sending `DragEnd` to any previously hovered view.
    pub fn send_drag_hover(
        &mut self,
        view_id: u64,
        position: Web_DevicePixelPoint,
        screen_position: Web_DevicePixelPoint,
        paths: &[PathBuf],
    ) -> bool {
        if self.active_drag.as_ref().is_some_and(|d| d.view_id != view_id) {
            self.send_drag_leave();
        }

        if let Some(active) = self.active_drag.as_mut() {
            active.last_position = position.clone();
            active.last_screen_position = screen_position.clone();
            if !paths.is_empty() {
                active.paths = paths.to_vec();
            }
            let input_id = self.alloc_drag_input_id();
            let ev = self.make_drag_event(Web_DragEvent_Type::DragMove, position, screen_position, Vec::new());
            self.sink.enqueue_drag_event(view_id, input_id, ev);
            return true;
        }

        let files = Self::build_hover_placeholder_files(paths, None);
        if files.is_empty() {
            return false;
        }
        let start_id = self.alloc_drag_input_id();
        let start_ev = self.make_drag_event(
            Web_DragEvent_Type::DragStart,
            position.clone(),
            screen_position.clone(),
            files,
        );
        self.sink.enqueue_drag_event(view_id, start_id, start_ev);

        let move_id = self.alloc_drag_input_id();
        let move_ev = self.make_drag_event(
            Web_DragEvent_Type::DragMove,
            position.clone(),
            screen_position.clone(),
            Vec::new(),
        );
        self.sink.enqueue_drag_event(view_id, move_id, move_ev);

        self.active_drag = Some(ActivePageDrag {
            view_id,
            paths: paths.to_vec(),
            last_position: position,
            last_screen_position: screen_position,
        });
        true
    }

    /// Sends live hover feedback (`DragStart` + `DragMove`) when the OS drag offer is known to carry files or a raw
    /// image, even before drop bytes/paths are transferred (Wayland `wl_data_device` hover).
    pub fn send_drag_hover_pending(
        &mut self,
        view_id: u64,
        position: Web_DevicePixelPoint,
        screen_position: Web_DevicePixelPoint,
        mime_hint: Option<&str>,
    ) -> bool {
        if self.active_drag.as_ref().is_some_and(|d| d.view_id != view_id) {
            self.send_drag_leave();
        }

        if let Some(active) = self.active_drag.as_mut() {
            active.last_position = position.clone();
            active.last_screen_position = screen_position.clone();
            let input_id = self.alloc_drag_input_id();
            let ev = self.make_drag_event(Web_DragEvent_Type::DragMove, position, screen_position, Vec::new());
            self.sink.enqueue_drag_event(view_id, input_id, ev);
            return true;
        }

        let files = Self::build_hover_placeholder_files(&[], mime_hint);
        let start_id = self.alloc_drag_input_id();
        let start_ev = self.make_drag_event(
            Web_DragEvent_Type::DragStart,
            position.clone(),
            screen_position.clone(),
            files,
        );
        self.sink.enqueue_drag_event(view_id, start_id, start_ev);

        let move_id = self.alloc_drag_input_id();
        let move_ev = self.make_drag_event(
            Web_DragEvent_Type::DragMove,
            position.clone(),
            screen_position.clone(),
            Vec::new(),
        );
        self.sink.enqueue_drag_event(view_id, move_id, move_ev);

        self.active_drag = Some(ActivePageDrag {
            view_id,
            paths: Vec::new(),
            last_position: position,
            last_screen_position: screen_position,
        });
        true
    }

    /// Ends any active hover session on a web view by sending `DragEnd` (`dragleave` in DOM).
    pub fn send_drag_leave(&mut self) {
        let Some(active) = self.active_drag.take() else {
            return;
        };
        let input_id = self.alloc_drag_input_id();
        let ev = self.make_drag_event(
            Web_DragEvent_Type::DragEnd,
            active.last_position,
            active.last_screen_position,
            Vec::new(),
        );
        self.sink.enqueue_drag_event(active.view_id, input_id, ev);
    }

    /// Completes a file drop onto `view_id`. Reuses an active hover session if already started on `view_id` (attaching
    /// the real files to `Drop` so WebContent replaces the hover placeholders before firing `drop`), otherwise sends
    /// `DragStart` + `DragMove` before `Drop`.
    pub fn send_drag_drop(
        &mut self,
        view_id: u64,
        position: Web_DevicePixelPoint,
        screen_position: Web_DevicePixelPoint,
        paths: &[PathBuf],
    ) -> bool {
        if self.active_drag.as_ref().is_some_and(|d| d.view_id != view_id) {
            self.send_drag_leave();
        }

        let active = self.active_drag.take();
        let effective_paths: Vec<PathBuf> = match &active {
            Some(a) if paths.is_empty() => a.paths.clone(),
            _ => paths.to_vec(),
        };
        let files = Self::build_selected_files(&effective_paths);
        if files.is_empty() {
            if let Some(a) = active {
                let input_id = self.alloc_drag_input_id();
                let ev = self.make_drag_event(
                    Web_DragEvent_Type::DragEnd,
                    a.last_position,
                    a.last_screen_position,
                    Vec::new(),
                );
                self.sink.enqueue_drag_event(a.view_id, input_id, ev);
            }
            return false;
        }

        let drop_files = if let Some(a) = active {
            if a.last_position != position {
                let move_id = self.alloc_drag_input_id();
                let move_ev = self.make_drag_event(
                    Web_DragEvent_Type::DragMove,
                    position.clone(),
                    screen_position.clone(),
                    Vec::new(),
                );
                self.sink.enqueue_drag_event(view_id, move_id, move_ev);
            }
            files
        } else {
            let start_id = self.alloc_drag_input_id();
            let start_ev = self.make_drag_event(
                Web_DragEvent_Type::DragStart,
                position.clone(),
                screen_position.clone(),
                files,
            );
            self.sink.enqueue_drag_event(view_id, start_id, start_ev);

            let move_id = self.alloc_drag_input_id();
            let move_ev = self.make_drag_event(
                Web_DragEvent_Type::DragMove,
                position.clone(),
                screen_position.clone(),
                Vec::new(),
            );
            self.sink.enqueue_drag_event(view_id, move_id, move_ev);
            Vec::new()
        };

        let drop_id = self.alloc_drag_input_id();
        if self.pending_drops.len() >= 16 {
            self.pending_drops.clear();
        }
        self.pending_drops.insert(
            drop_id,
            PendingPageDrop {
                view_id,
                paths: effective_paths,
            },
        );
        let drop_ev = self.make_drag_event(Web_DragEvent_Type::Drop, position, screen_position, drop_files);
        self.sink.enqueue_drag_event(view_id, drop_id, drop_ev);
        true
    }

    /// Completes a raw in-memory image drop (e.g. from a screenshot tool or image editor) onto `view_id`.
    pub fn send_drag_drop_raw_image(
        &mut self,
        view_id: u64,
        position: Web_DevicePixelPoint,
        screen_position: Web_DevicePixelPoint,
        file_name: &str,
        bytes: Vec<u8>,
    ) -> bool {
        use libipc_rust::wire::Utf16String;
        if bytes.is_empty() {
            return false;
        }
        if self.active_drag.as_ref().is_some_and(|d| d.view_id != view_id) {
            self.send_drag_leave();
        }
        let now_millis = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .and_then(|d| i64::try_from(d.as_millis()).ok());
        let files = vec![Web_HTML_SelectedFile {
            name: Utf16String::from(file_name),
            contents: Web_HTML_SelectedFileContents::Bytes(libipc_rust::wire::ByteString(bytes)),
            last_modified: now_millis,
        }];
        let active = self.active_drag.take();
        let drop_files = if let Some(a) = active {
            if a.last_position != position {
                let move_id = self.alloc_drag_input_id();
                let move_ev = self.make_drag_event(
                    Web_DragEvent_Type::DragMove,
                    position.clone(),
                    screen_position.clone(),
                    Vec::new(),
                );
                self.sink.enqueue_drag_event(view_id, move_id, move_ev);
            }
            files
        } else {
            let start_id = self.alloc_drag_input_id();
            let start_ev = self.make_drag_event(
                Web_DragEvent_Type::DragStart,
                position.clone(),
                screen_position.clone(),
                files,
            );
            self.sink.enqueue_drag_event(view_id, start_id, start_ev);

            let move_id = self.alloc_drag_input_id();
            let move_ev = self.make_drag_event(
                Web_DragEvent_Type::DragMove,
                position.clone(),
                screen_position.clone(),
                Vec::new(),
            );
            self.sink.enqueue_drag_event(view_id, move_id, move_ev);
            Vec::new()
        };
        let drop_id = self.alloc_drag_input_id();
        let drop_ev = self.make_drag_event(Web_DragEvent_Type::Drop, position, screen_position, drop_files);
        self.sink.enqueue_drag_event(view_id, drop_id, drop_ev);
        true
    }

    /// Handles `view_finish_handling_drag_event` from the Hub (sent when the engine did not consume the drag event).
    /// Returns the dropped local paths when a `Drop` went unhandled so the browser can fall back to opening them.
    pub fn on_drag_event_finished(
        &mut self,
        view_id: u64,
        input_id: u64,
        event_type: Web_DragEvent_Type,
    ) -> Option<Vec<PathBuf>> {
        if event_type != Web_DragEvent_Type::Drop {
            return None;
        }
        if let Some(pending) = self.pending_drops.remove(&input_id)
            && pending.view_id == view_id
        {
            return Some(pending.paths);
        }
        let fallback_key = self
            .pending_drops
            .iter()
            .find(|(_, p)| p.view_id == view_id)
            .map(|(&k, _)| k);
        fallback_key
            .and_then(|k| self.pending_drops.remove(&k))
            .map(|p| p.paths)
    }

    /// Returns the view currently receiving an active file drag hover, if any.
    pub fn active_drag_view(&self) -> Option<u64> {
        self.active_drag.as_ref().map(|d| d.view_id)
    }

    /// Files dropped from another application onto the page without an active hover session.
    #[allow(dead_code)]
    pub fn send_file_drop(
        &mut self,
        view_id: u64,
        position: Web_DevicePixelPoint,
        screen_position: Web_DevicePixelPoint,
        paths: &[PathBuf],
    ) {
        let _ = self.send_drag_drop(view_id, position, screen_position, paths);
    }

    pub fn send_pinch(&self, view_id: u64, event: Web_PinchEvent) {
        self.sink.enqueue_pinch_event(view_id, event);
    }

    pub fn send_key(&self, view_id: u64, event: Web_KeyEvent) {
        self.sink.enqueue_key_event(view_id, event);
    }

    pub fn install_backing_stores(
        &mut self,
        view_id: u64,
        page_id: u64,
        bitmap_ids: Vec<i32>,
        backing_stores: Vec<Gfx_SharedImage>,
    ) {
        self.backing_stores
            .entry(view_id)
            .or_default()
            .install(page_id, bitmap_ids, backing_stores);
    }

    pub fn add_backing_stores(&mut self, view_id: u64, bitmap_ids: Vec<i32>, backing_stores: Vec<Gfx_SharedImage>) {
        self.backing_stores
            .entry(view_id)
            .or_default()
            .add(bitmap_ids, backing_stores);
    }

    pub fn retire_backing_stores(&mut self, view_id: u64, bitmap_ids: &[i32]) {
        if let Some(stores) = self.backing_stores.get_mut(&view_id) {
            stores.retire(bitmap_ids);
        }
    }

    pub fn clear_backing_stores(&mut self, view_id: u64) {
        if let Some(stores) = self.backing_stores.get_mut(&view_id) {
            stores.clear();
        }
    }

    pub fn present_backing_store(
        &mut self,
        view_id: u64,
        page_id: u64,
        bitmap_id: i32,
        size: Gfx_IntSize,
    ) -> Presentation {
        match self.backing_stores.get_mut(&view_id) {
            Some(stores) if stores.page_id() == page_id => stores.present(bitmap_id, size),
            _ => Presentation {
                frame: None,
                release: Some(bitmap_id),
            },
        }
    }
}

/// Coordinates `RefCell`-backed surface focus state without holding any borrow across nested mutations or Freya calls.
#[derive(Clone)]
struct SurfaceFocusCoordinator<Id: Copy + PartialEq = AccessibilityId> {
    tracker: Rc<RefCell<PageSurfaceTracker>>,
    surface_a11y: Rc<RefCell<HashMap<u64, Id>>>,
    preferred_view: Rc<RefCell<Option<u64>>>,
    pending_focus_view: Rc<RefCell<Option<u64>>>,
    core: Rc<RefCell<Option<Arc<dyn zendia_browser_core::BrowserCore>>>>,
    window_id: Rc<RefCell<Option<zendia_browser_core::model::WindowId>>>,
    os_window_id: Rc<RefCell<Option<freya::winit::window::WindowId>>>,
    ime_states: Rc<RefCell<HashMap<u64, zendia_browser_core::ime::PageImeState>>>,
    a11y_trees: Rc<RefCell<HashMap<u64, zendia_browser_core::accessibility::PageAccessibilityTree>>>,
    cursors: Rc<RefCell<HashMap<u64, CursorIcon>>>,
}

impl<Id: Copy + PartialEq> SurfaceFocusCoordinator<Id> {
    fn new(sink: Rc<dyn PageHubSink>) -> Self {
        Self {
            tracker: Rc::new(RefCell::new(PageSurfaceTracker::new(sink))),
            surface_a11y: Rc::new(RefCell::new(HashMap::new())),
            preferred_view: Rc::new(RefCell::new(None)),
            pending_focus_view: Rc::new(RefCell::new(None)),
            core: Rc::new(RefCell::new(None)),
            window_id: Rc::new(RefCell::new(None)),
            os_window_id: Rc::new(RefCell::new(None)),
            ime_states: Rc::new(RefCell::new(HashMap::new())),
            a11y_trees: Rc::new(RefCell::new(HashMap::new())),
            cursors: Rc::new(RefCell::new(HashMap::new())),
        }
    }

    fn set_core(&self, core: Arc<dyn zendia_browser_core::BrowserCore>) {
        *self.core.borrow_mut() = Some(core);
    }

    fn set_window_id(&self, window_id: zendia_browser_core::model::WindowId) {
        *self.window_id.borrow_mut() = Some(window_id);
    }

    fn record_focused_surface(&self, view_id: u64) {
        *self.preferred_view.borrow_mut() = Some(view_id);
        self.tracker.borrow_mut().set_focused_view(Some(view_id));
    }

    fn register_view_surface(&self, view_id: u64, a11y_id: Id, has_last_focused: bool) -> bool {
        let replaced = self.surface_a11y.borrow_mut().insert(view_id, a11y_id);
        // The page moves to a new surface that mounts before the old one goes: its focus moves along.
        let takes_over =
            replaced.is_some_and(|old| old != a11y_id) && self.tracker.borrow().focused_view() == Some(view_id);
        let pending_matches = *self.pending_focus_view.borrow() == Some(view_id);
        let none_focused = !has_last_focused && self.tracker.borrow().focused_view().is_none();
        if pending_matches || takes_over || none_focused {
            *self.pending_focus_view.borrow_mut() = None;
            self.record_focused_surface(view_id);
            true
        } else {
            false
        }
    }

    /// The surface goes away while its page has the keys. If the page mounts in a new one (entering or leaving
    /// fullscreen), it gets them back, unless another page asked for them.
    fn hold_focus_for_remount(&self, view_id: u64, a11y_id: Id) {
        let is_current = self.surface_a11y.borrow().get(&view_id) == Some(&a11y_id);
        if is_current && self.tracker.borrow().focused_view() == Some(view_id) {
            self.pending_focus_view.borrow_mut().get_or_insert(view_id);
        }
    }

    fn unregister_view_surface(&self, view_id: u64, a11y_id: Id) {
        let mut map = self.surface_a11y.borrow_mut();
        if map.get(&view_id) == Some(&a11y_id) {
            map.remove(&view_id);
        }
    }

    fn focus_view(&self, view_id: u64) -> Option<Id> {
        *self.preferred_view.borrow_mut() = Some(view_id);
        let existing_a11y = self.surface_a11y.borrow().get(&view_id).copied();
        if let Some(a11y_id) = existing_a11y {
            *self.pending_focus_view.borrow_mut() = None;
            self.record_focused_surface(view_id);
            Some(a11y_id)
        } else {
            *self.pending_focus_view.borrow_mut() = Some(view_id);
            None
        }
    }

    fn active_model_view_id(&self) -> Option<u64> {
        let core = self.core.borrow().clone()?;
        let raw_model = core.model();
        let model = match *self.window_id.borrow() {
            Some(wid) => raw_model.project_for_window(wid),
            None => raw_model,
        };
        let tid = model.effective_keyed_tab()?;
        Some(model.tab(tid).and_then(|t| t.view_id).unwrap_or(tid.0))
    }

    fn request_focus_active_surface(&self) -> Option<(u64, Id)> {
        if let Some(vid) = self.active_model_view_id() {
            return self.focus_view(vid).map(|a11y_id| (vid, a11y_id));
        }
        let preferred = {
            let vid = *self.preferred_view.borrow();
            vid.and_then(|v| self.surface_a11y.borrow().get(&v).copied().map(|id| (v, id)))
        };
        if let Some((vid, a11y_id)) = preferred {
            self.record_focused_surface(vid);
            return Some((vid, a11y_id));
        }
        None
    }

    fn remove_closed_view(&self, view_id: u64) {
        self.surface_a11y.borrow_mut().remove(&view_id);
        self.cursors.borrow_mut().remove(&view_id);
        let clear_pref = *self.preferred_view.borrow() == Some(view_id);
        if clear_pref {
            *self.preferred_view.borrow_mut() = None;
        }
        let clear_pend = *self.pending_focus_view.borrow() == Some(view_id);
        if clear_pend {
            *self.pending_focus_view.borrow_mut() = None;
        }
        self.tracker.borrow_mut().remove_closed_view(view_id);
    }
}

thread_local! {
    static OS_WINDOW_TRACKERS: RefCell<HashMap<freya::winit::window::WindowId, std::rc::Weak<RefCell<PageSurfaceTracker>>>> =
        RefCell::new(HashMap::new());
    static OS_WINDOW_MODIFIERS: RefCell<HashMap<freya::winit::window::WindowId, Modifiers>> =
        RefCell::new(HashMap::new());
}

/// Applies an authoritative OS modifier state update from `freya-winit` (`WindowEvent::ModifiersChanged` or focus
/// transitions) directly to the matching window's [`PageSurfaceTracker`] on the UI thread.
pub fn update_os_window_modifiers(os_window_id: freya::winit::window::WindowId, modifiers: Modifiers) {
    let mapped = crate::input::key_modifiers(modifiers);
    OS_WINDOW_MODIFIERS.with(|map| {
        map.borrow_mut().insert(os_window_id, modifiers);
    });
    OS_WINDOW_TRACKERS.with(|map| {
        let mut map = map.borrow_mut();
        if let Some(weak) = map.get(&os_window_id) {
            if let Some(tracker) = weak.upgrade() {
                tracker.borrow_mut().set_modifiers(mapped);
            } else {
                map.remove(&os_window_id);
            }
        }
    });
}

fn with_os_window_tracker(os_window_id: freya::winit::window::WindowId, f: impl FnOnce(&mut PageSurfaceTracker)) {
    let tracker = OS_WINDOW_TRACKERS.with(|map| {
        let mut map = map.borrow_mut();
        match map.get(&os_window_id) {
            Some(weak) => match weak.upgrade() {
                Some(tracker) => Some(tracker),
                None => {
                    map.remove(&os_window_id);
                    None
                }
            },
            None => None,
        }
    });
    if let Some(tracker) = tracker {
        f(&mut tracker.borrow_mut());
    }
}

/// Forwards raw relative mouse motion (`DeviceEvent::MouseMotion`) from `freya-winit` directly to the pointer-locked
/// view of `os_window_id`.
pub fn dispatch_locked_pointer_motion(
    os_window_id: freya::winit::window::WindowId,
    delta: (f64, f64),
    scale_factor: f64,
) {
    with_os_window_tracker(os_window_id, |tracker| {
        tracker.send_locked_raw_motion(delta, scale_factor);
    });
}

/// Forwards a mouse button press/release from `freya-winit` directly to the pointer-locked view of `os_window_id`.
pub fn dispatch_locked_pointer_mouse_input(
    os_window_id: freya::winit::window::WindowId,
    button: MouseButton,
    is_pressed: bool,
) {
    let mapped = crate::input::mouse_button(button);
    with_os_window_tracker(os_window_id, |tracker| {
        tracker.send_locked_mouse_input(mapped, is_pressed);
    });
}

/// Forwards a mouse wheel event from `freya-winit` directly to the pointer-locked view of `os_window_id`.
pub fn dispatch_locked_pointer_wheel(
    os_window_id: freya::winit::window::WindowId,
    delta: (f64, f64),
    source: WheelSource,
    phase: TouchPhase,
    scale_factor: f64,
) {
    let scroll_phase = crate::input::scroll_gesture_phase(source, phase);
    with_os_window_tracker(os_window_id, |tracker| {
        tracker.send_locked_wheel(delta, source, scroll_phase, scale_factor);
    });
}

/// Removes stored OS modifier/tracker entries when an OS window closes.
pub fn unregister_os_window_modifiers(os_window_id: freya::winit::window::WindowId) {
    OS_WINDOW_MODIFIERS.with(|map| {
        map.borrow_mut().remove(&os_window_id);
    });
    OS_WINDOW_TRACKERS.with(|map| {
        map.borrow_mut().remove(&os_window_id);
    });
}

/// Returns the latest authoritative OS modifier flags reported by `freya-winit` for `os_window_id`, if any.
pub fn current_os_window_modifiers(os_window_id: freya::winit::window::WindowId) -> Option<Modifiers> {
    OS_WINDOW_MODIFIERS.with(|map| map.borrow().get(&os_window_id).copied())
}

/// Returns `true` when `freya-winit` has reported authoritative `ModifiersChanged` updates for `os_window_id`.
pub fn has_os_window_modifiers(os_window_id: freya::winit::window::WindowId) -> bool {
    current_os_window_modifiers(os_window_id).is_some()
}

/// Freya context shared by all [`PageSurface`](crate::ui::page::PageSurface) instances and the Hub message handler.
#[derive(Clone)]
pub struct PageSurfaceContext {
    surfaces: State<HashMap<u64, PageSurfaceData>>,
    last_focused_a11y: State<Option<AccessibilityId>>,
    focus_coord: SurfaceFocusCoordinator,
}

impl PartialEq for PageSurfaceContext {
    fn eq(&self, other: &Self) -> bool {
        self.surfaces == other.surfaces
            && Rc::ptr_eq(&self.focus_coord.tracker, &other.focus_coord.tracker)
            && self.last_focused_a11y == other.last_focused_a11y
    }
}

impl PageSurfaceContext {
    pub fn set_core(&self, core: Arc<dyn zendia_browser_core::BrowserCore>) {
        self.focus_coord.set_core(core);
    }

    pub fn set_window_id(&self, window_id: zendia_browser_core::model::WindowId) {
        self.focus_coord.set_window_id(window_id);
    }

    /// Associates this surface context with the OS [`winit::window::WindowId`] so page IME overrides,
    /// authoritative OS modifier updates, and spliced AccessKit page trees target the right OS window.
    pub fn set_os_window_id(&self, os_window_id: freya::winit::window::WindowId) {
        *self.focus_coord.os_window_id.borrow_mut() = Some(os_window_id);
        OS_WINDOW_TRACKERS.with(|map| {
            map.borrow_mut()
                .insert(os_window_id, Rc::downgrade(&self.focus_coord.tracker));
        });
        if let Some(modifiers) = current_os_window_modifiers(os_window_id) {
            self.focus_coord
                .tracker
                .borrow_mut()
                .set_modifiers(crate::input::key_modifiers(modifiers));
        }
        let mounted: Vec<u64> = self.focus_coord.surface_a11y.borrow().keys().copied().collect();
        for view_id in mounted {
            record_view_os_window(view_id, os_window_id);
            self.sync_view_page_cursor(view_id);
        }
        self.sync_window_page_ime();
    }

    pub fn os_window_id(&self) -> Option<freya::winit::window::WindowId> {
        *self.focus_coord.os_window_id.borrow()
    }

    /// Pushes `view_id`'s current cursor icon directly to `freya-winit` without dirtying Freya VirtualDom state
    /// or scheduling a Skia window repaint.
    pub fn sync_view_page_cursor(&self, view_id: u64) {
        let Some(os_wid) = *self.focus_coord.os_window_id.borrow() else {
            return;
        };
        let Some(host_a11y_id) = self.focus_coord.surface_a11y.borrow().get(&view_id).copied() else {
            return;
        };
        let cursor = self
            .focus_coord
            .cursors
            .borrow()
            .get(&view_id)
            .copied()
            .unwrap_or(CursorIcon::Default);
        Platform::get().set_page_cursor(os_wid, host_a11y_id, Some(cursor));
    }

    /// Records an updated cursor icon from Hub for `view_id` and applies it directly to the OS window if mounted.
    pub fn set_view_cursor(&self, view_id: u64, cursor: CursorIcon) {
        let changed = self.focus_coord.cursors.borrow_mut().insert(view_id, cursor) != Some(cursor);
        if changed {
            self.sync_view_page_cursor(view_id);
        }
    }

    /// Pushes the active focused page's IME allow-state and candidate-window caret rect to `freya-winit`.
    /// When no `PageSurface` owns focus, clears the override (`None`) so Freya native inputs keep working.
    pub fn sync_window_page_ime(&self) {
        let Some(os_wid) = *self.focus_coord.os_window_id.borrow() else {
            return;
        };
        let focused_view = self.focus_coord.tracker.borrow().focused_view();
        let override_state = match focused_view {
            Some(view_id) => {
                let ime = self.focus_coord.ime_states.borrow().get(&view_id).cloned();
                let rect = self.focus_coord.tracker.borrow().surface_rect(view_id);
                match ime {
                    Some(st) if st.is_enabled => {
                        let (origin, size, dpr) = match rect {
                            Some(r) => (
                                (f64::from(r.x), f64::from(r.y)),
                                (f64::from(r.width), f64::from(r.height)),
                                r.device_pixel_ratio,
                            ),
                            None => ((0.0, 0.0), (1280.0, 800.0), 1.0),
                        };
                        let area = zendia_browser_core::ime::compute_candidate_rect(origin, size, st.caret_rect, dpr);
                        Some(freya_winit::page_ime::PageImeOverride {
                            enabled: true,
                            cursor_x: area.x,
                            cursor_y: area.y,
                            cursor_width: area.width,
                            cursor_height: area.height,
                        })
                    }
                    _ => Some(freya_winit::page_ime::PageImeOverride {
                        enabled: false,
                        cursor_x: 0.0,
                        cursor_y: 0.0,
                        cursor_width: 1.0,
                        cursor_height: 1.0,
                    }),
                }
            }
            None => None,
        };
        Platform::get().set_page_ime(os_wid, override_state);
    }

    /// Records an updated [`PageImeState`] from Hub for `view_id` and immediately updates the OS window IME state
    /// when `view_id` currently owns focus.
    pub fn set_view_ime_state(&self, view_id: u64, state: zendia_browser_core::ime::PageImeState) {
        self.focus_coord.ime_states.borrow_mut().insert(view_id, state);
        if self.focus_coord.tracker.borrow().focused_view() == Some(view_id) {
            self.sync_window_page_ime();
        }
    }

    /// Rebuilds and splices the AccessKit subtree for `view_id` into its mounted `PageSurface` host node.
    pub fn sync_view_page_a11y(&self, view_id: u64) {
        let Some(os_wid) = *self.focus_coord.os_window_id.borrow() else {
            return;
        };
        let Some(host_a11y_id) = self.focus_coord.surface_a11y.borrow().get(&view_id).copied() else {
            return;
        };
        let tree_opt = self.focus_coord.a11y_trees.borrow().get(&view_id).cloned();
        let rect = self.focus_coord.tracker.borrow().surface_rect(view_id);
        let zoom = self
            .focus_coord
            .core
            .borrow()
            .as_ref()
            .map(|c| {
                let model = c.model();
                model
                    .tab_by_view_id(view_id)
                    .and_then(|t| model.tab_zoom.get(&t.id).copied())
                    .unwrap_or(model.zoom_level)
            })
            .unwrap_or(1.0);
        let subtree = tree_opt
            .and_then(|tree| crate::page_a11y::build_accesskit_subtree(&tree, view_id, host_a11y_id, rect, zoom));
        Platform::get().set_page_accessibility_tree(os_wid, host_a11y_id, subtree);
    }

    /// Records a new or cleared web-page accessibility tree for `view_id` and splices it if mounted.
    pub fn set_view_a11y_tree(
        &self,
        view_id: u64,
        tree: Option<zendia_browser_core::accessibility::PageAccessibilityTree>,
    ) {
        {
            let mut map = self.focus_coord.a11y_trees.borrow_mut();
            match tree {
                Some(t) => {
                    map.insert(view_id, t);
                }
                None => {
                    map.remove(&view_id);
                }
            }
        }
        self.sync_view_page_a11y(view_id);
    }

    /// Updates AccessKit focus inside `view_id`'s spliced page subtree when DOM focus moves.
    pub fn set_view_a11y_focus(&self, view_id: u64, focused_engine_id: Option<i64>) {
        let Some(os_wid) = *self.focus_coord.os_window_id.borrow() else {
            return;
        };
        let Some(host_a11y_id) = self.focus_coord.surface_a11y.borrow().get(&view_id).copied() else {
            return;
        };
        let ak_id = focused_engine_id.map(|id| freya_winit::page_a11y::encode_page_node_id(view_id, id));
        Platform::get().set_page_accessibility_focus(os_wid, host_a11y_id, ak_id);
    }

    /// Called when screen reader status changes in this window: pushes all cached mounted trees or requests fresh ones.
    pub fn on_a11y_lifecycle_changed(&self, active: bool) {
        if !active {
            return;
        }
        let mounted: Vec<u64> = self.focus_coord.surface_a11y.borrow().keys().copied().collect();
        for view_id in mounted {
            if self.focus_coord.a11y_trees.borrow().contains_key(&view_id) {
                self.sync_view_page_a11y(view_id);
            } else {
                hub::connection().post_or_log(server::ViewRequestAccessibilityTree { view_id });
            }
        }
    }

    /// Refreshes IME candidate rect and AccessKit node bounds after a `PageSurface` layout resize/move.
    pub fn on_surface_rect_updated(&self, view_id: u64) {
        if self.focus_coord.tracker.borrow().focused_view() == Some(view_id) {
            self.sync_window_page_ime();
        }
        if crate::page_a11y::is_screen_reader_active() && self.focus_coord.a11y_trees.borrow().contains_key(&view_id) {
            self.sync_view_page_a11y(view_id);
        }
    }

    pub fn surfaces(&self) -> State<HashMap<u64, PageSurfaceData>> {
        self.surfaces
    }

    pub fn tracker(&self) -> &Rc<RefCell<PageSurfaceTracker>> {
        &self.focus_coord.tracker
    }

    pub fn record_focused_surface(&self, a11y_id: AccessibilityId, view_id: u64) {
        let was_focused = self.focus_coord.tracker.borrow().focused_view() == Some(view_id);
        let mut last = self.last_focused_a11y;
        last.set_if_modified(Some(a11y_id));
        self.focus_coord.record_focused_surface(view_id);
        if !was_focused {
            self.sync_window_page_ime();
        }
    }

    pub fn clear_focused_view_if(&self, view_id: u64) {
        let was_focused = self.focus_coord.tracker.borrow().focused_view() == Some(view_id);
        self.focus_coord.tracker.borrow_mut().clear_focused_view_if(view_id);
        if was_focused {
            self.sync_window_page_ime();
        }
    }

    /// Registers a mounted [`PageSurface`]'s `a11y_id` for `view_id`, granting focus immediately if `view_id` was
    /// queued for focus or if no surface in the window has been focused yet (`INS-04`, `EXT-03`).
    pub fn register_view_surface(&self, view_id: u64, a11y_id: AccessibilityId) {
        if let Some(os_wid) = *self.focus_coord.os_window_id.borrow() {
            record_view_os_window(view_id, os_wid);
        }
        if !self.focus_coord.cursors.borrow().contains_key(&view_id)
            && let Some(initial_cursor) = self.surfaces.peek().get(&view_id).map(|s| s.cursor)
        {
            self.focus_coord.cursors.borrow_mut().insert(view_id, initial_cursor);
        }
        let has_last = self.last_focused_a11y.peek().is_some();
        if self.focus_coord.register_view_surface(view_id, a11y_id, has_last) {
            a11y_id.request_focus();
            let mut last = self.last_focused_a11y;
            last.set_if_modified(Some(a11y_id));
            self.sync_window_page_ime();
        }
        self.sync_view_page_cursor(view_id);
        if self.focus_coord.a11y_trees.borrow().contains_key(&view_id) {
            self.sync_view_page_a11y(view_id);
        } else if crate::page_a11y::is_screen_reader_active() {
            hub::connection().post_or_log(server::ViewRequestAccessibilityTree { view_id });
        }
    }

    /// Forgets a [`PageSurface`] that is being dropped. Its page keeps the focus if it mounts again elsewhere.
    pub fn drop_view_surface(&self, view_id: u64, a11y_id: AccessibilityId) {
        self.focus_coord.hold_focus_for_remount(view_id, a11y_id);
        self.unregister_view_surface(view_id, a11y_id);
    }

    pub fn unregister_view_surface(&self, view_id: u64, a11y_id: AccessibilityId) {
        if let Some(os_wid) = *self.focus_coord.os_window_id.borrow() {
            remove_view_os_window(view_id, os_wid);
            Platform::get().set_page_accessibility_tree(os_wid, a11y_id, None);
            Platform::get().set_page_cursor(os_wid, a11y_id, None);
        }
        let was_focused = self.focus_coord.tracker.borrow().focused_view() == Some(view_id);
        self.focus_coord.unregister_view_surface(view_id, a11y_id);
        if was_focused {
            self.sync_window_page_ime();
        }
    }

    /// Moves keyboard focus to `view_id`'s [`PageSurface`] (or queues it if the surface mounts on the next render).
    pub fn focus_view(&self, view_id: u64) {
        if let Some(a11y_id) = self.focus_coord.focus_view(view_id) {
            a11y_id.request_focus();
            let mut last = self.last_focused_a11y;
            last.set_if_modified(Some(a11y_id));
        }
    }

    /// Moves keyboard focus to the surface displaying `model.effective_keyed_tab()` (`INS-04`, `PG-02`, `EXT-03`).
    pub fn focus_effective_model_surface(&self, model: &zendia_browser_core::model::BrowserModel) {
        let target_view = model
            .effective_keyed_tab()
            .and_then(|tid| model.tab(tid).and_then(|t| t.view_id).or(Some(tid.0)));
        if let Some(view_id) = target_view {
            self.focus_view(view_id);
        }
    }

    /// Requests Freya focus on the active mounted page surface (e.g. after closing a picker, panel, library, or URL bar).
    pub fn request_focus_active_surface(&self) {
        if let Some((_vid, a11y_id)) = self.focus_coord.request_focus_active_surface() {
            a11y_id.request_focus();
            let mut last = self.last_focused_a11y;
            last.set_if_modified(Some(a11y_id));
            return;
        }
        if self.focus_coord.active_model_view_id().is_some() {
            return;
        }
        let fallback = *self.last_focused_a11y.peek();
        if let Some(a11y_id) = fallback {
            a11y_id.request_focus();
        }
    }

    pub fn register_surface_a11y(&self, a11y_id: AccessibilityId) {
        let mut last = self.last_focused_a11y;
        if last.peek().is_none() {
            last.set(Some(a11y_id));
        }
    }

    pub fn remove_closed_view(&self, view_id: u64) {
        self.focus_coord.ime_states.borrow_mut().remove(&view_id);
        self.focus_coord.a11y_trees.borrow_mut().remove(&view_id);
        self.focus_coord.remove_closed_view(view_id);
        self.sync_window_page_ime();
        let mut surfaces = self.surfaces;
        surfaces.write().remove(&view_id);
    }
}

/// Installs [`PageSurfaceContext`] into Freya context backed by [`LiveHubSink`].
pub fn use_provide_page_surfaces() -> PageSurfaceContext {
    let surfaces = use_state(HashMap::<u64, PageSurfaceData>::new);
    let last_focused_a11y = use_state(|| None::<AccessibilityId>);
    let focus_coord = use_hook(|| SurfaceFocusCoordinator::new(Rc::new(LiveHubSink)));
    let window_focused = *Platform::get().current_window().is_app_focused.read();
    focus_coord.tracker.borrow_mut().set_window_focused(window_focused);

    use_provide_context(|| PageSurfaceContext {
        surfaces,
        last_focused_a11y,
        focus_coord,
    })
}

/// Consumes [`PageSurfaceContext`] from Freya context.
pub fn use_page_surfaces() -> PageSurfaceContext {
    use_consume::<PageSurfaceContext>()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct MockHubSink {
        calls: RefCell<Vec<String>>,
    }

    impl MockHubSink {
        fn take_calls(&self) -> Vec<String> {
            std::mem::take(&mut *self.calls.borrow_mut())
        }
    }

    impl PageHubSink for MockHubSink {
        fn set_viewport(&self, view_id: u64, size: (i32, i32), device_pixel_ratio: f64) {
            self.calls
                .borrow_mut()
                .push(format!("viewport:{view_id}:{}x{}@{device_pixel_ratio}", size.0, size.1));
        }

        fn set_visible(&self, view_id: u64, visible: bool) {
            self.calls.borrow_mut().push(format!("visible:{view_id}:{visible}"));
        }

        fn set_focused(&self, view_id: u64, focused: bool) {
            self.calls.borrow_mut().push(format!("focus:{view_id}:{focused}"));
        }

        fn set_active_view(&self, view_id: Option<u64>) {
            self.calls.borrow_mut().push(format!("active:{view_id:?}"));
        }

        fn enqueue_mouse_event(&self, view_id: u64, _input_id: u64, event: Web_MouseEvent) {
            self.calls
                .borrow_mut()
                .push(format!("mouse:{view_id}:{},{}", event.position.x, event.position.y));
        }

        fn enqueue_key_event(&self, view_id: u64, _event: Web_KeyEvent) {
            self.calls.borrow_mut().push(format!("key:{view_id}"));
        }

        fn enqueue_drag_event(&self, view_id: u64, input_id: u64, event: Web_DragEvent) {
            let kind = match event.r#type {
                Web_DragEvent_Type::DragStart => "start",
                Web_DragEvent_Type::DragMove => "move",
                Web_DragEvent_Type::DragEnd => "end",
                Web_DragEvent_Type::Drop => "drop",
            };
            self.calls
                .borrow_mut()
                .push(format!("drag:{view_id}:{input_id}:{kind}:files={}", event.files.len()));
        }
    }

    #[test]
    fn mounts_two_views_independently_and_hides_unmounted_view() {
        let sink = Rc::new(MockHubSink::default());
        let mut tracker = PageSurfaceTracker::new(Rc::clone(&sink) as Rc<dyn PageHubSink>);

        tracker.mount_surface(1);
        tracker.mount_surface(2);
        assert!(tracker.is_mounted(1));
        assert!(tracker.is_mounted(2));
        assert_eq!(sink.take_calls(), vec!["visible:1:true", "visible:2:true"]);

        let left_rect = SurfaceRect {
            x: 0.0,
            y: 82.0,
            width: 640.0,
            height: 778.0,
            device_pixel_ratio: 1.0,
        };
        let right_rect = SurfaceRect {
            x: 642.0,
            y: 82.0,
            width: 638.0,
            height: 778.0,
            device_pixel_ratio: 2.0,
        };

        assert!(tracker.set_surface_rect(1, left_rect));
        assert!(!tracker.set_surface_rect(1, left_rect));
        assert!(tracker.set_surface_rect(2, right_rect));
        assert_eq!(
            sink.take_calls(),
            vec!["viewport:1:640x778@1", "viewport:2:1276x1556@2"]
        );

        // Unmounting view 1 hides only view 1; view 2 stays visible on screen.
        tracker.unmount_surface(1);
        assert!(!tracker.is_mounted(1));
        assert!(tracker.is_mounted(2));
        assert_eq!(sink.take_calls(), vec!["visible:1:false"]);
    }

    #[test]
    fn routes_focus_and_mouse_events_per_view() {
        let sink = Rc::new(MockHubSink::default());
        let mut tracker = PageSurfaceTracker::new(Rc::clone(&sink) as Rc<dyn PageHubSink>);

        tracker.mount_surface(10);
        tracker.mount_surface(20);
        let _ = sink.take_calls();

        tracker.set_focused_view(Some(10));
        tracker.set_focused_view(Some(20));
        assert_eq!(
            sink.take_calls(),
            vec![
                "focus:10:true",
                "active:Some(10)",
                "focus:10:false",
                "focus:20:true",
                "active:Some(20)",
            ]
        );

        tracker.send_mouse_down(
            10,
            Web_DevicePixelPoint { x: 12, y: 34 },
            Web_DevicePixelPoint { x: 12, y: 116 },
            WebMouseButton::Primary,
        );
        tracker.send_mouse_move(
            20,
            Web_DevicePixelPoint { x: 50, y: 60 },
            Web_DevicePixelPoint { x: 690, y: 142 },
        );
        assert_eq!(sink.take_calls(), vec!["mouse:10:12,34", "mouse:20:50,60"]);

        // Closing a focused view clears focus without emitting IPC for the destroyed view.
        tracker.remove_closed_view(20);
        assert_eq!(tracker.focused_view(), None);
        assert!(sink.take_calls().is_empty());
    }

    #[test]
    fn the_page_has_the_focus_only_while_its_window_has_it() {
        let sink = Rc::new(MockHubSink::default());
        let mut tracker = PageSurfaceTracker::new(Rc::clone(&sink) as Rc<dyn PageHubSink>);
        tracker.set_focused_view(Some(10));
        let _ = sink.take_calls();

        // Another window takes the focus and gives it back. This window still knows which page takes its keys.
        tracker.set_window_focused(false);
        tracker.set_window_focused(false);
        assert_eq!(tracker.focused_view(), Some(10));
        assert_eq!(sink.take_calls(), vec!["focus:10:false"]);
        tracker.set_window_focused(true);
        assert_eq!(sink.take_calls(), vec!["focus:10:true", "active:Some(10)"]);

        // A page shown meanwhile (a link opened from another app) waits for the window.
        tracker.set_window_focused(false);
        tracker.set_focused_view(Some(20));
        assert_eq!(
            sink.take_calls(),
            vec!["focus:10:false", "focus:10:false", "focus:20:false", "active:Some(20)"]
        );
        tracker.set_window_focused(true);
        assert_eq!(sink.take_calls(), vec!["focus:20:true", "active:Some(20)"]);
    }

    #[test]
    fn a_page_keeps_the_focus_when_it_moves_to_a_new_surface() {
        let sink = Rc::new(MockHubSink::default());
        let coord = SurfaceFocusCoordinator::<u64>::new(Rc::clone(&sink) as Rc<dyn PageHubSink>);
        let mount = |view_id: u64, a11y: u64| {
            coord.tracker.borrow_mut().mount_surface(view_id);
            coord.register_view_surface(view_id, a11y, true)
        };
        let drop_surface = |view_id: u64, a11y: u64| {
            coord.hold_focus_for_remount(view_id, a11y);
            coord.unregister_view_surface(view_id, a11y);
            coord.tracker.borrow_mut().unmount_surface(view_id);
        };
        mount(1, 101);
        coord.focus_view(1);

        // The old surface goes first, then the new one comes first.
        drop_surface(1, 101);
        assert!(mount(1, 102));
        assert!(mount(1, 103));
        drop_surface(1, 102);
        assert_eq!(coord.tracker.borrow().focused_view(), Some(1));

        // Switching to another page: the old one does not take the focus back.
        coord.focus_view(2);
        drop_surface(1, 103);
        assert!(mount(2, 201));
        assert!(!mount(1, 104));
        assert_eq!(coord.tracker.borrow().focused_view(), Some(2));

        // A page without the focus (the user types in the address bar) does not get it by moving.
        coord.tracker.borrow_mut().clear_focused_view_if(2);
        drop_surface(2, 201);
        assert!(!mount(2, 202));
    }

    #[test]
    fn focus_coordinator_never_double_borrows_on_panel_close_refocus() {
        let sink = Rc::new(MockHubSink::default());
        let coord = SurfaceFocusCoordinator::<u64>::new(Rc::clone(&sink) as Rc<dyn PageHubSink>);
        coord.tracker.borrow_mut().mount_surface(1);
        let _ = sink.take_calls();

        let a11y_1 = 101u64;
        assert!(coord.register_view_surface(1, a11y_1, false));
        assert_eq!(sink.take_calls(), vec!["focus:1:true", "active:Some(1)"]);

        // Without `core` attached (hits the `preferred_view` fallback path that previously panicked on panel close).
        coord.tracker.borrow_mut().clear_focused_view_if(1);
        let _ = sink.take_calls();
        assert_eq!(coord.request_focus_active_surface(), Some((1, a11y_1)));
        assert_eq!(sink.take_calls(), vec!["focus:1:true", "active:Some(1)"]);

        // With `StubBackend` attached as `core` (resolves the active tab's view and focuses it cleanly).
        use zendia_browser_core::BrowserCore;
        let stub = Arc::new(zendia_browser_core::stub::StubBackend::new());
        let active_vid = {
            let model = stub.model();
            let tid = model.effective_keyed_tab().expect("active tab");
            model.tab(tid).and_then(|t| t.view_id).unwrap_or(tid.0)
        };
        coord.tracker.borrow_mut().mount_surface(active_vid);
        let a11y_active = 102u64;
        let _ = coord.register_view_surface(active_vid, a11y_active, true);
        coord.set_core(stub);
        let _ = sink.take_calls();

        assert_eq!(coord.request_focus_active_surface(), Some((active_vid, a11y_active)));
        coord.remove_closed_view(active_vid);
        assert_eq!(*coord.preferred_view.borrow(), None);
    }

    #[test]
    fn drag_hover_leave_drop_and_finish_fallback_lifecycle() {
        let tmp = std::env::temp_dir().join(format!("zendia-surface-dnd-{}.txt", std::process::id()));
        std::fs::write(&tmp, b"drag payload").expect("write temp file");

        let sink = Rc::new(MockHubSink::default());
        let mut tracker = PageSurfaceTracker::new(Rc::clone(&sink) as Rc<dyn PageHubSink>);
        let pt = Web_DevicePixelPoint { x: 100, y: 120 };
        let screen = Web_DevicePixelPoint { x: 300, y: 200 };

        // Hover starts a drag session with DragStart + DragMove, then sends DragMove on update.
        assert!(tracker.send_drag_hover(7, pt.clone(), screen.clone(), std::slice::from_ref(&tmp)));
        assert_eq!(tracker.active_drag_view(), Some(7));
        assert!(tracker.send_drag_hover(7, pt.clone(), screen.clone(), std::slice::from_ref(&tmp)));
        assert_eq!(
            sink.take_calls(),
            vec![
                "drag:7:1:start:files=1",
                "drag:7:2:move:files=0",
                "drag:7:3:move:files=0"
            ]
        );

        // Leaving sends DragEnd and clears active view.
        tracker.send_drag_leave();
        assert_eq!(tracker.active_drag_view(), None);
        assert_eq!(sink.take_calls(), vec!["drag:7:4:end:files=0"]);

        // Dropping after a fresh hover reuses the active session and attaches real files to Drop, recording fallback paths.
        assert!(tracker.send_drag_hover(7, pt.clone(), screen.clone(), std::slice::from_ref(&tmp)));
        let _ = sink.take_calls();
        assert!(tracker.send_drag_drop(7, pt.clone(), screen.clone(), std::slice::from_ref(&tmp)));
        let calls = sink.take_calls();
        assert_eq!(calls, vec!["drag:7:7:drop:files=1"]);
        assert_eq!(
            tracker.on_drag_event_finished(7, 7, Web_DragEvent_Type::Drop),
            Some(vec![tmp.clone()])
        );
        // Second finish notification for the same drop does not trigger a duplicate fallback.
        assert_eq!(tracker.on_drag_event_finished(7, 7, Web_DragEvent_Type::Drop), None);

        // Pending Wayland hover sends DragStart (placeholder) + DragMove, then Drop replaces it with the real file.
        assert!(tracker.send_drag_hover_pending(7, pt.clone(), screen.clone(), None));
        assert_eq!(tracker.active_drag_view(), Some(7));
        assert!(tracker.send_drag_hover_pending(7, pt.clone(), screen.clone(), None));
        assert_eq!(
            sink.take_calls(),
            vec![
                "drag:7:8:start:files=1",
                "drag:7:9:move:files=0",
                "drag:7:10:move:files=0",
            ]
        );
        assert!(tracker.send_drag_drop(7, pt, screen, std::slice::from_ref(&tmp)));
        assert_eq!(sink.take_calls(), vec!["drag:7:11:drop:files=1"]);

        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn context_menu_and_global_release_and_unmount_never_leave_mouse_buttons_stuck() {
        let sink = Rc::new(MockHubSink::default());
        let mut tracker = PageSurfaceTracker::new(Rc::clone(&sink) as Rc<dyn PageHubSink>);

        tracker.mount_surface(10);
        let _ = tracker.set_surface_rect(
            10,
            SurfaceRect {
                x: 100.0,
                y: 50.0,
                width: 800.0,
                height: 600.0,
                device_pixel_ratio: 2.0,
            },
        );
        let _ = sink.take_calls();

        // Right-click opens context menu before releasing: clearing resets Secondary in MouseState.
        tracker.send_mouse_down(
            10,
            Web_DevicePixelPoint { x: 20, y: 20 },
            Web_DevicePixelPoint { x: 220, y: 120 },
            WebMouseButton::Secondary,
        );
        assert!(tracker.mouse_states[&10].has_button(WebMouseButton::Secondary));
        tracker.clear_button_for_context_menu(10);
        assert!(!tracker.mouse_states[&10].has_button(WebMouseButton::Secondary));
        let _ = sink.take_calls();

        // Primary down followed by release swallowed by chrome/overlay: global release emits MouseUp.
        tracker.send_mouse_down(
            10,
            Web_DevicePixelPoint { x: 40, y: 40 },
            Web_DevicePixelPoint { x: 240, y: 140 },
            WebMouseButton::Primary,
        );
        let _ = sink.take_calls();
        tracker.release_orphaned_button(WebMouseButton::Primary, CursorPoint::new(10.0, 20.0), 1.0);
        assert!(!tracker.mouse_states[&10].has_button(WebMouseButton::Primary));
        assert_eq!(sink.take_calls(), vec!["mouse:10:-180,-60"]);

        // Switching tabs while a button is held releases it at the last pointer position before hiding the surface.
        tracker.send_mouse_move(
            10,
            Web_DevicePixelPoint { x: 40, y: 40 },
            Web_DevicePixelPoint { x: 240, y: 140 },
        );
        tracker.send_mouse_down(
            10,
            Web_DevicePixelPoint { x: 40, y: 40 },
            Web_DevicePixelPoint { x: 240, y: 140 },
            WebMouseButton::Primary,
        );
        let _ = sink.take_calls();
        tracker.unmount_surface(10);
        assert!(!tracker.mouse_states[&10].has_button(WebMouseButton::Primary));
        assert_eq!(sink.take_calls(), vec!["mouse:10:40,40", "visible:10:false"]);
    }

    #[test]
    fn a_held_press_reaches_the_page_only_as_a_drag() {
        let at = |x: i32, y: i32| Web_DevicePixelPoint { x, y };
        let sink = Rc::new(MockHubSink::default());
        let mut tracker = PageSurfaceTracker::new(Rc::clone(&sink) as Rc<dyn PageHubSink>);

        // A click with a small wobble: the page only sees the pointer pass.
        tracker.hold_press(10, at(100, 100), at(100, 150), 6.0);
        tracker.send_mouse_move(10, at(104, 102), at(104, 152));
        tracker.send_mouse_up(10, at(104, 102), at(104, 152), WebMouseButton::Primary);
        assert_eq!(sink.take_calls(), vec!["mouse:10:104,102"]);

        // The next press is an ordinary one, and no move brings the held one back.
        tracker.send_mouse_move(10, at(300, 100), at(300, 150));
        assert!(!tracker.mouse_states[&10].has_button(WebMouseButton::Primary));
        tracker.send_mouse_down(10, at(300, 100), at(300, 150), WebMouseButton::Primary);
        tracker.send_mouse_up(10, at(300, 100), at(300, 150), WebMouseButton::Primary);
        assert_eq!(
            sink.take_calls(),
            vec!["mouse:10:300,100", "mouse:10:300,100", "mouse:10:300,100"]
        );

        // A drag starts where the button went down.
        tracker.hold_press(10, at(100, 100), at(100, 150), 6.0);
        tracker.send_mouse_move(10, at(120, 100), at(120, 150));
        assert!(tracker.mouse_states[&10].has_button(WebMouseButton::Primary));
        tracker.send_mouse_up(10, at(140, 100), at(140, 150), WebMouseButton::Primary);
        assert_eq!(
            sink.take_calls(),
            vec!["mouse:10:100,100", "mouse:10:120,100", "mouse:10:140,100"]
        );

        // So does one so quick that only its release was heard.
        tracker.hold_press(10, at(100, 100), at(100, 150), 6.0);
        tracker.send_mouse_up(10, at(140, 100), at(140, 150), WebMouseButton::Primary);
        assert_eq!(sink.take_calls(), vec!["mouse:10:100,100", "mouse:10:140,100"]);

        // The panel that loses the focus redraws, and the pointer can seem to leave the page for a moment.
        tracker.hold_press(10, at(100, 100), at(100, 150), 6.0);
        tracker.send_mouse_leave(10);
        tracker.send_mouse_move(10, at(120, 100), at(120, 150));
        tracker.send_mouse_up(10, at(120, 100), at(120, 150), WebMouseButton::Primary);
        assert_eq!(
            sink.take_calls(),
            vec![
                "mouse:10:0,0",
                "mouse:10:100,100",
                "mouse:10:120,100",
                "mouse:10:120,100"
            ]
        );

        // Released where the page couldn't hear it.
        tracker.hold_press(10, at(100, 100), at(100, 150), 6.0);
        tracker.release_orphaned_button(WebMouseButton::Primary, CursorPoint::new(10.0, 20.0), 1.0);
        tracker.send_mouse_move(10, at(200, 100), at(200, 150));
        assert_eq!(sink.take_calls(), vec!["mouse:10:200,100"]);
    }

    #[test]
    fn os_window_modifiers_sync_clears_stuck_meta_without_key_up() {
        let sink = Rc::new(MockHubSink::default());
        let tracker = Rc::new(RefCell::new(PageSurfaceTracker::new(
            Rc::clone(&sink) as Rc<dyn PageHubSink>
        )));
        let wid = freya::winit::window::WindowId::dummy();
        OS_WINDOW_TRACKERS.with(|map| {
            map.borrow_mut().insert(wid, Rc::downgrade(&tracker));
        });

        update_os_window_modifiers(wid, Modifiers::META);
        assert!(has_os_window_modifiers(wid));
        assert_eq!(current_os_window_modifiers(wid), Some(Modifiers::META));
        assert!(tracker.borrow().has_ctrl_or_meta());

        // Compositor-grabbed Super shortcut releases Meta via ModifiersChanged(empty) without a KeyUp event.
        update_os_window_modifiers(wid, Modifiers::empty());
        assert_eq!(current_os_window_modifiers(wid), Some(Modifiers::empty()));
        assert!(!tracker.borrow().has_ctrl_or_meta());

        // Window blur mid-drag releases held mouse buttons without leaving them stuck.
        tracker.borrow_mut().mount_surface(10);
        tracker.borrow_mut().send_mouse_move(
            10,
            Web_DevicePixelPoint { x: 50, y: 60 },
            Web_DevicePixelPoint { x: 150, y: 160 },
        );
        tracker.borrow_mut().send_mouse_down(
            10,
            Web_DevicePixelPoint { x: 50, y: 60 },
            Web_DevicePixelPoint { x: 150, y: 160 },
            WebMouseButton::Primary,
        );
        let _ = sink.take_calls();
        tracker.borrow_mut().release_all_pressed_buttons();
        assert!(!tracker.borrow().mouse_states[&10].has_button(WebMouseButton::Primary));
        assert_eq!(sink.take_calls(), vec!["mouse:10:50,60"]);

        unregister_os_window_modifiers(wid);
        assert!(!has_os_window_modifiers(wid));
    }

    #[test]
    fn locked_pointer_raw_motion_scales_by_dpr_and_suppresses_cursor_moved_duplicates() {
        #[derive(Default)]
        struct CaptureMouseSink {
            events: RefCell<Vec<Web_MouseEvent>>,
        }
        impl PageHubSink for CaptureMouseSink {
            fn set_viewport(&self, _: u64, _: (i32, i32), _: f64) {}
            fn set_visible(&self, _: u64, _: bool) {}
            fn set_focused(&self, _: u64, _: bool) {}
            fn set_active_view(&self, _: Option<u64>) {}
            fn enqueue_mouse_event(&self, _: u64, _: u64, event: Web_MouseEvent) {
                self.events.borrow_mut().push(event);
            }
            fn enqueue_key_event(&self, _: u64, _: Web_KeyEvent) {}
        }

        let sink = Rc::new(CaptureMouseSink::default());
        let tracker = Rc::new(RefCell::new(PageSurfaceTracker::new(
            Rc::clone(&sink) as Rc<dyn PageHubSink>
        )));
        let wid = freya::winit::window::WindowId::dummy();
        OS_WINDOW_TRACKERS.with(|map| {
            map.borrow_mut().insert(wid, Rc::downgrade(&tracker));
        });

        tracker.borrow_mut().set_surface_rect(
            42,
            SurfaceRect {
                x: 10.0,
                y: 20.0,
                width: 800.0,
                height: 600.0,
                device_pixel_ratio: 2.0,
            },
        );
        tracker.borrow_mut().send_mouse_move(
            42,
            Web_DevicePixelPoint { x: 400, y: 300 },
            Web_DevicePixelPoint { x: 420, y: 340 },
        );
        sink.events.borrow_mut().clear();

        tracker.borrow_mut().lock_pointer(42);
        dispatch_locked_pointer_motion(wid, (12.5, -6.0), 2.0);
        // Once raw motion has arrived, fallback CursorMoved must not emit duplicate motion.
        tracker.borrow_mut().send_mouse_move(
            42,
            Web_DevicePixelPoint { x: 450, y: 310 },
            Web_DevicePixelPoint { x: 470, y: 350 },
        );
        dispatch_locked_pointer_mouse_input(wid, MouseButton::Left, true);
        dispatch_locked_pointer_mouse_input(wid, MouseButton::Left, false);
        dispatch_locked_pointer_wheel(wid, (0.0, 53.0), WheelSource::Line, TouchPhase::Moved, 2.0);

        let events = sink.events.borrow();
        assert_eq!(events.len(), 4);
        // First event: raw motion scaled by DPR=2.0 -> (25.0, -12.0) device px; anchor stays at (400, 300).
        assert_eq!(events[0].r#type, hub_protocol::Web_MouseEvent_Type::MouseMove);
        assert_eq!(events[0].position, Web_DevicePixelPoint { x: 400, y: 300 });
        assert_eq!(events[0].screen_position, Web_DevicePixelPoint { x: 445, y: 328 });
        let mv = events[0].locked_pointer_movement.as_ref().expect("locked movement");
        assert!((mv.x - 25.0).abs() < 1e-3 && (mv.y + 12.0).abs() < 1e-3);
        // Button press/release and wheel stay anchored and carry zero locked movement.
        assert_eq!(events[1].r#type, hub_protocol::Web_MouseEvent_Type::MouseDown);
        assert_eq!(events[1].position, Web_DevicePixelPoint { x: 400, y: 300 });
        assert!(events[1].locked_pointer_movement.is_some());
        assert_eq!(events[2].r#type, hub_protocol::Web_MouseEvent_Type::MouseUp);
        assert_eq!(events[3].r#type, hub_protocol::Web_MouseEvent_Type::MouseWheel);
        assert!(events[3].locked_pointer_movement.is_some());

        unregister_os_window_modifiers(wid);
    }
}
