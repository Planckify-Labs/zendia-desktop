/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The material itself, as SwiftUI's `glassEffect` and glisse's `Glass`: a surface that bends, frosts and lights what's
//! behind it, in the shape its corner radius gives it.
//!
//! Over a [`GlassBackdrop`] with a picture the glass draws its whole face from the picture's pixels (optics.rs), as
//! glisse does in every browser. Over anything else it filters what was drawn behind it with the same lens, as
//! glisse does in Chromium: frosted, bent at the rim, brightened and saturated, then tinted. Either way its rim is
//! painted over it, lit from the top left.

use std::cell::RefCell;

use freya::prelude::*;
use skia_safe::canvas::SaveLayerRec;
use skia_safe::runtime_effect::RuntimeShaderBuilder;
use skia_safe::{Canvas, ImageFilter, Paint, Rect as SkRect, image_filters};

use super::adapt::{Adaptation, SMALL_GLASS, TrackExtremes, use_adaptation_after};
use super::appearance::{GlassAppearance, use_glass_appearance};
use super::corners::{ContainerCorner, Corners, use_container_corner, use_provide_glass_corners};
use super::filters::{self, FitInput, LensOver, Placed};
use super::geometry::Shape;
use super::maps::{GLASS, along_rim_map, depth_of, rim_map};
use super::optics::{OpticLayer, Optics, draw_optics};
use super::picture::{GlassBackdrop, GlassPicture, try_use_glass_backdrop};
use super::press::{PressState, use_press};
use super::skia::{SharedShader, cached_image, draw_stretched, image_from_rgba};
use super::spring::{Transition, use_transition};
use super::tokens::{GlassTokens, Rgba, TRANSPARENT, rgb, use_glass_tokens, use_provide_glass_tokens};

/// How the light catches a rim.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RimLit {
    /// iOS's: a line at the very edge, brightest along the sides facing the light, over the glass's edge line.
    Edge { edge: Rgba },
    /// macOS's field glass: lit along the top and bottom, with a soft glow inside.
    Along,
}

/// Everything glass reads off its CSS in glisse, resolved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassMaterial {
    /// The glass's background colour, which tints it.
    pub tint: Rgba,
    /// `--lg-blur`: how far it frosts, px.
    pub blur: f32,
    /// `--lg-gain` and `--lg-saturate` (or `--lg-filter`'s `brightness()` and `saturate()`).
    pub gain: f32,
    pub saturate: f32,
    /// `--lg-glass-depth`: the bevel's width as a share of half the shorter side; `None` is the glass's own.
    pub depth: Option<f32>,
    /// `--lg-glass-bend`: how far the rim reaches, as a share of the bevel's width.
    pub bend: Option<f32>,
    /// `--lg-glass-dispersion`.
    pub dispersion: Option<f32>,
    /// `--lg-glass-zoom`.
    pub zoom: f32,
    /// `--lg-rim-shine`.
    pub rim_shine: f32,
    pub rim_lit: RimLit,
    /// The page's `--lg-lens-shine`, which says whether the page is light (below 0) or dark.
    pub lens_shine: f32,
    /// Whether it bends at all (`data-glisse-refraction`).
    pub refraction: bool,
    /// How far it has materialized, 0 (not there) to 1: its bevel, bend, frost, tint and rim come in together, so it
    /// appears by bending light in rather than by fading.
    pub presence: f32,
}

/// Apple's two glasses, as SwiftUI names them, and the one every control is made of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GlassVariant {
    /// The glass the controls are made of.
    #[default]
    Default,
    /// Frosts what's behind it, so anything reads on it.
    Regular,
    /// Lets what's behind it through, bent at the rim but hardly softened.
    Clear,
}

impl GlassMaterial {
    /// `.lg-glass` with a variant and an optional tint, in a theme.
    pub fn of(tokens: &GlassTokens, variant: GlassVariant, tint: Option<Rgba>) -> Self {
        let blur = match variant {
            GlassVariant::Default => 3.0,
            GlassVariant::Regular => 16.0,
            GlassVariant::Clear => 0.5,
        };
        let colour = match (tint, variant) {
            // As SwiftUI's tinted glass: nearly the colour itself on regular glass, more of what's behind on clear.
            (Some(tint), GlassVariant::Clear) => tint.mix(0.70, TRANSPARENT),
            (Some(tint), _) => tint.mix(0.86, TRANSPARENT),
            (None, GlassVariant::Clear) => tokens.glass_clear,
            (None, _) => tokens.glass,
        };
        Self {
            tint: colour,
            blur,
            gain: 1.0,
            saturate: 1.5,
            depth: None,
            bend: None,
            dispersion: None,
            zoom: 1.0,
            rim_shine: tokens.rim_shine,
            rim_lit: RimLit::Edge { edge: tokens.edge },
            lens_shine: tokens.lens_shine,
            refraction: true,
            presence: 1.0,
        }
    }

    /// A field's glass (an input's, a tab bar's): its tint, saturation, gain, and a rim lit along the top and bottom.
    pub fn field(tokens: &GlassTokens) -> Self {
        Self {
            tint: tokens.field_glass,
            saturate: tokens.field_saturate,
            gain: tokens.field_gain,
            rim_shine: tokens.field_shine,
            rim_lit: RimLit::Along,
            ..Self::of(tokens, GlassVariant::Default, None)
        }
    }

    /// The person's settings (see [`GlassAppearance`]): more tint and frost along the transparency slider and with
    /// Reduce Transparency, Clear glass made Regular when transparency is reduced, a brighter rim for separation (as
    /// macOS 27), and a window out of focus receding: flatter, less lit. `optical` glass (a lens, a loupe) is for
    /// seeing through and keeps its clarity.
    pub fn with_appearance(
        mut self,
        appearance: &GlassAppearance,
        tokens: &GlassTokens,
        variant: GlassVariant,
        optical: bool,
    ) -> Self {
        if !appearance.window_focused {
            self.rim_shine *= 0.5;
            self.saturate = 1.0 + (self.saturate - 1.0) * 0.4;
        }
        if optical {
            return self;
        }
        let t = appearance.effective_tinting();
        let clear = variant == GlassVariant::Clear;
        if clear && appearance.reduces_transparency() {
            // Clear isn't offered when transparency is reduced: it becomes the frosted glass.
            self.tint = tokens.glass;
            self.blur = 16.0;
        }
        if clear && !appearance.reduces_transparency() {
            // Clear stays mostly clear: it's only used over media, under its dimming layer.
            self.tint.a += (0.4f32.max(self.tint.a) - self.tint.a) * t * 0.6;
            self.blur += (6.0 - self.blur).max(0.0) * t;
        } else {
            self.tint.a += (0.9f32.max(self.tint.a) - self.tint.a) * t;
            self.blur += (20.0 - self.blur).max(0.0) * t;
        }
        let blur_scale = appearance.blur_scale.clamp(0.0, 2.0);
        if (blur_scale - 1.0).abs() > f32::EPSILON {
            self.blur = (self.blur * blur_scale).clamp(0.0, 48.0);
        }
        if appearance.reduces_transparency() {
            self.tint.a = self.tint.a.max(0.92);
            self.blur = self.blur.max(24.0);
        }
        if appearance.increase_contrast {
            self.saturate = 1.0;
            self.gain = 1.0;
        } else if appearance.adaptive {
            // macOS 27's brighter specular highlights (with its darkened edge, part of adaptive glass; without
            // adaptivity the material is glisse's own).
            self.rim_shine = (self.rim_shine * 1.4).min(1.0);
        }
        if !appearance.window_focused {
            self.tint.a = (self.tint.a + 0.08).min(1.0);
        }
        self
    }

    /// What's behind it: over busy content (text, detailed pictures) it frosts and tints a little more, so what's on it
    /// stays legible while as much of the content as possible still shows.
    /// How opaque the tint gets over content of the other lightness: enough to keep text legible, not so much that the
    /// glass turns into a solid card. Dark glass needs more, as white text on grey has less contrast than black text on
    /// a grey as far from white.
    fn thickest(&self) -> f32 {
        let thick = if self.lens_shine < 0.0 { 0.66 } else { 0.76 };
        self.tint.a.max(thick)
    }

    pub fn adapted(mut self, adaptation: &Adaptation) -> Self {
        if !adaptation.active {
            return self;
        }
        let busy = adaptation.busy.clamp(0.0, 1.0);
        self.tint.a += (1.0 - self.tint.a) * 0.22 * busy;
        self.blur += 4.0 * busy;
        if !adaptation.flips {
            // Glass that keeps its light or dark over content of the other (a light menu over a dark page): its
            // tint thickens so what's on it keeps its contrast, Apple's "tint and dynamic range shift" for large glass.
            // One bright part is enough, as a dark menu half over a video has to read on the white page beside it too.
            let glass_light = self.lens_shine < 0.0;
            let against = if glass_light {
                1.0 - adaptation.darkest
            } else {
                adaptation.lightest
            };
            let t = ((against - 0.45) / 0.4).clamp(0.0, 1.0);
            let t = t * t * (3.0 - 2.0 * t);
            self.tint.a += (self.thickest() - self.tint.a) * t;
        }
        self
    }
}

/// Clear glass's dimming layer over bright content: Apple's 35% black.
pub const CLEAR_DIMMING: f32 = 0.35;

