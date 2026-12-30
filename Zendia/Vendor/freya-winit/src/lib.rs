pub mod reexports {
    pub use winit;
}

use std::sync::Arc;

use freya_core::{
    integration::GlobalContexts,
    prelude::{GlobalTasks, Platform},
};

use crate::{
    config::LaunchConfig,
    drivers::GraphicsContext,
    renderer::{LaunchProxy, NativeEvent, NativeGenericEvent, WinitRenderer},
};
mod accessibility;
pub mod backdrop;
mod clipboard;
pub mod config;
pub mod dnd;
mod drivers;
pub mod extensions;
pub mod integration;
pub mod macos_dnd;
pub mod macos_gestures;
pub mod page_a11y;
pub mod page_ime;
pub mod plugins;
pub mod renderer;
#[cfg(feature = "tray")]
mod tray_icon;
#[cfg(target_os = "linux")]
pub(crate) mod wayland_dnd;
mod window;
pub mod windows_dnd;
#[cfg(all(any(target_os = "linux", target_os = "windows"), feature = "gpu"))]
pub use drivers::keep_shaders_in;
#[cfg(all(target_os = "linux", feature = "gpu"))]
pub use drivers::{DmaBufImportParams, ImportedDmaBuf, import_dmabuf};
#[cfg(all(target_os = "windows", feature = "gpu"))]
pub use drivers::{ImportedD3DTexture, import_d3d_shared_texture, supports_d3d_shared_texture_presentation};
pub use drivers::{
    PresentationGpuInfo, probe_presentation_gpu, supports_dmabuf_presentation, supports_gpu_presentation,
};
pub use window::{display_metadata, display_refresh_rate, set_frame_rate_cap};
mod winit_mappings;
#[cfg(target_os = "linux")]
pub(crate) mod x11_dnd;

pub use extensions::*;
use futures_util::task::{ArcWake, waker};

use crate::winit::event_loop::EventLoopProxy;

pub mod winit {
    pub use winit::*;
}

pub use accesskit;

#[cfg(feature = "tray")]
pub mod tray {
    pub use tray_icon::*;

    pub use crate::tray_icon::*;
}

/// Takes the fonts of the system from the warm-up thread to the UI thread, before anything there looks a font up.
/// Skia counts their owners atomically, and only one thread at a time ever has them.
struct SendFontCollection(freya_engine::prelude::FontCollection);
// SAFETY: Created exclusively on the prewarm thread and moved once to the UI thread before use.
unsafe impl Send for SendFontCollection {}

static PREWARMED_FONTS: std::sync::OnceLock<std::sync::Mutex<Option<std::thread::JoinHandle<SendFontCollection>>>> =
    std::sync::OnceLock::new();

/// Puts the fonts of the warm-up thread in place, if there is one that still has them, and waits until it's done.
///
/// `embedded` are the fonts the app brings along. They go before the system's.
pub(crate) fn take_prewarmed_fonts(
    fonts: &mut freya_engine::prelude::FontCollection,
    embedded: &freya_engine::prelude::FontMgr,
) {
    let Some(handle) = PREWARMED_FONTS
        .get()
        .and_then(|slot| slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take())
    else {
        return;
    };
    *fonts = match handle.join() {
        Ok(SendFontCollection(fonts)) => fonts,
        Err(_) => system_fonts(),
    };
    add_embedded_fonts(fonts, embedded);
    // The thread doesn't know of an embedded font that has the name of one it looked up.
    if freya_core::style::default_fonts::default_fonts()
        .iter()
        .any(|family| embedded.match_family(family).count() > 0)
    {
        fonts.clear_caches();
    }
}

fn add_embedded_fonts(fonts: &mut freya_engine::prelude::FontCollection, embedded: &freya_engine::prelude::FontMgr) {
    fonts.set_dynamic_font_manager(embedded.clone());
    fonts.paragraph_cache_mut().turn_on(true);
}

/// A collection with the fonts of the system.
fn system_fonts() -> freya_engine::prelude::FontCollection {
    let mut fonts = freya_engine::prelude::FontCollection::new();
    fonts.set_default_font_manager(freya_engine::prelude::FontMgr::default(), None);
    fonts
}

