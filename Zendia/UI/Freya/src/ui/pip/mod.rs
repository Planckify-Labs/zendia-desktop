/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Floating frameless, always-on-top Picture-in-Picture OS window host (`WinitPlatformExt::launch_window`).

pub mod controls;
pub mod document;

pub use controls::{PipPlayerSurface, PipPopover};

use crate::frames::{PageBackingStores, RawFrame};
use crate::hub;
use crate::ui::core_view::use_provide_core_with_observer;
use crate::ui::kit::use_provide_text_focus;
use crate::ui::theme::use_provide_theme;
use freya::elements::image::ImageHandle;
use freya::prelude::*;
use hub_protocol::ipc_types::hub_server::messages as server;
use hub_protocol::{Gfx_IntSize, Gfx_SharedImage, Web_DevicePixelSize};
use std::sync::{Arc, Mutex};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::commands::Command;
use zendia_browser_core::pip::{
    PipSession, initial_position, initial_size, maximum_size, minimum_size, reposition_keeping_nearest_corner,
    size_for_video_size,
};

struct PipHostInner {
    pip_view_id: Option<u64>,
    window_id: Option<freya::winit::window::WindowId>,
    backing_stores: PageBackingStores,
    latest_frame: Arc<Mutex<Option<RawFrame>>>,
    frame_notify: Option<async_channel::Sender<()>>,
    closing_from_hub: bool,
}

impl Default for PipHostInner {
    fn default() -> Self {
        Self {
            pip_view_id: None,
            window_id: None,
            backing_stores: PageBackingStores::default(),
            latest_frame: Arc::new(Mutex::new(None)),
            frame_notify: None,
            closing_from_hub: false,
        }
    }
}

/// Manages the single floating Picture-in-Picture OS window and its Compositor backing stores.
#[derive(Clone, Default)]
pub struct PipWindowHost {
    inner: Arc<Mutex<PipHostInner>>,
}

impl PipWindowHost {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers `view_id` as the active PiP view synchronously when `HubMessage::PipOpen` arrives so early
    /// `ViewInstallBackingStores` and `ViewPresentBackingStore` messages are never dropped before the OS window opens.
    pub fn register_pip_view(&self, view_id: u64) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.pip_view_id != Some(view_id) {
            inner.pip_view_id = Some(view_id);
            inner.backing_stores.clear();
            *inner.latest_frame.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
    }

