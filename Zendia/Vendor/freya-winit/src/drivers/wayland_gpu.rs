use std::{os::fd::AsRawFd, ptr, sync::OnceLock};

use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
use wayland_client::{Connection, Dispatch, QueueHandle, backend::Backend, delegate_noop, protocol::wl_registry};
use wayland_protocols::wp::linux_dmabuf::zv1::client::{
    zwp_linux_dmabuf_feedback_v1::{self, ZwpLinuxDmabufFeedbackV1},
    zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
};
use winit::window::Window;

use crate::drivers::vulkan::DrmDevice;

/// `DRM_FORMAT_XRGB8888` (`fourcc_code('X', 'R', '2', '4')`).
const DRM_FORMAT_XRGB8888: u32 = u32::from_le_bytes(*b"XR24");
/// `DRM_FORMAT_ARGB8888` (`fourcc_code('A', 'R', '2', '4')`).
const DRM_FORMAT_ARGB8888: u32 = u32::from_le_bytes(*b"AR24");

/// Preferred DRM device and supported modifiers reported by the Wayland compositor.
#[derive(Clone, Debug)]
pub(crate) struct WaylandGpuInfo {
    pub device: DrmDevice,
    pub xrgb8888_modifiers: Vec<u64>,
}

struct MappedFormatTable {
    ptr: *const u8,
    len: usize,
}

