/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Glass over whatever is behind it, in a shape given as a distance function, for shapes that move or change every
//! frame: merging shapes ([`super::GlassGroup`]) and the mascots.
//!
//! It is one backdrop filter: a shader that bends what's behind through the shape's rim (each colour a little apart),
//! frosts, saturates and tints it, lights the rim from the top left and darkens the edge just outside it.

use skia_safe::canvas::SaveLayerRec;
use skia_safe::runtime_effect::RuntimeShaderBuilder;
use skia_safe::{BlendMode, Canvas, Paint, Rect, RuntimeEffect, image_filters};

use super::glass::GlassMaterial;

const OPTICS: &str = r#"
uniform shader backdrop;
uniform float depth;
uniform float bend;
uniform float split;
uniform float4 tint;
uniform float saturation;
uniform float gain;
uniform float rim;
uniform float rim_line;
uniform float shade;
uniform float3 light;
uniform float reach;
// How the desktop shows through what is behind: 0 as black, 1 not at all, 2 through the glass too.
uniform float desktop;
// Whether to draw what is around the glass, for the glass to go into, instead of the glass.
uniform float around;

// What is behind in its own colour, and how much of the desktop it covers.
float4 behind(float2 p) {
  float4 c = float4(backdrop.eval(p));
  if (desktop < 0.5) {
    return float4(c.rgb, 1.0);
  }
  float3 own = c.rgb / max(c.a, desktop > 1.5 ? 0.004 : 0.05);
  return float4(min(own, float3(1.0)), desktop > 1.5 ? c.a : 1.0);
}

half4 main(float2 p) {
  float d = field(p);
  float cover = clamp(0.5 - d, 0.0, 1.0);
  // Just outside, the darkened edge.
  float ring = shade * clamp(1.0 - abs(d - 1.0) / 1.5, 0.0, 1.0);
  if (around > 0.5) {
    float4 c = float4(backdrop.eval(p)) * (1.0 - ring) + float4(0.0, 0.0, 0.0, ring);
    return half4(c * (1.0 - cover));
  }
  if (desktop > 1.5) {
    ring = 0.0;
  }
  if (cover <= 0.0) {
    return half4(0.0, 0.0, 0.0, ring);
  }
  float e = 0.75;
  float2 n = float2(field(p + float2(e, 0.0)) - field(p - float2(e, 0.0)),
                    field(p + float2(0.0, e)) - field(p - float2(0.0, e)));
  n = n / max(length(n), 1e-4);
  // As Apple's bevel: a point x of the way in from the rim shows what's bend * (1 - sqrt((2 - x) x)) further in.
  float x = clamp(-d / max(depth, 0.001), 0.0, 1.0);
  float pull = bend * (1.0 - sqrt((2.0 - x) * x));
  float2 at = p - n * pull;
  float2 apart = n * pull * split;
  float4 middle = behind(at);
  float3 c = float3(behind(at + apart).r, middle.g, behind(at - apart).b);
  float full = middle.a;
  c = min(c * gain, float3(1.0));
  float grey = dot(c, float3(0.2126, 0.7152, 0.0722));
  c = clamp(mix(float3(grey), c, saturation), 0.0, 1.0);
  c = mix(c * full, tint.rgb, tint.a);
  full = mix(full, 1.0, tint.a);
  // The rim, lit from the top left (and a little from the bottom right).
  float line = clamp(1.0 + d / 1.5, 0.0, 1.0);
  float glow = clamp(1.0 + d / max(depth * 0.6, 1.5), 0.0, 1.0);
  float key = clamp(dot(n, float2(-0.7071, -0.7071)), 0.0, 1.0);
  float fill = clamp(dot(n, float2(0.7071, 0.7071)), 0.0, 1.0);
  float lit = rim * (0.3 + 0.7 * max(key, 0.6 * fill)) * max(rim_line * line * line, 0.45 * glow * glow);
  c = mix(c, float3(1.0), clamp(lit, 0.0, 1.0));
  full = mix(full, 1.0, clamp(lit, 0.0, 1.0));
  // The press's light, spreading onto the glass near it.
  float2 off = p - light.xy;
  float l = light.z * exp(-dot(off, off) / max(reach * reach, 1.0));
  c = mix(c, float3(1.0), clamp(0.2 * l, 0.0, 1.0));
  full = mix(full, 1.0, clamp(0.2 * l, 0.0, 1.0));
  return half4(half3(c * cover), full * cover) + half4(0.0, 0.0, 0.0, ring * (1.0 - cover));
}
"#;

