/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! One frame: the valley, the window with the page in it, the glass over both, and what's written on the glass.
//!
//! Everything under the glass is drawn into a picture first, which is what the glass bends and blurs. While the sky
//! stands still, the valley itself is kept from one frame to the next, so a moving drop costs little more than itself.

use std::cell::RefCell;

use skia_safe::{BlendMode, Canvas, Color, FilterMode, Image, MipmapMode, Paint, Point, RRect, Rect, SamplingOptions};

use super::art::art;
use super::glass::{Material, Shape, Touch, paint_glass, surface_like};
use super::look::Look;
use super::motion::Piece;
use super::pen::{Kept, Pen, grey};
use super::play::{Act, Id, Play, Stage, Step};
use super::scene::{Scene, paint_scene, wash};
use super::window::Window;

/// The valley as it was drawn last, with its size and the share of the px it was drawn with.
struct Drawn {
    scene: Scene,
    size: (i32, i32),
    share: f32,
    image: Image,
}

/// What's kept of the picture between frames.
#[derive(Default)]
pub struct Easel {
    valley: RefCell<Option<Drawn>>,
}

/// What's drawn over the glass, in order.
enum Layer {
    Side,
    Words,
    Float(usize),
    Tip,
    Drop,
    Friend,
    Shot,
}

impl Play {
    pub(super) fn px(&self) -> (i32, i32) {
        let px = |v: f32| (v * self.dpr).round().max(1.0) as i32;
        (px(self.w), px(self.h))
    }

    fn shape(&self, piece: &Piece) -> Shape {
        let at = piece.shown();
        let dpr = self.dpr;
        let (half_w, half_h) = (at.w * dpr / 2.0, at.h * dpr / 2.0);
        Shape {
            x: at.x * dpr,
            y: at.y * dpr,
            half_w,
            half_h,
            radius: (at.r * dpr).min(half_w).min(half_h),
            life: piece.life.v(),
            clear: at.c,
        }
    }

    /// The box a piece fills right now, on the stage.
    pub(super) fn area(piece: &Piece) -> Rect {
        let at = piece.shown();
        Rect::from_xywh(at.left(), at.top(), at.w, at.h)
    }

    /// The whole valley, as large as the stage.
    fn valley(&self, canvas: &Canvas) -> Option<Image> {
        let (w, h) = self.px();
        // The drop lies on the ground, and its light with it.
        let at = self.drop.now();
        let (x, y) = self.to_sky(at.x, at.y + at.h / 2.0);
        let scene = self.sky.scene([x, y, (at.w / 2.0 / self.h).max(0.001)]);
        // Where the drop is only matters while its light shows.
        let scene = if scene.gem[3] == 0.0 {
            Scene {
                gem: [0.0, 0.0, 1.0, 0.0],
                ..scene
            }
        } else {
            scene
        };
        // A slow graphics card draws fewer px while the sky moves, and all of them once it rests. Behind a window, where
        // little of it shows, any card does.
        let behind_window = self.stage == Stage::Window && self.step != Step::End && self.window.is_some();
        let share = if self.sky.moving {
            (self.quality * if behind_window { 0.7 } else { 1.0 }).clamp(0.4, 1.0)
        } else {
            1.0
        };
        let mut kept = self.easel.valley.borrow_mut();
        if let Some(drawn) = kept.as_ref()
            && drawn.scene == scene
            && drawn.size == (w, h)
            && drawn.share >= share
        {
            return Some(drawn.image.clone());
        }
        let art = art()?;
        let small = |v: i32| ((v as f32 * share).round() as i32).max(1);
        let mut surface = surface_like(canvas, small(w), small(h))?;
        surface.canvas().clear(Color::TRANSPARENT);
        if self.is_flipped() {
            surface.canvas().translate((small(w) as f32, 0.0)).scale((-1.0, 1.0));
        }
        if !paint_scene(surface.canvas(), &art, small(w) as f32, small(h) as f32, &scene) {
            return None;
        }
        let mut image = surface.image_snapshot();
        if share < 1.0 {
            let mut whole = surface_like(canvas, w, h)?;
            whole.canvas().draw_image_rect_with_sampling_options(
                &image,
                None,
                Rect::from_wh(w as f32, h as f32),
                SamplingOptions::new(FilterMode::Linear, MipmapMode::None),
                &Paint::default(),
            );
            image = whole.image_snapshot();
        }
        *kept = Some(Drawn {
            scene,
            size: (w, h),
            share,
            image: image.clone(),
        });
        Some(image)
    }

