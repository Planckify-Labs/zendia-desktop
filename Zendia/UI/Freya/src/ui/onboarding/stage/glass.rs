/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The stage's glass: the app's own material (`liquid_glass/field_glass.rs`), over a picture that's already there.
//!
//! The app's glass asks the canvas for what's behind it, which copies the canvas for every piece. The stage has what's
//! behind its glass as a picture anyway, so it softens that once a frame and every piece reads it. That also lets
//! pieces be clear to any degree, and lets a drop become frosted as it turns into a panel.
//!
//! Pieces near each other are one piece of glass; pieces far apart are drawn apart, so a frame costs what the glass
//! covers and not what lies between it.

use std::cell::OnceCell;

use skia_safe::runtime_effect::ChildPtr;
use skia_safe::{
    BlendMode, Canvas, Color, FilterMode, IRect, Image, ImageInfo, Matrix, MipmapMode, Paint, Rect, RuntimeEffect,
    SamplingOptions, Surface, TileMode, image_filters,
};

use crate::ui::liquid_glass::skia::Uniforms;

/// The most pieces in one body of glass.
pub const MOST: usize = 16;

/// A piece of glass: its middle, half its size and its corner in px, how much of it is there and how clear it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub x: f32,
    pub y: f32,
    pub half_w: f32,
    pub half_h: f32,
    pub radius: f32,
    pub life: f32,
    pub clear: f32,
}

impl Shape {
    fn gap(&self, other: &Shape) -> f32 {
        let dx = (self.x - other.x).abs() - self.half_w - other.half_w;
        let dy = (self.y - other.y).abs() - self.half_h - other.half_h;
        dx.max(dy)
    }
}

/// What a layer of glass is made of, lengths in logical px.
#[derive(Clone, Copy, Debug)]
pub struct Material {
    pub tint: [f32; 4],
    /// The tint at the far corner, for the window's wash of two colours.
    pub tint_far: [f32; 4],
    pub blur: f32,
    pub saturation: f32,
    pub bevel: f32,
    pub reach: f32,
    pub split: f32,
    pub rim: f32,
    pub shade: f32,
    pub sheen: f32,
    pub fall: f32,
    /// How close pieces come before they reach out to each other.
    pub merge: f32,
}

impl Material {
    /// The window: the space's colour as a light wash, frosted and never bent, being too large to bend.
    pub fn window(dark: bool, wash: [[f32; 3]; 2]) -> Self {
        let [[r, g, b], [r2, g2, b2]] = wash;
        Self {
            tint: [r, g, b, 0.46],
            tint_far: [r2, g2, b2, 0.46],
            blur: 18.0,
            saturation: 1.5,
            bevel: 0.0,
            reach: 0.0,
            split: 0.0,
            rim: if dark { 0.18 } else { 0.42 },
            shade: if dark { 0.34 } else { 0.1 },
            sheen: if dark { 0.07 } else { 0.22 },
            fall: 0.2,
            merge: 0.0,
        }
    }

    /// An empty tab: a whiter frost on the window, with no light of its own.
    pub fn pane(dark: bool) -> Self {
        let tint = if dark {
            [0.086, 0.078, 0.122, 0.44]
        } else {
            [1.0, 1.0, 1.0, 0.5]
        };
        Self {
            tint,
            tint_far: tint,
            blur: 14.0,
            saturation: 1.2,
            bevel: 0.0,
            reach: 0.0,
            split: 0.0,
            rim: 0.0,
            shade: 0.0,
            sheen: 0.0,
            fall: 0.06,
            merge: 0.0,
        }
    }

    /// `share` of the way from this one to `other`.
    pub fn towards(&self, other: &Self, share: f32) -> Self {
        let mix = |from: f32, to: f32| from + (to - from) * share;
        let mix4 = |from: [f32; 4], to: [f32; 4]| std::array::from_fn(|k| mix(from[k], to[k]));
        Self {
            tint: mix4(self.tint, other.tint),
            tint_far: mix4(self.tint_far, other.tint_far),
            blur: mix(self.blur, other.blur),
            saturation: mix(self.saturation, other.saturation),
            bevel: mix(self.bevel, other.bevel),
            reach: mix(self.reach, other.reach),
            split: mix(self.split, other.split),
            rim: mix(self.rim, other.rim),
            shade: mix(self.shade, other.shade),
            sheen: mix(self.sheen, other.sheen),
            fall: mix(self.fall, other.fall),
            merge: mix(self.merge, other.merge),
        }
    }