/// How much of its dimming layer Clear glass needs over content this light: none over dark content, all of it over
/// bright content.
pub fn clear_dimming(light: f32) -> f32 {
    // White glyphs lose contrast quickly: the dimming is all there by middle grey.
    let t = ((light - 0.25) / (0.5 - 0.25)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Drawing pixels to the logical px for glass's maps and shader: glisse's `min(devicePixelRatio, 2)`.
pub fn density(scale_factor: f64) -> f32 {
    (scale_factor as f32).clamp(1.0, 2.0)
}

const RIM_SKSL: &str = r#"
uniform float2 drawn;
uniform float2 shape;
uniform float4 radii;
uniform float curve;
uniform float shine;
uniform float density;
uniform float4 edge_color;
uniform float mode;
uniform float opacity;

void edge_of(float2 p, float2 half_size, float r, float e, out float dist, out float2 norm) {
  float2 q = abs(p) - half_size + r;
  if (q.x > 0.0 && q.y > 0.0) {
    if (e == 2.0 || r <= 0.0) {
      float len = length(q);
      dist = len - r;
      norm = q / len;
    } else {
      float m = max(q.x, q.y);
      float2 u = q / m;
      float level = m * pow(pow(u.x, e) + pow(u.y, e), 1.0 / e);
      float2 n = pow(u, float2(e - 1.0));
      float len = length(n);
      float slope = len / pow(level / m, e - 1.0);
      float d = r - level;
      float eased = d > 0.0 ? slope + ((1.0 - slope) * d) / r : slope;
      dist = -min(r, d / eased);
      norm = n / len;
    }
  } else if (q.x > q.y) {
    dist = q.x - r;
    norm = float2(1.0, 0.0);
  } else {
    dist = q.y - r;
    norm = float2(0.0, 1.0);
  }
}

half4 main(float2 coord) {
  float2 half_size = shape * 0.5;
  float2 p = coord * (shape / max(drawn, float2(1e-3))) - half_size;
  float most = min(half_size.x, half_size.y);
  float r = p.x < 0.0
    ? (p.y < 0.0 ? radii.x : radii.w)
    : (p.y < 0.0 ? radii.y : radii.z);
  r = clamp(r, 0.0, most);

  float dist;
  float2 norm;
  edge_of(p, half_size, r, curve, dist, norm);
  float depth = -dist;
  float half_px = 0.5 / density;

  if (mode < 0.5) {
    // RimLit::Edge
    if (depth < -half_px || depth > 2.44) {
      return half4(0.0);
    }
    float nx = sign(p.x) * norm.x;
    float ny = sign(p.y) * norm.y;
    float facing = abs(nx + ny);
    float along = max(depth, 0.0) / (1.22 * sqrt(max(facing, 1.0)));
    float cover = clamp((depth + half_px) * density, 0.0, 1.0);
    float lined = clamp((min(0.5, depth + half_px) - max(depth - half_px, 0.0)) * density, 0.0, 1.0);
    float light = along < 1.0
      ? shine * pow(min(facing, 1.0), 1.5) * (1.0 - pow(along, 1.5)) * cover
      : 0.0;
    float line = edge_color.a * lined * (1.0 - light);
    float alpha = light + line;
    if (alpha <= 0.0) {
      return half4(0.0);
    }
    float3 rgb = float3(light) + edge_color.rgb * line;
    return half4(float4(rgb, alpha) * opacity);
  } else {
    // RimLit::Along
    if (depth < -half_px || depth > 7.0) {
      return half4(0.0);
    }
    float facing = norm.y;
    if (facing <= 0.0) {
      return half4(0.0);
    }
    float inside = max(depth, 0.0);
    float along = inside / 1.22;
    float line = along < 1.0 ? 1.0 - pow(along, 1.5) : 0.0;
    float glow = 0.31 * exp(-inside / 2.1) * (1.0 - inside / 7.0);
    float alpha = shine * (facing * facing * facing) * max(line, glow) * clamp((depth + half_px) * density, 0.0, 1.0);
    if (alpha <= 0.0) {
      return half4(0.0);
    }
    float a = alpha * opacity;
    return half4(a, a, a, a);
  }
}
"#;

const BEZEL_LENS_SKSL: &str = r#"
uniform shader content;
uniform float2 drawn;
uniform float2 shape;
uniform float4 radii;
uniform float curve;
uniform float depth;
uniform float reach;
uniform float dispersion;
uniform float bezel_inv_max;
uniform float band;
uniform float ring_only;
uniform float rim_soft;
uniform float finish_gain;
uniform float finish_sat;

float squarer_dist(float2 q, float r, float e) {
  float m = max(q.x, q.y);
  float2 u = q / m;
  float level = m * pow(pow(u.x, e) + pow(u.y, e), 1.0 / e);
  float2 n = pow(u, float2(e - 1.0));
  float len = length(n);
  float slope = len / pow(level / m, e - 1.0);
  float d = r - level;
  float eased = d > 0.0 ? slope + ((1.0 - slope) * d) / r : slope;
  return -min(r, d / eased);
}

float box_dist(float2 p, float2 half_size, float r, float e) {
  float2 q = abs(p) - half_size + r;
  if (q.x > 0.0 && q.y > 0.0) {
    if (e == 2.0 || r <= 0.0) {
      return length(q) - r;
    }
    return squarer_dist(q, r, e);
  }
  return max(q.x, q.y) - r;
}

float bezel_amount(float t_in) {
  float t = max(0.004, clamp(t_in, 0.0, 1.0));
  float omt = 1.0 - t;
  float omt2 = omt * omt;
  float surface = pow(max(1.0 - omt2 * omt2, 1e-6), 0.25);
  float incident = atan((omt2 * omt) / (surface * surface * surface));
  float refracted = asin(clamp(sin(incident) / 1.5, -1.0, 1.0));
  return clamp(tan(incident - refracted) * (0.6 + surface) * bezel_inv_max, 0.0, 1.0);
}

// Inline 2-tap diagonal bilinear softening when `rim_soft > 0` (large-glass bevel ring), eliminating an entire
// full-backdrop offscreen Gaussian blur pass while keeping rim texture bandwidth at 2x instead of 4x.
half4 sample_backdrop(float2 p) {
  if (rim_soft <= 0.05) {
    return content.eval(p);
  }
  float o = rim_soft * 0.65;
  return 0.5 * (
    content.eval(p + float2(-o, -o)) +
    content.eval(p + float2( o,  o))
  );
}

// Inline CSS `brightness(finish_gain) saturate(finish_sat)` on premultiplied RGBA so small glass avoids
// trailing color-filter render passes completely.
half4 apply_finish(half4 c) {
  if (abs(finish_gain - 1.0) <= 1e-4 && abs(finish_sat - 1.0) <= 1e-4) {
    return c;
  }
  half a = c.a;
  if (a <= 1e-4) {
    return c;
  }
  half3 rgb = clamp((c.rgb / a) * half(finish_gain), half3(0.0), half3(1.0));
  half s = half(finish_sat);
  half lum = dot(rgb, half3(0.213, 0.715, 0.072));
  rgb = clamp(mix(half3(lum), rgb, s), half3(0.0), half3(1.0));
  return half4(rgb * a, a);
}

half4 main(float2 coord) {
  float2 half_size = shape * 0.5;
  float2 p = coord * (shape / max(drawn, float2(1e-3))) - half_size;
  float most = min(half_size.x, half_size.y);
  float r = p.x < 0.0
    ? (p.y < 0.0 ? radii.x : radii.w)
    : (p.y < 0.0 ? radii.y : radii.z);
  r = clamp(r, 0.0, most);
  float edge = box_dist(p, half_size, r, curve);
  float depth_in = -edge;

  if (ring_only > 0.5 && depth_in >= band * 1.15) {
    return half4(0.0);
  }
  if (edge >= 0.0 || depth <= 0.0 || depth_in >= depth) {
    if (ring_only > 0.5) {
      float mask = 1.0 - smoothstep(band * 0.35, band * 1.15, max(depth_in, 0.0));
      if (mask <= 0.0) {
        return half4(0.0);
      }
      return sample_backdrop(coord) * half(mask);
    }
    return apply_finish(sample_backdrop(coord));
  }

  float round_r = clamp(max(r, depth), 0.0, most);
  float2 q = abs(p) - half_size + round_r;
  float2 dir = float2(0.0);
  if (q.x > 0.0 && q.y > 0.0) {
    float2 towards = curve == 2.0 ? q : pow(q / max(q.x, q.y), float2(curve - 1.0));
    dir = sign(p) * normalize(towards);
  } else if (q.x > q.y) {
    dir = float2(sign(p.x), 0.0);
  } else {
    dir = float2(0.0, sign(p.y));
  }

  float falloff = bezel_amount(depth_in / depth);
  float bend_mask = clamp(min(falloff * 20.0, depth_in), 0.0, 1.0);
  float2 delta = dir * (0.5 * reach * falloff);
  half4 bent;
  if (dispersion <= 0.001) {
    bent = sample_backdrop(coord - delta);
  } else {
    half4 r_s = sample_backdrop(coord - delta * (1.0 + 0.2 * dispersion));
    half4 g_s = sample_backdrop(coord - delta * (1.0 + 0.1 * dispersion));
    half4 b_s = sample_backdrop(coord - delta);
    bent = half4(r_s.r, g_s.g, b_s.b, (r_s.a + g_s.a + b_s.a) / 3.0);
  }
  if (bend_mask < 1.0) {
    bent = mix(sample_backdrop(coord), bent, half(bend_mask));
  }
  if (ring_only > 0.5) {
    float mask = 1.0 - smoothstep(band * 0.35, band * 1.15, depth_in);
    return bent * half(mask);
  }
  return apply_finish(bent);
}
"#;

static RIM_SHADER: SharedShader = SharedShader::new("rim", || RIM_SKSL.to_owned());
static BEZEL_LENS_SHADER: SharedShader = SharedShader::new("bezel lens", || BEZEL_LENS_SKSL.to_owned());

thread_local! {
    static BACKDROP_FILTERS: RefCell<Vec<(BackdropFilterKey, Option<ImageFilter>)>> = const { RefCell::new(Vec::new()) };
}

const BACKDROP_FILTERS_KEPT: usize = 48;

/// Compiles the core shaders of Liquid Glass on a thread of its own while the browser starts, so that neither the
/// first frame nor the first menu waits for that. Rarely used shaders (`bowl`, `optics`) stay lazy.
pub fn prewarm_shaders() {
    let _ = std::thread::Builder::new()
        .name("zendia-shader-prewarm".to_owned())
        .spawn(|| {
            let _ = RIM_SHADER.effect();
            let _ = BEZEL_LENS_SHADER.effect();
            super::group::prewarm_shader();
            super::scroll_edge::prewarm_shader();
            let _ = bezel_inv_max();
        });
}

/// Drops cached backdrop filter graphs (keeping compiled runtime shaders) when the window goes idle or loses focus.
pub fn purge_caches() {
    BACKDROP_FILTERS.with(|filters| {
        let mut list = filters.borrow_mut();
        list.clear();
        list.shrink_to_fit();
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BackdropFilterKey {
    shape_w: u32,
    shape_h: u32,
    radii: [u32; 4],
    exponent: u32,
    drawn_w: u32,
    drawn_h: u32,
    blur: u32,
    gain: u32,
    saturate: u32,
    bend: Option<u32>,
    dispersion: Option<u32>,
    lens_shine_pos: bool,
    refraction: bool,
    presence: u32,
    density: u32,
}

fn bezel_inv_max() -> f32 {
    static INV_MAX: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *INV_MAX.get_or_init(|| {
        let mut most = 0.0f64;
        for i in 0..256 {
            let t = 0.004f64.max(i as f64 / 255.0);
            let surface = (1.0 - (1.0 - t).powi(4)).powf(0.25);
            let incident = ((1.0 - t).powi(3) / surface.powi(3)).atan();
            let refracted = (incident.sin() / 1.5).asin();
            most = most.max((incident - refracted).tan() * (0.6 + surface));
        }
        if most > 0.0 { (1.0 / most) as f32 } else { 1.0 }
    })
}

/// Paints the rim directly on the GPU via an analytical SkSL shader, eliminating multi-megabyte CPU RGBA bitmap
/// allocations and GPU texture uploads on window resize and dynamic panel height changes. Falls back to [`rim_image`]
/// if the runtime shader is unavailable.
pub fn paint_rim(
    canvas: &Canvas,
    shape: &Shape,
    drawn: (f32, f32),
    shine: f32,
    lit: RimLit,
    opacity: f32,
    scale_factor: f64,
) {
    let opacity = opacity.clamp(0.0, 1.0);
    if opacity <= 0.0 || shape.width <= 0.0 || shape.height <= 0.0 || drawn.0 <= 0.0 || drawn.1 <= 0.0 {
        return;
    }
    let shine = shine.clamp(0.0, 1.0);
    let (mode, edge_unit) = match lit {
        RimLit::Edge { edge } => {
            if shine <= 0.0 && edge.a <= 0.0 {
                return;
            }
            (0.0f32, edge.unit())
        }
        RimLit::Along => {
            if shine <= 0.0 {
                return;
            }
            (1.0f32, [0.0; 4])
        }
    };
    let density = (scale_factor as f32).clamp(1.0, 3.0);
    if let Some(effect) = RIM_SHADER.effect().cloned() {
        let mut uniforms = super::skia::Uniforms::new(&effect);
        uniforms
            .floats("drawn", &[drawn.0, drawn.1])
            .floats("shape", &[shape.width, shape.height])
            .floats("radii", &shape.radii)
            .float("curve", shape.exponent)
            .float("shine", shine)
            .float("density", density)
            .floats("edge_color", &edge_unit)
            .float("mode", mode)
            .float("opacity", opacity);
        if let Some(shader) = effect.make_shader(uniforms.data(), &[], None) {
            let mut paint = Paint::default();
            paint.set_anti_alias(true);
            paint.set_shader(shader);
            // For large shapes (such as the full window rim or wide panels), draw only the 4 non-overlapping edge
            // strips where depth <= rim band so the fragment shader never runs on the transparent interior.
            let band = if mode < 0.5 {
                2.5 + 1.0 / density
            } else {
                7.0 + 1.0 / density
            };
            let max_corner = shape
                .radii
                .into_iter()
                .fold(shape.radius, f32::max)
                .clamp(0.0, shape.shorter() * 0.5);
            let inset_shape = max_corner.max(band) + 1.0;
            let inset_x = (inset_shape * (drawn.0 / shape.width.max(1e-3))).ceil();
            let inset_y = (inset_shape * (drawn.1 / shape.height.max(1e-3))).ceil();
            if drawn.0 > 2.0 * inset_x + 4.0 && drawn.1 > 2.0 * inset_y + 4.0 {
                let mid_h = drawn.1 - 2.0 * inset_y;
                canvas.draw_rect(SkRect::from_xywh(0.0, 0.0, drawn.0, inset_y), &paint);
                canvas.draw_rect(SkRect::from_xywh(0.0, drawn.1 - inset_y, drawn.0, inset_y), &paint);
                if mode < 0.5 {
                    canvas.draw_rect(SkRect::from_xywh(0.0, inset_y, inset_x, mid_h), &paint);
                    canvas.draw_rect(SkRect::from_xywh(drawn.0 - inset_x, inset_y, inset_x, mid_h), &paint);
                }
            } else {
                canvas.draw_rect(SkRect::from_wh(drawn.0, drawn.1), &paint);
            }
            return;
        }
    }
    if let Some(rim) = rim_image(shape, shine, lit, scale_factor) {
        draw_stretched(canvas, &rim, SkRect::from_wh(drawn.0, drawn.1), opacity);
    }
}

/// The rim's picture for a shape, drawn once and kept (glisse's `rimPicture`).
pub fn rim_image(shape: &Shape, shine: f32, lit: RimLit, scale_factor: f64) -> Option<skia_safe::Image> {
    // Rims are drawn at up to 3x, as glisse draws them.
    let density = scale_factor.clamp(1.0, 3.0);
    let shine = shine.clamp(0.0, 1.0) as f64;
    match lit {
        RimLit::Edge { edge } => {
            let key = format!("rim|{}|{}|{:?}|{}", shape.key(), shine, edge, density);
            cached_image(&key, || {
                image_from_rgba(&rim_map(
                    shape,
                    shine,
                    density,
                    [edge.r as f64, edge.g as f64, edge.b as f64, edge.a as f64],
                ))
            })
        }
        RimLit::Along => {
            let key = format!("rim-along|{}|{}|{}", shape.key(), shine, density);
            cached_image(&key, || image_from_rgba(&along_rim_map(shape, shine, density)))
        }
    }
}

/// Where a drawing is on screen: its box in device pixels, past every scale on it, and the window's scale factor.
#[derive(Clone, Copy, Debug)]
pub struct Visual {
    pub device: SkRect,
    pub scale_factor: f32,
}

impl Visual {
    /// The box the canvas's local `width` by `height` px cover on screen.
    pub fn of(canvas: &Canvas, width: f32, height: f32, scale_factor: f64) -> Self {
        let matrix = canvas.local_to_device_as_3x3();
        let (device, _) = matrix.map_rect(SkRect::from_wh(width, height));
        Self {
            device,
            scale_factor: scale_factor as f32,
        }
    }

    /// Its size as drawn, in logical px.
    pub fn size(&self) -> (f32, f32) {
        (
            self.device.width() / self.scale_factor,
            self.device.height() / self.scale_factor,
        )
    }

    /// Sets the canvas to draw in logical px from the drawing's top left as it stands on screen, unscaled by any
    /// effect: as glisse's canvas, sized to the glass's bounding box. Restore with the returned count.
    pub fn enter(&self, canvas: &Canvas) -> usize {
        let count = canvas.save();
        canvas.reset_matrix();
        canvas.translate((self.device.left, self.device.top));
        canvas.scale((self.scale_factor, self.scale_factor));
        count
    }

    /// A device-pixel rect, in logical px from the drawing's top left.
    pub fn local(&self, device: SkRect) -> SkRect {
        SkRect::from_xywh(
            (device.left - self.device.left) / self.scale_factor,
            (device.top - self.device.top) / self.scale_factor,
            device.width() / self.scale_factor,
            device.height() / self.scale_factor,
        )
    }
}

/// Glass's optics read off its material (glisse's optics `read()`, with no `tune`).
pub fn optics_for(shape: &Shape, drawn: (f32, f32), material: &GlassMaterial, density: f32) -> Optics {
    let own = depth_of(shape, &GLASS) as f32;
    let presence = material.presence.clamp(0.0, 1.0);
    let depth = match material.depth {
        Some(share) => share.clamp(0.0, 1.0) * shape.shorter() / 2.0,
        None => own,
    } * presence;
    let strength = material.bend.unwrap_or(GLASS.strength as f32);
    let reach = strength * own;
    let bend = (reach / own.max(0.001)) * depth * 0.5 * bending_in(presence);
    Optics {
        shape: *shape,
        drawn,
        depth,
        bend,
        dispersion: material.dispersion.unwrap_or(GLASS.dispersion as f32).max(0.0),
        blur: material.blur * presence,
        zoom: 1.0 + (material.zoom.clamp(0.25, 8.0) - 1.0) * presence,
        saturation: 1.0 + (material.saturate - 1.0) * presence,
        gain: 1.0 + (material.gain - 1.0) * presence,
        rim: 0.0,
        tint: material.tint.fade(presence).unit(),
        layers: Vec::new(),
        density,
        field: None,
    }
}

/// While glass materializes its rim bends a little harder than at rest, then settles: light is bent in.
fn bending_in(presence: f32) -> f32 {
    if presence >= 1.0 {
        1.0
    } else {
        1.0 + 0.8 * (1.0 - presence)
    }
}

/// What glass needs drawn under it: the picture it stands over, and where (logical px from its top left as drawn).
pub fn backdrop_under(
    backdrop: Option<&GlassBackdrop>,
    visual: &Visual,
) -> Option<(std::rc::Rc<GlassPicture>, SkRect)> {
    let (picture, placed) = backdrop?.placed()?;
    Some((picture, visual.local(placed)))
}

// Glass above this area, in px, frosts what's behind it and keeps its painted rim, but doesn't bend. glisse stops at
// 80,000 px² to spare browsers; on Skia the bend is one displacement over a map drawn once per shape, and its bevel is
// capped at 36px, so a menu, a panel or the URL bar bends at its rim as small glass does. Only a whole window doesn't.
const VAST: f32 = 2_500_000.0;

/// Draws glass of `shape` (its own size) on the canvas, which is set at its top left and clipped to it, as it stands
/// on screen. Returns the box it was drawn in.
pub fn paint_glass(
    canvas: &Canvas,
    scale_factor: f64,
    shape: &Shape,
    material: &GlassMaterial,
    backdrop: Option<&GlassBackdrop>,
    layers: &[OpticLayer],
) -> Visual {
    let visual = Visual::of(canvas, shape.width, shape.height, scale_factor);
    if material.presence <= 0.0 {
        return visual;
    }
    let restore = visual.enter(canvas);
    let drawn = visual.size();
    let density = density(scale_factor);
    let mut whole = false;
    if let Some((picture, placed)) = backdrop_under(backdrop, &visual) {
        let mut optics = optics_for(shape, drawn, material, density);
        optics.layers = layers.to_vec();
        whole = draw_optics(canvas, &optics, Some((&picture, placed)));
    }
    if !whole {
        paint_backdrop_filtered(canvas, shape, drawn, material, density);
        // The glass's own background over its filtered backdrop.
        let mut tint = Paint::default();
        tint.set_anti_alias(true);
        tint.set_color(material.tint.fade(material.presence).sk());
        canvas.draw_rect(SkRect::from_wh(drawn.0, drawn.1), &tint);
    }
    paint_rim(
        canvas,
        shape,
        drawn,
        material.rim_shine,
        material.rim_lit,
        material.presence.min(1.0),
        scale_factor,
    );
    canvas.restore_to_count(restore);
    visual
}

/// Draws glass in any shape: what `draw` paints (in any colour, on a canvas set to the shape's own `size`, logical
/// px), at the canvas's origin, as it stands on screen. `key` names the shape and its size, to keep its field.
///
/// Over a picture the bevel follows the shape's outline, as a rounded box's follows its corners: it's `depth` (a
/// share of half the shape's thickest stroke, 0.6 by default as for a box) wide, and the rim catches the light at
/// `rim`. Over anything else the shape is only tinted: bending through an outline needs the picture's pixels.
#[allow(clippy::too_many_arguments)]
pub fn paint_shaped_glass(
    canvas: &Canvas,
    scale_factor: f64,
    key: &str,
    size: (f32, f32),
    draw: &dyn Fn(&Canvas),
    material: &GlassMaterial,
    backdrop: Option<&GlassBackdrop>,
    rim: f32,
) -> Visual {
    let visual = Visual::of(canvas, size.0, size.1, scale_factor);
    if material.presence <= 0.0 || size.0 <= 0.0 || size.1 <= 0.0 {
        return visual;
    }
    let restore = visual.enter(canvas);
    let drawn = visual.size();
    let density = density(scale_factor);
    let face = (
        (drawn.0 * density).round().max(1.0) as u32,
        (drawn.1 * density).round().max(1.0) as u32,
    );
    let mut whole = false;
    if let Some((picture, placed)) = backdrop_under(backdrop, &visual)
        && let Some(field) = super::field::shape_field(key, size, face, |canvas| draw(canvas))
    {
        let shape = Shape::new(size.0, size.1, 0.0);
        let mut optics = optics_for(&shape, drawn, material, density);
        // Face pixels to the shape's own px.
        let scale = (drawn.0.min(drawn.1) / size.0.min(size.1)) * density;
        let deepest = field.deepest / scale.max(1e-3);
        let presence = material.presence.clamp(0.0, 1.0);
        let share = material.depth.unwrap_or(2.0 * GLASS.depth as f32).clamp(0.0, 1.0);
        let depth = share * deepest * presence;
        let strength = material.bend.unwrap_or(GLASS.strength as f32);
        optics.depth = depth;
        optics.bend = strength * 0.5 * depth * bending_in(presence);
        optics.rim = rim * presence;
        optics.field = Some(field);
        whole = draw_optics(canvas, &optics, Some((&picture, placed)));
    }
    if !whole {
        // The shape, filled with the glass's tint.
        canvas.save_layer(&SaveLayerRec::default());
        canvas.scale((drawn.0 / size.0, drawn.1 / size.1));
        draw(canvas);
        let mut tint = Paint::default();
        tint.set_color(material.tint.fade(material.presence).sk());
        tint.set_blend_mode(skia_safe::BlendMode::SrcIn);
        canvas.draw_rect(SkRect::from_wh(size.0, size.1), &tint);
        canvas.restore();
    }
    canvas.restore_to_count(restore);
    visual
}

/// Builds a single-pass GPU runtime-shader bezel lens filter over `source`, eliminating CPU RGBA map generation and
/// multi-pass displacement filter graphs (and for large glass, softening the rim inline without an extra blur FBO).
#[allow(clippy::too_many_arguments)]
fn gpu_bezel_lens(
    shape: &Shape,
    drawn: (f32, f32),
    depth: f32,
    reach: f32,
    dispersion: f32,
    band: f32,
    ring_only: bool,
    rim_soft: f32,
    finish_gain: f32,
    finish_sat: f32,
    source: Option<ImageFilter>,
) -> Option<ImageFilter> {
    let effect = BEZEL_LENS_SHADER.effect().cloned()?;
    let mut builder = RuntimeShaderBuilder::new(effect);
    builder.set_uniform_float("drawn", &[drawn.0, drawn.1]).ok()?;
    builder.set_uniform_float("shape", &[shape.width, shape.height]).ok()?;
    builder.set_uniform_float("radii", &shape.radii).ok()?;
    builder.set_uniform_float("curve", &[shape.exponent]).ok()?;
    builder.set_uniform_float("depth", &[depth]).ok()?;
    builder.set_uniform_float("reach", &[reach]).ok()?;
    builder.set_uniform_float("dispersion", &[dispersion]).ok()?;
    builder.set_uniform_float("bezel_inv_max", &[bezel_inv_max()]).ok()?;
    builder.set_uniform_float("band", &[band]).ok()?;
    builder
        .set_uniform_float("ring_only", &[if ring_only { 1.0 } else { 0.0 }])
        .ok()?;
    builder.set_uniform_float("rim_soft", &[rim_soft]).ok()?;
    builder.set_uniform_float("finish_gain", &[finish_gain]).ok()?;
    builder.set_uniform_float("finish_sat", &[finish_sat]).ok()?;
    let sample_radius = (0.5 * reach * (1.0 + 0.2 * dispersion) + rim_soft).ceil().max(1.0);
    image_filters::runtime_shader_with_options(&builder, sample_radius, "content", source, false)
}

fn build_backdrop_filter(
    shape: &Shape,
    drawn: (f32, f32),
    material: &GlassMaterial,
    density: f32,
    presence: f32,
) -> Option<ImageFilter> {
    let bends = material.refraction && shape.width * shape.height <= VAST && presence > 0.0;
    let input = FitInput {
        page_shine: material.lens_shine,
        strength: material.bend,
        dispersion: material.dispersion,
        bends,
        density,
    };
    let blur = material.blur * presence;
    let frost = if blur > 0.0 {
        image_filters::blur((blur, blur), skia_safe::TileMode::Clamp, None, None)
    } else {
        None
    };
    let scale = drawn.0.min(drawn.1) / shape.shorter().max(0.001);
    let (raw_reach, dispersion) = filters::tuning(shape, &GLASS, &input);
    let reach = if bends {
        raw_reach * scale * presence * bending_in(presence)
    } else {
        0.0
    };
    let depth = depth_of(shape, &GLASS) as f32;
    let gain = 1.0 + (material.gain - 1.0) * presence;
    let saturate = 1.0 + (material.saturate - 1.0) * presence;
    let large = shape.shorter() > super::adapt::SMALL_GLASS && blur > 4.0;
    let (lens, finish_already_applied) = if reach > 0.0 {
        let band = depth.max(8.0);
        if large {
            if let Some(ring) = gpu_bezel_lens(
                shape,
                drawn,
                depth,
                reach,
                dispersion,
                band,
                true,
                1.2 * presence,
                1.0,
                1.0,
                None,
            ) {
                let region = SkRect::from_wh(drawn.0, drawn.1);
                (
                    image_filters::blend(skia_safe::BlendMode::SrcOver, frost.clone(), Some(ring), region),
                    false,
                )
            } else {
                let rim_blur =
                    image_filters::blur((1.2 * presence, 1.2 * presence), skia_safe::TileMode::Clamp, None, None);
                let fit = filters::fit(shape, &GLASS, &input);
                let rim = fit.as_ref().and_then(|fit| {
                    let placed = Placed {
                        x: 0.0,
                        y: 0.0,
                        width: drawn.0,
                        height: drawn.1,
                        reach,
                        dispersion: fit.dispersion,
                        blur: 0.0,
                        light: 1.0,
                    };
                    let graph = filters::build(&[LensOver { fit, placed }], drawn.0, drawn.1, false)?;
                    Some(compose(graph, rim_blur))
                });
                let merged = match (rim, rim_band_mask(shape, band, density)) {
                    (Some(rim), Some(mask)) => {
                        let region = SkRect::from_wh(drawn.0, drawn.1);
                        let mut matrix =
                            skia_safe::Matrix::scale((drawn.0 / mask.width() as f32, drawn.1 / mask.height() as f32));
                        matrix.pre_translate((0.0, 0.0));
                        let mask_filter = mask
                            .to_shader(
                                (skia_safe::TileMode::Clamp, skia_safe::TileMode::Clamp),
                                skia_safe::SamplingOptions::new(
                                    skia_safe::FilterMode::Linear,
                                    skia_safe::MipmapMode::None,
                                ),
                                &matrix,
                            )
                            .and_then(|shader| image_filters::shader(shader, region));
                        let ring = image_filters::blend(skia_safe::BlendMode::SrcIn, mask_filter, Some(rim), region);
                        image_filters::blend(skia_safe::BlendMode::SrcOver, frost.clone(), ring, region)
                    }
                    _ => frost.clone(),
                };
                (merged, false)
            }
        } else if let Some(bent) = gpu_bezel_lens(
            shape,
            drawn,
            depth,
            reach,
            dispersion,
            band,
            false,
            0.0,
            gain,
            saturate,
            frost.clone(),
        ) {
            (Some(bent), true)
        } else {
            let fit = filters::fit(shape, &GLASS, &input);
            let fallback = fit
                .as_ref()
                .and_then(|fit| {
                    let placed = Placed {
                        x: 0.0,
                        y: 0.0,
                        width: drawn.0,
                        height: drawn.1,
                        reach,
                        dispersion: fit.dispersion,
                        blur: 0.0,
                        light: 1.0,
                    };
                    let graph = filters::build(&[LensOver { fit, placed }], drawn.0, drawn.1, false)?;
                    Some(compose(graph, frost.clone()))
                })
                .or_else(|| frost.clone());
            (fallback, false)
        }
    } else {
        (frost, false)
    };
    if finish_already_applied {
        lens
    } else {
        filters::finish(gain, saturate, lens)
    }
}

/// Frosts, bends, brightens and saturates what was drawn behind the glass (Chromium's `backdrop-filter`), in the
/// glass's drawn box.
pub fn paint_backdrop_filtered(
    canvas: &Canvas,
    shape: &Shape,
    drawn: (f32, f32),
    material: &GlassMaterial,
    density: f32,
) {
    // Quantize animation-varying dimensions & presence so spring micro-steps reuse cached filter DAGs
    // without thrashing the cache while remaining visually indistinguishable at 60-240 Hz.
    let presence_step = (material.presence.clamp(0.0, 1.0) * 64.0).round() as u32;
    let q_presence = presence_step as f32 / 64.0;
    let q_half_px = |v: f32| (v.max(0.0) * 2.0).round() as u32;
    let key = BackdropFilterKey {
        shape_w: q_half_px(shape.width),
        shape_h: q_half_px(shape.height),
        radii: shape.radii.map(q_half_px),
        exponent: (shape.exponent * 100.0).round() as u32,
        drawn_w: q_half_px(drawn.0),
        drawn_h: q_half_px(drawn.1),
        blur: (material.blur * 4.0).round() as u32,
        gain: (material.gain * 100.0).round() as u32,
        saturate: (material.saturate * 100.0).round() as u32,
        bend: material.bend.map(|v| (v * 100.0).round() as u32),
        dispersion: material.dispersion.map(|v| (v * 100.0).round() as u32),
        lens_shine_pos: material.lens_shine > 0.0,
        refraction: material.refraction,
        presence: presence_step,
        density: (density * 100.0).round() as u32,
    };
    let filter = BACKDROP_FILTERS.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(pos) = cache.iter().position(|(k, _)| *k == key) {
            let entry = cache.remove(pos);
            let found = entry.1.clone();
            cache.push(entry);
            return Some(found);
        }
        None
    });
    let filter = match filter {
        Some(cached) => cached,
        None => {
            let built = build_backdrop_filter(shape, drawn, material, density, q_presence);
            BACKDROP_FILTERS.with(|cache| {
                let mut cache = cache.borrow_mut();
                cache.push((key, built.clone()));
                if cache.len() > BACKDROP_FILTERS_KEPT {
                    cache.remove(0);
                }
            });
            built
        }
    };
    let Some(filter) = filter else {
        return;
    };
    let bounds = SkRect::from_wh(drawn.0, drawn.1);
    // It takes the place of what it frosts. Laid over it, the sharp text of the window's own glass showed through, as
    // the window is see-through there and so is its frosted copy.
    let mut paint = Paint::default();
    paint.set_blend_mode(skia_safe::BlendMode::Src);
    let rec = SaveLayerRec::default().bounds(&bounds).paint(&paint).backdrop(&filter);
    canvas.save_layer(&rec);
    canvas.restore();
}

/// The rim band of large glass as an alpha image at the shape's own size (times `density`): opaque at the edge,
/// fading out `band` px in, where the frosted body takes over.
fn rim_band_mask(shape: &Shape, band: f32, density: f32) -> Option<skia_safe::Image> {
    let (width, height) = (shape.width, shape.height);
    if width < 2.0 || height < 2.0 {
        return None;
    }
    let key = format!("rimband|{}|{band:.1}|{density}", shape.key());
    cached_image(&key, || {
        let size = ((width * density).ceil() as i32, (height * density).ceil() as i32);
        let info = skia_safe::ImageInfo::new_a8(size);
        let mut surface = skia_safe::surfaces::raster(&info, None, None)?;
        let canvas = surface.canvas();
        canvas.scale((density, density));
        let most = width.min(height) / 2.0;
        let outer_radii = shape.radii.map(|r| {
            let v = r.min(most);
            skia_safe::Vector::new(v, v)
        });
        let mut paint = Paint::default();
        paint.set_anti_alias(true);
        canvas.draw_rrect(
            skia_safe::RRect::new_rect_radii(SkRect::from_wh(width, height), &outer_radii),
            &paint,
        );
        // The body, cut out with a soft edge so the bent rim fades into the frost.
        let inset = band * 0.75;
        let inner = SkRect::from_xywh(
            inset,
            inset,
            (width - 2.0 * inset).max(0.0),
            (height - 2.0 * inset).max(0.0),
        );
        let inner_radii = shape.radii.map(|r| {
            let v = (r.min(most) - inset).max(2.0);
            skia_safe::Vector::new(v, v)
        });
        let mut cut = Paint::default();
        cut.set_anti_alias(true);
        cut.set_blend_mode(skia_safe::BlendMode::DstOut);
        cut.set_mask_filter(skia_safe::MaskFilter::blur(
            skia_safe::BlurStyle::Normal,
            band * 0.3,
            false,
        ));
        canvas.draw_rrect(skia_safe::RRect::new_rect_radii(inner, &inner_radii), &cut);
        Some(surface.image_snapshot())
    })
}

/// `outer` reading what `inner` gives as its source.
fn compose(outer: ImageFilter, inner: Option<ImageFilter>) -> ImageFilter {
    match inner {
        Some(inner) => image_filters::compose(outer.clone(), inner).unwrap_or(outer),
        None => outer,
    }
}

/// glisse's `Glass`, made practical: a rect of glass over whatever is behind it, that adapts to it.
///
/// Size it with [`Glass::size`]; its corners come from [`Glass::corners`] (a capsule when left out; see
/// [`Corners`]) and [`Glass::corner_shape`]. Children are drawn on it, and read the glass's own colours: small glass
/// flips light and dark with what's behind it, and [`super::GlassText`] and [`super::GlassIcon`] flip with it.
#[derive(Clone, PartialEq)]
pub struct Glass {
    width: Size,
    height: Size,
    corners: Corners,
    corner_shape: f32,
    variant: GlassVariant,
    tint: Option<Rgba>,
    interactive: bool,
    adaptive: bool,
    optical: bool,
    shown: bool,
    material: Option<GlassMaterial>,
    tune: GlassTune,
    backdrop: Option<GlassBackdrop>,
    /// Frost what the window drew under it, not the picture behind the window: for glass laid over other glass (a
    /// submenu opened back over its menu), whose rows the picture does not hold and would show through sharp.
    frosts_ui: bool,
    scale: (f32, f32),
    padding: Gaps,
    press: Option<super::press::Press>,
    presence: f32,
    rests_at: f32,
    flips: bool,
    elevated: bool,
    drop_shadow: bool,
    clarity: f32,
    pops_in: bool,
    children: Vec<Element>,
    key: DiffKey,
}

/// Overrides of the glass's own settings, as glisse's custom properties set on it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GlassTune {
    pub depth: Option<f32>,
    pub bend: Option<f32>,
    pub dispersion: Option<f32>,
    pub zoom: Option<f32>,
    pub blur: Option<f32>,
    pub gain: Option<f32>,
    pub saturate: Option<f32>,
    pub tint: Option<Rgba>,
    pub rim_shine: Option<f32>,
}

impl GlassTune {
    pub fn apply(&self, mut material: GlassMaterial) -> GlassMaterial {
        if self.depth.is_some() {
            material.depth = self.depth;
        }
        if self.bend.is_some() {
            material.bend = self.bend;
        }
        if self.dispersion.is_some() {
            material.dispersion = self.dispersion;
        }
        if let Some(zoom) = self.zoom {
            material.zoom = zoom;
        }
        if let Some(blur) = self.blur {
            material.blur = blur;
        }
        if let Some(gain) = self.gain {
            material.gain = gain;
        }
        if let Some(saturate) = self.saturate {
            material.saturate = saturate;
        }
        if let Some(tint) = self.tint {
            material.tint = tint;
        }
        if let Some(shine) = self.rim_shine {
            material.rim_shine = shine;
        }
        material
    }
}

impl ChildrenExt for Glass {
    fn children_mut(&mut self) -> &mut Vec<Element> {
        &mut self.children
    }
}

impl KeyExt for Glass {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Default for Glass {
    fn default() -> Self {
        Self::new()
    }
}

impl Glass {
    pub fn new() -> Self {
        Self {
            width: Size::auto(),
            height: Size::auto(),
            corners: Corners::Capsule,
            corner_shape: 1.0,
            variant: GlassVariant::Default,
            tint: None,
            interactive: false,
            adaptive: true,
            optical: false,
            shown: true,
            material: None,
            tune: GlassTune::default(),
            backdrop: None,
            frosts_ui: false,
            scale: (1.0, 1.0),
            padding: Gaps::new_all(0.0),
            press: None,
            presence: 1.0,
            rests_at: 1.0,
            flips: true,
            elevated: false,
            drop_shadow: true,
            clarity: 1.0,
            pops_in: false,
            children: Vec::new(),
            key: DiffKey::None,
        }
    }

    /// A fixed size, px.
    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.width = Size::px(width);
        self.height = Size::px(height);
        self
    }

    pub fn width(mut self, width: Size) -> Self {
        self.width = width;
        self
    }

    pub fn height(mut self, height: Size) -> Self {
        self.height = height;
        self
    }

    /// A fixed corner radius, px.
    pub fn corner_radius(mut self, radius: f32) -> Self {
        self.corners = Corners::Fixed(radius);
        self
    }

    /// Its corners: fixed, a capsule (the default), or concentric with its container.
    pub fn corners(mut self, corners: Corners) -> Self {
        self.corners = corners;
        self
    }

    /// CSS's `corner-shape: superellipse(k)`: 1 round, 2 a squircle.
    pub fn corner_shape(mut self, k: f32) -> Self {
        self.corner_shape = k;
        self
    }

    pub fn variant(mut self, variant: GlassVariant) -> Self {
        self.variant = variant;
        self
    }

    /// Tinted glass. Tint only a primary action: when every element is tinted, nothing stands out.
    pub fn tint(mut self, tint: Rgba) -> Self {
        self.tint = Some(tint);
        self
    }

    /// Answers a press as a control's glass does: lit under the pointer, grown, and pulled after a drag.
    pub fn interactive(mut self, interactive: bool) -> Self {
        self.interactive = interactive;
        self
    }

    /// Whether it adapts to what's behind it (on by default; see [`super::adapt`]).
    pub fn adaptive(mut self, adaptive: bool) -> Self {
        self.adaptive = adaptive;
        self
    }

    /// Glass for seeing through (a lens, a loupe): it doesn't adapt, and the transparency settings leave it clear.
    pub fn optical(mut self, optical: bool) -> Self {
        self.optical = optical;
        self
    }

    /// Whether it's there. Glass that comes and goes materializes, bending light in and out, rather than fading (or
    /// fades, with Reduce Motion).
    pub fn shown(mut self, shown: bool) -> Self {
        self.shown = shown;
        self
    }

    /// Sets the whole material, in place of the variant's.
    pub fn material(mut self, material: GlassMaterial) -> Self {
        self.material = Some(material);
        self
    }

    pub fn tune(mut self, tune: GlassTune) -> Self {
        self.tune = tune;
        self
    }

    /// Frosts what the window drew under it (its backdrop filter) instead of the picture behind the window.
    pub fn frosts_ui(mut self, frosts_ui: bool) -> Self {
        self.frosts_ui = frosts_ui;
        self
    }

    /// The backdrop it stands over, in place of the nearest provided one.
    pub fn backdrop(mut self, backdrop: GlassBackdrop) -> Self {
        self.backdrop = Some(backdrop);
        self
    }

    /// Scales it about its middle, children and all, as a CSS `scale`.
    pub fn scale(mut self, x: f32, y: f32) -> Self {
        self.scale = (x, y);
        self
    }

    pub fn padding(mut self, padding: impl Into<Gaps>) -> Self {
        self.padding = padding.into();
        self
    }

    /// Whether small glass flips light and dark with what's behind it (the default). Turn it off for glass whose
    /// content is drawn in the theme's own colours rather than the glass's ([`super::GlassText`], [`super::GlassIcon`]):
    /// it keeps the theme's material, still adapting its frost and shadow.
    pub fn flips(mut self, flips: bool) -> Self {
        self.flips = flips;
        self
    }

    /// How much clearer than its variant's the glass is: its tint's opacity is scaled by this before the person's
    /// transparency setting applies, so a large surface can let more of what's behind it through, frosted.
    pub fn clarity(mut self, clarity: f32) -> Self {
        self.clarity = clarity.clamp(0.2, 1.0);
        self
    }

    /// Whether it pops in when it's mounted: it materializes as it grows from 90% on glass's opening spring, a little
    /// past full size and back (`MORPH_OPEN`), as a menu growing out of its button does; with Reduce Motion it only
    /// fades in. For floating glass that appears by being mounted.
    pub fn pops_in(mut self, pops_in: bool) -> Self {
        self.pops_in = pops_in;
        self
    }

    /// Glass that floats above everything else (a menu, a popover, a panel, a dialog): its shadow never falls below
    /// a floating surface's, so its edge still reads over a plain white page, where adaptive glass would otherwise
    /// let its shadow fade.
    pub fn elevated(mut self, elevated: bool) -> Self {
        self.elevated = elevated;
        self
    }

    /// Controls whether glass paints an outer drop shadow and darkened edge halo outside its bounds. Set to `false`
    /// for separated cards laid out inside clipped containers (such as scroll views) where outer shadows would clip.
    pub fn drop_shadow(mut self, drop_shadow: bool) -> Self {
        self.drop_shadow = drop_shadow;
        self
    }

    /// Answers a press its control owns (see [`super::press::use_press`]): the control takes the pointer and the
    /// glass flexes, grows and lights with it. For a control that lifts into glass only while it's pressed.
    pub fn pressed_by(mut self, press: super::press::Press) -> Self {
        self.press = Some(press);
        self.interactive = true;
        self
    }

    /// How far it's there, 0 to 1, on top of [`Glass::shown`] and the container's: for glass that comes and goes
    /// with something it follows, as a control's lifted glass follows its press.
    pub fn presence(mut self, presence: f32) -> Self {
        self.presence = presence.clamp(0.0, 1.0);
        self
    }

    /// The presence this glass has while nothing moves, for glass that never fully appears. It takes the light or dark
    /// look of what is behind it from then on, not while it is still arriving.
    pub fn rests_at(mut self, presence: f32) -> Self {
        self.rests_at = presence.clamp(0.0, 1.0);
        self
    }
}

/// How far the container glass stands in has materialized, 0 to 1: a popup, a menu or a sheet that comes and goes
/// provides it, so every piece of glass in it bends light in and out with it instead of fading (Freya draws an
/// element that fades into a layer of its own, where a backdrop filter would find nothing to frost).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassPresence(pub f32);

/// Provides how far the glass inside has materialized (see [`GlassPresence`]).
pub fn use_provide_glass_presence(presence: f32) {
    let presence = GlassPresence(presence.clamp(0.0, 1.0));
    let mut state = use_provide_context(|| State::create(presence));
    if *state.peek() != presence {
        state.set(presence);
    }
}

/// How far the nearest container that comes and goes has materialized; 1 when there's none.
pub fn use_inherited_presence() -> f32 {
    try_consume_context::<State<GlassPresence>>()
        .map(|state| state.read().0)
        .unwrap_or(1.0)
}

/// How a panel takes over from the glass that morphs into its shape (`kit::MorphPopup`). The panel is laid out from the
/// first frame of the morph on, and what's on it shows while the shape still grows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassLanding {
    /// Whether the panel's own glass shows. Before that the morphing shape is the glass.
    pub landed: bool,
    /// How much of what's on the glass shows.
    pub content: f32,
    /// What the morphing shape sees behind it, until the panel's glass has looked itself.
    pub seen: Option<super::adapt::Underneath>,
}

impl GlassLanding {
    const DONE: Self = Self {
        landed: true,
        content: 1.0,
        seen: None,
    };
}

/// Provides `landing` to the outermost glass inside; glass on that glass isn't part of the morph.
pub fn use_provide_glass_landing(landing: GlassLanding) {
    use_provide_context(|| InsideGlass(false));
    let mut state = use_provide_context(|| State::create(landing));
    if *state.peek() != landing {
        state.set(landing);
    }
}

fn use_landing() -> GlassLanding {
    match try_consume_context::<State<GlassLanding>>() {
        Some(state) if !use_inside_glass() => *state.read(),
        _ => GlassLanding::DONE,
    }
}

/// How far glass has materialized, 0 to 1: in over 0.38s, out over 0.26s.
fn use_presence(shown: bool) -> f32 {
    let mut presence: Transition = use_transition(if shown { 1.0 } else { 0.0 });
    let target = if shown { 1.0 } else { 0.0 };
    if presence.target() != target {
        if shown {
            presence.set(1.0, 0.38, [0.2, 0.8, 0.2, 1.0]);
        } else {
            presence.set(0.0, 0.26, [0.4, 0.0, 1.0, 1.0]);
        }
    }
    presence.value()
}

fn px_of(size: &Size) -> Option<f32> {
    match size {
        Size::Pixels(length) => Some(length.get()),
        _ => None,
    }
}

/// What glass draws around its edge.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Halo {
    /// Clear glass's local dimming, 0 to [`CLEAR_DIMMING`].
    dim: f32,
    /// The darkened edge's opacity (iOS and macOS 26.1 and later), separating glass from what's behind it.
    edge: f32,
}

