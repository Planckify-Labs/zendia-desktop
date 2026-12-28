/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Cropped CAPTCHA challenge JPEG rendering and native vector jump-label compositing.
//!
//! The engine draws the challenge's CSS viewport rectangle anew, with optional padding, at `max(dpr, 2.0)` clamped to
//! `(max_width, 1600)`, so that small text is as sharp as on a screen of that scale. Where it cannot, the last frame of
//! the page (or a Hub screenshot) is cropped and scaled instead. This composites Zendia's native [`PageHintSession`] or
//! [`PointerPadState`] vector badges and outlines directly onto the high-resolution surface, and encodes the result
//! as a base64 JPEG (quality 80) for the agent panel preview card and vision-capable agents.

use base64::Engine as _;
use skia_safe::canvas::SrcRectConstraint;
use skia_safe::{
    AlphaType, Canvas, Color, ColorType, Data, EncodedImageFormat, FilterMode, Font, FontMgr, FontStyle, Image,
    ImageInfo, MipmapMode, Paint, PaintStyle, PathEffect, RRect, Rect as SkRect, SamplingOptions, Surface, Typeface,
    images, surfaces,
};
use zendia_automation::{JumpKind, ViewportRect};
use zendia_browser_core::captcha::{PadLayoutKind, PointerPadState};
use zendia_browser_core::page_actions::{PageHintItem, PageHintSession};

/// Minimum render scale for cropped challenges so small widget text stays legible (`SHOT_MIN_SCALE`).
pub const SHOT_MIN_SCALE: f32 = 2.0;
/// Maximum output height for cropped challenges in pixels (`SHOT_MAX_HEIGHT`).
pub const SHOT_MAX_HEIGHT: f32 = 1600.0;
/// Padding around the whole challenge box in CSS viewport pixels (`SHOT_PADDING`).
pub const SHOT_PADDING: f32 = 12.0;
/// JPEG quality matching `SHOT_QUALITY = 0.8`.
pub const SHOT_QUALITY: u32 = 80;

// Colors matching `Zendia/UI/Freya/src/ui/vim/page_hints.rs`.
const LABEL_BG: Color = Color::from_rgb(0x3d, 0x7a, 0x1f);
const PARAGRAPH_BG: Color = Color::from_rgb(0x3d, 0x59, 0xa1);
const LABEL_TEXT: Color = Color::from_rgb(0xee, 0xf5, 0xff);
const LABEL_SHADOW: Color = Color::from_argb(102, 0, 0, 0);
const TYPED_BG: Color = Color::from_rgb(0xff, 0xc7, 0x77);
const TYPED_TEXT: Color = Color::from_rgb(0x1b, 0x1d, 0x2b);
const TARGET_OUTLINE: Color = Color::from_argb(140, 0x3d, 0x7a, 0x1f);
const PAD_BG: Color = Color::from_rgb(0x23, 0x21, 0x36);
const PAD_FINE_BG: Color = Color::from_argb(198, 0x23, 0x21, 0x36);
const PAD_FINE_OUTLINE: Color = Color::from_argb(96, 0x3d, 0x7a, 0x1f);
const PAD_TYPED_TEXT: Color = Color::from_rgb(0xff, 0xc7, 0x77);
const PAD_AREA_OUTLINE: Color = Color::from_argb(204, 0xff, 0xc7, 0x77);
const PAD_HELD_FILL: Color = Color::from_argb(115, 0xff, 0xc7, 0x77);
const PAD_PIN_FILL: Color = Color::from_rgb(0xff, 0xc7, 0x77);
const PAD_PIN_INK: Color = Color::from_rgb(0x23, 0x21, 0x36);

/// Specification of one cropped (or full-viewport) JPEG shot to render from a page frame.
#[derive(Clone, Debug)]
pub struct CaptchaCropSpec {
    /// Target rectangle in CSS viewport pixels, or `None` to render the whole viewport.
    pub rect_css: Option<ViewportRect>,
    /// Extra margin around `rect_css` in CSS viewport pixels (clamped to the viewport).
    pub padding_css: f32,
    /// Maximum output width in pixels (`1280` primary, `640` fallback).
    pub max_width: u32,
    /// Whether to composite the active [`PageHintSession`] / [`PointerPadState`] vector overlay onto the shot.
    pub with_labels: bool,
}

