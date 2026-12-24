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

/// Pre-warms expensive platform GPU/font singletons on a background thread so they overlap
/// with out-of-process Hub initialization instead of stalling first window creation.
pub fn prewarm_startup() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        std::thread::Builder::new()
            .name("freya-prewarm".into())
            .spawn(|| {
                // On Windows, DirectWrite and ANGLE DLLs / D3D11 EGLDisplay are process-global singletons.
                // On Linux, `SkFontMgr_FontConfig` builds an isolated `FcConfig` per call (so calling and
                // dropping it wastes CPU), whereas pre-loading `libvulkan` into `VULKAN_ENTRY` is reused.
                #[cfg(target_os = "windows")]
                {
                    let _ = freya_engine::prelude::FontMgr::default();
                    drivers::prewarm_angle();
                }
                #[cfg(target_os = "linux")]
                {
                    drivers::prewarm_vulkan();
                }
            })
            .ok();
    });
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

    let mut font_collection = FontCollection::new();
    let def_mgr = FontMgr::default();
    let font_mgr = FontMgr::custom_empty().unwrap_or_default();
    let mut provider = TypefaceFontProvider::new();
    for (font_name, font_data) in &launch_config.embedded_fonts {
        let typeface = font_mgr
            .new_from_data(SkData::new_copy(font_data), None)
            .unwrap_or_else(|| panic!("Failed to load font {font_name}."));
        register_font_typeface(&mut provider, font_name.as_ref(), typeface);
    }
    let font_mgr: FontMgr = provider.clone().into();
    font_collection.set_default_font_manager(def_mgr, None);
    font_collection.set_dynamic_font_manager(font_mgr.clone());
    font_collection.paragraph_cache_mut().turn_on(true);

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
