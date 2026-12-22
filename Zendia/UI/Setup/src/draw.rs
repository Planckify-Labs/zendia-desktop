/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Draws the tile over the desktop: the app's own glass (`liquid_glass`) for the tile and the bowl, and the disc
//! between them, lit from inside.

use crate::play::{Act, Hit, Moment, Play, Role};
use crate::scene::{BOWL, CORNER, DISC, Pose, TILE};
use skia_safe::{Canvas, Image, Paint, RRect, Rect, RuntimeEffect};
use std::cell::OnceCell;
use zendia::ui::liquid_glass::GlassTokens;
use zendia::ui::liquid_glass::field_glass::{FieldLook, field_glass_effect, paint_field_glass};
use zendia::ui::liquid_glass::glass::{GlassMaterial, GlassVariant};
use zendia::ui::liquid_glass::skia::Uniforms;
use zendia::ui::liquid_glass::tokens::rgba;
use zendia::ui::onboarding::stage::glass::{Material, Shape, paint_glass};
use zendia::ui::onboarding::stage::pen::{Align, Ink, Pen, Type, Words, blend, grey, hex, thin};

/// Widest bevel of the tile's glass and the bowl's.
const BEVEL: f32 = 34.0;
/// How far the bowl's and the disc's shadows reach, for drawing no more than that.
const SHADOW: f32 = 44.0;

/// How much of the desktop the tile hides, so that what is written on it reads on any wallpaper
/// (`tests::words_read_on_any_desktop`).
pub const COAT: [f32; 2] = [0.82, 0.84];
/// The same with Windows' transparency off.
const SOLID: f32 = 1.0;

/// The colours of what is written on the glass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Inks {
    pub ink: Ink,
    pub soft: Ink,
    /// What can be pressed stands on, while it is held, and what its icon stands on.
    pub plate: Ink,
    pub held: Ink,
    pub deep: Ink,
    /// On, and what is written on that.
    pub on: Ink,
    pub on_ink: Ink,
}

/// What the disc's name is written with, on its own light.
const DISC_INK: Ink = hex(0x1b1d2b);

impl Inks {
    pub fn of(dark: bool, contrast: bool) -> Self {
        let ink = hex(if dark { 0xe4e8fb } else { 0x1b1d2b });
        let soft = hex(if dark { 0xc9d0ee } else { 0x373d5e });
        let plate = |light: f32, night: f32| if dark { grey(1.0, night) } else { thin(ink, light) };
        Self {
            ink,
            soft: if contrast { ink } else { soft },
            plate: plate(0.075, 0.10),
            held: plate(0.13, 0.18),
            deep: plate(0.10, 0.14),
            on: hex(0xc3e88d),
            on_ink: hex(0x1a1b26),
        }
    }
}

pub fn coat(dark: bool, solid: bool) -> Ink {
    let share = if solid { SOLID } else { COAT[usize::from(dark)] };
    if dark {
        [0.12, 0.125, 0.19, share]
    } else {
        grey(1.0, share)
    }
}

/// The bowl: half a disc with rounded corners, which can round itself into a drop.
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

/// The bowl's shadow, only outside it: inside it would darken what the glass shows.
const UNDER_BOWL: &str = r"
uniform float life, dpr;
half4 main(float2 p) {
  float outside = clamp(.5 + field(p) * dpr, 0., 1.);
  float dark = .19 * (1. - smoothstep(-24., 26., field(p - float2(0., 11.))));
  return half4(0., 0., 0., half(dark * outside * life));
}
";