/// The glass's shadow: iOS's, deeper for larger glass, rising over text and falling over a plain light page; fainter
/// in a window out of focus.
fn glass_shadow(
    tokens: &GlassTokens,
    adaptation: &Adaptation,
    shorter: f32,
    appearance: &GlassAppearance,
    presence: f32,
    elevated: bool,
) -> Option<Shadow> {
    let (alpha, y, blur) = if adaptation.active {
        let depth = ((shorter - 40.0) / 160.0).clamp(0.0, 1.0);
        let plain = ((adaptation.light - 0.7) / 0.2).clamp(0.0, 1.0) * (1.0 - adaptation.busy);
        let alpha = 0.07 * (1.0 + 1.6 * adaptation.busy) * (1.0 - 0.4 * plain) * (1.0 + 0.6 * depth);
        (alpha, 1.0 + 5.0 * depth, 3.0 + 21.0 * depth)
    } else {
        (tokens.drop.a, 1.0, 3.0)
    };
    // A floating surface keeps a floating surface's shadow: deeper in a dark theme, where shadows read less.
    let (alpha, y, blur) = if elevated {
        let least = if tokens.is_light() { 0.14 } else { 0.38 };
        (alpha.max(least), y.max(8.0), blur.max(28.0))
    } else {
        (alpha, y, blur)
    };
    let alpha = alpha * presence * if appearance.window_focused { 1.0 } else { 0.45 };
    (alpha > 0.002).then(|| {
        Shadow::new()
            .y(y)
            .blur(blur)
            .color(rgb(0.0, 0.0, 0.0).with_alpha(alpha.min(1.0)).color())
    })
}

