/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Glass that draws its whole face: glisse's `optics.ts`, its WebGL shader ported to SkSL.
//!
//! What's behind the glass is a picture's pixels, so one shader draws the face from them: bent through the bevel as
//! Apple's shader bends it (a point `x` of the way in from the rim shows what's `bend * (1 - sqrt((2 - x) x))` further
//! in), each colour a little further than the last, softened as far as the glass frosts (read from the picture's mip
//! levels), then saturated and tinted. Up to four rounded boxes of one colour can lie over the picture, as a slider's
//! track under its thumb. The glass is a rounded box, or any shape given as a field of distances from its edge
//! ([`super::field`]), so a glyph can be made of glass.

use std::cell::OnceCell;

use skia_safe::{
    Canvas, FilterMode, Image, MipmapMode, Paint, Rect, RuntimeEffect, SamplingOptions, TileMode,
    runtime_effect::ChildPtr,
};

use std::rc::Rc;

use super::field::ShapeField;
use super::geometry::Shape;
use super::picture::{GlassPicture, MAX_LEVELS};
use super::skia::Uniforms;

// Lengths are in the drawing's pixels. `atlas` holds the picture's mip levels; `under` reads one level, clamped to its
// edge, and `lod` blends two as a trilinear `textureLod` does.
const SKSL: &str = r#"
uniform shader atlas;
uniform shader field;
uniform float fielded;
uniform float range;
uniform float2 pixel;
uniform float2 size;
uniform float4 radii;
uniform float curve;
uniform float4 turns;
uniform float depth;
uniform float bend;
uniform float split;
uniform float zoom;
uniform float soft;
uniform float finest;
uniform float2 origin;
uniform float2 span;
uniform float saturation;
uniform float gain;
uniform float3 light;
uniform float4 tint;
uniform float backed;
uniform float2 base;
uniform float top;
uniform float4 levels[16];
uniform int count;
uniform float4 boxes[4];
uniform float rounds[4];
uniform float curves[4];
uniform float4 paints[4];

float4 levelAt(float k) {
  float4 found = levels[0];
  for (int i = 1; i < 16; i++) {
    if (float(i) == k) { found = levels[i]; }
  }
  return found;
}

// One level, clamped to its edge.
float4 under(float2 uv, float4 r) {
  float2 p = clamp(uv * r.zw, float2(0.5), r.zw - 0.5);
  return float4(atlas.eval(r.xy + p));
}

// A level of detail, as a trilinear `textureLod` reads it: the two levels about it, found once for every reading at
// that level (in `Lod`), blended.
struct Lod { float4 a; float4 b; float t; };

Lod lodOf(float level) {
  float l = clamp(level, 0.0, top);
  float f = floor(l);
  Lod lod;
  lod.a = levelAt(f);
  lod.b = levelAt(min(f + 1.0, top));
  lod.t = l - f;
  return lod;
}

float3 read(float2 uv, Lod lod) {
  float4 a = under(uv, lod.a);
  if (lod.t <= 0.0) { return a.rgb; }
  return mix(a, under(uv, lod.b), lod.t).rgb;
}

// A coarse level read once shows its texels as blocks. Nine readings a texel apart, weighted as a Gaussian, one level
// finer, are as soft and smooth. `lod` is the level the readings are taken at: `level` itself below 0.5, else one finer.
float3 media(float2 point, float level, Lod lod) {
  float2 uv = (origin + point) / span;
  if (level < 0.5) { return read(uv, lod); }
  float finer = max(level - 1.0, 0.0);
  float2 s = exp2(finer) / base;
  float3 sum = read(uv, lod) * 4.0;
  sum += (read(uv + float2(s.x, 0.0), lod) + read(uv - float2(s.x, 0.0), lod) +
          read(uv + float2(0.0, s.y), lod) + read(uv - float2(0.0, s.y), lod)) * 2.0;
  sum += read(uv + s, lod) + read(uv - s, lod) +
         read(uv + float2(s.x, -s.y), lod) + read(uv + float2(-s.x, s.y), lod);
  return sum / 16.0;
}

