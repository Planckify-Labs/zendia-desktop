use std::{
    borrow::Cow,
    fmt,
    rc::Rc,
    time::{Duration, Instant},
};

#[cfg(feature = "accessibility")]
use accesskit_winit::WindowEvent as AccessibilityWindowEvent;
use freya_components::cache::AssetCacher;
use freya_core::{integration::*, metrics::Metrics, prelude::GlobalTasks};
use freya_engine::prelude::{FontCollection, FontMgr, SkData, TypefaceFontProvider, register_font_typeface};
use rustc_hash::FxHashMap;
use torin::prelude::CursorPoint;
#[cfg(feature = "tray")]
use tray_icon::TrayIcon;
use winit::{
    application::ApplicationHandler,
    event::{ElementState, Ime, MouseScrollDelta, Touch, TouchPhase, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy},
    window::{Theme, WindowId},
};

#[cfg(feature = "accessibility")]
use crate::integration::is_ime_role;
use crate::{
    accessibility::AccessibilityTask,
    config::{CloseDecision, WindowConfig},
    drivers::{GraphicsContext, GraphicsDriver},
    plugins::{PluginEvent, PluginHandle, PluginsManager},
    window::{AppWindow, input_coalesce_interval},
    winit_mappings::{self, map_winit_mouse_button, map_winit_touch_force, map_winit_touch_phase},
};

/// How long a window whose frame was skipped waits before it tries again, so that other windows and events get a turn.
/// Kept at 2 ms so 120/144/165/240 Hz displays recover on the very next refresh interval instead of dropping an extra frame.
const SKIPPED_FRAME_RETRY: Duration = Duration::from_millis(2);

/// How far apart the frames of a window in the taskbar are. They are laid out, so that web pages and animations go on,
/// but not drawn, and no display sets their pace.
const UNSEEN_FRAME_INTERVAL: Duration = Duration::from_millis(250);
/// Interval between periodic Skia deferred GPU cache cleanups during active rendering.
const GPU_DEFERRED_CLEANUP_INTERVAL: Duration = Duration::from_secs(2);
/// Idle duration after the last present before purging unlocked Skia GPU resources.
const GPU_IDLE_PURGE_DELAY: Duration = Duration::from_secs(5);
/// Upper bound on continuous sparse presents (e.g. a blinking text caret) before purging unlocked
/// scratch GPU resources so idle cache reclamation is never starved indefinitely.
const GPU_MAX_UNPURGED_SPAN: Duration = Duration::from_secs(30);

pub struct WinitRenderer {
    pub windows_configs: Vec<WindowConfig>,
    #[cfg(feature = "tray")]
    pub(crate) tray: (
        Option<crate::config::TrayIconGetter>,
        Option<crate::config::TrayHandler>,
    ),
    #[cfg(feature = "tray")]
    pub(crate) tray_icon: Option<TrayIcon>,
    pub resumed: bool,
    pub windows: FxHashMap<WindowId, AppWindow>,
    pub global_contexts: GlobalContexts,
    pub proxy: EventLoopProxy<NativeEvent>,
    pub plugins: PluginsManager,
    pub fallback_fonts: Vec<Cow<'static, str>>,
    pub font_provider: TypefaceFontProvider,
    pub font_manager: FontMgr,
    pub font_collection: FontCollection,
    pub exit_on_close: bool,
    pub gpu_resource_cache_limit: usize,
    pub graphics_context: GraphicsContext,
    #[cfg(target_os = "linux")]
    pub(crate) wayland_dnd: Option<crate::wayland_dnd::WaylandDndHandle>,
    #[cfg(target_os = "linux")]
    pub(crate) x11_dnd: Option<crate::x11_dnd::X11DndManager>,
    pub(crate) active_outgoing_drag_window: Option<WindowId>,
    pub(crate) pointer_locked_window: Option<WindowId>,
    /// Adaptive backoff (4 -> 8 ms) when polling in-flight GPU fences in `about_to_wait`.
    pub(crate) fence_poll_backoff_ms: u64,
    /// Set when `winit` delivered a non-redraw OS window/device event on this turn, so `about_to_wait`
    /// only wakes `freya-wayland-data-device` when `winit` may have drained the shared Wayland socket
    /// (avoiding ~13.5 spurious wakeups/sec during idle caret blinks).
    #[cfg(target_os = "linux")]
    pub(crate) saw_os_window_event: bool,
}

impl WinitRenderer {
    /// Flushes any accumulated raw pointer-lock mouse motion for `app` immediately (called before
    /// button/wheel/key events, before unlock, and at the end of every OS event batch in `about_to_wait`).
    #[inline]
    fn flush_pending_locked_motion(
        app: &mut AppWindow,
        plugins: &mut PluginsManager,
        proxy: &EventLoopProxy<NativeEvent>,
    ) {
        let (dx, dy) = app.pending_locked_motion;
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        app.pending_locked_motion = (0.0, 0.0);
        let scale_factor = app.effective_scale_factor().max(0.1);
        plugins.send(
            PluginEvent::LockedPointerMotion {
                window: &app.window,
                delta: (dx, dy),
                scale_factor,
            },
            PluginHandle::new(proxy),
        );
    }
    /// Dispatches a real or test-hook-injected [`Ime`] event either to the focused web page
    /// (when `app.page_ime` is enabled) or to Freya's native editable widget pipeline.
    fn dispatch_ime_event(
        app: &mut AppWindow,
        window_id: WindowId,
        ime: Ime,
        plugins: &mut PluginsManager,
        proxy: &EventLoopProxy<NativeEvent>,
    ) {
        if app.page_ime.is_some_and(|ov| ov.enabled) {
            plugins.send(
                PluginEvent::Ime {
                    window: &app.window,
                    event: crate::page_ime::PageImeEvent::from_winit(window_id, ime),
                },
                PluginHandle::new(proxy),
            );
            return;
        }
        match ime {
            Ime::Commit(text) => {
                app.queue_platform_events(vec![PlatformEvent::Keyboard {
                    name: KeyboardEventName::KeyDown,
                    key: keyboard_types::Key::Character(text),
                    code: keyboard_types::Code::Unidentified,
                    modifiers: winit_mappings::map_winit_modifiers(app.modifiers_state),
                }]);
            }
            Ime::Preedit(text, pos) => {
                app.queue_platform_events(vec![PlatformEvent::ImePreedit {
                    name: ImeEventName::Preedit,
                    text,
                    cursor: pos,
                }]);
            }
            Ime::Enabled | Ime::Disabled => {}
        }
    }

    /// Notify plugins whenever the window's monitor ID or refresh rate changed.
    fn emit_display_metadata_if_changed(
        app: &mut AppWindow,
        plugins: &mut PluginsManager,
        proxy: &EventLoopProxy<NativeEvent>,
    ) {
        if let Some((display_id, refresh_rate_fps)) = app.sync_display_metadata() {
            plugins.send(
                PluginEvent::DisplayMetadataChanged {
                    window: &app.window,
                    display_id,
                    refresh_rate_fps,
                },
                PluginHandle::new(proxy),
            );
        }
    }

    /// Processes buffered input when its deadline is due and requests redraws for UI changes.
    fn process_pending_events(&mut self) {
        let now = Instant::now();
        for app in self.windows.values_mut() {
            let immediate = std::mem::take(&mut app.immediate_events_pending);
            if !immediate && !app.event_buffer.deadline().is_some_and(|deadline| deadline <= now) {
                continue;
            }
            app.event_buffer.interval = input_coalesce_interval(&app.window);
            if app.process_buffered_events(
                &mut self.font_collection,
                &self.font_manager,
                &self.fallback_fonts,
                &mut self.plugins,
                PluginHandle::new(&self.proxy),
            ) {
                app.window.request_redraw();
            }
        }
    }
}

impl Drop for WinitRenderer {
    fn drop(&mut self) {
        let tasks = self.global_contexts.get_context::<GlobalTasks>();
        tasks.clear();
        for window_id in self.windows.keys() {
            Platform::get().unregister_window(*window_id);
        }
        self.windows.clear();
        // Cancel cleanup tasks spawned during window teardown.
        tasks.clear();
        self.global_contexts.unregister();
    }
}

pub struct RendererContext<'a> {
    pub windows: &'a mut FxHashMap<WindowId, AppWindow>,
    pub global_contexts: &'a GlobalContexts,
    pub proxy: &'a mut EventLoopProxy<NativeEvent>,
    pub plugins: &'a mut PluginsManager,
    pub fallback_fonts: &'a mut Vec<Cow<'static, str>>,
    pub font_manager: &'a mut FontMgr,
    pub font_collection: &'a mut FontCollection,
    pub active_event_loop: &'a ActiveEventLoop,
    pub gpu_resource_cache_limit: usize,
    pub graphics_context: &'a mut GraphicsContext,
    #[cfg(target_os = "linux")]
    pub(crate) x11_dnd: Option<&'a crate::x11_dnd::X11DndManager>,
}

impl RendererContext<'_> {
    pub fn launch_window(&mut self, window_config: WindowConfig) -> WindowId {
        let app_window = AppWindow::new(
            window_config,
            self.active_event_loop,
            self.proxy,
            self.plugins,
            self.font_collection,
            self.font_manager,
            self.fallback_fonts,
            self.gpu_resource_cache_limit,
            self.graphics_context,
        );

        let window_id = app_window.window.id();
        #[cfg(target_os = "linux")]
        if let Some(x11_dnd) = self.x11_dnd
            && let Some(x11_win) = x11_window_id(&app_window.window)
        {
            x11_dnd.register_window(window_id, x11_win);
        }
        #[cfg(target_os = "windows")]
        crate::windows_dnd::register_windows_drop_target(&app_window.window, self.proxy.clone());

        self.proxy
            .send_event(NativeEvent::Window(NativeWindowEvent {
                window_id,
                action: NativeWindowEventAction::PollRunner,
            }))
            .ok();

        self.windows.insert(window_id, app_window);

        window_id
    }

    pub fn windows(&self) -> &FxHashMap<WindowId, AppWindow> {
        self.windows
    }

    pub fn windows_mut(&mut self) -> &mut FxHashMap<WindowId, AppWindow> {
        self.windows
    }

    pub fn exit(&mut self) {
        self.active_event_loop.exit();
    }
}

