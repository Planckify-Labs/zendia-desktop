use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::{
    borrow::Cow,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    task::Waker,
    time::{Duration, Instant},
};

#[cfg(feature = "accessibility")]
use accesskit_winit::Adapter;
use freya_components::{cache::AssetCacher, integration::integration};
use freya_core::{
    integration::*,
    prelude::{Color, CursorIcon},
};
use freya_engine::prelude::{FontCollection, FontMgr, Surface as SkiaSurface};
use futures_util::{
    StreamExt,
    task::{ArcWake, waker},
};
use keyboard_types::{Code, Key};
use ragnarok::{EventBuffer, EventsExecutorRunner, EventsMeasurerRunner, NodesState};
use torin::prelude::{CursorPoint, Size2D};
use winit::{
    dpi::{LogicalPosition, LogicalSize},
    event::ElementState,
    event_loop::{ActiveEventLoop, EventLoopProxy},
    keyboard::ModifiersState,
    window::{Theme, Window, WindowAttributes, WindowId},
};

use crate::{
    accessibility::AccessibilityTask,
    config::{OnCloseHook, RendererPreference, WindowConfig},
    drivers::{GraphicsContext, GraphicsDriver},
    integration::is_ime_role,
    plugins::{PluginEvent, PluginHandle, PluginsManager},
    renderer::{NativeEvent, NativeWindowEvent, NativeWindowEventAction},
};

pub type RenderCallback = Box<dyn FnOnce(&mut SkiaSurface)>;

pub struct AppWindow {
    pub(crate) runner: Runner,
    pub(crate) tree: Tree,
    pub(crate) driver: GraphicsDriver,
    pub(crate) window: Window,
    pub(crate) nodes_state: NodesState<NodeId>,

    pub(crate) position: CursorPoint,
    pub(crate) cursor_in_window: bool,
    pub(crate) mouse_state: ElementState,
    pub(crate) modifiers_state: ModifiersState,
    pub(crate) cursor_icon: CursorIcon,
    pub(crate) cursor_visible: bool,
    pub(crate) pointer_locked: bool,
    pub(crate) pointer_lock_uses_locked_grab: bool,
    pub(crate) pointer_lock_saw_raw_motion: bool,
    pub(crate) pending_locked_motion: (f64, f64),
    pub(crate) pressed_keys: Vec<(Key, Code)>,

    pub(crate) events_receiver: futures_channel::mpsc::UnboundedReceiver<EventsChunk>,
    pub(crate) events_sender: futures_channel::mpsc::UnboundedSender<EventsChunk>,

    pub(crate) accessibility: AccessibilityTree,
    #[cfg(feature = "accessibility")]
    pub(crate) accessibility_adapter: accesskit_winit::Adapter,
    pub(crate) accessibility_tasks_for_next_render: AccessibilityTask,
    #[cfg(feature = "accessibility")]
    pub(crate) screen_reader: ScreenReader,
    pub(crate) page_ime: Option<crate::page_ime::PageImeOverride>,
    pub(crate) last_freya_ime_allowed: bool,
    pub(crate) last_freya_ime_area: Option<(f64, f64, f64, f64)>,
    pub(crate) page_a11y: crate::page_a11y::PageA11yRegistry,
    pub(crate) page_cursors: rustc_hash::FxHashMap<AccessibilityId, CursorIcon>,

    pub(crate) process_layout_on_next_render: bool,
    pub(crate) send_mouse_move_on_next_layout: bool,
    pub(crate) event_buffer: EventBuffer<PlatformEvent, Instant>,
    /// True when a latency-sensitive event (such as wheel scrolling) is queued and must be
    /// flushed on the current `about_to_wait` turn without waiting for `event_buffer.interval`.
    pub(crate) immediate_events_pending: bool,
    /// Last reported `(display_id, refresh_rate_millihertz)` for this window's monitor.
    pub(crate) display_metadata: Option<(u64, u32)>,
    /// When the window last drew a frame, and when a frame held back by the frame rate cap is due.
    pub(crate) last_present: Option<Instant>,
    pub(crate) deferred_redraw: Option<Instant>,
    /// When the window last went through a frame without drawing it, as it does while it is in the taskbar.
    pub(crate) last_unseen_frame: Option<Instant>,
    /// The size the window last had, not counting the 0 by 0 of a window in the taskbar.
    pub(crate) last_size: winit::dpi::PhysicalSize<u32>,
    /// Last time Skia deferred GPU resource cleanup ran for this window.
    pub(crate) last_gpu_cleanup: Option<Instant>,
    /// Earliest present timestamp since the last GPU cache purge, so sparse caret-blink presents cannot
    /// starve scratch GPU cache reclamation indefinitely.
    pub(crate) first_unpurged_present: Option<Instant>,
    /// Whether unlocked GPU resources have already been purged while this window is idle/unfocused.
    pub(crate) gpu_cache_purged_idle: bool,

    pub(crate) render_callbacks: Vec<RenderCallback>,

    pub(crate) waker: Waker,

    pub(crate) ticker_sender: RenderingTickerSender,

