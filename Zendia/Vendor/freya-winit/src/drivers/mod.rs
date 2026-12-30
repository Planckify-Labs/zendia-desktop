// RENDERER AND GPU SELECTION
//
//                            +---------------------+
//             Auto [default] | Renderer preference |    explicit
//             ,--------------|                     |--------------.
//             v              +---------------------+              v
//   +-------------------+                               +-------------------+
//   | FREYA_RENDERER    |                               | Keep config       |
//   | case-insensitive  |                               | Ignore env        |
//   +-------------------+                               +-------------------+
//             |                                                   |
//             `------------------------.--------------------------'
//                                      v
//                           +----------------------+
//                           | Resolved renderer    |
//                           +----------------------+
//                                      |
//                             Software | other renderers
//                    ,-----------------+-----------------.
//                    v                                   v
//                   [E]                         +----------------+
//                                               |    Platform    |
//                                               +----------------+
//                                                        |
//                    ,-----------------------.-----------+------.-----------------.-----------------.
//                    |                       |                  |                 |                 |
//              Linux Wayland             Linux X11            macOS            Android           Windows
//                    |                       |                  |                 |                 |
//                    v                       v                  v                 v                 v
//                   [A]                     [B]                [C]               [D]               [F]
//
// [A] LINUX WAYLAND
//                                        |
//                                        v
//                             +---------------------+
//                             |  Resolved renderer  |
//                             +---------------------+
//                                        |
// Auto [default] / Vulkan                |                                       OpenGl
//              ,-------------------------+-------------------------------------------.
//              |                                                                     |
//              v                                                                     |
//   +---------------------+                                                          |
//   |    GPU preference   |                                                          |
//   +---------------------+                                                          |
//              |                                                                     |
//              |                                                                     |
//              +-------------------------+-------------------------.                 |
//              |                         |                         |                 |
//       Auto [default]              Integrated                 Discrete              |
//              |                         |                         |                 |
//              v                         v                         v                 |
//   +---------------------+   +---------------------+   +---------------------+      |
//   |        Vulkan       |   |        Vulkan       |   |        Vulkan       |      |
//   |    compositor GPU   |   |    iGPU preferred   |   |    dGPU preferred   |      |
//   +---------------------+   +---------------------+   +---------------------+      |
//              |                         |                         |                 |
//              | failure                 | failure                 | failure         |
//              |                         |                         |                 |
//              |                         |                         |                 |
//              `-------------------------+-------------------------'                 |
//                                        |                                           |
//                                        +-------------------------------------------'
//                                        v
//                             +---------------------+
//                             |        OpenGL       |
//                             +---------------------+
//                                        | failure
//                                        |
//                                        v
//                             +---------------------+
//                             |       Software      |
//                             +---------------------+
//
// [B] LINUX X11
//                                        |
//                                        v
//                             +---------------------+
//                             |  Resolved renderer  |
//                             +---------------------+
//                                        |
// Auto [default] / Vulkan                |                                       OpenGl
//              ,-------------------------+-------------------------------------------.
//              |                                                                     |
//              v                                                                     |
//   +---------------------+                                                          |
//   |    GPU preference   |                                                          |
//   +---------------------+                                                          |
//              |                                                                     |
//              |                                                                     |
//              +---------------------------------------------------.                 |
//              |                                                   |                 |
//       Auto [default]                                         Discrete              |
//        / Integrated                                              |                 |
//              v                                                   v                 |
//   +---------------------+                             +---------------------+      |
//   |        Vulkan       |                             |        Vulkan       |      |
//   |    iGPU preferred   |                             |    dGPU preferred   |      |
//   +---------------------+                             +---------------------+      |
//              |                                                   |                 |
//              | failure                                           | failure         |
//              |                                                   |                 |
//              |                                                   |                 |
//              `-------------------------+-------------------------'                 |
//                                        |                                           |
//                                        +-------------------------------------------'
//                                        v
//                             +---------------------+
//                             |        OpenGL       |
//                             +---------------------+
//                                        | failure
//                                        |
//                                        v
//                             +---------------------+
//                             |       Software      |
//                             +---------------------+
//
// [F] WINDOWS
//                                        |
//                                        v
//                             +---------------------+
//                             |  Resolved renderer  |
//                             +---------------------+
//                                        |
//           Vulkan                       |                      Auto [default] / OpenGl
//              ,-------------------------+-------------------------------------------.
//              v                                                                     |
//   +---------------------+                                                          |
//   |    GPU preference   |                                                          |
//   +---------------------+                                                          |
//              |                                                                     |
//              +---------------------------------------------------.                 |
//              |                                                   |                 |
//       Auto [default]                                         Discrete              |
//        / Integrated                                              |                 |
//              v                                                   v                 |
//   +---------------------+                             +---------------------+      |
//   |        Vulkan       |                             |        Vulkan       |      |
//   |    iGPU preferred   |                             |    dGPU preferred   |      |
//   +---------------------+                             +---------------------+      |
//              | failure                                           | failure         |
//              `-------------------------+-------------------------'                 |
//                                        +-------------------------------------------'
//                                        v
//                             +---------------------+
//                             |        OpenGL       |
//                             +---------------------+
//                                        | failure
//                                        v
//                             +---------------------+
//                             |       Software      |
//                             +---------------------+
//
// [C] MACOS
//             |
//             v
//   +-------------------+
//   |       Metal       |
//   |   platform GPU    |
//   +-------------------+
//             | failure
//             v
//   +-------------------+
//   |       Panic       |
//   +-------------------+
//
// [D] ANDROID
//             |
//             v
//   +-------------------+
//   |      OpenGL       |
//   |   platform GPU    |
//   +-------------------+
//             | failure
//             v
//   +-------------------+
//   |     Software      |
//   +-------------------+
//
// [E] EXPLICIT SOFTWARE
//             |
//             v
//   +-------------------+            +-------------------+
//   | Software          |--failure-->|     Platform      |
//   +-------------------+            +-------------------+
//                                        |           |
//                                  macOS |           | Linux / Windows / Android
//                                        v           v
//                                +-----------+ +-----------+           +----------+
//                                | Metal     | | OpenGL    |--failure->| Software |
//                                +-----------+ +-----------+           +----------+
//
// After a driver failure, keep the window and try OpenGL, then software, without retrying Vulkan.
//
//                          +-------------------+
//   Linux/Windows/Android  | Existing window   |  other platforms / no gpu
//   with gpu  ,------------|                   |-------------.
//             v            +-------------------+             |
//   +-------------------+                                    |
//   | OpenGL            |                                    |
//   +-------------------+                                    |
//             | failure                                      |
//             `----------------------.-----------------------'
//                                    v
//                          +-------------------+
//                          | Software          |
//                          +-------------------+