/// Computed crop geometry in CSS pixels and output bitmap size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CropPlan {
    pub crop_css: ViewportRect,
    pub out_scale: f32,
    pub dst_width: i32,
    pub dst_height: i32,
}

/// Computes the clamped CSS crop rect and output bitmap scale matching `ZendiaCaptchaAgent.#scaleFor` / `#inDocument`.
pub fn compute_crop_plan(
    view_w_css: f32,
    view_h_css: f32,
    dpr: f32,
    rect_css: Option<ViewportRect>,
    padding_css: f32,
    max_width: u32,
) -> Option<CropPlan> {
    if !view_w_css.is_finite() || !view_h_css.is_finite() || view_w_css <= 0.0 || view_h_css <= 0.0 {
        return None;
    }
    let dpr = if dpr.is_finite() && dpr > 0.0 { dpr } else { 1.0 };
    let max_w = (max_width.max(1) as f32).min(4096.0);

    if let Some(r) = rect_css {
        let pad = padding_css.max(0.0);
        let left = (r.x - pad).clamp(0.0, view_w_css);
        let top = (r.y - pad).clamp(0.0, view_h_css);
        let right = (r.x + r.width + pad).clamp(0.0, view_w_css);
        let bottom = (r.y + r.height + pad).clamp(0.0, view_h_css);
        let cw = right - left;
        let ch = bottom - top;
        if cw <= 0.5 || ch <= 0.5 {
            return None;
        }
        let out_scale = dpr
            .max(SHOT_MIN_SCALE)
            .min(max_w / cw)
            .min(SHOT_MAX_HEIGHT / ch)
            .max(0.1);
        let dst_width = (cw * out_scale).round().clamp(1.0, max_w) as i32;
        let dst_height = (ch * out_scale).round().clamp(1.0, SHOT_MAX_HEIGHT) as i32;
        Some(CropPlan {
            crop_css: ViewportRect {
                x: left,
                y: top,
                width: cw,
                height: ch,
            },
            out_scale,
            dst_width,
            dst_height,
        })
    } else {
        let out_scale = dpr.min(max_w / view_w_css).max(0.1);
        let dst_width = (view_w_css * out_scale).round().clamp(1.0, max_w) as i32;
        let dst_height = (view_h_css * out_scale).round().clamp(1.0, 4096.0) as i32;
        Some(CropPlan {
            crop_css: ViewportRect {
                x: 0.0,
                y: 0.0,
                width: view_w_css,
                height: view_h_css,
            },
            out_scale,
            dst_width,
            dst_height,
        })
    }
}

/// Builds a Skia [`Image`] from raw unpremultiplied RGBA pixel bytes (used for Hub background screenshots).
pub fn image_from_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<Image, String> {
    let sw = i32::try_from(width).map_err(|_| "invalid screenshot width".to_string())?;
    let sh = i32::try_from(height).map_err(|_| "invalid screenshot height".to_string())?;
    if sw <= 0 || sh <= 0 || rgba.len() < (sw as usize) * (sh as usize) * 4 {
        return Err("empty RGBA pixel buffer".to_string());
    }
    let info = ImageInfo::new((sw, sh), ColorType::RGBA8888, AlphaType::Unpremul, None);
    let data = Data::new_copy(rgba);
    images::raster_from_data(&info, data, (sw as usize) * 4)
        .ok_or_else(|| "failed to create Skia image from RGBA buffer".to_string())
}

