/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The ads, and wiping them off with the drop. They're the kinds people meet every day, and the kinds a blocker really
//! takes away: a banner, a square in the text, a skyscraper, a video, and a warning that isn't one.

use std::cell::RefCell;

use skia_safe::{BlendMode, ClipOp, PaintCap, PaintStyle, PathBuilder, Rect, Surface};

use super::cue::Cue;
use super::glass::surface_like;
use super::motion::{Feel, Goal, Spring};
use super::pen::{Align, Ink, Pen, Type, Words, grey, hex, thin};
use super::play::{Act, Bar, Id, Inside, Key, Phrase, Play, Step};
use super::window::Page;

/// How far apart the points are that say how much has been wiped.
const CELL: f32 = 28.0;
/// Once this much of them is left, the rest goes by itself.
const ENOUGH: f32 = 0.36;

/// The layer the ads are on, which the drop clears.
struct Layer {
    surface: Surface,
    size: (f32, f32),
    dpr: f32,
}

#[derive(Default)]
pub struct Wiping {
    /// Whether the page has its ads.
    pub on: bool,
    over: bool,
    /// Whether the drop is in the hand.
    pub held: bool,
    /// Where it was let go.
    at: Option<(f32, f32)>,
    last: Option<(f32, f32)>,
    cells: Vec<(f32, f32)>,
    all: usize,
    page: (f32, f32),
    /// Where it has rubbed and the layer doesn't show it yet: middles and a radius, on the page.
    rubs: RefCell<Vec<(f32, f32, f32)>>,
    layer: RefCell<Option<Layer>>,
    wave: Option<Spring>,
}

impl Wiping {
    pub fn resized(&mut self) {
        // The ads are painted for a size, so half-wiped ones start over.
        if self.on && !self.over {
            self.start(self.page);
        }
    }

    fn start(&mut self, page: (f32, f32)) {
        *self = Self {
            on: true,
            page,
            ..Self::default()
        };
        for ad in ads_for(page.0, page.1) {
            let mut x = ad.x + CELL / 2.0;
            while x < ad.x + ad.w {
                let mut y = ad.y + CELL / 2.0;
                while y < ad.y + ad.h {
                    self.cells.push((x, y));
                    y += CELL;
                }
                x += CELL;
            }
        }
        self.all = self.cells.len();
    }

    /// Wipes along to (`x`, `y`) on the page. True once enough has gone.
    fn rub(&mut self, x: f32, y: f32, radius: f32) -> bool {
        let (fx, fy) = self.last.unwrap_or((x, y));
        let parts = ((x - fx).hypot(y - fy) / (radius * 0.3)).ceil().max(1.0) as usize;
        let mut rubs = self.rubs.borrow_mut();
        for part in 0..=parts {
            let share = part as f32 / parts as f32;
            let (cx, cy) = (fx + (x - fx) * share, fy + (y - fy) * share);
            rubs.push((cx, cy, radius));
            self.cells.retain(|(ax, ay)| (ax - cx).hypot(ay - cy) >= radius);
        }
        drop(rubs);
        self.last = Some((x, y));
        (self.cells.len() as f32) < self.all as f32 * ENOUGH
    }

    pub fn step(&mut self, dt: f32, still: bool) -> bool {
        let Some(wave) = &mut self.wave else {
            return false;
        };
        if !still && wave.step(dt) {
            return true;
        }
        self.wave = None;
        self.on = false;
        *self.layer.borrow_mut() = None;
        true
    }