#[cfg(all(target_os = "windows", feature = "gpu"))]
mod angle;
#[cfg(all(
    any(target_os = "linux", target_os = "windows", target_os = "android"),
    feature = "gpu"
))]
mod gl;
#[cfg(all(target_os = "macos", feature = "gpu"))]
mod metal;
#[cfg(all(any(target_os = "linux", target_os = "windows"), feature = "gpu"))]
mod shader_cache;
#[cfg(all(any(target_os = "linux", target_os = "windows"), feature = "gpu"))]
mod skia_shaders;
mod software;
mod surface;
#[cfg(all(any(target_os = "linux", target_os = "windows"), feature = "gpu"))]
mod vulkan;
#[cfg(all(target_os = "linux", feature = "gpu"))]
mod wayland_gpu;

use freya_engine::prelude::Surface as SkiaSurface;
use winit::{
    dpi::PhysicalSize,
    event_loop::ActiveEventLoop,
    window::{Window, WindowAttributes},
};

use crate::config::{GpuPreference, RendererPreference};

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn wait_for_display(window: &Window, last_present: &mut Option<std::time::Instant>) {
    use std::time::{Duration, Instant};

    #[cfg(target_os = "windows")]
    {
        // Use DWM's hardware composition VSync rather than `std::thread::sleep` (whose default
        // Windows timer resolution is 15.625 ms, which caps high-refresh monitors at <=64 FPS).
        // SAFETY: `DwmFlush` takes no arguments and waits for the next DWM composition VBlank.
        if unsafe { windows_sys::Win32::Graphics::Dwm::DwmFlush() } >= 0 {
            *last_present = Some(Instant::now());
            return;
        }
    }

    #[cfg(target_os = "linux")]
    {
        use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};

        if !matches!(
            window.display_handle().map(|handle| handle.as_raw()),
            Ok(RawDisplayHandle::Xlib(_) | RawDisplayHandle::Xcb(_))
        ) {
            return;
        }
    }

    let refresh_rate = window
        .current_monitor()
        .and_then(|monitor| monitor.refresh_rate_millihertz())
        .filter(|refresh_rate| *refresh_rate > 1_000)
        .unwrap_or(60_000);
    let frame_interval = Duration::from_secs_f64(1000.0 / refresh_rate as f64);

    if let Some(last_present) = last_present
        && let Some(remaining) = frame_interval.checked_sub(last_present.elapsed())
    {
        std::thread::sleep(remaining);
    }

    *last_present = Some(Instant::now());
}

