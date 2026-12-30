/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The backing stores the Compositor presents a page's frames in, as the UI sees them, and the images it shows.
//!
//! The Hub shares each backing store once, and then names the one that holds each new frame. The UI copies that frame
//! into an image of its own, so it never draws from memory the Compositor may paint into. The backing store on display
//! stays the UI's until the next frame replaces it, and then goes back to the Compositor, as `WebView::PageBackingStores`
//! has it.

use crate::hub;
use freya::elements::image::ImageHandle;
use freya::engine::prelude::{AlphaType, ColorType, ISize, ImageInfo, SkData, SkImage, raster_from_data};
use freya::prelude::Bytes;
use hub_protocol::ipc_types::hub_server::messages as server;
use hub_protocol::{
    Core_AnonymousBuffer, Gfx_IntSize, Gfx_ShareableBitmap, Gfx_SharedImage, OwnedDescriptor, SharedBitmap, alpha_type,
    bitmap_format,
};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
#[cfg(unix)]
use std::os::fd::AsRawFd;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_CPU_FRAME_SEQ: AtomicU64 = AtomicU64::new(1);

/// Shared memory, mapped for reading.
struct Mapping {
    address: *mut core::ffi::c_void,
    length: usize,
}

// SAFETY: `address` points to a process-wide read-only shared-memory region owned by this `Mapping` until `Drop`.
unsafe impl Send for Mapping {}
unsafe impl Sync for Mapping {}

impl Mapping {
    fn new(bitmap: &SharedBitmap) -> std::io::Result<Self> {
        Self::of_shared_memory(&bitmap.fd, bitmap.size_in_bytes())
    }

    fn of_shared_memory(memory: &OwnedDescriptor, length: usize) -> std::io::Result<Self> {
        if length == 0 {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        #[cfg(unix)]
        {
            // SAFETY: This maps a descriptor of shared memory that we own, read-only, and keeps it until the mapping drops.
            let address = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    length,
                    libc::PROT_READ,
                    libc::MAP_SHARED,
                    memory.as_raw_fd(),
                    0,
                )
            };
            if address == libc::MAP_FAILED {
                return Err(std::io::Error::last_os_error());
            }
            Ok(Self { address, length })
        }
        #[cfg(windows)]
        {
            use windows_sys::Win32::Foundation::HANDLE;
            use windows_sys::Win32::System::Memory::{FILE_MAP_READ, MapViewOfFile};

            // SAFETY: Maps the shared memory section handle read-only for `length` bytes; unmapped in `Drop`.
            let view = unsafe { MapViewOfFile(memory.as_raw() as HANDLE, FILE_MAP_READ, 0, 0, length) };
            if view.Value.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            Ok(Self {
                address: view.Value,
                length,
            })
        }
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "a successful mapping of a non-empty length is never null"
    )]
    fn bytes(&self) -> &[u8] {
        // SAFETY: The mapping is `length` bytes long and lives as long as `self`.
        unsafe { std::slice::from_raw_parts(self.address as *const u8, self.length) }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        #[cfg(unix)]
        // SAFETY: This unmaps what `new()` mapped, once.
        unsafe {
            libc::munmap(self.address, self.length);
        }
        #[cfg(windows)]
        // SAFETY: Unmaps the `MapViewOfFile` view created in `new()`.
        unsafe {
            use windows_sys::Win32::System::Memory::{MEMORY_MAPPED_VIEW_ADDRESS, UnmapViewOfFile};
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.address });
        }
    }
}

struct BackingStore {
    mapping: Arc<Mapping>,
    size: Gfx_IntSize,
    format: u32,
    alpha_type: u32,
}

impl BackingStore {
    fn new(bitmap: SharedBitmap) -> std::io::Result<Self> {
        Ok(Self {
            mapping: Arc::new(Mapping::new(&bitmap)?),
            size: bitmap.size,
            format: bitmap.format,
            alpha_type: bitmap.alpha_type,
        })
    }

    fn image_info(&self, width: i32, height: i32) -> ImageInfo {
        let color_type = match self.format {
            bitmap_format::BGRX8888 | bitmap_format::BGRA8888 => ColorType::BGRA8888,
            _ => ColorType::RGBA8888,
        };
        let alpha = match (self.format, self.alpha_type) {
            (bitmap_format::BGRX8888 | bitmap_format::RGBX8888, _) => AlphaType::Opaque,
            (_, alpha_type::PREMULTIPLIED) => AlphaType::Premul,
            _ => AlphaType::Unpremul,
        };
        ImageInfo::new(ISize::new(width, height), color_type, alpha, None)
    }

    /// Wraps this shared-memory backing store directly as a zero-copy `SharedCpuFrameImage`, keeping
    /// the mapping and Compositor release guard alive until the frame is replaced or dropped.
    fn wrap_zero_copy(
        &self,
        size: Gfx_IntSize,
        release_guard: Rc<BackingStoreReleaseToken>,
    ) -> Option<(Rc<SharedCpuFrameImage>, i32, i32, usize)> {
        let width = size.width.clamp(0, self.size.width);
        let height = size.height.clamp(0, self.size.height);
        if width <= 0 || height <= 0 {
            return None;
        }
        let pitch = self.size.width as usize * 4;
        let byte_len = pitch.checked_mul(height as usize)?;
        let bytes = self.mapping.bytes().get(..byte_len)?;
        let info = self.image_info(width, height);
        // SAFETY: `SharedCpuFrameImage` drops `sk_image` before `_mapping` and `_release_guard`, so the
        // mapped bytes remain valid and exclusively owned by the UI for the full lifetime of `sk_image`.
        let data = unsafe { SkData::new_bytes(bytes) };
        let sk_image = raster_from_data(&info, data, pitch)?;
        Some((
            Rc::new(SharedCpuFrameImage {
                sk_image,
                info,
                pitch,
                byte_len,
                mapping: Arc::clone(&self.mapping),
                _release_guard: release_guard,
            }),
            width,
            height,
            pitch,
        ))
    }