    /// Draws what's left of the ads over the page.
    pub fn paint(&self, pen: &Pen, w: f32, h: f32) {
        if !self.on {
            return;
        }
        let mut layer = self.layer.borrow_mut();
        let fits = |layer: &Layer| layer.size == (w, h) && layer.dpr == pen.dpr;
        if !layer.as_ref().is_some_and(fits) {
            // While the page is still arriving its size changes with every frame, and only the pieces move.
            let settled = (w - self.page.0).abs() < 0.6 && (h - self.page.1).abs() < 0.6;
            if !settled {
                return self.paint_ads(pen, w, h);
            }
            let px = |v: f32| (v * pen.dpr).round() as i32;
            let Some(mut surface) = surface_like(pen.canvas, px(w), px(h)) else {
                return;
            };
            let canvas = surface.canvas();
            canvas.clear(skia_safe::Color::TRANSPARENT);
            canvas.scale((pen.dpr, pen.dpr));
            self.paint_ads(&pen.on(canvas), w, h);
            *layer = Some(Layer {
                surface,
                size: (w, h),
                dpr: pen.dpr,
            });
        }
        let Some(layer) = layer.as_mut() else {
            return;
        };
        let mut rubs = self.rubs.borrow_mut();
        if !rubs.is_empty() {
            let mut clear = Pen::paint(grey(0.0, 1.0));
            clear.set_blend_mode(BlendMode::Clear);
            for (x, y, radius) in rubs.drain(..) {
                layer.surface.canvas().draw_circle((x, y), radius, &clear);
            }
        }
        let image = layer.surface.image_snapshot();
        let save = pen.canvas.save();
        if let Some(wave) = &self.wave {
            // What's left of them runs off to the side.
            let left = wave.v.clamp(0.0, 1.0) * w;
            pen.canvas
                .clip_rect(Rect::new(left, 0.0, w, h), ClipOp::Intersect, true);
        }
        pen.stamp(&image, Rect::from_wh(w, h), 1.0);
        pen.canvas.restore_to_count(save);
    }

    fn paint_ads(&self, pen: &Pen, w: f32, h: f32) {
        for ad in ads_for(w, h) {
            ad.paint(pen);
        }
    }
}

/* The moment */

impl Play {
    pub(super) fn wipe(&mut self) {
        let page = self.page_box();
        self.wiping.start((page.w, page.h));
        if let Some(window) = &mut self.window {
            window.show(Page::Article);
        }
        self.drop.feel(Feel(0.7, 0.24));
        self.fill(Some(Inside::Wipe), None, 0.42);
        self.clue = Phrase::new("Drag it\nover the ads");
        self.focus_on(Act::Wipe);
    }

    /// How large it is as a lens over the page, and where it waits below it.
    fn lens(&self) -> (f32, Goal) {
        let page = self.page_box();
        let size = (page.w * 0.36).min(page.h * 0.3).min(158.0);
        let (room, foot) = self.ground_box();
        let rest = (room - foot - 12.0).min(116.0);
        let y = self.h - foot - (room - foot) / 2.0;
        (size, Goal::round(self.w / 2.0, y, rest).clear(0.7))
    }

    pub(super) fn arrange_ads(&mut self) {
        let page = self.page_box();
        let sized = (self.wiping.page.0 - page.w).abs() > 0.6 || (self.wiping.page.1 - page.h).abs() > 0.6;
        if self.wiping.over {
            return self.arrange_bar();
        }
        if sized {
            self.wiping.start((page.w, page.h));
        }
        if self.wiping.held {
            return;
        }
        let (size, rest) = self.lens();
        self.drop_to(match self.wiping.at {
            Some((x, y)) => Goal::round(x, y, size).clear(1.0),
            None => rest,
        });
    }

    fn rub_page(&mut self) {
        let page = self.page_box();
        let at = self.drop.aim();
        let (size, _) = self.lens();
        let settled = self.piece_page_there();
        if settled && self.wiping.rub(at.x - page.left(), at.y - page.top(), size * 0.47) {
            self.wiped();
        }
    }

    fn piece_page_there(&self) -> bool {
        self.window.as_ref().is_some_and(|window| {
            let (now, to) = (window.page.now(), window.page.aim());
            (now.x - to.x).abs() < 2.0 && (now.w - to.w).abs() < 2.0
        })
    }

    pub(super) fn wipe_from(&mut self, _x: f32, _y: f32) {
        if self.wiping.over {
            return;
        }
        self.wiping.held = true;
        self.wiping.last = None;
        self.clue.change("", 0.0);
        let (size, _) = self.lens();
        let at = self.drop.aim();
        self.drop
            .feel(Feel(0.3, 0.1))
            .to(Goal::round(at.x, at.y, size).clear(1.0));
        self.rub_page();
    }

