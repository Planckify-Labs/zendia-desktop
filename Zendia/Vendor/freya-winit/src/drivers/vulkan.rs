#[cfg(target_os = "linux")]
use std::sync::{Mutex, PoisonError};
use std::{
    any::Any,
    cell::RefCell,
    ffi::{CStr, CString, c_char},
    mem::ManuallyDrop,
    ptr,
    rc::{Rc, Weak},
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use ash::{
    Device, Entry, Instance,
    khr::{surface::Instance as InstanceSurfaceFns, swapchain::Device as DeviceSwapchainFns},
    vk::{
        API_VERSION_1_0, API_VERSION_1_1, ApplicationInfo, ColorSpaceKHR, CompositeAlphaFlagsKHR, DeviceCreateInfo,
        DeviceQueueCreateInfo, Extent2D, Fence, FenceCreateFlags, FenceCreateInfo, Format, Handle, Image,
        ImageUsageFlags, InstanceCreateInfo, KHR_SWAPCHAIN_NAME, PhysicalDevice, PhysicalDeviceFeatures,
        PhysicalDeviceType, PipelineStageFlags, PresentInfoKHR, PresentModeKHR, Queue, QueueFlags, Semaphore,
        SemaphoreCreateInfo, SharingMode, SubmitInfo, SurfaceKHR, SwapchainCreateInfoKHR, SwapchainKHR,
        api_version_major, api_version_minor, api_version_patch, make_api_version,
    },
};
use ash_window::enumerate_required_extensions;
use freya_engine::prelude::{
    ColorType, DirectContext, SkImage, Surface as SkiaSurface, SurfaceOrigin, backend_render_targets, direct_contexts,
    gpu, vk,
};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle};
use rustc_hash::FxHashMap;
use winit::{
    dpi::PhysicalSize,
    event_loop::ActiveEventLoop,
    window::{Window, WindowAttributes},
};

use crate::{
    config::GpuPreference,
    drivers::{DriverError, skia_shaders, surface::wrap_render_target},
};

/// Vulkan device extensions always enabled for swapchain presentation.
const BASE_DEVICE_EXTENSIONS: &[&CStr] = &[KHR_SWAPCHAIN_NAME];

/// Additional Vulkan device extensions required for zero-copy Linux DMA-BUF import into Skia.
#[cfg(target_os = "linux")]
const DMABUF_DEVICE_EXTENSIONS: &[&CStr] = &[
    ash::vk::KHR_EXTERNAL_MEMORY_FD_NAME,
    ash::vk::EXT_EXTERNAL_MEMORY_DMA_BUF_NAME,
    ash::vk::EXT_IMAGE_DRM_FORMAT_MODIFIER_NAME,
    ash::vk::KHR_IMAGE_FORMAT_LIST_NAME,
];

/// Skia's `GrVkGpu::onWrapBackendTexture` requires SAMPLED | TRANSFER_SRC | TRANSFER_DST on
/// wrapped `VK_IMAGE_TILING_DRM_FORMAT_MODIFIER_EXT` textures.
#[cfg(target_os = "linux")]
fn dmabuf_import_usage() -> ImageUsageFlags {
    ImageUsageFlags::SAMPLED | ImageUsageFlags::TRANSFER_SRC | ImageUsageFlags::TRANSFER_DST
}

#[cfg(target_os = "linux")]
const DRM_FORMAT_ARGB8888: u32 = u32::from_le_bytes(*b"AR24");
#[cfg(target_os = "linux")]
const DRM_FORMAT_XRGB8888: u32 = u32::from_le_bytes(*b"XR24");
#[cfg(target_os = "linux")]
const DRM_FORMAT_ABGR8888: u32 = u32::from_le_bytes(*b"AB24");
#[cfg(target_os = "linux")]
const DRM_FORMAT_XBGR8888: u32 = u32::from_le_bytes(*b"XB24");

/// Vulkan GPU identity and importable DRM format modifiers for sharing GPU backing stores
/// directly with Ladybird's Compositor.
#[derive(Clone, Debug)]
pub struct PresentationGpuInfo {
    /// 32-byte `deviceUUID || driverUUID`, matching Ladybird's `Gfx::GpuDeviceIdentity`.
    pub device_identity: [u8; 32],
    /// DRM render node `(major, minor)` when `VK_EXT_physical_device_drm` reports one.
    pub render_node: Option<(u32, u32)>,
    /// Single-plane DRM format modifiers importable for `VK_FORMAT_B8G8R8A8_UNORM`.
    pub drm_format_modifiers: Vec<u64>,
}

/// Parameters describing a single-plane Linux DMA-BUF backing store to import into Freya's
/// Vulkan Skia context.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug)]
pub struct DmaBufImportParams {
    pub fd: std::os::fd::RawFd,
    pub width: u32,
    pub height: u32,
    pub drm_format: u32,
    pub modifier: u64,
    pub offset: u32,
    pub pitch: u32,
}

#[cfg(target_os = "linux")]
struct DrawnDmaBuf {
    vk_image_raw: u64,
    sk_image: SkImage,
    keep_alive: Rc<dyn Any>,
}

/// A zero-copy imported Linux DMA-BUF image backed by Freya's shared Vulkan device and Skia
/// `DirectContext`.
#[cfg(target_os = "linux")]
pub struct ImportedDmaBuf {
    sk_image: Option<SkImage>,
    vk_image: Image,
    vk_memory: ash::vk::DeviceMemory,
    width: u32,
    height: u32,
    shared: Rc<VulkanInner>,
}

#[cfg(target_os = "linux")]
impl Drop for ImportedDmaBuf {
    fn drop(&mut self) {
        // Drop the borrowed SkImage wrapper before destroying the Vulkan image and memory.
        self.sk_image = None;
        unsafe {
            self.shared.device.destroy_image(self.vk_image, None);
            self.shared.device.free_memory(self.vk_memory, None);
        }
    }
}

#[cfg(target_os = "linux")]
impl ImportedDmaBuf {
    /// The Skia GPU-backed image wrapping this DMA-BUF.
    pub fn sk_image(&self) -> &SkImage {
        self.sk_image
            .as_ref()
            .expect("ImportedDmaBuf SkImage is valid until Drop")
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Notify Skia that the external producer (Ladybird's Compositor) wrote a new frame and
    /// handed ownership back in `(VK_IMAGE_LAYOUT_GENERAL, VK_QUEUE_FAMILY_EXTERNAL)`.
    pub fn mark_updated(&self) {
        let Some(sk_image) = self.sk_image.as_ref() else {
            return;
        };
        if let Some((mut backend_tex, _)) = gpu::images::get_backend_texture_from_image(sk_image, false) {
            let state =
                vk::mutable_texture_states::new_vulkan(vk::ImageLayout::GENERAL, ash::vk::QUEUE_FAMILY_EXTERNAL);
            backend_tex.set_mutable_state(&state);
        }
    }

    /// Record that this DMA-BUF was drawn during the current `VulkanDriver::present` pass so
    /// the driver transitions it back to `(GENERAL, QUEUE_FAMILY_EXTERNAL)` before submitting
    /// and retains both `self` and `release_guard` until the GPU fence completes.
    pub fn record_drawn(self: &Rc<Self>, release_guard: Rc<dyn Any>) {
        let Some(sk_image) = self.sk_image.clone() else {
            return;
        };
        let keep_alive: Rc<dyn Any> = Rc::new((Rc::clone(self), release_guard));
        let vk_image_raw = self.vk_image.as_raw();
        ACTIVE_PRESENT_DMABUFS.with(|slot| {
            let mut slot = slot.borrow_mut();
            if let Some(drawn) = slot.as_mut() {
                drawn.push(DrawnDmaBuf {
                    vk_image_raw,
                    sk_image,
                    keep_alive,
                });
            }
        });
    }

    /// On-demand CPU readback (tightly packed BGRA8888 premultiplied pixels) for screenshots,
    /// region capture, or cropping. Never called on the normal rendering path.
    pub fn read_bgra_pixels(&self) -> Option<(u32, u32, Vec<u8>)> {
        let sk_image = self.sk_image.as_ref()?;
        let raster = {
            let mut gr_context = self.shared.gr_context.borrow_mut();
            let raster = sk_image.make_non_texture_image(&mut **gr_context)?;
            // Hand the texture back to external layout immediately after Skia reads from it.
            if let Some((backend_tex, _)) = gpu::images::get_backend_texture_from_image(sk_image, false) {
                let release_state =
                    vk::mutable_texture_states::new_vulkan(vk::ImageLayout::GENERAL, ash::vk::QUEUE_FAMILY_EXTERNAL);
                gr_context.set_backend_texture_state(&backend_tex, &release_state);
                gr_context.flush_and_submit();
            }
            raster
        };

        let pixmap = raster.peek_pixels()?;
        let width = self.width as usize;
        let height = self.height as usize;
        let dst_row_bytes = width.checked_mul(4)?;
        let src_row_bytes = pixmap.row_bytes();
        let src = pixmap.bytes()?;
        if src_row_bytes < dst_row_bytes || src.len() < src_row_bytes.checked_mul(height)? {
            return None;
        }
        let mut pixels = Vec::with_capacity(dst_row_bytes.checked_mul(height)?);
        let is_rgba = pixmap.color_type() == ColorType::RGBA8888;
        for row in 0..height {
            let row_slice = &src[row * src_row_bytes..row * src_row_bytes + dst_row_bytes];
            if is_rgba {
                for px in row_slice.chunks_exact(4) {
                    pixels.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
                }
            } else {
                pixels.extend_from_slice(row_slice);
            }
        }
        Some((self.width, self.height, pixels))
    }
}

static VULKAN_ENTRY: OnceLock<Result<Entry, String>> = OnceLock::new();
static PROBED_GPU_INFO: OnceLock<Option<PresentationGpuInfo>> = OnceLock::new();
static ACTIVE_DRIVER_INITIALIZED: AtomicBool = AtomicBool::new(false);
static ACTIVE_DRIVER_DMABUF: AtomicBool = AtomicBool::new(false);

fn load_vulkan_entry() -> Result<&'static Entry, String> {
    VULKAN_ENTRY
        .get_or_init(|| unsafe { Entry::load() }.map_err(|error| error.to_string()))
        .as_ref()
        .map_err(Clone::clone)
}

/// An instance made ahead of the first window, which takes it. Loading the GPU's driver is most of the work, and the UI
/// thread would do it with nothing on the screen yet.
#[cfg(target_os = "linux")]
enum EarlyInstance {
    NotMade,
    Ready {
        instance: Instance,
        extensions: Vec<&'static CStr>,
        api_version: u32,
    },
    /// A window came, with or without the instance: one made now would never be used.
    TooLate,
}

#[cfg(target_os = "linux")]
static EARLY_INSTANCE: Mutex<EarlyInstance> = Mutex::new(EarlyInstance::NotMade);

/// Loads `libvulkan` on a background thread.
#[cfg(target_os = "linux")]
pub(crate) fn prewarm_loader() {
    let _ = load_vulkan_entry();
}

/// Loads the GPU's driver on a background thread, so that `VulkanDriver::new` finds it ready.
#[cfg(target_os = "linux")]
pub(crate) fn prewarm_driver() {
    let Ok(entry) = load_vulkan_entry() else {
        return;
    };
    // These never draw with Vulkan.
    if std::env::var("FREYA_RENDERER").is_ok_and(|name| matches!(&*name.to_ascii_lowercase(), "software" | "opengl")) {
        return;
    }
    // NB: A window that comes meanwhile waits here for the rest of the work, instead of starting over.
    let mut early = EARLY_INSTANCE.lock().unwrap_or_else(PoisonError::into_inner);
    if matches!(*early, EarlyInstance::NotMade)
        && let Some((instance, extensions, api_version)) = make_early_instance(entry)
    {
        *early = EarlyInstance::Ready {
            instance,
            extensions,
            api_version,
        };
    }
}

/// An instance for a window of any kind the GPU's driver knows: which one it will be isn't known yet.
#[cfg(target_os = "linux")]
fn make_early_instance(entry: &Entry) -> Option<(Instance, Vec<&'static CStr>, u32)> {
    let api_version = unsafe { entry.try_enumerate_instance_version() }
        .ok()?
        .unwrap_or(API_VERSION_1_0);
    let available = unsafe { entry.enumerate_instance_extension_properties(None) }.ok()?;
    let extensions: Vec<&'static CStr> = [
        ash::khr::surface::NAME,
        ash::khr::wayland_surface::NAME,
        ash::khr::xlib_surface::NAME,
        ash::khr::xcb_surface::NAME,
    ]
    .into_iter()
    .filter(|name| {
        available
            .iter()
            .any(|extension| extension.extension_name_as_c_str() == Ok(name))
    })
    .collect();
    let names: Vec<_> = extensions.iter().map(|name| name.as_ptr()).collect();
    let instance = create_instance(entry, &names, api_version).ok()?;
    // Drivers look for their GPUs when they are first asked.
    let _ = unsafe { instance.enumerate_physical_devices() };
    Some((instance, extensions, api_version))
}

