/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The valley onboarding happens in: mountains, a village on its hill, two hills of our glass, and the ground at your
//! feet, lit by a sun the person hangs. Everything that moves in it is a number in [`Scene`], so going from one moment
//! to the next is a move of the camera and never a cut.
//!
//! One shader draws it, from pictures that say what each point is made of ([`super::art`]) and the twelve colours of a
//! light ([`Palette`]).

use std::cell::OnceCell;

use skia_safe::runtime_effect::ChildPtr;
use skia_safe::{Canvas, FilterMode, MipmapMode, Paint, Rect, RuntimeEffect, SamplingOptions, TileMode};

use super::art::{Art, Atlas, GUTTER, OUTLINE_WIDTH};
use crate::ui::liquid_glass::skia::Uniforms;

/// How many colours a light has: the sky's top, middle and horizon; the sun's top, the air's own tint, the sun's foot;
/// rock; the front hill's glass; the light on an edge; the ground in the shade and in the light; roofs.
pub const COLOURS: usize = 12;
pub type Colours = [[f32; 3]; COLOURS];

/// The colours the valley can be lit in, in the order they lie across the sky.
pub struct Palette {
    pub name: &'static str,
    dark: [u32; COLOURS],
    light: [u32; COLOURS],
}

pub const PALETTES: [Palette; 6] = [
    Palette {
        name: "Dawn",
        dark: [
            0x17163a, 0x6a4391, 0xf4a48f, 0xffdcb4, 0xfca7ea, 0xffab92, 0x3d2c63, 0x2b2150, 0xffe3d6, 0x1a1030,
            0x7a4a78, 0xe58a7e,
        ],
        light: [
            0xcfd2fb, 0xf3d3f2, 0xffe2c9, 0xffd0a0, 0xf98fdc, 0xff9f8a, 0xb79bd8, 0xe9def8, 0xffffff, 0x6b5596,
            0xd3a9d6, 0xee8b7a,
        ],
    },
    Palette {
        name: "Frost",
        dark: [
            0x12161f, 0x3f4d63, 0xc4d0dc, 0xffffff, 0xdfe7f2, 0xd3dde9, 0x263142, 0x1b2432, 0xffffff, 0x0b0f17,
            0x4a5a72, 0x9fb0c6,
        ],
        light: [
            0xccd6e4, 0xe2e8f0, 0xf8f7f4, 0xffffff, 0xcfdaea, 0xe4ebf3, 0xa7b4c6, 0xe9eef5, 0xffffff, 0x6d7f99,
            0xc9d5e3, 0x8b9dbb,
        ],
    },
    Palette {
        name: "Meadow",
        dark: [
            0x0a2233, 0x1f6a6a, 0xf3e6a0, 0xfdf4ca, 0xc3e88d, 0xf0d88c, 0x154650, 0x0c3a3d, 0xf4ffdc, 0x06211f,
            0x2f7257, 0xcf9a58,
        ],
        light: [
            0xc2e6ec, 0xd5f0d8, 0xfbf5c4, 0xfff1b8, 0xa5d86a, 0xf2cf74, 0x84bfa6, 0xdcf1e2, 0xffffff, 0x2f7a57,
            0x9fd486, 0xe5955a,
        ],
    },
    Palette {
        name: "Lagoon",
        dark: [
            0x07183a, 0x1f5f96, 0x9fdfe0, 0xf3fbff, 0x86e1fc, 0xbfe2f3, 0x123a68, 0x0c2a55, 0xdcfbff, 0x061736,
            0x23628f, 0x6f9fd0,
        ],
        light: [
            0xb4d4fb, 0xc9ebf8, 0xf0f8e6, 0xfffaf0, 0x7fdcf5, 0xffe0b0, 0x7db0d8, 0xdcedfb, 0xffffff, 0x2f6fa3,
            0x98d0e6, 0xf0a07c,
        ],
    },
    Palette {
        name: "Ember",
        dark: [
            0x24112a, 0x8b3350, 0xff9d62, 0xffd096, 0xff966c, 0xff9066, 0x4e1f3c, 0x38152f, 0xffe2c4, 0x1c0c1e,
            0x8a3f45, 0xee8a5e,
        ],
        light: [
            0xf6cdd6, 0xffd8c6, 0xffedc6, 0xffcb8c, 0xff9468, 0xff855c, 0xd59a9e, 0xfbe4dc, 0xffffff, 0xa45766,
            0xf2b294, 0xee6c4c,
        ],
    },
    Palette {
        name: "Dusk",
        dark: [
            0x0f1030, 0x3b3a8c, 0xb78ae6, 0xffebf2, 0xc099ff, 0xf0b4d0, 0x26265f, 0x1b1b4b, 0xece2ff, 0x0e0d2c,
            0x51479a, 0xb98ae0,
        ],
        light: [
            0xc5cdfb, 0xd9d4fb, 0xf6dcf6, 0xffdfe8, 0xb58dfb, 0xefa4c5, 0x9d9dde, 0xe3e1fb, 0xffffff, 0x5d58ab,
            0xbcb2f0, 0xe287b4,
        ],
    },
];