#[cfg(target_os = "windows")]
pub(crate) fn prewarm_angle() {
    #[cfg(feature = "gpu")]
    angle::prewarm();
}

#[cfg(target_os = "linux")]
pub(crate) fn prewarm_vulkan_loader() {
    #[cfg(feature = "gpu")]
    vulkan::prewarm_loader();
}

#[cfg(target_os = "linux")]
pub(crate) fn prewarm_vulkan_driver() {
    #[cfg(feature = "gpu")]
    vulkan::prewarm_driver();
}

#[cfg(all(target_os = "windows", feature = "gpu"))]
pub use angle::{ImportedD3DTexture, import_d3d_shared_texture, supports_d3d_shared_texture_presentation};
#[cfg(all(any(target_os = "linux", target_os = "windows"), feature = "gpu"))]
pub use shader_cache::keep_shaders_in;

#[cfg(all(target_os = "linux", feature = "gpu"))]
pub use vulkan::{
    DmaBufImportParams, ImportedDmaBuf, PresentationGpuInfo, import_dmabuf, probe_presentation_gpu,
    supports_dmabuf_presentation,
};

/// Whether zero-copy cross-process GPU backing store presentation is supported on this platform
/// (DMA-BUF on Linux Vulkan, or D3D12->D3D11 shared textures on Windows ANGLE).
pub fn supports_gpu_presentation() -> bool {
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    {
        supports_dmabuf_presentation()
    }
    #[cfg(all(target_os = "windows", feature = "gpu"))]
    {
        supports_d3d_shared_texture_presentation()
    }
    #[cfg(not(all(any(target_os = "linux", target_os = "windows"), feature = "gpu")))]
    {
        false
    }
}

#[cfg(not(all(target_os = "linux", feature = "gpu")))]
#[derive(Clone, Debug)]
pub struct PresentationGpuInfo {
    pub device_identity: [u8; 32],
    pub render_node: Option<(u32, u32)>,
    pub drm_format_modifiers: Vec<u64>,
}

#[cfg(not(all(target_os = "linux", feature = "gpu")))]
pub fn probe_presentation_gpu() -> Option<PresentationGpuInfo> {
    None
}

#[cfg(not(all(target_os = "linux", feature = "gpu")))]
pub fn supports_dmabuf_presentation() -> bool {
    false
}

/// Unrecoverable graphics error requiring a driver rebuild.
#[derive(Debug)]
// Used by the Vulkan and ANGLE drivers.
#[cfg_attr(
    not(all(any(target_os = "linux", target_os = "windows"), feature = "gpu")),
    allow(dead_code)
)]
pub enum DriverError {
    DeviceLost,
    OutOfMemory,
}

/// Shared Vulkan context.
#[derive(Default)]
pub struct GraphicsContext {
    #[cfg(all(any(target_os = "linux", target_os = "windows"), feature = "gpu"))]
    vulkan: vulkan::SharedVulkan,
}