const AROUND: &str = r#"
uniform shader backdrop;
uniform float shade;

half4 main(float2 p) {
  float d = field(p);
  float cover = clamp(0.5 - d, 0.0, 1.0);
  if (cover >= 1.0) {
    return half4(0.0);
  }
  float ring = shade * clamp(1.0 - abs(d - 1.0) / 1.5, 0.0, 1.0);
  float4 c = float4(backdrop.eval(p)) * (1.0 - ring) + float4(0.0, 0.0, 0.0, ring);
  return half4(c * (1.0 - cover));
}
"#;

/// The source of [`field_glass_effect`].
pub(super) fn field_glass_source(field: &str) -> String {
    format!("{field}{OPTICS}")
}

/// Lightweight companion source for the `OverDesktop::Seen` around-mask pass (skips optics, gradients, and inner
/// backdrop fetches).
pub(super) fn field_around_source(field: &str) -> String {
    format!("{field}{AROUND}")
}

/// The glass for shapes given by `field`: SkSL declaring its own uniforms and `float field(float2 p)`, the distance in
/// px from `p` to the shape's edge, negative inside. Compile it once and keep it.
pub fn field_glass_effect(field: &str) -> Option<RuntimeEffect> {
    match RuntimeEffect::make_for_shader(field_glass_source(field), None) {
        Ok(effect) => Some(effect),
        Err(error) => {
            eprintln!("liquid glass: field shader failed to compile: {error}");
            None
        }
    }
}

/// What glass over the window's own see-through glass makes of the desktop behind that.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverDesktop {
    /// It counts as black: such places look dark in the glass.
    Dark,
    /// The colour of what covers it stands for it: the glass is whole.
    Hidden,
    /// It shows through the glass as it does beside it.
    Seen,
}

/// What this glass is made of and how it's lit, lengths in px.
#[derive(Clone, Copy, Debug)]
pub struct FieldLook {
    pub material: GlassMaterial,
    /// How wide the bevel is.
    pub depth: f32,
    /// The darkened edge's opacity.
    pub edge: f32,
    /// How much of the rim's bright line shows, 0 to 1; its softer glow inside stays.
    pub rim_line: f32,
    /// A press's light: where it is and how strong, 0 to 1, and how far it reaches.
    pub light: (f32, f32, f32),
    pub reach: f32,
    pub over_desktop: OverDesktop,
}