float2 facing(float2 at, float e) {
  return normalize(pow(at / max(at.x, at.y), float2(e - 1.0)));
}

float2 onto(float2 at, float e) {
  float most = max(at.x, at.y);
  return at / (most * pow(pow(at.x / most, e) + pow(at.y / most, e), 1.0 / e));
}

float outside(float2 corner, float r, float e) {
  if (e == 2.0 || r <= 0.0 || corner.x <= 0.0 || corner.y <= 0.0) {
    return length(max(corner, 0.0)) + min(max(corner.x, corner.y), 0.0) - r;
  }
  float2 at = corner / r;
  float2 near = onto(at, e);
  for (int i = 0; i < 6; i++) {
    float2 along = facing(near, e).yx * float2(-1.0, 1.0);
    near = onto(max(near + along * dot(at - near, along), 1e-6), e);
  }
  return sign(dot(at - near, facing(near, e))) * distance(at, near) * r;
}

// How far a face pixel is from the shape's edge (negative inside), when the shape is given as a field.
float fieldAt(float2 p) {
  float4 t = float4(field.eval(p));
  float value = floor(t.r * 255.0 + 0.5) * 256.0 + floor(t.g * 255.0 + 0.5);
  return (value / 65535.0 * 2.0 - 1.0) * range;
}

float4 seen(float2 point, float level, Lod lod) {
  float4 shown = backed > 0.5 ? float4(media(point, level, lod), 1.0) : float4(0.0);
  float feather = max(1.0, exp2(soft) * 0.5);
  for (int i = 0; i < 4; i++) {
    if (i >= count) { break; }
    float away = outside(abs(point - boxes[i].xy) - boxes[i].zw + rounds[i], rounds[i], curves[i]);
    float cover = clamp(0.5 - away / feather, 0.0, 1.0) * paints[i].a;
    shown = shown * (1.0 - cover) + float4(paints[i].rgb * cover, cover);
  }
  return shown;
}

half4 main(float2 coord) {
  float2 point = coord * pixel;
  float2 from = point - size * 0.5;
  float edge;
  float2 outward;
  if (fielded > 0.5) {
    edge = fieldAt(coord);
    float2 slope = float2(fieldAt(coord + float2(1.0, 0.0)) - fieldAt(coord - float2(1.0, 0.0)),
                          fieldAt(coord + float2(0.0, 1.0)) - fieldAt(coord - float2(0.0, 1.0)));
    outward = length(slope) > 1e-4 ? normalize(slope) : float2(0.0, -1.0);
  } else {
    float r = from.x < 0.0
      ? (from.y < 0.0 ? radii.x : radii.w)
      : (from.y < 0.0 ? radii.y : radii.z);
    float t = from.x < 0.0
      ? (from.y < 0.0 ? turns.x : turns.w)
      : (from.y < 0.0 ? turns.y : turns.z);
    edge = outside(abs(from) - size * 0.5 + r, r, curve);
    float2 corner = abs(from) - size * 0.5 + t;
    outward = corner.x > 0.0 && corner.y > 0.0
      ? sign(from) * (curve == 2.0 ? normalize(corner) : facing(corner, curve))
      : (corner.x > corner.y ? float2(sign(from.x), 0.0) : float2(0.0, sign(from.y)));
  }

  float x = clamp(-edge / max(depth, 0.001), 0.0, 1.0);
  float pull = bend * (1.0 - sqrt((2.0 - x) * x));
  float2 base_ = size * 0.5 + from / zoom - outward * pull;
  float2 spread = outward * pull * split;
  float level = max(0.0, finest + soft);

  float4 shown;
  if (dot(spread, spread) < 0.04) {
    Lod lod = lodOf(level < 0.5 ? level : max(level - 1.0, 0.0));
    shown = seen(base_, level, lod);
  } else {
    float wide = max(level, finest + log2(max(length(spread) / 3.0, 1.0)));
    Lod lod = lodOf(wide < 0.5 ? wide : max(wide - 1.0, 0.0));
    float4 a = seen(base_ + spread, wide, lod);
    float4 b = seen(base_ + spread * 0.6667, wide, lod);
    float4 c = seen(base_ + spread * 0.3333, wide, lod);
    float4 d = seen(base_, wide, lod);
    float4 e = seen(base_ - spread * 0.3333, wide, lod);
    float4 f = seen(base_ - spread * 0.6667, wide, lod);
    float4 g = seen(base_ - spread, wide, lod);
    shown = float4(
      (a.r + b.r * 0.6667 + c.r * 0.3333) * 0.5,
      (b.g * 0.3333 + c.g * 0.6667 + d.g + e.g * 0.6667 + f.g * 0.3333) / 3.0,
      (e.b * 0.3333 + f.b * 0.6667 + g.b) * 0.5,
      (a.a + b.a + c.a + d.a + e.a + f.a + g.a) / 7.0
    );
  }

  shown.rgb = min(shown.rgb * gain, float3(shown.a));
  float grey = dot(shown.rgb, float3(0.2126, 0.7152, 0.0722));
  shown.rgb = clamp(mix(float3(grey), shown.rgb, saturation), 0.0, shown.a);
  shown = shown * (1.0 - tint.a) + float4(tint.rgb * tint.a, tint.a);

  if (light.y > 0.0) {
    float line = clamp(1.0 + edge / light.x, 0.0, 1.0);
    float glow = clamp(1.0 + edge / light.z, 0.0, 1.0);
    float key = clamp(dot(outward, float2(-0.7071, -0.7071)), 0.0, 1.0);
    float fill = clamp(dot(outward, float2(0.7071, 0.7071)), 0.0, 1.0);
    float lit = light.y * (0.3 + 0.7 * max(key, 0.6 * fill)) * max(line * line, 0.45 * glow * glow);
    shown = shown * (1.0 - lit) + float4(lit);
  }
  return half4(shown * clamp(0.5 - edge, 0.0, 1.0));
}
"#;