    pub(crate) platform: PlatformWindow,

    pub(crate) animation_clock: AnimationClock,

    pub(crate) background: Color,

    pub(crate) dropped_file_paths: Vec<PathBuf>,

    pub(crate) on_close: Option<OnCloseHook>,

    pub(crate) window_attributes: WindowAttributes,

    /// What `show` gives the window, until it did.
    #[cfg(target_os = "windows")]
    pub(crate) unshown_backdrop: Option<crate::backdrop::WindowBackdrop>,

    pub(crate) renderer: RendererPreference,

    #[cfg(feature = "hotreload")]
    pub(crate) hot_reload_pending: Arc<std::sync::atomic::AtomicBool>,
}

const MIN_CUSTOM_SCALE_FACTOR: f64 = 0.25;
const MAX_CUSTOM_SCALE_FACTOR: f64 = 5.0;

fn clamp_custom_scale_factor(custom_scale_factor: f64) -> f64 {
    custom_scale_factor.clamp(MIN_CUSTOM_SCALE_FACTOR, MAX_CUSTOM_SCALE_FACTOR)
}

impl AppWindow {
    /// Applies either the active web-page IME override (`self.page_ime`) or Freya's last native widget IME state
    /// to the winit [`Window`], and updates `$ZENDIA_IME_TEST_STATE` if configured.
    pub(crate) fn apply_ime_state(&self) {
        if let Some(ov) = self.page_ime {
            let width = ov.cursor_width.max(1.0);
            let height = ov.cursor_height.max(1.0);
            self.window.set_ime_allowed(ov.enabled);
            if ov.enabled {
                self.window.set_ime_cursor_area(
                    LogicalPosition::new(ov.cursor_x, ov.cursor_y),
                    LogicalSize::new(width, height),
                );
            }
            crate::page_ime::record_test_ime_state(ov.enabled, true, ov.cursor_x, ov.cursor_y, width, height);
        } else {
            self.window.set_ime_allowed(self.last_freya_ime_allowed);
            let (x, y, w, h) = self.last_freya_ime_area.unwrap_or((0.0, 0.0, 1.0, 1.0));
            if self.last_freya_ime_area.is_some() {
                self.window
                    .set_ime_cursor_area(LogicalPosition::new(x, y), LogicalSize::new(w.max(1.0), h.max(1.0)));
            }
            crate::page_ime::record_test_ime_state(self.last_freya_ime_allowed, false, x, y, w, h);
        }
    }

    /// Schedules a synchronized AccessKit update on the next render when assistive technology is active
    /// so pending Freya tree diffs and web-page subtree changes are emitted atomically in one `TreeUpdate`.
    pub(crate) fn flush_page_a11y_if_active(&mut self) {
        #[cfg(feature = "accessibility")]
        if self.screen_reader.is_on() {
            self.accessibility_tasks_for_next_render |= AccessibilityTask::ProcessUpdate { mode: None };
            self.window.request_redraw();
        }
    }

    pub(crate) fn process_accessibility_update(&mut self, mode: Option<NavigationMode>) {
        let title = self.window.title();
        let mut update = self
            .accessibility
            .process_updates(&mut self.tree, &self.events_sender, &title);
        self.platform.focused_accessibility_id.set_if_modified(update.focus);
        let node_id = self.accessibility.focused_node_id().unwrap();
        let layout_node = self.tree.layout.get(&node_id).unwrap();
        let focused_node = AccessibilityTree::create_node(node_id, layout_node, &self.tree, &title);
        self.last_freya_ime_allowed = is_ime_role(focused_node.role());
        self.platform.focused_accessibility_node.set_if_modified(focused_node);
        if let Some(mode) = mode {
            self.platform.navigation_mode.set(mode);
        }

        let area = layout_node.visible_area();
        self.last_freya_ime_area = Some((
            f64::from(area.min_x()),
            f64::from(area.min_y()),
            f64::from(area.width()),
            f64::from(area.height()),
        ));
        self.apply_ime_state();

        #[cfg(feature = "accessibility")]
        if self.screen_reader.is_on() {
            self.page_a11y
                .splice_into_update(&mut update, &self.accessibility, &self.tree, &title, false);
            self.accessibility_adapter.update_if_active(|| update);
        }
    }

