use freya_core::{
    elements::rect::Rect,
    prelude::{
        Event,
        EventHandlersExt,
        EventsCombos,
        GlobalUserEvent,
        MouseButton,
        Platform,
        PlatformWindow,
        PointerEventData,
    },
    user_event::SingleThreadErasedEvent,
};
use freya_engine::prelude::Surface as SkiaSurface;
use winit::window::{
    Window,
    WindowId,
};

use crate::{
    config::WindowConfig,
    renderer::{
        NativePlatformErasedEventAction,
        RendererContext,
    },
};

/// Extension trait that adds winit-specific window management capabilities to [`Platform`].
pub trait WinitPlatformExt {
    /// Get the [`WindowId`] of the current window.
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// use freya::prelude::*;
    ///
    /// fn close_current_window() {
    ///     Platform::get().close_window(Platform::window_id());
    /// }
    /// ```
    fn window_id() -> WindowId;

    /// Dynamically launch a new window at runtime with the given configuration.
    ///
    /// This is meant to create windows on the fly after the application has started,
    /// as opposed to the initial windows registered via [`crate::config::LaunchConfig`].
    ///
    /// Returns the [`WindowId`] of the newly created window once it has been created.
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// use freya::prelude::*;
    ///
    /// async fn open_new_window() {
    ///     let window_id = Platform::get()
    ///         .launch_window(WindowConfig::new(my_app).with_title("New Window"))
    ///         .await;
    /// }
    /// # fn my_app() -> impl IntoElement { rect() }
    /// ```
    fn launch_window(&self, window_config: WindowConfig) -> impl Future<Output = WindowId>;

    /// Close an existing window by its [`WindowId`].
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// use freya::{
    ///     prelude::*,
    ///     winit::window::WindowId,
    /// };
    ///
    /// fn close_window(window_id: WindowId) {
    ///     Platform::get().close_window(window_id);
    /// }
    /// ```
    fn close_window(&self, window_id: WindowId);

    /// Focus a window by its [`WindowId`].
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// use freya::prelude::*;
    ///
    /// fn focus_current_window() {
    ///     Platform::get().focus_window(Platform::window_id());
    /// }
    /// ```
    fn focus_window(&self, window_id: WindowId);

    /// Asks for a token that lets another process bring its window forward, on behalf of the press in `window_id` that
    /// led to it. Only Wayland needs one; no answer comes elsewhere.
    fn request_activation_token(&self, window_id: WindowId) -> std::sync::mpsc::Receiver<String>;

    /// Brings a window to the front and focuses it, with the token of whoever asked for it if there is one.
    fn activate_window(&self, window_id: WindowId, token: Option<String>);

    /// Set the title of a window, also updating its accessibility label.
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// use freya::prelude::*;
    ///
    /// fn rename_current_window() {
    ///     Platform::get().set_window_title(Platform::window_id(), "New Title");
    /// }
    /// ```
    fn set_window_title(&self, window_id: WindowId, title: impl Into<String>);

    /// Execute a callback with mutable access to a [`Window`].
    ///
    /// This allows direct manipulation of the underlying winit [`Window`] for advanced use cases.
    ///
    /// To create new windows dynamically, see [`WinitPlatformExt::launch_window()`].
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// use freya::prelude::*;
    ///
    /// fn minimize_current_window() {
    ///     Platform::get().with_window(Platform::window_id(), |window| {
    ///         window.set_minimized(true);
    ///     });
    /// }
    /// ```
    fn with_window(&self, window_id: WindowId, callback: impl FnOnce(&mut Window) + 'static);

    /// Queue a renderer callback without an originating window.
    /// The returned receiver can be awaited for its result or dropped.
    fn post_callback<F, T: 'static>(&self, callback: F) -> futures_channel::oneshot::Receiver<T>
    where
        F: FnOnce(&mut RendererContext) -> T + 'static;

    /// Begin an outgoing OS drag-and-drop session originating from `window_id`.
    fn start_external_drag(
        &self,
        window_id: WindowId,
        payload: crate::dnd::OutgoingDragPayload,
    );

    /// Update pointer coordinates (logical window pixels) for an active outgoing OS drag.
    fn update_external_drag_pointer(&self, window_id: WindowId, logical_x: f64, logical_y: f64);

    /// Finish or cancel an active outgoing OS drag session originating from `window_id`.
    fn finish_external_drag(&self, window_id: WindowId, cancel: bool);

    /// Override (or clear with `None`) winit's IME allow-state and candidate cursor area for a
    /// focused web-page editable field inside `window_id`.
    fn set_page_ime(&self, window_id: WindowId, state: Option<crate::page_ime::PageImeOverride>);

    /// Attach or detach a web-page AccessKit subtree under `host_a11y_id` inside `window_id`.
    fn set_page_accessibility_tree(
        &self,
        window_id: WindowId,
        host_a11y_id: freya_core::integration::AccessibilityId,
        subtree: Option<crate::page_a11y::PageA11ySubtree>,
    );

    /// Update the focused AccessKit node inside the mounted web-page subtree hosted at `host_a11y_id`.
    fn set_page_accessibility_focus(
        &self,
        window_id: WindowId,
        host_a11y_id: freya_core::integration::AccessibilityId,
        focused_id: Option<accesskit::NodeId>,
    );

    /// Update (or clear with `None`) the cursor icon for a web-page surface hosted at `host_a11y_id`
    /// without re-rendering Freya's VirtualDom or triggering a Skia window repaint.
    fn set_page_cursor(
        &self,
        window_id: WindowId,
        host_a11y_id: freya_core::integration::AccessibilityId,
        cursor: Option<freya_core::prelude::CursorIcon>,
    );

    /// Engage or release OS-level pointer lock (cursor hiding, grab mode, and raw relative motion routing)
    /// for `window_id`.
    fn set_pointer_lock(&self, window_id: WindowId, locked: bool);
}

/// Winit APIs for the selected window, not necessarily the focused window.
pub trait WinitPlatformWindowExt {
    /// Queue a callback on this window's next render pass, after rendering and before presenting.
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// use freya::prelude::*;
    ///
    /// async fn take_screenshot() {
    ///     let image = Platform::get()
    ///         .current_window()
    ///         .post_render_callback(|surface| surface.image_snapshot())
    ///         .await;
    /// }
    /// ```
    fn post_render_callback<F, T: 'static>(
        &self,
        callback: F,
    ) -> futures_channel::oneshot::Receiver<T>
    where
        F: FnOnce(&mut SkiaSurface) -> T + 'static;
}