thread_local! {
    static EFFECT: OnceCell<Option<RuntimeEffect>> = const { OnceCell::new() };
    static BLANK: OnceCell<Option<Image>> = const { OnceCell::new() };
}

fn with_effect<T>(run: impl FnOnce(&RuntimeEffect) -> T) -> Option<T> {
    EFFECT.with(|cell| {
        cell.get_or_init(|| match RuntimeEffect::make_for_shader(SKSL, None) {
            Ok(effect) => Some(effect),
            Err(error) => {
                eprintln!("liquid glass: optics shader failed to compile: {error}");
                None
            }
        })
        .as_ref()
        .map(run)
    })
}

/// A box of one colour under the lens: its middle and half size, in logical px from the glass's top left (as drawn),
/// its corner radius and exponent, and its colour (0–1, unpremultiplied).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OpticLayer {
    pub center: (f32, f32),
    pub half: (f32, f32),
    pub radius: f32,
    pub exponent: f32,
    pub paint: [f32; 4],
}

/// Everything a drawn face needs (glisse's `createOpticLens` `read()` and `draw()`).
#[derive(Clone, Debug)]
pub struct Optics {
    /// The glass's own shape, before any scale it's drawn at (its offset size).
    pub shape: Shape,
    /// Its size as drawn, logical px.
    pub drawn: (f32, f32),
    /// The bevel's width in px, at the glass's own size.
    pub depth: f32,
    /// How far the rim reaches in, px at the glass's own size.
    pub bend: f32,
    pub dispersion: f32,
    /// Frost, px.
    pub blur: f32,
    pub zoom: f32,
    pub saturation: f32,
    pub gain: f32,
    /// How brightly the rim catches the light, 0 for glass that paints its own rim.
    pub rim: f32,
    /// The glass's tint (its background colour), 0–1 unpremultiplied.
    pub tint: [f32; 4],
    /// The boxes over the picture, at most four.
    pub layers: Vec<OpticLayer>,
    /// Drawing pixels to the logical px: glisse's `min(devicePixelRatio, 2)`.
    pub density: f32,
    /// The glass's shape as distances from its edge, at the face's own pixels; `None` is the rounded box `shape`.
    pub field: Option<Rc<ShapeField>>,
}