    /// Copies the part of the backing store that holds a frame of this size as sendable raw pixel bytes.
    fn copy_raw_frame(&self, size: Gfx_IntSize) -> Option<RawFrame> {
        let width = size.width.clamp(0, self.size.width);
        let height = size.height.clamp(0, self.size.height);
        if width == 0 || height == 0 {
            return None;
        }
        let pitch = self.size.width as usize * 4;
        let bytes = Bytes::copy_from_slice(&self.mapping.bytes()[..pitch * height as usize]);
        Some(RawFrame {
            bytes,
            width,
            height,
            pitch,
            format: self.format,
            alpha_type: self.alpha_type,
        })
    }

    /// Copies the part of the backing store that holds a frame of this size.
    fn copy_frame(&self, size: Gfx_IntSize) -> Option<ImageHandle> {
        self.copy_raw_frame(size)?.to_image_handle()
    }
}

/// CPU pixel frame copied from a Compositor backing store so it can be sent to another window (e.g. Picture-in-Picture).
#[derive(Clone)]
pub struct RawFrame {
    pub bytes: Bytes,
    pub width: i32,
    pub height: i32,
    pub pitch: usize,
    pub format: u32,
    pub alpha_type: u32,
}

impl RawFrame {
    /// Converts the raw pixel buffer into a Freya Skia [`ImageHandle`] on the receiving window's thread.
    pub fn to_image_handle(&self) -> Option<ImageHandle> {
        if self.width <= 0 || self.height <= 0 {
            return None;
        }
        let color_type = match self.format {
            bitmap_format::BGRX8888 | bitmap_format::BGRA8888 => ColorType::BGRA8888,
            _ => ColorType::RGBA8888,
        };
        let alpha = match (self.format, self.alpha_type) {
            (bitmap_format::BGRX8888 | bitmap_format::RGBX8888, _) => AlphaType::Opaque,
            (_, alpha_type::PREMULTIPLIED) => AlphaType::Premul,
            _ => AlphaType::Unpremul,
        };
        let info = ImageInfo::new(ISize::new(self.width, self.height), color_type, alpha, None);
        let bytes = self.bytes.clone();
        // SAFETY: The image handle owns `bytes`, which outlives the image made from them.
        let data = unsafe { SkData::new_bytes(&bytes) };
        let image = raster_from_data(&info, data, self.pitch)?;
        Some(ImageHandle::new(image, bytes))
    }
}