#[derive(Clone, Copy, PartialEq)]
struct WindowDragGesture;

pub trait WindowDragExt {
    /// Drag on left press and move, or toggle maximize on a double press.
    fn window_drag(self) -> Self;
}

impl WindowDragExt for Rect {
    fn window_drag(self) -> Self {
        self.on_pointer_down(|event: Event<PointerEventData>| {
            if event.button() != Some(MouseButton::Left) {
                return;
            }
            if EventsCombos::<WindowDragGesture>::pressed(event.global_location()).is_double() {
                EventsCombos::<WindowDragGesture>::released();
                Platform::get().with_window(Platform::window_id(), |window| {
                    window.set_maximized(!window.is_maximized())
                });
            }
        })
        .on_global_pointer_move(|event: Event<PointerEventData>| {
            if EventsCombos::<WindowDragGesture>::moved(event.global_location()) {
                Platform::get().with_window(Platform::window_id(), |window| {
                    crate::backdrop::start_windows_drag_window(window);
                });
            }
        })
        .on_global_pointer_up(|_: Event<PointerEventData>| {
            EventsCombos::<WindowDragGesture>::released();
        })
    }
}

impl WinitPlatformExt for Platform {
    fn window_id() -> WindowId {
        Platform::get().current_window().id.into()
    }

    async fn launch_window(&self, window_config: WindowConfig) -> WindowId {
        let (sender, receiver) = futures_channel::oneshot::channel();
        self.send(GlobalUserEvent::Erased(SingleThreadErasedEvent(Box::new(
            NativePlatformErasedEventAction::LaunchWindow {
                window_config: Box::new(window_config),
                ack: sender,
            },
        ))));
        receiver.await.expect("Failed to create window")
    }

    fn close_window(&self, window_id: WindowId) {
        self.send(GlobalUserEvent::Erased(SingleThreadErasedEvent(Box::new(
            NativePlatformErasedEventAction::CloseWindow(window_id),
        ))));
    }

    fn focus_window(&self, window_id: WindowId) {
        self.with_window(window_id, |window| window.focus_window());
    }

    fn request_activation_token(&self, window_id: WindowId) -> std::sync::mpsc::Receiver<String> {
        let (answer, receiver) = std::sync::mpsc::channel();
        self.send(GlobalUserEvent::Erased(SingleThreadErasedEvent(Box::new(
            NativePlatformErasedEventAction::RequestActivationToken { window_id, answer },
        ))));
        receiver
    }

    fn activate_window(&self, window_id: WindowId, token: Option<String>) {
        self.send(GlobalUserEvent::Erased(SingleThreadErasedEvent(Box::new(
            NativePlatformErasedEventAction::ActivateWindow { window_id, token },
        ))));
    }

    fn set_window_title(&self, window_id: WindowId, title: impl Into<String>) {
        let title = title.into();
        self.send(GlobalUserEvent::Erased(SingleThreadErasedEvent(Box::new(
            NativePlatformErasedEventAction::RendererCallback(Box::new(move |context| {
                if let Some(app) = context.windows.get_mut(&window_id) {
                    app.set_title(&title);
                }
            })),
        ))));
    }

