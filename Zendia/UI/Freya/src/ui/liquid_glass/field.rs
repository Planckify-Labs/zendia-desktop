/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Glass in any shape: how far each pixel is from the shape's edge, so the optics can bend through a bevel that follows
//! a glyph's outline as it follows a rounded box's.
//!
//! The shape is drawn four times finer than the face, its exact distance transform taken (Felzenszwalb and
//! Huttenlocher's, inside and out), and read back at each of the face's pixel centres. Distances go to the shader in
//! 16 bits, in the red and green channels.

use std::cell::RefCell;
use std::rc::Rc;

use skia_safe::{AlphaType, Canvas, ColorType, IPoint, ISize, Image, ImageInfo, image::CachingHint};

use super::skia::image_from_premul;

/// How much finer than the face the shape is drawn.
const FINER: usize = 4;

/// Signed distances from a shape's edge at a face's pixel centres: negative inside.
pub struct ShapeField {
    /// The distances, encoded: `(r * 256 + g) / 65535` is `0.5 + distance / (2 * range)`.
    pub image: Image,
    pub width: u32,
    pub height: u32,
    /// The farthest distance encoded, face px.
    pub range: f32,
    /// How far in the shape's deepest point lies (half its thickest stroke), face px.
    pub deepest: f32,
}

thread_local! {
    static FIELDS: RefCell<Vec<(String, Rc<ShapeField>)>> = const { RefCell::new(Vec::new()) };
}

impl std::fmt::Debug for ShapeField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShapeField")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("range", &self.range)
            .field("deepest", &self.deepest)
            .finish()
    }
}

const FIELDS_KEPT: usize = 32;
const MAX_FIELD_BYTES: usize = 8 * 1024 * 1024;

/// Drops cached signed-distance shape fields when the window goes idle or loses focus.
pub fn purge_caches() {
    FIELDS.with(|fields| {
        let mut list = fields.borrow_mut();
        list.clear();
        list.shrink_to_fit();
    });
}

/// The field of what `draw` paints (any colour, on a canvas set to the shape's own `size` in logical px), at a face
/// of `face` pixels; kept under `key`, which must name the shape and its size.
pub fn shape_field(
    key: &str,
    size: (f32, f32),
    face: (u32, u32),
    draw: impl FnOnce(&Canvas),
) -> Option<Rc<ShapeField>> {
    let full = format!("{key}@{}x{}", face.0, face.1);
    if let Some(found) = FIELDS.with(|fields| {
        let mut fields = fields.borrow_mut();
        let at = fields.iter().position(|(each, _)| *each == full)?;
        let found = fields.remove(at);
        let field = found.1.clone();
        fields.push(found);
        Some(field)
    }) {
        return Some(found);
    }
    let made = Rc::new(make(size, face, draw)?);
    let field_bytes = |f: &ShapeField| (f.width as usize).saturating_mul(f.height as usize).saturating_mul(4);
    FIELDS.with(|fields| {
        let mut fields = fields.borrow_mut();
        fields.push((full, made.clone()));
        let mut total: usize = fields.iter().map(|(_, f)| field_bytes(f)).sum();
        while (fields.len() > FIELDS_KEPT || total > MAX_FIELD_BYTES) && fields.len() > 1 {
            let removed = fields.remove(0);
            total = total.saturating_sub(field_bytes(&removed.1));
        }
    });
    Some(made)
}

