use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
};

use freya_core::{
    integration::*,
    metrics::Metrics,
};
use freya_engine::prelude::{
    Canvas,
    FontCollection,
};
pub use keyboard_types::{
    Code,
    Key,
    Modifiers,
};
use winit::{
    event_loop::EventLoopProxy,
    window::{
        Window,
        WindowId,
    },
};

use crate::renderer::{
    NativeEvent,
    NativeWindowEvent,
    NativeWindowEventAction,
};

#[derive(Clone)]
pub struct PluginHandle {
    pub proxy: EventLoopProxy<NativeEvent>,
}

impl PluginHandle {
    pub fn new(proxy: &EventLoopProxy<NativeEvent>) -> Self {
        Self {
            proxy: proxy.clone(),
        }
    }

    /// Emit a [PlatformEvent]. Useful to simulate certain events.
    pub fn send_platform_event(&self, event: PlatformEvent, window_id: WindowId) {
        self.proxy
            .send_event(NativeEvent::Window(NativeWindowEvent {
                window_id,
                action: NativeWindowEventAction::PlatformEvent(event),
            }))
            .ok();
    }

    /// Emit a [NativeEvent].
    pub fn send_event_loop_event(&self, event: NativeEvent) {
        self.proxy.send_event(event).ok();
    }
}

/// Manages all loaded plugins.
#[derive(Default, Clone)]
pub struct PluginsManager {
    plugins: Rc<RefCell<HashMap<&'static str, Box<dyn FreyaPlugin>>>>,
}

impl PluginsManager {
    /// Add a plugin by its ID. First insert wins.
    pub fn add_plugin(&mut self, plugin: impl FreyaPlugin + 'static) {
        self.plugins
            .borrow_mut()
            .entry(plugin.plugin_id())
            .or_insert(Box::new(plugin));
    }

    pub fn send(&mut self, mut event: PluginEvent, handle: PluginHandle) {
        for plugin in self.plugins.borrow_mut().values_mut() {
            plugin.on_event(&mut event, handle.clone())
        }
    }

    /// Observer reporting every tasks polling batch of a [Runner] as plugin events.
    pub fn tasks_poll_observer<'a>(
        &'a mut self,
        window: &'a Window,
        handle: PluginHandle,
    ) -> impl FnMut(TasksPollStage) + 'a {
        move |stage| {
            let event = match stage {
                TasksPollStage::Started => PluginEvent::StartedPollingTasks { window },
                TasksPollStage::Finished => PluginEvent::FinishedPollingTasks { window },
            };
            self.send(event, handle.clone())
        }
    }

    /// Compose the root element through all plugins' root components.
    pub fn wrap_root(&self, mut root: Element) -> Element {
        for plugin in self.plugins.borrow().values() {
            root = plugin.root_component(root);
        }
        root
    }
}