    /// Set the window title and refresh the accessibility label of the root node.
    pub fn set_title(&mut self, title: &str) {
        if self.window.title() == title {
            return;
        }
        self.window.set_title(title);
        self.tree.accessibility_diff.add_or_update(NodeId::ROOT);
        self.accessibility_tasks_for_next_render |= AccessibilityTask::ProcessUpdate { mode: None };
        self.window.request_redraw();
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        mut window_config: WindowConfig,
        active_event_loop: &ActiveEventLoop,
        event_loop_proxy: &EventLoopProxy<NativeEvent>,
        plugins: &mut PluginsManager,
        font_collection: &mut FontCollection,
        font_manager: &FontMgr,
        fallback_fonts: &[Cow<'static, str>],
        gpu_resource_cache_limit: usize,
        graphics_context: &mut GraphicsContext,
    ) -> Self {
        #[cfg(feature = "hotreload")]
        let hot_reload_pending = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut window_attributes = Window::default_attributes()
            .with_resizable(window_config.resizable)
            .with_window_icon(window_config.icon.take())
            .with_visible(false)
            .with_title(window_config.title)
            .with_decorations(window_config.decorations)
            .with_transparent(window_config.transparent)
            .with_inner_size(LogicalSize::<f64>::from(window_config.size));

        if let Some(min_size) = window_config.min_size {
            window_attributes = window_attributes.with_min_inner_size(LogicalSize::<f64>::from(min_size));
        }
        if let Some(max_size) = window_config.max_size {
            window_attributes = window_attributes.with_max_inner_size(LogicalSize::<f64>::from(max_size));
        }
        #[cfg(target_os = "linux")]
        if let Some(app_id) = window_config.app_id.take() {
            use winit::platform::wayland::WindowAttributesExtWayland;
            window_attributes = window_attributes.with_name(&app_id, &app_id);
        }
        #[cfg(target_os = "windows")]
        {
            use winit::platform::windows::WindowAttributesExtWindows;
            window_attributes = window_attributes.with_taskbar_icon(window_config.taskbar_icon.take());
        }
        #[cfg(target_os = "linux")]
        {
            use std::sync::atomic::{AtomicBool, Ordering};
            use winit::platform::startup_notify::{EventLoopExtStartupNotify, WindowAttributesExtStartupNotify};
            // The press that started this program lets its first window come to the front.
            static IS_TOKEN_USED: AtomicBool = AtomicBool::new(false);
            if !IS_TOKEN_USED.swap(true, Ordering::Relaxed)
                && let Some(token) = active_event_loop.read_token_from_env()
            {
                window_attributes = window_attributes.with_activation_token(token);
            }
        }
        if let Some(window_attributes_hook) = window_config.window_attributes_hook.take() {
            window_attributes = window_attributes_hook(window_attributes, active_event_loop);
        }

        let (driver, mut window) = GraphicsDriver::new(
            active_event_loop,
            window_attributes.clone(),
            gpu_resource_cache_limit,
            window_config.renderer,
            graphics_context,
        );

        tracing::info!(
            "Using the {} graphics driver on {}, transparency is {}",
            driver.name(),
            driver.gpu_name().unwrap_or("an unknown GPU"),
            if window_attributes.transparent {
                "enabled"
            } else {
                "disabled"
            }
        );

        crate::take_prewarmed_fonts(font_collection, font_manager);

        crate::backdrop::configure_windows_frameless(&window, !window_config.decorations);

        let backdrop_outcome =
            crate::backdrop::apply_window_backdrop(&window, window_config.backdrop, window_attributes.transparent);
        #[cfg(target_os = "windows")]
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let line = format!(
                "title={:?} driver={} gpu={} transparent={} decorations={} backdrop={:?}\n",
                window.title(),
                driver.name(),
                driver.gpu_name().unwrap_or("unknown"),
                window_attributes.transparent,
                window_config.decorations,
                backdrop_outcome,
            );
            let _ = std::thread::Builder::new()
                .name("zendia-gfx-log".into())
                .spawn(move || {
                    use std::io::Write;
                    let log_dir = std::path::PathBuf::from(local).join("Zendia");
                    let _ = std::fs::create_dir_all(&log_dir);
                    if let Ok(mut f) = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(log_dir.join("graphics-info.log"))
                    {
                        let _ = f.write_all(line.as_bytes());
                    }
                });
        }
        if let crate::backdrop::BackdropOutcome::Failed(reason) = backdrop_outcome {
            tracing::warn!("Could not apply native window backdrop: {reason}");
        }

        if let Some(window_handle_hook) = window_config.window_handle_hook.take() {
            window_handle_hook(&mut window);
        }

        let on_close = window_config.on_close.take();

        let (events_sender, events_receiver) = futures_channel::mpsc::unbounded();

        let app = window_config.app.clone();
        let mut runner = Runner::new({
            let plugins = plugins.clone();
            move || {
                let el = integration(app.clone()).into_element();
                plugins.wrap_root(el)
            }
        });

        let screen_reader = ScreenReader::new();
        runner.provide_root_context(|| screen_reader.clone());

        let (ticker_sender, ticker) = RenderingTicker::new();
        runner.provide_root_context(|| ticker);

        let animation_clock = AnimationClock::new();
        runner.provide_root_context(|| animation_clock.clone());

        runner.provide_root_context(AssetCacher::create);

        let custom_scale_factor = clamp_custom_scale_factor(window_config.custom_scale_factor);
        let scale_factor = window.scale_factor() * custom_scale_factor;

        let mut tree = Tree::default();

        let window_size = window.inner_size().to_logical::<f32>(scale_factor);
        let accent_color_preference = accent_color_preference();
        runner.provide_root_context(TargetPlatform::detect);
        let platform = runner.run_in({
            let event_loop_proxy = event_loop_proxy.clone();
            let window_id = window.id();
            let theme = match window.theme() {
                Some(Theme::Dark) => PreferredTheme::Dark,
                _ => PreferredTheme::Light,
            };
            let is_app_focused = window.has_focus();
            move || PlatformWindow {
                id: u64::from(window_id),
                focused_accessibility_id: State::create(ACCESSIBILITY_ROOT_ID),
                focused_accessibility_node: State::create(accesskit::Node::new(accesskit::Role::Window)),
                root_size: State::create(Size2D::new(window_size.width, window_size.height)),
                scale_factor: State::create(scale_factor),
                custom_scale_factor: State::create(custom_scale_factor),
                navigation_mode: State::create(NavigationMode::NotKeyboard),
                preferred_theme: State::create(theme),
                is_app_focused: State::create(is_app_focused),
                accent_color: State::create(accent_color_preference.accent_color),
                sender: Rc::new(move |user_event| {
                    let _ = event_loop_proxy.send_event(NativeEvent::Window(NativeWindowEvent {
                        window_id,
                        action: NativeWindowEventAction::User(user_event),
                    }));
                }),
            }
        });

        Platform::get().register_window(platform.clone());
        runner.provide_root_context(|| CurrentWindowId(platform.id));
        runner.provide_root_context(|| tree.accessibility_generator.clone());

        runner.provide_root_context(|| font_collection.clone());

        for root_context in window_config.root_contexts {
            runner.run_in(root_context);
        }

        plugins.send(
            PluginEvent::RunnerCreated { runner: &mut runner },
            PluginHandle::new(event_loop_proxy),
        );

        let mut nodes_state = NodesState::default();

        let mutations = runner.sync_and_update();
        let result = tree.apply_mutations(mutations, scale_factor as f32);
        if let Some(strategy) = result.auto_focus {
            tree.accessibility_diff.request_focus(strategy);
        }
        tree.measure_layout(
            (window.inner_size().width as f32, window.inner_size().height as f32).into(),
            font_collection,
            font_manager,
            &events_sender,
            &mut nodes_state,
            scale_factor,
            fallback_fonts,
        );

        #[cfg(feature = "accessibility")]
        let accessibility_adapter =
            Adapter::with_event_loop_proxy(active_event_loop, &window, event_loop_proxy.clone());

        // On Windows `show` does it, once the first frame is drawn.
        #[cfg(not(target_os = "windows"))]
        window.set_visible(true);

        struct TreeHandle(EventLoopProxy<NativeEvent>, WindowId);

        impl ArcWake for TreeHandle {
            fn wake_by_ref(arc_self: &Arc<Self>) {
                _ = arc_self.0.send_event(NativeEvent::Window(NativeWindowEvent {
                    window_id: arc_self.1,
                    action: NativeWindowEventAction::PollRunner,
                }));
            }
        }

        let waker = waker(Arc::new(TreeHandle(event_loop_proxy.clone(), window.id())));

        #[cfg(feature = "hotreload")]
        {
            let event_loop_proxy = event_loop_proxy.clone();
            let window_id = window.id();
            let hot_reload_pending_handler = hot_reload_pending.clone();
            freya_core::hotreload::subsecond::register_handler(Arc::new(move || {
                hot_reload_pending_handler.store(true, std::sync::atomic::Ordering::Release);
                let _ = event_loop_proxy.send_event(NativeEvent::Window(NativeWindowEvent {
                    window_id,
                    action: NativeWindowEventAction::PollRunner,
                }));
            }));
        }

        plugins.send(
            PluginEvent::WindowCreated {
                window: &window,
                font_collection,
                tree: &tree,
                animation_clock: &animation_clock,
                runner: &mut runner,
                graphics_driver: driver.name(),
                gpu_name: driver.gpu_name(),
            },
            PluginHandle::new(event_loop_proxy),
        );

        let initial_display = query_display_metadata(&window);
        let initial_size = window.inner_size();
        let input_interval = input_coalesce_interval(&window);
        // `tree.measure_layout(...)` already ran above; only re-measure on frame 1 if dirty.
        let process_layout_on_next_render = !tree.layout.dirty.is_empty();

        AppWindow {
            runner,
            tree,
            driver,
            window,
            nodes_state,

            mouse_state: ElementState::Released,
            position: CursorPoint::default(),
            cursor_in_window: false,
            modifiers_state: ModifiersState::default(),
            cursor_icon: CursorIcon::default(),
            cursor_visible: true,
            pointer_locked: false,
            pointer_lock_uses_locked_grab: false,
            pointer_lock_saw_raw_motion: false,
            pending_locked_motion: (0.0, 0.0),
            pressed_keys: Vec::new(),

            events_receiver,
            events_sender,

            accessibility: AccessibilityTree::default(),
            #[cfg(feature = "accessibility")]
            accessibility_adapter,
            accessibility_tasks_for_next_render: AccessibilityTask::ProcessUpdate { mode: None },
            #[cfg(feature = "accessibility")]
            screen_reader,
            page_ime: None,
            last_freya_ime_allowed: false,
            last_freya_ime_area: None,
            page_a11y: crate::page_a11y::PageA11yRegistry::default(),
            page_cursors: rustc_hash::FxHashMap::default(),

            process_layout_on_next_render,
            send_mouse_move_on_next_layout: false,
            event_buffer: EventBuffer::new(input_interval),
            immediate_events_pending: false,
            display_metadata: initial_display,
            last_present: None,
            deferred_redraw: None,
            last_unseen_frame: None,
            last_size: initial_size,
            last_gpu_cleanup: None,
            first_unpurged_present: None,
            gpu_cache_purged_idle: false,

            render_callbacks: Vec::new(),

            waker,

            ticker_sender,

            platform,

            animation_clock,

            background: window_config.background,

            dropped_file_paths: Vec::new(),

            on_close,

            window_attributes,
            #[cfg(target_os = "windows")]
            unshown_backdrop: Some(window_config.backdrop),

            renderer: window_config.renderer,

            #[cfg(feature = "hotreload")]
            hot_reload_pending,
        }
    }