/// The instance [`prewarm_driver`] made, if it can do what `extension_names` ask for.
#[cfg(target_os = "linux")]
fn take_early_instance(extension_names: &[*const c_char], api_version: u32) -> Option<Instance> {
    let mut early = EARLY_INSTANCE.lock().unwrap_or_else(PoisonError::into_inner);
    let EarlyInstance::Ready {
        instance,
        extensions,
        api_version: made_for,
    } = std::mem::replace(&mut *early, EarlyInstance::TooLate)
    else {
        return None;
    };
    let has_all = extension_names.iter().all(|name| {
        // SAFETY: These are the names of extensions that `ash` has, as C strings.
        extensions.contains(&unsafe { CStr::from_ptr(*name) })
    });
    if made_for == api_version && has_all {
        return Some(instance);
    }
    // SAFETY: Nothing was made from it.
    unsafe { instance.destroy_instance(None) };
    None
}

thread_local! {
    static ACTIVE_VULKAN: RefCell<Option<Weak<VulkanInner>>> = const { RefCell::new(None) };
    #[cfg(target_os = "linux")]
    static ACTIVE_PRESENT_DMABUFS: RefCell<Option<Vec<DrawnDmaBuf>>> = const { RefCell::new(None) };
}

/// Destroys any prewarmed early Vulkan instance that will never be consumed (e.g. non-Vulkan fallback).
#[cfg(target_os = "linux")]
fn discard_early_instance() {
    let mut early = EARLY_INSTANCE.lock().unwrap_or_else(PoisonError::into_inner);
    if let EarlyInstance::Ready { instance, .. } = std::mem::replace(&mut *early, EarlyInstance::TooLate) {
        // SAFETY: Nothing was created from the unused early instance.
        unsafe { instance.destroy_instance(None) };
    }
}

/// Mark that a non-Vulkan graphics driver (OpenGL or software) is active, disabling DMA-BUF
/// GPU presentation so views request CPU backing stores instead.
pub(crate) fn set_active_driver_non_vulkan() {
    #[cfg(target_os = "linux")]
    discard_early_instance();
    ACTIVE_DRIVER_INITIALIZED.store(true, Ordering::Release);
    ACTIVE_DRIVER_DMABUF.store(false, Ordering::Release);
    ACTIVE_VULKAN.with(|slot| *slot.borrow_mut() = None);
}

/// Whether zero-copy DMA-BUF GPU presentation is active (or expected to be active once the
/// first Vulkan window opens).
pub fn supports_dmabuf_presentation() -> bool {
    if ACTIVE_DRIVER_INITIALIZED.load(Ordering::Acquire) {
        return ACTIVE_DRIVER_DMABUF.load(Ordering::Acquire)
            && ACTIVE_VULKAN.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .and_then(Weak::upgrade)
                    .is_some_and(|inner| inner.dmabuf_supported)
            });
    }
    #[cfg(target_os = "linux")]
    {
        probe_presentation_gpu().is_some()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Probe the Vulkan GPU that Freya will use for window presentation and return its identity
/// and importable DRM format modifiers for `Hub_UIInfo`.
#[cfg(target_os = "linux")]
pub fn probe_presentation_gpu() -> Option<PresentationGpuInfo> {
    PROBED_GPU_INFO
        .get_or_init(|| {
            let env_renderer = std::env::var("FREYA_RENDERER").unwrap_or_default().to_ascii_lowercase();
            if matches!(env_renderer.as_str(), "software" | "opengl") {
                tracing::info!(
                    renderer = %env_renderer,
                    "Skipping Vulkan DMA-BUF probe due to FREYA_RENDERER"
                );
                return None;
            }
            let fingerprint = gpu_probe_cache_fingerprint(&env_renderer);
            if let Some(cached) = load_cached_gpu_probe(&fingerprint) {
                if let Some(ref info) = cached
                    && let Some((major, minor)) = info.render_node
                {
                    crate::drivers::wayland_gpu::seed_cached_device(
                        DrmDevice(major, minor),
                        info.drm_format_modifiers.clone(),
                    );
                }
                return cached;
            }
            let probed = probe_presentation_gpu_uncached();
            save_cached_gpu_probe(&fingerprint, probed.as_ref());
            probed
        })
        .clone()
}

#[cfg(target_os = "linux")]
fn gpu_probe_cache_path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".cache")))?;
    Some(base.join("zendia").join("gpu-probe-v1.txt"))
}

#[cfg(target_os = "linux")]
fn gpu_probe_cache_fingerprint(env_renderer: &str) -> String {
    let mut parts = Vec::new();
    parts.push(format!("r={env_renderer}"));
    parts.push(format!("wl={}", std::env::var("WAYLAND_DISPLAY").unwrap_or_default()));
    parts.push(format!("x={}", std::env::var("DISPLAY").unwrap_or_default()));
    parts.push(format!(
        "vk_icd={}",
        std::env::var("VK_ICD_FILENAMES").unwrap_or_default()
    ));
    parts.push(format!(
        "vk_drv={}",
        std::env::var("VK_DRIVER_FILES").unwrap_or_default()
    ));
    if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
        let mut nodes = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with("renderD") {
                continue;
            }
            let dev_dir = entry.path().join("device");
            let vendor = std::fs::read_to_string(dev_dir.join("vendor")).unwrap_or_default();
            let device = std::fs::read_to_string(dev_dir.join("device")).unwrap_or_default();
            let driver = std::fs::read_link(dev_dir.join("driver"))
                .ok()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_default();
            nodes.push(format!("{name}:{}:{}:{driver}", vendor.trim(), device.trim()));
        }
        nodes.sort();
        parts.push(format!("drm={}", nodes.join(",")));
    }
    parts.join("|")
}

#[cfg(target_os = "linux")]
fn load_cached_gpu_probe(expected_fingerprint: &str) -> Option<Option<PresentationGpuInfo>> {
    let path = gpu_probe_cache_path()?;
    let text = std::fs::read_to_string(path).ok()?;
    let mut lines = text.lines();
    if lines.next()?.trim() != expected_fingerprint {
        return None;
    }
    let status = lines.next()?.trim();
    if status == "none" {
        return Some(None);
    }
    if status != "some" {
        return None;
    }
    let id_hex = lines.next()?.trim();
    if id_hex.len() != 64 {
        return None;
    }
    let mut device_identity = [0u8; 32];
    for (idx, slot) in device_identity.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&id_hex[idx * 2..idx * 2 + 2], 16).ok()?;
    }
    let render_line = lines.next()?.trim();
    let render_node = if render_line == "none" {
        None
    } else {
        let (maj, min) = render_line.split_once(':')?;
        Some((maj.parse::<u32>().ok()?, min.parse::<u32>().ok()?))
    };
    let mods_line = lines.next()?.trim();
    let mut drm_format_modifiers = Vec::new();
    if !mods_line.is_empty() {
        for token in mods_line.split(',') {
            drm_format_modifiers.push(u64::from_str_radix(token, 16).ok()?);
        }
    }
    if drm_format_modifiers.is_empty() {
        return None;
    }
    Some(Some(PresentationGpuInfo {
        device_identity,
        render_node,
        drm_format_modifiers,
    }))
}