/// Event emitted to Plugins.
pub enum PluginEvent<'a> {
    /// A runner just got created.
    RunnerCreated {
        runner: &'a mut Runner,
    },
    /// A Window just got created.
    WindowCreated {
        window: &'a Window,
        font_collection: &'a FontCollection,
        tree: &'a Tree,
        animation_clock: &'a AnimationClock,
        runner: &'a mut Runner,
        graphics_driver: &'static str,
        gpu_name: Option<&'a str>,
    },

    /// The graphics driver was rebuilt at runtime.
    GraphicsDriverChanged {
        window: &'a Window,
        graphics_driver: &'static str,
        gpu_name: Option<&'a str>,
    },

    /// A Window just got closed.
    WindowClosed {
        window: &'a Window,
        tree: &'a Tree,
    },

    /// After having rendered, presented and everything else.
    AfterRedraw {
        window: &'a Window,
        font_collection: &'a FontCollection,
        tree: &'a Tree,
    },

    /// Before presenting the canvas to the window.
    BeforePresenting {
        window: &'a Window,
        font_collection: &'a FontCollection,
        tree: &'a Tree,
    },

    /// After presenting the canvas to the window.
    AfterPresenting {
        window: &'a Window,
        font_collection: &'a FontCollection,
        tree: &'a Tree,
    },

    /// Before starting to render the app to the Canvas.
    BeforeRender {
        window: &'a Window,
        canvas: &'a Canvas,
        font_collection: &'a FontCollection,
        tree: &'a Tree,
    },

    /// After rendering the app to the Canvas.
    AfterRender {
        window: &'a Window,
        canvas: &'a Canvas,
        font_collection: &'a FontCollection,
        tree: &'a Tree,
        animation_clock: &'a AnimationClock,
        metrics: Metrics,
    },

    /// Before starting to measure the layout.
    StartedMeasuringLayout {
        window: &'a Window,
        tree: &'a Tree,
    },

    /// After measuringg the layout.
    FinishedMeasuringLayout {
        window: &'a Window,
        tree: &'a Tree,
    },

    /// Before starting to process the queued events.
    StartedMeasuringEvents {
        window: &'a Window,
        tree: &'a Tree,
    },

    /// After processing the queued events.
    FinishedMeasuringEvents {
        window: &'a Window,
        tree: &'a Tree,
    },

    StartedUpdatingTree {
        window: &'a Window,
        tree: &'a Tree,
    },

    FinishedUpdatingTree {
        window: &'a Window,
        tree: &'a Tree,
    },

    /// Before starting to poll a batch of async tasks.
    StartedPollingTasks {
        window: &'a Window,
    },

    /// After polling a batch of async tasks.
    FinishedPollingTasks {
        window: &'a Window,
    },

    BeforeAccessibility {
        window: &'a Window,
        font_collection: &'a FontCollection,
        tree: &'a Tree,
    },

    AfterAccessibility {
        window: &'a Window,
        font_collection: &'a FontCollection,
        tree: &'a Tree,
    },

    /// A keyboard input was received.
    KeyboardInput {
        window: &'a Window,
        key: Key,
        code: Code,
        modifiers: Modifiers,
        is_pressed: bool,
    },

    /// A touchpad pinch-to-zoom gesture event (logical window cursor coordinates).
    PinchGesture {
        window: &'a Window,
        delta: f64,
        phase: freya_core::events::data::TouchPhase,
        cursor: torin::prelude::CursorPoint,
        modifiers: Modifiers,
    },

    /// A two-finger double-tap / smart-magnify gesture (macOS `WindowEvent::DoubleTapGesture`).
    DoubleTapGesture {
        window: &'a Window,
        cursor: torin::prelude::CursorPoint,
        modifiers: Modifiers,
    },

    /// A three-finger vertical swipe gesture (`direction_up == true` -> top, `false` -> bottom).
    VerticalSwipeGesture {
        window: &'a Window,
        direction_up: bool,
        cursor: torin::prelude::CursorPoint,
        modifiers: Modifiers,
    },

    /// An incoming external drag-and-drop event (files, links, or text).
    ExternalDnd {
        window: &'a Window,
        event: crate::dnd::ExternalDndEvent,
    },

    /// Live status update from an active outgoing OS drag session.
    OutgoingDragStatus {
        status: crate::dnd::OutgoingDragStatus,
    },

    /// A winit IME event routed to a focused web page (`page_ime` override is enabled).
    Ime {
        window: &'a Window,
        event: crate::page_ime::PageImeEvent,
    },

    /// An assistive technology (e.g. AT-SPI screen reader) requested the initial AccessKit tree.
    AccessibilityActivated {
        window: &'a Window,
    },

    /// Assistive technology disconnected from the window's AccessKit adapter.
    AccessibilityDeactivated {
        window: &'a Window,
    },

    /// An assistive technology invoked an AccessKit action on a spliced web-page node.
    PageAccessibilityAction {
        window: &'a Window,
        event: crate::page_a11y::PageA11yActionEvent,
    },

    /// A window's display identity or refresh rate changed (initial map, monitor move, or display mode change).
    DisplayMetadataChanged {
        window: &'a Window,
        display_id: u64,
        refresh_rate_fps: f64,
    },

    /// A window's keyboard modifier state changed (including compositor-grabbed shortcuts and focus loss).
    ModifiersChanged {
        window: &'a Window,
        modifiers: Modifiers,
    },

    /// Relative mouse motion (`DeviceEvent::MouseMotion`) while this focused window holds pointer lock.
    LockedPointerMotion {
        window: &'a Window,
        delta: (f64, f64),
        scale_factor: f64,
    },

    /// Mouse button press/release routed directly to the pointer-locked page without chrome hit-testing.
    LockedPointerMouseInput {
        window: &'a Window,
        button: freya_core::events::data::MouseButton,
        is_pressed: bool,
    },

    /// Mouse wheel event routed directly to the pointer-locked page without chrome hit-testing.
    LockedPointerWheel {
        window: &'a Window,
        delta: (f64, f64),
        source: freya_core::events::data::WheelSource,
        phase: freya_core::events::data::TouchPhase,
        scale_factor: f64,
    },
}

/// Skeleton for Freya plugins.
pub trait FreyaPlugin {
    /// Unique identifier for this plugin. Used for deduplication.
    fn plugin_id(&self) -> &'static str;

    /// React on events emitted by Freya.
    fn on_event(&mut self, event: &mut PluginEvent, handle: PluginHandle);

    /// Wrap the root element with a custom component.
    /// Called during window creation. The default implementation returns the element unchanged.
    fn root_component(&self, root: Element) -> Element {
        root
    }
}