/// The ink context of glass with this resting tint: its coat over anything at all, dark ink on light glass.
fn glass_ink(tint: Rgba, tokens: &GlassTokens, increase_contrast: bool) -> super::content::InkContext {
    let [r, g, b, a] = tint.unit();
    ink_over(
        super::ink::Backdrop::coat(&[super::ink::Rgb::new(r, g, b)], a),
        tokens,
        increase_contrast,
    )
}

fn ink_over(
    backdrop: super::ink::Backdrop,
    tokens: &GlassTokens,
    increase_contrast: bool,
) -> super::content::InkContext {
    let preferred = if tokens.is_light() {
        super::ink::Polarity::Dark
    } else {
        super::ink::Polarity::Light
    };
    super::content::InkContext::new(backdrop, preferred, increase_contrast)
}

impl Glass {
    /// What it is made of in a theme, before the person's settings and what's behind it.
    fn own_material(&self, tokens: &GlassTokens) -> GlassMaterial {
        let mut material = self
            .material
            .unwrap_or_else(|| GlassMaterial::of(tokens, self.variant, self.tint));
        material.tint.a *= self.clarity;
        self.tune.apply(material)
    }

    /// What it is made of before it has looked at what's behind it.
    pub fn resting_material(&self, tokens: &GlassTokens, appearance: &GlassAppearance) -> GlassMaterial {
        self.own_material(tokens)
            .with_appearance(appearance, tokens, self.variant, self.optical)
    }

