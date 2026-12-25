use std::{
    borrow::Cow,
    fmt::Debug,
    future::Future,
    io::Cursor,
    pin::Pin,
};

use bytes::Bytes;
use freya_core::{
    integration::*,
    prelude::Color,
};
use image::ImageReader;
use winit::{
    event_loop::ActiveEventLoop,
    window::{
        Icon,
        Window,
        WindowAttributes,
        WindowId,
    },
};

use crate::{
    plugins::{
        FreyaPlugin,
        PluginsManager,
    },
    renderer::LaunchProxy,
};

pub type WindowBuilderHook =
    Box<dyn FnOnce(WindowAttributes, &ActiveEventLoop) -> WindowAttributes>;
pub type WindowHandleHook = Box<dyn FnOnce(&mut Window)>;

/// Preferred GPU type, with fallback to other available hardware.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum GpuPreference {
    /// Match Wayland's preferred GPU, otherwise prefer integrated hardware.
    #[default]
    Auto,
    /// Prefer an integrated GPU.
    Integrated,
    /// Prefer a discrete GPU.
    Discrete,
}

/// Graphics driver preference a window asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RendererPreference {
    /// Always pick the best renderer given the hardware and the OS.
    #[default]
    Auto,
    Software,
    OpenGl,
    Vulkan {
        gpu_preference: GpuPreference,
    },
}

impl RendererPreference {
    /// Return the Vulkan GPU preference or the default for other renderers.
    pub fn gpu_preference(self) -> GpuPreference {
        match self {
            Self::Vulkan { gpu_preference } => gpu_preference,
            _ => GpuPreference::default(),
        }
    }
}

/// Decision returned by the `on_close` hook to determine whether a window should close.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CloseDecision {
    /// Close the window.
    #[default]
    Close,
    /// Keep the window open.
    KeepOpen,
}

/// Hook called when a window close is requested.
/// Returns a [`CloseDecision`] to determine whether the window should actually close.
pub type OnCloseHook = Box<dyn FnMut(crate::renderer::RendererContext, WindowId) -> CloseDecision>;

/// Configuration for a Window.
pub struct WindowConfig {
    /// Root component for the window app.
    pub(crate) app: AppComponent,
    pub(crate) root_contexts: Vec<Box<dyn FnOnce()>>,
    /// Size of the Window.
    pub(crate) size: (f64, f64),
    /// Minimum size of the Window.
    pub(crate) min_size: Option<(f64, f64)>,
    /// Maximum size of the Window.
    pub(crate) max_size: Option<(f64, f64)>,
    /// Enable Window decorations.
    pub(crate) decorations: bool,
    /// Title for the Window.
    pub(crate) title: &'static str,
    /// Make the Window transparent or not.
    pub(crate) transparent: bool,
    /// Native OS blurred backdrop behind a transparent window (macOS vibrancy, Windows Mica/Acrylic).
    pub(crate) backdrop: crate::backdrop::WindowBackdrop,
    /// Background color of the Window.
    pub(crate) background: Color,
    /// Enable Window resizable behaviour.
    pub(crate) resizable: bool,
    /// Custom scale factor for the Window.
    pub(crate) custom_scale_factor: f64,
    /// Icon for the Window.
    pub(crate) icon: Option<Icon>,
    #[cfg(target_os = "windows")]
    pub(crate) taskbar_icon: Option<Icon>,
    /// Application ID for the Window.
    pub(crate) app_id: Option<String>,
    /// Preferred graphics backend for the Window.
    pub(crate) renderer: RendererPreference,
    /// Hook function called with the Window Attributes.
    pub(crate) window_attributes_hook: Option<WindowBuilderHook>,
    /// Hook function called with the Window.
    pub(crate) window_handle_hook: Option<WindowHandleHook>,
    /// Hook function called when the window is requested to close.
    pub(crate) on_close: Option<OnCloseHook>,
}

impl Debug for WindowConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowConfig")
            .field("size", &self.size)
            .field("min_size", &self.min_size)
            .field("max_size", &self.max_size)
            .field("decorations", &self.decorations)
            .field("title", &self.title)
            .field("transparent", &self.transparent)
            .field("backdrop", &self.backdrop)
            .field("background", &self.background)
            .field("resizable", &self.resizable)
            .field("custom_scale_factor", &self.custom_scale_factor)
            .field("icon", &self.icon)
            .field("app_id", &self.app_id)
            .field("renderer", &self.renderer)
            .finish()
    }
}