/// Draws the glass's face at the canvas's origin, `optics.drawn` in size: from `picture`, which lies at `placed`
/// (logical px from the glass's top left), and the layers over it.
pub fn draw_optics(canvas: &Canvas, optics: &Optics, picture: Option<(&GlassPicture, Rect)>) -> bool {
    let (at_width, at_height) = optics.drawn;
    if at_width <= 0.0 || at_height <= 0.0 {
        return false;
    }
    let density = optics.density;
    let width = (at_width * density).round().max(1.0);
    let height = (at_height * density).round().max(1.0);
    let shape = &optics.shape;
    let scale = (at_width.min(at_height) / shape.width.min(shape.height)) * density;
    let half_short = shape.width.min(shape.height) / 2.0;
    let radii_scaled = shape.radii.map(|r| r * scale);
    let turns_scaled = shape.radii.map(|r| r.max(optics.depth).min(half_short) * scale);

    let drawn = with_effect(|effect| {
        let mut uniforms = Uniforms::new(effect);
        // Drawn at the canvas's own pixels, as glisse draws into a canvas `width` by `height`.
        uniforms
            .floats("pixel", &[1.0, 1.0])
            .floats("size", &[width, height])
            .floats("radii", &radii_scaled)
            .float("curve", shape.exponent)
            .floats("turns", &turns_scaled)
            .float("depth", optics.depth * scale)
            .float("bend", optics.bend * scale)
            .float("split", 0.2 * optics.dispersion)
            .float("zoom", optics.zoom)
            .float("soft", (2.5 * optics.blur * scale).max(1.0).log2())
            .float("saturation", optics.saturation)
            .float("gain", optics.gain)
            .floats(
                "light",
                &[1.5 * density, optics.rim, (1.5 * density).max(0.07 * width.min(height))],
            )
            .floats("tint", &optics.tint);

        let child = match picture {
            Some((picture, placed)) => {
                uniforms
                    .float("backed", 1.0)
                    .floats("origin", &[-placed.left * density, -placed.top * density])
                    .floats("span", &[placed.width() * density, placed.height() * density])
                    .floats("base", &[picture.width as f32, picture.height as f32])
                    .float("top", (picture.levels.len() - 1) as f32);
                let texels = (picture.width as f32 / (placed.width() * density))
                    .max(picture.height as f32 / (placed.height() * density));
                uniforms.float("finest", texels.max(1e-3).log2());
                let mut levels = [0f32; MAX_LEVELS * 4];
                for (index, level) in picture.levels.iter().enumerate().take(MAX_LEVELS) {
                    levels[index * 4..index * 4 + 4].copy_from_slice(level);
                }
                uniforms.floats("levels", &levels);
                picture.atlas.to_shader(
                    (TileMode::Clamp, TileMode::Clamp),
                    SamplingOptions::new(FilterMode::Linear, MipmapMode::None),
                    None,
                )?
            }
            None => {
                uniforms
                    .float("backed", 0.0)
                    .floats("span", &[1.0, 1.0])
                    .floats("base", &[1.0, 1.0])
                    .floats("levels", &[0.0, 0.0, 1.0, 1.0])
                    .float("finest", 0.0);
                blank()?.to_shader(
                    (TileMode::Clamp, TileMode::Clamp),
                    SamplingOptions::new(FilterMode::Nearest, MipmapMode::None),
                    None,
                )?
            }
        };

        let field = match &optics.field {
            Some(field) if field.width == width as u32 && field.height == height as u32 => {
                uniforms.float("fielded", 1.0).float("range", field.range);
                Some(field.image.clone())
            }
            _ => {
                uniforms.float("fielded", 0.0).float("range", 1.0);
                None
            }
        };
        let field_shader = field.clone().or_else(blank)?.to_shader(
            (TileMode::Clamp, TileMode::Clamp),
            SamplingOptions::new(FilterMode::Nearest, MipmapMode::None),
            None,
        )?;

        let count = optics.layers.len().min(4);
        let mut boxes = [0f32; 16];
        let mut rounds = [0f32; 4];
        let mut curves = [2f32; 4];
        let mut paints = [0f32; 16];
        for (index, layer) in optics.layers.iter().take(4).enumerate() {
            boxes[index * 4..index * 4 + 4].copy_from_slice(&[
                layer.center.0 * width / at_width,
                layer.center.1 * height / at_height,
                layer.half.0 * width / at_width,
                layer.half.1 * height / at_height,
            ]);
            rounds[index] = layer.radius * density;
            curves[index] = layer.exponent;
            paints[index * 4..index * 4 + 4].copy_from_slice(&layer.paint);
        }
        uniforms
            .int("count", count as i32)
            .floats("boxes", &boxes)
            .floats("rounds", &rounds)
            .floats("curves", &curves)
            .floats("paints", &paints);

        // As glisse, the face is drawn again only when something it's drawn from has changed.
        let data = uniforms.data();
        let key = {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            data.as_bytes().hash(&mut hasher);
            picture.map(|(picture, _)| picture.atlas.unique_id()).hash(&mut hasher);
            field.as_ref().map(|field| field.unique_id()).hash(&mut hasher);
            (width as u32, height as u32).hash(&mut hasher);
            hasher.finish()
        };
        let face = match cached_face(key) {
            Some(face) => face,
            None => {
                let started = std::time::Instant::now();
                let shader =
                    effect.make_shader(data, &[ChildPtr::Shader(child), ChildPtr::Shader(field_shader)], None)?;
                let mut paint = Paint::default();
                paint.set_shader(shader);
                let info = skia_safe::ImageInfo::new_n32_premul((width as i32, height as i32), None);
                let mut surface = canvas
                    .new_surface(&info, None)
                    .or_else(|| skia_safe::surfaces::raster(&info, None, None))?;
                surface.canvas().clear(skia_safe::Color::TRANSPARENT);
                surface.canvas().draw_rect(Rect::from_wh(width, height), &paint);
                let face = surface.image_snapshot();
                if std::env::var_os("ZENDIA_GLASS_TRACE").is_some() {
                    eprintln!("glass: face {}x{} drawn in {:?}", width, height, started.elapsed());
                }
                keep_face(key, face.clone());
                face
            }
        };
        // Laid over the glass's box, as a browser lays the canvas over it.
        let sampling = SamplingOptions::new(FilterMode::Linear, MipmapMode::None);
        canvas.draw_image_rect_with_sampling_options(
            &face,
            None,
            Rect::from_wh(at_width, at_height),
            sampling,
            &Paint::default(),
        );
        Some(())
    });
    matches!(drawn, Some(Some(())))
}

