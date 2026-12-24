/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The pictures the valley is lit from: which way the mountains face, what the village and the ground are made of, how
//! a glass ball gathers light. They hold no colours; `scene.rs` lights them. `Meta/onboarding-art/bake.mjs` draws them.
//!
//! SkSL can't choose a mip level when it reads a picture, and the levels it would choose itself are wrong next to a bend
//! in the glass. So each picture is laid out as an atlas of its own levels, and the shader reads two and mixes them.

use std::io::Cursor;
use std::sync::{Arc, Mutex};

use skia_safe::{AlphaType, ColorType, Data, ISize, Image, ImageInfo, images};

/// Empty texels round each level, filled with what the edge continues into, so reading at an edge stays right.
pub const GUTTER: usize = 2;

/// What lies past a picture's left and right edges.
#[derive(Clone, Copy, PartialEq)]
pub enum Edge {
    Clamp,
    Repeat,
    Mirror,
}

/// A picture and its smaller levels in one image, premultiplied.
pub struct Atlas {
    pub image: Image,
    pub width: f32,
    pub height: f32,
    pub levels: f32,
}

pub struct Art {
    pub mountains: Atlas,
    pub village: Atlas,
    pub faces: Atlas,
    pub ground: Atlas,
    pub grass: Atlas,
    pub caustic: Atlas,
    /// For each column of the ground: the turf's edge, and how high what stands on it reaches.
    pub outline: Image,
}

pub const OUTLINE_WIDTH: usize = 4096;

static ART: Mutex<Option<Arc<Art>>> = Mutex::new(None);

/// The pictures, read on demand and cached while onboarding is active. Blocks for as long as that takes the first
/// time: ask off the UI thread. Call [`release_art`] once onboarding closes to free ~48 MB of decoded mipmap atlases.
pub fn art() -> Option<Arc<Art>> {
    if let Some(cached) = ART.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return Some(cached);
    }
    let loaded = Arc::new(read()?);
    let mut guard = ART.lock().unwrap_or_else(|e| e.into_inner());
    Some(guard.get_or_insert(loaded).clone())
}

/// Drops the cached onboarding valley mipmap atlases so they do not stay resident after onboarding ends.
pub fn release_art() {
    *ART.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn read() -> Option<Art> {
    std::thread::scope(|scope| {
        let atlas = |bytes: &'static [u8], edge: Edge, levels: usize| scope.spawn(move || atlas(bytes, edge, levels));
        let mountains = atlas(include_bytes!("../assets/mountains.png"), Edge::Mirror, 6);
        let village = atlas(include_bytes!("../assets/village.png"), Edge::Clamp, 7);
        let faces = atlas(include_bytes!("../assets/village_faces.png"), Edge::Clamp, 7);
        let ground = atlas(include_bytes!("../assets/ground.png"), Edge::Repeat, 5);
        let grass = atlas(include_bytes!("../assets/grass.png"), Edge::Clamp, 6);
        let caustic = atlas(include_bytes!("../assets/caustic.png"), Edge::Clamp, 7);
        Some(Art {
            mountains: mountains.join().ok()??,
            village: village.join().ok()??,
            faces: faces.join().ok()??,
            ground: ground.join().ok()??,
            grass: grass.join().ok()??,
            caustic: caustic.join().ok()??,
            outline: outline(include_bytes!("../assets/outline.f32"))?,
        })
    })
}

fn decode(bytes: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().ok()?;
    let mut data = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut data).ok()?;
    if info.color_type != png::ColorType::Rgba {
        return None;
    }
    for texel in data.chunks_exact_mut(4) {
        let alpha = u32::from(texel[3]);
        for value in &mut texel[..3] {
            *value = ((u32::from(*value) * alpha + 127) / 255) as u8;
        }
    }
    Some((info.width as usize, info.height as usize, data))
}

/// Where a level's top left texel goes. The shader works the same place out (`scene.rs`, `reader`).
pub fn level_at(width: usize, height: usize, level: usize) -> (usize, usize) {
    if level == 0 {
        return (GUTTER, GUTTER);
    }
    let above = height as f32 * (1.0 - 0.5f32.powi(level as i32 - 1));
    (
        width + 3 * GUTTER,
        GUTTER + above.ceil() as usize + 2 * GUTTER * (level - 1),
    )
}