impl MappedFormatTable {
    fn as_slice(&self) -> &[u8] {
        // SAFETY: `ptr` was successfully `mmap`'d for `len` readable bytes until `Drop`.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

impl Drop for MappedFormatTable {
    fn drop(&mut self) {
        unsafe {
            libc::munmap(self.ptr as *mut libc::c_void, self.len);
        }
    }
}

#[derive(Default)]
struct WaylandFeedback {
    dmabuf: Option<ZwpLinuxDmabufV1>,
    feedback: Option<ZwpLinuxDmabufFeedbackV1>,
    main_device: Option<u64>,
    format_table: Option<MappedFormatTable>,
    tranche_device: Option<u64>,
    tranche_modifiers: Vec<u64>,
    xrgb8888_modifiers: Vec<u64>,
}

fn query_feedback(connection: &Connection) -> Option<WaylandGpuInfo> {
    let mut queue = connection.new_event_queue();
    let _registry = connection.display().get_registry(&queue.handle(), ());
    let mut state = WaylandFeedback::default();
    let result = queue.roundtrip(&mut state).and_then(|_| queue.roundtrip(&mut state));

    if let Some(feedback) = state.feedback.take() {
        feedback.destroy();
    }
    if let Some(dmabuf) = state.dmabuf.take() {
        dmabuf.destroy();
    }
    let _ = connection.flush();

    if let Err(error) = result {
        tracing::warn!(%error, "Failed to read Wayland DMA-BUF feedback");
        return None;
    }

    let Some(device) = state.main_device else {
        tracing::info!("Wayland DMA-BUF feedback did not provide a preferred GPU");
        return None;
    };

    let major = libc::major(device as libc::dev_t);
    let minor = libc::minor(device as libc::dev_t);
    tracing::info!(
        major,
        minor,
        modifier_count = state.xrgb8888_modifiers.len(),
        "Wayland compositor's preferred DRM device"
    );

    Some(WaylandGpuInfo {
        device: DrmDevice(major, minor),
        xrgb8888_modifiers: state.xrgb8888_modifiers,
    })
}

/// Cached Wayland DMA-BUF feedback so `probe_presentation_gpu()` and window Vulkan initialization
/// share a single compositor query instead of repeating Wayland roundtrips and `mmap`/`munmap`.
static WAYLAND_GPU_INFO: OnceLock<Option<WaylandGpuInfo>> = OnceLock::new();

/// Seeds the cached compositor DRM device from the persisted GPU probe cache so Vulkan initialization
/// does not issue redundant foreign-display Wayland roundtrips when the probe cache hits.
pub(crate) fn seed_cached_device(device: DrmDevice, xrgb8888_modifiers: Vec<u64>) {
    let _ = WAYLAND_GPU_INFO.set(Some(WaylandGpuInfo {
        device,
        xrgb8888_modifiers,
    }));
}

/// Read the compositor's preferred DRM device from an existing window's Wayland display.
pub(crate) fn preferred_device(window: &Window) -> Option<DrmDevice> {
    let RawDisplayHandle::Wayland(display) = window.display_handle().ok()?.as_raw() else {
        return None;
    };
    if let Some(cached) = WAYLAND_GPU_INFO.get() {
        return cached.as_ref().map(|info| info.device);
    }
    // The window keeps the borrowed display alive until this connection is dropped.
    let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
    let connection = Connection::from_backend(backend);
    let info = query_feedback(&connection);
    let device = info.as_ref().map(|info| info.device);
    let _ = WAYLAND_GPU_INFO.set(info);
    device
}

/// Read the compositor's preferred DRM device and supported modifiers by opening a
/// temporary Wayland connection before any window is created.
pub(crate) fn query_wayland_gpu_info() -> Option<WaylandGpuInfo> {
    WAYLAND_GPU_INFO
        .get_or_init(|| {
            let connection = Connection::connect_to_env().ok()?;
            query_feedback(&connection)
        })
        .clone()
}

impl Dispatch<wl_registry::WlRegistry, ()> for WaylandFeedback {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
            && interface == "zwp_linux_dmabuf_v1"
            && version >= 4
            && state.dmabuf.is_none()
        {
            let dmabuf: ZwpLinuxDmabufV1 = registry.bind(name, 4, queue, ());
            state.feedback = Some(dmabuf.get_default_feedback(queue, ()));
            state.dmabuf = Some(dmabuf);
        }
    }
}

impl Dispatch<ZwpLinuxDmabufFeedbackV1, ()> for WaylandFeedback {
    fn event(
        state: &mut Self,
        _: &ZwpLinuxDmabufFeedbackV1,
        event: zwp_linux_dmabuf_feedback_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_linux_dmabuf_feedback_v1::Event::MainDevice { device } => {
                state.main_device = device.try_into().ok().map(u64::from_ne_bytes);
            }
            zwp_linux_dmabuf_feedback_v1::Event::FormatTable { fd, size } => {
                let len = size as usize;
                if len == 0 {
                    state.format_table = None;
                    return;
                }
                let mapped = unsafe {
                    libc::mmap(
                        ptr::null_mut(),
                        len,
                        libc::PROT_READ,
                        libc::MAP_PRIVATE,
                        fd.as_raw_fd(),
                        0,
                    )
                };
                if mapped != libc::MAP_FAILED {
                    state.format_table = Some(MappedFormatTable {
                        ptr: mapped.cast::<u8>(),
                        len,
                    });
                }
            }
            zwp_linux_dmabuf_feedback_v1::Event::TrancheTargetDevice { device } => {
                state.tranche_device = device.try_into().ok().map(u64::from_ne_bytes);
            }
            zwp_linux_dmabuf_feedback_v1::Event::TrancheFormats { indices } => {
                // Each entry in the format table is 16 bytes: u32 format, u32 padding, u64 modifier.
                const ENTRY_SIZE: usize = 16;
                let Some(table) = state.format_table.as_ref().map(MappedFormatTable::as_slice) else {
                    return;
                };
                for chunk in indices.chunks_exact(2) {
                    let index = u16::from_ne_bytes([chunk[0], chunk[1]]) as usize;
                    let offset = index.saturating_mul(ENTRY_SIZE);
                    let Some(entry) = table.get(offset..offset + ENTRY_SIZE) else {
                        continue;
                    };
                    let format = u32::from_ne_bytes([entry[0], entry[1], entry[2], entry[3]]);
                    let modifier = u64::from_ne_bytes([
                        entry[8], entry[9], entry[10], entry[11], entry[12], entry[13], entry[14], entry[15],
                    ]);
                    if format == DRM_FORMAT_XRGB8888 || format == DRM_FORMAT_ARGB8888 {
                        state.tranche_modifiers.push(modifier);
                    }
                }
            }
            zwp_linux_dmabuf_feedback_v1::Event::TrancheDone => {
                if state.tranche_device.is_some() && state.tranche_device == state.main_device {
                    for modifier in state.tranche_modifiers.drain(..) {
                        if !state.xrgb8888_modifiers.contains(&modifier) {
                            state.xrgb8888_modifiers.push(modifier);
                        }
                    }
                } else {
                    state.tranche_modifiers.clear();
                }
                state.tranche_device = None;
            }
            _ => {}
        }
    }
}

delegate_noop!(WaylandFeedback: ignore ZwpLinuxDmabufV1);