/// The disc and its shadow: the logo's first colours, or the first light's.
const LIGHT: &str = r"
uniform float4 disc;
uniform float2 axis;
uniform float dpr, unit, sun, dim;
uniform float3 touch;
half4 main(float2 p) {
  float r = disc.z, d = length(p - disc.xy) - r;
  float dark = .17 * disc.w * (1. - smoothstep(-20., 26., length(p - disc.xy - float2(0., 11.)) - r));
  float t = (dot(p - disc.xy, axis) / r * unit + 311.) / 438.;
  float3 amber = float3(1., .78, .467), pink = float3(.988, .655, .918), purple = float3(.753, .6, 1.);
  float3 fill = t < .5 ? mix(amber, pink, clamp(t * 2., 0., 1.)) : mix(pink, purple, min(t * 2. - 1., 1.));
  float3 morning = mix(float3(1., .83, .60), float3(1., .70, .55), clamp((p.y - disc.y) / r * .5 + .5, 0., 1.));
  fill = mix(fill, morning, sun);
  fill = mix(fill, float3(dot(fill, float3(.3, .6, .1))), dim);
  float2 off = p - touch.xy;
  fill = mix(fill, float3(1.), .34 * touch.z * exp(-dot(off, off) / 2600.));
  float cover = clamp(.5 - d * dpr, 0., 1.) * disc.w;
  return half4(half3(fill * cover), half(cover + dark * (1. - cover)));
}
";

struct Effects {
    bowl: Option<RuntimeEffect>,
    under_bowl: Option<RuntimeEffect>,
    light: Option<RuntimeEffect>,
}

thread_local! {
    static EFFECTS: OnceCell<Effects> = const { OnceCell::new() };
}

fn compile() -> Effects {
    let effect = |name: &str, source: String| {
        RuntimeEffect::make_for_shader(source, None)
            .inspect_err(|error| eprintln!("zendia-setup: {name} failed to compile: {error}"))
            .ok()
    };
    let field = FIELD.replace("CORNER", &format!("{:.6}", CORNER / BOWL));
    Effects {
        bowl: field_glass_effect(&field),
        under_bowl: effect("the bowl's shadow", format!("{field}{UNDER_BOWL}")),
        light: effect("the disc", LIGHT.into()),
    }
}

/// What the stage is drawn over.
pub struct Ground<'a> {
    /// What is behind the window, as large as it, in its own px.
    pub under: &'a Image,
    /// Whether that is really the desktop. If not, nothing may shine through.
    pub real: bool,
    pub size: (f32, f32),
    /// Where the tile's middle rests in the window.
    pub middle: (f32, f32),
    pub dpr: f32,
}

impl Play {
    pub(crate) fn options_open(&self) -> bool {
        self.drawer.to > 0.5
    }

    /// Draws everything, in px from the window's top left, and notes what can be pressed.
    pub fn paint(&self, canvas: &Canvas, ground: &Ground) {
        self.kept.borrow_mut().begin();
        let Ground { size, dpr, .. } = *ground;
        let whole = self.whole.v();
        let mut hits = Vec::new();
        if whole > 0.004 {
            let save = canvas.save();
            if whole < 0.996 {
                canvas.save_layer_alpha_f(Rect::from_wh(size.0 * dpr, size.1 * dpr), whole);
            }
            self.paint_tile(canvas, ground);
            canvas.scale((dpr, dpr));
            self.paint_logo(canvas, ground);
            canvas.translate(ground.middle);
            self.paint_words(&Pen::new(canvas, dpr, &self.kept), &mut hits);
            canvas.restore_to_count(save);
        }
        *self.hits.borrow_mut() = hits;
    }

    fn paint_tile(&self, canvas: &Canvas, ground: &Ground) {
        let (pose, looks, dpr) = (self.now(), self.looks(), ground.dpr);
        let dark = looks.dark;
        let tint = coat(dark, looks.solid || looks.contrast || !ground.real);
        let material = Material {
            tint,
            tint_far: tint,
            blur: 14.0,
            saturation: 1.5,
            bevel: BEVEL,
            reach: 1.7,
            split: 0.12,
            rim: if dark { 0.42 } else { 0.75 },
            shade: if looks.contrast {
                0.8
            } else if dark {
                0.30
            } else {
                0.10
            },
            sheen: 0.0,
            fall: if dark { 0.34 } else { 0.20 },
            merge: 0.0,
        };
        let shape = Shape {
            x: (ground.middle.0 + pose.x) * dpr,
            y: (ground.middle.1 + pose.y) * dpr,
            half_w: (pose.w / 2.0).max(1.0) * dpr,
            half_h: (pose.h / 2.0).max(1.0) * dpr,
            radius: pose.corner.clamp(0.0, pose.w.min(pose.h).max(0.0) / 2.0) * dpr,
            life: pose.life.clamp(0.0, 1.0),
            clear: 0.0,
        };
        paint_glass(canvas, ground.under, &[shape], &material, None, dpr);
    }