    /// Takes the valley away around the address bar, as far as it has gone.
    fn dissolve(&self, canvas: &Canvas, gone: f32) {
        let (w, h) = self.px();
        let (w, h) = (w as f32, h as f32);
        let from = self.drop.aim();
        let (x, y) = if self.ending.arrived && !self.ending.over {
            (from.x * self.dpr, from.y * self.dpr)
        } else {
            (w / 2.0, h * 0.38)
        };
        let far = gone * (x.max(w - x).hypot(y.max(h - y)) + h * 0.36);
        let edge = h * 0.34;
        if far <= 0.5 {
            return;
        }
        // As smooth as the step it stands for: clear up to `far - edge`, whole from `far` on.
        let stops: Vec<f32> = (0..=8).map(|at| at as f32 / 8.0).collect();
        let share = |stop: f32| {
            let along = ((stop * far - (far - edge)) / edge).clamp(0.0, 1.0);
            along * along * (3.0 - 2.0 * along)
        };
        // Where there's something to see, not where it's clear anyway.
        let start = ((far - edge) / far).max(0.0);
        let places: Vec<f32> = stops.iter().map(|stop| start + (1.0 - start) * stop).collect();
        let inks: Vec<skia_safe::Color4f> = places
            .iter()
            .map(|place| skia_safe::Color4f::new(0.0, 0.0, 0.0, share(*place)))
            .collect();
        let colours = skia_safe::gradient::Colors::new(&inks, Some(&places[..]), skia_safe::TileMode::Clamp, None);
        let gradient = skia_safe::gradient::Gradient::new(colours, skia_safe::gradient::Interpolation::default());
        let mut paint = Paint::default();
        paint.set_blend_mode(BlendMode::DstIn);
        paint.set_shader(skia_safe::gradient::shaders::radial_gradient(
            (Point::new(x, y), far),
            &gradient,
            None,
        ));
        canvas.draw_rect(Rect::from_wh(w, h), &paint);
    }

    /// Draws the stage on `canvas`, in px from its origin. `beneath` is what's on it already, for the glass to show
    /// once the valley has gone.
    pub fn paint(&self, canvas: &Canvas, beneath: Option<&Image>) {
        self.rehearse(canvas);
        let kept = self.kept.clone();
        kept.borrow_mut().begin();
        let look = self.look();
        let gone = self.sky.now().gone.clamp(0.0, 1.0);
        let whole = Rect::from_wh(self.px().0 as f32, self.px().1 as f32);
        let Some(under) = self.paint_under(canvas, gone, &kept, &look) else {
            return;
        };
        canvas.draw_image(&under, (0.0, 0.0), None);
        // Once the valley makes way, the glass shows what's on the canvas already as well.
        let behind = if gone > 0.0
            && let Some(beneath) = beneath
            && let Some(mut both) = surface_like(canvas, under.width(), under.height())
        {
            both.canvas().clear(Color::TRANSPARENT);
            both.canvas().draw_image_rect(beneath, None, whole, &Paint::default());
            both.canvas().draw_image(&under, (0.0, 0.0), None);
            both.image_snapshot()
        } else {
            under
        };

        /* The glass, all of it as one, so pieces that come near each other run together. */
        let mut order: Vec<usize> = (0..self.floats.len()).collect();
        order.sort_by_key(|at| (self.floats[*at].z, self.floats[*at].born));
        let mut shapes: Vec<(Option<Id>, Shape)> = Vec::new();
        if let Some(window) = self.window.as_ref().filter(|_| self.side_floats()) {
            shapes.push((Some(Id::Side), self.shape(&window.win)));
        }
        for at in &order {
            let float = &self.floats[*at];
            shapes.push((Some(float.id).filter(|_| !float.leaving), self.shape(&float.piece)));
        }
        if self.drop_there {
            shapes.push((Some(Id::Drop), self.shape(&self.drop)));
        }
        if let Some(tip) = &self.tip {
            shapes.push((Some(Id::Tip), self.shape(&tip.piece)));
        }
        shapes.retain(|(_, shape)| shape.life > 0.003 && shape.half_w > 0.5 && shape.half_h > 0.5);
        let touch = shapes.iter().enumerate().find_map(|(at, (id, _))| {
            let (x, y, light) = self.touch_on((*id)?)?;
            Some(Touch {
                shape: at,
                x: x * self.dpr,
                y: y * self.dpr,
                light,
            })
        });
        let glass: Vec<Shape> = shapes.into_iter().map(|(_, shape)| shape).collect();
        let material = self.lit(|dark| Material::float(dark, self.merge.v()));
        paint_glass(canvas, &behind, &glass, &material, touch, self.dpr);

        /* What's written on it, from the back to the front. */
        let save = canvas.save();
        canvas.scale((self.dpr, self.dpr));
        let pen = Pen::new(canvas, self.dpr, &kept);
        let mut layers: Vec<(i32, Layer)> = vec![(2, Layer::Words)];
        if self.side_floats() {
            layers.push((1, Layer::Side));
        }
        layers.extend(order.iter().map(|at| (self.floats[*at].z, Layer::Float(*at))));
        if self.drop_there {
            layers.push((20, Layer::Drop));
        }
        if self.tip.is_some() {
            layers.push((19, Layer::Tip));
        }
        if self.trying.up.is_some() && self.guide.there.is_some() {
            layers.push((25, Layer::Friend));
        }
        if self.commanding.shot.is_some() {
            layers.push((26, Layer::Shot));
        }
        layers.sort_by_key(|(z, _)| *z);
        for (_, layer) in layers {
            match layer {
                Layer::Side => self.paint_side(&pen, &look),
                Layer::Words => self.paint_words(&pen, &look),
                Layer::Float(at) => self.paint_float(&pen, &self.floats[at], &look),
                Layer::Tip => self.paint_tip(&pen, &look),
                Layer::Drop => self.paint_drop(&pen, &look),
                Layer::Friend => self.paint_friend(&pen),
                Layer::Shot => self.paint_shot(&pen, &look),
            }
        }
        self.paint_focus(&pen, &look);
        canvas.restore_to_count(save);
    }