impl WindowConfig {
    /// Create a window with the given app.
    pub fn new(app: impl Into<AppComponent>) -> Self {
        Self::new_with_defaults(app.into())
    }

    /// Create a window using an `App` directly.
    pub fn new_app(app: impl App + 'static) -> Self {
        Self::new_with_defaults(AppComponent::new(app))
    }

    fn new_with_defaults(app: impl Into<AppComponent>) -> Self {
        Self {
            app: app.into(),
            root_contexts: Vec::new(),
            size: (700.0, 500.0),
            min_size: None,
            max_size: None,
            decorations: true,
            title: "Freya",
            transparent: false,
            backdrop: crate::backdrop::WindowBackdrop::None,
            background: Color::WHITE,
            resizable: true,
            custom_scale_factor: 1.0,
            icon: None,
            #[cfg(target_os = "windows")]
            taskbar_icon: None,
            app_id: None,
            renderer: RendererPreference::default(),
            window_attributes_hook: None,
            window_handle_hook: None,
            on_close: None,
        }
    }

    /// Provide a context to the window's root before its first render.
    pub fn with_root_context<T: Clone + 'static>(mut self, value: T) -> Self {
        self.root_contexts.push(Box::new(move || {
            freya_core::prelude::provide_root_context(value);
        }));
        self
    }

    /// Specify a Window size.
    pub fn with_size(mut self, width: f64, height: f64) -> Self {
        self.size = (width, height);
        self
    }

    /// Specify a minimum Window size.
    pub fn with_min_size(mut self, min_width: f64, min_height: f64) -> Self {
        self.min_size = Some((min_width, min_height));
        self
    }

    /// Specify a maximum Window size.
    pub fn with_max_size(mut self, max_width: f64, max_height: f64) -> Self {
        self.max_size = Some((max_width, max_height));
        self
    }

    /// Whether the Window will have decorations or not.
    pub fn with_decorations(mut self, decorations: bool) -> Self {
        self.decorations = decorations;
        self
    }

    /// Specify the Window title.
    pub fn with_title(mut self, title: &'static str) -> Self {
        self.title = title;
        self
    }

    /// Make the Window transparent or not.
    ///
    /// When enabling transparency, the window backdrop defaults to [`WindowBackdrop::Auto`]
    /// (unless explicitly set via [`Self::with_backdrop`]) so macOS and Windows automatically
    /// request a blurred backdrop behind transparent glass windows.
    pub fn with_transparency(mut self, transparency: bool) -> Self {
        self.transparent = transparency;
        if transparency && matches!(self.backdrop, crate::backdrop::WindowBackdrop::None) {
            self.backdrop = crate::backdrop::WindowBackdrop::Auto;
        } else if !transparency {
            self.backdrop = crate::backdrop::WindowBackdrop::None;
        }
        self
    }

    /// Explicitly configure the native blurred window backdrop.
    pub fn with_backdrop(mut self, backdrop: crate::backdrop::WindowBackdrop) -> Self {
        self.backdrop = backdrop;
        self
    }

    /// Specify the Window's background color.
    pub fn with_background(mut self, background: impl Into<Color>) -> Self {
        self.background = background.into();
        self
    }

    /// Is Window resizable.
    pub fn with_resizable(mut self, resizable: bool) -> Self {
        self.resizable = resizable;
        self
    }

    /// Specify a custom scale factor for the Window, multiplied with the OS
    /// scale factor. Defaults to `1.0`.
    pub fn with_custom_scale_factor(mut self, custom_scale_factor: f64) -> Self {
        self.custom_scale_factor = custom_scale_factor;
        self
    }

    /// Specify the Window icon. Use [`LaunchConfig::window_icon`] to load the icon from bytes.
    ///
    /// # Example
    /// ```no_run
    /// # use freya::prelude::*;
    /// const ICON: &[u8] = include_bytes!("../../../examples/freya_icon.png");
    ///
    /// WindowConfig::new(app).with_icon(LaunchConfig::window_icon(ICON));
    /// # fn app() -> impl IntoElement { "" }
    /// ```
    pub fn with_icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// The large icon Windows shows in the taskbar and Alt+Tab; [`Self::with_icon`] sets only the small one there.
    #[cfg(target_os = "windows")]
    pub fn with_taskbar_icon(mut self, icon: Icon) -> Self {
        self.taskbar_icon = Some(icon);
        self
    }

    /// Set the application ID for the Window, should match the `.desktop` file of your program.
    pub fn with_app_id(mut self, app_id: impl Into<String>) -> Self {
        self.app_id = Some(app_id.into());
        self
    }

    /// Prefer a graphics backend for this Window, overriding `FREYA_RENDERER`.
    pub fn with_renderer(mut self, renderer: RendererPreference) -> Self {
        self.renderer = renderer;
        self
    }

    /// Register a Window Attributes hook.
    pub fn with_window_attributes(
        mut self,
        window_attributes_hook: impl FnOnce(WindowAttributes, &ActiveEventLoop) -> WindowAttributes
        + 'static,
    ) -> Self {
        self.window_attributes_hook = Some(Box::new(window_attributes_hook));
        self
    }

    /// Register a Window handle hook.
    pub fn with_window_handle(
        mut self,
        window_handle_hook: impl FnOnce(&mut Window) + 'static,
    ) -> Self {
        self.window_handle_hook = Some(Box::new(window_handle_hook));
        self
    }

    /// Register an on-close hook that is called when the window is requested to close by the user.
    pub fn with_on_close(
        mut self,
        on_close: impl FnMut(crate::renderer::RendererContext, WindowId) -> CloseDecision + 'static,
    ) -> Self {
        self.on_close = Some(Box::new(on_close));
        self
    }
}

