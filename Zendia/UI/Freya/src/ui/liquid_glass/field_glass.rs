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
use skia_safe::{Canvas, Rect, RuntimeEffect, image_filters};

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
uniform float whole;

// What is behind, whose own colour stands for the desktop where that shows through.
float3 behind(float2 p) {
  half4 c = backdrop.eval(p);
  return whole > 0.5 ? float3(c.rgb) / max(float(c.a), 0.05) : float3(c.rgb);
}

half4 main(float2 p) {
  float d = field(p);
  float cover = clamp(0.5 - d, 0.0, 1.0);
  // Just outside, the darkened edge.
  float ring = shade * clamp(1.0 - abs(d - 1.0) / 1.5, 0.0, 1.0);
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
  float3 c = float3(behind(at + apart).r, behind(at).g, behind(at - apart).b);
  c = min(c * gain, float3(1.0));
  float grey = dot(c, float3(0.2126, 0.7152, 0.0722));
  c = clamp(mix(float3(grey), c, saturation), 0.0, 1.0);
  c = mix(c, tint.rgb, tint.a);
  // The rim, lit from the top left (and a little from the bottom right).
  float line = clamp(1.0 + d / 1.5, 0.0, 1.0);
  float glow = clamp(1.0 + d / max(depth * 0.6, 1.5), 0.0, 1.0);
  float key = clamp(dot(n, float2(-0.7071, -0.7071)), 0.0, 1.0);
  float fill = clamp(dot(n, float2(0.7071, 0.7071)), 0.0, 1.0);
  float lit = rim * (0.3 + 0.7 * max(key, 0.6 * fill)) * max(rim_line * line * line, 0.45 * glow * glow);
  c = mix(c, float3(1.0), clamp(lit, 0.0, 1.0));
  // The press's light, spreading onto the glass near it.
  float2 off = p - light.xy;
  float l = light.z * exp(-dot(off, off) / max(reach * reach, 1.0));
  c = mix(c, float3(1.0), clamp(0.2 * l, 0.0, 1.0));
  return half4(half3(c * cover), cover) + half4(0.0, 0.0, 0.0, ring * (1.0 - cover));
}
"#;

/// The glass for shapes given by `field`: SkSL declaring its own uniforms and `float field(float2 p)`, the distance in
/// px from `p` to the shape's edge, negative inside. Compile it once and keep it.
pub fn field_glass_effect(field: &str) -> Option<RuntimeEffect> {
    match RuntimeEffect::make_for_shader(format!("{field}{OPTICS}"), None) {
        Ok(effect) => Some(effect),
        Err(error) => {
            eprintln!("liquid glass: field shader failed to compile: {error}");
            None
        }
    }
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
    /// Whether the desktop may show through what is behind it. Without this, such places look dark in the glass.
    pub over_desktop: bool,
}

/// Draws the glass over what's on the canvas, within `size` px of its origin. `shape` sets the field's uniforms.
pub fn paint_field_glass(
    canvas: &Canvas,
    size: (f32, f32),
    effect: &RuntimeEffect,
    look: &FieldLook,
    shape: impl FnOnce(&mut RuntimeShaderBuilder) -> Option<()>,
) {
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
        set("whole", &[f32::from(u8::from(look.over_desktop))])?;
        let frost = if material.blur > 0.0 {
            image_filters::blur((material.blur, material.blur), skia_safe::TileMode::Clamp, None, None)
        } else {
            None
        };
        image_filters::runtime_shader_with_options(&builder, look.depth + 4.0, "backdrop", frost, false)
    });
    if let Some(filter) = filter {
        let area = Rect::from_wh(size.0, size.1);
        canvas.save_layer(&SaveLayerRec::default().bounds(&area).backdrop(&filter));
        canvas.restore();
    }
}