    /// The ink of what stands on it, for glass that never flips. It allows for anything behind the glass, so it is the
    /// same before the glass has looked, and for a parent that builds what goes on the glass.
    pub fn steady_ink(&self, tokens: &GlassTokens, appearance: &GlassAppearance) -> super::content::InkContext {
        let material = self.resting_material(tokens, appearance);
        if !self.adaptive || self.optical || !appearance.adaptive {
            return glass_ink(material.tint, tokens, appearance.increase_contrast);
        }
        // Over content of the other lightness it is thicker, so that end never shows through a thin tint.
        let [r, g, b, thin] = material.tint.unit();
        let thick = material.thickest();
        let (over_black, over_white) = if tokens.is_light() {
            (thick, thin)
        } else {
            (thin, thick)
        };
        let tint = super::ink::Rgb::new(r, g, b);
        ink_over(
            super::ink::Backdrop::of(&[
                super::ink::BLACK.under(tint, over_black),
                super::ink::WHITE.under(tint, over_white),
            ]),
            tokens,
            appearance.increase_contrast,
        )
    }
}

impl Component for Glass {
    fn render(&self) -> impl IntoElement {
        let given = use_glass_tokens();
        let appearance = use_glass_appearance();
        let container = use_container_corner();
        let provided = try_use_glass_backdrop();
        let backdrop = if self.frosts_ui {
            None
        } else {
            self.backdrop.clone().or(provided)
        };
        let motion = !appearance.reduce_motion;
        let own_press = use_press(self.interactive && self.press.is_none(), motion);
        let owned = self.press.is_some();
        let press = self.press.unwrap_or(own_press);
        // Popping in: a spring from 0 to 1 started on mount, overshooting a little. Glass in a popup that comes and
        // goes already moves with it.
        let pops_in = self.pops_in && try_consume_context::<State<GlassPresence>>().is_none();
        let mut pop = super::spring::use_spring_spec(
            if pops_in { 0.0 } else { 1.0 },
            super::motion::tokens::MORPH_OPEN.motion(!motion),
        );
        if pops_in && pop.peek().target != 1.0 {
            pop.set(1.0, false, None);
        }
        let popped = pop.value();
        let presence = use_presence(self.shown) * use_inherited_presence() * self.presence * popped.clamp(0.0, 1.0);
        let landing = use_landing();
        let mut measured = use_state(|| (0.0f32, 0.0f32));

        let width = px_of(&self.width).unwrap_or(measured.read().0);
        let height = px_of(&self.height).unwrap_or(measured.read().1);
        let shorter = width.min(height);
        // Not yet measured, it's taken as small.
        let small = shorter <= SMALL_GLASS;
        let clear = self.variant == GlassVariant::Clear && !appearance.reduces_transparency();
        let flips = small && !clear && self.flips;
        // Only non-flipping, non-Clear glass reads an extreme, and only the one opposite its own scheme.
        let extremes = if flips || clear {
            TrackExtremes::None
        } else if given.is_light() {
            TrackExtremes::Darkest
        } else {
            TrackExtremes::Lightest
        };
        // Clear glass doesn't flip: what's on it is always bold and bright, over its dimming layer.
        let (probe, adaptation) = use_adaptation_after(
            landing.seen.filter(|_| !landing.landed),
            self.adaptive && !self.optical,
            flips,
            given.scheme,
            &appearance,
            extremes,
        );
        let mut tokens = adaptation.tokens(&given);
        // What's on Clear glass is always bold and bright, over its dimming layer.
        if clear && adaptation.active {
            tokens = GlassTokens::DARK;
        }
        if appearance.increase_contrast {
            tokens = tokens.contrasted();
        }

        let mut material = self.own_material(&tokens);
        // What's on the glass reads ink solved against its resting coat (InkSystem.md section 6), over anything at all
        // behind it; the press's tint is left out so a press doesn't re-solve every frame.
        super::content::use_provide_ink(super::ink::ink_enabled().then(|| {
            if !adaptation.flips && !clear {
                return self.steady_ink(&tokens, &appearance);
            }
            let resting = material
                .with_appearance(&appearance, &tokens, self.variant, self.optical)
                .adapted(&Adaptation {
                    flips: true,
                    ..adaptation
                })
                .tint;
            glass_ink(resting, &tokens, appearance.increase_contrast)
        }));
        // Glass frosting the window's own UI only frosts it: bent along the rim, that UI's text would read sharp there.
        if self.frosts_ui {
            material.refraction = false;
        }
        // Pressed, interactive glass takes the active glass at once, and lets it go over 200ms.
        if self.interactive && self.tint.is_none() && self.material.is_none() {
            let active = match self.variant {
                GlassVariant::Clear => tokens.glass_clear_active,
                _ => tokens.glass_active,
            };
            material.tint = active.mix(press.active(), material.tint);
        }
        material = material
            .with_appearance(&appearance, &tokens, self.variant, self.optical)
            // Clear glass dims instead of thickening (its content is always light).
            .adapted(&Adaptation {
                flips: adaptation.flips || clear,
                ..adaptation
            });
        let dim = if clear && adaptation.active {
            clear_dimming(adaptation.light)
        } else {
            0.0
        };
        if dim > 0.0 {
            material.tint = material.tint.over(rgb(0.0, 0.0, 0.0).with_alpha(CLEAR_DIMMING * dim));
        }
        // With Reduce Motion it fades instead of materializing.
        material.presence = match (landing.landed, motion) {
            (false, _) => 0.0,
            (true, true) => presence,
            (true, false) => 1.0,
        };
        let faded = if motion { 1.0 } else { presence };

        let edge = if appearance.increase_contrast || self.optical || !adaptation.active {
            0.0
        } else {
            (0.05 + 0.15 * adaptation.light) * if appearance.window_focused { 1.0 } else { 0.6 }
        };
        let halo = Halo {
            dim: CLEAR_DIMMING * dim * 0.6,
            edge,
        };

        let corners = self.corners;
        let corner_shape = self.corner_shape;
        let radii_of = move |width: f32, height: f32| corners.radii(width, height, container);
        let shape_of = move |width: f32, height: f32| {
            Shape::with_corner_radii(width, height, radii_of(width, height), corner_shape)
        };
        let highlight = press.highlight();
        let face = {
            let backdrop = backdrop.clone();
            let probe = probe.clone();
            let adapts = adaptation.active && landing.landed && presence >= self.rests_at - 0.02;
            RenderCallback::new(move |ctx| {
                let scale_factor = ctx.scale_factor;
                let shape = shape_of(ctx.size.width, ctx.size.height);
                if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                    if adapts {
                        let visual = Visual::of(canvas, shape.width, shape.height, scale_factor);
                        probe.measure(canvas, visual.device);
                    }
                    let visual = paint_glass(canvas, scale_factor, &shape, &material, backdrop.as_ref(), &[]);
                    paint_press_light(canvas, &visual, &highlight, 180.0, [0.2, 0.07, 0.55]);
                }
            })
        };
        // What glass shows around its edge (the darkened edge, Clear glass's local dimming), as shadows of its face:
        // drawn outside it without taking any room. An element sized from the glass's measurement would, and an
        // auto-sized glass then grows a little more each frame (a right-anchored popover drifted left).
        let presence_drawn = material.presence;
        let mut around: Vec<Shadow> = Vec::new();
        if self.drop_shadow && presence_drawn > 0.0 && halo.edge > 0.0 {
            around.push(
                Shadow::new()
                    .spread(1.0)
                    .color(rgb(0.0, 0.0, 0.0).with_alpha(halo.edge * presence_drawn).color()),
            );
            around.push(
                Shadow::new()
                    .spread(1.5)
                    .blur(3.0)
                    .color(rgb(0.0, 0.0, 0.0).with_alpha(halo.edge * 0.35 * presence_drawn).color()),
            );
        }
        if self.drop_shadow && presence_drawn > 0.0 && halo.dim > 0.0 {
            around.push(
                Shadow::new()
                    .spread(6.0)
                    .blur(14.0)
                    .color(rgb(0.0, 0.0, 0.0).with_alpha(halo.dim * presence_drawn).color()),
            );
        }