/// GPU resource cache limit used by the renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GpuResourceCacheLimit {
    /// 128 MiB for applications with low graphics resource usage.
    Small,
    /// 256 MiB, matching Skia's default cache limit.
    #[default]
    Normal,
    /// 1 GiB for applications with large graphics resource usage.
    Large,
    /// A custom limit in bytes.
    Custom(usize),
}

impl From<usize> for GpuResourceCacheLimit {
    fn from(bytes: usize) -> Self {
        Self::Custom(bytes)
    }
}

impl GpuResourceCacheLimit {
    /// Creates a custom cache limit from a number of mebibytes.
    pub const fn from_mb(megabytes: usize) -> Self {
        Self::Custom(megabytes * 1024 * 1024)
    }

    /// Returns the cache limit in bytes.
    pub const fn bytes(self) -> usize {
        match self {
            Self::Small => 128 * 1024 * 1024,
            Self::Normal => 256 * 1024 * 1024,
            Self::Large => 1024 * 1024 * 1024,
            Self::Custom(bytes) => bytes,
        }
    }
}

pub type EmbeddedFonts = Vec<(Cow<'static, str>, Bytes)>;
#[cfg(feature = "tray")]
pub type TrayIconGetter = Box<dyn FnOnce() -> tray_icon::TrayIcon>;
#[cfg(feature = "tray")]
pub type TrayHandler =
    Box<dyn FnMut(crate::tray_icon::TrayEvent, crate::renderer::RendererContext)>;

pub type TaskHandler =
    Box<dyn FnOnce(crate::renderer::LaunchProxy) -> Pin<Box<dyn Future<Output = ()>>> + 'static>;

pub type GlobalContextInserter = Box<dyn FnOnce(&GlobalContexts)>;

/// Configuration for the initial state of the application.
///
/// Use this to register windows, plugins, fonts, and other settings
/// that should be ready before the application starts.
pub struct LaunchConfig {
    pub(crate) windows_configs: Vec<WindowConfig>,
    #[cfg(feature = "tray")]
    pub(crate) tray: (Option<TrayIconGetter>, Option<TrayHandler>),
    pub(crate) plugins: PluginsManager,
    pub(crate) embedded_fonts: EmbeddedFonts,
    pub(crate) fallback_fonts: Vec<Cow<'static, str>>,
    pub(crate) tasks: Vec<TaskHandler>,
    pub(crate) globals: Vec<GlobalContextInserter>,
    pub(crate) exit_on_close: bool,
    pub(crate) event_loop: Option<winit::event_loop::EventLoop<crate::renderer::NativeEvent>>,
    pub(crate) gpu_resource_cache_limit: usize,
    pub(crate) panic_handler: Option<PanicHandler>,
}

/// Told what went wrong when the app panics.
pub(crate) type PanicHandler = Box<dyn FnOnce(String)>;

impl Default for LaunchConfig {
    fn default() -> Self {
        LaunchConfig {
            windows_configs: Vec::default(),
            #[cfg(feature = "tray")]
            tray: (None, None),
            plugins: PluginsManager::default(),
            embedded_fonts: Default::default(),
            fallback_fonts: default_fonts(),
            tasks: Vec::new(),
            globals: Vec::new(),
            exit_on_close: true,
            event_loop: None,
            gpu_resource_cache_limit: GpuResourceCacheLimit::default().bytes(),
            panic_handler: None,
        }
    }
}

impl LaunchConfig {
    pub fn new() -> LaunchConfig {
        LaunchConfig::default()
    }

    /// Load a window icon from image bytes. Pass the result to [`WindowConfig::with_icon`].
    pub fn window_icon(icon: &[u8]) -> Icon {
        let reader = ImageReader::new(Cursor::new(icon))
            .with_guessed_format()
            .expect("Cursor io never fails");
        let image = reader
            .decode()
            .expect("Failed to open icon path")
            .into_rgba8();
        let (width, height) = image.dimensions();
        let rgba = image.into_raw();
        Icon::from_rgba(rgba, width, height).expect("Failed to open icon")
    }

    #[cfg(feature = "tray")]
    pub fn tray_icon(icon: &[u8]) -> tray_icon::Icon {
        let reader = ImageReader::new(Cursor::new(icon))
            .with_guessed_format()
            .expect("Cursor io never fails");
        let image = reader
            .decode()
            .expect("Failed to open icon path")
            .into_rgba8();
        let (width, height) = image.dimensions();
        let rgba = image.into_raw();
        tray_icon::Icon::from_rgba(rgba, width, height).expect("Failed to open icon")
    }
}

impl LaunchConfig {
    /// Register a window configuration. You can call this multiple times.
    ///
    /// To create windows dynamically after the application has started,
    /// see [`crate::extensions::WinitPlatformExt::launch_window()`].
    pub fn with_window(mut self, window_config: WindowConfig) -> Self {
        self.windows_configs.push(window_config);
        self
    }

    /// Register a tray icon and its handler.
    #[cfg(feature = "tray")]
    pub fn with_tray(
        mut self,
        tray_icon: impl FnOnce() -> tray_icon::TrayIcon + 'static,
        tray_handler: impl FnMut(crate::tray_icon::TrayEvent, crate::renderer::RendererContext)
        + 'static,
    ) -> Self {
        self.tray = (Some(Box::new(tray_icon)), Some(Box::new(tray_handler)));
        self
    }

    /// Register a plugin. Replaces any existing plugin with the same ID.
    pub fn with_plugin(mut self, plugin: impl FreyaPlugin + 'static) -> Self {
        self.plugins.add_plugin(plugin);
        self
    }

    /// Register a callback for touchpad pinch-zoom gestures (macOS/iOS `WindowEvent::PinchGesture`
    /// and Linux Wayland `zwp_pointer_gestures_v1`).
    pub fn with_pinch_handler<F>(self, handler: F) -> Self
    where
        F: FnMut(
                f64,
                freya_core::events::data::TouchPhase,
                torin::prelude::CursorPoint,
                keyboard_types::Modifiers,
            ) + 'static,
    {
        struct PinchCallbackPlugin<F>(F);

        impl<F> FreyaPlugin for PinchCallbackPlugin<F>
        where
            F: FnMut(
                    f64,
                    freya_core::events::data::TouchPhase,
                    torin::prelude::CursorPoint,
                    keyboard_types::Modifiers,
                ) + 'static,
        {
            fn plugin_id(&self) -> &'static str {
                "freya_winit.pinch_handler"
            }

            fn on_event(&mut self, event: &mut crate::plugins::PluginEvent, _handle: crate::plugins::PluginHandle) {
                if let crate::plugins::PluginEvent::PinchGesture {
                    delta,
                    phase,
                    cursor,
                    modifiers,
                    ..
                } = *event
                {
                    (self.0)(delta, phase, cursor, modifiers);
                }
            }
        }

        self.with_plugin(PinchCallbackPlugin(handler))
    }

    /// Register a callback for two-finger double-tap gestures (macOS `WindowEvent::DoubleTapGesture`).
    pub fn with_double_tap_handler<F>(self, handler: F) -> Self
    where
        F: FnMut(torin::prelude::CursorPoint, keyboard_types::Modifiers) + 'static,
    {
        struct DoubleTapCallbackPlugin<F>(F);

        impl<F> FreyaPlugin for DoubleTapCallbackPlugin<F>
        where
            F: FnMut(torin::prelude::CursorPoint, keyboard_types::Modifiers) + 'static,
        {
            fn plugin_id(&self) -> &'static str {
                "freya_winit.double_tap_handler"
            }

            fn on_event(
                &mut self,
                event: &mut crate::plugins::PluginEvent,
                _handle: crate::plugins::PluginHandle,
            ) {
                if let crate::plugins::PluginEvent::DoubleTapGesture {
                    cursor, modifiers, ..
                } = *event
                {
                    (self.0)(cursor, modifiers);
                }
            }
        }

        self.with_plugin(DoubleTapCallbackPlugin(handler))
    }

    /// Register a callback for three-finger vertical swipe gestures (`direction_up`: true = top, false = bottom).
    pub fn with_vertical_swipe_handler<F>(self, handler: F) -> Self
    where
        F: FnMut(bool, torin::prelude::CursorPoint, keyboard_types::Modifiers) + 'static,
    {
        struct VerticalSwipeCallbackPlugin<F>(F);

        impl<F> FreyaPlugin for VerticalSwipeCallbackPlugin<F>
        where
            F: FnMut(bool, torin::prelude::CursorPoint, keyboard_types::Modifiers) + 'static,
        {
            fn plugin_id(&self) -> &'static str {
                "freya_winit.vertical_swipe_handler"
            }

            fn on_event(
                &mut self,
                event: &mut crate::plugins::PluginEvent,
                _handle: crate::plugins::PluginHandle,
            ) {
                if let crate::plugins::PluginEvent::VerticalSwipeGesture {
                    direction_up,
                    cursor,
                    modifiers,
                    ..
                } = *event
                {
                    (self.0)(direction_up, cursor, modifiers);
                }
            }
        }

        self.with_plugin(VerticalSwipeCallbackPlugin(handler))
    }

    /// Register a callback for incoming external drag-and-drop events (files, links, text) on X11,
    /// Wayland, and fallback winit file drops.
    pub fn with_external_dnd_handler<F>(self, handler: F) -> Self
    where
        F: FnMut(crate::dnd::ExternalDndEvent) + 'static,
    {
        struct ExternalDndCallbackPlugin<F>(F);

        impl<F> FreyaPlugin for ExternalDndCallbackPlugin<F>
        where
            F: FnMut(crate::dnd::ExternalDndEvent) + 'static,
        {
            fn plugin_id(&self) -> &'static str {
                "freya_winit.external_dnd_handler"
            }

            fn on_event(
                &mut self,
                event: &mut crate::plugins::PluginEvent,
                _handle: crate::plugins::PluginHandle,
            ) {
                if let crate::plugins::PluginEvent::ExternalDnd { event, .. } = event {
                    (self.0)(event.clone());
                }
            }
        }

        self.with_plugin(ExternalDndCallbackPlugin(handler))
    }

    /// Register a callback for status updates from outgoing OS drag sessions.
    pub fn with_outgoing_drag_status_handler<F>(self, handler: F) -> Self
    where
        F: FnMut(crate::dnd::OutgoingDragStatus) + 'static,
    {
        struct OutgoingDragStatusPlugin<F>(F);

        impl<F> FreyaPlugin for OutgoingDragStatusPlugin<F>
        where
            F: FnMut(crate::dnd::OutgoingDragStatus) + 'static,
        {
            fn plugin_id(&self) -> &'static str {
                "freya_winit.outgoing_drag_status_handler"
            }

            fn on_event(
                &mut self,
                event: &mut crate::plugins::PluginEvent,
                _handle: crate::plugins::PluginHandle,
            ) {
                if let crate::plugins::PluginEvent::OutgoingDragStatus { status } = *event {
                    (self.0)(status);
                }
            }
        }

        self.with_plugin(OutgoingDragStatusPlugin(handler))
    }

    /// Register a callback for winit IME events routed to a focused web page.
    pub fn with_ime_handler<F>(self, handler: F) -> Self
    where
        F: FnMut(crate::page_ime::PageImeEvent) + 'static,
    {
        struct ImeCallbackPlugin<F>(F);

        impl<F> FreyaPlugin for ImeCallbackPlugin<F>
        where
            F: FnMut(crate::page_ime::PageImeEvent) + 'static,
        {
            fn plugin_id(&self) -> &'static str {
                "freya_winit.ime_handler"
            }

            fn on_event(
                &mut self,
                event: &mut crate::plugins::PluginEvent,
                _handle: crate::plugins::PluginHandle,
            ) {
                if let crate::plugins::PluginEvent::Ime { event, .. } = event {
                    (self.0)(event.clone());
                }
            }
        }

        self.with_plugin(ImeCallbackPlugin(handler))
    }

    /// Register a callback notified when assistive technology activates (`true`) or deactivates (`false`) AccessKit.
    pub fn with_accessibility_lifecycle_handler<F>(self, handler: F) -> Self
    where
        F: FnMut(WindowId, bool) + 'static,
    {
        struct A11yLifecyclePlugin<F>(F);

        impl<F> FreyaPlugin for A11yLifecyclePlugin<F>
        where
            F: FnMut(WindowId, bool) + 'static,
        {
            fn plugin_id(&self) -> &'static str {
                "freya_winit.a11y_lifecycle_handler"
            }

            fn on_event(
                &mut self,
                event: &mut crate::plugins::PluginEvent,
                _handle: crate::plugins::PluginHandle,
            ) {
                match event {
                    crate::plugins::PluginEvent::AccessibilityActivated { window } => {
                        (self.0)(window.id(), true);
                    }
                    crate::plugins::PluginEvent::AccessibilityDeactivated { window } => {
                        (self.0)(window.id(), false);
                    }
                    _ => {}
                }
            }
        }

        self.with_plugin(A11yLifecyclePlugin(handler))
    }

    /// Register a callback for AccessKit actions invoked on spliced web-page nodes.
    pub fn with_page_accessibility_action_handler<F>(self, handler: F) -> Self
    where
        F: FnMut(crate::page_a11y::PageA11yActionEvent) + 'static,
    {
        struct PageA11yActionPlugin<F>(F);

        impl<F> FreyaPlugin for PageA11yActionPlugin<F>
        where
            F: FnMut(crate::page_a11y::PageA11yActionEvent) + 'static,
        {
            fn plugin_id(&self) -> &'static str {
                "freya_winit.page_a11y_action_handler"
            }

            fn on_event(
                &mut self,
                event: &mut crate::plugins::PluginEvent,
                _handle: crate::plugins::PluginHandle,
            ) {
                if let crate::plugins::PluginEvent::PageAccessibilityAction { event, .. } = event {
                    (self.0)(event.clone());
                }
            }
        }

        self.with_plugin(PageA11yActionPlugin(handler))
    }

    /// Register a callback notified when a window's display identity or refresh rate changes.
    pub fn with_display_metadata_handler<F>(self, handler: F) -> Self
    where
        F: FnMut(WindowId, u64, f64) + 'static,
    {
        struct DisplayMetadataPlugin<F>(F);

        impl<F> FreyaPlugin for DisplayMetadataPlugin<F>
        where
            F: FnMut(WindowId, u64, f64) + 'static,
        {
            fn plugin_id(&self) -> &'static str {
                "freya_winit.display_metadata_handler"
            }

            fn on_event(
                &mut self,
                event: &mut crate::plugins::PluginEvent,
                _handle: crate::plugins::PluginHandle,
            ) {
                if let crate::plugins::PluginEvent::DisplayMetadataChanged {
                    window,
                    display_id,
                    refresh_rate_fps,
                } = *event
                {
                    (self.0)(window.id(), display_id, refresh_rate_fps);
                }
            }
        }

        self.with_plugin(DisplayMetadataPlugin(handler))
    }

    /// Register a callback notified whenever a window's authoritative OS modifier state changes
    /// (`WindowEvent::ModifiersChanged` or cleared on focus loss).
    pub fn with_modifiers_handler<F>(self, handler: F) -> Self
    where
        F: FnMut(WindowId, keyboard_types::Modifiers) + 'static,
    {
        struct ModifiersPlugin<F>(F);

        impl<F> FreyaPlugin for ModifiersPlugin<F>
        where
            F: FnMut(WindowId, keyboard_types::Modifiers) + 'static,
        {
            fn plugin_id(&self) -> &'static str {
                "freya_winit.modifiers_handler"
            }

            fn on_event(
                &mut self,
                event: &mut crate::plugins::PluginEvent,
                _handle: crate::plugins::PluginHandle,
            ) {
                if let crate::plugins::PluginEvent::ModifiersChanged { window, modifiers } = *event
                {
                    (self.0)(window.id(), modifiers);
                }
            }
        }

        self.with_plugin(ModifiersPlugin(handler))
    }

    /// Register a callback notified of raw relative mouse motion (`DeviceEvent::MouseMotion`)
    /// while a focused window holds OS pointer lock.
    pub fn with_locked_pointer_motion_handler<F>(self, handler: F) -> Self
    where
        F: FnMut(WindowId, (f64, f64), f64) + 'static,
    {
        struct LockedPointerMotionPlugin<F>(F);

        impl<F> FreyaPlugin for LockedPointerMotionPlugin<F>
        where
            F: FnMut(WindowId, (f64, f64), f64) + 'static,
        {
            fn plugin_id(&self) -> &'static str {
                "freya_winit.locked_pointer_motion_handler"
            }

            fn on_event(
                &mut self,
                event: &mut crate::plugins::PluginEvent,
                _handle: crate::plugins::PluginHandle,
            ) {
                if let crate::plugins::PluginEvent::LockedPointerMotion {
                    window,
                    delta,
                    scale_factor,
                } = *event
                {
                    (self.0)(window.id(), delta, scale_factor);
                }
            }
        }

        self.with_plugin(LockedPointerMotionPlugin(handler))
    }

    /// Register a callback notified of mouse button press/release events while a window holds OS pointer lock.
    pub fn with_locked_pointer_mouse_input_handler<F>(self, handler: F) -> Self
    where
        F: FnMut(WindowId, freya_core::events::data::MouseButton, bool) + 'static,
    {
        struct LockedPointerMouseInputPlugin<F>(F);

        impl<F> FreyaPlugin for LockedPointerMouseInputPlugin<F>
        where
            F: FnMut(WindowId, freya_core::events::data::MouseButton, bool) + 'static,
        {
            fn plugin_id(&self) -> &'static str {
                "freya_winit.locked_pointer_mouse_input_handler"
            }

            fn on_event(
                &mut self,
                event: &mut crate::plugins::PluginEvent,
                _handle: crate::plugins::PluginHandle,
            ) {
                if let crate::plugins::PluginEvent::LockedPointerMouseInput {
                    window,
                    button,
                    is_pressed,
                } = *event
                {
                    (self.0)(window.id(), button, is_pressed);
                }
            }
        }

        self.with_plugin(LockedPointerMouseInputPlugin(handler))
    }

    /// Register a callback notified of mouse wheel events while a window holds OS pointer lock.
    pub fn with_locked_pointer_wheel_handler<F>(self, handler: F) -> Self
    where
        F: FnMut(
                WindowId,
                (f64, f64),
                freya_core::events::data::WheelSource,
                freya_core::events::data::TouchPhase,
                f64,
            ) + 'static,
    {
        struct LockedPointerWheelPlugin<F>(F);

        impl<F> FreyaPlugin for LockedPointerWheelPlugin<F>
        where
            F: FnMut(
                    WindowId,
                    (f64, f64),
                    freya_core::events::data::WheelSource,
                    freya_core::events::data::TouchPhase,
                    f64,
                ) + 'static,
        {
            fn plugin_id(&self) -> &'static str {
                "freya_winit.locked_pointer_wheel_handler"
            }

            fn on_event(
                &mut self,
                event: &mut crate::plugins::PluginEvent,
                _handle: crate::plugins::PluginHandle,
            ) {
                if let crate::plugins::PluginEvent::LockedPointerWheel {
                    window,
                    delta,
                    source,
                    phase,
                    scale_factor,
                } = *event
                {
                    (self.0)(window.id(), delta, source, phase, scale_factor);
                }
            }
        }

        self.with_plugin(LockedPointerWheelPlugin(handler))
    }

    /// Embed a font.
    pub fn with_font(
        mut self,
        font_name: impl Into<Cow<'static, str>>,
        font: impl Into<Bytes>,
    ) -> Self {
        self.embedded_fonts.push((font_name.into(), font.into()));
        self
    }

    /// Register a fallback font. Will be used if the default fonts are not available.
    pub fn with_fallback_font(mut self, font_family: impl Into<Cow<'static, str>>) -> Self {
        self.fallback_fonts.push(font_family.into());
        self
    }

    /// Register a default font. Will be used if found.
    pub fn with_default_font(mut self, font_name: impl Into<Cow<'static, str>>) -> Self {
        self.fallback_fonts.insert(0, font_name.into());
        self
    }

    /// Register a value in the [`GlobalContexts`], shared by all the windows.
    ///
    /// ```rust,no_run
    /// # use freya::prelude::*;
    /// #[derive(Clone)]
    /// struct AppName(String);
    ///
    /// fn main() {
    ///     launch(
    ///         LaunchConfig::new()
    ///             .with_global_context(AppName("Freya".to_string()))
    ///             .with_window(WindowConfig::new(app)),
    ///     )
    /// }
    ///
    /// fn app() -> impl IntoElement {
    ///     let app_name = GlobalContexts::get().get_context::<AppName>();
    ///
    ///     label().text(app_name.0)
    /// }
    /// ```
    pub fn with_global_context<T: Clone + 'static>(mut self, value: T) -> Self {
        self.globals.push(Box::new(move |global_contexts| {
            global_contexts.insert_context(value);
        }));
        self
    }

    /// Handle a panic of the app in place of the default message box, which keeps the process, and all it holds on to,
    /// for as long as the box is open. The process exits when the handler returns. Only release builds catch panics.
    pub fn with_panic_handler(mut self, handler: impl FnOnce(String) + 'static) -> Self {
        self.panic_handler = Some(Box::new(handler));
        self
    }

    /// Whether to exit the event loop when all windows are closed. Defaults to `true`.
    /// Set to `false` to keep the event loop alive even when no windows remain.
    pub fn with_exit_on_close(mut self, exit_on_close: bool) -> Self {
        self.exit_on_close = exit_on_close;
        self
    }

    /// Register an async task that starts on the app launch.
    ///
    /// ```rust,no_run
    /// # use freya::prelude::*;
    /// let config = LaunchConfig::new().with_task(|proxy| async move {
    ///     let _ = proxy
    ///         .post_callback(|renderer| renderer.launch_window(WindowConfig::new(|| "Hello!")))
    ///         .await;
    /// });
    /// ```
    pub fn with_task<F, Fut>(mut self, task: F) -> Self
    where
        F: FnOnce(LaunchProxy) -> Fut + 'static,
        Fut: Future<Output = ()> + 'static,
    {
        self.tasks
            .push(Box::new(move |proxy| Box::pin(task(proxy))));
        self
    }

    /// Provide a custom winit [EventLoop](winit::event_loop::EventLoop) to use instead of the default one.
    /// This allows configuring platform-specific options on the event loop builder before passing it.
    pub fn with_event_loop(
        mut self,
        event_loop: winit::event_loop::EventLoop<crate::renderer::NativeEvent>,
    ) -> Self {
        self.event_loop = Some(event_loop);
        self
    }

    /// Set the Skia GPU resource cache limit applied to every window. Defaults to [`GpuResourceCacheLimit::Normal`].
    pub fn with_gpu_resource_cache_limit(
        mut self,
        gpu_resource_cache_limit: impl Into<GpuResourceCacheLimit>,
    ) -> Self {
        self.gpu_resource_cache_limit = gpu_resource_cache_limit.into().bytes();
        self
    }
}
