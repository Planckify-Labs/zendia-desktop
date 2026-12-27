/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Small Skia helpers: map images, cached by key, and uniform blocks for runtime effects.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;

use skia_safe::{
    AlphaType, Canvas, ColorType, Data, FilterMode, ISize, Image, ImageInfo, MipmapMode, Paint, Rect, RuntimeEffect,
    SamplingOptions, images,
};

use super::maps::Rgba;

/// A shader of ours. It's compiled once, by whichever thread needs it first, and the others wait for that.
pub struct SharedShader {
    name: &'static str,
    source: fn() -> String,
    effect: OnceLock<Option<SharedEffect>>,
}

struct SharedEffect(RuntimeEffect);

// SAFETY: Skia's runtime effects never change once made, and count their owners atomically. `skia_safe` itself lets
//         other threads have the builders and shaders that own one.
unsafe impl Send for SharedEffect {}
// SAFETY: As above.
unsafe impl Sync for SharedEffect {}

impl SharedShader {
    pub const fn new(name: &'static str, source: fn() -> String) -> Self {
        Self {
            name,
            source,
            effect: OnceLock::new(),
        }
    }

    /// The compiled shader, or nothing if it doesn't compile, which is said once.
    pub fn effect(&self) -> Option<&RuntimeEffect> {
        self.effect
            .get_or_init(|| match RuntimeEffect::make_for_shader((self.source)(), None) {
                Ok(effect) => Some(SharedEffect(effect)),
                Err(error) => {
                    eprintln!("liquid glass: {} shader failed to compile: {error}", self.name);
                    None
                }
            })
            .as_ref()
            .map(|shared| &shared.0)
    }
}

/// An image of unpremultiplied RGBA bytes, as a canvas's `putImageData` holds them.
pub fn image_from_rgba(map: &Rgba) -> Option<Image> {
    let info = ImageInfo::new(
        ISize::new(map.columns as i32, map.rows as i32),
        ColorType::RGBA8888,
        AlphaType::Unpremul,
        None,
    );
    images::raster_from_data(&info, Data::new_copy(&map.data), map.columns * 4)
}

/// An image of premultiplied RGBA bytes.
pub fn image_from_premul(columns: usize, rows: usize, data: &[u8]) -> Option<Image> {
    let info = ImageInfo::new(
        ISize::new(columns as i32, rows as i32),
        ColorType::RGBA8888,
        AlphaType::Premul,
        None,
    );
    images::raster_from_data(&info, Data::new_copy(data), columns * 4)
}

struct MapCache {
    images: HashMap<String, (Image, usize)>,
    order: std::collections::VecDeque<String>,
    total_bytes: usize,
}

impl MapCache {
    fn new() -> Self {
        Self {
            images: HashMap::new(),
            order: std::collections::VecDeque::new(),
            total_bytes: 0,
        }
    }
}

thread_local! {
    static MAPS: RefCell<MapCache> = RefCell::new(MapCache::new());
}

/// Maximum number of cached map images and total pixel byte budget (24 MiB) so resizing windows or
/// panels cannot hoard hundreds of megabytes of stale RGBA displacement/rim bitmaps.
const KEPT: usize = 96;
const MAX_MAP_BYTES: usize = 24 * 1024 * 1024;

fn image_byte_size(image: &Image) -> usize {
    let bpp = match image.color_type() {
        ColorType::Alpha8 | ColorType::Gray8 => 1,
        ColorType::RGB565 | ColorType::ARGB4444 => 2,
        ColorType::RGBAF16 | ColorType::RGBAF16Norm => 8,
        ColorType::RGBAF32 => 16,
        _ => 4,
    };
    (image.width().max(0) as usize)
        .saturating_mul(image.height().max(0) as usize)
        .saturating_mul(bpp)
}