    /// The disc and the bowl, in logical px.
    fn paint_logo(&self, canvas: &Canvas, ground: &Ground) {
        EFFECTS.with(|effects| {
            let effects = effects.get_or_init(compile);
            let (pose, middle) = (self.now(), ground.middle);
            let (x, y, r) = pose.disc_at();
            let disc = [
                middle.0 + x,
                middle.1 + y,
                (r + self.swell.v).max(0.01),
                pose.disc_life.clamp(0.0, 1.0),
            ];
            let axis = pose.axis();
            let axis = [axis.0, axis.1];
            if disc[3] > 0.003
                && let Some(effect) = &effects.light
            {
                let mut uniforms = Uniforms::new(effect);
                uniforms
                    .floats("disc", &disc)
                    .floats("axis", &axis)
                    .float("dpr", ground.dpr)
                    .float("unit", DISC)
                    .float("sun", pose.sun.clamp(0.0, 1.0))
                    .float("dim", pose.dim.clamp(0.0, 1.0))
                    .floats(
                        "touch",
                        &[middle.0 + self.touch.0, middle.1 + self.touch.1, self.light.v],
                    );
                fill(canvas, effect, &uniforms, around(disc[0], disc[1], disc[2] + SHADOW));
            }
            self.paint_bowl(canvas, ground, effects, &pose, axis);
        });
    }