    /// What floats: the drop, panels, the command bar.
    pub fn float(dark: bool, merge: f32) -> Self {
        let tint = if dark {
            [0.157, 0.157, 0.173, 0.36]
        } else {
            [1.0, 1.0, 1.0, 0.34]
        };
        Self {
            tint,
            tint_far: tint,
            blur: 12.5,
            saturation: 1.55,
            bevel: 34.0,
            reach: 1.7,
            split: 0.12,
            rim: if dark { 0.42 } else { 0.7 },
            shade: if dark { 0.24 } else { 0.08 },
            sheen: 0.0,
            fall: if dark { 0.3 } else { 0.13 },
            merge,
        }
    }
}

/// A press's light on a piece: which one, where in px, and how strong.
#[derive(Clone, Copy, Debug)]
pub struct Touch {
    pub shape: usize,
    pub x: f32,
    pub y: f32,
    pub light: f32,
}

const GLASS: &str = r#"
uniform shader under, haze, frost;
uniform int count;
uniform float4 boxes[16];
uniform float4 about[16];
uniform float merge, bevel, reach, split, saturation, rim, shade, sheen, fall, dpr;
uniform float4 tint, tint_far;
uniform float4 touch;

float box(float2 p, float4 b, float r) {
  float2 q = abs(p - b.xy) - b.zw + r;
  return length(max(q, 0.)) + min(max(q.x, q.y), 0.) - r;
}
// Pieces closer than `merge` reach out to each other, as drops do.
float field(float2 p) {
  float d = 1e5;
  for (int i = 0; i < 16; i++) {
    if (i >= count) break;
    float b = box(p, boxes[i], about[i].x), h = merge > 0. ? max(merge - abs(d - b), 0.) / merge : 0.;
    d = min(d, b) - h * h * merge * .25;
  }
  return d;
}
// Half the shorter side, the life and the clearness of the piece nearest to `p`.
float3 nearest(float2 p) {
  float best = 1e5;
  float3 of = float3(1., 0., 0.);
  for (int i = 0; i < 16; i++) {
    if (i >= count) break;
    float b = box(p, boxes[i], about[i].x);
    if (b < best) { best = b; of = float3(min(boxes[i].z, boxes[i].w), about[i].yz); }
  }
  return of;
}
// What's behind, from sharp (0) to as soft as the material (1).
float4 behind(float2 p, float fog) {
  if (fog >= 1.) return float4(frost.eval(p));
  if (fog > .45) return mix(float4(haze.eval(p)), float4(frost.eval(p)), (fog - .45) / .55);
  if (fog > 0.) return mix(float4(under.eval(p)), float4(haze.eval(p)), fog / .45);
  return float4(under.eval(p));
}
half4 main(float2 p) {
  float3 piece = nearest(p);
  float life = piece.y, glassy = piece.z;
  float d = field(p), lower = field(p - float2(0., 10. * dpr));
  float shadow = fall * life * (1. - smoothstep(-22. * dpr, 30. * dpr, lower));
  float ring = max(shade, .22 * glassy) * life * clamp(1. - abs(d - dpr) / (1.5 * dpr), 0., 1.);
  float cover = clamp(.5 - d, 0., 1.) * life, dark = 1. - (1. - shadow) * (1. - ring);
  if (cover <= 0.) return half4(0., 0., 0., half(dark));
  float depth = max(min(piece.x * .6, bevel * dpr), 1.), bend = depth * reach;
  float2 at = p, apart = float2(0.), n = float2(0., -1.);
  if (d > -max(depth, 2. * dpr) - 1.) {
    float e = .75;
    n = float2(field(p + float2(e, 0.)) - field(p - float2(e, 0.)), field(p + float2(0., e)) - field(p - float2(0., e)));
    n /= max(length(n), 1e-4);
    // A point x of the way in from the rim shows what's bend * (1 - sqrt((2 - x) x)) further in.
    float x = clamp(-d / depth, 0., 1.), pull = bend * (1. - sqrt((2. - x) * x));
    at = p - n * pull; apart = n * pull * split;
  }
  float fog = 1. - sqrt(clamp(glassy, 0., 1.));
  float4 back = behind(at, fog);
  float3 c = back.rgb;
  if (dot(apart, apart) > .2) c = float3(behind(at + apart, fog).r, c.g, behind(at - apart, fog).b);
  float grey = dot(c, float3(.2126, .7152, .0722));
  c = clamp(mix(float3(grey), c, saturation), 0., 1.);
  float2 inside = (p - boxes[0].xy) / boxes[0].zw;
  float4 coat = mix(tint, tint_far, clamp((inside.x + inside.y) * .25 + .5, 0., 1.));
  coat.a *= 1. - .86 * glassy;
  c = mix(c, coat.rgb, coat.a);
  float there = mix(back.a, 1., coat.a);
  // Light entering under the top edge, strongest at the top left.
  if (sheen > 0.) {
    float down = (p.y - boxes[0].y + boxes[0].w) / clamp(boxes[0].w * .44, 48. * dpr, 180. * dpr);
    float fade = down < .3 ? mix(1., .35, down / .3) : mix(.35, 0., clamp((down - .3) / .7, 0., 1.));
    c = mix(c, float3(1.), sheen * fade * mix(1., .45, inside.x * .5 + .5));
  }
  float line = clamp(1. + d / (1.5 * dpr), 0., 1.), glow = clamp(1. + d / max(depth * .6, 1.5), 0., 1.);
  float key = clamp(dot(n, float2(-.7071, -.7071)), 0., 1.), fill = clamp(dot(n, float2(.7071, .7071)), 0., 1.);
  float lit = clamp(rim * (.3 + .7 * max(key, .6 * fill)) * max(line * line, .45 * glow * glow), 0., 1.);
  c = mix(c, float3(1.), lit);
  if (touch.w > 0.) {
    float2 off = p - touch.xy;
    c = mix(c, float3(1.), .2 * touch.w * exp(-dot(off, off) / (9200. * dpr * dpr)));
  }
  there = max(there, lit);
  return half4(half3(min(c, float3(there)) * cover), half(cover * there + (1. - cover) * dark));
}
"#;