impl Palette {
    pub fn colours(&self, dark: bool) -> Colours {
        let from = if dark { &self.dark } else { &self.light };
        from.map(|hex| [16, 8, 0].map(|shift| ((hex >> shift) & 0xff) as f32 / 255.0))
    }
}

impl Palette {
    /// The two colours of the browser's own window, once the valley is gone.
    pub fn of_window(&self, dark: bool) -> [[f32; 3]; 2] {
        wash(&self.colours(dark), dark, 1.0)
    }
}

/// The space's colour in the window's glass. By day the valley lends most of it, so the glass carries more once that's
/// `gone`.
pub fn wash(colours: &Colours, dark: bool, gone: f32) -> [[f32; 3]; 2] {
    if dark {
        return [colours[1], colours[7]];
    }
    let mix = |from: [f32; 3], share: f32| std::array::from_fn(|k| from[k] + (colours[6][k] * 1.06 - from[k]) * share);
    [mix(colours[0], 0.75 * gone), mix(colours[2], 0.5 * gone)]
}

/// How many houses the village has; `lit` runs past this for all of them to be awake.
pub const HOUSES: f32 = 20.0;
/// The top of the flat stone the drop rests on, in the scene's own measure.
pub const REST: f32 = -0.275;

/// Once this far along the valley, the stone is in the middle again.
pub const ROUND: f32 = 2.4;

/// Everything the valley is drawn from. Places are in its own measure: the middle is 0, up is positive, and the
/// window's height is 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scene {
    /// How far along the valley the camera has gone.
    pub pan: f32,
    /// 0 by day, 1 by night.
    pub night: f32,
    pub sun: [f32; 3],
    /// How far the sun is taken out of the sky to be carried.
    pub lift: f32,
    /// How many houses are awake.
    pub lit: f32,
    /// How far what stands on the ground leans as the camera sets off.
    pub sway: f32,
    /// How far the village has been brought to the middle, and where that is.
    pub show: f32,
    pub stand: f32,
    /// The drop in the light: where its foot is, how wide it is, and how much of its light arrives on the ground.
    pub gem: [f32; 4],
    pub colours: Colours,
}

/// Where the village stands in a window this shape: right of the middle, and never off a narrow window's edge.
pub fn village_at(width: f32, height: f32) -> f32 {
    let wide = width / height.max(1.0);
    (wide / 2.0 * (0.5 + 0.24 * ((wide - 0.6) / 0.8).clamp(0.0, 1.0))).min(0.62)
}

const HEAD: &str = r"
uniform float2 res;
uniform float pan, night, pixel, lift, lit, sway, scale;
uniform float3 sun, town;
uniform float4 gem;
uniform float3 C[12];
uniform shader mountains, village_sheet, faces_sheet, ground_sheet, caustic, grass_sheet, outline;
";

const SCENE: &str = r"const float REST = -.275;