    pub(super) fn wipe_to(&mut self, x: f32, y: f32) {
        if self.wiping.over {
            return;
        }
        let at = self.drop.aim();
        let to = Goal {
            x: x - self.grab.0,
            y: y - self.grab.1,
            ..at
        };
        self.drop.feel(Feel(0.09, 0.0)).to(to);
        self.rub_page();
    }

    pub(super) fn wipe_rests(&mut self) {
        if self.wiping.held {
            let at = self.drop.aim();
            self.wiping.at = Some((at.x, at.y));
            self.wiping.held = false;
        }
    }

    pub(super) fn wiped(&mut self) {
        if std::mem::replace(&mut self.wiping.over, true) {
            return;
        }
        self.sound(Cue::Clear);
        self.dragged = None;
        self.wiping.held = false;
        let mut wave = Spring::new(0.0, Feel(0.8, 0.0), 1.0);
        wave.to = 1.0;
        self.wiping.wave = Some(wave);
        self.under(
            Bar::new("uBlock Origin is built in, so it does this for you from now on.").go(Act::Go(Step::Errand)),
        );
        self.focus_on(Act::Go(Step::Errand));
    }

    pub(super) fn wipe_key(&mut self, key: Key) -> bool {
        let wipes = matches!(key, Key::Enter | Key::Char(' ')) && !self.wiping.over && self.focus == Some(Act::Wipe);
        if wipes {
            self.press_glass(Id::Drop, self.drop.now().x, self.drop.now().y);
            self.release_glass();
            self.clue.change("", 0.0);
            self.wiped();
        }
        wipes
    }
}

/* The ads themselves. Each is drawn at its own size. */

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Mattress,
    Sofa,
    Quiet,
    Drive,
    Repair,
}

pub struct Ad {
    kind: Kind,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    k: f32,
}

fn ads_for(w: f32, h: f32) -> Vec<Ad> {
    let narrow = w < 600.0;
    let s = (w / 980.0).clamp(0.62, 1.15).min(h / 660.0);
    let k = if narrow { (h / 760.0).min(0.72) } else { s };
    let (top, foot) = ((104.0 * s).max(62.0), (70.0 * s).max(54.0));
    let ad = |kind, x, y, w, h, k| Ad { kind, x, y, w, h, k };
    let mut ads = vec![ad(Kind::Mattress, 0.0, 0.0, w, top, s)];
    if narrow {
        ads.push(ad(Kind::Sofa, w - 320.0 * k - 14.0, h * 0.33, 320.0 * k, 290.0 * k, k));
        ads.push(ad(
            Kind::Drive,
            12.0,
            h - foot - 191.0 * k - 14.0,
            340.0 * k,
            191.0 * k,
            k,
        ));
    } else {
        ads.push(ad(Kind::Sofa, w * 0.465, h * 0.35, 320.0 * k, 290.0 * k, k));
        ads.push(ad(Kind::Quiet, w - 198.0 * s, h * 0.2, 172.0 * s, h * 0.64, s));
        ads.push(ad(Kind::Drive, w * 0.035, h * 0.555, 340.0 * k, 191.0 * k, k));
    }
    ads.push(ad(Kind::Repair, 0.0, h - foot, w, foot, s.min((w - 20.0) / 590.0)));
    ads
}

fn put(pen: &Pen, text: &str, x: f32, y: f32, size: f32, weight: i32, ink: Ink, align: Align, spacing: f32) {
    let words = Words::new(text, Type::new(size, weight).spacing(spacing), ink).align(align);
    pen.standing(&words, x, y);
}

fn left(pen: &Pen, text: &str, x: f32, y: f32, size: f32, weight: i32, ink: Ink) {
    put(pen, text, x, y, size, weight, ink, Align::Left, 0.0);
}

fn middle(pen: &Pen, text: &str, x: f32, y: f32, size: f32, weight: i32, ink: Ink) {
    put(pen, text, x, y, size, weight, ink, Align::Middle, 0.0);
}

