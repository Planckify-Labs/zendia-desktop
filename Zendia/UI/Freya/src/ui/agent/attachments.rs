/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! File attachment validation, OS file dialogs (`rfd`), drag-and-drop staging, and clipboard file/image paste helpers
//! for the Agent composer and standing Instructions editor.

use crate::ui::panels::DockHostState;
use freya::elements::image::ImageHandle;
use freya::engine::prelude::{
    CubicResampler, FilterMode, MipmapMode, Paint, SamplingOptions, SkData, SkImage, SkRect, raster_n32_premul,
};
use freya::prelude::*;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command as ProcessCommand, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use zendia_browser_core::agent::{AttachmentKind, InstructionAttachment};

pub const MAX_ATTACH_FILES: usize = 10;
pub const MAX_ATTACH_BYTES: u64 = 25 * 1024 * 1024;

static PASTE_SEQ: AtomicU64 = AtomicU64::new(1);

fn display_file_label(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// Validates a single local path against Zendia's 25 MB regular-file rules and builds an [`InstructionAttachment`].
pub fn validate_file_path(path: &Path) -> Result<InstructionAttachment, String> {
    let label = display_file_label(path);
    let meta = fs::metadata(path).map_err(|_| format!("{label} could not be read."))?;
    if meta.is_dir() {
        return Err(format!("{label} is a folder."));
    }
    if meta.len() > MAX_ATTACH_BYTES {
        return Err(format!("{label} is over 25 MB."));
    }
    let full_path = path.to_string_lossy().into_owned();
    let kind = match AttachmentKind::from_filename(&label) {
        // A name without an image extension (an image saved from a page whose address had none) is still shown as
        // the picture it is.
        AttachmentKind::Document if file_is_image(path) => AttachmentKind::Image,
        kind => kind,
    };
    Ok(InstructionAttachment {
        name: label,
        path: full_path,
        size_bytes: meta.len(),
        kind,
    })
}

/// Whether the file at `path` starts like an image (PNG, JPEG, GIF, WebP, BMP, AVIF, SVG), whatever its name says.
pub fn file_is_image(path: &Path) -> bool {
    use std::io::Read as _;
    let mut head = [0u8; 512];
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let n = file.read(&mut head).unwrap_or(0);
    zendia_browser_core::webchat::sniff_image_mime(&head[..n]).is_some()
}

/// Validates and stages `incoming` paths onto `existing` composer attachments, enforcing the 10-file limit, 25 MB per
/// file limit, non-folder rule, and deduplication by path. Returns `(updated_list, optional_warning_notice)`.
pub fn stage_attachment_paths(
    existing: &[InstructionAttachment],
    incoming: &[PathBuf],
) -> (Vec<InstructionAttachment>, Option<String>) {
    let mut out = existing.to_vec();
    let mut notice: Option<String> = None;

    for path in incoming {
        if out.len() >= MAX_ATTACH_FILES {
            if notice.is_none() {
                notice = Some(format!("Only {MAX_ATTACH_FILES} files go with a request."));
            }
            break;
        }
        let path_str = path.to_string_lossy();
        if out.iter().any(|item| !item.path.is_empty() && item.path == path_str) {
            continue;
        }
        match validate_file_path(path) {
            Ok(att) => out.push(att),
            Err(err) => {
                if notice.is_none() {
                    notice = Some(err);
                }
            }
        }
    }

    (out, notice)
}

/// Percent-decodes a `file://` URI path into a local [`PathBuf`].
pub fn decode_file_uri(uri: &str) -> Option<PathBuf> {
    let rest = uri
        .strip_prefix("file://localhost/")
        .map(|s| format!("/{s}"))
        .or_else(|| uri.strip_prefix("file:///").map(|s| format!("/{s}")))?;
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = ((bytes[i + 1] as char).to_digit(16), (bytes[i + 2] as char).to_digit(16))
        {
            out.push(((hi << 4) | lo) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    let decoded = String::from_utf8(out).ok()?;
    Some(PathBuf::from(decoded))
}

/// Parses clipboard text (`text/uri-list`, `x-special/gnome-copied-files`, or newline-separated local paths) into
/// candidate [`PathBuf`]s.
///
/// Explicit `file://` URIs are always returned so folders/oversized files surface clear warnings; plain text lines
/// without `file://` are treated as file paths only when every non-empty line is an existing absolute path (`/...`),
/// ensuring ordinary text snippets starting with `/path` still paste into the composer text field.
pub fn parse_clipboard_file_paths(raw: &str) -> Vec<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<&str> = trimmed
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    if matches!(lines.first().copied(), Some("copy" | "cut")) {
        lines.remove(0);
    }
    if lines.is_empty() {
        return Vec::new();
    }

    if lines.iter().all(|l| l.starts_with("file://")) {
        return lines.iter().filter_map(|l| decode_file_uri(l)).collect();
    }

    if lines
        .iter()
        .all(|l| Path::new(l).is_absolute() && Path::new(l).exists())
    {
        return lines.into_iter().map(PathBuf::from).collect();
    }

    Vec::new()
}

fn run_clipboard_cmd(program: &str, args: &[&str]) -> Option<Vec<u8>> {
    let output = ProcessCommand::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() || output.stdout.is_empty() {
        return None;
    }
    Some(output.stdout)
}

/// Attempts to read an image (`image/png` or `image/jpeg`) from the system clipboard (`arboard` on Windows/macOS
/// or `wl-paste` / `xclip` on Linux) and write it to `<temp_dir>/zendia-pasted-<ts>-<seq>.<ext>`.
pub fn read_clipboard_image_to_temp_file() -> Option<PathBuf> {
    let mut found: Option<(Vec<u8>, &'static str)> = None;

    #[cfg(not(target_os = "linux"))]
    {
        if let Ok(mut cb) = arboard::Clipboard::new()
            && let Ok(img) = cb.get_image()
            && img.width > 0
            && img.height > 0
        {
            let mut png_bytes = Vec::new();
            let encoded = {
                let mut encoder = png::Encoder::new(&mut png_bytes, img.width as u32, img.height as u32);
                encoder.set_color(png::ColorType::Rgba);
                encoder.set_depth(png::BitDepth::Eight);
                encoder
                    .write_header()
                    .ok()
                    .is_some_and(|mut writer| writer.write_image_data(&img.bytes).is_ok())
            };
            if encoded {
                found = Some((png_bytes, "png"));
            }
        }
    }

    #[cfg(target_os = "linux")]
    if std::env::var_os("WAYLAND_DISPLAY").is_some()
        && let Some(types_raw) = run_clipboard_cmd("wl-paste", &["--list-types"])
    {
        let types = String::from_utf8_lossy(&types_raw);
        if types.lines().any(|t| t.trim() == "image/png") {
            if let Some(bytes) = run_clipboard_cmd("wl-paste", &["--no-newline", "--type", "image/png"]) {
                found = Some((bytes, "png"));
            }
        } else if types.lines().any(|t| t.trim() == "image/jpeg")
            && let Some(bytes) = run_clipboard_cmd("wl-paste", &["--no-newline", "--type", "image/jpeg"])
        {
            found = Some((bytes, "jpg"));
        }
    }

    if found.is_none()
        && std::env::var_os("DISPLAY").is_some()
        && let Some(targets_raw) = run_clipboard_cmd("xclip", &["-selection", "clipboard", "-t", "TARGETS", "-o"])
    {
        let targets = String::from_utf8_lossy(&targets_raw);
        if targets.lines().any(|t| t.trim() == "image/png") {
            if let Some(bytes) = run_clipboard_cmd("xclip", &["-selection", "clipboard", "-t", "image/png", "-o"]) {
                found = Some((bytes, "png"));
            }
        } else if targets.lines().any(|t| t.trim() == "image/jpeg")
            && let Some(bytes) = run_clipboard_cmd("xclip", &["-selection", "clipboard", "-t", "image/jpeg", "-o"])
        {
            found = Some((bytes, "jpg"));
        }
    }

    // Fallback on Linux when neither `wl-paste` nor `xclip` is installed: read clipboard image directly via `arboard`
    // (supports X11 and Wayland wlr-data-control).
    #[cfg(target_os = "linux")]
    if found.is_none()
        && let Ok(mut cb) = arboard::Clipboard::new()
        && let Ok(img) = cb.get_image()
        && img.width > 0
        && img.height > 0
    {
        let mut png_bytes = Vec::new();
        let encoded = {
            let mut encoder = png::Encoder::new(&mut png_bytes, img.width as u32, img.height as u32);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .write_header()
                .ok()
                .is_some_and(|mut writer| writer.write_image_data(&img.bytes).is_ok())
        };
        if encoded {
            found = Some((png_bytes, "png"));
        }
    }

    let (bytes, ext) = found?;
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let seq = PASTE_SEQ.fetch_add(1, Ordering::Relaxed);
    let dest = std::env::temp_dir().join(format!("zendia-pasted-{ts}-{seq}.{ext}"));
    fs::write(&dest, &bytes).ok()?;
    Some(dest)
}

/// Opens a native OS file picker on a background thread (keeping Slide-mode panels pinned open while the dialog has
/// focus) and delivers chosen [`PathBuf`]s back on the UI thread.
pub fn pick_files_async(
    title: &'static str,
    multiple: bool,
    dock_state: Option<DockHostState>,
    on_picked: impl FnOnce(Vec<PathBuf>) + 'static,
) {
    struct PickerDepthGuard(Option<DockHostState>);
    impl Drop for PickerDepthGuard {
        fn drop(&mut self) {
            if let Some(mut ds) = self.0 {
                let cur = *ds.file_picker_depth.peek();
                ds.file_picker_depth.set(cur.saturating_sub(1));
            }
        }
    }

    if let Some(mut ds) = dock_state {
        let cur = *ds.file_picker_depth.peek();
        ds.file_picker_depth.set(cur.saturating_add(1));
    }
    let guard = PickerDepthGuard(dock_state);
    let (tx, rx) = async_channel::bounded::<Vec<PathBuf>>(1);
    let _ = std::thread::Builder::new()
        .name("zendia-file-picker".to_string())
        .spawn(move || {
            let dialog = rfd::FileDialog::new().set_title(title);
            let picked = if multiple {
                dialog.pick_files().unwrap_or_default()
            } else {
                dialog.pick_file().into_iter().collect()
            };
            let _ = tx.send_blocking(picked);
        });
    spawn(async move {
        let _guard = guard;
        let picked = rx.recv().await.unwrap_or_default();
        drop(_guard);
        if !picked.is_empty() {
            on_picked(picked);
        }
    });
}

/// Returns whether a local attachment path points to a readable image file suitable for thumbnail preview.
pub fn is_previewable_local_image(att: &InstructionAttachment) -> bool {
    att.kind == AttachmentKind::Image && !att.path.is_empty() && Path::new(&att.path).is_file()
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ThumbCacheKey {
    path: PathBuf,
    size_bytes: u64,
    modified_nanos: u128,
    target_px: u32,
}

impl ThumbCacheKey {
    fn from_path(path: &Path, target_px: u32) -> Option<Self> {
        let meta = fs::metadata(path).ok()?;
        if !meta.is_file() {
            return None;
        }
        let modified_nanos = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        Some(Self {
            path: path.to_path_buf(),
            size_bytes: meta.len(),
            modified_nanos,
            target_px,
        })
    }
}

const MAX_CACHED_THUMBS: usize = 64;

static THUMB_CACHE: LazyLock<Mutex<HashMap<ThumbCacheKey, Option<ImageHandle>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Draws an SVG (an image dragged out of a page is often one) at its own proportions, its longer side `side` px.
fn rasterize_svg(raw: &[u8], side: u32) -> Option<SkImage> {
    let mut dom = freya::engine::prelude::svg::Dom::from_bytes(raw, freya::engine::prelude::FontMgr::empty()).ok()?;
    let intrinsic = dom.root().intrinsic_size();
    let (w, h) = if intrinsic.width > 0.0 && intrinsic.height > 0.0 {
        (intrinsic.width, intrinsic.height)
    } else {
        (1.0, 1.0)
    };
    let scale = side as f32 / w.max(h);
    let (out_w, out_h) = ((w * scale).round().max(1.0) as i32, (h * scale).round().max(1.0) as i32);
    let mut surface = raster_n32_premul((out_w, out_h))?;
    dom.set_container_size((w, h));
    let canvas = surface.canvas();
    canvas.scale((scale, scale));
    dom.render(canvas);
    Some(surface.image_snapshot())
}

/// Decodes a local image file into a crisp, center-cropped (`object-fit: cover`) square [`ImageHandle`] at `target_px`.
///
/// Unlike Freya's default `ImageViewer` `DecodeMode::FromLayout` (which downsamples using `.min()` and then upscales
/// the narrow dimension when `AspectRatio::Max` is used, making portrait/panoramic screenshots blurry), this crops the
/// centered square at full source resolution first and downsamples progressively in 2x linear steps before a final
/// Mitchell cubic pass.
pub fn decode_cover_thumbnail(path: &Path, target_px: u32) -> Option<ImageHandle> {
    let raw = fs::read(path).ok()?;
    let data = SkData::new_copy(&raw);
    let decoded = match SkImage::from_encoded(data) {
        Some(image) => image,
        None => rasterize_svg(&raw, target_px.max(1) * 2)?,
    };
    let decoded = decoded.make_raster_image(None, None).unwrap_or(decoded);
    let nw = decoded.width();
    let nh = decoded.height();
    if nw <= 0 || nh <= 0 {
        return None;
    }

    let crop_side = nw.min(nh) as f32;
    let sx = (nw as f32 - crop_side) * 0.5;
    let sy = (nh as f32 - crop_side) * 0.5;
    let out_side = (target_px.max(1) as f32).min(crop_side).round().max(1.0) as i32;

    let mut paint = Paint::default();
    paint.set_anti_alias(true);
    let linear = SamplingOptions::new(FilterMode::Linear, MipmapMode::None);
    let mitchell = SamplingOptions::from(CubicResampler::mitchell());

    let mut current: Option<SkImage> = None;
    let mut cur_side = crop_side;

    // Progressive 2x halving avoids single-pass box aliasing when shrinking high-res screenshots/photos.
    while cur_side > (out_side as f32) * 2.0 {
        let next_side = ((cur_side * 0.5).round() as i32).max(out_side);
        let mut surface = raster_n32_premul((next_side, next_side))?;
        let dst = SkRect::from_xywh(0.0, 0.0, next_side as f32, next_side as f32);
        if let Some(ref img) = current {
            surface
                .canvas()
                .draw_image_rect_with_sampling_options(img, None, dst, linear, &paint);
        } else {
            let scale = next_side as f32 / crop_side;
            let cover_dst = SkRect::from_xywh(-sx * scale, -sy * scale, nw as f32 * scale, nh as f32 * scale);
            surface
                .canvas()
                .draw_image_rect_with_sampling_options(&decoded, None, cover_dst, linear, &paint);
        }
        current = Some(surface.image_snapshot());
        cur_side = next_side as f32;
        if next_side == out_side {
            return current.map(|img| ImageHandle::new(img, Bytes::new()));
        }
    }

    let mut surface = raster_n32_premul((out_side, out_side))?;
    let dst = SkRect::from_xywh(0.0, 0.0, out_side as f32, out_side as f32);
    let final_sampling = if (cur_side - out_side as f32).abs() < 0.5 {
        linear
    } else {
        mitchell
    };
    if let Some(ref img) = current {
        surface
            .canvas()
            .draw_image_rect_with_sampling_options(img, None, dst, final_sampling, &paint);
    } else {
        let scale = out_side as f32 / crop_side;
        let cover_dst = SkRect::from_xywh(-sx * scale, -sy * scale, nw as f32 * scale, nh as f32 * scale);
        surface
            .canvas()
            .draw_image_rect_with_sampling_options(&decoded, None, cover_dst, final_sampling, &paint);
    }
    Some(ImageHandle::new(surface.image_snapshot(), Bytes::new()))
}

fn store_cached_thumb(key: ThumbCacheKey, handle: Option<ImageHandle>) {
    let mut guard = THUMB_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if guard.len() >= MAX_CACHED_THUMBS && !guard.contains_key(&key) {
        guard.clear();
    }
    guard.insert(key, handle);
}

/// Crisp, HiDPI-aware square cover thumbnail component used by staged composer tiles and instruction file cards.
#[derive(Clone, PartialEq)]
pub struct AttachmentImagePreview {
    pub path: PathBuf,
    pub size: f32,
    pub static_snapshot: bool,
    pub key: DiffKey,
}

impl KeyExt for AttachmentImagePreview {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for AttachmentImagePreview {
    fn render(&self) -> impl IntoElement {
        let mut ready_seq = use_state(|| 0u64);
        let _ = *ready_seq.read();

        let scale = (*Platform::get().current_window().scale_factor.read() as f32).clamp(1.0, 4.0);
        let target_px = ((self.size * scale.max(2.0)).ceil() as u32).clamp(64, 512);
        let cache_key = ThumbCacheKey::from_path(&self.path, target_px);

        let cached_entry = cache_key
            .as_ref()
            .and_then(|k| THUMB_CACHE.lock().unwrap_or_else(|e| e.into_inner()).get(k).cloned());

        let resolved: Option<ImageHandle> = match (cached_entry, cache_key.clone()) {
            (Some(entry), _) => entry,
            (None, Some(k)) if self.static_snapshot => {
                let decoded = decode_cover_thumbnail(&self.path, target_px);
                store_cached_thumb(k, decoded.clone());
                decoded
            }
            (None, _) => None,
        };

        use_side_effect_with_deps(&(cache_key.clone(), self.static_snapshot), move |(key_opt, is_snap)| {
            if *is_snap {
                return;
            }
            let Some(k) = key_opt.clone() else {
                return;
            };
            let already_cached = THUMB_CACHE.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&k);
            if already_cached {
                return;
            }
            let path = k.path.clone();
            let px = k.target_px;
            let (tx, rx) = async_channel::bounded::<Option<ImageHandle>>(1);
            let _ = std::thread::Builder::new()
                .name("zendia-thumb-decode".to_string())
                .spawn(move || {
                    let _ = tx.send_blocking(decode_cover_thumbnail(&path, px));
                });
            spawn(async move {
                if let Ok(decoded) = rx.recv().await {
                    store_cached_thumb(k, decoded);
                    let next = ready_seq.peek().wrapping_add(1);
                    ready_seq.set(next);
                }
            });
        });

        if let Some(handle) = resolved {
            image(handle)
                .width(Size::px(self.size))
                .height(Size::px(self.size))
                .aspect_ratio(AspectRatio::Max)
                .image_cover(ImageCover::Center)
                .sampling_mode(SamplingMode::Mitchell)
                .into_element()
        } else {
            rect()
                .width(Size::px(self.size))
                .height(Size::px(self.size))
                .into_element()
        }
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freya::engine::prelude::{Color4f, EncodedImageFormat};

    #[test]
    fn decode_cover_thumbnail_draws_svg_images() {
        let dir = std::env::temp_dir().join(format!("zendia-thumb-svg-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pic.svg");
        fs::write(
            &path,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="90"><rect width="120" height="90" fill="green"/></svg>"#,
        )
        .unwrap();
        assert!(decode_cover_thumbnail(&path, 64).is_some());
        fs::write(&path, "not an image").unwrap();
        assert!(decode_cover_thumbnail(&path, 64).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn decode_cover_thumbnail_crops_tall_and_wide_images_crisply() {
        let dir = std::env::temp_dir().join(format!("zendia-thumb-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // Build a 160x960 (1:6 tall) image with blue top/bottom bars and a bright red 160x160 center square.
        let mut surface = raster_n32_premul((160, 960)).unwrap();
        surface.canvas().clear(Color4f::new(0.0, 0.2, 0.9, 1.0));
        let mut red_paint = Paint::default();
        red_paint.set_color4f(Color4f::new(0.95, 0.1, 0.1, 1.0), None);
        surface
            .canvas()
            .draw_rect(SkRect::from_xywh(0.0, 400.0, 160.0, 160.0), &red_paint);
        let png_data = surface
            .image_snapshot()
            .encode(None, EncodedImageFormat::PNG, Some(100))
            .unwrap();
        let img_path = dir.join("tall-slide.png");
        fs::write(&img_path, png_data.as_bytes()).unwrap();

        let thumb = decode_cover_thumbnail(&img_path, 144).expect("thumbnail should decode");
        // Must be an exact 144x144 square (NOT 24x144!).
        assert_eq!(thumb.image.width(), 144);
        assert_eq!(thumb.image.height(), 144);

        // Verify top, center, and bottom pixels all came from the red center square, not squashed blue bars.
        let pixmap = thumb.image.peek_pixels().expect("raster pixels");
        for &(px, py) in &[(72, 8), (72, 72), (72, 136)] {
            let col = pixmap.get_color((px, py));
            assert!(col.r() > 200, "expected red crop at ({px},{py}), got {col:?}");
            assert!(col.b() < 60, "expected minimal blue bleed at ({px},{py}), got {col:?}");
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn decode_file_uri_handles_percent_encoding_and_localhost() {
        assert_eq!(
            decode_file_uri("file:///home/user/My%20File%20%231.png"),
            Some(PathBuf::from("/home/user/My File #1.png"))
        );
        assert_eq!(
            decode_file_uri("file://localhost/tmp/capture.jpg"),
            Some(PathBuf::from("/tmp/capture.jpg"))
        );
        assert_eq!(decode_file_uri("https://example.com/a.png"), None);
    }

    #[test]
    fn parse_clipboard_file_paths_supports_gnome_and_uri_lists_without_swallowing_prose() {
        let gnome = "copy\nfile:///tmp/one.png\nfile:///tmp/two%20space.pdf\n";
        assert_eq!(
            parse_clipboard_file_paths(gnome),
            vec![PathBuf::from("/tmp/one.png"), PathBuf::from("/tmp/two space.pdf")]
        );

        let prose = "/not-a-real-file-on-disk-99999\nand normal text";
        assert!(parse_clipboard_file_paths(prose).is_empty());
    }

    #[test]
    fn stage_attachment_paths_enforces_limits_folders_and_dedup() {
        let dir = std::env::temp_dir().join(format!("zendia-att-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // Folder rejected with clear notice.
        let (staged, notice) = stage_attachment_paths(&[], std::slice::from_ref(&dir));
        assert!(staged.is_empty());
        assert!(notice.as_deref().unwrap_or("").contains("is a folder"));

        // Valid files staged and deduplicated; > 10 triggers limit warning.
        let mut paths = Vec::new();
        for idx in 0..12 {
            let p = dir.join(format!("f-{idx}.txt"));
            fs::write(&p, format!("hello {idx}")).unwrap();
            paths.push(p);
        }
        let (staged_dup, notice_dup) = stage_attachment_paths(&[], &[paths[0].clone(), paths[0].clone()]);
        assert_eq!(staged_dup.len(), 1);
        assert!(notice_dup.is_none());

        let (staged_cap, notice_cap) = stage_attachment_paths(&[], &paths);
        assert_eq!(staged_cap.len(), MAX_ATTACH_FILES);
        assert_eq!(notice_cap.as_deref(), Some("Only 10 files go with a request."));

        let _ = fs::remove_dir_all(&dir);
    }
}