/// Looks up the default fonts in the weights the first frame is drawn with. The collection keeps the answers. Each
/// lookup goes through all the files of a font family, which are often more than a hundred.
fn look_up_default_fonts(fonts: &freya_engine::prelude::FontCollection) {
    use freya_engine::prelude::{FontStyle, ParagraphBuilder, ParagraphStyle, Slant, TextStyle, Weight, Width};

    let families = freya_core::style::default_fonts::default_fonts();
    for weight in [Weight::NORMAL, Weight::MEDIUM, Weight::SEMI_BOLD] {
        let mut style = TextStyle::new();
        style.set_font_families(&families);
        style.set_font_style(FontStyle::new(weight, Width::NORMAL, Slant::Upright));
        let mut paragraph_style = ParagraphStyle::new();
        paragraph_style.set_text_style(&style);
        let mut builder = ParagraphBuilder::new(&paragraph_style, fonts);
        builder.push_style(&style);
        builder.add_text("Aa");
        builder.build().layout(f32::MAX);
    }
}

/// Pre-warms expensive platform GPU/font singletons on background threads so they overlap
/// with out-of-process Hub initialization instead of stalling first window creation.
pub fn prewarm_startup() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // Fontconfig (or DirectWrite on Windows) reads the fonts of the system and finds the default ones while the Hub
        // starts. `launch_inner()` goes on with the result.
        if let Ok(handle) = std::thread::Builder::new().name("freya-font-prewarm".into()).spawn(|| {
            let fonts = system_fonts();
            look_up_default_fonts(&fonts);
            SendFontCollection(fonts)
        }) {
            let _ = PREWARMED_FONTS.set(std::sync::Mutex::new(Some(handle)));
        }

        std::thread::Builder::new()
            .name("freya-gpu-prewarm".into())
            .spawn(|| {
                #[cfg(target_os = "windows")]
                {
                    drivers::prewarm_angle();
                }
                #[cfg(target_os = "linux")]
                {
                    drivers::prewarm_vulkan_loader();
                }
            })
            .ok();
    });
}

/// Loads the GPU's driver on a background thread, ahead of the first window.
///
/// NB: Call this once the processes that the first window waits for are started. A process can't start while a library
///     is being loaded, and this one is large.
#[cfg(target_os = "linux")]
pub fn prewarm_gpu_driver() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        std::thread::Builder::new()
            .name("freya-gpu-driver".into())
            .spawn(drivers::prewarm_vulkan_driver)
            .ok();
    });
}

/// Requests a redraw directly within the current `PollFutures` event-loop turn on the UI thread,
/// skipping an extra `EventLoopProxy` round-trip when incoming page frames arrive from Hub.
/// Returns `false` if called outside `PollFutures`, in which case callers fall back to `window.request_redraw()`.
pub fn request_redraw_immediate(window_id: winit::window::WindowId) -> bool {
    renderer::try_request_redraw_immediate(window_id)
}

/// Launch the application.
///
/// If a custom event loop was provided via [`LaunchConfig::with_event_loop`], it will be used.
/// Otherwise a default one is created.
pub fn launch(#[allow(unused_mut)] mut launch_config: LaunchConfig) {
    #[cfg(all(not(debug_assertions), not(target_os = "android")))]
    {
        let panic_handler = launch_config.panic_handler.take();
        let run_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            launch_inner(launch_config);
        }));
        if let Err(panic_payload) = run_result {
            let description = panic_payload
                .downcast_ref::<&str>()
                .map(|message| message.to_string())
                .or_else(|| panic_payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "The application panicked.".to_string());
            if let Some(panic_handler) = panic_handler {
                panic_handler(description);
                std::process::exit(1);
            }
            rfd::MessageDialog::new()
                .set_title("Fatal Error")
                .set_description(&description)
                .set_level(rfd::MessageLevel::Error)
                .show();
            std::process::exit(1);
        }
    }

    #[cfg(any(debug_assertions, target_os = "android"))]
    launch_inner(launch_config);
}