float hash(float2 p) {
  float3 q = fract(float3(p.xyx) * .1031);
  q += dot(q, q.yzx + 33.33);
  return fract((q.x + q.y) * q.z);
}
float noise(float2 p) {
  float2 i = floor(p), f = fract(p);
  f = f * f * (3. - 2. * f);
  return mix(mix(hash(i), hash(i + float2(1, 0)), f.x), mix(hash(i + float2(0, 1)), hash(i + float2(1, 1)), f.x), f.y);
}
float fbm(float2 p) {
  float v = 0., a = .5;
  for (int i = 0; i < 5; i++) { v += a * noise(p); p = float2x2(.8, -.6, .6, .8) * p * 2.03 + 17.1; a *= .5; }
  return v;
}
float grey(float3 c) { return dot(c, float3(.2126, .7152, .0722)); }

float3 sky(float2 p) {
  // By night it's dark well above the mountains, where the words are.
  float3 c = mix(C[2], C[1], smoothstep(mix(-.10, -.12, night), mix(.20, .06, night), p.y));
  c = mix(c, C[0], smoothstep(mix(.08, -.05, night), mix(.54, .34, night), p.y) * mix(1., .92, night));
  float d = length((p - sun.xy) * float2(.72, 1.)), off = max(d - sun.z, 0.);
  c = mix(c, mix(C[2], C[4], .4), mix(.44, .56, night) * exp(-d * mix(3.4, 7.6, night)));
  c = mix(c, mix(C[3], C[2], .3), .30 * exp(-off * mix(9., 15., night)));
  if (night > .01) {
    // Few bright ones among many faint, and none where the sky is still lit.
    for (int k = 0; k < 2; k++) {
      float many = k == 0 ? 58. : 23.;
      float2 g = (p + float2(pan * .02, 0.)) * many + float(k) * 31.7, cell = floor(g);
      float r = hash(cell);
      float2 at = float2(hash(cell + 7.), hash(cell + 13.)) * .7 + .15;
      float wide = (k == 0 ? .045 : .036) * (.5 + .8 * hash(cell + 5.)), soft = pixel * many * .8;
      c += (1. - smoothstep(wide - soft, wide + soft, length(fract(g) - at))) * step(k == 0 ? .84 : .80, r) * night * smoothstep(.08, .42, p.y) * smoothstep(.02, .3, off) * (k == 0 ? .16 + .4 * hash(cell + 3.) : .8);
    }
  }
  // Long cloud, bright along the side that's turned to the sun.
  float2 u = float2(p.x * 1.15 + pan * .06 + 3., p.y * 6.2);
  float fold = fbm(u * float2(1.1, 1.6) + 5.), here = fbm(u + float2(fold * .9, fold * .5)), toward = fbm(u + float2(fold * .9, fold * .5) + float2(clamp((sun.x - p.x) * 5., -1., 1.) * .05, (sun.y - p.y) * .9 + .02));
  float body = smoothstep(.47, .74, here) * smoothstep(-.10, .08, p.y) * (1. - smoothstep(.20, .46, p.y));
  float rim = clamp((here - toward) * 5. + .42, 0., 1.);
  float3 cloud = mix(mix(C[1], C[0], .22 * night), mix(C[2], C[3], .5) + .05, rim * exp(-off * 1.1));
  return mix(c, cloud, body * mix(.62, .44 * (1. - .72 * smoothstep(.02, .15, p.y)), night));
}

float4 disc(float2 p, float soft) {
  float2 q = (p - sun.xy) / sun.z;
  float d = (length(q) - 1.) * sun.z;
  float up = smoothstep(-1., 1., q.y);
  float3 c = mix(C[5], C[3], up);
  c = mix(c, C[2], .30 * (1. - up) * (1. - up));
  // Where the sun of a light is pale, by night it's the moon: old plains, a few rayed craters, and a rounder edge.
  float moon = night * smoothstep(.70, .84, min(C[3].r, min(C[3].g, C[3].b))) * (1. - smoothstep(.0, .035, soft));
  if (moon > .01 && dot(q, q) < 1.1) {
    float z = sqrt(max(1. - dot(q, q), 0.));
    float2 s = q * (1. + .32 * (1. - z)) * 1.5 + float2(4.4, 9.2);
    float plains = smoothstep(.47, .66, fbm(s * 1.15)) * smoothstep(-1.15, .5, q.y + q.x * -.35), fine = fbm(s * 5.5) - .5;
    float3 dim = mix(c, mix(C[1], C[5], .45), .5);
    c = mix(c, dim, moon * clamp(plains * .62 + fine * .30, 0., 1.));
    for (int i = 0; i < 5; i++) {
      float2 at = float2(hash(float2(float(i), 3.)), hash(float2(float(i), 8.))) * 1.3 - .65; float r = .05 + .08 * hash(float2(float(i), 5.)), e = length(q - at) / r;
      float turn = atan(q.y - at.y, q.x - at.x);
      c = mix(c, dim, moon * .30 * smoothstep(1., .8, e)); c = mix(c, float3(1.), moon * .34 * exp(-pow((e - 1.) * 5., 2.)));
      c = mix(c, float3(1.), moon * .16 * exp(-e * .75) * step(1., e) * smoothstep(.45, .8, noise(float2(turn * 4. + float(i) * 9., 2.))));
    }
    c = mix(c, mix(C[1], C[5], .4), moon * .36 * pow(1. - z, 2.2));
  }
  return float4(c, 1. - smoothstep(-soft - pixel, soft + pixel, d));
}