    fn paint_bowl(&self, canvas: &Canvas, ground: &Ground, effects: &Effects, pose: &Pose, axis: [f32; 2]) {
        let life = pose.bowl_life.clamp(0.0, 1.0);
        if life <= 0.003 {
            return;
        }
        let scale = pose.scale.max(0.01);
        let (x, y) = (ground.middle.0 + pose.mark_x, ground.middle.1 + pose.mark_y);
        let bowl = [x, y, scale, BOWL];
        let rounded = pose.round.clamp(0.0, 1.0);
        if let Some(effect) = &effects.under_bowl {
            let mut uniforms = Uniforms::new(effect);
            uniforms
                .floats("bowl", &bowl)
                .floats("axis", &axis)
                .float("rounded", rounded)
                .float("life", life)
                .float("dpr", ground.dpr);
            fill(canvas, effect, &uniforms, around(x, y, BOWL * scale + SHADOW));
        }
        let Some(effect) = &effects.bowl else {
            return;
        };
        // Glass goes as it came: it bends, frosts and shines less until there is none.
        let tint = rgba(192.0, 153.0, 255.0, pose.bowl_tint.clamp(0.0, 1.0) * life);
        let look = FieldLook {
            material: GlassMaterial {
                tint,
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
        };
        paint_field_glass(canvas, ground.size, effect, &look, |builder| {
            let mut set = |name: &str, values: &[f32]| builder.set_uniform_float(name, values).ok();
            set("bowl", &bowl)?;
            set("axis", &axis)?;
            set("rounded", &[rounded]).map(|_| ())
        });
    }

    /// What is written, in logical px from the tile's middle.
    fn paint_words(&self, pen: &Pen, hits: &mut Vec<Hit>) {
        let (pose, looks) = (self.now(), self.looks());
        let inks = Inks::of(looks.dark, looks.contrast);
        let tile = Rect::from_xywh(pose.left(), pose.top(), pose.w, pose.h);
        let (x, y, r) = pose.disc_at();
        if self.disc_carries() {
            hits.push(Hit {
                act: Act::Disc,
                left: x - r,
                top: y - r,
                width: 2.0 * r,
                height: 2.0 * r,
                radius: r,
                label: self.disc_name().into(),
                role: Role::Button,
            });
        }
        let coming = self.coming.v();
        let leaving = self.leaving.as_ref().map(|(page, fade)| (page, fade.v()));
        let top = pose.words_top();
        pen.clipped(tile, pose.corner.max(0.0), || {
            if let Some((page, life)) = leaving {
                pen.faded(life, tile, || {
                    page.draw(pen, self, &inks, top, false, hits);
                });
            }
            pen.faded(coming, tile, || {
                self.page.draw(pen, self, &inks, top, true, hits);
            });
        });
        for (page, life) in leaving.into_iter().chain([(&self.page, coming)]) {
            if let Some(text) = &page.disc {
                let ink = thin(DISC_INK, life * pose.disc_life.clamp(0.0, 1.0));
                let words = Words::new(text.clone(), Type::new(19.0, 600).lead(24.0).spacing(-0.2), ink);
                let up = if page.raised { 14.0 } else { 0.0 };
                pen.line(&words.align(Align::Middle), x, y - up);
            }
        }
        self.paint_close(pen, &inks, &pose, hits);
        if self.by_keys
            && let Some(hit) = hits.iter().find(|hit| Some(hit.act) == self.focus)
        {
            let area = Rect::from_xywh(hit.left, hit.top, hit.width, hit.height).with_outset((4.0, 4.0));
            pen.edge(area, hit.radius + 4.0, 2.0, inks.ink);
        }
    }

    fn paint_close(&self, pen: &Pen, inks: &Inks, pose: &Pose, hits: &mut Vec<Hit>) {
        let there = pen.ease("close", if self.closable() { 1.0 } else { 0.0 }, 0.2);
        let life = there * pose.life.clamp(0.0, 1.0);
        if life <= 0.004 || self.moment() == Moment::Open {
            return;
        }
        let area = Rect::from_xywh(pose.left() + pose.w - 60.0, pose.top() + 16.0, 44.0, 44.0);
        let hovered = self.hovered() == Some(Act::Close);
        let lit = pen.ease("close lit", if hovered { 1.0 } else { 0.0 }, 0.12);
        let plate = blend(thin(inks.plate, 0.0), inks.held, lit);
        pen.circle(area.center_x(), area.center_y(), 18.0, thin(plate, life));
        pen.icon("close", 18.0, area.center_x(), area.center_y(), thin(inks.ink, life));
        if self.closable() {
            hits.push(Hit {
                act: Act::Close,
                left: area.left,
                top: area.top,
                width: 44.0,
                height: 44.0,
                radius: 22.0,
                label: self.close_name().into(),
                role: Role::Button,
            });
        }
    }
}

fn around(x: f32, y: f32, r: f32) -> Rect {
    Rect::new(x - r, y - r, x + r, y + r)
}

fn fill(canvas: &Canvas, effect: &RuntimeEffect, uniforms: &Uniforms, area: Rect) {
    let Some(shader) = effect.make_shader(uniforms.data(), &[], None) else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_shader(shader);
    canvas.draw_rect(area, &paint);
}

/// The part of the desktop's picture that is behind the window, as large as the window. `at` is where the window begins
/// in the picture, in px of the screen, and `scale` how many of the picture's px one of the screen's is.
pub fn behind(canvas: &Canvas, desktop: &Image, at: (f32, f32), scale: f32, size: (i32, i32)) -> Option<Image> {
    use skia_safe::{FilterMode, MipmapMode, SamplingOptions};
    let mut surface = zendia::ui::onboarding::stage::glass::surface_like(canvas, size.0, size.1)?;
    let to = surface.canvas();
    to.clear(skia_safe::Color::BLACK);
    let (wide, tall) = (desktop.width() as f32 / scale, desktop.height() as f32 / scale);
    let area = Rect::from_xywh(-at.0, -at.1, wide, tall);
    let sampling = SamplingOptions::new(FilterMode::Linear, MipmapMode::None);
    to.draw_image_rect_with_sampling_options(desktop, None, area, sampling, &Paint::default());
    Some(surface.image_snapshot())
}

/// Something to be glass over when the desktop can't be seen.
pub fn plain(canvas: &Canvas, dark: bool, size: (i32, i32)) -> Option<Image> {
    let mut surface = zendia::ui::onboarding::stage::glass::surface_like(canvas, size.0, size.1)?;
    let colour = if dark { 0xff1f_2030 } else { 0xffff_ffff };
    surface.canvas().clear(skia_safe::Color::new(colour));
    Some(surface.image_snapshot())
}

/// How far the stage is from the window's edges: the tile's shadow, and the disc while it is carried a little way off.
pub const MARGIN: f32 = 56.0;

/// The window that holds a tile this tall.
pub fn window_for(tallest: f32) -> (f32, f32) {
    (TILE + 2.0 * MARGIN, tallest.max(TILE).ceil() + 2.0 * MARGIN)
}

/// The tile's outline, for tests and for whoever clips to it.
pub fn outline(pose: &Pose) -> RRect {
    let area = Rect::from_xywh(pose.left(), pose.top(), pose.w, pose.h);
    RRect::new_rect_xy(area, pose.corner, pose.corner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::facts::Looks;
    use crate::pretend::Pretence;
    use skia_safe::Color;
    use zendia::ui::liquid_glass::ink::{Rgb, apca, wcag_ratio};

    fn over(ground: Rgb, ink: Ink) -> Rgb {
        let mix = |under: f32, over: f32| under + (over - under) * ink[3];
        Rgb::new(mix(ground.r, ink[0]), mix(ground.g, ink[1]), mix(ground.b, ink[2]))
    }

    /// What the tile looks like where words are, over a desktop of one colour.
    fn tile_over(desktop: Color, dark: bool) -> Rgb {
        let size = window_for(TILE);
        let whole = (size.0 as i32, size.1 as i32);
        let mut under = skia_safe::surfaces::raster_n32_premul(whole).unwrap();
        under.canvas().clear(desktop);
        let under = under.image_snapshot();
        let looks = Looks {
            dark,
            ..Looks::default()
        };
        let pretence = Pretence {
            what: "install".into(),
            ..Pretence::default()
        };
        let mut play = Play::new(pretence.facts(), looks, String::new());
        for _ in 0..200 {
            play.advance(0.016);
        }
        let mut surface = skia_safe::surfaces::raster_n32_premul(whole).unwrap();
        surface.canvas().draw_image(&under, (0.0, 0.0), None);
        let ground = Ground {
            under: &under,
            real: true,
            size,
            middle: (size.0 / 2.0, size.1 / 2.0),
            dpr: 1.0,
        };
        play.paint(surface.canvas(), &ground);
        // Beside the name, where nothing is written.
        let at = (whole.0 / 2 - 130, whole.1 / 2 + 105);
        let pixels = surface.peek_pixels().unwrap();
        let colour = pixels.get_color(at);
        Rgb::from_u8(colour.r(), colour.g(), colour.b())
    }

    #[test]
    fn words_read_on_any_desktop() {
        let desktops = [
            Color::BLACK,
            Color::WHITE,
            Color::RED,
            Color::GREEN,
            Color::BLUE,
            Color::YELLOW,
            Color::from_rgb(128, 128, 128),
        ];
        let mut poor = Vec::new();
        for dark in [false, true] {
            let inks = Inks::of(dark, false);
            for desktop in desktops {
                let tile = tile_over(desktop, dark);
                let places = [
                    ("ink", inks.ink, tile, 75.0),
                    ("soft", inks.soft, tile, 60.0),
                    ("ink on a plate", inks.ink, over(tile, inks.plate), 68.0),
                    ("soft on a plate", inks.soft, over(tile, inks.plate), 58.0),
                    ("ink on a held plate", inks.ink, over(tile, inks.held), 60.0),
                ];
                for (what, ink, ground, least) in places {
                    let ink = Rgb::new(ink[0], ink[1], ink[2]);
                    let (ratio, lc) = (wcag_ratio(ink, ground), apca(ink, ground).abs());
                    let words = format!("dark {dark} over {desktop:?}: {what} {ratio:.1}:1, Lc {lc:.0}");
                    if ratio < 4.5 || lc < least {
                        poor.push(words);
                    }
                }
            }
        }
        assert!(poor.is_empty(), "{poor:#?}");
    }
}