fn push(pen: &Pen, text: &str, area: Rect, back: Ink, ink: Ink) {
    pen.plate(area, area.height() / 2.0, back);
    middle(pen, text, area.center_x(), area.center_y() + 5.0, 14.5, 650, ink);
}

fn at(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_xywh(x, y, w, h)
}

/// The little corner every ad has.
fn corner(pen: &Pen, right: f32, top: f32) {
    pen.plate(at(right - 42.0, top, 42.0, 17.0), 3.0, grey(1.0, 0.86));
    let ink = hex(0x55525f);
    left(pen, "Ad", right - 36.0, top + 12.5, 10.5, 600, ink);
    let mut line = Pen::paint(ink);
    line.set_style(PaintStyle::Stroke);
    line.set_stroke_width(1.4);
    line.set_stroke_cap(PaintCap::Round);
    pen.canvas
        .draw_line((right - 13.0, top + 5.5), (right - 7.0, top + 11.5), &line);
    pen.canvas
        .draw_line((right - 7.0, top + 5.5), (right - 13.0, top + 11.5), &line);
}

impl Ad {
    pub fn paint(&self, pen: &Pen) {
        let round = if self.kind == Kind::Drive { 12.0 * self.k } else { 0.0 };
        let area = at(self.x, self.y, self.w, self.h);
        if self.kind != Kind::Mattress {
            pen.shadow(area, round, 6.0, 26.0, grey(0.0, 0.34));
        }
        let save = pen.canvas.save();
        pen.clipped(area, round, || {
            pen.canvas.translate((self.x, self.y));
            pen.canvas.scale((self.k, self.k));
            paint_ad(pen, self.kind, self.w / self.k, self.h / self.k, 20.0 / self.k);
        });
        pen.canvas.restore_to_count(save);
    }
}

/// Draws an ad `w` by `h` of its own px at the canvas's origin. `skip` is room for a way out of the page.
pub fn paint_ad(pen: &Pen, kind: Kind, w: f32, h: f32, skip: f32) {
    match kind {
        Kind::Mattress => mattress(pen, w, h, skip),
        Kind::Sofa => sofa(pen, w, h),
        Kind::Quiet => quiet(pen, w, h),
        Kind::Drive => drive(pen, w, h),
        Kind::Repair => repair(pen, w, h),
    }
}

fn mattress(pen: &Pen, w: f32, h: f32, skip: f32) {
    pen.plate(at(0.0, 0.0, w, h), 0.0, hex(0xf3f1f7));
    let roomy = (w - 728.0) / 2.0 > skip;
    let long = if roomy { 728.0 } else { (w - 12.0 - skip).min(728.0) };
    let from = if roomy { (w - 728.0) / 2.0 } else { 12.0 };
    pen.canvas.translate((from, (h - 84.0) / 2.0));
    pen.clipped(at(0.0, 0.0, long, 84.0), 0.0, || {
        pen.washed(
            at(0.0, 0.0, long, 84.0),
            0.0,
            (0.0, 0.0),
            (728.0, 0.0),
            &[hex(0x1a2357), hex(0x3445a3)],
        );
        pen.circle(176.0, 22.0, 11.0, hex(0xffe9b0));
        pen.circle(181.0, 18.0, 10.0, hex(0x222c66));
        for (x, y, r) in [
            (22.0, 16.0, 1.3),
            (58.0, 26.0, 1.0),
            (102.0, 13.0, 1.4),
            (140.0, 30.0, 1.0),
            (205.0, 44.0, 1.2),
        ] {
            pen.circle(x, y, r, hex(0xcdd5ff));
        }
        for (index, (fill, y)) in [(0x8f9cf0, 66.0), (0xc6cdff, 52.0), (0xffffff, 38.0)]
            .into_iter()
            .enumerate()
        {
            let inset = index as f32 * 3.0;
            pen.plate(at(24.0 + inset, y, 146.0 - 2.0 * inset, 13.0), 6.0, hex(fill));
            for line in 0..9 {
                let x = 40.0 + 14.0 * line as f32;
                pen.plate(at(x, y + 3.0, 1.5, 7.0), 0.0, thin(hex(0x1a2357), 0.13));
            }
        }
        pen.plate(at(34.0, 27.0, 44.0, 13.0), 6.5, hex(0xffd84d));
        let x = if roomy { 226.0 } else { 200.0 };
        put(
            pen,
            "The big mattress sale",
            x,
            41.0,
            28.0,
            700,
            grey(1.0, 1.0),
            Align::Left,
            -0.6,
        );
        left(pen, "Ends tonight. Again.", x + 1.0, 63.0, 15.5, 500, hex(0xc6cdff));
        if long > x + 450.0 {
            push(
                pen,
                "Shop now",
                at(long - 140.0, 24.0, 114.0, 38.0),
                hex(0xffd84d),
                hex(0x1a2357),
            );
        }
        corner(pen, long, 0.0);
    });
}