#[allow(clippy::large_enum_variant)]
pub enum GraphicsDriver {
    #[cfg(all(target_os = "windows", feature = "gpu"))]
    Angle(angle::AngleDriver),
    #[cfg(all(
        any(target_os = "linux", target_os = "windows", target_os = "android"),
        feature = "gpu"
    ))]
    OpenGl(gl::OpenGLDriver),
    #[cfg(all(target_os = "macos", feature = "gpu"))]
    Metal(metal::MetalDriver),
    #[cfg(all(any(target_os = "linux", target_os = "windows"), feature = "gpu"))]
    Vulkan(vulkan::VulkanDriver),
    Software(software::SoftwareDriver),
}

impl GraphicsDriver {
    #[allow(clippy::needless_return, unreachable_code, unused_variables)]
    pub fn new(
        event_loop: &ActiveEventLoop,
        window_attributes: WindowAttributes,
        gpu_resource_cache_limit: usize,
        preference: RendererPreference,
        graphics_context: &mut GraphicsContext,
    ) -> (Self, Window) {
        let renderer = if preference == RendererPreference::Auto {
            match std::env::var("FREYA_RENDERER")
                .unwrap_or_default()
                .to_ascii_lowercase()
                .as_str()
            {
                "software" => RendererPreference::Software,
                "opengl" => RendererPreference::OpenGl,
                "vulkan" => RendererPreference::Vulkan {
                    gpu_preference: GpuPreference::Auto,
                },
                _ => RendererPreference::Auto,
            }
        } else {
            preference
        };
        tracing::info!(?preference, ?renderer, "Selecting graphics renderer");

        if renderer == RendererPreference::Software {
            match software::SoftwareDriver::new(event_loop, window_attributes.clone()) {
                Ok((driver, window)) => {
                    #[cfg(all(any(target_os = "linux", target_os = "windows"), feature = "gpu"))]
                    vulkan::set_active_driver_non_vulkan();
                    #[cfg(all(target_os = "windows", feature = "gpu"))]
                    angle::set_active_driver_non_angle();
                    tracing::info!("Selected software renderer");
                    return (Self::Software(driver), window);
                }
                Err(err) => {
                    tracing::warn!("Software renderer initialization failed, falling back to default: {err}");
                }
            }
        }

        #[cfg(all(target_os = "macos", feature = "gpu"))]
        {
            let (driver, window) = metal::MetalDriver::new(event_loop, window_attributes, gpu_resource_cache_limit);

            return (Self::Metal(driver), window);
        }

        #[cfg(all(target_os = "android", feature = "gpu"))]
        {
            match gl::OpenGLDriver::new(event_loop, window_attributes.clone(), gpu_resource_cache_limit) {
                Ok((driver, window)) => return (Self::OpenGl(driver), window),
                Err(err) => {
                    tracing::warn!("OpenGL initialization failed, falling back to software: {err}");
                }
            }
        }

        #[cfg(all(target_os = "windows", feature = "gpu"))]
        if renderer == RendererPreference::Auto && window_attributes.transparent {
            match angle::AngleDriver::new(event_loop, window_attributes.clone(), gpu_resource_cache_limit) {
                Ok((driver, window)) => {
                    vulkan::set_active_driver_non_vulkan();
                    tracing::info!(
                        gpu = driver.gpu_name().unwrap_or("unknown"),
                        "Selected ANGLE D3D11 DirectComposition renderer"
                    );
                    return (Self::Angle(driver), window);
                }
                Err(err) => {
                    tracing::warn!("ANGLE DirectComposition initialization failed, falling back to WGL: {err}");
                    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
                        use std::io::Write;
                        let log_dir = std::path::PathBuf::from(local).join("Zendia");
                        let _ = std::fs::create_dir_all(&log_dir);
                        if let Ok(mut f) = std::fs::OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(log_dir.join("graphics-info.log"))
                        {
                            let _ = writeln!(f, "ANGLE fallback: {err}");
                        }
                    }
                }
            }
        }