// The mountains, lit from where the sun hangs: in the valley, a little before them.
float4 range(float2 p, float soft) {
  float2 uv = float2((p.x + pan * .03) / 1.45 * .5 + .5, (p.y + .2) / .52);
  uv.y = max(uv.y, .004);
  if (uv.y > 1.) return float4(0.);
  // The painted ridge is as fine as the painting, which a large window shows as steps. So the ridge is cut from a
  // softer copy, as fine as the window is.
  float level = max(0., log2(max(soft, 1e-5) * 706.)), texels = pixel * scale * 780.;
  float4 g = read_mountains(uv, level);
  if (texels < .8) {
    float4 around = read_mountains(uv, max(level, 1.4));
    if (around.a < .004) return float4(0.);
    g.rgb = mix(around.rgb / around.a, g.rgb / max(g.a, .004), smoothstep(.3, .9, g.a));
    g.a = mix(clamp((around.a - .5) * 2.6 / max(texels, .2) + .5, 0., 1.), g.a, smoothstep(.2, 1.4, level));
  } else {
    if (g.a < .004) return float4(0.);
    g.rgb /= g.a;
  }
  float2 n = float2(g.x * 2. - 1., g.y); float deep = sqrt(max(1. - dot(n, n), 0.)), far = g.z;
  float3 to = float3(sun.xy + float2(0., .10) - p, .17); float away = length(to); to /= away;
  float face = dot(float3(n, deep), to), light = smoothstep(.02, .95, face) * mix(.55, 1., exp(-away * 1.1));
  float open = .5 + .5 * n.y;
  float3 shade = mix(C[6], C[1], mix(.05, .16, night) + .28 * open * (1. - night)), bright = mix(C[3], mix(C[4], C[1], .35 * night), mix(.30, .55, night));
  float3 c = mix(shade, bright, light * mix(.86, .50, night));
  c = mix(c, mix(C[2], C[1], mix(.42, .74, night)), clamp(far * 1.02 - .06, 0., mix(.70, .74, night)));
  float mist = 1. - smoothstep(-.13, .10, p.y + .05 * (fbm(float2(p.x * 2.6, p.y * 11.)) - .5));
  c = mix(c, mix(mix(C[2], C[4], .22), C[1], .5 * night), mist * mix(.58, .55, night));
  return float4(c, g.a);
}