thread_local! {
    static EFFECT: OnceCell<Option<RuntimeEffect>> = const { OnceCell::new() };
}

fn compile() -> Option<RuntimeEffect> {
    match RuntimeEffect::make_for_shader(GLASS, None) {
        Ok(effect) => Some(effect),
        Err(error) => {
            eprintln!("onboarding: the glass shader failed to compile: {error}");
            None
        }
    }
}

/// A picture of part of the stage, at some share of its size.
struct Soft {
    image: Image,
    /// Where it lies on the stage, px.
    area: Rect,
}

impl Soft {
    fn shader(&self) -> Option<ChildPtr> {
        let (w, h) = (self.image.width() as f32, self.image.height() as f32);
        let place = Matrix::rect_2_rect(Rect::from_wh(w, h), self.area, None)?;
        let sampling = SamplingOptions::new(FilterMode::Linear, MipmapMode::None);
        self.image
            .to_shader((TileMode::Clamp, TileMode::Clamp), sampling, &place)
            .map(ChildPtr::Shader)
    }
}

/// A surface like `canvas`'s own: on the graphics card when it is.
pub fn surface_like(canvas: &Canvas, width: i32, height: i32) -> Option<Surface> {
    let info = ImageInfo::new_n32_premul((width.max(1), height.max(1)), None);
    canvas
        .new_surface(&info, None)
        .or_else(|| skia_safe::surfaces::raster(&info, None, None))
}

/// Halves `image` (exactly: each px is the mean of four).
fn halve(canvas: &Canvas, image: &Image, from: Rect, width: i32, height: i32) -> Option<Image> {
    let mut surface = surface_like(canvas, width, height)?;
    let mut paint = Paint::default();
    paint.set_blend_mode(BlendMode::Src);
    let sampling = SamplingOptions::new(FilterMode::Linear, MipmapMode::None);
    surface.canvas().draw_image_rect_with_sampling_options(
        image,
        Some((&from, skia_safe::canvas::SrcRectConstraint::Strict)),
        Rect::from_wh(width as f32, height as f32),
        sampling,
        &paint,
    );
    Some(surface.image_snapshot())
}

