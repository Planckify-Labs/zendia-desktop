/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What's written on each piece of glass, and what can be pressed there.

use skia_safe::{PaintCap, PathBuilder, Rect};

use super::ads;
use super::field::Field;
use super::keys::{Cap, SPACE_KEYS, Tap};
use super::look::{GO, Look, ON_GO};
use super::motion::Piece;
use super::pen::{Align, Hit, Ink, Pen, Role, Type, Words, blend, grey, thin};
use super::play::{Act, Bar, Float, Id, Inside, Pick, Play, SourceLook, What};

/// What a bar has in it, and where, from its own top left.
pub struct LaidBar {
    pub w: f32,
    pub h: f32,
    said: Rect,
    small: Option<Rect>,
    picks: Vec<Rect>,
    press: Option<Rect>,
    go: Option<Rect>,
    text: f32,
    middle: bool,
}

const BUTTON: f32 = 44.0;

fn at(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_xywh(x, y, w, h)
}

fn round(x: f32, y: f32, size: f32) -> Rect {
    at(x - size / 2.0, y - size / 2.0, size, size)
}

/// Lays boxes out in rows no wider than `most`, each row in the middle. Says how wide and how tall they are together.
fn rows(sizes: &[f32], gap: f32, row_gap: f32, most: f32) -> (Vec<Rect>, f32, f32) {
    let mut lines: Vec<(Vec<f32>, f32)> = Vec::new();
    for size in sizes {
        match lines.last_mut() {
            Some((line, long)) if *long + gap + size <= most + 0.5 => {
                line.push(*size);
                *long += gap + size;
            }
            _ => lines.push((vec![*size], *size)),
        }
    }
    let wide = lines.iter().map(|(_, long)| *long).fold(0.0, f32::max);
    let mut places = Vec::new();
    for (row, (line, long)) in lines.iter().enumerate() {
        let mut x = (wide - long) / 2.0;
        for size in line {
            places.push(at(x, row as f32 * (BUTTON + row_gap), *size, BUTTON));
            x += size + gap;
        }
    }
    let tall = lines.len() as f32 * (BUTTON + row_gap) - if lines.is_empty() { 0.0 } else { row_gap };
    (places, wide, tall)
}

impl Play {
    /// Words arrive as the piece they're on nears its size, so they never stand out over its edge.
    fn filled(piece: &Piece) -> f32 {
        let (now, to) = (piece.now(), piece.aim());
        let share = (now.w / to.w.max(1.0)).min(now.h / to.h.max(1.0));
        ((share - 0.55) / 0.3).clamp(0.0, 1.0)
    }

    /* A bar below the page */

    fn bar_words(&self, bar: &Bar, look: &Look) -> (Words, Option<Words>) {
        let size = if self.narrow() { 15.5 } else { 16.5 };
        let ink = thin(look.ink, 1.0);
        let weight = if bar.small.is_some() { 600 } else { 500 };
        let said = Words::new(bar.said.text.clone(), Type::new(size, weight), ink);
        let small = bar
            .small
            .as_ref()
            .map(|small| Words::new(small.clone(), Type::new(15.0, 450).lead(21.0), ink));
        (said, small)
    }

    pub(super) fn pick_wide(&self, pick: &Pick) -> f32 {
        let words = Words::new(pick.label.clone(), Type::new(15.0, 600), grey(0.0, 1.0));
        let wide = self.kept.borrow_mut().measure(&words).0;
        if pick.mark.is_some() {
            wide + 9.0 + 28.0 + 9.0 + 16.0
        } else {
            wide + 40.0
        }
    }

    pub(super) fn lay_bar(&self, bar: &Bar, most: f32) -> LaidBar {
        let look = self.look();
        let narrow = self.narrow();
        // The room is for what it will say, so the glass is there before the new words are.
        let coming = Bar {
            said: super::play::Phrase::new(bar.said.saying()),
            ..bar.clone()
        };
        let (said, small) = self.bar_words(&coming, &look);
        let picks: Vec<f32> = bar.picks.iter().map(|pick| self.pick_wide(pick)).collect();
        let press = bar.press.then(|| self.keys_wide());
        let own_go = bar.go.is_some() && bar.picks.is_empty();
        let measure = |wide: f32| {
            let mut kept = self.kept.borrow_mut();
            let (w, h) = kept.measure(&said.clone().wide(wide).even());
            let (sw, sh) = small
                .as_ref()
                .map_or((0.0, 0.0), |small| kept.measure(&small.clone().wide(wide).even()));
            (w, h, sw, if sh > 0.0 { sh + 1.0 } else { 0.0 })
        };
        let mut laid = LaidBar {
            w: 0.0,
            h: 0.0,
            said: Rect::default(),
            small: None,
            picks: Vec::new(),
            press: None,
            go: None,
            text: 0.0,
            middle: false,
        };
        let mut sizes = picks.clone();
        if !own_go && bar.go.is_some() {
            sizes.push(BUTTON);
        }
        let place = |laid: &mut LaidBar, x: f32, y: f32, (w, h, sw, sh): (f32, f32, f32, f32), text: f32| {
            laid.text = text;
            laid.said = at(x, y, w.max(sw), h);
            laid.small = (sh > 0.0).then(|| at(x, y + h + 1.0, w.max(sw), sh - 1.0));
        };
        if sizes.is_empty() && press.is_none() && bar.go.is_none() {
            // Only words.
            let text = (most - 56.0).min(590.0);
            let words = measure(text);
            laid.w = words.0.max(words.2) + 56.0;
            laid.h = (words.1 + words.3 + 24.0).max(if narrow { 60.0 } else { 64.0 });
            laid.middle = true;
            let y = (laid.h - words.1 - words.3) / 2.0;
            place(&mut laid, 28.0, y, words, text);
            return laid;
        }
        if narrow {
            let inner = most - 32.0;
            if own_go && press.is_none() {
                let text = inner - BUTTON - 14.0;
                let words = measure(text);
                laid.w = words.0.max(words.2) + 14.0 + BUTTON + 30.0;
                laid.h = (words.1 + words.3).max(BUTTON) + 24.0;
                let top = (laid.h - words.1 - words.3) / 2.0;
                place(&mut laid, 18.0, top, words, text);
                laid.go = Some(at(laid.w - 12.0 - BUTTON, (laid.h - BUTTON) / 2.0, BUTTON, BUTTON));
                return laid;
            }
            let words = measure(inner);
            let mut below = sizes.clone();
            if let Some(press) = press {
                below = vec![press, BUTTON];
            }
            let (places, wide, tall) = rows(&below, if press.is_some() { 14.0 } else { 8.0 }, 6.0, inner);
            laid.w = words.0.max(words.2).max(wide) + 32.0;
            laid.h = 14.0 + words.1 + words.3 + 10.0 + tall + 12.0;
            laid.middle = true;
            let long = words.0.max(words.2);
            let left = (laid.w - long) / 2.0;
            place(&mut laid, left, 14.0, words, inner);
            let off = ((laid.w - wide) / 2.0, 24.0 + words.1 + words.3);
            let mut places: Vec<Rect> = places.into_iter().map(|place| place.with_offset(off)).collect();
            if press.is_some() {
                laid.go = places.pop();
                laid.press = places.pop();
            } else {
                if bar.go.is_some() {
                    laid.go = places.pop();
                }
                laid.picks = places;
            }
            return laid;
        }
        // On a desk, one row: the words, and what can be answered after them.
        let group = sizes.iter().sum::<f32>() + 8.0 * (sizes.len().max(1) - 1) as f32;
        let mut after = 0.0;
        if !sizes.is_empty() {
            after += 18.0 + group;
        }
        if let Some(press) = press {
            after += 18.0 + press;
        }
        if own_go {
            after += 20.0 + BUTTON;
        }
        let text = (most - 36.0 - after).clamp(120.0, 590.0);
        let words = measure(text);
        let long = words.0.max(words.2);
        laid.w = 26.0 + long + after + 10.0;
        laid.h = (words.1 + words.3 + 20.0).max(64.0);
        let y = (laid.h - words.1 - words.3) / 2.0;
        place(&mut laid, 26.0, y, words, text);
        let top = (laid.h - BUTTON) / 2.0;
        let mut x = 26.0 + long + 18.0;
        for size in &picks {
            laid.picks.push(at(x, top, *size, BUTTON));
            x += size + 8.0;
        }
        if let Some(press) = press {
            laid.press = Some(at(x, top, press, BUTTON));
        }
        if bar.go.is_some() {
            laid.go = Some(at(laid.w - 10.0 - BUTTON, top, BUTTON, BUTTON));
        }
        laid
    }