// The village. Each house wakes in its turn: by night its windows, by day its colours.
float4 village(float2 p, float soft) {
  float2 uv = float2((p.x - town.x) / (.9 * town.z) + .5, 1. - (.25 - (p.y - town.y) / town.z) / .45);
  if (uv.x < 0. || uv.x > 1. || uv.y > 1.) return float4(0.);
  uv.y = max(uv.y, .004);
  float level = max(log2(2275. * pixel * scale / town.z), log2(max(soft, 1e-5) * 2275. / town.z));
  float4 w = read_village(uv, max(level - .35, 0.));
  if (w.a < .004) return float4(0.);
  float4 h = read_faces(uv, max(level - .35, 0.));
  w.rgb /= w.a; h.rgb /= max(h.a, .004);
  float facing = h.r * 2. - 1., id = h.b * 31.875, pane = h.g;
  float awake = id > 29. ? 1. : smoothstep(0., 1., lit - id);
  float2 to = sun.xy - p; float away = length(to), behind = 1. - smoothstep(sun.z * .7, sun.z * 1.9, away);
  float side = clamp(facing * sign(to.x) * smoothstep(0., .12, abs(to.x)), -1., 1.);
  // Low sun: the side turned to it is bright, the front takes what the sky gives.
  float light = clamp(mix(.44, .40, night) + .56 * max(side, 0.) * exp(-away * .5) - .26 * max(-side, 0.) + .10 * (1. - abs(facing)), 0., 1.);
  light *= mix(1., mix(.80, .62, night), behind);
  float3 plaster = mix(mix(C[3], C[4], .22), float3(1.), .28), tile = C[11], leaf = C[10], dark = mix(C[9], C[6], .30);
  float3 dull = mix(C[6], C[1], mix(.26, .10, night));
  float3 wall = mix(dull, plaster, mix(.34, .30, night) + mix(.66, .30, night) * awake), top = mix(dull, tile, .2 + mix(.8, .6, night) * awake);
  float left = max(1. - w.r - w.g - w.b, 0.);
  float3 c = (wall * w.r + top * w.g) * mix(.40 + .06 * night, 1.06, light) + leaf * w.b * mix(.62, 1.12, light) + dark * left;
  // Windows, warm in every light: someone's in.
  float3 lamp = mix(float3(1., .80, .46), C[3], .22);
  c = mix(c, lamp * mix(.86, 1.12, w.r), pane * awake * night);
  c = mix(c, mix(c, mix(C[0], C[6], .55), .5), pane * (1. - night) * step(w.r, .5));
  c = mix(c, float3(1.), pane * (1. - night) * step(.5, w.r) * .55 * awake);
  c = mix(c, mix(C[2], C[1], .42), mix(.16, .13, night) + .30 * (1. - smoothstep(-.17, -.02, p.y - town.y)));
  return float4(c, w.a);
}

// Two hills of our glass between the village and here. They lean opposite ways and never come near each other.
float hill(int i, float x) {
  if (i == 0) { float u = x + pan * .16; return -.128 + .020 * sin(u * 1.9 + .5) + .006 * sin(u * 4.6 + 1.); }
  float u = x + pan * .34; return -.214 + .017 * sin(u * 1.6 + 3.4) + .005 * sin(u * 3.9 + 2.);
}