/// Renders one cropped (or full) JPEG from `src` with optional vector jump-label compositing.
pub fn render_crop_jpeg(
    src: &Image,
    device_pixel_ratio: f64,
    zoom_level: f32,
    spec: &CaptchaCropSpec,
    hints: Option<&PageHintSession>,
) -> Result<(String, u32, u32), String> {
    let sw = src.width();
    let sh = src.height();
    if sw <= 0 || sh <= 0 {
        return Err("page frame has empty dimensions".to_string());
    }
    let dpr = if device_pixel_ratio.is_finite() && device_pixel_ratio > 0.0 {
        device_pixel_ratio as f32
    } else {
        1.0
    };
    let zoom = if zoom_level.is_finite() && zoom_level > 0.05 {
        zoom_level
    } else {
        1.0
    };
    let px_per_css = dpr * zoom;
    let view_w_css = sw as f32 / px_per_css;
    let view_h_css = sh as f32 / px_per_css;

    let plan = compute_crop_plan(
        view_w_css,
        view_h_css,
        dpr,
        spec.rect_css,
        spec.padding_css,
        spec.max_width,
    )
    .ok_or_else(|| "challenge rectangle lies outside the viewport".to_string())?;

    let mut surface = surfaces::raster_n32_premul((plan.dst_width, plan.dst_height))
        .ok_or_else(|| "failed to allocate CAPTCHA shot surface".to_string())?;
    let canvas = surface.canvas();
    canvas.clear(Color::WHITE);

    let sx = (plan.crop_css.x * px_per_css).clamp(0.0, (sw - 1) as f32);
    let sy = (plan.crop_css.y * px_per_css).clamp(0.0, (sh - 1) as f32);
    let sx2 = ((plan.crop_css.x + plan.crop_css.width) * px_per_css).clamp(sx + 1.0, sw as f32);
    let sy2 = ((plan.crop_css.y + plan.crop_css.height) * px_per_css).clamp(sy + 1.0, sh as f32);
    let src_rect = SkRect::from_ltrb(sx, sy, sx2, sy2);
    let dst_rect = SkRect::from_wh(plan.dst_width as f32, plan.dst_height as f32);
    let img_paint = Paint::default();
    canvas.draw_image_rect_with_sampling_options(
        src,
        Some((&src_rect, SrcRectConstraint::Strict)),
        dst_rect,
        SamplingOptions::new(FilterMode::Linear, MipmapMode::Linear),
        &img_paint,
    );

    if spec.with_labels
        && let Some(session) = hints
    {
        canvas.save();
        canvas.scale((plan.out_scale, plan.out_scale));
        canvas.translate((-plan.crop_css.x, -plan.crop_css.y));
        draw_hints_overlay(canvas, session, (view_w_css, view_h_css));
        canvas.restore();
    }

    encode_shot(&mut surface)
}

/// The page that shots are taken of, as its script measures it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShotView {
    pub width_css: f32,
    pub height_css: f32,
    /// How many device pixels are one CSS pixel, at the page's zoom.
    pub px_per_css: f32,
    /// The same without the zoom.
    pub dpr: f32,
}

/// What to ask the engine for to have a shot drawn anew at its own scale, as `drawSnapshot(rect, scale)` does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EngineShot {
    /// `x, y, width, height` in device pixels of the viewport.
    pub area: (u32, u32, u32, u32),
    pub device_pixels_per_pixel: f32,
    crop_css: ViewportRect,
    view_css: (f32, f32),
}

/// Plans the shot in whole device pixels, so that what is laid over it falls exactly on the page.
pub fn plan_engine_shot(view: &ShotView, spec: &CaptchaCropSpec) -> Option<EngineShot> {
    if !view.px_per_css.is_finite() || view.px_per_css <= 0.0 {
        return None;
    }
    let plan = compute_crop_plan(
        view.width_css,
        view.height_css,
        view.dpr,
        spec.rect_css,
        spec.padding_css,
        spec.max_width,
    )?;
    let view_width = (view.width_css * view.px_per_css).round();
    let view_height = (view.height_css * view.px_per_css).round();
    // A hair over or under a whole pixel is the rounding of the CSS pixels, not a part of another one.
    let start = |edge: f32| (edge * view.px_per_css + 0.01).floor().max(0.0);
    let end = |edge: f32, last: f32| (edge * view.px_per_css - 0.01).ceil().min(last);
    let left = start(plan.crop_css.x);
    let top = start(plan.crop_css.y);
    let width = end(plan.crop_css.x + plan.crop_css.width, view_width) - left;
    let height = end(plan.crop_css.y + plan.crop_css.height, view_height) - top;
    if width < 1.0 || height < 1.0 {
        return None;
    }
    let device_pixels_per_pixel = (view.px_per_css / plan.out_scale)
        .max(width / spec.max_width.max(1) as f32)
        .max(if spec.rect_css.is_some() {
            height / SHOT_MAX_HEIGHT
        } else {
            0.0
        });
    Some(EngineShot {
        area: (left as u32, top as u32, width as u32, height as u32),
        device_pixels_per_pixel,
        crop_css: ViewportRect {
            x: left / view.px_per_css,
            y: top / view.px_per_css,
            width: width / view.px_per_css,
            height: height / view.px_per_css,
        },
        view_css: (view.width_css, view.height_css),
    })
}