    fn resolve_cursor_icon(&self) -> CursorIcon {
        if self.page_cursors.is_empty() {
            return self.tree.cursor_icon(&self.nodes_state);
        }
        let mut best: Option<(i16, CursorIcon)> = None;
        for node_id in self.nodes_state.hovered_nodes() {
            let cursor = self
                .tree
                .elements
                .get(node_id)
                .and_then(|element| element.effect())
                .and_then(|effect| effect.cursor)
                .or_else(|| {
                    self.tree
                        .accessibility_state
                        .get(node_id)
                        .and_then(|state| self.page_cursors.get(&state.a11y_id).copied())
                });
            let Some(cursor) = cursor else {
                continue;
            };
            let layer = self
                .tree
                .layer_state
                .get(node_id)
                .map(|layer_state| layer_state.layer)
                .unwrap_or_default();
            if best.is_none_or(|(best_layer, _)| layer > best_layer) {
                best = Some((layer, cursor));
            }
        }
        best.map(|(_, cursor)| cursor).unwrap_or_default()
    }

    /// Resolve the cursor icon from the hovered nodes and update the window cursor if it changed.
    pub(crate) fn update_cursor_icon(&mut self) {
        if self.pointer_locked || !self.cursor_in_window {
            return;
        }
        let cursor_icon = self.resolve_cursor_icon();
        if cursor_icon != self.cursor_icon {
            self.cursor_icon = cursor_icon;
            self.window.set_cursor(cursor_icon);
        }
        let cursor_visible = self.tree.cursor_visible(&self.nodes_state);
        if cursor_visible != self.cursor_visible {
            self.cursor_visible = cursor_visible;
            self.window.set_cursor_visible(cursor_visible);
        }
    }