/// The map image for `key`, drawn by `draw` the first time it's asked for.
pub fn cached_image(key: &str, draw: impl FnOnce() -> Option<Image>) -> Option<Image> {
    if let Some(image) = MAPS.with(|maps| {
        let mut cache = maps.borrow_mut();
        let img = cache.images.get(key).map(|(img, _)| img.clone())?;
        if let Some(pos) = cache.order.iter().position(|k| k == key)
            && let Some(moved) = cache.order.remove(pos)
        {
            cache.order.push_back(moved);
        }
        Some(img)
    }) {
        return Some(image);
    }
    let image = draw()?;
    let bytes = image_byte_size(&image);
    // Avoid evicting the entire cache for a single giant transient bitmap.
    if bytes > MAX_MAP_BYTES {
        return Some(image);
    }
    MAPS.with(|maps| {
        let mut cache = maps.borrow_mut();
        if let Some((_, old_bytes)) = cache.images.remove(key) {
            cache.total_bytes = cache.total_bytes.saturating_sub(old_bytes);
            cache.order.retain(|k| k != key);
        }
        cache.images.insert(key.to_string(), (image.clone(), bytes));
        cache.order.push_back(key.to_string());
        cache.total_bytes = cache.total_bytes.saturating_add(bytes);
        while (cache.order.len() > KEPT || cache.total_bytes > MAX_MAP_BYTES) && cache.order.len() > 1 {
            if let Some(oldest) = cache.order.pop_front()
                && let Some((_, removed_bytes)) = cache.images.remove(&oldest)
            {
                cache.total_bytes = cache.total_bytes.saturating_sub(removed_bytes);
            }
        }
    });
    Some(image)
}

/// Drops all cached displacement/rim map images so idle or unfocused windows release their backing buffers.
pub fn purge_caches() {
    MAPS.with(|maps| {
        let mut cache = maps.borrow_mut();
        cache.images.clear();
        cache.images.shrink_to_fit();
        cache.order.clear();
        cache.order.shrink_to_fit();
        cache.total_bytes = 0;
    });
}

/// Draws `image` stretched over `rect`, as CSS draws a `background-size: 100% 100%` picture.
pub fn draw_stretched(canvas: &Canvas, image: &Image, rect: Rect, opacity: f32) {
    if opacity <= 0.0 {
        return;
    }
    let mut paint = Paint::default();
    paint.set_anti_alias(true);
    paint.set_alpha_f(opacity.clamp(0.0, 1.0));
    let sampling = SamplingOptions::new(FilterMode::Linear, MipmapMode::None);
    canvas.draw_image_rect_with_sampling_options(image, None, rect, sampling, &paint);
}

/// A runtime effect's uniform block, filled by name.
pub struct Uniforms<'a> {
    effect: &'a RuntimeEffect,
    data: Vec<u8>,
}

impl<'a> Uniforms<'a> {
    pub fn new(effect: &'a RuntimeEffect) -> Self {
        Self {
            effect,
            data: vec![0; effect.uniform_size()],
        }
    }

    /// Sets a float, vector or float array uniform; extra values are dropped, missing ones stay 0.
    pub fn floats(&mut self, name: &str, values: &[f32]) -> &mut Self {
        if let Some(uniform) = self.effect.find_uniform(name) {
            let offset = uniform.offset();
            let room = uniform.size_in_bytes() / 4;
            for (index, value) in values.iter().take(room).enumerate() {
                let at = offset + index * 4;
                self.data[at..at + 4].copy_from_slice(&value.to_ne_bytes());
            }
        }
        self
    }

    pub fn float(&mut self, name: &str, value: f32) -> &mut Self {
        self.floats(name, &[value])
    }

    pub fn int(&mut self, name: &str, value: i32) -> &mut Self {
        if let Some(uniform) = self.effect.find_uniform(name) {
            let at = uniform.offset();
            self.data[at..at + 4].copy_from_slice(&value.to_ne_bytes());
        }
        self
    }

    pub fn data(&self) -> Data {
        Data::new_copy(&self.data)
    }
}

/// A radial gradient interpolated as CSS interpolates one: in premultiplied sRGB.
pub fn radial(
    center: (f32, f32),
    radius: f32,
    colours: &[skia_safe::Color4f],
    stops: &[f32],
) -> Option<skia_safe::Shader> {
    use skia_safe::gradient::{Colors, Gradient, Interpolation, interpolation};
    let colors = Colors::new(colours, Some(stops), skia_safe::TileMode::Clamp, None);
    let gradient = Gradient::new(
        colors,
        Interpolation {
            in_premul: interpolation::InPremul::Yes,
            ..Interpolation::default()
        },
    );
    skia_safe::shaders::radial_gradient((skia_safe::Point::new(center.0, center.1), radius), &gradient, None)
}