    fn key_wide(&self, name: &str) -> f32 {
        let words = Words::new(name, Type::new(14.0, 600), grey(0.0, 1.0));
        self.kept.borrow_mut().measure(&words).0 + 20.0
    }

    fn keys_wide(&self) -> f32 {
        self.key_wide("Ctrl") + 7.0 + self.key_wide("K")
    }

    fn paint_bar(&self, pen: &Pen, bar: &Bar, look: &Look) {
        // It's laid out for where it's going, and stands in the middle until it's there.
        let (now, to) = (Self::area(&self.drop), self.drop.aim());
        let laid = self.lay_bar(bar, to.w.max(100.0) + 0.5);
        let (left, top) = (now.center_x() - laid.w / 2.0, now.center_y() - laid.h / 2.0);
        let (said, small) = self.bar_words(bar, look);
        let align = if laid.middle { Align::Middle } else { Align::Left };
        let put = |words: Words, place: Rect, life: f32| {
            let words = words.wide(laid.text).align(align).even();
            let place = place.with_offset((left, top));
            pen.faded(life, place.with_outset((8.0, 8.0)), || {
                if laid.middle {
                    pen.centred(&words, place.center_x(), place.top);
                } else {
                    pen.write(&words, place.left, place.top);
                }
            });
        };
        put(said, laid.said, bar.said.life.v());
        if let (Some(small), Some(place)) = (small, laid.small) {
            put(small, place, 1.0);
        }
        for (pick, place) in bar.picks.iter().zip(&laid.picks) {
            self.button(pen, pick, place.with_offset((left, top)), look);
        }
        if let Some(place) = laid.press {
            let place = place.with_offset((left, top));
            let mut x = place.left;
            for name in ["Ctrl", "K"] {
                let wide = self.key_wide(name);
                let key = at(x, place.center_y() - 15.0, wide, 30.0);
                pen.plate(key, 9.0, look.solid);
                let words = Words::new(name, Type::new(14.0, 600), look.on_solid).align(Align::Middle);
                pen.line(&words, key.center_x(), key.center_y());
                x += wide + 7.0;
            }
            pen.hit(Act::OpenBar, place, 12.0, "Open the command bar", Role::Button);
        }
        if let (Some(place), Some(act)) = (laid.go, &bar.go) {
            self.go_button(pen, act.clone(), "Go on", place.with_offset((left, top)), look);
        }
    }

    /* Buttons */

    pub(super) fn button(&self, pen: &Pen, pick: &Pick, area: Rect, look: &Look) {
        let hot = pen.ease((&pick.act, "over"), if self.hot(&pick.act) { 1.0 } else { 0.0 }, 0.15);
        let ink = if pick.main { look.on_solid } else { look.ink };
        let chosen = pen.ease(
            (&pick.act, "chosen"),
            if pick.chosen == Some(true) { 1.0 } else { 0.0 },
            0.2,
        );
        let back = if pick.main {
            thin(look.solid, 1.0 - 0.1 * hot)
        } else {
            blend(blend(look.well, look.well2, hot * 0.6), thin(GO, 0.52), chosen)
        };
        pen.plate(area, 22.0, back);
        pen.edge(area, 22.0, 0.5, grey(0.0, 0.14 * chosen));
        let words = Words::new(pick.label.clone(), Type::new(15.0, 600), ink);
        if let Some(mark) = &pick.mark {
            let plate = at(area.left + 9.0, area.center_y() - 14.0, 28.0, 28.0);
            pen.plate(plate, 9.0, grey(1.0, 1.0));
            pen.mark(mark, plate.with_inset((5.0, 5.0)));
            pen.line(&words, plate.right + 9.0, area.center_y());
        } else {
            pen.line(&words.align(Align::Middle), area.center_x(), area.center_y());
        }
        let role = pick.chosen.map_or(Role::Button, Role::Choice);
        pen.hit(pick.act.clone(), area, 22.0, pick.label.clone(), role);
    }

    fn go_button(&self, pen: &Pen, act: Act, label: &str, area: Rect, look: &Look) {
        let hot = pen.ease((&act, "go"), if self.hot(&act) { 1.0 } else { 0.0 }, 0.18);
        pen.scaled(area.center_x(), area.center_y(), 1.0 + 0.07 * hot, || {
            pen.plate(area, 22.0, look.solid);
            pen.icon("forward", 20.0, area.center_x(), area.center_y(), look.on_solid);
        });
        pen.hit(act, area, 22.0, label, Role::Button);
    }