    /// Engages or releases OS-level pointer lock (hidden cursor + locked/confined grab) for this window.
    pub(crate) fn set_pointer_locked(&mut self, locked: bool) {
        use winit::window::CursorGrabMode;

        self.pointer_locked = locked;
        self.pointer_lock_saw_raw_motion = false;
        self.pending_locked_motion = (0.0, 0.0);
        if locked {
            self.cursor_visible = false;
            self.window.set_cursor_visible(false);
            if self.window.set_cursor_grab(CursorGrabMode::Locked).is_ok() {
                self.pointer_lock_uses_locked_grab = true;
            } else {
                let _ = self.window.set_cursor_grab(CursorGrabMode::Confined);
                self.pointer_lock_uses_locked_grab = false;
            }
        } else {
            self.pointer_lock_uses_locked_grab = false;
            let _ = self.window.set_cursor_grab(CursorGrabMode::None);
            let visible = self.tree.cursor_visible(&self.nodes_state);
            self.cursor_visible = visible;
            self.window.set_cursor_visible(visible);
            if self.cursor_in_window {
                let cursor_icon = self.resolve_cursor_icon();
                self.cursor_icon = cursor_icon;
                self.window.set_cursor(cursor_icon);
            }
        }
    }

    pub fn window(&self) -> &Window {
        &self.window
    }

    pub fn window_mut(&mut self) -> &mut Window {
        &mut self.window
    }

    pub fn effective_scale_factor(&self) -> f64 {
        self.window.scale_factor() * *self.platform.custom_scale_factor.peek()
    }

    /// Syncs the effective scale factor on [`PlatformWindow`] and invalidates layout.
    pub fn scale_factor_changed(&mut self) {
        let scale_factor = self.effective_scale_factor();
        let size = self.size().to_logical::<f32>(scale_factor);
        self.platform.scale_factor.set(scale_factor);
        self.platform
            .root_size
            .set_if_modified(Size2D::new(size.width, size.height));
        self.process_layout_on_next_render = true;
        self.tree.set_scale_factor(scale_factor as f32);
        self.tree.layout.reset();
        self.tree.text_cache.reset();
        self.window.request_redraw();
    }