#[derive(Debug)]
pub enum NativeWindowEventAction {
    PollRunner,

    #[cfg(feature = "accessibility")]
    Accessibility(AccessibilityWindowEvent),

    PlatformEvent(PlatformEvent),

    User(UserEvent),
}

/// Proxy wrapper provided to launch tasks so they can post callbacks executed inside the renderer.
#[derive(Clone)]
pub struct LaunchProxy(pub EventLoopProxy<NativeEvent>);

impl LaunchProxy {
    /// Queue a callback to be run on the renderer thread with access to a [`RendererContext`].
    ///
    /// The call dispatches an event to the winit event loop and returns right away. The
    /// callback runs later, when the event loop picks it up. Its return value is delivered
    /// through the returned oneshot [`Receiver`](futures_channel::oneshot::Receiver), which
    /// can be `.await`ed or dropped.
    ///
    /// The callback runs outside a window context. Use explicit window IDs for window APIs.
    pub fn post_callback<F, T: 'static>(&self, f: F) -> futures_channel::oneshot::Receiver<T>
    where
        F: FnOnce(&mut RendererContext) -> T + 'static,
    {
        let (tx, rx) = futures_channel::oneshot::channel::<T>();
        let cb = Box::new(move |ctx: &mut RendererContext| {
            let res = (f)(ctx);
            let _ = tx.send(res);
        });
        let _ = self
            .0
            .send_event(NativeEvent::Generic(NativeGenericEvent::User(GlobalUserEvent::Erased(
                SingleThreadErasedEvent(Box::new(NativePlatformErasedEventAction::RendererCallback(cb))),
            ))));
        rx
    }
}

pub type RendererCallback = Box<dyn FnOnce(&mut RendererContext) + 'static>;

pub enum NativePlatformErasedEventAction {
    LaunchWindow {
        window_config: Box<WindowConfig>,
        ack: futures_channel::oneshot::Sender<WindowId>,
    },
    CloseWindow(WindowId),
    RendererCallback(RendererCallback),
    StartExternalDrag {
        window_id: WindowId,
        payload: crate::dnd::OutgoingDragPayload,
    },
    UpdateExternalDragPointer {
        window_id: WindowId,
        logical_x: f64,
        logical_y: f64,
    },
    FinishExternalDrag {
        window_id: WindowId,
        cancel: bool,
    },
    RequestActivationToken {
        window_id: WindowId,
        answer: std::sync::mpsc::Sender<String>,
    },
    ActivateWindow {
        window_id: WindowId,
        token: Option<String>,
    },
    SetPageIme {
        window_id: WindowId,
        state: Option<crate::page_ime::PageImeOverride>,
    },
    SetPageAccessibilityTree {
        window_id: WindowId,
        host_a11y_id: AccessibilityId,
        subtree: Option<crate::page_a11y::PageA11ySubtree>,
    },
    SetPageAccessibilityFocus {
        window_id: WindowId,
        host_a11y_id: AccessibilityId,
        focused_id: Option<accesskit::NodeId>,
    },
    SetPageCursor {
        window_id: WindowId,
        host_a11y_id: AccessibilityId,
        cursor: Option<freya_core::prelude::CursorIcon>,
    },
    SetPointerLock {
        window_id: WindowId,
        locked: bool,
    },
}

#[derive(Debug)]
pub struct NativeWindowEvent {
    pub window_id: WindowId,
    pub action: NativeWindowEventAction,
}

pub enum NativeGenericEvent {
    PollFutures,
    User(GlobalUserEvent),
}

impl fmt::Debug for NativeGenericEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NativeGenericEvent::PollFutures => f.write_str("PollFutures"),
            NativeGenericEvent::User(event) => f.debug_tuple("User").field(event).finish(),
        }
    }
}

/// # Safety
/// The values are never sent, received or accessed by other threads other than the main thread.
/// This is needed to send `Rc<T>` and other non-Send and non-Sync values.
unsafe impl Send for NativeGenericEvent {}
unsafe impl Sync for NativeGenericEvent {}

#[derive(Debug)]
pub enum NativeEvent {
    Window(NativeWindowEvent),
    #[cfg(feature = "tray")]
    Tray(crate::tray_icon::TrayEvent),
    Generic(NativeGenericEvent),
    Preferences(mundy::Preferences),
    #[cfg(target_os = "linux")]
    WaylandDnd(crate::wayland_dnd::WaylandDndEvent),
    #[cfg(target_os = "linux")]
    WaylandPinch(crate::wayland_dnd::WaylandPinchEvent),
    #[cfg(target_os = "linux")]
    X11Dnd(crate::x11_dnd::X11DndEvent),
    #[cfg(target_os = "windows")]
    WindowsDnd(crate::windows_dnd::WindowsDndEvent),
    OutgoingDragStatus(crate::dnd::OutgoingDragStatus),
    VerticalSwipeGesture {
        window_id: WindowId,
        direction_up: bool,
    },
    InjectIme(Ime),
}

#[cfg(target_os = "linux")]
fn x11_window_id(window: &winit::window::Window) -> Option<u32> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = window.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Xlib(h) => Some(h.window as u32),
        RawWindowHandle::Xcb(h) => Some(h.window.get()),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
fn wayland_surface_ptr(window: &winit::window::Window) -> Option<usize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = window.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Wayland(h) => Some(h.surface.as_ptr() as usize),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
impl WinitRenderer {
    fn window_id_for_wayland_surface(&self, surface_ptr: usize) -> Option<WindowId> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        for (&wid, app) in &self.windows {
            if let Ok(handle) = app.window.window_handle()
                && let RawWindowHandle::Wayland(wl) = handle.as_raw()
                && wl.surface.as_ptr() as usize == surface_ptr
            {
                return Some(wid);
            }
        }
        if self.windows.len() == 1 {
            return self.windows.keys().next().copied();
        }
        self.windows
            .iter()
            .find(|(_, app)| app.window.has_focus())
            .map(|(&wid, _)| wid)
    }
}

#[cfg(feature = "accessibility")]
impl From<accesskit_winit::Event> for NativeEvent {
    fn from(event: accesskit_winit::Event) -> Self {
        NativeEvent::Window(NativeWindowEvent {
            window_id: event.window_id,
            action: NativeWindowEventAction::Accessibility(event.window_event),
        })
    }
}