/// Encodes what the engine drew for `shot`, with the jump labels laid over it at its scale.
pub fn encode_engine_shot(
    drawn: &Image,
    shot: &EngineShot,
    hints: Option<&PageHintSession>,
) -> Result<(String, u32, u32), String> {
    let mut surface = surfaces::raster_n32_premul((drawn.width(), drawn.height()))
        .ok_or_else(|| "failed to allocate CAPTCHA shot surface".to_string())?;
    let canvas = surface.canvas();
    canvas.clear(Color::WHITE);
    canvas.draw_image(drawn, (0, 0), None);
    if let Some(session) = hints {
        canvas.save();
        canvas.scale((
            drawn.width() as f32 / shot.crop_css.width,
            drawn.height() as f32 / shot.crop_css.height,
        ));
        canvas.translate((-shot.crop_css.x, -shot.crop_css.y));
        draw_hints_overlay(canvas, session, shot.view_css);
        canvas.restore();
    }
    encode_shot(&mut surface)
}

fn encode_shot(surface: &mut Surface) -> Result<(String, u32, u32), String> {
    let snapshot = surface.image_snapshot();
    let encoded = snapshot
        .encode(None, EncodedImageFormat::JPEG, Some(SHOT_QUALITY))
        .ok_or_else(|| "failed to encode CAPTCHA screenshot as JPEG".to_string())?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(encoded.as_bytes());
    Ok((b64, snapshot.width() as u32, snapshot.height() as u32))
}

fn load_label_typeface() -> Option<Typeface> {
    let mgr = FontMgr::new();
    mgr.match_family_style("monospace", FontStyle::bold())
        .or_else(|| mgr.new_from_data(Data::new_copy(crate::ui::liquid_glass::GEIST), None))
}

fn draw_hints_overlay(canvas: &Canvas, session: &PageHintSession, viewport: (f32, f32)) {
    let typeface = load_label_typeface();
    if let Some(ref pad) = session.cursor_pad {
        draw_cursor_pad(canvas, pad, typeface.as_ref());
        return;
    }

    let typed = if session.kind.labels_at_once() {
        session.typed.chars().count()
    } else {
        0
    };
    let mut placed_controls: Vec<(f32, f32)> = Vec::new();
    for item in session.visible_items() {
        draw_item_mark(canvas, item, session.kind == JumpKind::Text);
        if let Some(label) = item.label.as_deref() {
            draw_item_tag(
                canvas,
                item,
                label,
                typed,
                session.kind == JumpKind::Text,
                viewport,
                &mut placed_controls,
                typeface.as_ref(),
            );
        }
    }
}