        // A control that owns the press moves itself, glass and all.
        let (sx, sy) = if owned { self.scale } else { press.scale(self.scale) };
        // Materializing, it grows the last few percent into place; popping in, from 90% with the spring's overshoot.
        let grow = if motion { 0.94 + 0.06 * presence } else { 1.0 };
        let grow = if motion && pops_in {
            grow * (0.9 + 0.1 * popped)
        } else {
            grow
        };
        let (sx, sy) = (sx * grow, sy * grow);
        let (tx, ty) = if owned { (0.0, 0.0) } else { press.translate() };
        // Freya's clip is the corner radius; past half the shorter side it's a capsule. For split corners, resolve
        // exact per-corner radii so Skia never scales down the tight inner corners against an oversized outer radius.
        let (clip_radii, clip_max) = match self.corners {
            Corners::Capsule => (CornerRadius::new_all(1.0e4), shorter / 2.0),
            Corners::Split { .. } | Corners::SplitVertical { .. } => {
                let clip_h = if height > 0.0 { height } else { width.max(1.0) };
                let clip_w = if width > 0.0 { width } else { clip_h };
                let [tl, tr, br, bl] = radii_of(clip_w, clip_h);
                (CornerRadius::new(tl, tr, br, bl), tl.max(tr).max(br).max(bl))
            }
            _ => {
                let r = corners.radius(width.max(1.0), height.max(1.0), container);
                (CornerRadius::new_all(r), r)
            }
        };
        let gone = presence <= 0.0 && !self.shown;
        let shadow = self
            .drop_shadow
            .then(|| {
                glass_shadow(
                    &tokens,
                    &adaptation,
                    shorter,
                    &appearance,
                    material.presence,
                    self.elevated,
                )
            })
            .flatten();
        let fill_width = px_of(&self.width).is_some() || !matches!(self.width, Size::Inner);
        let fill_height = px_of(&self.height).is_some() || !matches!(self.height, Size::Inner);