#[cfg(target_os = "linux")]
fn save_cached_gpu_probe(fingerprint: &str, info: Option<&PresentationGpuInfo>) {
    let Some(path) = gpu_probe_cache_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut body = String::with_capacity(256);
    body.push_str(fingerprint);
    body.push('\n');
    match info {
        None => body.push_str("none\n"),
        Some(info) => {
            body.push_str("some\n");
            for byte in info.device_identity {
                use std::fmt::Write as _;
                let _ = write!(&mut body, "{byte:02x}");
            }
            body.push('\n');
            match info.render_node {
                Some((maj, min)) => {
                    use std::fmt::Write as _;
                    let _ = writeln!(&mut body, "{maj}:{min}");
                }
                None => body.push_str("none\n"),
            }
            for (idx, modifier) in info.drm_format_modifiers.iter().enumerate() {
                use std::fmt::Write as _;
                if idx > 0 {
                    body.push(',');
                }
                let _ = write!(&mut body, "{modifier:x}");
            }
            body.push('\n');
        }
    }
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    if std::fs::write(&tmp, body).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

#[cfg(target_os = "linux")]
fn probe_presentation_gpu_uncached() -> Option<PresentationGpuInfo> {
    let wayland_info = crate::drivers::wayland_gpu::query_wayland_gpu_info();
    let compositor_device = wayland_info.as_ref().map(|info| info.device);

    let entry = load_vulkan_entry().ok()?;
    let api_version = unsafe { entry.try_enumerate_instance_version() }
        .ok()
        .flatten()
        .unwrap_or(API_VERSION_1_0);
    if api_version < API_VERSION_1_1 {
        tracing::info!("Vulkan 1.1+ required for DMA-BUF presentation");
        return None;
    }

    let instance = create_instance(entry, &[], api_version).ok()?;
    let result = probe_physical_device_dmabuf(
        &instance,
        compositor_device,
        wayland_info.as_ref().map(|info| info.xrgb8888_modifiers.as_slice()),
    );
    unsafe {
        instance.destroy_instance(None);
    }
    result
}

#[cfg(target_os = "linux")]
fn probe_physical_device_dmabuf(
    instance: &Instance,
    compositor_device: Option<DrmDevice>,
    wayland_modifiers: Option<&[u64]>,
) -> Option<PresentationGpuInfo> {
    let devices = unsafe { instance.enumerate_physical_devices() }.ok()?;
    let physical_device = devices
        .into_iter()
        .filter_map(|physical_device| {
            let properties = unsafe { instance.get_physical_device_properties(physical_device) };
            let rank = match properties.device_type {
                PhysicalDeviceType::INTEGRATED_GPU => 0,
                PhysicalDeviceType::DISCRETE_GPU => 1,
                PhysicalDeviceType::VIRTUAL_GPU => 2,
                PhysicalDeviceType::OTHER => 3,
                _ => return None,
            };

            let extensions = unsafe { instance.enumerate_device_extension_properties(physical_device) }.ok()?;
            let supports_extension = |name: &CStr| {
                extensions
                    .iter()
                    .any(|ext| (unsafe { CStr::from_ptr(ext.extension_name.as_ptr()) }) == name)
            };
            if !supports_extension(KHR_SWAPCHAIN_NAME) {
                return None;
            }
            if !DMABUF_DEVICE_EXTENSIONS.iter().all(|ext| supports_extension(ext)) {
                return None;
            }

            let has_drm_ext = supports_extension(ash::vk::EXT_PHYSICAL_DEVICE_DRM_NAME);
            if let Some(DrmDevice(major, minor)) = compositor_device {
                if !has_drm_ext {
                    return None;
                }
                let mut drm = ash::vk::PhysicalDeviceDrmPropertiesEXT::default();
                let mut props2 = ash::vk::PhysicalDeviceProperties2::default().push_next(&mut drm);
                unsafe { instance.get_physical_device_properties2(physical_device, &mut props2) };
                let target = (i64::from(major), i64::from(minor));
                let matches_primary = drm.has_primary != 0 && (drm.primary_major, drm.primary_minor) == target;
                let matches_render = drm.has_render != 0 && (drm.render_major, drm.render_minor) == target;
                if !matches_primary && !matches_render {
                    return None;
                }
            }

            let has_graphics = unsafe {
                instance
                    .get_physical_device_queue_family_properties(physical_device)
                    .iter()
                    .any(|props| props.queue_flags.contains(QueueFlags::GRAPHICS))
            };
            if !has_graphics {
                return None;
            }

            Some((rank, physical_device, has_drm_ext))
        })
        .min_by_key(|(rank, _, _)| *rank)?;

    let (_, physical_device, has_drm_ext) = physical_device;

    let mut id_props = ash::vk::PhysicalDeviceIDProperties::default();
    let mut props2 = ash::vk::PhysicalDeviceProperties2::default().push_next(&mut id_props);
    unsafe { instance.get_physical_device_properties2(physical_device, &mut props2) };
    let mut device_identity = [0u8; 32];
    device_identity[..16].copy_from_slice(&id_props.device_uuid);
    device_identity[16..].copy_from_slice(&id_props.driver_uuid);

    let render_node = has_drm_ext
        .then(|| {
            let mut drm = ash::vk::PhysicalDeviceDrmPropertiesEXT::default();
            let mut drm_props2 = ash::vk::PhysicalDeviceProperties2::default().push_next(&mut drm);
            unsafe { instance.get_physical_device_properties2(physical_device, &mut drm_props2) };
            (drm.has_render != 0 && drm.render_major >= 0 && drm.render_minor >= 0)
                .then_some((drm.render_major as u32, drm.render_minor as u32))
        })
        .flatten();

    let mut mod_list = ash::vk::DrmFormatModifierPropertiesListEXT::default();
    let mut format_props = ash::vk::FormatProperties2::default().push_next(&mut mod_list);
    unsafe {
        instance.get_physical_device_format_properties2(physical_device, Format::B8G8R8A8_UNORM, &mut format_props);
    }
    let mut mod_props =
        vec![ash::vk::DrmFormatModifierPropertiesEXT::default(); mod_list.drm_format_modifier_count as usize];
    if !mod_props.is_empty() {
        let mut mod_list =
            ash::vk::DrmFormatModifierPropertiesListEXT::default().drm_format_modifier_properties(&mut mod_props);
        let mut format_props = ash::vk::FormatProperties2::default().push_next(&mut mod_list);
        unsafe {
            instance.get_physical_device_format_properties2(physical_device, Format::B8G8R8A8_UNORM, &mut format_props);
        }
    }

    let usage = dmabuf_import_usage();
    let probe_modifiers = |only_wayland_shared: bool| -> Vec<u64> {
        let mut found = Vec::new();
        for prop in &mod_props {
            if prop.drm_format_modifier_plane_count != 1 {
                continue;
            }
            if !prop
                .drm_format_modifier_tiling_features
                .contains(ash::vk::FormatFeatureFlags::SAMPLED_IMAGE)
            {
                continue;
            }
            if only_wayland_shared && !wayland_modifiers.is_some_and(|wl| wl.contains(&prop.drm_format_modifier)) {
                continue;
            }
            if found.contains(&prop.drm_format_modifier) {
                continue;
            }
            if !can_import_dmabuf_image(
                instance,
                physical_device,
                Format::B8G8R8A8_UNORM,
                prop.drm_format_modifier,
                usage,
            ) {
                continue;
            }
            found.push(prop.drm_format_modifier);
        }
        found
    };

    // Probe modifiers accepted by the Wayland compositor first to avoid dozens of unnecessary
    // Vulkan image-format queries for unsupported modifiers on boot; fall back to all modifiers
    // if the intersection is empty.
    let mut importable_modifiers = if wayland_modifiers.is_some_and(|wl| !wl.is_empty()) {
        probe_modifiers(true)
    } else {
        Vec::new()
    };
    if importable_modifiers.is_empty() {
        importable_modifiers = probe_modifiers(false);
    }

    if importable_modifiers.is_empty() {
        tracing::info!("Vulkan GPU reported no importable single-plane BGRA8 DRM format modifiers");
        return None;
    }

    tracing::info!(
        modifier_count = importable_modifiers.len(),
        "Probed Vulkan GPU for zero-copy DMA-BUF page presentation"
    );
    Some(PresentationGpuInfo {
        device_identity,
        render_node,
        drm_format_modifiers: importable_modifiers,
    })
}

#[cfg(target_os = "linux")]
fn can_import_dmabuf_image(
    instance: &Instance,
    physical_device: PhysicalDevice,
    format: Format,
    modifier: u64,
    usage: ImageUsageFlags,
) -> bool {
    let mut modifier_info = ash::vk::PhysicalDeviceImageDrmFormatModifierInfoEXT::default()
        .drm_format_modifier(modifier)
        .sharing_mode(SharingMode::EXCLUSIVE);
    let mut external_info = ash::vk::PhysicalDeviceExternalImageFormatInfo::default()
        .handle_type(ash::vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
    let image_format_info = ash::vk::PhysicalDeviceImageFormatInfo2::default()
        .format(format)
        .ty(ash::vk::ImageType::TYPE_2D)
        .tiling(ash::vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
        .usage(usage)
        .push_next(&mut external_info)
        .push_next(&mut modifier_info);

    let mut external_props = ash::vk::ExternalImageFormatProperties::default();
    let mut format_props = ash::vk::ImageFormatProperties2::default().push_next(&mut external_props);

    let ok = unsafe {
        instance.get_physical_device_image_format_properties2(physical_device, &image_format_info, &mut format_props)
    }
    .is_ok();
    ok && external_props
        .external_memory_properties
        .external_memory_features
        .contains(ash::vk::ExternalMemoryFeatureFlags::IMPORTABLE)
}

/// Import a single-plane Linux DMA-BUF backing store directly into Freya's active Vulkan
/// Skia `DirectContext` (zero-copy).
#[cfg(target_os = "linux")]
pub fn import_dmabuf(params: &DmaBufImportParams) -> Result<Rc<ImportedDmaBuf>, String> {
    if params.width == 0 || params.height == 0 {
        return Err("DMA-BUF dimensions are empty".into());
    }
    let inner = ACTIVE_VULKAN
        .with(|slot| slot.borrow().as_ref().and_then(Weak::upgrade))
        .ok_or_else(|| "No active Vulkan context for DMA-BUF import".to_string())?;
    if !inner.dmabuf_supported {
        return Err("Active Vulkan device lacks DMA-BUF extensions".into());
    }
    let ext_mem_fd = inner
        .external_memory_fd_fns
        .as_ref()
        .ok_or_else(|| "vkGetMemoryFdPropertiesKHR unavailable".to_string())?;

    let (ash_format, sk_format, color_type, alpha_type) = match params.drm_format {
        DRM_FORMAT_ARGB8888 => (
            Format::B8G8R8A8_UNORM,
            vk::Format::B8G8R8A8_UNORM,
            ColorType::BGRA8888,
            freya_engine::prelude::AlphaType::Premul,
        ),
        DRM_FORMAT_XRGB8888 => (
            Format::B8G8R8A8_UNORM,
            vk::Format::B8G8R8A8_UNORM,
            ColorType::BGRA8888,
            freya_engine::prelude::AlphaType::Opaque,
        ),
        DRM_FORMAT_ABGR8888 => (
            Format::R8G8B8A8_UNORM,
            vk::Format::R8G8B8A8_UNORM,
            ColorType::RGBA8888,
            freya_engine::prelude::AlphaType::Premul,
        ),
        DRM_FORMAT_XBGR8888 => (
            Format::R8G8B8A8_UNORM,
            vk::Format::R8G8B8A8_UNORM,
            ColorType::RGBA8888,
            freya_engine::prelude::AlphaType::Opaque,
        ),
        other => {
            return Err(format!("Unsupported DMA-BUF DRM format 0x{other:08x}"));
        }
    };

    let usage = dmabuf_import_usage();
    if !can_import_dmabuf_image(
        &inner.instance,
        inner.physical_device,
        ash_format,
        params.modifier,
        usage,
    ) {
        return Err(format!(
            "Vulkan device cannot import DMA-BUF format 0x{:08x} modifier 0x{:016x}",
            params.drm_format, params.modifier
        ));
    }

    let plane_layout = ash::vk::SubresourceLayout {
        offset: u64::from(params.offset),
        size: 0,
        row_pitch: u64::from(params.pitch),
        array_pitch: 0,
        depth_pitch: 0,
    };
    let mut explicit_modifier_info = ash::vk::ImageDrmFormatModifierExplicitCreateInfoEXT::default()
        .drm_format_modifier(params.modifier)
        .plane_layouts(std::slice::from_ref(&plane_layout));
    let mut external_image_info = ash::vk::ExternalMemoryImageCreateInfo::default()
        .handle_types(ash::vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
    let image_create_info = ash::vk::ImageCreateInfo::default()
        .image_type(ash::vk::ImageType::TYPE_2D)
        .format(ash_format)
        .extent(ash::vk::Extent3D {
            width: params.width,
            height: params.height,
            depth: 1,
        })
        .mip_levels(1)
        .array_layers(1)
        .samples(ash::vk::SampleCountFlags::TYPE_1)
        .tiling(ash::vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
        .usage(usage)
        .sharing_mode(SharingMode::EXCLUSIVE)
        .initial_layout(ash::vk::ImageLayout::UNDEFINED)
        .push_next(&mut external_image_info)
        .push_next(&mut explicit_modifier_info);

    let vk_image = unsafe { inner.device.create_image(&image_create_info, None) }
        .map_err(|e| format!("vkCreateImage failed for DMA-BUF: {e:?}"))?;

    let mem_reqs = unsafe { inner.device.get_image_memory_requirements(vk_image) };
    let mut fd_props = ash::vk::MemoryFdPropertiesKHR::default();
    if let Err(e) = unsafe {
        ext_mem_fd.get_memory_fd_properties(
            ash::vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT,
            params.fd,
            &mut fd_props,
        )
    } {
        unsafe { inner.device.destroy_image(vk_image, None) };
        return Err(format!("vkGetMemoryFdPropertiesKHR failed: {e:?}"));
    }

    let mem_props = unsafe {
        inner
            .instance
            .get_physical_device_memory_properties(inner.physical_device)
    };
    let allowed_bits = mem_reqs.memory_type_bits & fd_props.memory_type_bits;
    let memory_type_index = (0..mem_props.memory_type_count)
        .find(|&idx| {
            (allowed_bits & (1u32 << idx)) != 0
                && mem_props.memory_types[idx as usize]
                    .property_flags
                    .contains(ash::vk::MemoryPropertyFlags::DEVICE_LOCAL)
        })
        .or_else(|| (0..mem_props.memory_type_count).find(|&idx| (allowed_bits & (1u32 << idx)) != 0))
        .ok_or_else(|| {
            unsafe { inner.device.destroy_image(vk_image, None) };
            "No compatible Vulkan memory type for DMA-BUF".to_string()
        })?;

    // Successful Vulkan import takes ownership of the fd, so pass a duplicate.
    let dup_fd = unsafe { libc::fcntl(params.fd, libc::F_DUPFD_CLOEXEC, 0) };
    if dup_fd < 0 {
        unsafe { inner.device.destroy_image(vk_image, None) };
        return Err("Failed to duplicate DMA-BUF fd".into());
    }

    let mut dedicated_info = ash::vk::MemoryDedicatedAllocateInfo::default().image(vk_image);
    let mut import_fd_info = ash::vk::ImportMemoryFdInfoKHR::default()
        .handle_type(ash::vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT)
        .fd(dup_fd);
    let alloc_info = ash::vk::MemoryAllocateInfo::default()
        .allocation_size(mem_reqs.size)
        .memory_type_index(memory_type_index)
        .push_next(&mut import_fd_info)
        .push_next(&mut dedicated_info);

    let vk_memory = match unsafe { inner.device.allocate_memory(&alloc_info, None) } {
        Ok(memory) => memory,
        Err(e) => {
            unsafe {
                libc::close(dup_fd);
                inner.device.destroy_image(vk_image, None);
            }
            return Err(format!("vkAllocateMemory failed for DMA-BUF: {e:?}"));
        }
    };

    if let Err(e) = unsafe { inner.device.bind_image_memory(vk_image, vk_memory, 0) } {
        unsafe {
            inner.device.free_memory(vk_memory, None);
            inner.device.destroy_image(vk_image, None);
        }
        return Err(format!("vkBindImageMemory failed for DMA-BUF: {e:?}"));
    }

    let mut sk_image_info = unsafe {
        vk::ImageInfo::new(
            vk_image.as_raw() as _,
            vk::Alloc::default(),
            vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT,
            vk::ImageLayout::GENERAL,
            sk_format,
            1,
            ash::vk::QUEUE_FAMILY_EXTERNAL,
            None,
            None,
            vk::SharingMode::EXCLUSIVE,
        )
    };
    sk_image_info.image_usage_flags = usage.as_raw();

    let backend_tex = unsafe {
        gpu::backend_textures::make_vk(
            (params.width as i32, params.height as i32),
            &sk_image_info,
            "LadybirdDmaBuf",
        )
    };

    let sk_image = {
        let mut gr_context = inner.gr_context.borrow_mut();
        gpu::images::borrow_texture_from(
            &mut gr_context,
            &backend_tex,
            SurfaceOrigin::TopLeft,
            color_type,
            alpha_type,
            None,
        )
    };

    let Some(sk_image) = sk_image else {
        unsafe {
            inner.device.destroy_image(vk_image, None);
            inner.device.free_memory(vk_memory, None);
        }
        return Err("Skia borrow_texture_from failed for DMA-BUF".into());
    };

    Ok(Rc::new(ImportedDmaBuf {
        sk_image: Some(sk_image),
        vk_image,
        vk_memory,
        width: params.width,
        height: params.height,
        shared: inner,
    }))
}

/// DRM device major and minor numbers.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DrmDevice(pub u32, pub u32);

/// Weak references to Vulkan contexts shared by GPU selection policy.
#[derive(Default)]
pub struct SharedVulkan {
    contexts: FxHashMap<GpuPreference, Weak<VulkanInner>>,
    #[cfg(target_os = "linux")]
    compositor_device: std::cell::OnceCell<Option<DrmDevice>>,
}

impl SharedVulkan {
    /// Get or create the shared context and window surface.
    fn acquire(
        &mut self,
        window: &Window,
        gpu_resource_cache_limit: usize,
        gpu_preference: GpuPreference,
    ) -> Result<(Rc<VulkanInner>, SurfaceKHR), Box<dyn std::error::Error>> {
        if let Some(inner) = self.contexts.get(&gpu_preference).and_then(Weak::upgrade) {
            let surface = inner.create_presentable_surface(window)?;
            tracing::info!(gpu = %inner.gpu_name, "Reusing Vulkan GPU context");
            return Ok((inner, surface));
        }

        #[cfg(target_os = "linux")]
        let compositor_device = if gpu_preference == GpuPreference::Auto
            && matches!(window.display_handle()?.as_raw(), RawDisplayHandle::Wayland(_))
        {
            Some(
                self.compositor_device
                    .get_or_init(|| crate::drivers::wayland_gpu::preferred_device(window))
                    .ok_or("Wayland's preferred GPU is unavailable, trying OpenGL")?,
            )
        } else {
            None
        };
        #[cfg(target_os = "windows")]
        let compositor_device = None;

        tracing::info!(?gpu_preference, ?compositor_device, "Selecting Vulkan GPU");

        let (inner, surface) = VulkanInner::new(window, gpu_resource_cache_limit, gpu_preference, compositor_device)?;
        self.contexts.insert(gpu_preference, Rc::downgrade(&inner));

        Ok((inner, surface))
    }
}

/// Shared Vulkan and Skia state.
struct VulkanInner {
    entry: &'static Entry,
    instance: Instance,
    surface_fns: InstanceSurfaceFns,
    swapchain_fns: DeviceSwapchainFns,
    #[cfg(target_os = "linux")]
    external_memory_fd_fns: Option<ash::khr::external_memory_fd::Device>,
    dmabuf_supported: bool,
    physical_device: PhysicalDevice,
    queue_family_index: u32,
    device: Device,
    queue: Queue,
    gr_context: RefCell<ManuallyDrop<DirectContext>>,
    gpu_name: String,
    /// Tracks whether `device_wait_idle()` already completed since the last GPU submission so `VulkanInner::drop`
    /// does not repeat a blocking wait right after `VulkanDriver::drop`.
    device_idle_after_drop: std::cell::Cell<bool>,
}

impl Drop for VulkanInner {
    fn drop(&mut self) {
        unsafe {
            if !self.device_idle_after_drop.get() {
                let _ = self.device.device_wait_idle();
            }
            // Drop Skia before the Vulkan device.
            ManuallyDrop::drop(self.gr_context.get_mut());
            self.device.destroy_device(None);
            self.instance.destroy_instance(None);
        }
    }
}

impl VulkanInner {
    /// Create shared Vulkan and Skia state.
    fn new(
        window: &Window,
        gpu_resource_cache_limit: usize,
        gpu_preference: GpuPreference,
        compositor_device: Option<DrmDevice>,
    ) -> Result<(Rc<Self>, SurfaceKHR), Box<dyn std::error::Error>> {
        let entry = load_vulkan_entry()?;

        // Use the Vulkan loader's API version for Skia.
        let api_version = unsafe { entry.try_enumerate_instance_version() }?.unwrap_or(API_VERSION_1_0);
        if compositor_device.is_some() && api_version < ash::vk::API_VERSION_1_1 {
            return Err("Matching Wayland's GPU requires Vulkan 1.1".into());
        }

        let instance_extensions = enumerate_required_extensions(window.display_handle()?.as_raw())?;
        #[cfg(target_os = "linux")]
        let early = take_early_instance(instance_extensions, api_version);
        #[cfg(not(target_os = "linux"))]
        let early = None;
        let instance = match early {
            Some(instance) => instance,
            None => create_instance(entry, instance_extensions, api_version)?,
        };
        let surface_fns = InstanceSurfaceFns::new(entry, &instance);
        let surface = unsafe {
            ash_window::create_surface(
                entry,
                &instance,
                window.display_handle()?.as_raw(),
                window.window_handle()?.as_raw(),
                None,
            )?
        };

        let (physical_device, queue_family_index, gpu_name) =
            match pick_physical_device(&instance, &surface_fns, surface, gpu_preference, compositor_device) {
                Ok(device) => device,
                Err(error) => {
                    unsafe {
                        surface_fns.destroy_surface(surface, None);
                        instance.destroy_instance(None);
                    }
                    return Err(error);
                }
            };

        let enabled_device_extensions = select_device_extensions(&instance, physical_device);
        #[cfg(target_os = "linux")]
        let dmabuf_supported = api_version >= API_VERSION_1_1
            && DMABUF_DEVICE_EXTENSIONS
                .iter()
                .all(|ext| enabled_device_extensions.contains(ext));
        #[cfg(not(target_os = "linux"))]
        let dmabuf_supported = false;

        let (device, queue) = match create_logical_device(
            &instance,
            physical_device,
            queue_family_index,
            &enabled_device_extensions,
        ) {
            Ok(pair) => pair,
            Err(error) => {
                unsafe {
                    surface_fns.destroy_surface(surface, None);
                    instance.destroy_instance(None);
                }
                return Err(error);
            }
        };

        let gr_context = match create_gr_context(
            entry,
            &instance,
            physical_device,
            &device,
            queue,
            queue_family_index,
            gpu_resource_cache_limit,
            instance_extensions,
            &enabled_device_extensions,
            api_version,
        ) {
            Ok(ctx) => ctx,
            Err(error) => {
                unsafe {
                    device.destroy_device(None);
                    surface_fns.destroy_surface(surface, None);
                    instance.destroy_instance(None);
                }
                return Err(error);
            }
        };

        let swapchain_fns = DeviceSwapchainFns::new(&instance, &device);
        #[cfg(target_os = "linux")]
        let external_memory_fd_fns =
            dmabuf_supported.then(|| ash::khr::external_memory_fd::Device::new(&instance, &device));

        let inner = Rc::new(Self {
            entry,
            instance,
            surface_fns,
            swapchain_fns,
            #[cfg(target_os = "linux")]
            external_memory_fd_fns,
            dmabuf_supported,
            physical_device,
            queue_family_index,
            device,
            queue,
            gr_context: RefCell::new(ManuallyDrop::new(gr_context)),
            gpu_name,
            device_idle_after_drop: std::cell::Cell::new(false),
        });

        ACTIVE_DRIVER_INITIALIZED.store(true, Ordering::Release);
        ACTIVE_DRIVER_DMABUF.store(dmabuf_supported, Ordering::Release);
        ACTIVE_VULKAN.with(|slot| *slot.borrow_mut() = Some(Rc::downgrade(&inner)));
        tracing::info!(
            gpu = %inner.gpu_name,
            dmabuf_supported,
            "Initialized shared Vulkan Skia context"
        );

        Ok((inner, surface))
    }

    /// Create a presentable window surface.
    fn create_presentable_surface(&self, window: &Window) -> Result<SurfaceKHR, Box<dyn std::error::Error>> {
        let surface = self.create_surface(window)?;
        let supported = unsafe {
            self.surface_fns.get_physical_device_surface_support(
                self.physical_device,
                self.queue_family_index,
                surface,
            )?
        };

        if !supported {
            unsafe { self.surface_fns.destroy_surface(surface, None) };
            return Err("the shared Vulkan device cannot present to this window".into());
        }

        Ok(surface)
    }

    fn create_surface(&self, window: &Window) -> Result<SurfaceKHR, Box<dyn std::error::Error>> {
        Ok(unsafe {
            ash_window::create_surface(
                self.entry,
                &self.instance,
                window.display_handle()?.as_raw(),
                window.window_handle()?.as_raw(),
                None,
            )?
        })
    }
}

const FRAMES_IN_FLIGHT: usize = 2;

/// How long a frame waits for the GPU to finish an earlier one.
const GPU_WAIT_TIMEOUT: Duration = Duration::from_secs(1);
/// How long a frame waits for the compositor to give an image back. A compositor may keep them for as long as it does
/// not show the window, and all windows and the browser's messages wait on this thread meanwhile.
const IMAGE_WAIT_TIMEOUT: Duration = Duration::from_millis(200);

struct FrameInFlight {
    image_available_semaphore: Semaphore,
    skia_finished_semaphore: Semaphore,
    in_flight_fence: Fence,
    in_flight_resources: Vec<Rc<dyn Any>>,
}

/// Graphics driver using Vulkan.
pub struct VulkanDriver {
    shared: Rc<VulkanInner>,
    surface: SurfaceKHR,
    swapchain: SwapchainKHR,
    swapchain_images: Vec<Image>,
    swapchain_extent: Extent2D,
    requested_swapchain_size: PhysicalSize<u32>,
    transparent: bool,
    wayland: bool,
    frames: [FrameInFlight; FRAMES_IN_FLIGHT],
    render_finished_semaphores: Vec<Semaphore>,
    current_frame: usize,
    gpu_cache_purged: bool,
    skipped_frame: bool,
}

impl Drop for VulkanDriver {
    fn drop(&mut self) {
        // Flush pending Skia work.
        self.shared.gr_context.borrow_mut().flush_and_submit();
        let device = &self.shared.device;
        unsafe {
            let waited = device.device_wait_idle().is_ok();
            self.shared.device_idle_after_drop.set(waited);
            for frame in &mut self.frames {
                frame.in_flight_resources.clear();
                if frame.image_available_semaphore != Semaphore::null() {
                    device.destroy_semaphore(frame.image_available_semaphore, None);
                }
                if frame.skia_finished_semaphore != Semaphore::null() {
                    device.destroy_semaphore(frame.skia_finished_semaphore, None);
                }
                if frame.in_flight_fence != Fence::null() {
                    device.destroy_fence(frame.in_flight_fence, None);
                }
            }
            for sem in self.render_finished_semaphores.drain(..) {
                if sem != Semaphore::null() {
                    device.destroy_semaphore(sem, None);
                }
            }
            if self.swapchain != SwapchainKHR::null() {
                self.shared.swapchain_fns.destroy_swapchain(self.swapchain, None);
            }
            if self.surface != SurfaceKHR::null() {
                self.shared.surface_fns.destroy_surface(self.surface, None);
            }
        }
    }
}

impl VulkanDriver {
    pub fn resource_cache_usage(&self) -> (usize, usize) {
        let gr_context = self.shared.gr_context.borrow();
        let usage = gr_context.resource_cache_usage();
        (usage.resource_bytes, gr_context.resource_cache_limit())
    }

    pub fn new(
        event_loop: &ActiveEventLoop,
        window_attributes: WindowAttributes,
        gpu_resource_cache_limit: usize,
        gpu_preference: GpuPreference,
        shared_context: &mut SharedVulkan,
    ) -> Result<(Self, Window), Box<dyn std::error::Error>> {
        let transparent = window_attributes.transparent;
        let window = event_loop.create_window(window_attributes)?;

        let (shared, surface) = shared_context.acquire(&window, gpu_resource_cache_limit, gpu_preference)?;
        let wayland = matches!(window.display_handle()?.as_raw(), RawDisplayHandle::Wayland(_));

        let initial_size = window.inner_size();
        // Initialize handles for partial cleanup.
        let empty_frame = || FrameInFlight {
            image_available_semaphore: Semaphore::null(),
            skia_finished_semaphore: Semaphore::null(),
            in_flight_fence: Fence::null(),
            in_flight_resources: Vec::new(),
        };
        let mut driver = Self {
            shared,
            surface,
            swapchain: SwapchainKHR::null(),
            swapchain_images: Vec::new(),
            swapchain_extent: Extent2D::default(),
            requested_swapchain_size: initial_size,
            transparent,
            wayland,
            frames: std::array::from_fn(|_| empty_frame()),
            render_finished_semaphores: Vec::new(),
            current_frame: 0,
            gpu_cache_purged: false,
            skipped_frame: false,
        };

        let (swapchain, swapchain_images, swapchain_extent) =
            create_swapchain(&driver.shared, surface, initial_size, None, transparent, wayland)?;
        driver.swapchain = swapchain;
        driver.swapchain_images = swapchain_images;
        driver.swapchain_extent = swapchain_extent;

        for frame in &mut driver.frames {
            let (image_available_semaphore, skia_finished_semaphore, in_flight_fence) =
                create_frame_sync_objects(&driver.shared.device)?;
            frame.image_available_semaphore = image_available_semaphore;
            frame.skia_finished_semaphore = skia_finished_semaphore;
            frame.in_flight_fence = in_flight_fence;
        }
        driver.render_finished_semaphores = create_semaphores(&driver.shared.device, driver.swapchain_images.len())?;

        Ok((driver, window))
    }

    /// Return the GPU name.
    pub(crate) fn gpu_name(&self) -> &str {
        &self.shared.gpu_name
    }

    /// Non-blockingly release in-flight DMA-BUF frame guards as soon as the GPU finishes
    /// sampling from any in-flight frame slot.
    pub fn poll_completed_fence(&mut self) {
        for frame in &mut self.frames {
            if frame.in_flight_resources.is_empty() {
                continue;
            }
            if unsafe { self.shared.device.get_fence_status(frame.in_flight_fence) } == Ok(true) {
                frame.in_flight_resources.clear();
            }
        }
    }

    pub fn perform_deferred_cleanup(&mut self, not_used: Duration) {
        self.shared
            .gr_context
            .borrow_mut()
            .perform_deferred_cleanup(not_used, None);
    }

    pub fn purge_unlocked_resources(&mut self, scratch_only: bool) {
        let opts = if scratch_only {
            gpu::PurgeResourceOptions::ScratchResourcesOnly
        } else {
            gpu::PurgeResourceOptions::AllResources
        };
        let mut gr_context = self.shared.gr_context.borrow_mut();
        gr_context.purge_unlocked_resources(opts);
        // Persist newly compiled Vulkan pipelines once the window settles so the next startup hits Skia's pipeline cache.
        if !scratch_only && gr_context.has_new_vk_pipeline_cache_data() {
            gr_context.store_vk_pipeline_cache_data_with_max_size(4 * 1024 * 1024);
        }
    }

    /// Whether [`Self::present`] drew nothing since the last call, as the GPU or the compositor was not done with the
    /// frames before. The frame is still to be drawn.
    pub fn take_skipped_frame(&mut self) -> bool {
        std::mem::take(&mut self.skipped_frame)
    }

    pub fn has_in_flight_resources(&self) -> bool {
        self.frames.iter().any(|frame| !frame.in_flight_resources.is_empty())
    }

    fn clear_all_in_flight_resources(&mut self) {
        for frame in &mut self.frames {
            frame.in_flight_resources.clear();
        }
    }

    fn recreate_swapchain(&mut self, size: PhysicalSize<u32>) -> Result<(), DriverError> {
        unsafe {
            self.shared
                .device
                .device_wait_idle()
                .map_err(Self::vulkan_to_driver_error)?;
        }
        self.clear_all_in_flight_resources();
        let old_swapchain = self.swapchain;
        let (swapchain, swapchain_images, swapchain_extent) = create_swapchain(
            &self.shared,
            self.surface,
            size,
            Some(old_swapchain),
            self.transparent,
            self.wayland,
        )
        .map_err(|error| {
            tracing::error!("Failed to recreate Vulkan swapchain: {error}");
            DriverError::DeviceLost
        })?;
        self.swapchain = swapchain;
        self.swapchain_images = swapchain_images;
        self.swapchain_extent = swapchain_extent;
        self.requested_swapchain_size = size;
        unsafe {
            for sem in self.render_finished_semaphores.drain(..) {
                if sem != Semaphore::null() {
                    self.shared.device.destroy_semaphore(sem, None);
                }
            }
            self.shared.swapchain_fns.destroy_swapchain(old_swapchain, None);
        }
        self.render_finished_semaphores =
            create_semaphores(&self.shared.device, self.swapchain_images.len()).map_err(|error| {
                tracing::error!("Failed to recreate Vulkan present semaphores: {error}");
                DriverError::DeviceLost
            })?;
        Ok(())
    }

    pub fn present(
        &mut self,
        size: PhysicalSize<u32>,
        window: &Window,
        render: impl FnOnce(&mut SkiaSurface),
    ) -> Result<(), DriverError> {
        if size.width == 0 || size.height == 0 {
            return Ok(());
        }
        self.shared.device_idle_after_drop.set(false);

        if self.requested_swapchain_size != size {
            self.recreate_swapchain(size)?;
        }

        self.poll_completed_fence();
        let frame_idx = self.current_frame;
        let in_flight_fence = self.frames[frame_idx].in_flight_fence;
        let image_available_semaphore = self.frames[frame_idx].image_available_semaphore;
        let skia_finished_semaphore = self.frames[frame_idx].skia_finished_semaphore;

        let waited = unsafe {
            self.shared
                .device
                .wait_for_fences(&[in_flight_fence], true, GPU_WAIT_TIMEOUT.as_nanos() as u64)
        };
        match waited {
            Ok(()) => {}
            Err(ash::vk::Result::TIMEOUT) => {
                self.skipped_frame = true;
                return Ok(());
            }
            Err(error) => return Err(Self::vulkan_to_driver_error(error)),
        }
        self.frames[frame_idx].in_flight_resources.clear();

        let (image_index, suboptimal) = match unsafe {
            self.shared.swapchain_fns.acquire_next_image(
                self.swapchain,
                IMAGE_WAIT_TIMEOUT.as_nanos() as u64,
                image_available_semaphore,
                Fence::null(),
            )
        } {
            Ok(acquired) => acquired,
            Err(ash::vk::Result::TIMEOUT | ash::vk::Result::NOT_READY) => {
                self.skipped_frame = true;
                return Ok(());
            }
            Err(ash::vk::Result::ERROR_OUT_OF_DATE_KHR) => {
                self.recreate_swapchain(size)?;
                window.request_redraw();
                return Ok(());
            }
            Err(ash::vk::Result::ERROR_SURFACE_LOST_KHR) => {
                self.recreate_surface(window, size)?;
                window.request_redraw();
                return Ok(());
            }
            Err(error) => match Self::vulkan_to_driver_error(error) {
                DriverError::OutOfMemory if !self.gpu_cache_purged => {
                    tracing::warn!("Vulkan out of memory acquiring image, purging GPU cache");
                    self.shared.gr_context.borrow_mut().free_gpu_resources();
                    self.gpu_cache_purged = true;
                    window.request_redraw();
                    return Ok(());
                }
                driver_error => return Err(driver_error),
            },
        };

        self.gpu_cache_purged = false;

        let image = self.swapchain_images[image_index as usize];

        let alloc = vk::Alloc::default();
        let sk_image_info = unsafe {
            vk::ImageInfo::new(
                image.as_raw() as _,
                alloc,
                vk::ImageTiling::OPTIMAL,
                vk::ImageLayout::UNDEFINED,
                vk::Format::B8G8R8A8_UNORM,
                1,
                None,
                None,
                None,
                vk::SharingMode::EXCLUSIVE,
            )
        };
        let render_target = backend_render_targets::make_vk(
            (self.swapchain_extent.width as i32, self.swapchain_extent.height as i32),
            &sk_image_info,
        );

        let mut surface = wrap_render_target(
            &mut self.shared.gr_context.borrow_mut(),
            &render_target,
            SurfaceOrigin::TopLeft,
            ColorType::BGRA8888,
        )
        .ok_or(DriverError::DeviceLost)?;

        // Ensure Skia's Vulkan submission waits for swapchain image acquisition before writing to the swapchain image.
        let wait_sem = unsafe { gpu::ganesh::vk::backend_semaphores::make_vk(image_available_semaphore.as_raw() as _) };
        if !surface.wait(&[wait_sem], false) {
            return Err(DriverError::DeviceLost);
        }

        #[cfg(target_os = "linux")]
        ACTIVE_PRESENT_DMABUFS.with(|slot| *slot.borrow_mut() = Some(Vec::new()));

        render(&mut surface);

        #[cfg(target_os = "linux")]
        let drawn_dmabufs = ACTIVE_PRESENT_DMABUFS
            .with(|slot| slot.borrow_mut().take())
            .unwrap_or_default();

        window.pre_present_notify();

        let render_finished_semaphore = self.render_finished_semaphores[image_index as usize];

        {
            let mut gr_context = self.shared.gr_context.borrow_mut();
            #[cfg(target_os = "linux")]
            if !drawn_dmabufs.is_empty() {
                let release_state =
                    vk::mutable_texture_states::new_vulkan(vk::ImageLayout::GENERAL, ash::vk::QUEUE_FAMILY_EXTERNAL);
                let mut seen_vk_images = Vec::with_capacity(drawn_dmabufs.len());
                for drawn in &drawn_dmabufs {
                    if !seen_vk_images.contains(&drawn.vk_image_raw) {
                        seen_vk_images.push(drawn.vk_image_raw);
                        if let Some((backend_tex, _)) =
                            gpu::images::get_backend_texture_from_image(&drawn.sk_image, false)
                        {
                            gr_context.set_backend_texture_state(&backend_tex, &release_state);
                        }
                    }
                }
            }
            // Let Skia transition the swapchain image from whatever internal layout it left it in (e.g.
            // COLOR_ATTACHMENT_OPTIMAL or TRANSFER_SRC_OPTIMAL after read_pixels) straight to PRESENT_SRC_KHR and
            // directly signal `render_finished_semaphore` (so `vkQueuePresentKHR` runs with zero extra submit hop)
            // plus `skia_finished_semaphore` for `in_flight_fence` tracking.
            let present_state = vk::mutable_texture_states::new_vulkan(
                vk::ImageLayout::PRESENT_SRC_KHR,
                self.shared.queue_family_index,
            );
            let mut signal_sems = [
                unsafe { gpu::ganesh::vk::backend_semaphores::make_vk(render_finished_semaphore.as_raw() as _) },
                unsafe { gpu::ganesh::vk::backend_semaphores::make_vk(skia_finished_semaphore.as_raw() as _) },
            ];
            let mut flush_info = gpu::FlushInfo::default();
            unsafe {
                flush_info.set_signal_semaphores(&mut signal_sems);
            }
            let sems_submitted =
                gr_context.flush_surface_with_texture_state(&mut surface, &flush_info, Some(&present_state));
            let submitted = gr_context.submit(gpu::SyncCpu::No);
            if sems_submitted != gpu::SemaphoresSubmitted::Yes || !submitted {
                return Err(DriverError::DeviceLost);
            }
        }

        #[cfg(target_os = "linux")]
        {
            self.frames[frame_idx]
                .in_flight_resources
                .extend(drawn_dmabufs.into_iter().map(|drawn| drawn.keep_alive));
        }

        let wait_semaphores = [skia_finished_semaphore];
        let wait_stages = [PipelineStageFlags::BOTTOM_OF_PIPE];
        let submit_infos = [SubmitInfo::default()
            .wait_semaphores(&wait_semaphores)
            .wait_dst_stage_mask(&wait_stages)];

        unsafe {
            // Reset the fence before submission.
            self.shared
                .device
                .reset_fences(&[in_flight_fence])
                .map_err(Self::vulkan_to_driver_error)?;

            self.shared
                .device
                .queue_submit(self.shared.queue, &submit_infos, in_flight_fence)
                .map_err(Self::vulkan_to_driver_error)?;
        }

        let signal_semaphores = [render_finished_semaphore];

        self.current_frame = (frame_idx + 1) % FRAMES_IN_FLIGHT;

        let swapchains = [self.swapchain];
        let image_indices = [image_index];
        let present_info = PresentInfoKHR::default()
            .wait_semaphores(&signal_semaphores)
            .swapchains(&swapchains)
            .image_indices(&image_indices);

        let result = unsafe {
            self.shared
                .swapchain_fns
                .queue_present(self.shared.queue, &present_info)
        };

        drop(surface);

        match result {
            Ok(_) => {}
            Err(ash::vk::Result::ERROR_OUT_OF_DATE_KHR) => {
                self.recreate_swapchain(size)?;
                window.request_redraw();
                return Ok(());
            }
            Err(ash::vk::Result::ERROR_SURFACE_LOST_KHR) => {
                self.recreate_surface(window, size)?;
                window.request_redraw();
                return Ok(());
            }
            Err(error) => return Err(Self::vulkan_to_driver_error(error)),
        }

        if suboptimal {
            self.recreate_swapchain(size)?;
        }

        Ok(())
    }

    /// Recreate the surface and its swapchain after the surface was lost.
    fn recreate_surface(&mut self, window: &Window, size: PhysicalSize<u32>) -> Result<(), DriverError> {
        unsafe {
            self.shared
                .device
                .device_wait_idle()
                .map_err(Self::vulkan_to_driver_error)?;
            self.clear_all_in_flight_resources();
            for sem in self.render_finished_semaphores.drain(..) {
                if sem != Semaphore::null() {
                    self.shared.device.destroy_semaphore(sem, None);
                }
            }
            self.shared.swapchain_fns.destroy_swapchain(self.swapchain, None);
            self.shared.surface_fns.destroy_surface(self.surface, None);
        }
        // Initialize handles for partial cleanup.
        self.swapchain = SwapchainKHR::null();
        self.surface = SurfaceKHR::null();

        self.surface = self.shared.create_surface(window).map_err(|error| {
            tracing::error!("Failed to recreate the Vulkan surface: {error}");
            DriverError::DeviceLost
        })?;

        self.recreate_swapchain(size)
    }

    pub fn resize(&mut self, size: PhysicalSize<u32>) -> Result<(), DriverError> {
        if size.width == 0 || size.height == 0 || self.requested_swapchain_size == size {
            return Ok(());
        }
        self.recreate_swapchain(size)
    }

    /// Map Vulkan errors to driver errors.
    fn vulkan_to_driver_error(error: ash::vk::Result) -> DriverError {
        match error {
            ash::vk::Result::ERROR_OUT_OF_DEVICE_MEMORY | ash::vk::Result::ERROR_OUT_OF_HOST_MEMORY => {
                DriverError::OutOfMemory
            }
            ash::vk::Result::ERROR_DEVICE_LOST => DriverError::DeviceLost,
            other => {
                tracing::error!("Unexpected Vulkan error, treating as device loss: {other:?}");
                DriverError::DeviceLost
            }
        }
    }
}

fn create_instance(
    entry: &Entry,
    extension_names: &[*const c_char],
    api_version: u32,
) -> Result<Instance, Box<dyn std::error::Error>> {
    let app_name = CString::new("AnyRender")?;
    let engine_name = CString::new("No Engine")?;
    let app_info = ApplicationInfo::default()
        .application_name(&app_name)
        .application_version(make_api_version(0, 1, 0, 0))
        .engine_name(&engine_name)
        .engine_version(make_api_version(0, 1, 0, 0))
        .api_version(api_version);

    let create_info = InstanceCreateInfo::default()
        .application_info(&app_info)
        .enabled_extension_names(extension_names);

    Ok(unsafe { entry.create_instance(&create_info, None)? })
}

fn pick_physical_device(
    instance: &Instance,
    surface_fns: &InstanceSurfaceFns,
    surface: SurfaceKHR,
    gpu_preference: GpuPreference,
    compositor_device: Option<DrmDevice>,
) -> Result<(PhysicalDevice, u32, String), Box<dyn std::error::Error>> {
    let prefer_discrete = gpu_preference == GpuPreference::Discrete;
    let devices = unsafe { instance.enumerate_physical_devices()? };
    devices
        .into_iter()
        .filter_map(|physical_device| {
            let properties = unsafe { instance.get_physical_device_properties(physical_device) };
            let gpu_name = properties.device_name_as_c_str().unwrap_or(c"Unknown GPU");
            tracing::info!(
                gpu = ?gpu_name,
                device_type = ?properties.device_type,
                "Considering Vulkan GPU"
            );

            let rank = match properties.device_type {
                PhysicalDeviceType::INTEGRATED_GPU => {
                    if prefer_discrete {
                        1
                    } else {
                        0
                    }
                }
                PhysicalDeviceType::DISCRETE_GPU => {
                    if prefer_discrete {
                        0
                    } else {
                        1
                    }
                }
                PhysicalDeviceType::VIRTUAL_GPU => 2,
                PhysicalDeviceType::OTHER => 3,
                _ => return None,
            };
            let extensions = unsafe { instance.enumerate_device_extension_properties(physical_device) }.ok()?;
            let supports_extension = |name| {
                extensions
                    .iter()
                    .any(|extension| (unsafe { CStr::from_ptr(extension.extension_name.as_ptr()) }) == name)
            };
            if !supports_extension(KHR_SWAPCHAIN_NAME) {
                tracing::info!(
                    gpu = ?gpu_name,
                    "Skipping Vulkan GPU without swapchain support"
                );
                return None;
            }

            if let Some(DrmDevice(major, minor)) = compositor_device {
                if !supports_extension(ash::vk::EXT_PHYSICAL_DEVICE_DRM_NAME) {
                    tracing::info!(
                        gpu = ?gpu_name,
                        "Skipping Vulkan GPU without DRM device properties"
                    );
                    return None;
                }

                let mut drm = ash::vk::PhysicalDeviceDrmPropertiesEXT::default();
                let mut properties = ash::vk::PhysicalDeviceProperties2::default().push_next(&mut drm);
                unsafe { instance.get_physical_device_properties2(physical_device, &mut properties) };

                let device = (i64::from(major), i64::from(minor));
                // Wayland may identify the same GPU by its primary (display/rendering) or render-only DRM node.
                let matches_primary = drm.has_primary != 0 && (drm.primary_major, drm.primary_minor) == device;
                let matches_render = drm.has_render != 0 && (drm.render_major, drm.render_minor) == device;
                if !matches_primary && !matches_render {
                    tracing::info!(
                        gpu = ?gpu_name,
                        "Skipping Vulkan GPU that does not match Wayland's preferred device"
                    );
                    return None;
                }
            }

            let queue_family_index = unsafe {
                instance
                    .get_physical_device_queue_family_properties(physical_device)
                    .iter()
                    .enumerate()
                    .find_map(|(index, props)| {
                        let supports_graphics = props.queue_flags.contains(QueueFlags::GRAPHICS);
                        let supports_surface = surface_fns
                            .get_physical_device_surface_support(physical_device, index as u32, surface)
                            .unwrap_or(false);
                        (supports_graphics && supports_surface).then_some(index as u32)
                    })
            };
            let Some(queue_family_index) = queue_family_index else {
                tracing::info!(
                    gpu = ?gpu_name,
                    "Skipping Vulkan GPU without graphics presentation support"
                );
                return None;
            };

            Some((rank, physical_device, queue_family_index, properties))
        })
        .min_by_key(|(rank, ..)| *rank)
        .map(|(_, physical_device, queue_family_index, properties)| {
            let gpu_name = properties
                .device_name_as_c_str()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            tracing::info!(
                gpu = %gpu_name,
                device_type = ?properties.device_type,
                "Selected Vulkan GPU"
            );
            (physical_device, queue_family_index, gpu_name)
        })
        .ok_or_else(|| "No suitable Vulkan physical device found, GPU-less software implementations are skipped".into())
}

fn select_device_extensions(instance: &Instance, physical_device: PhysicalDevice) -> Vec<&'static CStr> {
    let mut enabled = BASE_DEVICE_EXTENSIONS.to_vec();
    #[cfg(target_os = "linux")]
    if let Ok(available) = unsafe { instance.enumerate_device_extension_properties(physical_device) } {
        let supports = |name: &CStr| {
            available
                .iter()
                .any(|ext| (unsafe { CStr::from_ptr(ext.extension_name.as_ptr()) }) == name)
        };
        if DMABUF_DEVICE_EXTENSIONS.iter().all(|ext| supports(ext)) {
            enabled.extend_from_slice(DMABUF_DEVICE_EXTENSIONS);
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (instance, physical_device);
    enabled
}

fn create_logical_device(
    instance: &Instance,
    physical_device: PhysicalDevice,
    queue_family_index: u32,
    device_extensions: &[&CStr],
) -> Result<(Device, Queue), Box<dyn std::error::Error>> {
    let queue_priorities = [1.0f32];
    let queue_create_info = DeviceQueueCreateInfo::default()
        .queue_family_index(queue_family_index)
        .queue_priorities(&queue_priorities);

    let features = PhysicalDeviceFeatures::default().sample_rate_shading(true);

    let extensions = device_extensions
        .iter()
        .map(|extension| extension.as_ptr())
        .collect::<Vec<_>>();

    let create_info = DeviceCreateInfo::default()
        .queue_create_infos(std::slice::from_ref(&queue_create_info))
        .enabled_extension_names(&extensions)
        .enabled_features(&features);

    let device = unsafe { instance.create_device(physical_device, &create_info, None)? };

    let queue = unsafe { device.get_device_queue(queue_family_index, 0) };

    Ok((device, queue))
}

#[allow(clippy::type_complexity)]
fn create_swapchain(
    shared: &VulkanInner,
    surface: SurfaceKHR,
    size: PhysicalSize<u32>,
    old_swapchain: Option<SwapchainKHR>,
    transparent: bool,
    wayland: bool,
) -> Result<(SwapchainKHR, Vec<Image>, Extent2D), Box<dyn std::error::Error>> {
    let surface_caps = unsafe {
        shared
            .surface_fns
            .get_physical_device_surface_capabilities(shared.physical_device, surface)?
    };

    let surface_formats = unsafe {
        shared
            .surface_fns
            .get_physical_device_surface_formats(shared.physical_device, surface)?
    };

    let format = surface_formats
        .iter()
        .find(|f| f.format == Format::B8G8R8A8_UNORM && f.color_space == ColorSpaceKHR::SRGB_NONLINEAR)
        .ok_or("No suitable Vulkan surface format found")?;

    // Prefer low-latency MAILBOX whenever supported (both Wayland and X11), falling back to FIFO.
    let present_modes = unsafe {
        shared
            .surface_fns
            .get_physical_device_surface_present_modes(shared.physical_device, surface)?
    };
    let _ = wayland;
    let present_mode = if present_modes.contains(&PresentModeKHR::MAILBOX) {
        PresentModeKHR::MAILBOX
    } else {
        PresentModeKHR::FIFO
    };

    let extent = if surface_caps.current_extent.width == u32::MAX {
        Extent2D {
            width: size
                .width
                .max(surface_caps.min_image_extent.width)
                .min(surface_caps.max_image_extent.width),
            height: size
                .height
                .max(surface_caps.min_image_extent.height)
                .min(surface_caps.max_image_extent.height),
        }
    } else {
        surface_caps.current_extent
    };
    // Request triple buffering (3 images) so `acquire_next_image` does not stall the main input thread on VSync.
    let wanted_image_count = 3;
    let mut image_count = surface_caps.min_image_count.max(wanted_image_count);
    if surface_caps.max_image_count > 0 {
        image_count = image_count.min(surface_caps.max_image_count);
    }

    // Select a supported transparency mode.
    let composite_alpha = if transparent {
        if surface_caps
            .supported_composite_alpha
            .contains(CompositeAlphaFlagsKHR::PRE_MULTIPLIED)
        {
            CompositeAlphaFlagsKHR::PRE_MULTIPLIED
        } else if surface_caps
            .supported_composite_alpha
            .contains(CompositeAlphaFlagsKHR::POST_MULTIPLIED)
        {
            CompositeAlphaFlagsKHR::POST_MULTIPLIED
        } else {
            return Err("Vulkan surface does not support transparent composite alpha".into());
        }
    } else {
        CompositeAlphaFlagsKHR::OPAQUE
    };

    let create_info = SwapchainCreateInfoKHR::default()
        .surface(surface)
        .min_image_count(image_count)
        .image_format(format.format)
        .image_color_space(format.color_space)
        .image_extent(extent)
        .image_array_layers(1)
        .image_usage(
            ImageUsageFlags::COLOR_ATTACHMENT
                | ImageUsageFlags::SAMPLED
                | ImageUsageFlags::TRANSFER_SRC
                | ImageUsageFlags::TRANSFER_DST,
        )
        .image_sharing_mode(SharingMode::EXCLUSIVE)
        .queue_family_indices(std::slice::from_ref(&shared.queue_family_index))
        .pre_transform(surface_caps.current_transform)
        .composite_alpha(composite_alpha)
        .present_mode(present_mode)
        .clipped(true)
        .old_swapchain(old_swapchain.unwrap_or(SwapchainKHR::null()));

    let swapchain = unsafe { shared.swapchain_fns.create_swapchain(&create_info, None)? };
    let images = unsafe { shared.swapchain_fns.get_swapchain_images(swapchain)? };

    Ok((swapchain, images, extent))
}

#[allow(clippy::too_many_arguments)]
fn create_gr_context(
    entry: &Entry,
    instance: &Instance,
    physical_device: PhysicalDevice,
    device: &Device,
    queue: Queue,
    queue_family_index: u32,
    gpu_resource_cache_limit: usize,
    instance_extensions: &[*const c_char],
    device_extensions: &[&CStr],
    api_version: u32,
) -> Result<DirectContext, Box<dyn std::error::Error>> {
    let get_proc = unsafe {
        |gpo: vk::GetProcOf| {
            let get_device_proc_addr = instance.fp_v1_0().get_device_proc_addr;

            match gpo {
                vk::GetProcOf::Instance(instance, name) => {
                    let vk_instance = ash::vk::Instance::from_raw(instance as _);
                    entry.get_instance_proc_addr(vk_instance, name)
                }
                vk::GetProcOf::Device(device, name) => {
                    let vk_device = ash::vk::Device::from_raw(device as _);
                    get_device_proc_addr(vk_device, name)
                }
            }
            .map(|f| f as _)
            .unwrap_or(ptr::null())
        }
    };

    let instance_extensions = instance_extensions
        .iter()
        .filter_map(|name| unsafe { CStr::from_ptr(*name) }.to_str().ok())
        .collect::<Vec<_>>();
    let device_extensions = device_extensions
        .iter()
        .filter_map(|extension| extension.to_str().ok())
        .collect::<Vec<_>>();

    let max_api_version = vk::Version::new(
        api_version_major(api_version) as usize,
        api_version_minor(api_version) as usize,
        api_version_patch(api_version) as usize,
    );

    let backend_context = unsafe {
        vk::BackendContext::new_builder(
            instance.handle().as_raw() as _,
            physical_device.as_raw() as _,
            device.handle().as_raw() as _,
            (queue.as_raw() as _, queue_family_index as usize),
            &get_proc,
            Some(max_api_version),
        )
        .with_extensions(&instance_extensions, &device_extensions)
        .build()
    };

    let about = unsafe { instance.get_physical_device_properties(physical_device) };
    let context_options = skia_shaders::context_options(&[
        &about.vendor_id.to_le_bytes(),
        &about.device_id.to_le_bytes(),
        &about.api_version.to_le_bytes(),
        &about.driver_version.to_le_bytes(),
        &about.pipeline_cache_uuid,
    ]);

    let mut gr_context = direct_contexts::make_vulkan(&backend_context, &context_options)
        .ok_or("Failed to create Vulkan Skia context")?;

    gr_context.set_resource_cache_limit(gpu_resource_cache_limit);

    Ok(gr_context)
}

fn create_frame_sync_objects(device: &Device) -> Result<(Semaphore, Semaphore, Fence), Box<dyn std::error::Error>> {
    let semaphore_info = SemaphoreCreateInfo::default();
    let fence_info = FenceCreateInfo::default().flags(FenceCreateFlags::SIGNALED);

    let image_available_semaphore = unsafe { device.create_semaphore(&semaphore_info, None)? };
    let skia_finished_semaphore = match unsafe { device.create_semaphore(&semaphore_info, None) } {
        Ok(sem) => sem,
        Err(err) => {
            unsafe { device.destroy_semaphore(image_available_semaphore, None) };
            return Err(err.into());
        }
    };
    let in_flight_fence = match unsafe { device.create_fence(&fence_info, None) } {
        Ok(fence) => fence,
        Err(err) => {
            unsafe {
                device.destroy_semaphore(skia_finished_semaphore, None);
                device.destroy_semaphore(image_available_semaphore, None);
            }
            return Err(err.into());
        }
    };

    Ok((image_available_semaphore, skia_finished_semaphore, in_flight_fence))
}

fn create_semaphores(device: &Device, count: usize) -> Result<Vec<Semaphore>, Box<dyn std::error::Error>> {
    let semaphore_info = SemaphoreCreateInfo::default();
    let mut out = Vec::with_capacity(count.max(1));
    for _ in 0..count.max(1) {
        let sem = unsafe { device.create_semaphore(&semaphore_info, None)? };
        out.push(sem);
    }
    Ok(out)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::sync::atomic::Ordering;

    use freya_engine::prelude::{
        AlphaType, Budgeted, Color, ColorType, Data, ISize, ImageInfo, Paint, RRect, Rect, RuntimeEffect,
        SurfaceOrigin, gpu,
    };

    use super::*;
    use crate::drivers::{shader_cache, skia_shaders::cache::FOUND};

    const EFFECT: &str = "half4 main(float2 at) { return half4(fract(at.x / 9), 0.5, fract(at.y / 7), 1); }";

    /// Draws what needs several shaders with a new context, and returns the picture and the time it took.
    fn draw(entry: &Entry) -> (Vec<u8>, Duration) {
        let instance = create_instance(entry, &[], API_VERSION_1_1).expect("an instance");
        let physical_device = unsafe { instance.enumerate_physical_devices() }.expect("devices")[0];
        let queues = unsafe { instance.get_physical_device_queue_family_properties(physical_device) };
        let queue_family = queues
            .iter()
            .position(|family| family.queue_flags.contains(QueueFlags::GRAPHICS))
            .expect("a queue") as u32;
        let (device, queue) = create_logical_device(&instance, physical_device, queue_family, &[]).expect("a device");
        let mut context = create_gr_context(
            entry,
            &instance,
            physical_device,
            &device,
            queue,
            queue_family,
            1 << 24,
            &[],
            &[],
            API_VERSION_1_1,
        )
        .expect("a context");

        let info = ImageInfo::new(ISize::new(64, 64), ColorType::RGBA8888, AlphaType::Premul, None);
        let begin = std::time::Instant::now();
        let mut surface = gpu::surfaces::render_target(
            &mut context,
            Budgeted::Yes,
            &info,
            None,
            SurfaceOrigin::TopLeft,
            None,
            false,
            None,
        )
        .expect("a surface");
        let canvas = surface.canvas();
        canvas.clear(Color::WHITE);
        let mut paint = Paint::default();
        paint.set_anti_alias(true);
        paint.set_shader(
            RuntimeEffect::make_for_shader(EFFECT, None)
                .expect("an effect")
                .make_shader(Data::new_empty(), &[], None),
        );
        canvas.draw_rrect(
            RRect::new_rect_xy(Rect::from_xywh(4.0, 4.0, 40.0, 30.0), 9.0, 9.0),
            &paint,
        );
        paint.set_shader(None);
        paint.set_color(Color::BLUE);
        canvas.draw_circle((40.0, 40.0), 20.0, &paint);
        let mut pixels = vec![0; 64 * 64 * 4];
        assert!(surface.read_pixels(&info, &mut pixels, 64 * 4, (0, 0)));
        let took = begin.elapsed();
        drop(surface);
        drop(context);
        unsafe {
            device.destroy_device(None);
            instance.destroy_instance(None);
        }
        (pixels, took)
    }

    #[test]
    #[ignore = "needs a GPU, and a process of its own"]
    fn skia_finds_its_shaders_again() {
        let folder = std::env::temp_dir().join(format!("zendia-skia-shaders-{}", std::process::id()));
        let entry = load_vulkan_entry().expect("Vulkan");
        let (plain, _) = draw(entry);
        assert_eq!(plain[..4], [255; 4]);
        assert_ne!(plain[(20 * 64 + 20) * 4..][..4], [255; 4]);

        shader_cache::keep_shaders_in(folder.clone(), "test");
        let (first, slow) = draw(entry);
        assert_eq!(FOUND.load(Ordering::Relaxed), 0);
        let count = || std::fs::read_dir(&folder).map_or(0, |files| files.count());
        let mut kept = 0;
        while kept == 0 || kept != count() {
            kept = count();
            std::thread::sleep(Duration::from_millis(200));
        }
        let (second, quick) = draw(entry);
        let found = FOUND.load(Ordering::Relaxed);
        println!("{kept} shaders kept, {found} found again; drawn in {slow:?}, then in {quick:?}");
        assert!(kept > 1 && found == kept, "{kept} kept, {found} found");
        assert!(first == plain && second == plain, "the pictures differ");

        // Damaged ones are as good as none.
        for file in std::fs::read_dir(&folder).unwrap().flatten() {
            let mut shader = std::fs::read(file.path()).unwrap();
            let middle = shader.len() * 3 / 4;
            shader[middle] ^= 1;
            std::fs::write(file.path(), shader).unwrap();
        }
        assert!(draw(entry).0 == plain, "the pictures differ");
        assert_eq!(FOUND.load(Ordering::Relaxed), found);
        let _ = std::fs::remove_dir_all(folder);
    }
}