fn sofa(pen: &Pen, w: f32, h: f32) {
    pen.plate(at(0.0, 0.0, w, h), 0.0, hex(0xf6c65c));
    pen.plate(at(0.0, 214.0, w, h - 214.0), 0.0, hex(0xeeb03c));
    put(
        pen,
        "Half-price sofas",
        20.0,
        50.0,
        31.0,
        700,
        hex(0x3a1a10),
        Align::Left,
        -0.9,
    );
    left(
        pen,
        "Until Sunday. Then until next Sunday.",
        21.0,
        73.0,
        14.0,
        500,
        hex(0x6d3a1c),
    );
    pen.canvas
        .draw_oval(at(32.0, 217.0, 256.0, 18.0), &Pen::paint(thin(hex(0x5a2d0a), 0.22)));
    let boxed = |x, y, w, h, r, ink| pen.plate(at(x, y, w, h), r, hex(ink));
    boxed(66.0, 204.0, 9.0, 20.0, 3.0, 0x5a2a14);
    boxed(245.0, 204.0, 9.0, 20.0, 3.0, 0x5a2a14);
    boxed(58.0, 112.0, 204.0, 84.0, 24.0, 0xa93a2a);
    boxed(66.0, 118.0, 92.0, 60.0, 16.0, 0xbd4936);
    boxed(162.0, 118.0, 92.0, 60.0, 16.0, 0xbd4936);
    boxed(62.0, 164.0, 98.0, 32.0, 12.0, 0xd15a43);
    boxed(160.0, 164.0, 98.0, 32.0, 12.0, 0xd15a43);
    boxed(52.0, 190.0, 216.0, 19.0, 9.0, 0x98301f);
    boxed(36.0, 140.0, 38.0, 70.0, 18.0, 0xbd4936);
    boxed(246.0, 140.0, 38.0, 70.0, 18.0, 0xbd4936);
    let save = pen.canvas.save();
    pen.canvas.translate((98.0, 152.0));
    pen.canvas.rotate(-11.5, None);
    boxed(-20.0, -17.0, 40.0, 34.0, 9.0, 0xffe7ae);
    pen.canvas.restore_to_count(save);
    pen.circle(276.0, 115.0, 31.0, hex(0xfff7e2));
    middle(pen, "from", 276.0, 107.0, 11.5, 500, hex(0x6d3a1c));
    put(pen, "€299", 276.0, 126.0, 19.0, 700, hex(0xa93a2a), Align::Middle, -0.4);
    push(
        pen,
        "See the sofas",
        at(20.0, 238.0, 132.0, 36.0),
        hex(0x3a1a10),
        hex(0xfff2d6),
    );
    corner(pen, w, 0.0);
}