fn blurred(canvas: &Canvas, image: &Image, sigma: f32) -> Option<Image> {
    let mut surface = surface_like(canvas, image.width(), image.height())?;
    surface.canvas().clear(Color::TRANSPARENT);
    let mut paint = Paint::default();
    paint.set_image_filter(image_filters::blur((sigma, sigma), TileMode::Clamp, None, None));
    surface.canvas().draw_image(image, (0.0, 0.0), Some(&paint));
    Some(surface.image_snapshot())
}

/// Softens the part of `under` in `area`: a little (for glass that's nearly clear) and as much as `blur` px.
fn soften(canvas: &Canvas, under: &Image, area: Rect, blur: f32, dpr: f32, hazy: bool) -> Option<(Option<Soft>, Soft)> {
    let whole = Rect::from_wh(under.width() as f32, under.height() as f32);
    // Whole px of the smallest picture, so nothing shimmers as the area moves.
    let step = 8.0;
    let mut area = Rect::new(
        (area.left / step).floor() * step,
        (area.top / step).floor() * step,
        (area.right / step).ceil() * step,
        (area.bottom / step).ceil() * step,
    );
    if !area.intersect(whole) {
        return None;
    }
    let cells = |share: f32| {
        (
            (area.width() / share).ceil() as i32,
            (area.height() / share).ceil() as i32,
        )
    };
    let (w2, h2) = cells(2.0);
    let half = halve(canvas, under, area, w2, h2)?;
    let haze = if hazy {
        Some(Soft {
            image: blurred(canvas, &half, 1.5 * dpr)?,
            area,
        })
    } else {
        None
    };
    let (w4, h4) = cells(4.0);
    let quarter = halve(canvas, &half, Rect::from_wh(w2 as f32, h2 as f32), w4, h4)?;
    let frost = if blur * dpr > 14.0 {
        let (w8, h8) = cells(8.0);
        let eighth = halve(canvas, &quarter, Rect::from_wh(w4 as f32, h4 as f32), w8, h8)?;
        blurred(canvas, &eighth, blur * dpr / 8.0)?
    } else {
        blurred(canvas, &quarter, blur * dpr / 4.0)?
    };
    Some((haze, Soft { image: frost, area }))
}

/// The pieces that are one body of glass: near enough to merge, or to lie in each other's shadow.
fn bodies(shapes: &[Shape], near: f32) -> Vec<Vec<usize>> {
    let mut found: Vec<Vec<usize>> = Vec::new();
    for index in 0..shapes.len() {
        let mut body = vec![index];
        found.retain_mut(|other| {
            let touches = other.iter().any(|&each| shapes[each].gap(&shapes[index]) < near);
            if touches {
                body.append(other);
            }
            !touches
        });
        body.sort_unstable();
        found.push(body);
    }
    found
}