thread_local! {
    static IN_POLL_FUTURES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static PENDING_IMMEDIATE_REDRAWS: std::cell::RefCell<Vec<WindowId>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Requests a redraw directly within the active `PollFutures` turn (avoiding an extra `EventLoopProxy`
/// round-trip for incoming page frames). Returns `true` if queued for immediate dispatch.
pub(crate) fn try_request_redraw_immediate(window_id: WindowId) -> bool {
    if !IN_POLL_FUTURES.with(|flag| flag.get()) {
        return false;
    }
    PENDING_IMMEDIATE_REDRAWS.with(|pending| {
        let mut list = pending.borrow_mut();
        if !list.contains(&window_id) {
            list.push(window_id);
        }
    });
    true
}

impl ApplicationHandler<NativeEvent> for WinitRenderer {
    fn resumed(&mut self, active_event_loop: &winit::event_loop::ActiveEventLoop) {
        if !self.resumed {
            #[cfg(feature = "tray")]
            {
                if let Some(tray_icon) = self.tray.0.take() {
                    self.tray_icon = Some((tray_icon)());
                }

                #[cfg(target_os = "macos")]
                {
                    use objc2_core_foundation::CFRunLoop;

                    let rl = CFRunLoop::main().expect("Failed to run CFRunLoop");
                    CFRunLoop::wake_up(&rl);
                }
            }

            for window_config in self.windows_configs.drain(..) {
                let app_window = AppWindow::new(
                    window_config,
                    active_event_loop,
                    &self.proxy,
                    &mut self.plugins,
                    &mut self.font_collection,
                    &self.font_manager,
                    &self.fallback_fonts,
                    self.gpu_resource_cache_limit,
                    &mut self.graphics_context,
                );

                let wid = app_window.window.id();
                if let Some((display_id, millihertz)) = app_window.display_metadata {
                    self.plugins.send(
                        PluginEvent::DisplayMetadataChanged {
                            window: &app_window.window,
                            display_id,
                            refresh_rate_fps: millihertz as f64 / 1000.0,
                        },
                        PluginHandle::new(&self.proxy),
                    );
                }
                #[cfg(target_os = "linux")]
                if let Some(x11_dnd) = &self.x11_dnd
                    && let Some(x11_win) = x11_window_id(&app_window.window)
                {
                    x11_dnd.register_window(wid, x11_win);
                }
                #[cfg(target_os = "windows")]
                crate::windows_dnd::register_windows_drop_target(&app_window.window, self.proxy.clone());
                self.proxy
                    .send_event(NativeEvent::Window(NativeWindowEvent {
                        window_id: wid,
                        action: NativeWindowEventAction::PollRunner,
                    }))
                    .ok();

                self.windows.insert(wid, app_window);
            }
            self.resumed = true;

            // Start the Wayland clipboard/DnD worker only after initial window creation so it never contends on the
            // shared wl_display socket with winit/Vulkan during Frame 1 startup.
            #[cfg(target_os = "linux")]
            if let Some(wl_dnd) = &self.wayland_dnd {
                wl_dnd.ensure_started();
            }

            subscribe_preferences(self.proxy.clone());

            let _ = self
                .proxy
                .send_event(NativeEvent::Generic(NativeGenericEvent::PollFutures));
        } else {
            // [Android] Recreate the GraphicsDriver when the app gets brought into the foreground after being suspended,
            // so we don't end up with a completely black surface with broken rendering.
            let old_windows: Vec<_> = self.windows.drain().collect();
            for (old_id, mut app_window) in old_windows {
                let (new_driver, new_window) = GraphicsDriver::new(
                    active_event_loop,
                    app_window.window_attributes.clone(),
                    self.gpu_resource_cache_limit,
                    app_window.renderer,
                    &mut self.graphics_context,
                );

                let new_id = new_window.id();
                Platform::get().unregister_window(old_id);
                app_window.platform.id = new_id.into();
                app_window.platform.sender = Rc::new({
                    let proxy = self.proxy.clone();
                    move |event| {
                        let _ = proxy.send_event(NativeEvent::Window(NativeWindowEvent {
                            window_id: new_id,
                            action: NativeWindowEventAction::User(event),
                        }));
                    }
                });
                app_window
                    .runner
                    .provide_root_context(|| CurrentWindowId(app_window.platform.id));
                Platform::get().register_window(app_window.platform.clone());
                app_window.driver = new_driver;
                app_window.window = new_window;
                app_window.process_layout_on_next_render = true;
                app_window.tree.layout.reset();

                self.windows.insert(new_id, app_window);

                self.proxy
                    .send_event(NativeEvent::Window(NativeWindowEvent {
                        window_id: new_id,
                        action: NativeWindowEventAction::PollRunner,
                    }))
                    .ok();
            }
        }
    }

    fn user_event(&mut self, active_event_loop: &winit::event_loop::ActiveEventLoop, event: NativeEvent) {
        match event {
            NativeEvent::Generic(NativeGenericEvent::PollFutures) => {
                IN_POLL_FUTURES.with(|flag| flag.set(true));
                GlobalTasks::get().poll();
                IN_POLL_FUTURES.with(|flag| flag.set(false));
                PENDING_IMMEDIATE_REDRAWS.with(|pending| {
                    for window_id in pending.borrow_mut().drain(..) {
                        if let Some(app) = self.windows.get(&window_id) {
                            app.window.request_redraw();
                        }
                    }
                });
            }
            NativeEvent::Preferences(prefs) => {
                crate::window::update_cached_preferences(prefs);
                for app in self.windows.values_mut() {
                    app.platform.accent_color.set_if_modified(prefs.accent_color);
                }
            }
            #[cfg(feature = "tray")]
            NativeEvent::Tray(event) => {
                let renderer_context = RendererContext {
                    fallback_fonts: &mut self.fallback_fonts,
                    active_event_loop,
                    windows: &mut self.windows,
                    global_contexts: &self.global_contexts,
                    proxy: &mut self.proxy,
                    plugins: &mut self.plugins,
                    font_manager: &mut self.font_manager,
                    font_collection: &mut self.font_collection,
                    gpu_resource_cache_limit: self.gpu_resource_cache_limit,
                    graphics_context: &mut self.graphics_context,
                    #[cfg(target_os = "linux")]
                    x11_dnd: self.x11_dnd.as_ref(),
                };
                if let Some(tray_handler) = &mut self.tray.1 {
                    (tray_handler)(event, renderer_context);
                }
            }
            NativeEvent::Generic(NativeGenericEvent::User(GlobalUserEvent::LoadFont { font_name, font_data })) => {
                let Some(typeface) = FontMgr::custom_empty()
                    .unwrap_or_default()
                    .new_from_data(SkData::new_copy(&font_data), None)
                else {
                    tracing::error!("Failed to load font {font_name}.");
                    return;
                };

                register_font_typeface(&mut self.font_provider, font_name.as_ref(), typeface);
                self.font_collection.clear_caches();

                for app in self.windows.values_mut() {
                    app.process_layout_on_next_render = true;
                    app.tree.layout.reset();
                    app.tree.text_cache.reset();
                    app.window.request_redraw();
                }
            }
            NativeEvent::Generic(NativeGenericEvent::User(event)) => match event {
                GlobalUserEvent::OpenUrl(url) => {
                    if let Err(error) = open::that(&url) {
                        tracing::error!(%error, %url, "Failed to open URL");
                    }
                }
                GlobalUserEvent::Exit => active_event_loop.exit(),
                GlobalUserEvent::LoadFont { .. } => unreachable!(),
                GlobalUserEvent::Erased(data) => {
                    let action = data
                        .0
                        .downcast::<NativePlatformErasedEventAction>()
                        .expect("Expected NativePlatformErasedEventAction");
                    match *action {
                        NativePlatformErasedEventAction::LaunchWindow { window_config, ack } => {
                            let app_window = AppWindow::new(
                                *window_config,
                                active_event_loop,
                                &self.proxy,
                                &mut self.plugins,
                                &mut self.font_collection,
                                &self.font_manager,
                                &self.fallback_fonts,
                                self.gpu_resource_cache_limit,
                                &mut self.graphics_context,
                            );
                            let window_id = app_window.window.id();
                            if let Some((display_id, millihertz)) = app_window.display_metadata {
                                self.plugins.send(
                                    PluginEvent::DisplayMetadataChanged {
                                        window: &app_window.window,
                                        display_id,
                                        refresh_rate_fps: millihertz as f64 / 1000.0,
                                    },
                                    PluginHandle::new(&self.proxy),
                                );
                            }
                            #[cfg(target_os = "linux")]
                            if let Some(x11_dnd) = &self.x11_dnd
                                && let Some(x11_win) = x11_window_id(&app_window.window)
                            {
                                x11_dnd.register_window(window_id, x11_win);
                            }
                            #[cfg(target_os = "windows")]
                            crate::windows_dnd::register_windows_drop_target(&app_window.window, self.proxy.clone());
                            let _ = self.proxy.send_event(NativeEvent::Window(NativeWindowEvent {
                                window_id,
                                action: NativeWindowEventAction::PollRunner,
                            }));
                            self.windows.insert(window_id, app_window);
                            let _ = ack.send(window_id);
                        }
                        NativePlatformErasedEventAction::CloseWindow(window_id) => {
                            #[cfg(target_os = "linux")]
                            if let Some(x11_dnd) = &self.x11_dnd {
                                x11_dnd.unregister_window(window_id);
                            }
                            Platform::get().unregister_window(window_id);
                            if let Some(app) = self.windows.remove(&window_id) {
                                #[cfg(target_os = "linux")]
                                if let Some(wl_dnd) = &self.wayland_dnd
                                    && let Some(surface_ptr) = wayland_surface_ptr(&app.window)
                                {
                                    wl_dnd.surface_closed(surface_ptr);
                                }
                                if self.pointer_locked_window == Some(window_id) {
                                    self.pointer_locked_window = None;
                                }
                                #[cfg(target_os = "windows")]
                                {
                                    // It is gone at once, however long the rest takes.
                                    app.window.set_visible(false);
                                    crate::windows_dnd::unregister_windows_drop_target(&app.window);
                                }
                                self.plugins.send(
                                    PluginEvent::WindowClosed {
                                        window: &app.window,
                                        tree: &app.tree,
                                    },
                                    PluginHandle::new(&self.proxy),
                                );
                            }
                            #[cfg(feature = "tray")]
                            let has_tray = self.tray.1.is_some();
                            #[cfg(not(feature = "tray"))]
                            let has_tray = false;
                            if self.windows.is_empty() && !has_tray && self.exit_on_close {
                                active_event_loop.exit();
                            }
                        }
                        NativePlatformErasedEventAction::RendererCallback(callback) => {
                            let mut renderer_context = RendererContext {
                                fallback_fonts: &mut self.fallback_fonts,
                                active_event_loop,
                                windows: &mut self.windows,
                                proxy: &mut self.proxy,
                                plugins: &mut self.plugins,
                                font_manager: &mut self.font_manager,
                                font_collection: &mut self.font_collection,
                                gpu_resource_cache_limit: self.gpu_resource_cache_limit,
                                graphics_context: &mut self.graphics_context,
                                global_contexts: &self.global_contexts,
                                #[cfg(target_os = "linux")]
                                x11_dnd: self.x11_dnd.as_ref(),
                            };
                            callback(&mut renderer_context);
                        }
                        NativePlatformErasedEventAction::StartExternalDrag { window_id, payload } => {
                            #[cfg(target_os = "linux")]
                            if let Some(app) = self.windows.get(&window_id) {
                                if let Some(x11_dnd) = &self.x11_dnd
                                    && let Some(x11_win) = x11_window_id(&app.window)
                                {
                                    self.active_outgoing_drag_window = Some(window_id);
                                    x11_dnd.start_drag(window_id, x11_win, payload);
                                } else if let Some(wl_dnd) = &self.wayland_dnd
                                    && let Some(surface_ptr) = wayland_surface_ptr(&app.window)
                                {
                                    self.active_outgoing_drag_window = Some(window_id);
                                    wl_dnd.start_drag(window_id, surface_ptr, payload);
                                }
                            }
                            #[cfg(target_os = "macos")]
                            if let Some(app) = self.windows.get(&window_id) {
                                if crate::macos_dnd::start_macos_drag(window_id, &app.window, &payload, &self.proxy) {
                                    self.active_outgoing_drag_window = Some(window_id);
                                }
                            }
                            #[cfg(target_os = "windows")]
                            if self.windows.contains_key(&window_id) {
                                if crate::windows_dnd::start_windows_drag(window_id, &payload, &self.proxy) {
                                    self.active_outgoing_drag_window = Some(window_id);
                                }
                            }
                            #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
                            let _ = (window_id, payload);
                        }
                        NativePlatformErasedEventAction::UpdateExternalDragPointer {
                            window_id,
                            logical_x,
                            logical_y,
                        } => {
                            #[cfg(target_os = "linux")]
                            if let Some(x11_dnd) = &self.x11_dnd
                                && let Some(app) = self.windows.get(&window_id)
                                && let Some(x11_win) = x11_window_id(&app.window)
                            {
                                let scale = app.effective_scale_factor().max(0.1);
                                x11_dnd.update_drag_pointer(x11_win, logical_x * scale, logical_y * scale);
                            }
                            #[cfg(not(target_os = "linux"))]
                            let _ = (window_id, logical_x, logical_y);
                        }
                        NativePlatformErasedEventAction::FinishExternalDrag { window_id, cancel } => {
                            if self.active_outgoing_drag_window == Some(window_id) {
                                self.active_outgoing_drag_window = None;
                            }
                            #[cfg(target_os = "linux")]
                            if let Some(app) = self.windows.get(&window_id) {
                                if let Some(x11_dnd) = &self.x11_dnd
                                    && let Some(x11_win) = x11_window_id(&app.window)
                                {
                                    x11_dnd.finish_drag(x11_win, Some((app.position.x, app.position.y)), cancel);
                                } else if let Some(wl_dnd) = &self.wayland_dnd
                                    && cancel
                                {
                                    wl_dnd.cancel_drag(window_id);
                                }
                            }
                            #[cfg(not(target_os = "linux"))]
                            let _ = (window_id, cancel);
                        }
                        NativePlatformErasedEventAction::RequestActivationToken { window_id, answer } => {
                            #[cfg(target_os = "linux")]
                            if let Some(app) = self.windows.get(&window_id)
                                && let Some(wayland) = &self.wayland_dnd
                                && let Some(surface_ptr) = wayland_surface_ptr(&app.window)
                            {
                                wayland.request_activation_token(surface_ptr, answer);
                            }
                            #[cfg(not(target_os = "linux"))]
                            let _ = (window_id, answer);
                        }
                        NativePlatformErasedEventAction::ActivateWindow { window_id, token } => {
                            if let Some(app) = self.windows.get(&window_id) {
                                app.window.set_minimized(false);
                                // NB: This does nothing on Wayland.
                                app.window.focus_window();
                                #[cfg(target_os = "linux")]
                                if let Some(wayland) = &self.wayland_dnd
                                    && let Some(surface_ptr) = wayland_surface_ptr(&app.window)
                                {
                                    wayland.activate(surface_ptr, token);
                                }
                                #[cfg(not(target_os = "linux"))]
                                let _ = token;
                            }
                        }
                        NativePlatformErasedEventAction::SetPageIme { window_id, state } => {
                            if let Some(app) = self.windows.get_mut(&window_id)
                                && app.page_ime != state
                            {
                                app.page_ime = state;
                                app.apply_ime_state();
                            }
                        }
                        NativePlatformErasedEventAction::SetPageAccessibilityTree {
                            window_id,
                            host_a11y_id,
                            subtree,
                        } => {
                            if let Some(app) = self.windows.get_mut(&window_id) {
                                app.page_a11y.set_subtree(host_a11y_id, subtree);
                                app.flush_page_a11y_if_active();
                            }
                        }
                        NativePlatformErasedEventAction::SetPageAccessibilityFocus {
                            window_id,
                            host_a11y_id,
                            focused_id,
                        } => {
                            if let Some(app) = self.windows.get_mut(&window_id)
                                && app.page_a11y.set_focus(host_a11y_id, focused_id)
                            {
                                app.flush_page_a11y_if_active();
                            }
                        }
                        NativePlatformErasedEventAction::SetPageCursor {
                            window_id,
                            host_a11y_id,
                            cursor,
                        } => {
                            if let Some(app) = self.windows.get_mut(&window_id) {
                                let changed = match cursor {
                                    Some(icon) => app.page_cursors.insert(host_a11y_id, icon) != Some(icon),
                                    None => app.page_cursors.remove(&host_a11y_id).is_some(),
                                };
                                if changed {
                                    app.update_cursor_icon();
                                }
                            }
                        }
                        NativePlatformErasedEventAction::SetPointerLock { window_id, locked } => {
                            if let Some(app) = self.windows.get_mut(&window_id) {
                                if !locked {
                                    Self::flush_pending_locked_motion(app, &mut self.plugins, &self.proxy);
                                }
                                app.set_pointer_locked(locked);
                                if locked {
                                    self.pointer_locked_window = Some(window_id);
                                } else if self.pointer_locked_window == Some(window_id) {
                                    self.pointer_locked_window = None;
                                }
                            }
                        }
                    }
                }
            },
            NativeEvent::Window(NativeWindowEvent { action, window_id }) => {
                if let Some(app) = &mut self.windows.get_mut(&window_id) {
                    match action {
                        NativeWindowEventAction::PollRunner => {
                            let dirty = app.poll_runner(&mut self.plugins, PluginHandle::new(&self.proxy));
                            // NB: Windows asks no hidden window to draw; render Frame 1 synchronously before showing
                            //     rather than requesting an extra redundant redraw first.
                            #[cfg(target_os = "windows")]
                            if app.unshown_backdrop.is_some() {
                                self.window_event(active_event_loop, window_id, WindowEvent::RedrawRequested);
                                if let Some(app) = self.windows.get_mut(&window_id) {
                                    app.show();
                                }
                            } else if dirty {
                                app.window.request_redraw();
                            }
                            #[cfg(not(target_os = "windows"))]
                            if dirty {
                                app.window.request_redraw();
                            }
                        }
                        #[cfg(feature = "accessibility")]
                        NativeWindowEventAction::Accessibility(
                            accesskit_winit::WindowEvent::AccessibilityDeactivated,
                        ) => {
                            app.screen_reader.set(false);
                            self.plugins.send(
                                PluginEvent::AccessibilityDeactivated { window: &app.window },
                                PluginHandle::new(&self.proxy),
                            );
                        }
                        #[cfg(feature = "accessibility")]
                        NativeWindowEventAction::Accessibility(accesskit_winit::WindowEvent::ActionRequested(
                            request,
                        )) => {
                            if let Some((view_id, engine_node_id)) = app.page_a11y.resolve_action(request.target_node) {
                                self.plugins.send(
                                    PluginEvent::PageAccessibilityAction {
                                        window: &app.window,
                                        event: crate::page_a11y::PageA11yActionEvent {
                                            window_id,
                                            view_id,
                                            engine_node_id,
                                            request,
                                        },
                                    },
                                    PluginHandle::new(&self.proxy),
                                );
                            } else if app
                                .accessibility
                                .handle_action(request, &mut app.tree, &app.events_sender)
                            {
                                app.accessibility_tasks_for_next_render |=
                                    AccessibilityTask::ProcessUpdate { mode: None };
                                app.window.request_redraw();
                            }
                        }
                        #[cfg(feature = "accessibility")]
                        NativeWindowEventAction::Accessibility(accesskit_winit::WindowEvent::InitialTreeRequested) => {
                            app.accessibility_tasks_for_next_render = AccessibilityTask::Init;
                            self.plugins.send(
                                PluginEvent::AccessibilityActivated { window: &app.window },
                                PluginHandle::new(&self.proxy),
                            );
                            app.window.request_redraw();
                        }
                        NativeWindowEventAction::User(user_event) => match user_event {
                            UserEvent::RequestRedraw => {
                                app.window.request_redraw();
                            }
                            UserEvent::FocusAccessibilityNode(strategy) => {
                                if let AccessibilityFocusStrategy::Node(id) = &strategy
                                    && *app.platform.focused_accessibility_id.peek() == *id
                                    && app.accessibility.focused_node_id().is_some()
                                {
                                    return;
                                }
                                let task = match strategy {
                                    AccessibilityFocusStrategy::Backward(_)
                                    | AccessibilityFocusStrategy::Forward(_) => AccessibilityTask::ProcessUpdate {
                                        mode: Some(NavigationMode::Keyboard),
                                    },
                                    _ => AccessibilityTask::ProcessUpdate { mode: None },
                                };
                                if let AccessibilityFocusStrategy::Node(id) = &strategy {
                                    app.platform.focused_accessibility_id.set_if_modified(*id);
                                }
                                app.tree.accessibility_diff.request_focus(strategy);
                                app.accessibility_tasks_for_next_render |= task;
                                app.window.request_redraw();
                            }
                            UserEvent::SetCustomScaleFactor(custom_scale_factor) => {
                                app.set_custom_scale_factor(custom_scale_factor);
                            }
                        },
                        NativeWindowEventAction::PlatformEvent(platform_event) => {
                            app.queue_platform_events(vec![platform_event]);
                        }
                    }
                }
            }
            #[cfg(target_os = "linux")]
            NativeEvent::WaylandDnd(dnd_event) => {
                use crate::{
                    dnd::{
                        ExternalDndEvent, ExternalDndOfferKind, ExternalDndPayload, ExternalDndPhase,
                        file_paths_for_platform_event,
                    },
                    wayland_dnd::WaylandDndEvent,
                };
                // A drag this app started is its own: the app follows it from these events and handles the drop
                // itself, so it isn't also delivered as files from outside (that would attach them twice).
                let own_drag = self.active_outgoing_drag_window.is_some();
                match dnd_event {
                    WaylandDndEvent::Hover {
                        surface_ptr,
                        logical_x,
                        logical_y,
                        offer_kind,
                    } => {
                        if let Some(wid) = self.window_id_for_wayland_surface(surface_ptr)
                            && let Some(app) = self.windows.get_mut(&wid)
                        {
                            let scale = app.window.scale_factor();
                            let custom = (*app.platform.custom_scale_factor.peek()).max(0.1);
                            let cursor = CursorPoint::from((logical_x * scale, logical_y * scale));
                            app.position = cursor;
                            app.cursor_in_window = true;
                            self.plugins.send(
                                PluginEvent::ExternalDnd {
                                    window: &app.window,
                                    event: ExternalDndEvent {
                                        window_id: wid,
                                        phase: ExternalDndPhase::Enter,
                                        logical_x: logical_x / custom,
                                        logical_y: logical_y / custom,
                                        payload: ExternalDndPayload::Pending(offer_kind),
                                    },
                                },
                                PluginHandle::new(&self.proxy),
                            );
                            if offer_kind.has_files_or_uris && !own_drag {
                                app.queue_platform_events(vec![PlatformEvent::File {
                                    name: FileEventName::FileHover,
                                    file_paths: Vec::new(),
                                    cursor,
                                }]);
                            }
                        }
                    }
                    WaylandDndEvent::Motion {
                        surface_ptr,
                        logical_x,
                        logical_y,
                        offer_kind,
                    } => {
                        if let Some(wid) = self.window_id_for_wayland_surface(surface_ptr)
                            && let Some(app) = self.windows.get_mut(&wid)
                        {
                            let scale = app.window.scale_factor();
                            let custom = (*app.platform.custom_scale_factor.peek()).max(0.1);
                            let cursor = CursorPoint::from((logical_x * scale, logical_y * scale));
                            app.position = cursor;
                            app.cursor_in_window = true;
                            self.plugins.send(
                                PluginEvent::ExternalDnd {
                                    window: &app.window,
                                    event: ExternalDndEvent {
                                        window_id: wid,
                                        phase: ExternalDndPhase::Move,
                                        logical_x: logical_x / custom,
                                        logical_y: logical_y / custom,
                                        payload: ExternalDndPayload::Pending(offer_kind),
                                    },
                                },
                                PluginHandle::new(&self.proxy),
                            );
                            if offer_kind.has_files_or_uris && !own_drag {
                                app.queue_platform_events(vec![PlatformEvent::File {
                                    name: FileEventName::FileHover,
                                    file_paths: Vec::new(),
                                    cursor,
                                }]);
                            }
                        }
                    }
                    WaylandDndEvent::Leave { surface_ptr } => {
                        if let Some(wid) = self.window_id_for_wayland_surface(surface_ptr)
                            && let Some(app) = self.windows.get_mut(&wid)
                        {
                            let eff = app.effective_scale_factor().max(0.1);
                            let cursor = app.position;
                            self.plugins.send(
                                PluginEvent::ExternalDnd {
                                    window: &app.window,
                                    event: ExternalDndEvent {
                                        window_id: wid,
                                        phase: ExternalDndPhase::Leave,
                                        logical_x: cursor.x / eff,
                                        logical_y: cursor.y / eff,
                                        payload: ExternalDndPayload::Pending(ExternalDndOfferKind::default()),
                                    },
                                },
                                PluginHandle::new(&self.proxy),
                            );
                            app.queue_platform_events(vec![PlatformEvent::File {
                                name: FileEventName::FileHoverCancelled,
                                file_paths: Vec::new(),
                                cursor,
                            }]);
                        }
                    }
                    WaylandDndEvent::Drop {
                        surface_ptr,
                        logical_x,
                        logical_y,
                        payload,
                    } => {
                        if let Some(wid) = self.window_id_for_wayland_surface(surface_ptr)
                            && let Some(app) = self.windows.get_mut(&wid)
                        {
                            let scale = app.window.scale_factor();
                            let custom = (*app.platform.custom_scale_factor.peek()).max(0.1);
                            let cursor = CursorPoint::from((logical_x * scale, logical_y * scale));
                            app.position = cursor;
                            app.cursor_in_window = true;
                            let file_paths = file_paths_for_platform_event(&payload).filter(|_| !own_drag);
                            self.plugins.send(
                                PluginEvent::ExternalDnd {
                                    window: &app.window,
                                    event: ExternalDndEvent {
                                        window_id: wid,
                                        phase: ExternalDndPhase::Drop,
                                        logical_x: logical_x / custom,
                                        logical_y: logical_y / custom,
                                        payload,
                                    },
                                },
                                PluginHandle::new(&self.proxy),
                            );
                            if let Some(file_paths) = file_paths {
                                app.queue_platform_events(vec![
                                    PlatformEvent::File {
                                        name: FileEventName::FileDrop,
                                        file_paths,
                                        cursor,
                                    },
                                    PlatformEvent::File {
                                        name: FileEventName::FileHoverCancelled,
                                        file_paths: Vec::new(),
                                        cursor,
                                    },
                                ]);
                            }
                        }
                    }
                }
            }
            #[cfg(target_os = "linux")]
            NativeEvent::X11Dnd(ev) => {
                use crate::dnd::{
                    ExternalDndEvent, ExternalDndPayload, ExternalDndPhase, file_paths_for_platform_event,
                };
                if let Some(app) = self.windows.get_mut(&ev.window_id) {
                    let scale = app.effective_scale_factor().max(0.1);
                    let cursor = CursorPoint::from((ev.phys_x, ev.phys_y));
                    if ev.phase != ExternalDndPhase::Leave {
                        app.position = cursor;
                        app.cursor_in_window = true;
                    }
                    let logical_x = ev.phys_x / scale;
                    let logical_y = ev.phys_y / scale;
                    let file_paths_opt = file_paths_for_platform_event(&ev.payload);
                    let hover_has_files = match &ev.payload {
                        ExternalDndPayload::Files(_) => true,
                        ExternalDndPayload::Pending(k) => k.has_files_or_uris,
                        _ => false,
                    };

                    self.plugins.send(
                        PluginEvent::ExternalDnd {
                            window: &app.window,
                            event: ExternalDndEvent {
                                window_id: ev.window_id,
                                phase: ev.phase,
                                logical_x,
                                logical_y,
                                payload: ev.payload,
                            },
                        },
                        PluginHandle::new(&self.proxy),
                    );

                    match ev.phase {
                        ExternalDndPhase::Enter | ExternalDndPhase::Move => {
                            if hover_has_files {
                                app.queue_platform_events(vec![PlatformEvent::File {
                                    name: FileEventName::FileHover,
                                    file_paths: file_paths_opt.unwrap_or_default(),
                                    cursor,
                                }]);
                            }
                        }
                        ExternalDndPhase::Leave => {
                            app.queue_platform_events(vec![PlatformEvent::File {
                                name: FileEventName::FileHoverCancelled,
                                file_paths: Vec::new(),
                                cursor,
                            }]);
                        }
                        ExternalDndPhase::Drop => {
                            if let Some(file_paths) = file_paths_opt {
                                app.queue_platform_events(vec![
                                    PlatformEvent::File {
                                        name: FileEventName::FileDrop,
                                        file_paths,
                                        cursor,
                                    },
                                    PlatformEvent::File {
                                        name: FileEventName::FileHoverCancelled,
                                        file_paths: Vec::new(),
                                        cursor,
                                    },
                                ]);
                            }
                        }
                    }
                }
            }
            #[cfg(target_os = "windows")]
            NativeEvent::WindowsDnd(ev) => {
                use crate::dnd::{
                    ExternalDndEvent, ExternalDndPayload, ExternalDndPhase, file_paths_for_platform_event,
                };
                if let Some(app) = self.windows.get_mut(&ev.window_id) {
                    let scale = app.effective_scale_factor().max(0.1);
                    let cursor = CursorPoint::from((ev.phys_x, ev.phys_y));
                    if ev.phase != ExternalDndPhase::Leave {
                        app.position = cursor;
                        app.cursor_in_window = true;
                    }
                    let logical_x = ev.phys_x / scale;
                    let logical_y = ev.phys_y / scale;
                    let file_paths_opt = file_paths_for_platform_event(&ev.payload);
                    let hover_has_files = match &ev.payload {
                        ExternalDndPayload::Files(_) => true,
                        ExternalDndPayload::Pending(k) => k.has_files_or_uris,
                        _ => false,
                    };

                    self.plugins.send(
                        PluginEvent::ExternalDnd {
                            window: &app.window,
                            event: ExternalDndEvent {
                                window_id: ev.window_id,
                                phase: ev.phase,
                                logical_x,
                                logical_y,
                                payload: ev.payload,
                            },
                        },
                        PluginHandle::new(&self.proxy),
                    );

                    match ev.phase {
                        ExternalDndPhase::Enter | ExternalDndPhase::Move => {
                            if hover_has_files {
                                app.queue_platform_events(vec![PlatformEvent::File {
                                    name: FileEventName::FileHover,
                                    file_paths: file_paths_opt.unwrap_or_default(),
                                    cursor,
                                }]);
                            }
                        }
                        ExternalDndPhase::Leave => {
                            app.queue_platform_events(vec![PlatformEvent::File {
                                name: FileEventName::FileHoverCancelled,
                                file_paths: Vec::new(),
                                cursor,
                            }]);
                        }
                        ExternalDndPhase::Drop => {
                            if let Some(file_paths) = file_paths_opt {
                                app.queue_platform_events(vec![
                                    PlatformEvent::File {
                                        name: FileEventName::FileDrop,
                                        file_paths,
                                        cursor,
                                    },
                                    PlatformEvent::File {
                                        name: FileEventName::FileHoverCancelled,
                                        file_paths: Vec::new(),
                                        cursor,
                                    },
                                ]);
                            }
                        }
                    }
                }
            }
            NativeEvent::OutgoingDragStatus(status) => {
                if matches!(status, crate::dnd::OutgoingDragStatus::Finished { .. }) {
                    self.active_outgoing_drag_window = None;
                }
                self.plugins.send(
                    PluginEvent::OutgoingDragStatus { status },
                    PluginHandle::new(&self.proxy),
                );
            }
            NativeEvent::VerticalSwipeGesture {
                window_id,
                direction_up,
            } => {
                if let Some(app) = self.windows.get(&window_id) {
                    let scale = app.effective_scale_factor().max(0.1);
                    let cursor = CursorPoint::from((app.position.x / scale, app.position.y / scale));
                    let modifiers = winit_mappings::map_winit_modifiers(app.modifiers_state);
                    self.plugins.send(
                        PluginEvent::VerticalSwipeGesture {
                            window: &app.window,
                            direction_up,
                            cursor,
                            modifiers,
                        },
                        PluginHandle::new(&self.proxy),
                    );
                }
            }
            NativeEvent::InjectIme(ime) => {
                let target_window = self
                    .windows
                    .iter()
                    .find(|(_, app)| app.page_ime.is_some_and(|ov| ov.enabled))
                    .or_else(|| self.windows.iter().find(|(_, app)| app.window.has_focus()))
                    .or_else(|| self.windows.iter().next())
                    .map(|(&wid, _)| wid);
                if let Some(window_id) = target_window
                    && let Some(app) = self.windows.get_mut(&window_id)
                {
                    Self::dispatch_ime_event(app, window_id, ime, &mut self.plugins, &self.proxy);
                }
            }
            #[cfg(target_os = "linux")]
            NativeEvent::WaylandPinch(pinch) => {
                if let Some(wid) = self.window_id_for_wayland_surface(pinch.surface_ptr)
                    && let Some(app) = self.windows.get_mut(&wid)
                {
                    let scale = app.effective_scale_factor().max(0.1);
                    let cursor = CursorPoint::from((app.position.x / scale, app.position.y / scale));
                    let modifiers = winit_mappings::map_winit_modifiers(app.modifiers_state);
                    self.plugins.send(
                        PluginEvent::PinchGesture {
                            window: &app.window,
                            delta: pinch.delta,
                            phase: pinch.phase,
                            cursor,
                            modifiers,
                        },
                        PluginHandle::new(&self.proxy),
                    );
                }
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        #[cfg(target_os = "linux")]
        if std::mem::take(&mut self.saw_os_window_event)
            && let Some(wl_dnd) = &self.wayland_dnd
        {
            wl_dnd.wake();
        }
        if let Some(locked_wid) = self.pointer_locked_window
            && let Some(app) = self.windows.get_mut(&locked_wid)
        {
            Self::flush_pending_locked_motion(app, &mut self.plugins, &self.proxy);
        }
        for (&wid, app) in self.windows.iter_mut() {
            if !app.dropped_file_paths.is_empty() {
                let file_paths = std::mem::take(&mut app.dropped_file_paths);
                let cursor = app.position;
                let scale = app.effective_scale_factor().max(0.1);
                self.plugins.send(
                    PluginEvent::ExternalDnd {
                        window: &app.window,
                        event: crate::dnd::ExternalDndEvent {
                            window_id: wid,
                            phase: crate::dnd::ExternalDndPhase::Drop,
                            logical_x: cursor.x / scale,
                            logical_y: cursor.y / scale,
                            payload: crate::dnd::ExternalDndPayload::Files(file_paths.clone()),
                        },
                    },
                    PluginHandle::new(&self.proxy),
                );
                app.queue_platform_events(vec![
                    PlatformEvent::File {
                        name: FileEventName::FileDrop,
                        file_paths,
                        cursor,
                    },
                    PlatformEvent::File {
                        name: FileEventName::FileHoverCancelled,
                        file_paths: Vec::new(),
                        cursor,
                    },
                ]);
            }
        }
        self.process_pending_events();
        let now = Instant::now();
        let mut any_in_flight_gpu = false;
        let mut next_idle_purge: Option<Instant> = None;
        for app in self.windows.values_mut() {
            app.driver.poll_completed_fence();
            any_in_flight_gpu |= app.driver.has_in_flight_resources();
            if app.deferred_redraw.is_some_and(|due| due <= now) {
                app.deferred_redraw = None;
                app.window.request_redraw();
            }
            if !app.gpu_cache_purged_idle
                && let Some(last) = app.last_present
            {
                let idle_due = last + GPU_IDLE_PURGE_DELAY;
                let span_due = app.first_unpurged_present.map(|first| first + GPU_MAX_UNPURGED_SPAN);
                if now >= idle_due {
                    app.driver.purge_unlocked_resources(false);
                    trim_allocator();
                    app.gpu_cache_purged_idle = true;
                    app.first_unpurged_present = None;
                } else if span_due.is_some_and(|due| now >= due) {
                    app.driver.purge_unlocked_resources(true);
                    app.first_unpurged_present = Some(now);
                    next_idle_purge = Some(next_idle_purge.map_or(idle_due, |prev| prev.min(idle_due)));
                } else {
                    let earliest = span_due.map_or(idle_due, |due| idle_due.min(due));
                    next_idle_purge = Some(next_idle_purge.map_or(earliest, |prev| prev.min(earliest)));
                }
            }
        }
        if !matches!(event_loop.control_flow(), ControlFlow::Poll) {
            let fence_poll_deadline = if any_in_flight_gpu {
                let wait_ms = self.fence_poll_backoff_ms;
                self.fence_poll_backoff_ms = (wait_ms * 2).min(8);
                Some(now + Duration::from_millis(wait_ms))
            } else {
                self.fence_poll_backoff_ms = 4;
                None
            };
            let deadline = self
                .windows
                .values()
                .flat_map(|app| [app.event_buffer.deadline(), app.deferred_redraw])
                .chain([fence_poll_deadline, next_idle_purge])
                .flatten()
                .min();
            event_loop.set_control_flow(match deadline {
                Some(deadline) => ControlFlow::WaitUntil(deadline),
                None => ControlFlow::Wait,
            });
        }
    }

    fn device_event(
        &mut self,
        _event_loop: &winit::event_loop::ActiveEventLoop,
        _device_id: winit::event::DeviceId,
        event: winit::event::DeviceEvent,
    ) {
        #[cfg(target_os = "linux")]
        {
            self.saw_os_window_event = true;
        }
        if let winit::event::DeviceEvent::MouseMotion { delta } = event {
            let Some(window_id) = self.pointer_locked_window else {
                return;
            };
            if !delta.0.is_finite() || !delta.1.is_finite() || (delta.0 == 0.0 && delta.1 == 0.0) {
                return;
            }
            if let Some(app) = self.windows.get_mut(&window_id)
                && app.pointer_locked
                && *app.platform.is_app_focused.peek()
            {
                app.pointer_lock_saw_raw_motion = true;
                app.pending_locked_motion.0 += delta.0;
                app.pending_locked_motion.1 += delta.1;
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &winit::event_loop::ActiveEventLoop,
        window_id: winit::window::WindowId,
        event: winit::event::WindowEvent,
    ) {
        #[cfg(target_os = "linux")]
        if !matches!(event, WindowEvent::RedrawRequested) {
            self.saw_os_window_event = true;
        }
        let mut needs_recovery = false;
        if let Some(app) = &mut self.windows.get_mut(&window_id) {
            #[cfg(feature = "accessibility")]
            app.accessibility_adapter.process_event(&app.window, &event);
            match event {
                WindowEvent::ThemeChanged(theme) => {
                    crate::backdrop::sync_windows_theme_backdrop(&app.window, theme);
                    app.platform.preferred_theme.set(match theme {
                        Theme::Light => PreferredTheme::Light,
                        Theme::Dark => PreferredTheme::Dark,
                    });
                }
                WindowEvent::ScaleFactorChanged { .. } => {
                    app.scale_factor_changed();
                    Self::emit_display_metadata_if_changed(app, &mut self.plugins, &self.proxy);
                }
                WindowEvent::Moved(_) => {
                    Self::emit_display_metadata_if_changed(app, &mut self.plugins, &self.proxy);
                }
                WindowEvent::CloseRequested => {
                    let mut on_close_hook = self.windows.get_mut(&window_id).and_then(|app| app.on_close.take());

                    let decision = if let Some(ref mut on_close) = on_close_hook {
                        let renderer_context = RendererContext {
                            fallback_fonts: &mut self.fallback_fonts,
                            active_event_loop: event_loop,
                            windows: &mut self.windows,
                            global_contexts: &self.global_contexts,
                            proxy: &mut self.proxy,
                            plugins: &mut self.plugins,
                            font_manager: &mut self.font_manager,
                            font_collection: &mut self.font_collection,
                            gpu_resource_cache_limit: self.gpu_resource_cache_limit,
                            graphics_context: &mut self.graphics_context,
                            #[cfg(target_os = "linux")]
                            x11_dnd: self.x11_dnd.as_ref(),
                        };
                        on_close(renderer_context, window_id)
                    } else {
                        CloseDecision::Close
                    };

                    if matches!(decision, CloseDecision::KeepOpen)
                        && let Some(app) = self.windows.get_mut(&window_id)
                    {
                        app.on_close = on_close_hook;
                    }

                    if matches!(decision, CloseDecision::Close) {
                        #[cfg(target_os = "linux")]
                        if let Some(x11_dnd) = &self.x11_dnd {
                            x11_dnd.unregister_window(window_id);
                        }
                        Platform::get().unregister_window(window_id);
                        if let Some(app) = self.windows.remove(&window_id) {
                            #[cfg(target_os = "linux")]
                            if let Some(wl_dnd) = &self.wayland_dnd
                                && let Some(surface_ptr) = wayland_surface_ptr(&app.window)
                            {
                                wl_dnd.surface_closed(surface_ptr);
                            }
                            #[cfg(target_os = "windows")]
                            {
                                app.window.set_visible(false);
                                crate::windows_dnd::unregister_windows_drop_target(&app.window);
                            }
                            if self.pointer_locked_window == Some(window_id) {
                                self.pointer_locked_window = None;
                            }
                            self.plugins.send(
                                PluginEvent::WindowClosed {
                                    window: &app.window,
                                    tree: &app.tree,
                                },
                                PluginHandle::new(&self.proxy),
                            );
                        }
                        let has_windows = !self.windows.is_empty();

                        let has_tray = {
                            #[cfg(feature = "tray")]
                            {
                                self.tray.1.is_some()
                            }
                            #[cfg(not(feature = "tray"))]
                            {
                                false
                            }
                        };

                        // Only exit when there is no windows and no tray
                        if !has_windows && !has_tray && self.exit_on_close {
                            event_loop.exit();
                        }
                    }
                }
                WindowEvent::ModifiersChanged(modifiers) => {
                    app.modifiers_state = modifiers.state();
                    self.plugins.send(
                        PluginEvent::ModifiersChanged {
                            window: &app.window,
                            modifiers: winit_mappings::map_winit_modifiers(app.modifiers_state),
                        },
                        PluginHandle::new(&self.proxy),
                    );
                }
                WindowEvent::Focused(is_focused) => {
                    app.platform.is_app_focused.set_if_modified(is_focused);
                    if is_focused {
                        Self::emit_display_metadata_if_changed(app, &mut self.plugins, &self.proxy);
                        self.plugins.send(
                            PluginEvent::ModifiersChanged {
                                window: &app.window,
                                modifiers: winit_mappings::map_winit_modifiers(app.modifiers_state),
                            },
                            PluginHandle::new(&self.proxy),
                        );
                    } else {
                        // Release OS cursor grab immediately on focus loss so the cursor is never trapped.
                        if app.pointer_locked {
                            Self::flush_pending_locked_motion(app, &mut self.plugins, &self.proxy);
                            app.set_pointer_locked(false);
                        }
                        if self.pointer_locked_window == Some(window_id) {
                            self.pointer_locked_window = None;
                        }
                        // Window switches (e.g. Alt+Tab, Super+workspace) swallow key, modifier, and mouse
                        // releases, so reset them unconditionally on focus loss.
                        app.driver.purge_unlocked_resources(true);
                        trim_allocator();
                        app.mouse_state = ElementState::Released;
                        app.modifiers_state = winit::keyboard::ModifiersState::default();
                        self.plugins.send(
                            PluginEvent::ModifiersChanged {
                                window: &app.window,
                                modifiers: keyboard_types::Modifiers::empty(),
                            },
                            PluginHandle::new(&self.proxy),
                        );
                        if !app.pressed_keys.is_empty() {
                            let platform_events: Vec<_> = app
                                .pressed_keys
                                .drain(..)
                                .map(|(key, code)| PlatformEvent::Keyboard {
                                    name: KeyboardEventName::KeyUp,
                                    key,
                                    code,
                                    modifiers: keyboard_types::Modifiers::empty(),
                                })
                                .collect();
                            app.queue_platform_events(platform_events);
                        }
                    }
                }
                WindowEvent::RedrawRequested => {
                    // Under a frame rate cap below the display's, a frame asked for too soon waits for its turn.
                    let now = Instant::now();
                    let unseen = app.has_no_area();
                    let (min_interval, last_frame) = if unseen {
                        (Some(UNSEEN_FRAME_INTERVAL), app.last_unseen_frame)
                    } else {
                        (crate::window::capped_frame_interval(), app.last_present)
                    };
                    if let Some(min_interval) = min_interval
                        && let Some(last) = last_frame
                        && now.duration_since(last) < min_interval
                    {
                        app.deferred_redraw = Some(last + min_interval);
                        return;
                    }
                    app.deferred_redraw = None;
                    if unseen {
                        app.last_unseen_frame = Some(now);
                    } else {
                        app.last_present = Some(now);
                        if app.first_unpurged_present.is_none() {
                            app.first_unpurged_present = Some(now);
                        }
                        app.gpu_cache_purged_idle = false;
                        self.fence_poll_backoff_ms = 4;
                    }
                    let scale_factor = app.effective_scale_factor();
                    hotpath::measure_block!("RedrawRequested", {
                        app.measure_layout(
                            &mut self.font_collection,
                            &self.font_manager,
                            &self.fallback_fonts,
                            &mut self.plugins,
                            PluginHandle::new(&self.proxy),
                        );

                        if !unseen {
                            let resource_cache = app.driver.resource_cache_usage();
                            let present_result = app.driver.present(app.size().cast(), &app.window, |surface| {
                                self.plugins.send(
                                    PluginEvent::BeforeRender {
                                        window: &app.window,
                                        canvas: surface.canvas(),
                                        font_collection: &self.font_collection,
                                        tree: &app.tree,
                                    },
                                    PluginHandle::new(&self.proxy),
                                );

                                let render_pipeline = RenderPipeline {
                                    font_collection: &mut self.font_collection,
                                    font_manager: &self.font_manager,
                                    tree: &app.tree,
                                    canvas: surface.canvas(),
                                    scale_factor,
                                    background: app.background,
                                };

                                render_pipeline.render();

                                let cached_assets = app.runner.with_root_context(|| {
                                    AssetCacher::try_get()
                                        .map(|asset_cacher| asset_cacher.cached_size())
                                        .unwrap_or_default()
                                });
                                let metrics = Metrics::new(&app.runner, &app.tree, cached_assets, resource_cache);

                                self.plugins.send(
                                    PluginEvent::AfterRender {
                                        window: &app.window,
                                        canvas: surface.canvas(),
                                        font_collection: &self.font_collection,
                                        tree: &app.tree,
                                        animation_clock: &app.animation_clock,
                                        metrics,
                                    },
                                    PluginHandle::new(&self.proxy),
                                );

                                for render_callback in app.render_callbacks.drain(..) {
                                    render_callback(&mut *surface);
                                }

                                self.plugins.send(
                                    PluginEvent::BeforePresenting {
                                        window: &app.window,
                                        font_collection: &self.font_collection,
                                        tree: &app.tree,
                                    },
                                    PluginHandle::new(&self.proxy),
                                );
                            });
                            if let Err(error) = present_result {
                                tracing::warn!("Graphics driver lost ({error:?}), rebuilding on the same window");
                                needs_recovery = true;
                            }
                            if app.driver.take_skipped_frame() {
                                app.deferred_redraw = Some(Instant::now() + SKIPPED_FRAME_RETRY);
                            }
                            if app
                                .last_gpu_cleanup
                                .is_none_or(|last| now.duration_since(last) >= GPU_DEFERRED_CLEANUP_INTERVAL)
                            {
                                app.driver.perform_deferred_cleanup(Duration::from_secs(3));
                                app.last_gpu_cleanup = Some(now);
                            }

                            self.plugins.send(
                                PluginEvent::AfterPresenting {
                                    window: &app.window,
                                    font_collection: &self.font_collection,
                                    tree: &app.tree,
                                },
                                PluginHandle::new(&self.proxy),
                            );
                        }

                        self.plugins.send(
                            PluginEvent::BeforeAccessibility {
                                window: &app.window,
                                font_collection: &self.font_collection,
                                tree: &app.tree,
                            },
                            PluginHandle::new(&self.proxy),
                        );

                        match app.accessibility_tasks_for_next_render.take() {
                            AccessibilityTask::ProcessUpdate { mode } => {
                                app.process_accessibility_update(mode);
                            }
                            #[cfg(feature = "accessibility")]
                            AccessibilityTask::Init => {
                                let title = app.window.title();
                                let mut update = app.accessibility.init(&mut app.tree, &title);
                                app.platform.focused_accessibility_id.set_if_modified(update.focus);
                                let node_id = app.accessibility.focused_node_id().unwrap();
                                let layout_node = app.tree.layout.get(&node_id).unwrap();
                                let focused_node =
                                    AccessibilityTree::create_node(node_id, layout_node, &app.tree, &title);
                                app.last_freya_ime_allowed = is_ime_role(focused_node.role());
                                app.platform.focused_accessibility_node.set_if_modified(focused_node);

                                let area = layout_node.visible_area();
                                app.last_freya_ime_area = Some((
                                    f64::from(area.min_x()),
                                    f64::from(area.min_y()),
                                    f64::from(area.width()),
                                    f64::from(area.height()),
                                ));
                                app.apply_ime_state();

                                #[cfg(feature = "accessibility")]
                                {
                                    app.screen_reader.set(true);
                                    app.page_a11y.splice_into_update(
                                        &mut update,
                                        &app.accessibility,
                                        &app.tree,
                                        &title,
                                        true,
                                    );
                                    app.accessibility_adapter.update_if_active(|| update);
                                }
                            }
                            AccessibilityTask::None => {}
                        }

                        self.plugins.send(
                            PluginEvent::AfterAccessibility {
                                window: &app.window,
                                font_collection: &self.font_collection,
                                tree: &app.tree,
                            },
                            PluginHandle::new(&self.proxy),
                        );

                        app.ticker_sender.notify();

                        self.plugins.send(
                            PluginEvent::AfterRedraw {
                                window: &app.window,
                                font_collection: &self.font_collection,
                                tree: &app.tree,
                            },
                            PluginHandle::new(&self.proxy),
                        );
                    });
                }
                WindowEvent::Resized(size) => {
                    Self::emit_display_metadata_if_changed(app, &mut self.plugins, &self.proxy);
                    if let Err(error) = app.take_size(size) {
                        tracing::warn!(
                            "Graphics driver lost while resizing ({error:?}), rebuilding on the same window"
                        );
                        needs_recovery = true;
                    }
                }

                WindowEvent::MouseInput { state, button, .. } => {
                    app.mouse_state = state;
                    app.platform.navigation_mode.set(NavigationMode::NotKeyboard);

                    if app.pointer_locked {
                        Self::flush_pending_locked_motion(app, &mut self.plugins, &self.proxy);
                        self.plugins.send(
                            PluginEvent::LockedPointerMouseInput {
                                window: &app.window,
                                button: map_winit_mouse_button(button),
                                is_pressed: state == ElementState::Pressed,
                            },
                            PluginHandle::new(&self.proxy),
                        );
                        return;
                    }

                    #[cfg(target_os = "linux")]
                    if state == ElementState::Released
                        && button == winit::event::MouseButton::Left
                        && self.active_outgoing_drag_window == Some(window_id)
                    {
                        self.active_outgoing_drag_window = None;
                        if let Some(x11_dnd) = &self.x11_dnd
                            && let Some(x11_win) = x11_window_id(&app.window)
                        {
                            x11_dnd.finish_drag(x11_win, Some((app.position.x, app.position.y)), false);
                        }
                    }

                    let name = if state == ElementState::Pressed {
                        MouseEventName::MouseDown
                    } else {
                        MouseEventName::MouseUp
                    };
                    app.queue_platform_events(vec![PlatformEvent::Mouse {
                        name,
                        cursor: (app.position.x, app.position.y).into(),
                        button: Some(map_winit_mouse_button(button)),
                    }]);
                }

                WindowEvent::KeyboardInput {
                    event, is_synthetic, ..
                } => {
                    // Ignore synthetic presses (e.g. Tab on alt-tab) but keep synthetic releases so keys don't get stuck.
                    if is_synthetic && event.state == ElementState::Pressed {
                        return;
                    }
                    if app.pointer_locked {
                        Self::flush_pending_locked_motion(app, &mut self.plugins, &self.proxy);
                    }

                    let name = match event.state {
                        ElementState::Pressed => KeyboardEventName::KeyDown,
                        ElementState::Released => KeyboardEventName::KeyUp,
                    };
                    let key = winit_mappings::map_winit_key(&event.logical_key);
                    let code = winit_mappings::map_winit_physical_key(&event.physical_key);
                    let modifiers = winit_mappings::map_winit_modifiers(app.modifiers_state);

                    #[cfg(target_os = "linux")]
                    if event.state.is_pressed()
                        && code == keyboard_types::Code::Escape
                        && self.active_outgoing_drag_window == Some(window_id)
                    {
                        self.active_outgoing_drag_window = None;
                        if let Some(x11_dnd) = &self.x11_dnd
                            && let Some(x11_win) = x11_window_id(&app.window)
                        {
                            x11_dnd.finish_drag(x11_win, None, true);
                        } else if let Some(wl_dnd) = &self.wayland_dnd {
                            wl_dnd.cancel_drag(window_id);
                        }
                    }

                    app.pressed_keys.retain(|(_, pressed_code)| *pressed_code != code);
                    if event.state.is_pressed() {
                        app.pressed_keys.push((key.clone(), code));
                    }

                    self.plugins.send(
                        PluginEvent::KeyboardInput {
                            window: &app.window,
                            key: key.clone(),
                            code,
                            modifiers,
                            is_pressed: event.state.is_pressed(),
                        },
                        PluginHandle::new(&self.proxy),
                    );

                    app.queue_platform_events(vec![PlatformEvent::Keyboard {
                        name,
                        key,
                        code,
                        modifiers,
                    }]);
                }

                WindowEvent::PinchGesture { delta, phase, .. } => {
                    let scale = app.effective_scale_factor().max(0.1);
                    let cursor = CursorPoint::from((app.position.x / scale, app.position.y / scale));
                    let modifiers = winit_mappings::map_winit_modifiers(app.modifiers_state);
                    self.plugins.send(
                        PluginEvent::PinchGesture {
                            window: &app.window,
                            delta,
                            phase: map_winit_touch_phase(phase),
                            cursor,
                            modifiers,
                        },
                        PluginHandle::new(&self.proxy),
                    );
                }
                WindowEvent::DoubleTapGesture { .. } => {
                    let scale = app.effective_scale_factor().max(0.1);
                    let cursor = CursorPoint::from((app.position.x / scale, app.position.y / scale));
                    let modifiers = winit_mappings::map_winit_modifiers(app.modifiers_state);
                    self.plugins.send(
                        PluginEvent::DoubleTapGesture {
                            window: &app.window,
                            cursor,
                            modifiers,
                        },
                        PluginHandle::new(&self.proxy),
                    );
                }
                WindowEvent::MouseWheel { delta, phase, .. } => {
                    const WHEEL_SPEED_MODIFIER: f64 = 53.0;
                    const TOUCHPAD_SPEED_MODIFIER: f64 = 2.0;

                    let (delta_x, delta_y, source) = match delta {
                        MouseScrollDelta::LineDelta(x, y) => (
                            x as f64 * WHEEL_SPEED_MODIFIER,
                            y as f64 * WHEEL_SPEED_MODIFIER,
                            WheelSource::Line,
                        ),
                        MouseScrollDelta::PixelDelta(position) => (
                            position.x * TOUCHPAD_SPEED_MODIFIER,
                            position.y * TOUCHPAD_SPEED_MODIFIER,
                            WheelSource::Pixel,
                        ),
                    };

                    let phase = map_winit_touch_phase(phase);
                    if app.pointer_locked {
                        Self::flush_pending_locked_motion(app, &mut self.plugins, &self.proxy);
                        let scale_factor = app.effective_scale_factor().max(0.1);
                        self.plugins.send(
                            PluginEvent::LockedPointerWheel {
                                window: &app.window,
                                delta: (delta_x, delta_y),
                                source,
                                phase,
                                scale_factor,
                            },
                            PluginHandle::new(&self.proxy),
                        );
                        return;
                    }

                    app.queue_platform_events(vec![PlatformEvent::Wheel {
                        name: WheelEventName::Wheel,
                        scroll: (delta_x, delta_y).into(),
                        cursor: app.position,
                        source,
                        phase,
                    }]);
                }

                WindowEvent::CursorLeft { .. } => {
                    if app.pointer_locked {
                        return;
                    }
                    if std::mem::replace(&mut app.mouse_state, ElementState::Released) == ElementState::Released {
                        app.cursor_in_window = false;
                        app.queue_platform_events(vec![PlatformEvent::PointerExit { cursor: app.position }]);
                    }
                }
                WindowEvent::CursorMoved { position, .. } => {
                    app.position = CursorPoint::from((position.x, position.y));
                    app.cursor_in_window = true;

                    if app.pointer_locked {
                        if !app.pointer_lock_uses_locked_grab {
                            let inner = app.window.inner_size();
                            let cx = inner.width as f64 * 0.5;
                            let cy = inner.height as f64 * 0.5;
                            if (position.x - cx).abs() > 120.0 || (position.y - cy).abs() > 120.0 {
                                let _ = app
                                    .window
                                    .set_cursor_position(winit::dpi::PhysicalPosition::new(cx, cy));
                            }
                        }
                        // When OS locked grab or raw relative mouse motion is active, suppress Freya hover/move
                        // events so chrome never highlights or double-counts motion.
                        if app.pointer_lock_uses_locked_grab || app.pointer_lock_saw_raw_motion {
                            return;
                        }
                    }

                    #[cfg(target_os = "linux")]
                    if self.active_outgoing_drag_window == Some(window_id)
                        && let Some(x11_dnd) = &self.x11_dnd
                        && let Some(x11_win) = x11_window_id(&app.window)
                    {
                        x11_dnd.update_drag_pointer(x11_win, position.x, position.y);
                    }

                    let mut platform_events = vec![PlatformEvent::Mouse {
                        name: MouseEventName::MouseMove,
                        cursor: app.position,
                        button: None,
                    }];

                    if !app.dropped_file_paths.is_empty() {
                        let file_paths = std::mem::take(&mut app.dropped_file_paths);
                        let scale = app.effective_scale_factor().max(0.1);
                        self.plugins.send(
                            PluginEvent::ExternalDnd {
                                window: &app.window,
                                event: crate::dnd::ExternalDndEvent {
                                    window_id,
                                    phase: crate::dnd::ExternalDndPhase::Drop,
                                    logical_x: app.position.x / scale,
                                    logical_y: app.position.y / scale,
                                    payload: crate::dnd::ExternalDndPayload::Files(file_paths.clone()),
                                },
                            },
                            PluginHandle::new(&self.proxy),
                        );
                        platform_events.push(PlatformEvent::File {
                            name: FileEventName::FileDrop,
                            file_paths,
                            cursor: app.position,
                        });
                    }

                    app.queue_platform_events(platform_events);
                }

                WindowEvent::Touch(Touch {
                    location,
                    phase,
                    id,
                    force,
                    ..
                }) => {
                    app.position = CursorPoint::from((location.x, location.y));

                    let name = match phase {
                        TouchPhase::Cancelled => TouchEventName::TouchCancel,
                        TouchPhase::Ended => TouchEventName::TouchEnd,
                        TouchPhase::Moved => TouchEventName::TouchMove,
                        TouchPhase::Started => TouchEventName::TouchStart,
                    };

                    app.queue_platform_events(vec![PlatformEvent::Touch {
                        name,
                        location: app.position,
                        finger_id: id,
                        phase: map_winit_touch_phase(phase),
                        force: force.map(map_winit_touch_force),
                    }]);
                }
                WindowEvent::Ime(ime) => {
                    Self::dispatch_ime_event(app, window_id, ime, &mut self.plugins, &self.proxy);
                }
                WindowEvent::DroppedFile(file_path) => {
                    app.dropped_file_paths.push(file_path);
                }
                WindowEvent::HoveredFile(file_path) => {
                    let scale = app.effective_scale_factor().max(0.1);
                    self.plugins.send(
                        PluginEvent::ExternalDnd {
                            window: &app.window,
                            event: crate::dnd::ExternalDndEvent {
                                window_id,
                                phase: crate::dnd::ExternalDndPhase::Move,
                                logical_x: app.position.x / scale,
                                logical_y: app.position.y / scale,
                                payload: crate::dnd::ExternalDndPayload::Files(vec![file_path.clone()]),
                            },
                        },
                        PluginHandle::new(&self.proxy),
                    );
                    app.queue_platform_events(vec![PlatformEvent::File {
                        name: FileEventName::FileHover,
                        file_paths: vec![file_path],
                        cursor: app.position,
                    }]);
                }
                WindowEvent::HoveredFileCancelled => {
                    let scale = app.effective_scale_factor().max(0.1);
                    self.plugins.send(
                        PluginEvent::ExternalDnd {
                            window: &app.window,
                            event: crate::dnd::ExternalDndEvent {
                                window_id,
                                phase: crate::dnd::ExternalDndPhase::Leave,
                                logical_x: app.position.x / scale,
                                logical_y: app.position.y / scale,
                                payload: crate::dnd::ExternalDndPayload::Pending(
                                    crate::dnd::ExternalDndOfferKind::default(),
                                ),
                            },
                        },
                        PluginHandle::new(&self.proxy),
                    );
                    app.queue_platform_events(vec![PlatformEvent::File {
                        name: FileEventName::FileHoverCancelled,
                        file_paths: Vec::new(),
                        cursor: app.position,
                    }]);
                }
                _ => {}
            }
        }

        // Rebuild on the same window.
        if needs_recovery && let Some(mut app) = self.windows.remove(&window_id) {
            let was_angle = app.driver.name() == "ANGLE-D3D11";
            // Drop the lost driver first to release its GPU surface.
            drop(app.driver);
            app.driver = GraphicsDriver::recover_reusing_window(
                event_loop,
                &app.window,
                self.gpu_resource_cache_limit,
                app.window_attributes.transparent,
                was_angle,
            );
            tracing::info!("Recovered onto the {} driver", app.driver.name());
            self.plugins.send(
                PluginEvent::GraphicsDriverChanged {
                    window: &app.window,
                    graphics_driver: app.driver.name(),
                    gpu_name: app.driver.gpu_name(),
                },
                PluginHandle::new(&self.proxy),
            );
            self.windows.insert(window_id, app);
            // The other windows drew with the same device, and each finds out only when it draws.
            for app in self.windows.values() {
                app.window.request_redraw();
            }
        }
    }
}

fn subscribe_preferences(proxy: EventLoopProxy<NativeEvent>) {
    let subscription = mundy::Preferences::subscribe(mundy::Interest::AccentColor, move |prefs| {
        let _ = proxy.send_event(NativeEvent::Preferences(prefs));
    });
    std::mem::forget(subscription);
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn trim_allocator() {
    unsafe extern "C" {
        fn malloc_trim(pad: usize) -> std::ffi::c_int;
    }
    // SAFETY: `malloc_trim(0)` is a thread-safe glibc call returning free top-of-heap arena pages to the OS.
    unsafe {
        let _ = malloc_trim(0);
    }
}

#[cfg(target_os = "windows")]
fn trim_allocator() {
    unsafe extern "C" {
        fn _heapmin() -> std::ffi::c_int;
    }
    // SAFETY: `_heapmin()` is a thread-safe CRT call releasing unused heap regions back to Windows.
    unsafe {
        let _ = _heapmin();
    }
}

#[cfg(not(any(all(target_os = "linux", target_env = "gnu"), target_os = "windows")))]
fn trim_allocator() {}