        let surface = GlassSurface {
            around,
            width: if fill_width { Size::fill() } else { Size::auto() },
            height: if fill_height { Size::fill() } else { Size::auto() },
            radii: clip_radii,
            padding: self.padding,
            face: Fill::Callback(face),
            shadow,
            border: appearance.increase_contrast.then_some(tokens.edge),
            tokens,
            corner: ContainerCorner {
                radius: clip_max,
                inset: self.padding.top(),
            },
            content: if motion {
                ((presence - 0.35) / 0.65).clamp(0.0, 1.0) * landing.content
            } else {
                landing.content
            },
            children: if gone { Vec::new() } else { self.children.clone() },
        };

        let mut glass = rect()
            .width(self.width.clone())
            .height(self.height.clone())
            .offset_x(tx)
            .offset_y(ty)
            .opacity(faded)
            .on_sized(move |event: Event<SizedEventData>| {
                let next = (event.area.width(), event.area.height());
                press.note_size(next);
                if *measured.peek() != next {
                    measured.set(next);
                }
            })
            .child(surface);
        if (sx, sy) != (1.0, 1.0) {
            glass = glass.scale((sx, sy));
        }
        if gone {
            return glass.interactive(false);
        }
        if owned {
            // Its control takes the pointer.
            return glass.interactive(false);
        }
        press.attach(glass)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// The glass's face, and what it provides to what's on it: its colours (so glyphs flip with it) and its corners (so
/// glass inside can be concentric).
#[derive(Clone, PartialEq)]
struct GlassSurface {
    around: Vec<Shadow>,
    width: Size,
    height: Size,
    radii: CornerRadius,
    padding: Gaps,
    face: Fill,
    shadow: Option<Shadow>,
    border: Option<Rgba>,
    tokens: GlassTokens,
    corner: ContainerCorner,
    content: f32,
    children: Vec<Element>,
}

/// Says that what's inside stands on glass: controls there use fills and vibrancy rather than glass of their own
/// (never glass on glass).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InsideGlass(pub bool);

/// Whether this stands on a piece of glass ([`Glass`]'s face), rather than on the window.
pub fn use_inside_glass() -> bool {
    try_consume_context::<InsideGlass>().is_some_and(|inside| inside.0)
}

impl Component for GlassSurface {
    fn render(&self) -> impl IntoElement {
        use_provide_context(|| InsideGlass(true));
        use_provide_glass_tokens(self.tokens);
        use_provide_glass_corners(self.corner);
        let mut face = rect()
            .width(self.width.clone())
            .height(self.height.clone())
            // Over its halo.
            .layer(Layer::Relative(2))
            .corner_radius(self.radii)
            .background(self.face.clone())
            .padding(self.padding)
            .color(self.tokens.foreground.color())
            .child(
                // Sized as the face is: filling a face of a set size, wrapping its content otherwise.
                rect()
                    .width(if self.width == Size::Inner {
                        Size::auto()
                    } else {
                        Size::fill()
                    })
                    .height(if self.height == Size::Inner {
                        Size::auto()
                    } else {
                        Size::fill()
                    })
                    .opacity(self.content)
                    .children(self.children.clone()),
            );
        if let Some(shadow) = &self.shadow {
            face = face.shadow(shadow.clone());
        }
        for shadow in &self.around {
            face = face.shadow(shadow.clone());
        }
        if let Some(border) = self.border {
            face = face.border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(border.color()),
            );
        }
        face
    }
}