    /// Returns whether `view_id` is currently hosted by the PiP window.
    pub fn is_pip_view(&self, view_id: u64) -> bool {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).pip_view_id == Some(view_id)
    }

    pub fn install_backing_stores(&self, view_id: u64, page_id: u64, ids: Vec<i32>, images: Vec<Gfx_SharedImage>) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.pip_view_id == Some(view_id) {
            inner.backing_stores.install(page_id, ids, images);
        }
    }

    pub fn add_backing_stores(&self, view_id: u64, ids: Vec<i32>, images: Vec<Gfx_SharedImage>) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.pip_view_id == Some(view_id) {
            inner.backing_stores.add(ids, images);
        }
    }

    pub fn retire_backing_stores(&self, view_id: u64, ids: &[i32]) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.pip_view_id == Some(view_id) {
            inner.backing_stores.retire(ids);
        }
    }

    pub fn clear_backing_stores(&self, view_id: u64) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.pip_view_id == Some(view_id) {
            inner.backing_stores.clear();
        }
    }

    /// Copies the newly presented PiP backing store frame and notifies the PiP window thread; returns any old bitmap
    /// ID that must be released back to the Hub Compositor.
    pub fn present_backing_store(&self, view_id: u64, bitmap_id: i32, size: Gfx_IntSize) -> Option<i32> {
        let (frame, release, latest_slot, notify) = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if inner.pip_view_id != Some(view_id) {
                return Some(bitmap_id);
            }
            let (frame, release) = inner.backing_stores.present_raw(bitmap_id, size);
            (
                frame,
                release,
                Arc::clone(&inner.latest_frame),
                inner.frame_notify.clone(),
            )
        };
        if let Some(raw) = frame {
            *latest_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(raw);
            if let Some(tx) = notify {
                let _ = tx.try_send(());
            }
        }
        release
    }

    /// Opens the frameless always-on-top PiP window for `pip_view_id`, replacing any previous PiP window.
    pub fn open_window(&self, core: Arc<dyn BrowserCore>, pip_view_id: u64, video_size: (i32, i32), is_document: bool) {
        // Close any stale OS window before opening the new one. Preserve backing stores and any initial frame that
        // already arrived after `register_pip_view(pip_view_id)` ran on `HubMessage::PipOpen`.
        let prev_win = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let prev = inner.window_id.take();
            if prev.is_some() {
                inner.closing_from_hub = true;
            }
            if inner.pip_view_id != Some(pip_view_id) {
                inner.pip_view_id = Some(pip_view_id);
                inner.backing_stores.clear();
                *inner.latest_frame.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
            prev
        };
        if let Some(win_id) = prev_win {
            Platform::get().close_window(win_id);
        }

        let (tx, rx) = async_channel::bounded::<()>(1);
        let latest_frame = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.closing_from_hub = false;
            inner.frame_notify = Some(tx);
            Arc::clone(&inner.latest_frame)
        };

        let default_screen = (1920, 1080);
        // A document's window takes the size its page asked for, and any shape; a video's keeps the video's.
        let sizes = move |screen: (i32, i32)| {
            if is_document {
                (
                    zendia_browser_core::pip::document_window_size(video_size, screen),
                    (240, 52),
                    ((screen.0 * 3 / 4).max(240), (screen.1 * 3 / 4).max(52)),
                )
            } else {
                (
                    initial_size(video_size, screen),
                    minimum_size(video_size),
                    maximum_size(video_size, screen),
                )
            }
        };
        let (init, min, max) = sizes(default_screen);

        let inner_after_launch = Arc::clone(&self.inner);
        let inner_on_close = Arc::clone(&self.inner);
        let core_on_close = Arc::clone(&core);

        spawn_global(async move {
            let app = PipWindowApp {
                core,
                pip_view_id,
                latest_frame,
                frame_rx: rx,
            };
            let config = WindowConfig::new_app(app)
                .with_title("Picture-in-Picture")
                .with_decorations(false)
                .with_transparency(true)
                .with_background(Color::TRANSPARENT)
                .with_resizable(true)
                .with_size(f64::from(init.0), f64::from(init.1))
                .with_min_size(f64::from(min.0), f64::from(min.1))
                .with_max_size(f64::from(max.0), f64::from(max.1))
                .with_window_attributes(move |attrs, event_loop| {
                    let mut attrs = attrs.with_window_level(freya::winit::window::WindowLevel::AlwaysOnTop);
                    if let Some(monitor) = event_loop.primary_monitor() {
                        let scale = monitor.scale_factor().max(0.1);
                        let pos = monitor.position();
                        let size = monitor.size();
                        let screen_origin = (
                            (pos.x as f64 / scale).round() as i32,
                            (pos.y as f64 / scale).round() as i32,
                        );
                        let screen_size = (
                            (size.width as f64 / scale).round() as i32,
                            (size.height as f64 / scale).round() as i32,
                        );
                        let (fitted, _, fitted_max) = sizes(screen_size);
                        let (x, y) = initial_position(fitted, screen_origin, screen_size);
                        attrs = attrs
                            .with_inner_size(freya::winit::dpi::LogicalSize::new(
                                f64::from(fitted.0),
                                f64::from(fitted.1),
                            ))
                            .with_max_inner_size(freya::winit::dpi::LogicalSize::new(
                                f64::from(fitted_max.0),
                                f64::from(fitted_max.1),
                            ))
                            .with_position(freya::winit::dpi::LogicalPosition::new(f64::from(x), f64::from(y)));
                    }
                    attrs
                })
                .with_on_close(move |_, _| {
                    let should_notify_core = {
                        let mut inner = inner_on_close.lock().unwrap_or_else(|e| e.into_inner());
                        let from_hub = inner.closing_from_hub;
                        inner.closing_from_hub = false;
                        if inner.pip_view_id == Some(pip_view_id) {
                            inner.window_id = None;
                            inner.frame_notify = None;
                        }
                        !from_hub
                    };
                    if should_notify_core {
                        let _ = core_on_close.invoke(Command::PipClose { keep_playing: false });
                    }
                    CloseDecision::Close
                });

            let launched_id = Platform::get().launch_window(config).await;
            let mut inner = inner_after_launch.lock().unwrap_or_else(|e| e.into_inner());
            if inner.pip_view_id == Some(pip_view_id) {
                inner.window_id = Some(launched_id);
            } else {
                // PiP was already closed while the OS window was launching; tear it down immediately.
                inner.closing_from_hub = true;
                drop(inner);
                Platform::get().close_window(launched_id);
            }
        });
    }

    /// Resizes the PiP window to match a new video aspect ratio while keeping it pinned to its nearest screen corner.
    pub fn resize_window(&self, pip_view_id: u64, video_size: (i32, i32)) {
        let win_id = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            (inner.pip_view_id == Some(pip_view_id))
                .then_some(inner.window_id)
                .flatten()
        };
        let Some(win_id) = win_id else {
            return;
        };
        let min = minimum_size(video_size);
        Platform::get().with_window(win_id, move |window| {
            let scale = window.scale_factor().max(0.1);
            let cur_inner = window.inner_size();
            let cur_logical = (
                (cur_inner.width as f64 / scale).round() as i32,
                (cur_inner.height as f64 / scale).round() as i32,
            );
            let screen_size = window
                .current_monitor()
                .map(|m| {
                    let s = m.size();
                    (
                        (s.width as f64 / scale).round() as i32,
                        (s.height as f64 / scale).round() as i32,
                    )
                })
                .unwrap_or((1920, 1080));
            let max = maximum_size(video_size, screen_size);
            let next_size = size_for_video_size(cur_logical, video_size, screen_size);
            window.set_min_inner_size(Some(freya::winit::dpi::LogicalSize::new(
                f64::from(min.0),
                f64::from(min.1),
            )));
            window.set_max_inner_size(Some(freya::winit::dpi::LogicalSize::new(
                f64::from(max.0),
                f64::from(max.1),
            )));
            let _ = window.request_inner_size(freya::winit::dpi::LogicalSize::new(
                f64::from(next_size.0),
                f64::from(next_size.1),
            ));
            if let (Ok(outer_pos), Some(monitor)) = (window.outer_position(), window.current_monitor()) {
                let cur_pos = (
                    (outer_pos.x as f64 / scale).round() as i32,
                    (outer_pos.y as f64 / scale).round() as i32,
                );
                let mon_pos = monitor.position();
                let mon_size = monitor.size();
                let screen_origin = (
                    (mon_pos.x as f64 / scale).round() as i32,
                    (mon_pos.y as f64 / scale).round() as i32,
                );
                let screen_size = (
                    (mon_size.width as f64 / scale).round() as i32,
                    (mon_size.height as f64 / scale).round() as i32,
                );
                let next_pos =
                    reposition_keeping_nearest_corner(cur_pos, cur_logical, next_size, screen_origin, screen_size);
                window.set_outer_position(freya::winit::dpi::LogicalPosition::new(
                    f64::from(next_pos.0),
                    f64::from(next_pos.1),
                ));
            }
        });
    }

    /// Hides/closes the OS PiP window when the Hub sends `PipHide` or `PipClose`.
    pub fn close_window(&self, pip_view_id: u64, clear_view: bool) {
        let win_id = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if inner.pip_view_id != Some(pip_view_id) {
                return;
            }
            if clear_view {
                inner.pip_view_id = None;
                inner.backing_stores.clear();
                *inner.latest_frame.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
            inner.frame_notify = None;
            let win = inner.window_id.take();
            if win.is_some() {
                inner.closing_from_hub = true;
            }
            win
        };
        if let Some(win_id) = win_id {
            Platform::get().close_window(win_id);
        }
    }
}