    /// Whether the sidebar is still a loose piece of glass, and not yet a window's.
    fn side_floats(&self) -> bool {
        self.window
            .as_ref()
            .is_some_and(|window| self.stage == Stage::Slot && window.glass.v() <= 0.0)
    }

    /// A material between night's and day's, as far as the sun has got.
    fn lit(&self, of: impl Fn(bool) -> Material) -> Material {
        let day = self.day.v();
        match day {
            day if day <= 0.0 => of(true),
            day if day >= 1.0 => of(false),
            day => of(true).towards(&of(false), day),
        }
    }

    /// Everything that lies under the glass: the valley, and the window with its page and its sidebar.
    fn paint_under(&self, canvas: &Canvas, gone: f32, kept: &RefCell<Kept>, look: &Look) -> Option<Image> {
        let (w, h) = self.px();
        let valley = if gone < 0.999 { self.valley(canvas) } else { None };
        let window = self
            .window
            .as_ref()
            .filter(|window| window.life.v() > 0.0 && !self.side_floats());
        if let (Some(valley), None, true) = (&valley, window, gone <= 0.0) {
            return Some(valley.clone());
        }
        let mut surface = surface_like(canvas, w, h)?;
        let under = surface.canvas();
        under.clear(Color::TRANSPARENT);
        if let Some(valley) = &valley {
            under.draw_image(valley, (0.0, 0.0), None);
            if gone > 0.0 {
                self.dissolve(under, gone);
            }
        }
        if let (Some(window), Some(valley)) = (window, &valley) {
            let whole = Rect::from_wh(w as f32, h as f32);
            let layer = (window.life.v() < 0.996).then(|| under.save_layer_alpha_f(whole, window.life.v()));
            let share = window.glass.v();
            let colours = self.sky.colours();
            let material = self.lit(|dark| {
                let window = Material::window(dark, wash(&colours, dark, gone));
                if share >= 1.0 {
                    window
                } else {
                    Material::float(dark, 0.0).towards(&window, share)
                }
            });
            let save = under.save();
            self.clip_pages(under, window);
            paint_glass(under, valley, &[self.shape(&window.win)], &material, None, self.dpr);
            under.restore_to_count(save);
            let save = under.save();
            under.scale((self.dpr, self.dpr));
            let mut pen = Pen::new(under, self.dpr, kept);
            pen.live = self.step != Step::End;
            self.paint_pages(&pen, look);
            self.paint_side(&pen, look);
            under.restore_to_count(save);
            if let Some(layer) = layer {
                under.restore_to_count(layer);
            }
        }
        Some(surface.image_snapshot())
    }

    /// Keeps the window's glass from being drawn behind its pages. They're solid, and glass that large costs a lot.
    fn clip_pages(&self, canvas: &Canvas, window: &Window) {
        let first = window.kind.is_some().then_some(&window.page);
        for page in first.into_iter().chain(window.second.as_ref()) {
            let inside = Self::area(page).with_inset((2.0, 2.0));
            if inside.width() < 16.0 || inside.height() < 16.0 {
                continue;
            }
            let (inside, _) = skia_safe::Matrix::scale((self.dpr, self.dpr)).map_rect(inside);
            let round = 8.0 * self.dpr;
            canvas.clip_rrect(
                RRect::new_rect_xy(inside, round, round),
                skia_safe::ClipOp::Difference,
                true,
            );
        }
    }