        #[cfg(all(any(target_os = "linux", target_os = "windows"), feature = "gpu"))]
        {
            if matches!(renderer, RendererPreference::Vulkan { .. })
                || (cfg!(target_os = "linux") && renderer == RendererPreference::Auto)
            {
                match vulkan::VulkanDriver::new(
                    event_loop,
                    window_attributes.clone(),
                    gpu_resource_cache_limit,
                    renderer.gpu_preference(),
                    &mut graphics_context.vulkan,
                ) {
                    Ok((driver, window)) => {
                        #[cfg(all(target_os = "windows", feature = "gpu"))]
                        angle::set_active_driver_non_angle();
                        tracing::info!(gpu = %driver.gpu_name(), "Selected Vulkan renderer");
                        return (Self::Vulkan(driver), window);
                    }
                    Err(err) => {
                        tracing::warn!("Vulkan initialization failed, falling back: {err}");
                    }
                }
            }

            match gl::OpenGLDriver::new(event_loop, window_attributes.clone(), gpu_resource_cache_limit) {
                Ok((driver, window)) => {
                    let gpu_name = driver.gpu_name.as_deref().unwrap_or_default();

                    if renderer == RendererPreference::OpenGl || !gpu_name.contains("Microsoft Basic Render Driver") {
                        vulkan::set_active_driver_non_vulkan();
                        #[cfg(all(target_os = "windows", feature = "gpu"))]
                        angle::set_active_driver_non_angle();
                        tracing::info!(gpu = %gpu_name, "Selected OpenGL renderer");
                        return (Self::OpenGl(driver), window);
                    }

                    tracing::warn!(
                        "OpenGL selected Microsoft's software renderer ({gpu_name}), using Freya's software renderer instead"
                    );
                }
                Err(err) => {
                    tracing::warn!("OpenGL initialization failed, falling back to software: {err}");
                }
            }
        }

