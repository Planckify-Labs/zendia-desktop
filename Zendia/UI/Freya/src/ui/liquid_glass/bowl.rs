/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The bowl of Zendia's logo as glass: half a disc with rounded corners, which can round itself into a drop. The
//! Windows setup and the profile picker have it, each with a disc that goes into it.

use super::GlassTokens;
use super::field_glass::{FieldLook, field_glass_effect, paint_field_glass};
use super::glass::{GlassMaterial, GlassVariant};
use super::skia::Uniforms;
use super::tokens::rgba;
use skia_safe::{Canvas, Paint, Rect, RuntimeEffect};
use std::cell::OnceCell;

/// The bowl's radius, the radius of its two corners, and that of the logo's disc, in the logo's units.
pub const BOWL: f32 = 276.0;
pub const CORNER: f32 = 42.0;
pub const DISC: f32 = 162.0;

/// Widest bevel.
const BEVEL: f32 = 34.0;
/// How far the shadow reaches, for drawing no more than that.
const SHADOW: f32 = 44.0;

const FIELD: &str = r"
uniform float4 bowl;
uniform float2 axis;
uniform float rounded;
float half_disc(float2 p, float r, float h) {
  float w = sqrt(r * r - h * h);
  p.x = abs(p.x);
  float s = max((h - r) * p.x * p.x + w * w * (h + r - 2. * p.y), h * p.x - w * p.y);
  return s < 0. ? length(p) - r : p.x < w ? h - p.y : length(p - float2(w, h));
}
float field(float2 p) {
  p -= bowl.xy;
  float2 q = float2(dot(p, float2(axis.y, -axis.x)), dot(p, axis)) / bowl.z;
  float r = bowl.w, corner = r * CORNER;
  return mix(half_disc(q, r - corner, corner) - corner, length(q) - r, rounded) * bowl.z;
}
";

/// The shadow, only outside it: inside it would darken what the glass shows.
const UNDER_BOWL: &str = r"
uniform float life, dpr;
half4 main(float2 p) {
  float outside = clamp(.5 + field(p) * dpr, 0., 1.);
  float dark = .19 * (1. - smoothstep(-24., 26., field(p - float2(0., 11.))));
  return half4(0., 0., 0., half(dark * outside * life));
}
";

struct Effects {
    glass: Option<RuntimeEffect>,
    shadow: Option<RuntimeEffect>,
}

thread_local! {
    static EFFECTS: OnceCell<Effects> = const { OnceCell::new() };
}

fn compile() -> Effects {
    let field = FIELD.replace("CORNER", &format!("{:.6}", CORNER / BOWL));
    Effects {
        glass: field_glass_effect(&field),
        shadow: RuntimeEffect::make_for_shader(format!("{field}{UNDER_BOWL}"), None)
            .inspect_err(|error| eprintln!("liquid glass: the bowl's shadow failed to compile: {error}"))
            .ok(),
    }
}

/// Where the bowl is and how it looks, in px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bowl {
    /// The middle of its rim.
    pub x: f32,
    pub y: f32,
    /// Px in one of the logo's units.
    pub scale: f32,
    /// Which way down is for it.
    pub axis: [f32; 2],
    /// How far it has rounded into a drop, 0 to 1.
    pub rounded: f32,
    /// How much of it is there, 0 to 1.
    pub life: f32,
    /// Its colour, each part 0 to 255, and how much of that it has, 0 to 1.
    pub tint: [f32; 3],
    pub tinted: f32,
    /// Whether the desktop may show through what is behind it.
    pub over_desktop: bool,
}

impl Bowl {
    /// Draws it over what is on the canvas, within `size` px of its origin. `dpr` is how many px of the screen one is.
    pub fn paint(&self, canvas: &Canvas, size: (f32, f32), dpr: f32) {
        let life = self.life.clamp(0.0, 1.0);
        if life <= 0.003 {
            return;
        }
        let scale = self.scale.max(0.01);
        let bowl = [self.x, self.y, scale, BOWL];
        let rounded = self.rounded.clamp(0.0, 1.0);
        EFFECTS.with(|effects| {
            let effects = effects.get_or_init(compile);
            if let Some(effect) = &effects.shadow {
                let mut uniforms = Uniforms::new(effect);
                uniforms
                    .floats("bowl", &bowl)
                    .floats("axis", &self.axis)
                    .float("rounded", rounded)
                    .float("life", life)
                    .float("dpr", dpr);
                if let Some(shader) = effect.make_shader(uniforms.data(), &[], None) {
                    let mut paint = Paint::default();
                    paint.set_shader(shader);
                    let reach = BOWL * scale + SHADOW;
                    let area = Rect::new(self.x - reach, self.y - reach, self.x + reach, self.y + reach);
                    canvas.draw_rect(area, &paint);
                }
            }
            let Some(effect) = &effects.glass else {
                return;
            };
            // Glass goes as it came: it bends, frosts and shines less until there is none.
            let [r, g, b] = self.tint;
            let look = FieldLook {
                material: GlassMaterial {
                    tint: rgba(r, g, b, self.tinted.clamp(0.0, 1.0) * life),
                    blur: 11.0 * scale * life,
                    saturate: 1.0 + 0.5 * life,
                    bend: Some(1.5 * life),
                    rim_shine: 0.5 * life,
                    ..GlassMaterial::of(&GlassTokens::LIGHT, GlassVariant::Default, None)
                },
                depth: (BOWL * scale * 0.3).min(BEVEL),
                edge: 0.16 * life,
                rim_line: 1.0,
                light: (0.0, 0.0, 0.0),
                reach: 1.0,
                over_desktop: self.over_desktop,
            };
            paint_field_glass(canvas, size, effect, &look, |builder| {
                let mut set = |name: &str, values: &[f32]| builder.set_uniform_float(name, values).ok();
                set("bowl", &bowl)?;
                set("axis", &self.axis)?;
                set("rounded", &[rounded]).map(|_| ())
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bowl_can_be_drawn() {
        let effects = compile();
        assert!(effects.glass.is_some() && effects.shadow.is_some());
    }
}