/// The light under a pressed control (`.lg-glass::after`): a radial glow about the pointer, faded in and out.
pub fn paint_press_light(canvas: &Canvas, visual: &Visual, light: &PressState, radius: f32, stops: [f32; 3]) {
    if light.opacity <= 0.0 {
        return;
    }
    let (width, height) = visual.size();
    let restore = visual.enter(canvas);
    let centre = (light.x * width, light.y * height);
    let colours = [
        skia_safe::Color4f::new(1.0, 1.0, 1.0, stops[0]),
        skia_safe::Color4f::new(1.0, 1.0, 1.0, stops[1]),
        skia_safe::Color4f::new(1.0, 1.0, 1.0, 0.0),
    ];
    let Some(shader) = super::skia::radial(centre, radius, &colours, &[0.0, stops[2], 1.0]) else {
        canvas.restore_to_count(restore);
        return;
    };
    let mut paint = Paint::default();
    paint.set_anti_alias(true);
    paint.set_shader(shader);
    paint.set_alpha_f(light.opacity);
    canvas.draw_rect(SkRect::from_wh(width, height), &paint);
    canvas.restore_to_count(restore);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::liquid_glass::appearance::GlassAppearance;

    #[test]
    fn clear_dims_only_bright_content() {
        assert_eq!(clear_dimming(0.1), 0.0);
        assert_eq!(clear_dimming(0.9), 1.0);
        assert!(clear_dimming(0.375) > 0.3 && clear_dimming(0.375) < 0.7);
    }

    #[test]
    fn tinting_and_reduced_transparency_frost() {
        let tokens = GlassTokens::LIGHT;
        let base = GlassMaterial::of(&tokens, GlassVariant::Regular, None);
        let clearest = GlassAppearance {
            tinting: 0.0,
            ..GlassAppearance::default()
        };
        let same = base.with_appearance(&clearest, &tokens, GlassVariant::Regular, false);
        assert_eq!(same.tint, base.tint);
        assert_eq!(same.blur, base.blur);
        let reduced = GlassAppearance {
            reduce_transparency: true,
            ..GlassAppearance::default()
        };
        let frosted = base.with_appearance(&reduced, &tokens, GlassVariant::Regular, false);
        assert!(frosted.tint.a >= 0.92 && frosted.blur >= 24.0);
        // Clear becomes the frosted glass when transparency is reduced.
        let clear = GlassMaterial::of(&tokens, GlassVariant::Clear, None).with_appearance(
            &reduced,
            &tokens,
            GlassVariant::Clear,
            false,
        );
        assert!(clear.tint.a >= 0.92);
        // A lens keeps its clarity.
        let lens = base.with_appearance(&reduced, &tokens, GlassVariant::Default, true);
        assert_eq!(lens.tint, base.tint);
        // Blur scale adjusts frost blur while default 1.0 preserves native blur identically.
        let zero_blur = GlassAppearance {
            blur_scale: 0.0,
            ..GlassAppearance::default()
        };
        assert_eq!(
            base.with_appearance(&zero_blur, &tokens, GlassVariant::Regular, false)
                .blur,
            0.0
        );
        let double_blur = GlassAppearance {
            blur_scale: 2.0,
            ..GlassAppearance::default()
        };
        let default_blur = base
            .with_appearance(&GlassAppearance::default(), &tokens, GlassVariant::Regular, false)
            .blur;
        assert!(
            base.with_appearance(&double_blur, &tokens, GlassVariant::Regular, false)
                .blur
                > default_blur
        );
    }

    #[test]
    fn rim_and_bezel_shaders_compile_and_match() {
        assert!(RIM_SHADER.effect().cloned().is_some(), "RIM_SKSL should compile");
        assert!(
            BEZEL_LENS_SHADER.effect().cloned().is_some(),
            "BEZEL_LENS_SKSL should compile"
        );

        let shape = Shape::new(120.0, 64.0, 16.0);
        let edge = super::super::tokens::rgba(255.0, 255.0, 255.0, 0.08);
        let mut gpu_surface = skia_safe::surfaces::raster_n32_premul((120, 64)).unwrap();
        gpu_surface.canvas().clear(skia_safe::Color::TRANSPARENT);
        paint_rim(
            gpu_surface.canvas(),
            &shape,
            (120.0, 64.0),
            0.8,
            RimLit::Edge { edge },
            1.0,
            1.0,
        );
        let mut cpu_surface = skia_safe::surfaces::raster_n32_premul((120, 64)).unwrap();
        cpu_surface.canvas().clear(skia_safe::Color::TRANSPARENT);
        let cpu_img = rim_image(&shape, 0.8, RimLit::Edge { edge }, 1.0).unwrap();
        draw_stretched(cpu_surface.canvas(), &cpu_img, SkRect::from_wh(120.0, 64.0), 1.0);

        let info = skia_safe::ImageInfo::new_n32_premul((120, 64), None);
        let mut gpu_px = vec![0u8; 120 * 64 * 4];
        let mut cpu_px = vec![0u8; 120 * 64 * 4];
        assert!(gpu_surface.read_pixels(&info, &mut gpu_px, 120 * 4, (0, 0)));
        assert!(cpu_surface.read_pixels(&info, &mut cpu_px, 120 * 4, (0, 0)));
        let max_diff = gpu_px
            .iter()
            .zip(cpu_px.iter())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        assert!(max_diff <= 3, "GPU rim shader diverged from CPU rim_map by {max_diff}");
    }
}