        let (driver, window) = software::SoftwareDriver::new(event_loop, window_attributes)
            .expect("Failed to initialize software renderer");
        #[cfg(all(any(target_os = "linux", target_os = "windows"), feature = "gpu"))]
        vulkan::set_active_driver_non_vulkan();
        #[cfg(all(target_os = "windows", feature = "gpu"))]
        angle::set_active_driver_non_angle();
        tracing::info!("Selected software renderer fallback");
        (Self::Software(driver), window)
    }

    /// Rebuild the driver on the existing window, skipping Vulkan.
    ///
    /// On Windows, transparent ANGLE windows are created with `WS_EX_NOREDIRECTIONBITMAP`, which neither WGL nor GDI
    /// can present to, so when recovering from an ANGLE device loss we first attempt to rebuild a fresh ANGLE context
    /// on the same window before falling back.
    #[cfg_attr(any(target_os = "macos", not(feature = "gpu")), allow(unused_variables))]
    pub fn recover_reusing_window(
        event_loop: &ActiveEventLoop,
        window: &Window,
        gpu_resource_cache_limit: usize,
        transparent: bool,
        was_angle: bool,
    ) -> Self {
        #[cfg(all(target_os = "windows", feature = "gpu"))]
        if was_angle {
            // A graphics driver that was just started again can refuse a device briefly, and nothing else can draw to
            // a WS_EX_NOREDIRECTIONBITMAP window; use short exponential backoff instead of blocking the UI thread for ~1s.
            const BACKOFF_MS: [u64; 5] = [10, 20, 40, 80, 120];
            let total_attempts = BACKOFF_MS.len() + 1;
            for attempt in 1..=total_attempts {
                match angle::AngleDriver::from_window(window, gpu_resource_cache_limit, transparent) {
                    Ok(driver) => {
                        tracing::info!("Recovered onto a fresh ANGLE-D3D11 context");
                        return Self::Angle(driver);
                    }
                    Err(error) => {
                        tracing::warn!("ANGLE recovery failed ({attempt} of {total_attempts}): {error}");
                    }
                }
                if let Some(&delay_ms) = BACKOFF_MS.get(attempt - 1) {
                    std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                }
            }
        }
        #[cfg(not(all(target_os = "windows", feature = "gpu")))]
        let _ = was_angle;

        #[cfg(all(any(target_os = "linux", target_os = "windows"), feature = "gpu"))]
        vulkan::set_active_driver_non_vulkan();
        #[cfg(all(target_os = "windows", feature = "gpu"))]
        angle::set_active_driver_non_angle();
        #[cfg(all(
            any(target_os = "linux", target_os = "windows", target_os = "android"),
            feature = "gpu"
        ))]
        match gl::OpenGLDriver::from_window(event_loop, window, gpu_resource_cache_limit, transparent) {
            Ok(driver) => return Self::OpenGl(driver),
            Err(error) => {
                tracing::warn!("OpenGL recovery failed, falling back to software: {error}");
            }
        }

        let driver =
            software::SoftwareDriver::from_window(window).expect("Failed to initialize software renderer fallback");
        Self::Software(driver)
    }

    pub fn present(
        &mut self,
        size: PhysicalSize<u32>,
        window: &Window,
        render: impl FnOnce(&mut SkiaSurface),
    ) -> Result<(), DriverError> {
        match self {
            #[cfg(all(target_os = "windows", feature = "gpu"))]
            Self::Angle(angle) => angle.present(window, render),
            #[cfg(all(
                any(target_os = "linux", target_os = "windows", target_os = "android"),
                feature = "gpu"
            ))]
            Self::OpenGl(gl) => {
                gl.present(window, render);
                Ok(())
            }
            #[cfg(all(target_os = "macos", feature = "gpu"))]
            Self::Metal(mtl) => {
                mtl.present(size, window, render);
                Ok(())
            }
            #[cfg(all(any(target_os = "linux", target_os = "windows"), feature = "gpu"))]
            Self::Vulkan(vk) => vk.present(size, window, render),
            Self::Software(sw) => {
                sw.present(size, window, render);
                Ok(())
            }
        }
    }

    pub fn resource_cache_usage(&self) -> Option<(usize, usize)> {
        match self {
            #[cfg(all(target_os = "windows", feature = "gpu"))]
            Self::Angle(driver) => Some(driver.resource_cache_usage()),
            #[cfg(all(
                any(target_os = "linux", target_os = "windows", target_os = "android"),
                feature = "gpu"
            ))]
            Self::OpenGl(driver) => Some(driver.resource_cache_usage()),
            #[cfg(all(target_os = "macos", feature = "gpu"))]
            Self::Metal(driver) => Some(driver.resource_cache_usage()),
            #[cfg(all(any(target_os = "linux", target_os = "windows"), feature = "gpu"))]
            Self::Vulkan(driver) => Some(driver.resource_cache_usage()),
            Self::Software(_) => None,
        }
    }

    /// The name of the active graphics driver.
    pub fn name(&self) -> &'static str {
        match self {
            #[cfg(all(target_os = "windows", feature = "gpu"))]
            Self::Angle(_) => "ANGLE-D3D11",
            #[cfg(all(
                any(target_os = "linux", target_os = "windows", target_os = "android"),
                feature = "gpu"
            ))]
            Self::OpenGl(_) => "OpenGL",
            #[cfg(all(target_os = "macos", feature = "gpu"))]
            Self::Metal(_) => "Metal",
            #[cfg(all(any(target_os = "linux", target_os = "windows"), feature = "gpu"))]
            Self::Vulkan(_) => "Vulkan",
            Self::Software(_) => "Software",
        }
    }

    /// The name of the GPU picked by the driver, only known for OpenGL and Vulkan.
    pub fn gpu_name(&self) -> Option<&str> {
        match self {
            #[cfg(all(target_os = "windows", feature = "gpu"))]
            Self::Angle(angle) => angle.gpu_name(),
            #[cfg(all(
                any(target_os = "linux", target_os = "windows", target_os = "android"),
                feature = "gpu"
            ))]
            Self::OpenGl(gl) => gl.gpu_name.as_deref(),
            #[cfg(all(any(target_os = "linux", target_os = "windows"), feature = "gpu"))]
            Self::Vulkan(vk) => Some(vk.gpu_name()),
            _ => None,
        }
    }

    pub fn poll_completed_fence(&mut self) {
        #[cfg(all(any(target_os = "linux", target_os = "windows"), feature = "gpu"))]
        if let Self::Vulkan(vk) = self {
            vk.poll_completed_fence();
        }
    }

    /// Reclaim GPU cache resources unused for at least `not_used`.
    pub fn perform_deferred_cleanup(&mut self, not_used: std::time::Duration) {
        match self {
            #[cfg(all(target_os = "windows", feature = "gpu"))]
            Self::Angle(angle) => angle.perform_deferred_cleanup(not_used),
            #[cfg(all(
                any(target_os = "linux", target_os = "windows", target_os = "android"),
                feature = "gpu"
            ))]
            Self::OpenGl(gl) => gl.perform_deferred_cleanup(not_used),
            #[cfg(all(target_os = "macos", feature = "gpu"))]
            Self::Metal(mtl) => mtl.perform_deferred_cleanup(not_used),
            #[cfg(all(any(target_os = "linux", target_os = "windows"), feature = "gpu"))]
            Self::Vulkan(vk) => vk.perform_deferred_cleanup(not_used),
            Self::Software(_) => {}
        }
    }

    /// Purge unlocked GPU cache resources (called when a window loses focus, minimizes, or goes idle).
    pub fn purge_unlocked_resources(&mut self, scratch_only: bool) {
        match self {
            #[cfg(all(target_os = "windows", feature = "gpu"))]
            Self::Angle(angle) => angle.purge_unlocked_resources(scratch_only),
            #[cfg(all(
                any(target_os = "linux", target_os = "windows", target_os = "android"),
                feature = "gpu"
            ))]
            Self::OpenGl(gl) => gl.purge_unlocked_resources(scratch_only),
            #[cfg(all(target_os = "macos", feature = "gpu"))]
            Self::Metal(mtl) => mtl.purge_unlocked_resources(scratch_only),
            #[cfg(all(any(target_os = "linux", target_os = "windows"), feature = "gpu"))]
            Self::Vulkan(vk) => vk.purge_unlocked_resources(scratch_only),
            Self::Software(_) => {}
        }
    }

    /// Whether the last [`Self::present`] drew nothing because an earlier frame was still in the way.
    pub fn take_skipped_frame(&mut self) -> bool {
        #[cfg(all(any(target_os = "linux", target_os = "windows"), feature = "gpu"))]
        if let Self::Vulkan(vk) = self {
            return vk.take_skipped_frame();
        }
        false
    }

    pub fn has_in_flight_resources(&self) -> bool {
        #[cfg(all(any(target_os = "linux", target_os = "windows"), feature = "gpu"))]
        if let Self::Vulkan(vk) = self {
            return vk.has_in_flight_resources();
        }
        false
    }

    /// Flushes pending GPU work and releases held frame resources when the window is minimized (`0×0`).
    pub fn on_minimized(&mut self) {
        #[cfg(all(target_os = "windows", feature = "gpu"))]
        if let Self::Angle(angle) = self {
            angle.on_minimized();
        }
    }

    pub fn resize(&mut self, size: PhysicalSize<u32>) -> Result<(), DriverError> {
        match self {
            #[cfg(all(target_os = "windows", feature = "gpu"))]
            Self::Angle(angle) => angle.resize(size),
            #[cfg(all(
                any(target_os = "linux", target_os = "windows", target_os = "android"),
                feature = "gpu"
            ))]
            Self::OpenGl(gl) => {
                gl.resize(size);
                Ok(())
            }
            #[cfg(all(target_os = "macos", feature = "gpu"))]
            Self::Metal(mtl) => {
                mtl.resize(size);
                Ok(())
            }
            #[cfg(all(any(target_os = "linux", target_os = "windows"), feature = "gpu"))]
            Self::Vulkan(vk) => vk.resize(size),
            Self::Software(sw) => {
                sw.resize(size);
                Ok(())
            }
        }
    }
}