/// Draws the glass over what's on the canvas within `area` (tight animated bounds of the field, avoiding
/// allocating blur/shader FBOs across empty regions of a morph container). When `around_effect` is provided
/// (compiled from [`field_around_source`]), `OverDesktop::Seen` uses that lightweight shader for the outer mask
/// pass instead of compiling and running the full optics pipeline a second time.
pub(super) fn paint_field_glass_in(
    canvas: &Canvas,
    area: Rect,
    effect: &RuntimeEffect,
    around_effect: Option<&RuntimeEffect>,
    look: &FieldLook,
    shape: impl Fn(&mut RuntimeShaderBuilder) -> Option<()>,
) {
    if area.is_empty() {
        return;
    }
    let material = &look.material;
    let mut builder = RuntimeShaderBuilder::new(effect.clone());
    let filter = shape(&mut builder).and_then(|()| {
        let mut set = |name: &str, values: &[f32]| builder.set_uniform_float(name, values).ok();
        set("depth", &[look.depth])?;
        set("bend", &[look.depth * material.bend.unwrap_or(0.6)])?;
        set("split", &[0.12])?;
        set("tint", &material.tint.unit())?;
        set("saturation", &[material.saturate])?;
        set("gain", &[material.gain])?;
        set("rim", &[(material.rim_shine * 1.6).min(1.0)])?;
        set("rim_line", &[look.rim_line])?;
        set("shade", &[look.edge])?;
        set("light", &[look.light.0, look.light.1, look.light.2])?;
        set("reach", &[look.reach])?;
        let desktop = match look.over_desktop {
            OverDesktop::Dark => 0.0,
            OverDesktop::Hidden => 1.0,
            OverDesktop::Seen => 2.0,
        };
        set("desktop", &[desktop])?;
        set("around", &[0.0])?;
        let frost = if material.blur > 0.0 {
            image_filters::blur((material.blur, material.blur), skia_safe::TileMode::Clamp, None, None)
        } else {
            None
        };
        let glass = image_filters::runtime_shader_with_options(&builder, look.depth + 4.0, "backdrop", frost, false)?;
        if look.over_desktop != OverDesktop::Seen {
            return Some(glass);
        }
        // See-through glass goes into what is around it, not over it: what it frosts would show through it sharp.
        let around = if let Some(around_effect) = around_effect {
            let mut around_builder = RuntimeShaderBuilder::new(around_effect.clone());
            shape(&mut around_builder)?;
            around_builder.set_uniform_float("shade", &[look.edge]).ok()?;
            image_filters::runtime_shader(&around_builder, "backdrop", None)?
        } else {
            builder.set_uniform_float("around", &[1.0]).ok()?;
            image_filters::runtime_shader(&builder, "backdrop", None)?
        };
        image_filters::blend(BlendMode::Plus, around, glass, None)
    });
    if let Some(filter) = filter {
        let mut paint = Paint::default();
        if look.over_desktop == OverDesktop::Seen {
            paint.set_blend_mode(BlendMode::Src);
        }
        canvas.save_layer(&SaveLayerRec::default().bounds(&area).paint(&paint).backdrop(&filter));
        canvas.restore();
    }
}

/// Draws the glass over what's on the canvas, within `size` px of its origin. `shape` sets the field's uniforms.
pub fn paint_field_glass(
    canvas: &Canvas,
    size: (f32, f32),
    effect: &RuntimeEffect,
    look: &FieldLook,
    shape: impl FnOnce(&mut RuntimeShaderBuilder) -> Option<()>,
) {
    let shape = std::cell::Cell::new(Some(shape));
    paint_field_glass_in(canvas, Rect::from_wh(size.0, size.1), effect, None, look, |builder| {
        shape.take().and_then(|f| f(builder))
    });
}

#[cfg(test)]
mod tests {
    use skia_safe::{Color, Color4f, surfaces};

    use super::*;
    use crate::ui::liquid_glass::{GlassTokens, GlassVariant};

    /// A half see-through window with a bright line on it, and round glass over the middle of it.
    fn drawn(over_desktop: OverDesktop) -> (skia_safe::Image, skia_safe::Image) {
        let mut surface = surfaces::raster_n32_premul((120, 120)).unwrap();
        let canvas = surface.canvas();
        canvas.clear(Color4f::new(0.4, 0.3, 0.6, 0.5));
        let mut line = Paint::default();
        line.set_color(Color::WHITE);
        canvas.draw_rect(Rect::from_xywh(0.0, 59.0, 120.0, 2.0), &line);
        let before = surface.image_snapshot();
        let mut material = GlassMaterial::of(&GlassTokens::DARK, GlassVariant::Regular, None);
        material.blur = 10.0;
        material.saturate = 1.0;
        material.gain = 1.0;
        material.tint.a = 0.4;
        let look = FieldLook {
            material,
            depth: 8.0,
            edge: 0.0,
            rim_line: 1.0,
            light: (0.0, 0.0, 0.0),
            reach: 1.0,
            over_desktop,
        };
        let effect = field_glass_effect("float field(float2 p) { return length(p - float2(60.0)) - 40.0; }").unwrap();
        paint_field_glass(surface.canvas(), (120.0, 120.0), &effect, &look, |_| Some(()));
        (before, surface.image_snapshot())
    }