fn draw_item_mark(canvas: &Canvas, item: &PageHintItem, is_text_jump: bool) {
    if item.kind == "word" {
        return;
    }
    let r = item.rect;
    if r.width <= 0.0 || r.height <= 0.0 {
        return;
    }
    let mut paint = Paint::default();
    paint.set_anti_alias(true);
    if item.kind == "paragraph" {
        paint.set_color(PARAGRAPH_BG);
        canvas.draw_rrect(
            RRect::new_rect_xy(SkRect::from_xywh(r.x - 6.0, r.y, 3.0, r.height), 2.0, 2.0),
            &paint,
        );
    } else if item.kind == "match" || is_text_jump {
        paint.set_color(Color::from_argb(102, 0xff, 0xc7, 0x77));
        canvas.draw_rrect(
            RRect::new_rect_xy(SkRect::from_xywh(r.x, r.y, r.width, r.height), 3.0, 3.0),
            &paint,
        );
    } else {
        paint.set_style(PaintStyle::Stroke);
        paint.set_stroke_width(1.0);
        paint.set_color(TARGET_OUTLINE);
        canvas.draw_rrect(
            RRect::new_rect_xy(SkRect::from_xywh(r.x, r.y, r.width, r.height), 3.0, 3.0),
            &paint,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_item_tag(
    canvas: &Canvas,
    item: &PageHintItem,
    label: &str,
    typed_chars: usize,
    is_text_jump: bool,
    viewport: (f32, f32),
    placed_controls: &mut Vec<(f32, f32)>,
    typeface: Option<&Typeface>,
) {
    let small = matches!(item.kind.as_str(), "word" | "paragraph");
    let font_size = if small { 10.0 } else { 11.0 };
    let height = if small { 14.0 } else { 16.0 };
    let pad_x = if small { 3.0 } else { 4.0 };
    let est_width = label.chars().count() as f32 * (if small { 6.5 } else { 7.0 }) + 8.0;

    let area = item.rect;
    let mut left = area.x + 2.0;
    let mut top = area.y + 2.0;
    if item.kind == "paragraph" {
        left = area.x - est_width - 8.0;
        top = area.y;
    } else if item.kind == "word" {
        left = area.x;
        top = area.y + ((area.height - 14.0) / 2.0).max(0.0);
    } else if item.kind == "match" || is_text_jump {
        left = area.x + area.width;
        top = area.y;
    } else {
        for _ in 0..4 {
            let collides = placed_controls
                .iter()
                .any(|&(ox, oy)| (ox - left).abs() < est_width && (oy - top).abs() < 16.0);
            if !collides {
                break;
            }
            left += est_width + 2.0;
        }
        placed_controls.push((left, top));
    }

    let clamped_left = if viewport.0 > 0.0 {
        left.min((viewport.0 - est_width).max(0.0)).max(0.0)
    } else {
        left.max(0.0)
    };
    let clamped_top = if viewport.1 > 0.0 {
        top.min((viewport.1 - 18.0).max(0.0)).max(0.0)
    } else {
        top.max(0.0)
    };

    let bg = if item.kind == "paragraph" {
        PARAGRAPH_BG
    } else {
        LABEL_BG
    };
    draw_pill_label(
        canvas,
        clamped_left,
        clamped_top,
        height,
        pad_x,
        font_size,
        label,
        typed_chars,
        bg,
        LABEL_TEXT,
        Some((TYPED_BG, TYPED_TEXT)),
        typeface,
    );
}

fn draw_cursor_pad(canvas: &Canvas, pad: &PointerPadState, typeface: Option<&Typeface>) {
    // Dashed 2 px amber boxes around CAPTCHA areas.
    let mut dash_paint = Paint::default();
    dash_paint.set_anti_alias(true);
    dash_paint.set_style(PaintStyle::Stroke);
    dash_paint.set_stroke_width(2.0);
    dash_paint.set_color(PAD_AREA_OUTLINE);
    dash_paint.set_path_effect(PathEffect::dash(&[6.0, 4.0], 0.0));
    for area in &pad.areas {
        if area.width > 0.0 && area.height > 0.0 {
            canvas.draw_rect(SkRect::from_xywh(area.x, area.y, area.width, area.height), &dash_paint);
        }
    }

    let typed_chars = pad.typed.chars().count();
    if let Some(layout) = pad.shown_layout() {
        for (i, (r, lbl)) in layout.rects.iter().zip(&layout.labels).enumerate() {
            if !lbl.starts_with(&pad.typed) {
                continue;
            }
            if layout.kind == PadLayoutKind::Ruler {
                let mut line_paint = Paint::default();
                line_paint.set_anti_alias(true);
                line_paint.set_stroke_width(1.0);
                line_paint.set_color(PAD_AREA_OUTLINE);
                canvas.draw_line((r.x, r.y), (r.x, r.y + r.height.max(1.0)), &line_paint);
                let dy = if i % 2 == 1 { 14.0 } else { 0.0 };
                draw_pill_label(
                    canvas,
                    r.x - 3.0,
                    r.y + 1.0 + dy,
                    13.0,
                    2.0,
                    10.0,
                    lbl,
                    typed_chars,
                    PAD_BG,
                    LABEL_TEXT,
                    None,
                    typeface,
                );
            } else {
                let fine = layout.kind == PadLayoutKind::FineGrid;
                let mut cell_paint = Paint::default();
                cell_paint.set_anti_alias(true);
                cell_paint.set_style(PaintStyle::Stroke);
                cell_paint.set_stroke_width(1.0);
                cell_paint.set_color(if fine { PAD_FINE_OUTLINE } else { TARGET_OUTLINE });
                canvas.draw_rect(SkRect::from_xywh(r.x, r.y, r.width, r.height), &cell_paint);

                let (h, px, fs, bg) = if fine {
                    (11.5, 1.5, 9.0, PAD_FINE_BG)
                } else {
                    (13.0, 2.0, 10.0, PAD_BG)
                };
                draw_pill_label(
                    canvas,
                    r.x + 1.0,
                    r.y + 1.0,
                    h,
                    px,
                    fs,
                    lbl,
                    typed_chars,
                    bg,
                    LABEL_TEXT,
                    None,
                    typeface,
                );
            }
        }
    }

    // Numbered click-order pins.
    if !pad.clicks.is_empty() {
        let font = typeface.map(|tf| Font::from_typeface(tf, 10.0));
        for (idx, &(px, py)) in pad.clicks.iter().enumerate() {
            let mut fill = Paint::default();
            fill.set_anti_alias(true);
            fill.set_color(PAD_PIN_FILL);
            canvas.draw_circle((px, py), 9.0, &fill);

            let mut stroke = Paint::default();
            stroke.set_anti_alias(true);
            stroke.set_style(PaintStyle::Stroke);
            stroke.set_stroke_width(1.5);
            stroke.set_color(PAD_PIN_INK);
            canvas.draw_circle((px, py), 9.0, &stroke);

            if let Some(ref f) = font {
                let text = (idx + 1).to_string();
                let (tw, _) = f.measure_str(&text, None);
                let (_, metrics) = f.metrics();
                let baseline = py - (metrics.ascent + metrics.descent) * 0.5;
                let mut ink = Paint::default();
                ink.set_anti_alias(true);
                ink.set_color(PAD_PIN_INK);
                canvas.draw_str(&text, (px - tw * 0.5, baseline), f, &ink);
            }
        }
    }

    // Cursor ring at current pointer position.
    let (cx, cy) = pad.cursor;
    let radius = if pad.holding.is_some() { 11.0 } else { 8.0 };
    if pad.holding.is_some() {
        let mut hold_paint = Paint::default();
        hold_paint.set_anti_alias(true);
        hold_paint.set_color(PAD_HELD_FILL);
        canvas.draw_circle((cx, cy), radius, &hold_paint);
    }
    let mut ring = Paint::default();
    ring.set_anti_alias(true);
    ring.set_style(PaintStyle::Stroke);
    ring.set_stroke_width(2.0);
    ring.set_color(PAD_AREA_OUTLINE);
    canvas.draw_circle((cx, cy), radius, &ring);
}

#[allow(clippy::too_many_arguments)]
fn draw_pill_label(
    canvas: &Canvas,
    x: f32,
    y: f32,
    height: f32,
    pad_x: f32,
    font_size: f32,
    label: &str,
    typed_chars: usize,
    bg: Color,
    fg: Color,
    typed_chip: Option<(Color, Color)>,
    typeface: Option<&Typeface>,
) {
    let font = typeface.map(|tf| Font::from_typeface(tf, font_size));
    let split = label
        .char_indices()
        .nth(typed_chars)
        .map_or(label.len(), |(idx, _)| idx);
    let (pressed, rest) = label.split_at(split);

    let (pressed_w, rest_w) = if let Some(ref f) = font {
        (
            if pressed.is_empty() {
                0.0
            } else {
                f.measure_str(pressed, None).0
            },
            if rest.is_empty() {
                0.0
            } else {
                f.measure_str(rest, None).0
            },
        )
    } else {
        (
            pressed.chars().count() as f32 * font_size * 0.62,
            rest.chars().count() as f32 * font_size * 0.62,
        )
    };
    let pill_w = (pressed_w + rest_w + pad_x * 2.0).max(height);

    // Subtle drop shadow.
    let mut shadow = Paint::default();
    shadow.set_anti_alias(true);
    shadow.set_color(LABEL_SHADOW);
    canvas.draw_rrect(
        RRect::new_rect_xy(SkRect::from_xywh(x, y + 1.0, pill_w, height), 3.0, 3.0),
        &shadow,
    );

    // Pill background.
    let mut bg_paint = Paint::default();
    bg_paint.set_anti_alias(true);
    bg_paint.set_color(bg);
    canvas.draw_rrect(
        RRect::new_rect_xy(SkRect::from_xywh(x, y, pill_w, height), 3.0, 3.0),
        &bg_paint,
    );

    if let Some(ref f) = font {
        let (_, metrics) = f.metrics();
        let baseline = y + height * 0.5 - (metrics.ascent + metrics.descent) * 0.5;
        let mut cursor_x = x + pad_x;
        if !pressed.is_empty() {
            let text_color = if let Some((chip_bg, chip_fg)) = typed_chip {
                let mut chip_paint = Paint::default();
                chip_paint.set_anti_alias(true);
                chip_paint.set_color(chip_bg);
                canvas.draw_rrect(
                    RRect::new_rect_xy(SkRect::from_xywh(x, y, pressed_w + pad_x, height), 3.0, 3.0),
                    &chip_paint,
                );
                chip_fg
            } else {
                PAD_TYPED_TEXT
            };
            let mut ink = Paint::default();
            ink.set_anti_alias(true);
            ink.set_color(text_color);
            canvas.draw_str(pressed, (cursor_x, baseline), f, &ink);
            cursor_x += pressed_w;
        }
        if !rest.is_empty() {
            let mut ink = Paint::default();
            ink.set_anti_alias(true);
            ink.set_color(fg);
            canvas.draw_str(rest, (cursor_x, baseline), f, &ink);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zendia_automation::PageTarget;
    use zendia_browser_core::captcha::PointerPadOptions;
    use zendia_browser_core::model::TabId;

    fn solid_white_image(w: i32, h: i32) -> Image {
        let mut surface = surfaces::raster_n32_premul((w, h)).expect("surface");
        surface.canvas().clear(Color::WHITE);
        surface.image_snapshot()
    }

    #[test]
    fn crop_plan_scales_small_challenges_up_to_2x_and_clamps_bounds() {
        let plan = compute_crop_plan(
            1200.0,
            800.0,
            1.0,
            Some(ViewportRect {
                x: 4.0,
                y: 6.0,
                width: 300.0,
                height: 200.0,
            }),
            SHOT_PADDING,
            1280,
        )
        .expect("crop plan");
        assert_eq!(plan.crop_css.x, 0.0);
        assert_eq!(plan.crop_css.y, 0.0);
        assert_eq!(plan.crop_css.width, 316.0);
        assert_eq!(plan.crop_css.height, 218.0);
        assert_eq!(plan.out_scale, 2.0);
        assert_eq!(plan.dst_width, 632);
        assert_eq!(plan.dst_height, 436);

        // Tall challenge clamps to SHOT_MAX_HEIGHT.
        let tall = compute_crop_plan(
            1000.0,
            1200.0,
            2.0,
            Some(ViewportRect {
                x: 100.0,
                y: 0.0,
                width: 400.0,
                height: 1000.0,
            }),
            0.0,
            1280,
        )
        .expect("tall plan");
        assert!(tall.dst_height <= SHOT_MAX_HEIGHT as i32);
    }

    #[test]
    fn engine_shots_are_whole_device_pixels_at_the_scale_of_the_crop() {
        let spec = |rect_css, padding_css, max_width| CaptchaCropSpec {
            rect_css,
            padding_css,
            max_width,
            with_labels: false,
        };
        let rect = |x, y, width, height| Some(ViewportRect { x, y, width, height });
        let screen = |px_per_css: f32, dpr: f32| ShotView {
            width_css: 1000.0,
            height_css: 700.0,
            px_per_css,
            dpr,
        };

        let shot = plan_engine_shot(&screen(1.0, 1.0), &spec(rect(100.0, 80.0, 400.0, 580.0), 12.0, 1280)).unwrap();
        assert_eq!(shot.area, (88, 68, 424, 604));
        assert_eq!(shot.device_pixels_per_pixel, 0.5);

        // The edges of a part go to the pixels around it, and the crop says where those are on the page.
        let shot = plan_engine_shot(&screen(1.25, 1.25), &spec(rect(10.5, 20.3, 99.9, 50.0), 0.0, 1280)).unwrap();
        assert_eq!(shot.area, (13, 25, 125, 63));
        assert_eq!(shot.crop_css.x, 13.0 / 1.25);
        assert_eq!(shot.device_pixels_per_pixel, 1.25 / 2.0);

        // Neither wider nor taller than asked for, whatever the rounding.
        let shot = plan_engine_shot(&screen(1.0, 1.0), &spec(rect(0.4, 0.0, 700.2, 690.0), 0.0, 640)).unwrap();
        assert!(shot.area.2 as f32 / shot.device_pixels_per_pixel <= 640.0);

        // Zoomed in, a CSS pixel has more device pixels, but the shot is as large as it was.
        let shot = plan_engine_shot(&screen(2.0, 1.0), &spec(rect(100.0, 100.0, 300.0, 300.0), 0.0, 1280)).unwrap();
        assert_eq!((shot.area, shot.device_pixels_per_pixel), ((200, 200, 600, 600), 1.0));

        // The whole page is not enlarged.
        let shot = plan_engine_shot(&screen(1.0, 1.0), &spec(None, 0.0, 1280)).unwrap();
        assert_eq!((shot.area, shot.device_pixels_per_pixel), ((0, 0, 1000, 700), 1.0));

        assert_eq!(
            plan_engine_shot(&screen(1.0, 1.0), &spec(rect(2000.0, 0.0, 10.0, 10.0), 0.0, 1280)),
            None
        );
        assert_eq!(plan_engine_shot(&screen(0.0, 0.0), &spec(None, 0.0, 1280)), None);
    }

    #[test]
    fn render_crop_jpeg_composites_control_hints_and_cursor_pad_cleanly() {
        let img = solid_white_image(800, 600);
        let mut session = PageHintSession::new(TabId(1), JumpKind::Captcha, false);
        session.set_targets(vec![PageTarget {
            id: "tile-1".to_string(),
            x: 120.0,
            y: 120.0,
            width: 80.0,
            height: 80.0,
            kind: "control".to_string(),
            nexts: Vec::new(),
            distance: 0.0,
            href: None,
            challenge: true,
            purpose: None,
            drag: false,
            slider: false,
            track: None,
            picture: false,
            axis: None,
            active: false,
        }]);

        let spec = CaptchaCropSpec {
            rect_css: Some(ViewportRect {
                x: 100.0,
                y: 100.0,
                width: 300.0,
                height: 250.0,
            }),
            padding_css: SHOT_PADDING,
            max_width: 1280,
            with_labels: true,
        };
        let (labeled_b64, w, h) = render_crop_jpeg(&img, 1.0, 1.0, &spec, Some(&session)).expect("labeled crop");
        let (plain_b64, pw, ph) = render_crop_jpeg(
            &img,
            1.0,
            1.0,
            &CaptchaCropSpec {
                with_labels: false,
                ..spec.clone()
            },
            Some(&session),
        )
        .expect("plain crop");
        assert_eq!((w, h), (pw, ph));
        assert_eq!((w, h), (648, 548));
        // Composited vector labels visibly alter the encoded JPEG bytes compared to plain white.
        assert_ne!(labeled_b64, plain_b64);

        // Also test PointerPad grid compositing.
        let mut pad_session = PageHintSession::new(TabId(1), JumpKind::Captcha, false);
        let _ = pad_session.open_cursor_pad(PointerPadOptions {
            areas: vec![ViewportRect {
                x: 110.0,
                y: 110.0,
                width: 200.0,
                height: 200.0,
            }],
            viewport: (800.0, 600.0),
            drag: false,
            grab: None,
            grab_rect: None,
            slider: false,
            track: None,
            piece: None,
            lattice: None,
            banner: String::new(),
            can_verify: true,
            watches_captcha: true,
            standalone: true,
            click_order: false,
        });
        let (pad_b64, pad_w, pad_h) = render_crop_jpeg(&img, 1.0, 1.0, &spec, Some(&pad_session)).expect("pad crop");
        assert_eq!((pad_w, pad_h), (648, 548));
        assert_ne!(pad_b64, plain_b64);
    }
}