    fn with_window(&self, window_id: WindowId, callback: impl FnOnce(&mut Window) + 'static) {
        self.send(GlobalUserEvent::Erased(SingleThreadErasedEvent(Box::new(
            NativePlatformErasedEventAction::RendererCallback(Box::new(move |context| {
                if let Some(app) = context.windows.get_mut(&window_id) {
                    let before = app.window.inner_size();
                    callback(&mut app.window);
                    // NB: On Wayland a window has the size it asks for at once, and no event tells about it.
                    let now = app.window.inner_size();
                    if now != before && let Err(error) = app.take_size(now) {
                        // Drawing fails as well then, which rebuilds the driver.
                        tracing::warn!("Graphics driver lost while resizing ({error:?})");
                    }
                }
            })),
        ))));
    }

    fn post_callback<F, T: 'static>(&self, callback: F) -> futures_channel::oneshot::Receiver<T>
    where
        F: FnOnce(&mut RendererContext) -> T + 'static,
    {
        let (sender, receiver) = futures_channel::oneshot::channel();
        self.send(GlobalUserEvent::Erased(SingleThreadErasedEvent(Box::new(
            NativePlatformErasedEventAction::RendererCallback(Box::new(move |context| {
                let _ = sender.send(callback(context));
            })),
        ))));
        receiver
    }

    fn start_external_drag(
        &self,
        window_id: WindowId,
        payload: crate::dnd::OutgoingDragPayload,
    ) {
        self.send(GlobalUserEvent::Erased(SingleThreadErasedEvent(Box::new(
            NativePlatformErasedEventAction::StartExternalDrag { window_id, payload },
        ))));
    }

    fn update_external_drag_pointer(&self, window_id: WindowId, logical_x: f64, logical_y: f64) {
        self.send(GlobalUserEvent::Erased(SingleThreadErasedEvent(Box::new(
            NativePlatformErasedEventAction::UpdateExternalDragPointer {
                window_id,
                logical_x,
                logical_y,
            },
        ))));
    }

    fn finish_external_drag(&self, window_id: WindowId, cancel: bool) {
        self.send(GlobalUserEvent::Erased(SingleThreadErasedEvent(Box::new(
            NativePlatformErasedEventAction::FinishExternalDrag { window_id, cancel },
        ))));
    }

    fn set_page_ime(&self, window_id: WindowId, state: Option<crate::page_ime::PageImeOverride>) {
        self.send(GlobalUserEvent::Erased(SingleThreadErasedEvent(Box::new(
            NativePlatformErasedEventAction::SetPageIme { window_id, state },
        ))));
    }

    fn set_page_accessibility_tree(
        &self,
        window_id: WindowId,
        host_a11y_id: freya_core::integration::AccessibilityId,
        subtree: Option<crate::page_a11y::PageA11ySubtree>,
    ) {
        self.send(GlobalUserEvent::Erased(SingleThreadErasedEvent(Box::new(
            NativePlatformErasedEventAction::SetPageAccessibilityTree {
                window_id,
                host_a11y_id,
                subtree,
            },
        ))));
    }

    fn set_page_accessibility_focus(
        &self,
        window_id: WindowId,
        host_a11y_id: freya_core::integration::AccessibilityId,
        focused_id: Option<accesskit::NodeId>,
    ) {
        self.send(GlobalUserEvent::Erased(SingleThreadErasedEvent(Box::new(
            NativePlatformErasedEventAction::SetPageAccessibilityFocus {
                window_id,
                host_a11y_id,
                focused_id,
            },
        ))));
    }

    fn set_page_cursor(
        &self,
        window_id: WindowId,
        host_a11y_id: freya_core::integration::AccessibilityId,
        cursor: Option<freya_core::prelude::CursorIcon>,
    ) {
        self.send(GlobalUserEvent::Erased(SingleThreadErasedEvent(Box::new(
            NativePlatformErasedEventAction::SetPageCursor {
                window_id,
                host_a11y_id,
                cursor,
            },
        ))));
    }

    fn set_pointer_lock(&self, window_id: WindowId, locked: bool) {
        self.send(GlobalUserEvent::Erased(SingleThreadErasedEvent(Box::new(
            NativePlatformErasedEventAction::SetPointerLock { window_id, locked },
        ))));
    }
}

impl WinitPlatformWindowExt for PlatformWindow {
    fn post_render_callback<F, T: 'static>(
        &self,
        callback: F,
    ) -> futures_channel::oneshot::Receiver<T>
    where
        F: FnOnce(&mut SkiaSurface) -> T + 'static,
    {
        let window_id = self.id.into();
        let (sender, receiver) = futures_channel::oneshot::channel();
        Platform::get().send(GlobalUserEvent::Erased(SingleThreadErasedEvent(Box::new(
            NativePlatformErasedEventAction::RendererCallback(Box::new(move |context| {
                if let Some(app) = context.windows.get_mut(&window_id) {
                    app.render_callbacks.push(Box::new(move |surface| {
                        let _ = sender.send(callback(surface));
                    }));
                    app.window.request_redraw();
                }
            })),
        ))));
        receiver
    }
}