    fn pixel(image: &skia_safe::Image, x: i32, y: i32) -> Color {
        image.peek_pixels().unwrap().get_color((x, y))
    }

    #[test]
    fn glass_over_see_through_glass_stays_see_through() {
        let (before, seen) = drawn(OverDesktop::Seen);
        // Half see-through, coated by 0.4: 0.5 + 0.4 - 0.5 * 0.4.
        let middle = pixel(&seen, 60, 40);
        assert!((i32::from(middle.a()) - 178).abs() <= 6, "{middle:?}");
        // The line it frosts isn't left sharp in it, and nothing around it changes.
        let (on, off) = (pixel(&seen, 60, 60), pixel(&seen, 60, 54));
        assert!((i32::from(on.g()) - i32::from(off.g())).abs() < 12, "{on:?} {off:?}");
        for (x, y) in [(2, 2), (60, 10), (5, 60), (110, 60)] {
            assert_eq!(pixel(&seen, x, y), pixel(&before, x, y));
        }
        for whole in [OverDesktop::Dark, OverDesktop::Hidden] {
            assert_eq!(pixel(&drawn(whole).1, 60, 40).a(), 255);
        }
    }

    #[test]
    fn tight_bounds_preserve_window_transparency() {
        let mut surface = surfaces::raster_n32_premul((120, 120)).unwrap();
        let canvas = surface.canvas();
        canvas.clear(Color4f::new(0.4, 0.3, 0.6, 0.5));
        let mut line = Paint::default();
        line.set_color(Color::WHITE);
        canvas.draw_rect(Rect::from_xywh(0.0, 59.0, 120.0, 2.0), &line);
        let before = surface.image_snapshot();
        let mut material = GlassMaterial::of(&GlassTokens::DARK, GlassVariant::Regular, None);
        material.blur = 10.0;
        material.saturate = 1.0;
        material.gain = 1.0;
        material.tint.a = 0.4;
        let look = FieldLook {
            material,
            depth: 8.0,
            edge: 0.0,
            rim_line: 1.0,
            light: (0.0, 0.0, 0.0),
            reach: 1.0,
            over_desktop: OverDesktop::Seen,
        };
        let field = "float field(float2 p) { return length(p - float2(60.0)) - 40.0; }";
        let effect = field_glass_effect(field).unwrap();
        let around_effect = RuntimeEffect::make_for_shader(field_around_source(field), None).unwrap();
        let tight = Rect::from_xywh(16.0, 16.0, 88.0, 88.0);
        paint_field_glass_in(surface.canvas(), tight, &effect, Some(&around_effect), &look, |_| {
            Some(())
        });
        let seen = surface.image_snapshot();
        let middle = pixel(&seen, 60, 40);
        assert!((i32::from(middle.a()) - 178).abs() <= 6, "{middle:?}");
        let (on, off) = (pixel(&seen, 60, 60), pixel(&seen, 60, 54));
        assert!((i32::from(on.g()) - i32::from(off.g())).abs() < 12, "{on:?} {off:?}");
        for (x, y) in [(2, 2), (60, 10), (5, 60), (110, 60)] {
            assert_eq!(pixel(&seen, x, y), pixel(&before, x, y));
        }

        // Verify the lightweight `around_effect` matches the full-optics fallback pixel-for-pixel (including edge ring).
        let mut look_with_edge = look;
        look_with_edge.edge = 0.2;
        let render = |around: Option<&RuntimeEffect>| {
            let mut s = surfaces::raster_n32_premul((120, 120)).unwrap();
            s.canvas().clear(Color4f::new(0.4, 0.3, 0.6, 0.5));
            s.canvas().draw_rect(Rect::from_xywh(0.0, 59.0, 120.0, 2.0), &line);
            paint_field_glass_in(s.canvas(), tight, &effect, around, &look_with_edge, |_| Some(()));
            s.image_snapshot()
        };
        let baseline = render(None);
        let fast = render(Some(&around_effect));
        for y in 0..120 {
            for x in 0..120 {
                assert_eq!(pixel(&fast, x, y), pixel(&baseline, x, y), "mismatch at ({x}, {y})");
            }
        }
    }
}