float4 ground(float2 p, float2 from, float level, float dim) {
  float2 edge = outline_at((from.x + .9) / 2.4).rg;
  float up = max(from.y - edge.x, 0.);
  from.x += sway * up * up * 9.;
  float4 t = read_ground(float2((from.x + .9) / 2.4, (from.y + .5) / .3), level);
  if (from.y > -.2 || t.a < .004) return float4(0.);
  t.rgb /= t.a;
  float down = max(edge.x - from.y, 0.);
  // Everything on the brow throws a shadow this way, away from the sun and longer the lower it hangs.
  float away = p.x - sun.x, thrown = from.x - away * down * 5. / (1. + down * 5.), over = 0.;
  for (int i = -2; i < 3; i++) over += outline_at((thrown + float(i) * (.0009 + down * .016) + .9) / 2.4).g * .2;
  float low = 1. - smoothstep(-.10, .12, sun.y), long_ = mix(1.7, 5.2, low), dark = smoothstep(-.012 - down * .22, .006 + down * .10, over * long_ - down) * smoothstep(.0, .012, down);
  float lane = exp(-pow(away / (.20 + down * 1.5), 2.)) * exp(-down * 3.2), near_ = exp(-abs(away) * 1.35);
  float sunny = (mix(.60, .40, night) + mix(.20, .30, night) * near_ + mix(.34, .60, night) * lane) * (1. - mix(.42, .54, night) * dark);
  float3 grass = mix(C[10], mix(C[3], C[4], .5), mix(.10, .16, night) + .45 * lane), rock = mix(mix(C[10], C[1], .4), mix(C[3], C[4], .25), mix(.55, .36, night) + .42 * lane), petal = mix(C[4], C[3], .45);
  // Tips against the sun.
  float tip = smoothstep(.0, .012, from.y - edge.x) * near_;
  float3 deep = C[9];
  if (gem.w > .001 && dim > .5) {
    // What the glass does to the light on the ground: its shadow, and the light it gathers inside it.
    float2 g = float2((p.x - gem.x) / gem.z, (gem.y - p.y) / (min(gem.z, .12) * .25));
    float gap = max(gem.y - REST, 0.) * 9.;
    g.y -= gap * 3.; g /= 1. + gap * .5;
    float2 uv = float2(g.x / 3.8 + .5, (g.y + .7) / 5.3);
    float3 through = read_caustic(clamp(uv, .004, .996), 1. + gap * 3. + max(g.y, 0.) * .5).rgb; through *= through * 9.;
    float inside = smoothstep(.0, .06, uv.y) * (1. - smoothstep(.8, 1., uv.y)) * (1. - smoothstep(.42, .5, abs(uv.x - .5)));
    through = mix(float3(1.), through, inside * gem.w * exp(-gap * .55));
    sunny *= mix(.72, 1., min(grey(through), 1.));
    // It takes the sun's own colour, and never burns out to white.
    float3 more = 1. - exp(-max(through - .8, 0.) * .95);
    float3 gold = mix(mix(C[5], C[3], .4), mix(C[3], float3(1.), .35), more.g * more.g);
    rock = mix(rock, gold * 1.1, more * .95); grass = mix(grass, gold, more * .7); sunny = mix(sunny, .92, more.g);
    t.rgb = mix(t.rgb, t.rgb / max(t.r + t.g + t.b, .3), more.g * .7);
  }
  float left = max(1. - t.r - t.g - t.b, 0.);
  float3 lightest = grass * t.r + rock * t.g + petal * t.b * 1.1;
  float3 c = lightest * mix(.34, 1.16, sunny) + deep * left * mix(.95, .85, night) + deep * .20 * (1. - left);
  c = mix(c, mix(C[3], C[4], .3), tip * mix(.38, .62, night) * smoothstep(.2, .9, t.r + t.g + t.b));
  c = mix(c, mix(C[2], C[1], .4), .10 * exp(-down * 34.) * (1. - night * .3));
  return float4(c * dim, t.a);
}