    /// Shows the window, which has its first frame by now. Shown any earlier, it opened as an empty pane, and the
    /// opening animation of Windows moved that instead of the browser.
    #[cfg(target_os = "windows")]
    pub(crate) fn show(&mut self) {
        let Some(backdrop) = self.unshown_backdrop.take() else {
            return;
        };
        self.window.set_visible(true);
        // Only re-apply DWM backdrop if `set_visible(true)` actually cleared it so Windows' open animation isn't
        // interrupted by a redundant DirectComposition visual-tree rebuild.
        let _ = crate::backdrop::ensure_window_backdrop_after_show(
            &self.window,
            backdrop,
            self.window_attributes.transparent,
        );
    }

    /// Whether nothing of the window can be seen, as Windows tells of a window in the taskbar: it has no size there.
    pub(crate) fn has_no_area(&self) -> bool {
        let size = self.window.inner_size();
        size.width == 0 || size.height == 0
    }

    /// The size to lay out and draw at. A window in the taskbar keeps the one it had, and will have again. With the
    /// 0 by 0 it has there, web pages were laid out anew twice, and stayed blank until they had drawn themselves again.
    pub(crate) fn size(&self) -> winit::dpi::PhysicalSize<u32> {
        if self.has_no_area() {
            self.last_size
        } else {
            self.window.inner_size()
        }
    }

    /// Draws at `size` from now on, the size the window got.
    pub(crate) fn take_size(&mut self, size: winit::dpi::PhysicalSize<u32>) -> Result<(), crate::drivers::DriverError> {
        if size.width == 0 || size.height == 0 {
            self.driver.on_minimized();
            return Ok(());
        }
        if size == self.last_size {
            return Ok(());
        }
        self.last_size = size;
        let resized = self.driver.resize(size);
        self.window.request_redraw();
        self.process_layout_on_next_render = true;
        self.tree.layout.clear_dirty();
        self.tree.layout.invalidate(NodeId::ROOT);
        resized
    }

    pub(crate) fn poll_runner(&mut self, plugins: &mut PluginsManager, handle: PluginHandle) -> bool {
        let mut context = std::task::Context::from_waker(&self.waker);

        #[cfg(feature = "hotreload")]
        let hotreload_triggered = self.hot_reload_pending.swap(false, std::sync::atomic::Ordering::AcqRel);
        #[cfg(feature = "hotreload")]
        if hotreload_triggered {
            self.runner.reload();
        }

        while let std::task::Poll::Ready(Some(chunk)) = self.events_receiver.poll_next_unpin(&mut context) {
            match chunk {
                EventsChunk::Processed(processed) => {
                    EventsExecutorAdapter {
                        runner: &mut self.runner,
                    }
                    .run(&mut self.nodes_state, processed);
                }
                EventsChunk::Batch(events) => {
                    for event in events {
                        self.runner
                            .handle_event(event.node_id, event.name, event.data, event.bubbles);
                    }
                }
            }
        }

        {
            let mut observer = plugins.tasks_poll_observer(&self.window, handle.clone());
            let future = std::pin::pin!(self.runner.handle_events_with(&mut observer));
            if future.poll(&mut context).is_ready() {
                self.waker.wake_by_ref();
            }
        }
        self.runner
            .handle_events_immediately_with(&mut plugins.tasks_poll_observer(&self.window, handle.clone()));

        plugins.send(
            PluginEvent::StartedUpdatingTree {
                window: &self.window,
                tree: &self.tree,
            },
            handle.clone(),
        );
        let mutations = self.runner.sync_and_update();
        let scale_factor = self.effective_scale_factor() as f32;
        let result = self
            .runner
            .run_in(|| self.tree.apply_mutations(mutations, scale_factor));
        self.update_cursor_icon();
        let needs_redraw = result.needs_render || result.needs_accessibility;
        let has_dirty_layout = !self.tree.layout.dirty.is_empty();
        if !has_dirty_layout && !self.tree.events.is_empty() {
            let _ = self
                .events_sender
                .unbounded_send(EventsChunk::Batch(std::mem::take(&mut self.tree.events)));
        }
        self.process_layout_on_next_render |= has_dirty_layout;
        #[cfg(feature = "hotreload")]
        let needs_redraw = {
            self.process_layout_on_next_render |= hotreload_triggered;
            needs_redraw || hotreload_triggered
        };
        if result.needs_accessibility {
            self.accessibility_tasks_for_next_render |= AccessibilityTask::ProcessUpdate { mode: None };
        }
        if let Some(strategy) = result.auto_focus {
            handle.send_event_loop_event(NativeEvent::Window(NativeWindowEvent {
                window_id: self.window.id(),
                action: NativeWindowEventAction::User(UserEvent::FocusAccessibilityNode(strategy)),
            }));
        }
        plugins.send(
            PluginEvent::FinishedUpdatingTree {
                window: &self.window,
                tree: &self.tree,
            },
            handle,
        );
        needs_redraw
    }