    fn paint_pages(&self, pen: &Pen, look: &Look) {
        let Some(window) = &self.window else {
            return;
        };
        let pages = [(Some(&window.page), false), (window.second.as_ref(), true)];
        for (page, second) in pages.into_iter().filter_map(|(page, second)| Some((page?, second))) {
            let area = Self::area(page);
            if area.left >= self.w || area.width() < 2.0 || (window.kind.is_none() && !second) {
                continue;
            }
            pen.shadow(area, 8.0, 1.0, 7.0, grey(0.0, 0.16));
            self.paint_page(pen, area, 8.0, second, pen.live, look);
        }
    }

    /// The page, or the one beside it, wherever `area` is.
    fn paint_page(&self, pen: &Pen, area: Rect, radius: f32, second: bool, live: bool, look: &Look) {
        let Some(window) = &self.window else {
            return;
        };
        let canvas = pen.canvas;
        let save = canvas.save();
        canvas.clip_rrect(
            RRect::new_rect_xy(area, radius, radius),
            skia_safe::ClipOp::Intersect,
            true,
        );
        canvas.translate((area.left, area.top));
        let mut inner = pen.again();
        inner.live = live;
        if second {
            window.paint_second(&inner, area.width(), area.height(), look);
        } else {
            let size = (self.w, self.h);
            let hot = |act: &Act| self.hot(act);
            window.paint_page(&inner, area.width(), area.height(), size, look, &self.wiping, live, hot);
        }
        canvas.restore_to_count(save);
    }

    fn paint_side(&self, pen: &Pen, look: &Look) {
        let low = self.narrow();
        let Some(window) = self.window.as_ref().filter(|_| !low || self.stage == Stage::Slot) else {
            return;
        };
        let picking = self.step == Step::Apps;
        window.paint_side(pen, &self.facts.sites, picking, low, look, |act| self.hot(act));
    }

    /// The picture that was taken of the page, on its way to the downloads.
    fn paint_shot(&self, pen: &Pen, look: &Look) {
        let (Some(shot), Some(window)) = (&self.commanding.shot, &self.window) else {
            return;
        };
        let area = Self::area(shot);
        let life = shot.life.v();
        let page = window.page.now();
        let round = shot.now().r;
        pen.faded(life, area.with_outset((24.0, 24.0)), || {
            pen.shadow(area, round, 8.0, 24.0, grey(0.0, 0.34));
            let save = pen.canvas.save();
            pen.canvas.clip_rrect(
                RRect::new_rect_xy(area, round, round),
                skia_safe::ClipOp::Intersect,
                true,
            );
            pen.canvas.translate((area.left, area.top));
            pen.canvas
                .scale((area.width() / page.w.max(1.0), area.height() / page.h.max(1.0)));
            let mut inner = pen.again();
            inner.live = false;
            self.paint_page(&inner, Rect::from_wh(page.w, page.h), 0.0, false, false, look);
            pen.canvas.restore_to_count(save);
        });
    }

    fn paint_friend(&self, pen: &Pen) {
        let (Some(someone), Some(up), Some(there)) = (&self.guide.someone, &self.trying.up, &self.guide.there) else {
            return;
        };
        let (size, x, y) = self.friend_place();
        let page = self.page_box();
        let ducked = (1.0 - up.v()) * size * 1.15;
        // It stands behind the page's lower edge when it ducks.
        let area = Rect::from_xywh(page.left(), page.top(), page.w, page.h);
        pen.clipped(area, 8.0, || {
            let place = Rect::from_xywh(x - size / 2.0, y - size / 2.0 + ducked, size, size);
            pen.faded(there.v(), place.with_outset((20.0, 20.0)), || {
                let save = pen.canvas.save();
                pen.canvas.translate((place.left, place.top));
                someone.paint(pen.canvas, size, self.dpr);
                pen.canvas.restore_to_count(save);
            });
        });
    }

    /// A ring round what the keyboard is at.
    fn paint_focus(&self, pen: &Pen, look: &Look) {
        let Some(focus) = self
            .focus
            .as_ref()
            .filter(|focus| self.by_keys && !self.is_field(focus))
        else {
            return;
        };
        let found = self
            .kept
            .borrow()
            .hits
            .iter()
            .rev()
            .find(|hit| hit.act == *focus)
            .map(|hit| (hit.area, hit.radius));
        if let Some((area, radius)) = found {
            let radius = radius.min(area.width().min(area.height()) / 2.0);
            pen.edge(area.with_outset((5.5, 5.5)), radius + 5.5, 2.5, look.ink);
        }
    }
}