half4 main(float2 place) {
  float2 here = float2(place.x, res.y - place.y), p = (here - .5 * res) / res.y;
  // At your feet first: where it covers, there's nothing more to work out.
  float level = max(log2(1706.7 * pixel * scale) - .3, 0.);
  float2 from = float2(p.x + pan, p.y);
  float4 turf = p.y < -.19 ? ground(p, from, level, 1.) : float4(0.);
  float3 c = turf.rgb;
  if (turf.a < .996) {
    float in0, in1; float2 b0, b1;
    for (int i = 0; i < 2; i++) {
      float e = .004, h = hill(i, p.x), slope = (hill(i, p.x + e) - hill(i, p.x - e)) / (2. * e), len = sqrt(1. + slope * slope), in_ = (h - p.y) / len;
      // The rim of a hill bends what's behind it, as our glass does.
      float way = clamp(in_ / .05, 0., 1.);
      float2 bend = step(0., in_) * float2(-slope, 1.) / len * .055 * (1. - sqrt((2. - way) * way));
      if (i == 0) { in0 = in_; b0 = bend; } else { in1 = in_; b1 = bend; }
    }
    float cover0 = smoothstep(-pixel, pixel, in0), cover1 = smoothstep(-pixel, pixel, in1);
    float soft = cover0 * .012 + cover1 * .020; float2 q = p + b0 + b1;
    float3 back = sky(q);
    float4 far = range(q, soft); back = mix(back, far.rgb, far.a);
    float4 body = disc(q, soft * 1.5); back = mix(back, body.rgb, body.a);
    float4 homes = village(q, soft * .55); back = mix(back, homes.rgb, homes.a);
    for (int i = 0; i < 2; i++) {
      float cover = i == 0 ? cover0 : cover1; if (cover <= 0.) continue;
      float d = max(i == 0 ? in0 : in1, 0.), near_ = exp(-abs(p.x - sun.x) * 1.7), k = float(i);
      float3 through = clamp(float3(grey(back)) + (back - grey(back)) * 1.3, 0., 1.);
      float3 tint = mix(mix(C[6], C[2], mix(.20, .12, night)), C[10], .28 + .34 * k);
      float3 g = mix(through, tint, mix(mix(.30, .42, night), .84, smoothstep(0., .13, d)));
      float lane = exp(-pow((p.x - sun.x) / (.09 + d * 1.1), 2.)) * exp(-d * 9.);
      g = mix(g, mix(C[3], C[4], .5), lane * .42);
      g = mix(g, C[8], exp(-d / .026) * mix(.16, .20, night) * (.3 + near_));
      g = mix(g, C[8], exp(-d / .0024) * min(.92, mix(.42, .26, night) + .8 * near_));
      // The next hill's shade lies on this one's foot.
      if (i == 0) g = mix(g, mix(C[6], C[9], .6), .34 * (1. - smoothstep(0., .055, in1 < 0. ? -in1 : 1.)));
      back = mix(back, g, cover);
    }
    float foot = p.y - outline_at((from.x + .9) / 2.4).r;
    back = mix(back, mix(C[6], C[9], .7), .40 * (1. - smoothstep(0., .05, foot)));
    c = mix(back, turf.rgb, turf.a);
  }
  // Closest of all, too near to be sharp. They pass out of sight as soon as you set off.
  float2 corner = float2(.5 * res.x / res.y - abs(p.x) + abs(pan) * 1.7, p.y + .5 + (p.x > 0. ? .05 : 0.)) * (p.x > 0. ? float2(1.18, 1.12) : float2(1.));
  // In a narrow window the clumps are smaller, so the stone stays clear between them.
  float room = clamp(.5 * res.x / res.y / .62, .36, 1.); corner /= room;
  if (corner.x < .6 && corner.y < .45) {
    float4 t = read_grass(float2(corner.x / .6, corner.y / .45), 1.9 + log2(1706. * pixel / room));
    float3 ink = mix(C[9] * mix(.80, .50, night), mix(C[10], C[3], .35), t.r / max(t.a, .01) * mix(.55, .40, night) * exp(-abs(p.x - sun.x) * .5));
    c = mix(c, ink, t.a);
  }

  // While it's being carried, the sun is in front of everything.
  if (lift > 0.) { float4 held = disc(p, 0.); c = mix(c, held.rgb, held.a * lift); }

  float grain = hash(here + 11.) + hash(here * 1.37 + 91.) - 1.;
  c += grain * .016;
  c *= 1. - .15 * smoothstep(.5, 1.25, length(p * float2(.8, 1.)));

  return half4(half3(clamp(c, 0., 1.)), 1.);
}";

/// A function reading `sheet` at `uv` (up is positive) and at a level between two of its own.
fn reader(name: &str, sheet: &str, atlas: &Atlas, wrap: &str) -> String {
    let Atlas {
        width, height, levels, ..
    } = atlas;
    format!(
        r"
float2 {name}_place(float2 uv, float level) {{
  float2 whole = float2({width:.1}, {height:.1}), size = max(floor(whole * exp2(-level) + .01), 1.);
  float2 corner = level < .5 ? float2({GUTTER}.) : float2(whole.x + 3. * {GUTTER}., {GUTTER}. + ceil(whole.y * (1. - exp2(1. - level)) - .01) + 2. * {GUTTER}. * (level - 1.));
  return corner + float2(uv.x, 1. - uv.y) * size;
}}
float4 {name}(float2 uv, float level) {{
  uv = float2({wrap}, clamp(uv.y, 0., 1.));
  level = clamp(level, 0., {levels:.1} - 1.);
  float low = floor(level), share = level - low;
  float4 nearer = float4({sheet}.eval({name}_place(uv, low)));
  return share < .01 ? nearer : mix(nearer, float4({sheet}.eval({name}_place(uv, min(low + 1., {levels:.1} - 1.)))), share);
}}
"
    )
}