    pub(crate) fn measure_layout(
        &mut self,
        font_collection: &mut FontCollection,
        font_manager: &FontMgr,
        fallback_fonts: &[Cow<'static, str>],
        plugins: &mut PluginsManager,
        handle: PluginHandle,
    ) {
        if !self.process_layout_on_next_render {
            return;
        }
        plugins.send(
            PluginEvent::StartedMeasuringLayout {
                window: &self.window,
                tree: &self.tree,
            },
            handle.clone(),
        );
        let size = self.size();
        let size = Size2D::new(size.width as f32, size.height as f32);
        let scale_factor = self.effective_scale_factor();
        self.tree.measure_layout(
            size,
            font_collection,
            font_manager,
            &self.events_sender,
            &mut self.nodes_state,
            scale_factor,
            fallback_fonts,
        );
        self.platform.root_size.set_if_modified(size / scale_factor as f32);
        self.process_layout_on_next_render = false;
        plugins.send(
            PluginEvent::FinishedMeasuringLayout {
                window: &self.window,
                tree: &self.tree,
            },
            handle,
        );
        if std::mem::take(&mut self.send_mouse_move_on_next_layout) && self.cursor_in_window {
            self.event_buffer.push(
                [PlatformEvent::Mouse {
                    name: MouseEventName::MouseMove,
                    cursor: self.position,
                    button: None,
                }],
                Instant::now(),
            );
        }
    }

    /// Applies buffered input and synchronizes its UI updates and layout.
    pub(crate) fn process_buffered_events(
        &mut self,
        font_collection: &mut FontCollection,
        font_manager: &FontMgr,
        fallback_fonts: &[Cow<'static, str>],
        plugins: &mut PluginsManager,
        handle: PluginHandle,
    ) -> bool {
        let mut needs_redraw = false;
        if self.process_layout_on_next_render {
            self.measure_layout(font_collection, font_manager, fallback_fonts, plugins, handle.clone());
        }

        for event in self.event_buffer.take(Instant::now()) {
            self.process_platform_event(event, plugins, handle.clone());
        }

        needs_redraw |= self.poll_runner(plugins, handle.clone());
        self.measure_layout(font_collection, font_manager, fallback_fonts, plugins, handle);
        needs_redraw
    }

    /// Queues input for immediate processing at the end of the current winit event batch while
    /// still coalescing consecutive pointer/wheel motion samples within the batch.
    pub(crate) fn queue_platform_events(&mut self, platform_events: Vec<PlatformEvent>) {
        if !platform_events.is_empty() {
            self.immediate_events_pending = true;
        }
        self.event_buffer.push(platform_events, Instant::now());
    }

    /// Re-reads the window's monitor metadata and returns `Some((display_id, refresh_rate_fps))`
    /// if the display ID or refresh rate changed.
    pub(crate) fn sync_display_metadata(&mut self) -> Option<(u64, f64)> {
        let current = query_display_metadata(&self.window)?;
        if self.display_metadata == Some(current) {
            return None;
        }
        self.display_metadata = Some(current);
        Some((current.0, current.1 as f64 / 1000.0))
    }

    fn process_platform_event(
        &mut self,
        platform_event: PlatformEvent,
        plugins: &mut PluginsManager,
        handle: PluginHandle,
    ) {
        self.send_mouse_move_on_next_layout |= matches!(platform_event, PlatformEvent::Wheel { .. });
        let mut platform_events = vec![platform_event];
        plugins.send(
            PluginEvent::StartedMeasuringEvents {
                window: &self.window,
                tree: &self.tree,
            },
            handle.clone(),
        );

        let mut events_measurer_adapter = EventsMeasurerAdapter {
            scale_factor: self.effective_scale_factor(),
            tree: &mut self.tree,
        };
        let processed_events = events_measurer_adapter.run(
            &mut platform_events,
            &mut self.nodes_state,
            self.accessibility.focused_node_id(),
        );
        plugins.send(
            PluginEvent::FinishedMeasuringEvents {
                window: &self.window,
                tree: &self.tree,
            },
            handle,
        );

        EventsExecutorAdapter {
            runner: &mut self.runner,
        }
        .run(&mut self.nodes_state, processed_events);
    }

    /// Sets the custom scale factor, clamped to a reasonable range.
    pub fn set_custom_scale_factor(&mut self, custom_scale_factor: f64) {
        let clamped = clamp_custom_scale_factor(custom_scale_factor);
        if (clamped - *self.platform.custom_scale_factor.peek()).abs() < f64::EPSILON {
            return;
        }
        self.platform.custom_scale_factor.set(clamped);
        self.scale_factor_changed();
    }
}

fn monitor_display_id(window: &Window, monitor: &winit::monitor::MonitorHandle) -> u64 {
    #[cfg(target_os = "windows")]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
        if let Ok(handle) = window.window_handle()
            && let RawWindowHandle::Win32(win32) = handle.as_raw()
        {
            let hwnd = win32.hwnd.get() as *mut core::ffi::c_void;
            // SAFETY: `hwnd` is the live Win32 handle owned by `window`. Ladybird's Windows
            // `VSyncScheduler` casts `display_id` directly to `HMONITOR` to match DXGI outputs
            // for hardware `WaitForVBlank()`.
            let hmonitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
            let raw = hmonitor as usize as u64;
            if raw != 0 {
                return raw;
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = window;

    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    if let Some(name) = monitor.name() {
        name.hash(&mut hasher);
    } else {
        let pos = monitor.position();
        let size = monitor.size();
        (pos.x, pos.y, size.width, size.height).hash(&mut hasher);
    }
    let id = (hasher.finish() as u32) & 0x7FFF_FFFF;
    u64::from(if id == 0 { 1 } else { id })
}

pub(crate) fn query_display_metadata(window: &Window) -> Option<(u64, u32)> {
    let monitor = window
        .current_monitor()
        .or_else(|| window.primary_monitor())
        .or_else(|| window.available_monitors().next())?;
    let refresh_rate = monitor
        .refresh_rate_millihertz()
        .filter(|refresh_rate| *refresh_rate > 1_000)
        .unwrap_or(60_000);
    let display_id = monitor_display_id(window, &monitor);
    DISPLAY_ID.store(display_id, Ordering::Relaxed);
    DISPLAY_REFRESH_MILLIHERTZ.store(refresh_rate, Ordering::Relaxed);
    Some((display_id, refresh_rate))
}

#[allow(dead_code)]
pub(crate) fn frame_interval(window: &Window) -> Duration {
    let cached = DISPLAY_REFRESH_MILLIHERTZ.load(Ordering::Relaxed);
    let refresh_rate = if cached > 0 {
        cached
    } else {
        query_display_metadata(window).map(|(_, rate)| rate).unwrap_or(60_000)
    };
    let cap = FRAME_RATE_CAP_MILLIHERTZ.load(Ordering::Relaxed);
    let rate = if cap > 0 { refresh_rate.min(cap) } else { refresh_rate };
    Duration::from_secs_f64(1000.0 / rate as f64)
}

/// Zero-delay intra-batch coalescing window: consecutive `CursorMoved` / `MouseWheel` events
/// delivered within the same winit event-loop turn coalesce in `EventBuffer`, and flush immediately
/// on `about_to_wait` without introducing an artificial timer delay.
pub(crate) fn input_coalesce_interval(_window: &Window) -> Duration {
    Duration::ZERO
}

static DISPLAY_ID: AtomicU64 = AtomicU64::new(0);
static DISPLAY_REFRESH_MILLIHERTZ: AtomicU32 = AtomicU32::new(0);
static FRAME_RATE_CAP_MILLIHERTZ: AtomicU32 = AtomicU32::new(0);

/// The refresh rate of the display the app's windows were last on, in frames per second, once a window has shown.
pub fn display_refresh_rate() -> Option<f64> {
    let millihertz = DISPLAY_REFRESH_MILLIHERTZ.load(Ordering::Relaxed);
    (millihertz > 0).then(|| millihertz as f64 / 1000.0)
}

/// The stable display ID and refresh rate (in FPS) of the display the app's windows were last on.
pub fn display_metadata() -> Option<(u64, f64)> {
    let millihertz = DISPLAY_REFRESH_MILLIHERTZ.load(Ordering::Relaxed);
    (millihertz > 0).then(|| (DISPLAY_ID.load(Ordering::Relaxed), millihertz as f64 / 1000.0))
}

/// Caps how often windows draw and take input (`None`: as often as the display refreshes).
pub fn set_frame_rate_cap(frames_per_second: Option<f64>) {
    let millihertz = frames_per_second
        .filter(|fps| fps.is_finite() && *fps >= 1.0)
        .map_or(0, |fps| (fps * 1000.0).round() as u32);
    FRAME_RATE_CAP_MILLIHERTZ.store(millihertz, Ordering::Relaxed);
}

/// The least time between two frames under the cap, when the cap is below the display's rate.
pub(crate) fn capped_frame_interval() -> Option<Duration> {
    let cap = FRAME_RATE_CAP_MILLIHERTZ.load(Ordering::Relaxed);
    if cap == 0 {
        return None;
    }
    let display = DISPLAY_REFRESH_MILLIHERTZ.load(Ordering::Relaxed);
    if display > 0 && display <= cap {
        return None;
    }
    // A little under the interval, so a frame that lands just early on the display's own timing isn't held a whole
    // display frame longer.
    Some(Duration::from_secs_f64(0.97 / (cap as f64 / 1000.0)))
}

static CACHED_PREFERENCES: std::sync::RwLock<Option<mundy::Preferences>> = std::sync::RwLock::new(None);

pub(crate) fn update_cached_preferences(prefs: mundy::Preferences) {
    if let Ok(mut guard) = CACHED_PREFERENCES.write() {
        *guard = Some(prefs);
    }
}

fn accent_color_preference() -> mundy::Preferences {
    // Never block startup on a synchronous D-Bus portal / WinRT query; `subscribe_preferences`
    // delivers the live OS accent color asynchronously right after window creation and populates
    // `CACHED_PREFERENCES` for subsequent windows.
    CACHED_PREFERENCES
        .read()
        .ok()
        .and_then(|guard| *guard)
        .unwrap_or_default()
}