thread_local! {
    static FACES: std::cell::RefCell<Vec<(u64, Image, usize)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// How many drawn faces are kept and their byte cap (16 MiB).
const FACES_KEPT: usize = 32;
const MAX_FACE_BYTES: usize = 16 * 1024 * 1024;

fn cached_face(key: u64) -> Option<Image> {
    FACES.with(|faces| {
        let mut faces = faces.borrow_mut();
        let at = faces.iter().position(|(each, _, _)| *each == key)?;
        let found = faces.remove(at);
        let image = found.1.clone();
        faces.push(found);
        Some(image)
    })
}

fn keep_face(key: u64, image: Image) {
    let bytes = (image.width().max(0) as usize)
        .saturating_mul(image.height().max(0) as usize)
        .saturating_mul(4);
    if bytes > MAX_FACE_BYTES {
        return;
    }
    FACES.with(|faces| {
        let mut faces = faces.borrow_mut();
        faces.retain(|(each, _, _)| *each != key);
        faces.push((key, image, bytes));
        let mut total: usize = faces.iter().map(|(_, _, b)| *b).sum();
        while (faces.len() > FACES_KEPT || total > MAX_FACE_BYTES) && faces.len() > 1 {
            let removed = faces.remove(0);
            total = total.saturating_sub(removed.2);
        }
    });
}

fn blank() -> Option<Image> {
    BLANK.with(|cell| {
        cell.get_or_init(|| super::skia::image_from_premul(1, 1, &[0, 0, 0, 0]))
            .clone()
    })
}

/// Whether the optics shader compiled on this machine.
pub fn available() -> bool {
    with_effect(|_| ()).is_some()
}