fn source(art: &Art) -> String {
    let clamped = "clamp(uv.x, 0., 1.)";
    let mut text = String::from(HEAD);
    text += &reader(
        "read_mountains",
        "mountains",
        &art.mountains,
        "1. - abs(mod(uv.x, 2.) - 1.)",
    );
    text += &reader("read_village", "village_sheet", &art.village, clamped);
    text += &reader("read_faces", "faces_sheet", &art.faces, clamped);
    text += &reader("read_ground", "ground_sheet", &art.ground, "fract(uv.x)");
    text += &reader("read_caustic", "caustic", &art.caustic, clamped);
    text += &reader("read_grass", "grass_sheet", &art.grass, clamped);
    text += &format!(
        "float4 outline_at(float x) {{ return float4(outline.eval(float2(fract(x) * {OUTLINE_WIDTH}., .5))); }}\n"
    );
    text + SCENE
}

thread_local! {
    static EFFECT: OnceCell<Option<RuntimeEffect>> = const { OnceCell::new() };
}

fn compile(art: &Art) -> Option<RuntimeEffect> {
    match RuntimeEffect::make_for_shader(source(art), None) {
        Ok(effect) => Some(effect),
        Err(error) => {
            eprintln!("onboarding: the valley's shader failed to compile: {error}");
            None
        }
    }
}

/// Draws the valley over `width` by `height` px of the canvas, from its origin.
pub fn paint_scene(canvas: &Canvas, art: &Art, width: f32, height: f32, scene: &Scene) -> bool {
    EFFECT.with(|cell| {
        let Some(effect) = cell.get_or_init(|| compile(art)) else {
            return false;
        };
        let near = (0.55 + width / height / 3.6).min(1.0);
        let show = scene.show;
        let mut uniforms = Uniforms::new(effect);
        uniforms
            .floats("res", &[width, height])
            .float("pan", scene.pan)
            .float("night", scene.night)
            .float("pixel", 0.9 / height)
            .float("scale", 1.1)
            .float("lift", scene.lift)
            .float("lit", scene.lit)
            .float("sway", scene.sway)
            .floats("sun", &[scene.sun[0], scene.sun[1], scene.sun[2].max(0.001)])
            .floats(
                "town",
                &[
                    (village_at(width, height) - scene.pan * 0.05) * (1.0 - show) + scene.stand * show,
                    -0.012 - 0.02 * show,
                    near * (1.0 + 0.62 * show),
                ],
            )
            .floats("gem", &scene.gem)
            .floats("C", scene.colours.as_flattened());
        let sampling = SamplingOptions::new(FilterMode::Linear, MipmapMode::None);
        let sheet = |image: &skia_safe::Image| {
            image
                .to_raw_shader((TileMode::Clamp, TileMode::Clamp), sampling, None)
                .map(ChildPtr::Shader)
        };
        let children = [
            sheet(&art.mountains.image),
            sheet(&art.village.image),
            sheet(&art.faces.image),
            sheet(&art.ground.image),
            sheet(&art.caustic.image),
            sheet(&art.grass.image),
            // Its two ends are next to each other.
            art.outline
                .to_raw_shader((TileMode::Repeat, TileMode::Clamp), sampling, None)
                .map(ChildPtr::Shader),
        ];
        let Some(children) = children.into_iter().collect::<Option<Vec<_>>>() else {
            return false;
        };
        let Some(shader) = effect.make_shader(uniforms.data(), &children, None) else {
            return false;
        };
        let mut paint = Paint::default();
        paint.set_shader(shader);
        canvas.draw_rect(Rect::from_wh(width, height), &paint);
        true
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::onboarding::stage::art::art;

    #[test]
    fn the_valley_compiles_and_draws() {
        let art = art().expect("the pictures read");
        let mut surface = skia_safe::surfaces::raster_n32_premul((96, 60)).expect("a surface");
        let scene = Scene {
            pan: 0.0,
            night: 0.0,
            sun: [0.22, 0.09, 0.055],
            lift: 0.0,
            lit: 99.0,
            sway: 0.0,
            show: 0.0,
            stand: 0.0,
            gem: [0.0, 0.0, 1.0, 0.0],
            colours: PALETTES[0].colours(false),
        };
        assert!(paint_scene(surface.canvas(), &art, 96.0, 60.0, &scene));
    }
}