/// A linear gradient interpolated as CSS interpolates one: in premultiplied sRGB.
pub fn linear(
    from: (f32, f32),
    to: (f32, f32),
    colours: &[skia_safe::Color4f],
    stops: &[f32],
) -> Option<skia_safe::Shader> {
    use skia_safe::gradient::{Colors, Gradient, Interpolation, interpolation};
    let colors = Colors::new(colours, Some(stops), skia_safe::TileMode::Clamp, None);
    let gradient = Gradient::new(
        colors,
        Interpolation {
            in_premul: interpolation::InPremul::Yes,
            ..Interpolation::default()
        },
    );
    skia_safe::shaders::linear_gradient(
        (skia_safe::Point::new(from.0, from.1), skia_safe::Point::new(to.0, to.1)),
        &gradient,
        None,
    )
}

/// A CSS `box-shadow`: offset, blur radius, spread, colour, and whether it's inset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoxShadow {
    pub x: f32,
    pub y: f32,
    pub blur: f32,
    pub spread: f32,
    pub colour: skia_safe::Color4f,
    pub inset: bool,
}

impl BoxShadow {
    pub fn new(x: f32, y: f32, blur: f32, spread: f32, colour: super::tokens::Rgba, inset: bool) -> Self {
        let [r, g, b, a] = colour.unit();
        Self {
            x,
            y,
            blur,
            spread,
            colour: skia_safe::Color4f::new(r, g, b, a),
            inset,
        }
    }
}

/// An rrect grown (or shrunk, below 0) by `by` on every side, its corners with it, as CSS spreads a shadow.
pub fn spread_rrect(rrect: &skia_safe::RRect, by: f32) -> skia_safe::RRect {
    let rect = rrect.rect().with_outset((by, by));
    let radius = (rrect.radii(skia_safe::rrect::Corner::UpperLeft).x + by).max(0.0);
    skia_safe::RRect::new_rect_xy(rect, radius, radius)
}

/// Paints a CSS box shadow for a box of `rrect` (uniform corners): outside it, or inside it when inset.
pub fn paint_box_shadow(canvas: &Canvas, rrect: &skia_safe::RRect, shadow: &BoxShadow) {
    if shadow.colour.a <= 0.0 {
        return;
    }
    let mut paint = Paint::default();
    paint.set_anti_alias(true);
    paint.set_color4f(shadow.colour, None);
    if shadow.blur > 0.0 {
        // CSS's blur radius is twice the Gaussian's deviation.
        paint.set_mask_filter(skia_safe::MaskFilter::blur(
            skia_safe::BlurStyle::Normal,
            shadow.blur / 2.0,
            false,
        ));
    }
    let count = canvas.save();
    if shadow.inset {
        canvas.clip_rrect(rrect, skia_safe::ClipOp::Intersect, true);
        let hole = spread_rrect(rrect, -shadow.spread).with_offset((shadow.x, shadow.y));
        let outer = rrect.rect().with_outset((
            shadow.blur * 2.0 + shadow.x.abs() + shadow.y.abs() + 4.0,
            shadow.blur * 2.0 + shadow.x.abs() + shadow.y.abs() + 4.0,
        ));
        canvas.draw_drrect(skia_safe::RRect::new_rect(outer), hole, &paint);
    } else {
        canvas.clip_rrect(rrect, skia_safe::ClipOp::Difference, true);
        let cast = spread_rrect(rrect, shadow.spread).with_offset((shadow.x, shadow.y));
        canvas.draw_rrect(cast, &paint);
    }
    canvas.restore_to_count(count);
}

/// Moves the canvas's origin onto a whole device pixel, as a browser lays boxes on whole pixels.
pub fn snap(canvas: &Canvas) {
    let matrix = canvas.local_to_device_as_3x3();
    let at = matrix.map_point((0.0, 0.0));
    let (sx, sy) = (matrix.scale_x().abs().max(1e-3), matrix.scale_y().abs().max(1e-3));
    canvas.translate(((at.x.round() - at.x) / sx, (at.y.round() - at.y) / sy));
}