fn quiet(pen: &Pen, w: f32, h: f32) {
    pen.washed(
        at(0.0, 0.0, w, h),
        0.0,
        (0.0, 0.0),
        (0.0, h),
        &[hex(0xee5a86), hex(0xc92f63)],
    );
    let white = grey(1.0, 1.0);
    put(pen, "Hear", 18.0, 60.0, 36.0, 700, white, Align::Left, -1.2);
    put(pen, "nothing.", 18.0, 96.0, 36.0, 700, white, Align::Left, -1.2);
    let (x, y) = (w / 2.0, (h * 0.53).max(206.0));
    let ring = |ink: Ink, wide: f32| {
        let mut paint = Pen::paint(ink);
        paint.set_style(PaintStyle::Stroke);
        paint.set_stroke_width(wide);
        paint.set_stroke_cap(PaintCap::Round);
        paint
    };
    for radius in [84.0, 68.0] {
        pen.canvas.draw_circle((x, y), radius, &ring(grey(1.0, 0.16), 2.0));
    }
    pen.canvas.draw_arc(
        at(x - 45.0, y - 45.0, 90.0, 90.0),
        176.4,
        187.2,
        false,
        &ring(white, 11.0),
    );
    for side in [-1.0, 1.0] {
        pen.plate(at(x + side * 45.0 - 13.0, y - 2.0, 26.0, 50.0), 12.0, white);
        pen.plate(at(x + side * 34.0 - 6.0, y + 3.0, 12.0, 40.0), 6.0, hex(0x5c1230));
    }
    middle(pen, "Headphones,", x, h - 82.0, 15.0, 500, hex(0xffe3ec));
    middle(pen, "40% off", x, h - 63.0, 15.0, 650, white);
    push(
        pen,
        "Buy now",
        at(x - 54.0, h - 50.0, 108.0, 34.0),
        white,
        hex(0xa81f4e),
    );
    corner(pen, w, 0.0);
}

fn drive(pen: &Pen, w: f32, h: f32) {
    pen.washed(
        at(0.0, 0.0, w, h),
        0.0,
        (0.0, 0.0),
        (0.0, 120.0),
        &[hex(0x3a2a55), hex(0xa4486a), hex(0xf2936b)],
    );
    pen.circle(236.0, 96.0, 27.0, hex(0xffd9a0));
    let hill = |ink: u32, points: [(f32, f32); 5]| {
        let mut path = PathBuilder::new();
        path.move_to((0.0, h));
        path.line_to(points[0]);
        for pair in points.windows(2) {
            let ((a, b), (x, y)) = (pair[0], pair[1]);
            let half = (a + x) / 2.0;
            path.cubic_to((half, b), (half, y), (x, y));
        }
        path.line_to((w, h));
        path.close();
        pen.canvas.draw_path(&path.detach(), &Pen::paint(hex(ink)));
    };
    hill(
        0x7a3558,
        [(0.0, 86.0), (70.0, 66.0), (150.0, 98.0), (250.0, 74.0), (340.0, 94.0)],
    );
    hill(
        0x4a2346,
        [
            (0.0, 112.0),
            (90.0, 102.0),
            (200.0, 118.0),
            (340.0, 104.0),
            (340.0, 104.0),
        ],
    );
    pen.plate(at(0.0, 134.0, w, h - 134.0), 0.0, hex(0x251327));
    let mut x = -8.0;
    while x < w {
        pen.plate(at(x, 151.0, 24.0, 2.5), 0.0, hex(0xffd9a0));
        x += 44.0;
    }
    let mut car = PathBuilder::new();
    car.move_to((78.0, 134.0));
    car.line_to((78.0, 119.0));
    car.quad_to((80.0, 111.0), (94.0, 110.0));
    car.line_to((112.0, 96.0));
    car.quad_to((117.0, 92.0), (126.0, 92.0));
    car.line_to((158.0, 92.0));
    car.quad_to((166.0, 92.0), (172.0, 98.0));
    car.line_to((184.0, 109.0));
    car.quad_to((207.0, 111.0), (209.0, 122.0));
    car.line_to((209.0, 134.0));
    car.close();
    pen.canvas.draw_path(&car.detach(), &Pen::paint(hex(0xf4502f)));
    pen.poly(
        hex(0xffe6cf),
        &[(108.0, 109.0), (119.0, 99.0), (138.0, 98.0), (138.0, 109.0)],
    );
    pen.poly(
        hex(0xffe6cf),
        &[(143.0, 98.0), (158.0, 98.0), (171.0, 109.0), (143.0, 109.0)],
    );
    for x in [104.0, 183.0] {
        pen.circle(x, 134.0, 13.0, hex(0x150a18));
        pen.circle(x, 134.0, 5.5, hex(0xc9b7c9));
    }
    pen.plate(at(201.0, 116.0, 8.0, 5.0), 2.0, hex(0xfff2c4));
    pen.washed(
        at(0.0, 120.0, w, h - 120.0),
        0.0,
        (0.0, 120.0),
        (0.0, h),
        &[grey(0.0, 0.0), grey(0.0, 0.62)],
    );
    pen.plate(at(12.0, 12.0, 72.0, 21.0), 5.0, grey(0.0, 0.55));
    middle(pen, "Ad 1 of 3", 48.0, 27.0, 12.0, 600, hex(0xffd21f));
    let white = grey(1.0, 1.0);
    pen.plate(at(14.0, 160.0, 4.0, 13.0), 0.0, white);
    pen.plate(at(21.0, 160.0, 4.0, 13.0), 0.0, white);
    left(pen, "0:07", 34.0, 171.0, 12.0, 500, white);
    pen.plate(at(236.0, 154.0, 92.0, 24.0), 5.0, grey(0.0, 0.7));
    middle(pen, "Skip in 28", 282.0, 170.5, 12.5, 600, white);
    pen.plate(at(0.0, h - 5.0, w, 5.0), 0.0, grey(1.0, 0.35));
    pen.plate(at(0.0, h - 5.0, w * 0.2, 5.0), 0.0, hex(0xffd21f));
}