fn make(size: (f32, f32), face: (u32, u32), draw: impl FnOnce(&Canvas)) -> Option<ShapeField> {
    let (width, height) = (face.0.max(1) as usize, face.1.max(1) as usize);
    let (fine_width, fine_height) = (width * FINER, height * FINER);
    let info = ImageInfo::new(
        ISize::new(fine_width as i32, fine_height as i32),
        ColorType::RGBA8888,
        AlphaType::Premul,
        None,
    );
    let mut surface = skia_safe::surfaces::raster(&info, None, None)?;
    {
        let canvas = surface.canvas();
        canvas.clear(skia_safe::Color::TRANSPARENT);
        canvas.scale((
            fine_width as f32 / size.0.max(1e-3),
            fine_height as f32 / size.1.max(1e-3),
        ));
        draw(canvas);
    }
    let mut pixels = vec![0u8; fine_width * fine_height * 4];
    let image = surface.image_snapshot();
    if !image.read_pixels(
        &info,
        &mut pixels,
        fine_width * 4,
        IPoint::new(0, 0),
        CachingHint::Disallow,
    ) {
        return None;
    }
    let inside: Vec<bool> = pixels.as_chunks::<4>().0.iter().map(|pixel| pixel[3] >= 128).collect();

    // Squared distances to the nearest pixel inside, and to the nearest outside.
    let to_inside = transform(&inside, fine_width, fine_height, true);
    let to_outside = transform(&inside, fine_width, fine_height, false);
    // The edge lies halfway between a pixel inside and its neighbour outside.
    let signed: Vec<f32> = (0..inside.len())
        .map(|index| {
            if inside[index] {
                -(to_outside[index].sqrt() - 0.5).max(0.0) / FINER as f32
            } else {
                (to_inside[index].sqrt() - 0.5).max(0.0) / FINER as f32
            }
        })
        .collect();

    let at = |x: f32, y: f32| -> f32 {
        let x = x.clamp(0.0, (fine_width - 1) as f32);
        let y = y.clamp(0.0, (fine_height - 1) as f32);
        let (x0, y0) = (x.floor() as usize, y.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(fine_width - 1), (y0 + 1).min(fine_height - 1));
        let (tx, ty) = (x - x0 as f32, y - y0 as f32);
        let row = |y: usize| signed[y * fine_width + x0] * (1.0 - tx) + signed[y * fine_width + x1] * tx;
        row(y0) * (1.0 - ty) + row(y1) * ty
    };
    let mut distances = vec![0f32; width * height];
    for y in 0..height {
        for x in 0..width {
            // The face pixel's centre, in the finer grid's pixel coordinates.
            let fine_x = (x as f32 + 0.5) * FINER as f32 - 0.5;
            let fine_y = (y as f32 + 0.5) * FINER as f32 - 0.5;
            distances[y * width + x] = at(fine_x, fine_y);
        }
    }
    let deepest = distances.iter().fold(0f32, |most, distance| most.max(-distance));
    let range = (deepest * 2.0).max(8.0);
    let mut encoded = vec![0u8; width * height * 4];
    for (index, distance) in distances.iter().enumerate() {
        let unit = (0.5 + distance / (2.0 * range)).clamp(0.0, 1.0);
        let value = (unit * 65535.0).round() as u32;
        encoded[index * 4] = (value >> 8) as u8;
        encoded[index * 4 + 1] = (value & 0xff) as u8;
        encoded[index * 4 + 3] = 255;
    }
    Some(ShapeField {
        image: image_from_premul(width, height, &encoded)?,
        width: width as u32,
        height: height as u32,
        range,
        deepest,
    })
}

/// The squared distance from each pixel to the nearest pixel whose `inside` is `toward`, in pixels.
fn transform(inside: &[bool], width: usize, height: usize, toward: bool) -> Vec<f32> {
    // Far enough that no real distance comes near it, near enough that doubles keep the squares exact.
    const FAR: f64 = 1.0e10;
    let mut grid: Vec<f64> = inside.iter().map(|&is| if is == toward { 0.0 } else { FAR }).collect();
    let mut column = vec![0f64; height];
    let mut out = vec![0f64; width.max(height)];
    for x in 0..width {
        for y in 0..height {
            column[y] = grid[y * width + x];
        }
        line(&column, &mut out[..height]);
        for y in 0..height {
            grid[y * width + x] = out[y];
        }
    }
    let mut row = vec![0f64; width];
    for y in 0..height {
        row.copy_from_slice(&grid[y * width..(y + 1) * width]);
        line(&row, &mut out[..width]);
        grid[y * width..(y + 1) * width].copy_from_slice(&out[..width]);
    }
    grid.into_iter().map(|distance| distance as f32).collect()
}

/// One dimension of the exact squared distance transform: the lower envelope of parabolas.
fn line(f: &[f64], d: &mut [f64]) {
    let n = f.len();
    let mut v = vec![0usize; n];
    let mut z = vec![0f64; n + 1];
    let mut k = 0usize;
    z[0] = f64::NEG_INFINITY;
    z[1] = f64::INFINITY;
    let at = |q: usize| f[q] + (q * q) as f64;
    for q in 1..n {
        let mut s = (at(q) - at(v[k])) / (2.0 * (q as f64 - v[k] as f64));
        // z[0] is minus infinity, so this stops at the first parabola.
        while s <= z[k] {
            k -= 1;
            s = (at(q) - at(v[k])) / (2.0 * (q as f64 - v[k] as f64));
        }
        k += 1;
        v[k] = q;
        z[k] = s;
        z[k + 1] = f64::INFINITY;
    }
    let mut k = 0usize;
    for (q, out) in d.iter_mut().enumerate() {
        while z[k + 1] < q as f64 {
            k += 1;
        }
        let p = v[k];
        let dq = q as f64 - p as f64;
        *out = dq * dq + f[p];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distances_along_a_line() {
        let f = [1.0e10, 0.0, 1.0e10, 1.0e10, 0.0];
        let mut d = [0f64; 5];
        line(&f, &mut d);
        assert_eq!(d, [1.0, 0.0, 1.0, 1.0, 0.0]);
    }

    #[test]
    fn square_field_is_signed() {
        let field = make((16.0, 16.0), (16, 16), |canvas| {
            let mut paint = skia_safe::Paint::default();
            paint.set_color(skia_safe::Color::WHITE);
            canvas.draw_rect(skia_safe::Rect::from_xywh(4.0, 4.0, 8.0, 8.0), &paint);
        })
        .unwrap();
        // The middle is 4px from every edge.
        assert!((field.deepest - 3.5).abs() < 0.6, "deepest {}", field.deepest);
    }
}