/// Draws a layer of glass on `canvas` (in px) over `under`, a picture of everything beneath it.
pub fn paint_glass(
    canvas: &Canvas,
    under: &Image,
    shapes: &[Shape],
    material: &Material,
    touch: Option<Touch>,
    dpr: f32,
) {
    let shapes: Vec<Shape> = shapes.iter().copied().take(64).collect();
    let near = (material.merge.max(0.0) + 8.0) * dpr;
    EFFECT.with(|cell| {
        let Some(effect) = cell.get_or_init(compile) else {
            return;
        };
        for body in bodies(&shapes, near) {
            for part in body.chunks(MOST) {
                paint_body(canvas, effect, under, &shapes, part, material, touch, dpr);
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn paint_body(
    canvas: &Canvas,
    effect: &RuntimeEffect,
    under: &Image,
    shapes: &[Shape],
    part: &[usize],
    material: &Material,
    touch: Option<Touch>,
    dpr: f32,
) -> Option<()> {
    let mut bounds = Rect::new(f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    let (mut boxes, mut about) = ([0.0f32; MOST * 4], [0.0f32; MOST * 4]);
    for (index, &each) in part.iter().enumerate() {
        let shape = &shapes[each];
        bounds.left = bounds.left.min(shape.x - shape.half_w);
        bounds.top = bounds.top.min(shape.y - shape.half_h);
        bounds.right = bounds.right.max(shape.x + shape.half_w);
        bounds.bottom = bounds.bottom.max(shape.y + shape.half_h);
        boxes[index * 4..index * 4 + 4].copy_from_slice(&[shape.x, shape.y, shape.half_w, shape.half_h]);
        about[index * 4..index * 4 + 4].copy_from_slice(&[shape.radius, shape.life, shape.clear, 0.0]);
    }
    let whole = Rect::from_wh(under.width() as f32, under.height() as f32);
    let mut drawn = bounds.with_outset((42.0 * dpr, 42.0 * dpr));
    if !drawn.intersect(whole) {
        return None;
    }
    let bend = material.bevel * material.reach * (1.0 + material.split) + 3.0 * material.blur;
    let read = bounds.with_outset((bend * dpr, bend * dpr));
    let hazy = part.iter().any(|&each| shapes[each].clear > 0.001);
    let (haze, frost) = soften(canvas, under, read, material.blur, dpr, hazy)?;

    let mut uniforms = Uniforms::new(effect);
    let light = touch.and_then(|touch| {
        part.contains(&touch.shape)
            .then_some([touch.x, touch.y, 0.0, touch.light])
    });
    uniforms
        .int("count", part.len() as i32)
        .floats("boxes", &boxes)
        .floats("about", &about)
        .float("merge", material.merge * dpr)
        .float("bevel", material.bevel)
        .float("reach", material.reach)
        .float("split", material.split)
        .float("saturation", material.saturation)
        .float("rim", material.rim)
        .float("shade", material.shade)
        .float("sheen", material.sheen)
        .float("fall", material.fall)
        .float("dpr", dpr)
        .floats("tint", &material.tint)
        .floats("tint_far", &material.tint_far)
        .floats("touch", &light.unwrap_or_default());
    let sampling = SamplingOptions::new(FilterMode::Linear, MipmapMode::None);
    let sharp = under
        .to_shader((TileMode::Clamp, TileMode::Clamp), sampling, None)
        .map(ChildPtr::Shader)?;
    let soft = frost.shader()?;
    let hazy = match &haze {
        Some(haze) => haze.shader()?,
        None => soft.clone(),
    };
    let shader = effect.make_shader(uniforms.data(), &[sharp, hazy, soft], None)?;
    let mut paint = Paint::default();
    paint.set_shader(shader);
    canvas.draw_rect(drawn, &paint);
    Some(())
}

/// A whole-px rectangle, for clearing.
pub fn whole_px(rect: Rect) -> IRect {
    IRect::new(
        rect.left.floor() as i32,
        rect.top.floor() as i32,
        rect.right.ceil() as i32,
        rect.bottom.ceil() as i32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drop(x: f32, y: f32, half: f32) -> Shape {
        Shape {
            x,
            y,
            half_w: half,
            half_h: half,
            radius: half,
            life: 1.0,
            clear: 0.0,
        }
    }

    #[test]
    fn pieces_near_each_other_are_one_body() {
        let shapes = [
            drop(0.0, 0.0, 20.0),
            drop(400.0, 0.0, 20.0),
            drop(50.0, 0.0, 20.0),
            drop(90.0, 10.0, 20.0),
        ];
        let mut found = bodies(&shapes, 30.0);
        found.sort_by_key(Vec::len);
        assert_eq!(found, vec![vec![1], vec![0, 2, 3]]);
    }

    #[test]
    fn the_glass_compiles_and_covers_only_itself() {
        assert!(compile().is_some());
        let mut surface = skia_safe::surfaces::raster_n32_premul((160, 120)).expect("a surface");
        surface.canvas().clear(Color::from_rgb(40, 90, 200));
        let under = surface.image_snapshot();
        paint_glass(
            surface.canvas(),
            &under,
            &[drop(60.0, 60.0, 30.0)],
            &Material::float(false, 46.0),
            None,
            1.0,
        );
        let after = surface.image_snapshot();
        let read = |x, y| after.peek_pixels().map(|pixels| pixels.get_color((x, y)));
        assert_ne!(read(60, 60), Some(Color::from_rgb(40, 90, 200)));
        assert_eq!(read(155, 5), Some(Color::from_rgb(40, 90, 200)));
    }
}