/// Provides [`PipWindowHost`] inside the browser window's Freya context.
pub fn use_provide_pip_host() -> PipWindowHost {
    let host = use_hook(PipWindowHost::new);
    use_provide_context({
        let host = host.clone();
        move || host
    })
}

/// Standalone Freya `App` mounted inside the floating Picture-in-Picture OS window.
struct PipWindowApp {
    core: Arc<dyn BrowserCore>,
    pip_view_id: u64,
    latest_frame: Arc<Mutex<Option<RawFrame>>>,
    frame_rx: async_channel::Receiver<()>,
}

impl App for PipWindowApp {
    fn render(&self) -> impl IntoElement {
        let core = use_provide_core_with_observer(Arc::clone(&self.core), |_| {});
        let _theme = use_provide_theme(&core);
        let _appearance = crate::ui::liquid_glass::use_desktop_glass_appearance();
        let _text_focus = use_provide_text_focus();
        let mut frame = use_state(|| (None::<ImageHandle>, 0_u64));
        let mut last_sent_viewport = use_state(|| (0_i32, 0_i32));

        // Receive Compositor frames from the main window's Hub loop and convert to Skia `ImageHandle` on our thread.
        use_hook({
            let rx = self.frame_rx.clone();
            let latest = Arc::clone(&self.latest_frame);
            move || {
                // Pick up any frame that arrived before this window mounted.
                if let Some(raw) = latest.lock().unwrap_or_else(|e| e.into_inner()).take()
                    && let Some(img) = raw.to_image_handle()
                {
                    let next_seq = frame.peek().1.wrapping_add(1);
                    frame.set((Some(img), next_seq));
                }
                spawn_in_window(async move {
                    while rx.recv().await.is_ok() {
                        let raw = latest.lock().unwrap_or_else(|e| e.into_inner()).take();
                        if let Some(raw) = raw
                            && let Some(img) = raw.to_image_handle()
                        {
                            let next_seq = frame.peek().1.wrapping_add(1);
                            frame.set((Some(img), next_seq));
                        }
                    }
                });
            }
        });

        let session = {
            let model = core.model().read();
            model.pip.clone().unwrap_or_else(|| {
                PipSession::new(self.pip_view_id, zendia_browser_core::model::TabId(0), 0, (480, 270))
            })
        };
        let pip_view_id = self.pip_view_id;

        rect()
            .width(Size::fill())
            .height(Size::fill())
            .on_sized(move |e: Event<SizedEventData>| {
                let dpr = (*Platform::get().current_window().scale_factor.peek()).max(0.1);
                let width = (f64::from(e.area.width()) * dpr).round() as i32;
                let height = (f64::from(e.area.height()) * dpr).round() as i32;
                if width > 0 && height > 0 && *last_sent_viewport.peek() != (width, height) {
                    last_sent_viewport.set((width, height));
                    let hub = hub::connection();
                    hub.post_or_log(server::ViewSetViewport {
                        view_id: pip_view_id,
                        size: Web_DevicePixelSize { width, height },
                        device_pixel_ratio: dpr,
                    });
                    hub.post_or_log(server::PipDidResize {
                        view_id: pip_view_id,
                        size: Gfx_IntSize { width, height },
                    });
                }
            })
            .child(if session.is_document {
                document::DocumentPipSurface {
                    pip_view_id,
                    frame,
                }
                .into_element()
            } else {
                PipPlayerSurface::new(session, None)
                    .live_frame(frame)
                    .live_window(true)
                    .into_element()
            })
    }
}