    /* A line to type in */

    /// Draws a field in `area`, with its caret and what's selected.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint_field(
        &self,
        pen: &Pen,
        field: &Field,
        act: Act,
        about: &str,
        hint: (&str, Ink),
        ty: Type,
        area: Rect,
        ink: Ink,
    ) {
        let focused = self.focus.as_ref() == Some(&act);
        let words = Words::new(field.text.clone(), ty, ink);
        let reach = |letters: usize| pen.with_kept(|kept| field.reach(letters, ty, kept));
        let caret = reach(field.caret);
        // A long line shows the part that's being typed in.
        let past = (caret + 2.0 - area.width()).max(0.0);
        let left = area.left - past;
        field.drawn.set(Some((left, ty)));
        let room = Rect::new(area.left - 1.0, area.top, area.right + 2.0, area.bottom);
        pen.clipped(room, 0.0, || {
            if field.text.is_empty() {
                let hint = Words::new(hint.0, Type { weight: 400, ..ty }, hint.1);
                pen.fading(&hint, area.left, area.center_y(), area.width());
            }
            let (from, to) = field.range();
            let tall = (ty.size * 1.3).min(area.height());
            if focused && from < to {
                let (a, b) = (left + reach(from), left + reach(to));
                pen.plate(at(a, area.center_y() - tall / 2.0, b - a, tall), 3.0, thin(ink, 0.26));
            }
            pen.line(&words, left, area.center_y());
            if focused && from == to {
                let tall = ty.size * 1.2;
                pen.plate(
                    at(left + caret - 1.0, area.center_y() - tall / 2.0, 1.5, tall),
                    0.75,
                    ink,
                );
            }
        });
        pen.hit(act, area.with_outset((6.0, 6.0)), 0.0, about, Role::Field);
    }

    /* The drop */

    pub(super) fn paint_drop(&self, pen: &Pen, look: &Look) {
        let area = Self::area(&self.drop);
        let life = self.drop.life.v();
        let grown = self.drop.grown();
        for shown in &self.insides {
            let mut inner = pen.again();
            inner.piece = Some(Id::Drop);
            inner.live = !shown.leaving && !self.ending.over;
            let strength = shown.life.v() * life;
            pen.scaled(area.center_x(), area.center_y(), grown, || {
                pen.faded(strength, area.with_outset((8.0, 8.0)), || {
                    self.paint_inside(&inner, shown.what, shown.bar.as_ref(), area, look);
                });
            });
        }
    }

    fn whole(&self, pen: &Pen, act: Act, label: impl Into<String>, role: Role, area: Rect, carried: bool) {
        pen.note(Hit {
            act,
            area,
            radius: self.drop.now().r,
            label: label.into(),
            role,
            carried,
            piece: Some(Id::Drop),
            stop: true,
        });
    }

    fn paint_inside(&self, pen: &Pen, what: Inside, bar: Option<&Bar>, area: Rect, look: &Look) {
        let (x, y) = (area.center_x(), area.center_y());
        match what {
            Inside::Press => {
                let low = self.narrow() && self.dark();
                let (ink, up) = if low {
                    (look.ink, -0.06)
                } else {
                    (super::pen::hex(0x1d1628), 0.085)
                };
                let words = Words::new("Press it", Type::new(18.0, 600), ink).align(Align::Middle);
                pen.line(&words, x, y - area.width() * up);
                self.whole(pen, Act::PressDrop, "Press it", Role::Button, area, false);
            }
            Inside::Name => {
                let line = at(
                    area.left + 30.0,
                    y - 24.0,
                    area.width() - 30.0 - 14.0 - BUTTON - 12.0,
                    48.0,
                );
                let ty = Type::new(27.0, 600).spacing(-0.54);
                self.paint_field(
                    pen,
                    &self.name,
                    Act::NameField,
                    "Name",
                    ("Home", look.ink2),
                    ty,
                    line,
                    look.ink,
                );
                let go = at(area.right - 14.0 - BUTTON, y - BUTTON / 2.0, BUTTON, BUTTON);
                self.go_button(pen, Act::NameDone, "That’s it", go, look);
            }
            Inside::Sun => {
                let words = Words::new(self.clue.text.clone(), Type::new(18.0, 600), super::pen::hex(0x1f1a2e));
                pen.faded(self.clue.life.v(), area, || {
                    pen.line(&words.align(Align::Middle), x, y);
                });
                self.whole(pen, Act::Sun, self.sun_said(), Role::Slider, area, true);
            }
            Inside::Wipe => {
                let size = if self.h <= 710.0 { 13.5 } else { 15.0 };
                let words = Words::new(self.clue.text.clone(), Type::new(size, 600).lead(size * 1.25), look.ink);
                pen.faded(self.clue.life.v(), area, || {
                    let words = words.wide(area.width()).align(Align::Middle);
                    let tall = pen.measure(&words).1;
                    pen.centred(&words, x, y - tall / 2.0);
                });
                let about = "Drag it over the ads, or press Enter to clear them";
                self.whole(pen, Act::Wipe, about, Role::Button, area, true);
            }
            Inside::Start => self.paint_start(pen, area, look),
            Inside::Bar => {
                if let Some(bar) = bar {
                    self.paint_bar(pen, bar, look);
                }
            }
            Inside::Palette => self.paint_palette(pen, area, look),
            Inside::Where => self.paint_where(pen, area, look),
            Inside::Engines => self.paint_engines(pen, area, look),
        }
    }

    /* Ready: each drop has in it where it goes */

    fn paint_lead(&self, pen: &Pen, act: Act, title: &str, small: &str, area: Rect, look: &Look) {
        let s = area.width();
        let tight = self.w <= 460.0;
        let size = (s * 0.076).clamp(14.0, 20.0);
        let words = Words::new(
            title,
            Type::new(size, 600).spacing(-0.01 * size).lead(size * 1.25),
            look.ink,
        );
        let top = area.top + s * if tight { 0.71 } else { 0.68 };
        pen.write(&words.align(Align::Middle), area.center_x(), top);
        if !tight {
            let size = (s * 0.054).clamp(11.5, 14.0);
            let words = Words::new(small, Type::new(size, 500).lead(size * 1.25), look.ink);
            pen.write(&words.align(Align::Middle), area.center_x(), area.top + s * 0.775);
        }
        pen.hit(act, area, s / 2.0, format!("{title}. {small}"), Role::Button);
    }

    fn paint_start(&self, pen: &Pen, area: Rect, look: &Look) {
        let s = area.width();
        let hot = pen.ease("start", if self.hot(&Act::Start) { 1.0 } else { 0.0 }, 0.25);
        let (w, h) = (s * 0.66, s * 0.41);
        let (x, y) = (area.center_x(), area.top + s * 0.4 - h * 0.04 * hot);
        pen.scaled(x, y, 1.0 + 0.06 * hot, || {
            self.paint_mini(pen, at(x - w / 2.0, y - h / 2.0, w, h), s, look)
        });
        self.paint_lead(pen, Act::Start, "Start browsing", "Straight to a new tab", area, look);
    }

    /// The place as it was just set up, small.
    fn paint_mini(&self, pen: &Pen, area: Rect, s: f32, look: &Look) {
        let colours = self.sky.colours();
        let ink = |at: usize| [colours[at][0], colours[at][1], colours[at][2], 1.0];
        let day = self.day.v();
        let back = blend(blend(ink(7), ink(1), 0.78), blend(ink(2), ink(0), 0.7), day);
        pen.shadow(
            area.with_inset((s * 0.03, s * 0.03)),
            s * 0.04,
            s * 0.04,
            s * 0.1,
            [0.04, 0.02, 0.12, 0.55],
        );
        pen.plate(area, s * 0.04, back);
        let pad = s * 0.018;
        let inner = area.with_inset((pad, pad));
        let wide = area.width() * 0.33;
        let gap = s * 0.014;
        let (left, mut y) = (inner.left, inner.top);
        pen.plate(at(left, y, wide, s * 0.042), 9.0, look.well2);
        y += s * 0.042 + gap;
        let sites: Vec<&str> = self
            .me
            .sites
            .iter()
            .take(6)
            .filter_map(|site| self.facts.sites.get(*site))
            .map(|site| site.mark.as_str())
            .collect();
        let each = (wide - s * 0.02) / 3.0;
        for (index, mark) in sites.iter().enumerate() {
            let (column, row) = ((index % 3) as f32, (index / 3) as f32);
            let tile = at(
                left + column * (each + s * 0.01),
                y + row * (each + s * 0.01),
                each,
                each,
            );
            pen.plate(tile, each * 0.28, grey(1.0, 1.0));
            pen.mark(mark, tile.with_inset((each * 0.16, each * 0.16)));
        }
        let lines = sites.len().div_ceil(3) as f32;
        if lines > 0.0 {
            y += lines * (each + s * 0.01) - s * 0.01 + gap;
        }
        let name = Words::new(self.place_name(), Type::new(s * 0.036, 600).lead(s * 0.045), look.ink);
        pen.fading(&name, left + 2.0, y + s * 0.0225, wide - 2.0);
        y += s * 0.045 + gap;
        let folders = self.window.as_ref().map_or(&[][..], |window| &window.folders);
        let most = if sites.is_empty() { 3 } else { 2 };
        let names: Vec<&str> = if folders.is_empty() {
            vec!["New Tab"]
        } else {
            folders.iter().take(most).map(|folder| folder.name.as_str()).collect()
        };
        for name in names {
            let row = at(left, y, wide, s * 0.046);
            pen.plate(row, s * 0.014, look.well2);
            let words = Words::new(name, Type::new(s * 0.029, 500), look.ink);
            pen.fading(&words, row.left + wide * 0.06, row.center_y(), wide * 0.88);
            y += s * 0.046 + gap;
        }
        let sheet = Rect::new(left + wide + s * 0.016, inner.top, inner.right, inner.bottom);
        pen.plate(sheet, s * 0.024, look.paper);
        let pill = sheet.width() * 0.82;
        let pill = at(
            sheet.center_x() - pill / 2.0,
            sheet.center_y() - s * 0.036,
            pill,
            s * 0.072,
        );
        pen.shadow(pill, s * 0.036, 1.0, 3.0, grey(0.0, 0.12));
        pen.plate(pill, s * 0.036, look.soft);
        let x = pill.left + pill.width() * 0.07;
        let icon = s * 0.042;
        pen.icon("search", icon, x + icon / 2.0, pill.center_y(), look.text);
        let words = Words::new("Where to?", Type::new(s * 0.038, 500), look.text);
        pen.line(&words, x + icon + pill.width() * 0.05, pill.center_y());
    }

    /// Who knows the way, with what there is to see.
    fn paint_guide(&self, pen: &Pen, area: Rect, look: &Look) {
        let s = area.width();
        let hot = pen.ease("guide", if self.hot(&Act::ShowMe) { 1.0 } else { 0.0 }, 0.25);
        let (w, h) = (s * 0.8, s * 0.52);
        let (left, top) = (area.center_x() - w / 2.0, area.top + s * 0.4 - h / 2.0);
        let canvas = pen.canvas;
        let life = |index: usize| self.guide.things.map_or(0.0, |things| things[index].v());
        let thing = |index: usize, x: f32, y: f32, turn: f32, what: &dyn Fn()| {
            let life = life(index);
            if life <= 0.0 {
                return;
            }
            let save = canvas.save();
            canvas.translate((x, y));
            canvas.rotate(turn, None);
            let size = 0.4 + 0.6 * life;
            canvas.scale((size, size));
            pen.faded((life * 2.2).min(1.0), at(-s * 0.3, -s * 0.3, s * 0.6, s * 0.6), what);
            canvas.restore_to_count(save);
        };
        let dark = [0.04, 0.02, 0.12, 0.5];
        let ad = (s * 0.2, s * 0.2 * 290.0 / 320.0);
        thing(
            0,
            left + ad.0 / 2.0 - 0.05 * ad.0 * hot,
            top + h * 0.3 + ad.1 / 2.0 - 0.08 * ad.1 * hot,
            -9.0 - 4.0 * hot,
            &|| {
                let place = at(-ad.0 / 2.0, -ad.1 / 2.0, ad.0, ad.1);
                pen.shadow(place, 6.0, 6.0, 12.0, dark);
                pen.clipped(place, 6.0, || {
                    canvas.translate((place.left, place.top));
                    canvas.scale((ad.0 / 320.0, ad.0 / 320.0));
                    ads::paint_ad(pen, ads::Kind::Sofa, 320.0, 290.0, 0.0);
                });
            },
        );
        let agent = s * 0.13;
        thing(
            1,
            left + w * 0.2 + agent * (0.5 - 0.08 * hot),
            top - h * 0.04 + agent * (0.5 - 0.14 * hot),
            -3.0,
            &|| {
                let place = round(0.0, 0.0, agent);
                pen.shadow(place, agent * 0.32, 6.0, 12.0, dark);
                pen.plate(place, agent * 0.32, grey(1.0, 1.0));
                pen.mark(&self.agent_mark(), place.with_inset((s * 0.025, s * 0.025)));
            },
        );
        let words = Words::new("Ctrl K", Type::new(s * 0.052, 600).lead(s * 0.065), look.on_solid).align(Align::Middle);
        let key = (pen.measure(&words).0 + s * 0.068, s * 0.113);
        thing(
            2,
            left + w * 0.99 - key.0 * (0.5 - 0.05 * hot),
            top + h * 0.04 + key.1 * (0.5 - 0.16 * hot),
            8.0 + 3.0 * hot,
            &|| {
                let place = at(-key.0 / 2.0, -key.1 / 2.0, key.0, key.1);
                pen.shadow(place, s * 0.03, 6.0, 12.0, dark);
                pen.plate(place, s * 0.03, look.solid);
                pen.line(&words, 0.0, 0.0);
            },
        );
        if let (Some(someone), Some(there)) = (&self.guide.someone, &self.guide.there) {
            let size = s * 0.7;
            let place = at(left + w * 0.51 - size / 2.0, top + h * 1.13 - size, size, size);
            pen.faded(there.v(), place, || {
                let save = canvas.save();
                canvas.translate((place.left, place.top));
                someone.paint(canvas, size, self.dpr);
                canvas.restore_to_count(save);
            });
        }
        self.paint_lead(
            pen,
            Act::ShowMe,
            "Show me around",
            "Ads, agents, Ctrl K, keys",
            area,
            look,
        );
    }

    /// The mark of an agent they have, or of one they could.
    fn agent_mark(&self) -> String {
        let agents = &self.facts.agents;
        agents
            .iter()
            .find(|agent| agent.here)
            .or(agents.first())
            .map_or_else(|| "claude".into(), |agent| agent.id.clone())
    }

    /* The command bar, and the address bar */

    fn paint_palette(&self, pen: &Pen, area: Rect, look: &Look) {
        let left = area.left + 8.0;
        let wide = area.width() - 16.0;
        let head = at(left, area.top + 8.0, wide, 54.0);
        pen.icon("search", 20.0, head.left + 23.0, head.center_y(), look.ink);
        let line = Rect::new(head.left + 46.0, head.top + 8.0, head.right - 13.0, head.bottom - 8.0);
        let ty = Type::new(19.0, 400);
        let hint = ("Search tabs, pages and commands", look.ink2);
        let find = &self.commanding.find;
        self.paint_field(
            pen,
            find,
            Act::BarField,
            "Search tabs, pages and commands",
            hint,
            ty,
            line,
            look.ink,
        );
        let found = self.found();
        if found.is_empty() {
            let words = Words::new(
                "Nothing by that name. Try split, dark or screenshot.",
                Type::new(15.0, 400),
                look.ink2,
            );
            pen.write(&words.wide(wide - 26.0), left + 13.0, head.bottom + 14.0);
            return;
        }
        let row = super::command::ROW;
        let marked = pen.ease("marked", self.commanding.at as f32, 0.16);
        let plate = at(left, head.bottom + marked * row, wide, row);
        pen.plate(plate, 13.0, thin(GO, 0.46));
        pen.edge(plate, 13.0, 0.5, grey(0.0, 0.12));
        for (index, entry) in found.iter().enumerate() {
            let place = at(left, head.bottom + index as f32 * row, wide, row);
            pen.icon(entry.icon, 19.0, place.left + 22.5, place.center_y(), look.ink);
            let words = Words::new(entry.name, Type::new(15.5, 500), look.ink);
            pen.line(&words, place.left + 45.0, place.center_y());
            if !self.narrow() {
                let about = Words::new(entry.about, Type::new(13.5, 400), look.ink2).align(Align::Right);
                pen.line(&about, place.right - 13.0, place.center_y());
            }
            pen.note(Hit {
                act: Act::Command(index),
                area: place,
                radius: 13.0,
                label: format!("{}. {}", entry.name, entry.about),
                role: Role::Choice(index == self.commanding.at),
                carried: false,
                piece: pen.piece,
                stop: false,
            });
        }
    }

    fn paint_where(&self, pen: &Pen, area: Rect, look: &Look) {
        let y = area.center_y();
        pen.icon("search", 20.0, area.left + 28.5, y, look.ink);
        let engine = self.facts.engines.get(self.me.engine).cloned().unwrap_or_default();
        let narrow = self.narrow();
        let words = Words::new(
            engine.clone(),
            Type::new(if narrow { 14.0 } else { 15.0 }, 600),
            look.ink,
        );
        let mut right = area.right - 11.0;
        if !engine.is_empty() {
            let pad = if narrow { 8.0 } else { 14.0 };
            let wide = pen.measure(&words).0 + pad + 5.0 + 14.0 + 8.0;
            let place = at(area.right - 7.0 - wide, y - 22.0, wide, BUTTON);
            let hot = pen.ease("engine", if self.hot(&Act::Engine) { 1.0 } else { 0.0 }, 0.15);
            pen.plate(place, 22.0, thin(look.well, hot));
            pen.line(&words, place.left + pad, y);
            pen.icon("chevron-down", 12.0, place.right - 15.0, y, thin(look.ink, 0.7));
            pen.hit(
                Act::Engine,
                place,
                22.0,
                format!("Search with {engine}. Change it"),
                Role::Button,
            );
            right = place.left - 12.0;
        }
        let line = Rect::new(area.left + 51.0, y - 16.0, right, y + 16.0);
        let ty = Type::new(17.0, 500);
        let address = &self.ending.address;
        self.paint_field(
            pen,
            address,
            Act::WhereField,
            "Search or enter address",
            ("Where to?", look.ink2),
            ty,
            line,
            look.ink,
        );
    }

    fn paint_engines(&self, pen: &Pen, area: Rect, look: &Look) {
        let list = area.with_inset((8.0, 8.0));
        let row = super::end::ENGINE_ROW;
        pen.clipped(list, 12.0, || {
            for (index, name) in self.facts.engines.iter().enumerate() {
                let place = at(
                    list.left,
                    list.top + index as f32 * row - self.ending.scroll,
                    list.width(),
                    row,
                );
                if place.bottom < list.top || place.top > list.bottom {
                    continue;
                }
                let act = Act::EngineIs(index);
                let chosen = index == self.me.engine;
                let hot = pen.ease(("engine", index), if self.hot(&act) { 1.0 } else { 0.0 }, 0.15);
                pen.plate(place, 12.0, if chosen { thin(GO, 0.46) } else { thin(look.well, hot) });
                pen.line(
                    &Words::new(name.clone(), Type::new(16.0, 500), look.ink),
                    place.left + 13.0,
                    place.center_y(),
                );
                if chosen {
                    pen.icon("check", 16.0, place.right - 21.5, place.center_y(), look.ink);
                }
                pen.hit(act, place, 12.0, name.clone(), Role::Choice(chosen));
            }
        });
    }

    pub(super) fn paint_tip(&self, pen: &Pen, look: &Look) {
        let Some(tip) = &self.tip else {
            return;
        };
        let area = Self::area(&tip.piece);
        let mut inner = pen.again();
        inner.piece = Some(Id::Tip);
        inner.live = tip.life.to > 0.0;
        pen.faded(tip.piece.life.v() * Self::filled(&tip.piece), area, || {
            pen.centred(&self.tip_words(&tip.text), area.center_x(), area.top + 12.0);
            if !tip.asks {
                return;
            }
            let picks = [
                Pick {
                    main: true,
                    ..Pick::new("Set as default", Act::MakeDefault)
                },
                Pick::new("Not now", Act::NotDefault),
            ];
            let wide: Vec<f32> = picks.iter().map(|pick| self.pick_wide(pick)).collect();
            let mut x = area.center_x() - (wide[0] + wide[1] + 8.0) / 2.0;
            for (pick, wide) in picks.iter().zip(wide) {
                self.button(&inner, pick, at(x, area.bottom - 12.0 - BUTTON, wide, BUTTON), look);
                x += wide + 8.0;
            }
        });
    }

    /* What floats */

    pub(super) fn paint_float(&self, pen: &Pen, float: &Float, look: &Look) {
        let life = float.piece.life.v();
        if life <= 0.0 && float.leaving {
            return;
        }
        let area = Self::area(&float.piece);
        let mut inner = pen.again();
        inner.piece = Some(float.id);
        inner.live = !float.leaving && float.piece.life.to > 0.0;
        let pen = &inner;
        let filled = Self::filled(&float.piece);
        pen.scaled(area.center_x(), area.center_y(), float.piece.grown(), || {
            pen.faded(life, area.with_outset((12.0, 12.0)), || match &float.what {
                What::Nothing | What::Tip => {}
                What::Ways(ways) => self.paint_ways(pen, ways, area, look),
                What::Word { text, act } => {
                    let words = Words::new(text.clone(), Type::new(16.0, 600), look.ink).align(Align::Middle);
                    pen.faded(filled, area, || {
                        pen.line(&words, area.center_x(), area.center_y());
                    });
                    pen.hit(act.clone(), area, 25.0, text.clone(), Role::Button);
                }
                What::Source {
                    index,
                    mark,
                    name,
                    look: how,
                } => self.paint_source(pen, *index, mark, name, how, area, look),
                What::Thing { .. } => self.paint_thing(pen, &float.what, area, filled, look),
                What::Site { index, mark, name } => {
                    pen.mark(
                        mark,
                        round(area.center_x(), area.center_y(), area.width().min(area.height()) * 0.52),
                    );
                    if !self.is_caught(*index) {
                        let act = Act::Site(*index);
                        self.carry(pen, act, area, name);
                    }
                }
                What::Guide => self.paint_guide(pen, area, look),
                What::Panel => self.paint_panel(pen, area, float.piece.aim().r, look),
                What::Cap { index } => {
                    if let Some(cap) = self.trying.caps.get(*index) {
                        self.paint_cap(pen, *index, cap, area, look);
                    }
                }
                What::Offer { no } => pen.faded(filled, area, || self.paint_offer(pen, *no, area, look)),
                What::List => self.paint_list(pen, area, look),
            });
        });
    }

    fn carry(&self, pen: &Pen, act: Act, area: Rect, label: &str) {
        pen.note(Hit {
            act,
            area,
            radius: area.height() / 2.0,
            label: label.to_string(),
            role: Role::Button,
            carried: true,
            piece: pen.piece,
            stop: true,
        });
    }

    fn paint_ways(&self, pen: &Pen, ways: &[(&'static str, Act)], area: Rect, look: &Look) {
        let mut x = area.right - self.ways_wide() + 5.0;
        pen.clipped(area, 22.0, || {
            for (label, act) in ways {
                let wide = self.way_wide(label, act);
                let place = at(x, area.top, wide, area.height());
                let hot = pen.ease(
                    (act, "way"),
                    if self.hover.as_ref() == Some(act) { 1.0 } else { 0.0 },
                    0.12,
                );
                pen.plate(place.with_inset((0.0, 5.0)), 17.0, thin(look.well, hot));
                let role = if *act == Act::Sound {
                    let icon = if self.is_muted() { "sound-off" } else { "sound" };
                    pen.icon(icon, 18.0, place.center_x(), place.center_y(), look.ink);
                    Role::Toggle(!self.is_muted())
                } else {
                    let words = Words::new(*label, Type::new(15.0, 600), look.ink).align(Align::Middle);
                    pen.line(&words, place.center_x(), place.center_y());
                    Role::Button
                };
                pen.hit(act.clone(), place, 17.0, *label, role);
                x += wide;
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_source(&self, pen: &Pen, index: usize, mark: &str, name: &str, how: &SourceLook, area: Rect, look: &Look) {
        let s = area.width().min(area.height());
        let ease = |what: &str, on: bool| pen.ease((what, "source", index), if on { 1.0 } else { 0.0 }, 0.2);
        let (small, open, done) = (ease("small", how.small), ease("open", how.open), ease("done", how.done));
        let side = s * (0.38 + 0.16 * small);
        let size = 16.0 + 2.0 * open;
        let words = Words::new(name, Type::new(size, 600).lead(size * 1.25), look.ink).align(Align::Middle);
        // Parted in a low window, there's no room for the name over the button. The title says it already.
        let bare = if self.moving.middle.h < 205.0 { open } else { 0.0 };
        let named = (1.0 - small) * (1.0 - bare) * ((s - 56.0) / 20.0).clamp(0.0, 1.0);
        let line = (s * 0.07 + size * 1.25) * (1.0 - small) * (1.0 - bare);
        let middle = area.center_y() - 29.0 * open;
        let top = middle - (side + line) / 2.0;
        pen.mark(mark, at(area.center_x() - side / 2.0, top, side, side));
        pen.faded(named, area, || {
            pen.write(&words, area.center_x(), top + side + s * 0.07);
        });
        self.carry(pen, Act::Source(index), area, name);
        if let Some(yes) = how.yes
            && open > 0.0
        {
            let words = Words::new(yes, Type::new(15.0, 600), look.on_solid).align(Align::Middle);
            let wide = pen.measure(&words).0 + 40.0;
            let place = at(
                area.center_x() - wide / 2.0,
                area.bottom - s * 0.13 - BUTTON,
                wide,
                BUTTON,
            );
            pen.faded(open, place.with_outset((4.0, 4.0)), || {
                pen.plate(place, 22.0, look.solid);
                pen.line(&words, place.center_x(), place.center_y());
            });
            pen.hit(Act::Bring, place, 22.0, yes, Role::Button);
        }
        if done > 0.0 {
            let (size, x, y) = if how.small {
                (20.0, area.right + s * 0.03 - 10.0, area.top - s * 0.03 + 10.0)
            } else {
                (26.0, area.right - s * 0.06 - 13.0, area.top + s * 0.06 + 13.0)
            };
            pen.scaled(x, y, done, || {
                pen.circle(x, y, size / 2.0, GO);
                pen.icon("check", 16.0_f32.min(size * 0.62), x, y, ON_GO);
            });
        }
    }

    fn paint_thing(&self, pen: &Pen, what: &What, area: Rect, filled: f32, look: &Look) {
        let What::Thing {
            index,
            icon,
            name,
            small,
            on,
            going,
            file,
            act,
        } = what
        else {
            return;
        };
        let (side, size) = if *file { (30.0, 16.0) } else { (25.0, 14.0) };
        let named = if *going { 0.0 } else { filled };
        let under = !small.is_empty();
        let tall = side + 5.0 + size * 1.45 + if under { 5.0 + 13.75 } else { 0.0 };
        let x = area.center_x();
        let top = if *going {
            area.center_y() - side / 2.0
        } else {
            area.center_y() - tall / 2.0
        };
        let strength = pen.ease(("on", index), if *on { 1.0 } else { 0.55 }, 0.2);
        let fits = (area.width() / 40.0).min(1.0);
        pen.scaled(x, area.center_y(), fits, || {
            pen.icon(icon, side, x, top + side / 2.0, thin(look.ink, strength));
        });
        pen.faded(named, area, || {
            let words = Words::new(*name, Type::new(size, 600).lead(size * 1.45), look.ink).align(Align::Middle);
            pen.write(&words, x, top + side + 5.0);
            if under {
                let words = Words::new(small.clone(), Type::new(12.5, 500).lead(13.75), look.ink2).align(Align::Middle);
                pen.write(&words, x, top + side + 10.0 + size * 1.45);
            }
        });
        if let Some(act) = act {
            let (label, role) = if *file {
                (format!("{name}, {small}"), Role::Button)
            } else {
                (name.to_string(), Role::Toggle(*on))
            };
            pen.hit(act.clone(), area, area.width() / 2.0, label, role);
        }
    }

    /* The keys */

    fn paint_cap(&self, pen: &Pen, index: usize, cap: &Cap, area: Rect, look: &Look) {
        let k = area.height();
        let hot = self.hover.as_ref() == Some(&Act::Cap(index));
        let ease = |what: &str, on: bool| pen.ease((what, "cap", index), if on { 1.0 } else { 0.0 }, 0.16);
        let (live, next, now) = (
            ease("live", cap.live || hot),
            ease("next", cap.next),
            ease("now", cap.now),
        );
        let down = ease("down", cap.down);
        let inset = k * (0.07 + 0.03 * down);
        let plate = area.with_inset((inset, inset));
        let back = blend(blend(thin(look.well, live), look.solid, next), thin(GO, 0.52), now);
        pen.plate(plate, k * 0.18, back);
        pen.edge(plate, k * 0.18, 0.5, grey(0.0, 0.14 * now));
        let ink = blend(look.ink, look.on_solid, next);
        let (big, small) = (k * 0.32, (k * 0.2).max(11.5));
        let name = Words::new(cap.tap.name(), Type::new(big, 600).lead(big * 1.1), ink).align(Align::Middle);
        let word = Words::new(cap.word, Type::new(small, 500).lead(small * 1.15), ink).align(Align::Middle);
        let tall = big * 1.1 + if cap.word.is_empty() { 0.0 } else { small * 1.15 };
        let (x, top) = (area.center_x(), area.center_y() - tall / 2.0);
        pen.write(&name, x, top);
        if !cap.word.is_empty() {
            pen.write(&word, x, top + big * 1.1);
        }
        // F and J have a bump, so fingers find them without looking.
        if matches!(cap.tap, Tap::Letter('f' | 'j')) {
            pen.plate(
                at(x - k * 0.1, area.bottom - k * 0.115 - 2.0, k * 0.2, 2.0),
                1.0,
                thin(ink, 0.55),
            );
        }
        let label = if cap.word.is_empty() {
            cap.tap.name()
        } else {
            format!("{}: {}", cap.tap.name(), cap.word)
        };
        pen.hit(Act::Cap(index), area, k * 0.24, label, Role::Button);
    }

    /// One of the question's two answers, with what it leads to: some keys, or the pointer on a link.
    fn paint_offer(&self, pen: &Pen, no: bool, area: Rect, look: &Look) {
        let (act, title, small) = if no {
            (Act::NoKeys, "Not interested", "Stay with the mouse")
        } else {
            (Act::SeeKeys, "Let me see", "Try a few keys on this page")
        };
        let tight = area.width() < 262.0;
        let hot = pen.ease((&act, "offer"), if self.hot(&act) { 1.0 } else { 0.0 }, 0.2);
        let title_words = Words::new(title, Type::new(16.0, 600).spacing(-0.08).lead(20.0), look.ink);
        let small_words = Words::new(small, Type::new(13.0, 500).lead(16.25), look.ink);
        let art = if tight { 24.0 } else { 64.0 };
        let gap = if tight { 9.0 } else { 13.0 };
        let long = pen
            .measure(&title_words)
            .0
            .max(if tight { 0.0 } else { pen.measure(&small_words).0 });
        let left = area.center_x() - (art + gap + long) / 2.0;
        let y = area.center_y();
        let text = left + art + gap;
        if tight {
            pen.line(&title_words, text, y);
        } else {
            pen.write(&title_words, text, y - 18.1);
            pen.write(&small_words, text, y + 1.9);
        }
        let box_top = y - 14.0;
        if no {
            if !tight {
                let words = Words::new("a link", Type::new(15.0, 600).lead(20.0), look.ink);
                let wide = pen.write(&words, left, box_top).0;
                pen.plate(at(left, box_top + 19.0, wide, 1.5), 0.0, look.ink);
            }
            let (x, top) = if tight {
                (left + 3.0, box_top + 3.0)
            } else {
                (left + 40.0, box_top + 8.0)
            };
            self.paint_pointer(pen, x - 8.0 * hot, top - 3.0 * hot, look);
        } else {
            let keys: &[&str] = if tight { &["J"] } else { &["J", "K", "S"] };
            let long = keys.len() as f32 * 23.0 - 3.0;
            for (index, name) in keys.iter().enumerate() {
                let moved = [3.0, -2.0, -1.0][index] * hot;
                let key = at(
                    left + (art - long) / 2.0 + index as f32 * 23.0,
                    y - 12.0 + moved,
                    20.0,
                    24.0,
                );
                let first = index == 0;
                pen.plate(key, 6.0, if first { look.solid } else { look.well2 });
                pen.edge(key, 6.0, 0.5, thin(look.ink, 0.34));
                let ink = if first { look.on_solid } else { look.ink };
                let words = Words::new(*name, Type::new(12.0, 600), ink).align(Align::Middle);
                pen.line(&words, key.center_x(), key.center_y());
            }
        }
        pen.hit(
            act,
            area,
            area.height() * 0.36,
            format!("{title}. {small}"),
            Role::Button,
        );
    }

    fn paint_pointer(&self, pen: &Pen, x: f32, y: f32, look: &Look) {
        let mut path = PathBuilder::new();
        path.move_to((3.0, 2.2));
        for (dx, dy) in [
            (0.0, 17.1),
            (4.5, -4.0),
            (2.9, 6.4),
            (3.3, -1.5),
            (-2.9, -6.3),
            (6.0, 0.0),
        ] {
            path.r_line_to((dx, dy));
        }
        path.close();
        let path = path.detach();
        let save = pen.canvas.save();
        pen.canvas.translate((x, y));
        pen.canvas.scale((0.95, 0.95));
        pen.canvas.draw_path(&path, &Pen::paint(look.solid));
        let mut line = Pen::paint(look.on_solid);
        line.set_style(skia_safe::PaintStyle::Stroke);
        line.set_stroke_width(1.6);
        line.set_stroke_join(skia_safe::PaintJoin::Round);
        line.set_stroke_cap(PaintCap::Round);
        pen.canvas.draw_path(&path, &line);
        pen.canvas.restore_to_count(save);
    }

    /// What Space lists, as the browser lists it.
    fn paint_list(&self, pen: &Pen, area: Rect, look: &Look) {
        pen.plate(area, 14.0, thin(look.paper, 0.8));
        let small = Type::app(12.0, 600);
        pen.write(&Words::new("SPC", small, look.ink2), area.left + 15.0, area.top + 11.0);
        let foot = Type::app(12.0, 400);
        pen.write(
            &Words::new("ESC close", foot, look.ink2),
            area.left + 15.0,
            area.bottom - 8.0 - 17.0,
        );
        let list = Rect::new(area.left + 7.0, area.top + 35.0, area.right - 7.0, area.bottom - 32.0);
        pen.clipped(list, 0.0, || {
            for (index, (key, does)) in SPACE_KEYS.iter().enumerate() {
                let y = list.top + index as f32 * 21.0 + 10.5;
                let key = Words::new(*key, Type::mono(12.0, 700), look.key).align(Align::Right);
                pen.line(&key, list.left + 35.0, y);
                let to = Words::new("➜", Type::app(11.0, 400), thin(look.ink, 0.6)).align(Align::Middle);
                pen.line(&to, list.left + 49.0, y);
                let ink = if does.starts_with('+') { look.group } else { look.ink };
                pen.fading(
                    &Words::new(*does, Type::app(13.0, 400), ink),
                    list.left + 63.0,
                    y,
                    list.width() - 71.0,
                );
            }
        });
    }

    /* Words in the sky */

    pub(super) fn paint_words(&self, pen: &Pen, look: &Look) {
        for said in &self.said {
            let life = said.life.v();
            let [title, text] = self.said_words(said);
            let parts = [(title, &said.title, said.rise[0]), (text, &said.text, said.rise[1])];
            for ((words, x, top), phrase, rise) in parts {
                if phrase.text.is_empty() {
                    continue;
                }
                let up = rise.v();
                let strength = life * phrase.life.v() * up;
                let (w, h) = pen.measure(&words);
                let y = top + 14.0 * (1.0 - up);
                let area = at(x - w / 2.0 - 20.0, y - 20.0, w + 40.0, h + 40.0);
                pen.faded(strength, area, || {
                    pen.centred(&words, x, y);
                });
            }
        }
        self.paint_profiles(pen, look);
    }

    /// Whose things they are, when a browser has more than one person's.
    fn paint_profiles(&self, pen: &Pen, look: &Look) {
        let Some((names, chosen)) = self.profiles() else {
            return;
        };
        let words: Vec<Words> = names
            .iter()
            .map(|name| Words::new(name.clone(), Type::new(16.0, 600), look.ink).align(Align::Middle))
            .collect();
        let wide: Vec<f32> = words.iter().map(|words| pen.measure(words).0 + 32.0).collect();
        let middle = if self.narrow() {
            self.w / 2.0
        } else {
            self.across((self.taken() + self.w) / 2.0 - 8.0)
        };
        let most = self.w - self.taken() - if self.narrow() { 28.0 } else { 34.0 };
        // More than fit in one line: the ones round the chosen one.
        let (mut from, mut to) = (0, names.len());
        while wide[from..to].iter().sum::<f32>() + 4.0 * (to - from - 1) as f32 > most && to - from > 1 {
            if to - 1 > chosen { to -= 1 } else { from += 1 }
        }
        let long = wide[from..to].iter().sum::<f32>() + 4.0 * (to - from - 1) as f32;
        let mut x = middle - long / 2.0;
        let top = self.said_bottom() - 44.0;
        for index in from..to {
            let place = at(x, top, wide[index], BUTTON);
            let act = Act::Profile(index);
            let hot = pen.ease(("profile", index), if self.hot(&act) { 1.0 } else { 0.0 }, 0.15);
            let on = pen.ease(("profile on", index), if index == chosen { 1.0 } else { 0.0 }, 0.15);
            let plate = place.with_inset((0.0, 4.0));
            pen.plate(plate, 18.0, blend(thin(look.well, hot), thin(GO, 0.62), on));
            pen.edge(plate, 18.0, 0.5, grey(0.0, 0.14 * on));
            pen.line(&words[index], place.center_x(), place.center_y());
            pen.hit(act, place, 18.0, names[index].clone(), Role::Choice(index == chosen));
            x += wide[index] + 4.0;
        }
    }
}