fn atlas(bytes: &[u8], edge: Edge, levels: usize) -> Option<Atlas> {
    let (width, height, mut level) = decode(bytes)?;
    let (whole_width, whole_height) = (width + width / 2 + 4 * GUTTER, height + 2 * GUTTER * levels.max(2));
    let mut sheet = vec![0u8; whole_width * whole_height * 4];
    let (mut w, mut h) = (width, height);
    for index in 0..levels {
        if index > 0 {
            let (next_w, next_h) = ((w / 2).max(1), (h / 2).max(1));
            level = halve(&level, w, h, next_w, next_h);
            (w, h) = (next_w, next_h);
        }
        let (left, top) = level_at(width, height, index);
        for row in 0..h + 2 * GUTTER {
            let from_row = row.saturating_sub(GUTTER).min(h - 1);
            let y = top + row - GUTTER;
            let source = &level[from_row * w * 4..(from_row + 1) * w * 4];
            let at = (y * whole_width + left) * 4;
            sheet[at..at + w * 4].copy_from_slice(source);
            for step in 0..GUTTER {
                let (before, after) = match edge {
                    Edge::Clamp => (0, w - 1),
                    Edge::Repeat => (w - 1 - step.min(w - 1), step.min(w - 1)),
                    Edge::Mirror => (step.min(w - 1), w - 1 - step.min(w - 1)),
                };
                let (out_left, out_right) = (at - (step + 1) * 4, at + (w + step) * 4);
                sheet[out_left..out_left + 4].copy_from_slice(&source[before * 4..before * 4 + 4]);
                sheet[out_right..out_right + 4].copy_from_slice(&source[after * 4..after * 4 + 4]);
            }
        }
    }
    let info = ImageInfo::new(
        ISize::new(whole_width as i32, whole_height as i32),
        ColorType::RGBA8888,
        AlphaType::Premul,
        None,
    );
    let image = images::raster_from_data(&info, Data::new_copy(&sheet), whole_width * 4)?;
    Some(Atlas {
        image,
        width: width as f32,
        height: height as f32,
        levels: levels as f32,
    })
}

fn halve(from: &[u8], w: usize, h: usize, to_w: usize, to_h: usize) -> Vec<u8> {
    let mut to = Vec::with_capacity(to_w * to_h * 4);
    for y in 0..to_h {
        let (y0, y1) = ((y * 2).min(h - 1), (y * 2 + 1).min(h - 1));
        let (upper, lower) = (&from[y0 * w * 4..(y0 + 1) * w * 4], &from[y1 * w * 4..(y1 + 1) * w * 4]);
        for x in 0..to_w {
            let (x0, x1) = ((x * 2).min(w - 1) * 4, (x * 2 + 1).min(w - 1) * 4);
            for k in 0..4 {
                let sum = u32::from(upper[x0 + k]) + u32::from(upper[x1 + k]) + u32::from(lower[x0 + k]);
                to.push(((sum + u32::from(lower[x1 + k]) + 2) / 4) as u8);
            }
        }
    }
    to
}

fn outline(bytes: &[u8]) -> Option<Image> {
    let mut data = Vec::with_capacity(OUTLINE_WIDTH * 8);
    for pair in bytes.chunks_exact(8) {
        for value in [&pair[..4], &pair[4..]] {
            let value = f32::from_le_bytes(value.try_into().ok()?);
            data.extend_from_slice(&half(value).to_le_bytes());
        }
        data.extend_from_slice(&half(0.0).to_le_bytes());
        data.extend_from_slice(&half(1.0).to_le_bytes());
    }
    let info = ImageInfo::new(
        ISize::new((data.len() / 8) as i32, 1),
        ColorType::RGBAF16,
        AlphaType::Unpremul,
        None,
    );
    images::raster_from_data(&info, Data::new_copy(&data), data.len())
}

/// A 16-bit float, for values that are small and never infinite.
fn half(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    if exponent <= 0 {
        return sign;
    }
    let rounded = ((exponent as u32) << 10 | (bits >> 13) & 0x3ff) + ((bits >> 12) & 1);
    sign | rounded as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pictures_are_read_and_their_levels_never_overlap() {
        let art = art().expect("the pictures read");
        for atlas in [
            &art.mountains,
            &art.village,
            &art.faces,
            &art.ground,
            &art.grass,
            &art.caustic,
        ] {
            let (width, height) = (atlas.width as usize, atlas.height as usize);
            let mut bottom = 0;
            for level in 1..atlas.levels as usize {
                let (_, top) = level_at(width, height, level);
                assert!(
                    level == 1 || top >= bottom + 2 * GUTTER,
                    "level {level} of {width}x{height}"
                );
                bottom = top + (height >> level);
            }
            assert!(bottom + GUTTER <= atlas.image.height() as usize);
        }
        assert_eq!(art.outline.width(), OUTLINE_WIDTH as i32);
    }

    #[test]
    fn half_floats_hold_the_outline_closely() {
        let back = |bits: u16| {
            let exponent = i32::from((bits >> 10) & 0x1f) - 15;
            let value = (1.0 + f32::from(bits & 0x3ff) / 1024.0) * 2f32.powi(exponent);
            if bits & 0x8000 != 0 { -value } else { value }
        };
        for value in [-0.262, -0.2, 0.0131, 0.08, 1.0] {
            assert!((back(half(value)) - value).abs() < 2e-4, "{value}");
        }
    }
}