/// Reads a small shared bitmap, such as a favicon, into straight RGBA bytes the UI owns: `(width, height, rgba)`.
pub fn read_bitmap_as_rgba(bitmap: &SharedBitmap) -> Option<(u32, u32, Vec<u8>)> {
    let (width, height) = (bitmap.size.width, bitmap.size.height);
    if width <= 0 || height <= 0 {
        return None;
    }
    let mapping = Mapping::new(bitmap).ok()?;
    let mut rgba = mapping.bytes().to_vec();
    let bgr = matches!(bitmap.format, bitmap_format::BGRX8888 | bitmap_format::BGRA8888);
    let opaque = matches!(bitmap.format, bitmap_format::BGRX8888 | bitmap_format::RGBX8888);
    let premultiplied = !opaque && bitmap.alpha_type == alpha_type::PREMULTIPLIED;
    for pixel in rgba.as_chunks_mut::<4>().0 {
        if bgr {
            pixel.swap(0, 2);
        }
        if opaque {
            pixel[3] = 255;
        } else if premultiplied && pixel[3] != 0 && pixel[3] != 255 {
            let alpha = pixel[3] as u32;
            for channel in &mut pixel[..3] {
                *channel = ((*channel as u32 * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    Some((width as u32, height as u32, rgba))
}

/// The bytes of shared memory that the Hub handed over.
pub fn read_shared_memory(buffer: &Core_AnonymousBuffer) -> Option<Vec<u8>> {
    let (size, memory) = buffer.shared_memory.as_ref()?;
    let mapping = Mapping::of_shared_memory(memory, usize::try_from(*size).ok()?).ok()?;
    Some(mapping.bytes().to_vec())
}

/// What the UI does with a frame the Hub presents.
pub struct Presentation {
    /// The frame to show now, unless it is in memory the UI cannot read.
    pub frame: Option<ImageHandle>,
    /// The backing store that goes back to the Compositor.
    pub release: Option<i32>,
}

#[derive(Default)]
pub struct PageBackingStores {
    page_id: u64,
    front: Option<i32>,
    stores: HashMap<i32, BackingStore>,
    // NB: Backing stores in GPU memory, which this UI does not show. The Hub presents from those in CPU memory once
    //     the UI asks it to, but it still shares both.
    other_ids: HashSet<i32>,
}

impl PageBackingStores {
    pub fn page_id(&self) -> u64 {
        self.page_id
    }

    fn take(&mut self, ids: Vec<i32>, images: Vec<Gfx_SharedImage>) {
        for (id, image) in ids.into_iter().zip(images) {
            match image {
                Gfx_SharedImage::ShareableBitmap(Gfx_ShareableBitmap(Some(bitmap))) => {
                    match BackingStore::new(bitmap) {
                        Ok(store) => {
                            self.stores.insert(id, store);
                        }
                        Err(error) => {
                            eprintln!("zendia: Unable to map backing store {id}: {error}");
                            self.other_ids.insert(id);
                        }
                    }
                }
                _ => {
                    self.other_ids.insert(id);
                }
            }
        }
    }

    /// Replaces every backing store. The first of the new ones becomes the front backing store.
    pub fn install(&mut self, page_id: u64, ids: Vec<i32>, images: Vec<Gfx_SharedImage>) {
        self.page_id = page_id;
        self.front = ids.first().copied();
        self.stores.clear();
        self.other_ids.clear();
        self.take(ids, images);
    }

    pub fn add(&mut self, ids: Vec<i32>, images: Vec<Gfx_SharedImage>) {
        self.take(ids, images);
    }

    pub fn retire(&mut self, ids: &[i32]) {
        for id in ids {
            if Some(*id) == self.front {
                continue;
            }
            self.stores.remove(id);
            self.other_ids.remove(id);
        }
    }

    pub fn clear(&mut self) {
        self.front = None;
        self.stores.clear();
        self.other_ids.clear();
    }

    pub fn present(&mut self, id: i32, size: Gfx_IntSize) -> Presentation {
        let is_ours = self.stores.contains_key(&id) || self.other_ids.contains(&id);
        if !is_ours || Some(id) == self.front {
            // NB: A frame in a backing store that is gone, or not one of ours, goes straight back.
            return Presentation {
                frame: None,
                release: if is_ours { None } else { Some(id) },
            };
        }
        let frame = self.stores.get(&id).and_then(|store| store.copy_frame(size));
        let release = self.front.replace(id);
        Presentation { frame, release }
    }

    /// Like [`Self::present`], returning a sendable [`RawFrame`] instead of a window-bound [`ImageHandle`].
    pub fn present_raw(&mut self, id: i32, size: Gfx_IntSize) -> (Option<RawFrame>, Option<i32>) {
        let is_ours = self.stores.contains_key(&id) || self.other_ids.contains(&id);
        if !is_ours || Some(id) == self.front {
            return (None, if is_ours { None } else { Some(id) });
        }
        let frame = self.stores.get(&id).and_then(|store| store.copy_raw_frame(size));
        let release = self.front.replace(id);
        (frame, release)
    }
}

/// Keeps a zero-copy raster `SkImage`, its shared-memory `Mapping`, and the Compositor release token
/// alive together. Field drop order guarantees `sk_image` drops before `mapping` and `_release_guard`.
struct SharedCpuFrameImage {
    sk_image: SkImage,
    info: ImageInfo,
    pitch: usize,
    byte_len: usize,
    mapping: Arc<Mapping>,
    _release_guard: Rc<BackingStoreReleaseToken>,
}

/// Reusable per-surface GPU staging texture for CPU-backed page frames so uploading new frames via
/// `write_pixels` reuses one texture instead of filling Skia's GPU resource cache with stale per-frame
/// raster `SkImage` uploads.
#[derive(Default)]
pub struct CpuFrameGpuStage {
    surface: Option<skia_safe::Surface>,
    size: (i32, i32),
    color_type: Option<ColorType>,
    alpha_type: Option<AlphaType>,
    last_view_id: Option<u64>,
    last_seq: u64,
}

impl CpuFrameGpuStage {
    /// Whether there is no surface to draw with, or the graphics driver that it belonged to is gone.
    fn has_lost_surface(&mut self) -> bool {
        self.surface.as_mut().is_none_or(|surface| {
            surface
                .recording_context()
                .is_some_and(|mut context| context.abandoned())
        })
    }

    pub fn clear(&mut self) {
        self.surface = None;
        self.size = (0, 0);
        self.color_type = None;
        self.alpha_type = None;
        self.last_view_id = None;
        self.last_seq = 0;
    }
}

/// Releases a presented DMA-BUF backing store back to the Hub Compositor once neither `FrameStore`
/// nor any in-flight GPU swapchain submission references it.
pub struct BackingStoreReleaseToken {
    page_id: u64,
    bitmap_id: i32,
    disarmed: Cell<bool>,
}

impl BackingStoreReleaseToken {
    fn new(page_id: u64, bitmap_id: i32) -> Rc<Self> {
        Rc::new(Self {
            page_id,
            bitmap_id,
            disarmed: Cell::new(false),
        })
    }

    fn disarm(&self) {
        self.disarmed.set(true);
    }
}

impl Drop for BackingStoreReleaseToken {
    fn drop(&mut self) {
        if !self.disarmed.get() {
            hub::connection().post_or_log(server::ReleaseBackingStore {
                page_id: self.page_id,
                bitmap_id: self.bitmap_id,
            });
        }
    }
}

#[derive(Clone)]
enum PresentedFrameContent {
    #[cfg(target_os = "linux")]
    DmaBuf {
        imported: Rc<freya_winit::ImportedDmaBuf>,
        release_guard: Rc<BackingStoreReleaseToken>,
    },
    #[cfg(target_os = "windows")]
    D3DSharedTexture {
        imported: Rc<freya_winit::ImportedD3DTexture>,
        release_guard: Rc<BackingStoreReleaseToken>,
    },
    Cpu {
        image: Rc<SharedCpuFrameImage>,
        release_guard: Rc<BackingStoreReleaseToken>,
        format: u32,
        alpha_type: u32,
        seq: u64,
    },
}

/// The most recent frame presented for a view on the UI thread, drawn directly inside
/// `PageSurface`'s `RenderCallback` with zero Freya component re-renders or layout passes.
#[derive(Clone)]
pub struct PresentedFrame {
    view_id: u64,
    content: PresentedFrameContent,
    bitmap_id: i32,
    damage_rect: Rc<Cell<Option<(i32, i32, i32, i32)>>>,
    pub size: (i32, i32),
    pub device_pixel_ratio: f64,
}

impl PresentedFrame {
    pub fn sk_image(&self) -> &SkImage {
        match &self.content {
            #[cfg(target_os = "linux")]
            PresentedFrameContent::DmaBuf { imported, .. } => imported.sk_image(),
            #[cfg(target_os = "windows")]
            PresentedFrameContent::D3DSharedTexture { imported, .. } => imported.sk_image(),
            PresentedFrameContent::Cpu { image, .. } => &image.sk_image,
        }
    }

    /// Returns a Skia image ready to draw onto `canvas`. For zero-copy DMA-BUF / D3D12 shared textures
    /// this returns the imported GPU texture directly; for CPU shared-memory frames on GPU canvases this
    /// uploads pixels directly into `gpu_stage`'s single reusable GPU surface via `write_pixels` (matching
    /// the native pixel format to avoid BGRA->RGBA swizzles and uploading only `damage_rect` on incremental
    /// updates) without allocating new textures or polluting Skia's GPU resource cache.
    pub fn image_for_canvas(&self, canvas: &skia_safe::Canvas, gpu_stage: &mut CpuFrameGpuStage) -> SkImage {
        match &self.content {
            #[cfg(target_os = "linux")]
            PresentedFrameContent::DmaBuf { imported, .. } => {
                if gpu_stage.surface.is_some() {
                    gpu_stage.clear();
                }
                imported.sk_image().clone()
            }
            #[cfg(target_os = "windows")]
            PresentedFrameContent::D3DSharedTexture { imported, .. } => {
                if gpu_stage.surface.is_some() {
                    gpu_stage.clear();
                }
                imported.sk_image().clone()
            }
            PresentedFrameContent::Cpu { image, seq, .. } => {
                if canvas.recording_context().is_some() {
                    let (w, h) = self.size;
                    let src_color = image.info.color_type();
                    let fallback_color = canvas.image_info().color_type();
                    let dst_alpha = image.info.alpha_type();
                    let needs_new = gpu_stage.has_lost_surface()
                        || gpu_stage.size != (w, h)
                        || gpu_stage.alpha_type != Some(dst_alpha)
                        || (gpu_stage.color_type != Some(src_color) && gpu_stage.color_type != Some(fallback_color));
                    if needs_new {
                        // Prefer matching the source shared bitmap's exact color type (BGRA8888) so
                        // `write_pixels` avoids a full-screen CPU BGRA->RGBA swizzle on every frame.
                        let preferred_info = ImageInfo::new(ISize::new(w, h), src_color, dst_alpha, None);
                        let (surface, chosen_color) = match canvas.new_surface(&preferred_info, None) {
                            Some(surface) => (Some(surface), src_color),
                            None if fallback_color != src_color => {
                                let fallback_info = ImageInfo::new(ISize::new(w, h), fallback_color, dst_alpha, None);
                                (canvas.new_surface(&fallback_info, None), fallback_color)
                            }
                            None => (None, src_color),
                        };
                        gpu_stage.surface = surface;
                        gpu_stage.size = (w, h);
                        gpu_stage.color_type = Some(chosen_color);
                        gpu_stage.alpha_type = Some(dst_alpha);
                        gpu_stage.last_view_id = None;
                        gpu_stage.last_seq = 0;
                    }
                    if let Some(surface) = gpu_stage.surface.as_mut() {
                        if gpu_stage.last_seq != *seq
                            && let Some(pixels) = image.mapping.bytes().get(..image.byte_len)
                        {
                            let can_partial = gpu_stage.last_view_id == Some(self.view_id)
                                && gpu_stage.last_seq.saturating_add(1) == *seq;
                            let mut uploaded = false;
                            if can_partial
                                && let Some((rx, ry, rw, rh)) = self.damage_rect.get()
                                && rw > 0
                                && rh > 0
                            {
                                let x0 = rx.clamp(0, w);
                                let y0 = ry.clamp(0, h);
                                let x1 = rx.saturating_add(rw).clamp(0, w);
                                let y1 = ry.saturating_add(rh).clamp(0, h);
                                let dw = x1 - x0;
                                let dh = y1 - y0;
                                if dw > 0
                                    && dh > 0
                                    && (dw as i64 * dh as i64) * 4 < (w as i64 * h as i64) * 3
                                    && let Some(start) = (y0 as usize)
                                        .checked_mul(image.pitch)
                                        .and_then(|row_off| row_off.checked_add((x0 as usize) * 4))
                                    && let Some(sub_pixels) = pixels.get(start..)
                                {
                                    let sub_info = ImageInfo::new(
                                        ISize::new(dw, dh),
                                        image.info.color_type(),
                                        image.info.alpha_type(),
                                        None,
                                    );
                                    uploaded =
                                        surface
                                            .canvas()
                                            .write_pixels(&sub_info, sub_pixels, image.pitch, (x0, y0));
                                }
                            }
                            if !uploaded {
                                uploaded = surface.canvas().write_pixels(&image.info, pixels, image.pitch, (0, 0));
                            }
                            if uploaded {
                                gpu_stage.last_seq = *seq;
                                gpu_stage.last_view_id = Some(self.view_id);
                            }
                        }
                        if gpu_stage.last_seq == *seq {
                            if let Some(temp) = surface.make_temporary_image() {
                                return temp;
                            }
                            return surface.image_snapshot();
                        }
                    }
                } else if gpu_stage.surface.is_some() {
                    // Release any stale GPU staging surface when drawing onto a Software fallback canvas.
                    gpu_stage.clear();
                }
                image.sk_image.clone()
            }
        }
    }

    fn disarm_release(&self) {
        match &self.content {
            #[cfg(target_os = "linux")]
            PresentedFrameContent::DmaBuf { release_guard, .. } => release_guard.disarm(),
            #[cfg(target_os = "windows")]
            PresentedFrameContent::D3DSharedTexture { release_guard, .. } => release_guard.disarm(),
            PresentedFrameContent::Cpu { release_guard, .. } => release_guard.disarm(),
        }
    }

    /// Record that this frame was sampled during the active GPU `present` pass so the backing
    /// store is held until the GPU finishes reading it before being returned to the Compositor.
    pub fn record_drawn(&self) {
        #[cfg(target_os = "linux")]
        if let PresentedFrameContent::DmaBuf {
            imported,
            release_guard,
        } = &self.content
        {
            imported.record_drawn(Rc::clone(release_guard) as Rc<dyn std::any::Any>);
        }
        #[cfg(target_os = "windows")]
        if let PresentedFrameContent::D3DSharedTexture {
            imported,
            release_guard,
        } = &self.content
        {
            imported.record_drawn(Rc::clone(release_guard) as Rc<dyn std::any::Any>);
        }
    }

    /// On-demand CPU pixel copy for screenshots, region capture, or WebChat cropping.
    pub fn to_raw_frame(&self) -> Option<RawFrame> {
        match &self.content {
            PresentedFrameContent::Cpu {
                image,
                format,
                alpha_type,
                ..
            } => {
                let bytes = Bytes::copy_from_slice(image.mapping.bytes().get(..image.byte_len)?);
                Some(RawFrame {
                    bytes,
                    width: self.size.0,
                    height: self.size.1,
                    pitch: image.pitch,
                    format: *format,
                    alpha_type: *alpha_type,
                })
            }
            #[cfg(target_os = "linux")]
            PresentedFrameContent::DmaBuf { imported, .. } => {
                let (tex_w, tex_h, bgra) = imported.read_bgra_pixels()?;
                crop_bgra_to_raw_frame(tex_w, tex_h, bgra, self.size)
            }
            #[cfg(target_os = "windows")]
            PresentedFrameContent::D3DSharedTexture { imported, .. } => {
                let (tex_w, tex_h, bgra) = imported.read_bgra_pixels()?;
                crop_bgra_to_raw_frame(tex_w, tex_h, bgra, self.size)
            }
        }
    }

    /// On-demand Freya [`ImageHandle`] snapshot (used by Glance link preview animation).
    pub fn to_image_handle(&self) -> Option<ImageHandle> {
        self.to_raw_frame()?.to_image_handle()
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn crop_bgra_to_raw_frame(tex_w: u32, tex_h: u32, bgra: Vec<u8>, size: (i32, i32)) -> Option<RawFrame> {
    let w = size.0.clamp(0, tex_w as i32);
    let h = size.1.clamp(0, tex_h as i32);
    if w == 0 || h == 0 {
        return None;
    }
    let src_pitch = tex_w as usize * 4;
    let dst_pitch = w as usize * 4;
    let bytes = if w as u32 == tex_w && h as u32 == tex_h {
        Bytes::from(bgra)
    } else {
        let mut cropped = Vec::with_capacity(dst_pitch * h as usize);
        for row in 0..h as usize {
            let start = row * src_pitch;
            cropped.extend_from_slice(&bgra[start..start + dst_pitch]);
        }
        Bytes::from(cropped)
    };
    Some(RawFrame {
        bytes,
        width: w,
        height: h,
        pitch: dst_pitch,
        format: bitmap_format::BGRA8888,
        alpha_type: alpha_type::PREMULTIPLIED,
    })
}

enum ViewBackingStore {
    Cpu(BackingStore),
    #[cfg(target_os = "linux")]
    DmaBuf {
        imported: Rc<freya_winit::ImportedDmaBuf>,
        size: Gfx_IntSize,
    },
    #[cfg(target_os = "windows")]
    D3DSharedTexture {
        imported: Rc<freya_winit::ImportedD3DTexture>,
        size: Gfx_IntSize,
    },
}

#[derive(Default)]
struct ViewBackingStores {
    page_id: u64,
    front: Option<i32>,
    /// True when `front`'s release is owned by a `BackingStoreReleaseToken` stored in `PRESENTED_FRAMES`.
    front_owned_by_frame_store: bool,
    stores: HashMap<i32, ViewBackingStore>,
    other_ids: HashSet<i32>,
}

/// Outcome of installing a view's backing store set.
pub struct InstallBackingStoresResult {
    /// True if any Linux DMA-BUF could not be imported into Vulkan Skia (caller should request CPU fallback).
    pub dmabuf_import_failed: bool,
    /// When installation failed completely, release the initial front store right away.
    pub release_front_id: Option<i32>,
}

/// Outcome of presenting a backing store on the UI thread.
pub struct PresentViewResult {
    pub presented: bool,
    pub first_frame: bool,
    pub size: (i32, i32),
    pub dpr: f64,
    pub immediate_release: Option<i32>,
}

impl ViewBackingStores {
    fn take(&mut self, ids: Vec<i32>, images: Vec<Gfx_SharedImage>) -> bool {
        let mut dmabuf_import_failed = false;
        for (id, image) in ids.into_iter().zip(images) {
            match image {
                Gfx_SharedImage::ShareableBitmap(Gfx_ShareableBitmap(Some(bitmap))) => {
                    match BackingStore::new(bitmap) {
                        Ok(store) => {
                            self.stores.insert(id, ViewBackingStore::Cpu(store));
                        }
                        Err(error) => {
                            eprintln!("zendia: Unable to map backing store {id}: {error}");
                            self.other_ids.insert(id);
                        }
                    }
                }
                #[cfg(target_os = "linux")]
                Gfx_SharedImage::LinuxDmaBuf(dmabuf) => {
                    let imported = if dmabuf.objects.len() == 1 && dmabuf.planes.len() == 1 {
                        let plane = &dmabuf.planes[0];
                        let fd = dmabuf.objects[0].0.as_raw_fd();
                        let width = u32::try_from(dmabuf.size.width).unwrap_or(0);
                        let height = u32::try_from(dmabuf.size.height).unwrap_or(0);
                        freya_winit::import_dmabuf(&freya_winit::DmaBufImportParams {
                            fd,
                            width,
                            height,
                            drm_format: dmabuf.drm_format,
                            modifier: dmabuf.modifier,
                            offset: plane.offset,
                            pitch: plane.pitch,
                        })
                    } else {
                        Err("multi-plane DMA-BUF backing stores are unsupported".to_string())
                    };
                    match imported {
                        Ok(imported) => {
                            self.stores.insert(
                                id,
                                ViewBackingStore::DmaBuf {
                                    imported,
                                    size: dmabuf.size,
                                },
                            );
                        }
                        Err(error) => {
                            eprintln!("zendia: DMA-BUF import failed for store {id} ({error}); falling back to CPU");
                            dmabuf_import_failed = true;
                            self.other_ids.insert(id);
                        }
                    }
                }
                #[cfg(target_os = "windows")]
                Gfx_SharedImage::D3DSharedTexture(d3d) => {
                    let width = u32::try_from(d3d.size.width).unwrap_or(0);
                    let height = u32::try_from(d3d.size.height).unwrap_or(0);
                    let nt_handle = d3d.handle.0.as_raw() as *mut std::ffi::c_void;
                    match freya_winit::import_d3d_shared_texture(nt_handle, width, height) {
                        Ok(imported) => {
                            self.stores.insert(
                                id,
                                ViewBackingStore::D3DSharedTexture {
                                    imported,
                                    size: d3d.size,
                                },
                            );
                        }
                        Err(error) => {
                            eprintln!(
                                "zendia: D3D12 shared texture import failed for store {id} ({error}); falling back to CPU"
                            );
                            dmabuf_import_failed = true;
                            self.other_ids.insert(id);
                        }
                    }
                }
                _ => {
                    self.other_ids.insert(id);
                }
            }
        }
        dmabuf_import_failed
    }

    fn install(&mut self, page_id: u64, ids: Vec<i32>, images: Vec<Gfx_SharedImage>) -> InstallBackingStoresResult {
        let initial_front = ids.first().copied();
        self.page_id = page_id;
        self.front = initial_front;
        self.front_owned_by_frame_store = false;
        self.stores.clear();
        self.other_ids.clear();
        let dmabuf_import_failed = self.take(ids, images);
        if dmabuf_import_failed && self.stores.is_empty() {
            self.front = None;
            return InstallBackingStoresResult {
                dmabuf_import_failed: true,
                release_front_id: initial_front,
            };
        }
        InstallBackingStoresResult {
            dmabuf_import_failed,
            release_front_id: None,
        }
    }

    fn add(&mut self, ids: Vec<i32>, images: Vec<Gfx_SharedImage>) -> bool {
        self.take(ids, images)
    }

    fn retire(&mut self, ids: &[i32]) {
        for id in ids {
            if Some(*id) == self.front {
                self.front = None;
                self.front_owned_by_frame_store = false;
            }
            self.stores.remove(id);
            self.other_ids.remove(id);
        }
    }

    fn clear(&mut self) {
        self.front = None;
        self.front_owned_by_frame_store = false;
        self.stores.clear();
        self.other_ids.clear();
    }

    fn present(&mut self, view_id: u64, id: i32, size: Gfx_IntSize, dpr: f64) -> (Option<PresentedFrame>, Option<i32>) {
        let is_ours = self.stores.contains_key(&id) || self.other_ids.contains(&id);
        if !is_ours || Some(id) == self.front {
            return (None, if is_ours { None } else { Some(id) });
        }
        let (frame, new_owned_by_frame_store) = match self.stores.get(&id) {
            Some(ViewBackingStore::Cpu(store)) => {
                let release_guard = BackingStoreReleaseToken::new(self.page_id, id);
                let frame =
                    store
                        .wrap_zero_copy(size, Rc::clone(&release_guard))
                        .map(|(image, width, height, _pitch)| {
                            let seq = NEXT_CPU_FRAME_SEQ.fetch_add(1, Ordering::Relaxed);
                            PresentedFrame {
                                view_id,
                                content: PresentedFrameContent::Cpu {
                                    image,
                                    release_guard,
                                    format: store.format,
                                    alpha_type: store.alpha_type,
                                    seq,
                                },
                                bitmap_id: id,
                                damage_rect: Rc::new(Cell::new(None)),
                                size: (width, height),
                                device_pixel_ratio: dpr,
                            }
                        });
                let owned = frame.is_some();
                (frame, owned)
            }
            #[cfg(target_os = "linux")]
            Some(ViewBackingStore::DmaBuf {
                imported,
                size: store_size,
            }) => {
                let width = size.width.clamp(0, store_size.width);
                let height = size.height.clamp(0, store_size.height);
                if width > 0 && height > 0 {
                    imported.mark_updated();
                    let release_guard = BackingStoreReleaseToken::new(self.page_id, id);
                    (
                        Some(PresentedFrame {
                            view_id,
                            content: PresentedFrameContent::DmaBuf {
                                imported: Rc::clone(imported),
                                release_guard,
                            },
                            bitmap_id: id,
                            damage_rect: Rc::new(Cell::new(None)),
                            size: (width, height),
                            device_pixel_ratio: dpr,
                        }),
                        true,
                    )
                } else {
                    (None, false)
                }
            }
            #[cfg(target_os = "windows")]
            Some(ViewBackingStore::D3DSharedTexture {
                imported,
                size: store_size,
            }) => {
                let width = size.width.clamp(0, store_size.width);
                let height = size.height.clamp(0, store_size.height);
                if width > 0 && height > 0 {
                    let release_guard = BackingStoreReleaseToken::new(self.page_id, id);
                    (
                        Some(PresentedFrame {
                            view_id,
                            content: PresentedFrameContent::D3DSharedTexture {
                                imported: Rc::clone(imported),
                                release_guard,
                            },
                            bitmap_id: id,
                            damage_rect: Rc::new(Cell::new(None)),
                            size: (width, height),
                            device_pixel_ratio: dpr,
                        }),
                        true,
                    )
                } else {
                    (None, false)
                }
            }
            None => (None, false),
        };

        let prev_front = self.front.replace(id);
        let prev_owned_by_frame_store =
            std::mem::replace(&mut self.front_owned_by_frame_store, new_owned_by_frame_store);
        let immediate_release = if prev_owned_by_frame_store { None } else { prev_front };
        (frame, immediate_release)
    }
}

thread_local! {
    static VIEW_BACKING_STORES: RefCell<HashMap<u64, ViewBackingStores>> = RefCell::new(HashMap::new());
    static PRESENTED_FRAMES: RefCell<HashMap<u64, PresentedFrame>> = RefCell::new(HashMap::new());
    static LAST_BACKING_STORE_RENEW: Cell<Option<(std::time::Instant, bool)>> = const { Cell::new(None) };
}

/// Has the graphics driver tell `frames` when it was rebuilt while the browser runs.
pub struct DriverChangePlugin;

impl freya_winit::plugins::FreyaPlugin for DriverChangePlugin {
    fn plugin_id(&self) -> &'static str {
        "zendia-driver-change"
    }

    fn on_event(&mut self, event: &mut freya_winit::plugins::PluginEvent, _handle: freya_winit::plugins::PluginHandle) {
        if matches!(event, freya_winit::plugins::PluginEvent::GraphicsDriverChanged { .. }) {
            renew_view_backing_stores();
        }
    }
}

/// Drops any GPU-imported frames and backing stores tied to a destroyed graphics context before the next redraw
/// samples them, then asks Hub for fresh backing stores (deduplicated across multi-window TDR recovery bursts).
fn renew_view_backing_stores() {
    // 1. Purge GPU-imported presented frames and backing stores immediately before `request_redraw()` can sample
    //    textures owned by the destroyed GPU context. Disarm release tokens for purged entries because Hub is about
    //    to replace their backing store set cleanly below.
    PRESENTED_FRAMES.with(|frames| {
        frames.borrow_mut().retain(|_, frame| {
            let is_gpu_imported = match &frame.content {
                PresentedFrameContent::Cpu { .. } => false,
                #[cfg(target_os = "linux")]
                PresentedFrameContent::DmaBuf { .. } => true,
                #[cfg(target_os = "windows")]
                PresentedFrameContent::D3DSharedTexture { .. } => true,
            };
            if is_gpu_imported {
                frame.disarm_release();
                false
            } else {
                true
            }
        });
    });
    VIEW_BACKING_STORES.with(|stores| {
        for view_stores in stores.borrow_mut().values_mut() {
            view_stores.stores.retain(|_, store| match store {
                ViewBackingStore::Cpu(_) => true,
                #[cfg(target_os = "linux")]
                ViewBackingStore::DmaBuf { .. } => false,
                #[cfg(target_os = "windows")]
                ViewBackingStore::D3DSharedTexture { .. } => false,
            });
            if let Some(front_id) = view_stores.front
                && !view_stores.stores.contains_key(&front_id)
            {
                view_stores.front = None;
                view_stores.front_owned_by_frame_store = false;
            }
        }
    });

    // 2. Deduplicate multi-window GraphicsDriverChanged bursts so recovering N windows from the same TDR does not
    //    send 2*N redundant ViewSetPresentsFromCpuMemory toggles per view.
    let presents_from_cpu_memory = !freya_winit::supports_gpu_presentation();
    let now = std::time::Instant::now();
    let recently_renewed = LAST_BACKING_STORE_RENEW.with(|slot| {
        if let Some((prev_at, prev_cpu)) = slot.get()
            && prev_cpu == presents_from_cpu_memory
            && now.duration_since(prev_at) < std::time::Duration::from_millis(150)
        {
            return true;
        }
        slot.set(Some((now, presents_from_cpu_memory)));
        false
    });
    if recently_renewed {
        return;
    }

    let views: Vec<u64> = VIEW_BACKING_STORES.with(|stores| stores.borrow().keys().copied().collect());
    let hub = hub::connection();
    for view_id in views {
        // NB: The Compositor makes new backing stores only when this changes.
        for presents_from_cpu_memory in [!presents_from_cpu_memory, presents_from_cpu_memory] {
            hub.post_or_log(server::ViewSetPresentsFromCpuMemory {
                view_id,
                presents_from_cpu_memory,
            });
        }
    }
}

pub fn install_view_backing_stores(
    view_id: u64,
    page_id: u64,
    ids: Vec<i32>,
    images: Vec<Gfx_SharedImage>,
) -> InstallBackingStoresResult {
    VIEW_BACKING_STORES.with(|stores| {
        stores
            .borrow_mut()
            .entry(view_id)
            .or_default()
            .install(page_id, ids, images)
    })
}

pub fn add_view_backing_stores(view_id: u64, ids: Vec<i32>, images: Vec<Gfx_SharedImage>) -> bool {
    VIEW_BACKING_STORES.with(|stores| stores.borrow_mut().entry(view_id).or_default().add(ids, images))
}

pub fn retire_view_backing_stores(view_id: u64, ids: &[i32]) {
    VIEW_BACKING_STORES.with(|stores| {
        if let Some(view_stores) = stores.borrow_mut().get_mut(&view_id) {
            view_stores.retire(ids);
        }
    });
    PRESENTED_FRAMES.with(|frames| {
        let mut frames = frames.borrow_mut();
        if frames.get(&view_id).is_some_and(|frame| ids.contains(&frame.bitmap_id))
            && let Some(removed) = frames.remove(&view_id)
        {
            removed.disarm_release();
        }
    });
}

pub fn clear_view_backing_stores(view_id: u64) {
    VIEW_BACKING_STORES.with(|stores| {
        if let Some(view_stores) = stores.borrow_mut().get_mut(&view_id) {
            view_stores.clear();
        }
    });
    PRESENTED_FRAMES.with(|frames| {
        if let Some(removed) = frames.borrow_mut().remove(&view_id) {
            removed.disarm_release();
        }
    });
}

pub fn present_view_backing_store(
    view_id: u64,
    page_id: u64,
    bitmap_id: i32,
    size: Gfx_IntSize,
    dpr: f64,
) -> PresentViewResult {
    let (presented_frame, immediate_release) = VIEW_BACKING_STORES.with(|stores| {
        let mut map = stores.borrow_mut();
        match map.get_mut(&view_id) {
            Some(view_stores) if view_stores.page_id == page_id => view_stores.present(view_id, bitmap_id, size, dpr),
            _ => (None, Some(bitmap_id)),
        }
    });
    if let Some(frame) = presented_frame {
        let size = frame.size;
        let dpr = frame.device_pixel_ratio;
        let first_frame = PRESENTED_FRAMES.with(|frames| frames.borrow_mut().insert(view_id, frame).is_none());
        crate::ui::liquid_glass::adapt::notify_backdrop_changed();
        PresentViewResult {
            presented: true,
            first_frame,
            size,
            dpr,
            immediate_release,
        }
    } else {
        PresentViewResult {
            presented: false,
            first_frame: false,
            size: (0, 0),
            dpr,
            immediate_release,
        }
    }
}

pub fn record_view_damage_rect(view_id: u64, bitmap_id: i32, rect: hub_protocol::Gfx_IntRect) {
    PRESENTED_FRAMES.with(|frames| {
        if let Some(frame) = frames.borrow().get(&view_id)
            && frame.bitmap_id == bitmap_id
        {
            frame.damage_rect.set(Some((rect.x, rect.y, rect.width, rect.height)));
            crate::ui::liquid_glass::adapt::notify_backdrop_changed();
        }
    });
}

pub fn remove_view_frames(view_id: u64) {
    VIEW_BACKING_STORES.with(|stores| {
        stores.borrow_mut().remove(&view_id);
    });
    PRESENTED_FRAMES.with(|frames| {
        frames.borrow_mut().remove(&view_id);
    });
}

pub fn clear_all_view_frames() {
    PRESENTED_FRAMES.with(|frames| {
        for frame in frames.borrow().values() {
            frame.disarm_release();
        }
        frames.borrow_mut().clear();
    });
    VIEW_BACKING_STORES.with(|stores| {
        stores.borrow_mut().clear();
    });
}

pub fn latest_presented_frame(view_id: u64) -> Option<PresentedFrame> {
    PRESENTED_FRAMES.with(|frames| frames.borrow().get(&view_id).cloned())
}

pub fn has_presented_frame(view_id: u64) -> bool {
    PRESENTED_FRAMES.with(|frames| frames.borrow().contains_key(&view_id))
}

pub fn latest_raw_frame(view_id: u64) -> Option<(RawFrame, f64)> {
    let frame = latest_presented_frame(view_id)?;
    let raw = frame.to_raw_frame()?;
    Some((raw, frame.device_pixel_ratio))
}

pub fn latest_image_handle(view_id: u64) -> Option<(ImageHandle, (i32, i32), f64)> {
    let frame = latest_presented_frame(view_id)?;
    let handle = frame.to_image_handle()?;
    Some((handle, frame.size, frame.device_pixel_ratio))
}