fn launch_inner(mut launch_config: LaunchConfig) {
    use std::collections::HashMap;

    use freya_engine::prelude::{FontCollection, FontMgr, SkData, TypefaceFontProvider, register_font_typeface};
    use winit::event_loop::EventLoop;

    let event_loop = launch_config.event_loop.take().unwrap_or_else(|| {
        EventLoop::<NativeEvent>::with_user_event()
            .build()
            .expect("Failed to create event loop.")
    });

    let proxy = event_loop.create_proxy();
    crate::page_ime::maybe_spawn_test_ime_hook(proxy.clone());

    let font_mgr = FontMgr::custom_empty().unwrap_or_default();
    let mut provider = TypefaceFontProvider::new();
    for (font_name, font_data) in &launch_config.embedded_fonts {
        let typeface = font_mgr
            .new_from_data(SkData::new_copy(font_data), None)
            .unwrap_or_else(|| panic!("Failed to load font {font_name}."));
        register_font_typeface(&mut provider, font_name.as_ref(), typeface);
    }
    let font_mgr: FontMgr = provider.clone().into();
    // The first window takes the fonts of the warm-up thread, which may still be at it, once it needs them.
    let mut font_collection = if PREWARMED_FONTS.get().is_some() {
        FontCollection::new()
    } else {
        system_fonts()
    };
    add_embedded_fonts(&mut font_collection, &font_mgr);

    struct FuturesWaker(EventLoopProxy<NativeEvent>);

    impl ArcWake for FuturesWaker {
        fn wake_by_ref(arc_self: &Arc<Self>) {
            _ = arc_self
                .0
                .send_event(NativeEvent::Generic(NativeGenericEvent::PollFutures));
        }
    }

    let waker = waker(Arc::new(FuturesWaker(proxy.clone())));

    #[cfg(feature = "hotreload")]
    freya_core::hotreload::connect_subsecond();

    let global_contexts = GlobalContexts::register();
    global_contexts.insert_context(Platform::new({
        let proxy = proxy.clone();
        move |event| {
            let _ = proxy.send_event(NativeEvent::Generic(NativeGenericEvent::User(event)));
        }
    }));
    let clipboard_bundle = crate::clipboard::create_clipboard(event_loop.owned_display_handle(), proxy.clone());
    global_contexts.insert_context(clipboard_bundle.clipboard);
    #[cfg(target_os = "linux")]
    let wayland_dnd = clipboard_bundle.wayland_dnd;
    #[cfg(target_os = "linux")]
    let x11_dnd = {
        use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
        let is_x11 = event_loop
            .owned_display_handle()
            .display_handle()
            .ok()
            .is_some_and(|h| matches!(h.as_raw(), RawDisplayHandle::Xlib(_) | RawDisplayHandle::Xcb(_)));
        if is_x11 {
            crate::x11_dnd::X11DndManager::new(proxy.clone())
        } else {
            None
        }
    };
    for insert_global in launch_config.globals {
        insert_global(&global_contexts);
    }

    let global_tasks = global_contexts.insert_context(GlobalTasks::new(waker));
    for task in launch_config.tasks {
        global_tasks.spawn(task(LaunchProxy(proxy.clone())));
    }

    let mut renderer = WinitRenderer {
        windows: HashMap::default(),
        global_contexts,
        #[cfg(feature = "tray")]
        tray: launch_config.tray,
        #[cfg(feature = "tray")]
        tray_icon: None,
        resumed: false,
        proxy,
        font_provider: provider,
        font_manager: font_mgr,
        font_collection,
        windows_configs: launch_config.windows_configs,
        plugins: launch_config.plugins,
        fallback_fonts: launch_config.fallback_fonts,
        exit_on_close: launch_config.exit_on_close,
        gpu_resource_cache_limit: launch_config.gpu_resource_cache_limit,
        graphics_context: GraphicsContext::default(),
        #[cfg(target_os = "linux")]
        wayland_dnd,
        #[cfg(target_os = "linux")]
        x11_dnd,
        active_outgoing_drag_window: None,
        pointer_locked_window: None,
        fence_poll_backoff_ms: 4,
        #[cfg(target_os = "linux")]
        saw_os_window_event: false,
    };

    #[cfg(feature = "tray")]
    {
        use crate::tray::{TrayEvent, TrayIconEvent, menu::MenuEvent};

        let proxy = renderer.proxy.clone();
        MenuEvent::set_event_handler(Some(move |event| {
            let _ = proxy.send_event(NativeEvent::Tray(TrayEvent::Menu(event)));
        }));
        let proxy = renderer.proxy.clone();
        TrayIconEvent::set_event_handler(Some(move |event| {
            let _ = proxy.send_event(NativeEvent::Tray(TrayEvent::Icon(event)));
        }));
    }

    event_loop.run_app(&mut renderer).unwrap();
}