fn repair(pen: &Pen, w: f32, h: f32) {
    let red = hex(0xd92d20);
    pen.plate(at(0.0, 0.0, w, h), 0.0, grey(1.0, 1.0));
    pen.plate(at(0.0, 0.0, w, 3.0), 0.0, red);
    pen.canvas.translate(((w - 570.0) / 2.0, h / 2.0 + 1.0));
    let mut sign = PathBuilder::new();
    sign.move_to((24.0, -15.0));
    sign.line_to((42.0, 14.0));
    sign.line_to((6.0, 14.0));
    sign.close();
    let mut paint = Pen::paint(red);
    paint.set_style(PaintStyle::StrokeAndFill);
    paint.set_stroke_width(5.0);
    paint.set_stroke_join(skia_safe::PaintJoin::Round);
    pen.canvas.draw_path(&sign.detach(), &paint);
    pen.plate(at(22.3, -8.0, 3.4, 13.0), 1.7, grey(1.0, 1.0));
    pen.circle(24.0, 10.0, 2.1, grey(1.0, 1.0));
    put(
        pen,
        "Your computer has 3 problems",
        62.0,
        -1.0,
        20.0,
        700,
        hex(0x1d1b22),
        Align::Left,
        -0.3,
    );
    left(
        pen,
        "Repair it before you go on reading.",
        62.0,
        18.0,
        14.0,
        500,
        hex(0x625e6d),
    );
    push(
        pen,
        "Repair now",
        at(440.0, -19.0, 124.0, 38.0),
        hex(0x12813f),
        grey(1.0, 1.0),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wiping_over_all_of_them_is_enough_and_a_touch_is_not() {
        let mut wiping = Wiping::default();
        wiping.start((900.0, 640.0));
        assert!(!wiping.rub(20.0, 20.0, 60.0));
        let mut done = false;
        for row in 0..8 {
            let y = 40.0 + 80.0 * row as f32;
            for x in 0..19 {
                done |= wiping.rub(50.0 * x as f32, y, 60.0);
            }
        }
        assert!(done);
    }

    #[test]
    fn a_resize_starts_half_wiped_ads_over() {
        let mut wiping = Wiping::default();
        wiping.start((900.0, 640.0));
        wiping.rub(100.0, 30.0, 60.0);
        let left = wiping.cells.len();
        wiping.resized();
        assert!(wiping.cells.len() > left && wiping.rubs.borrow().is_empty());
    }
}
