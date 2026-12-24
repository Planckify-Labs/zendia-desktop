/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The first three moments, with only the drop on the stage: it's pressed, it asks for a name, and it holds the sun.

use super::cue::Cue;
use super::motion::{Feel, Goal};
use super::play::{Act, Inside, Key, Place, Play, Step};
use super::scene::{PALETTES, REST};
use super::sky::{hang, light_at};

/// How high and how low the sun can be hung.
const HIGHEST: f32 = 0.13;
const LOWEST: f32 = -0.24;
/// Where the sun hangs at first, and how large it is, in shares of the window's height.
const FIRST_SUN: (f32, f32, f32) = (0.0, -0.02, 0.165);

/// Where the first moment has the sun and the drop in a window of this size: their middles and radii. The setup's own
/// disc and bowl go there when it opens Zendia (`UI/Setup`).
pub fn first_look(w: f32, h: f32) -> [(f32, f32, f32); 2] {
    let (x, y, r) = FIRST_SUN;
    let (drop, size) = first_drop(h);
    [(w / 2.0 + x * h, h / 2.0 - y * h, r * h), (w / 2.0, drop, size / 2.0)]
}

/// How high the drop lies on the flat stone, and how large it is.
fn first_drop(h: f32) -> (f32, f32) {
    let size = (h * 0.217).min(290.0);
    (h * (0.5 - REST) - size / 2.0, size)
}

impl Play {
    pub(super) fn hello(&mut self) {
        let greeting = match self.facts.hour {
            0..=4 | 22.. => "Up late?",
            5..=11 => "Good morning.",
            12..=17 => "Good afternoon.",
            _ => "Good evening.",
        };
        self.say(
            greeting,
            "This is Zendia, before you’ve touched it. One drop of glass.",
            Place::Big,
        );
        self.sky.pace = 4.4;
        let to = &mut self.sky.to;
        (to.gem, to.pan, to.lift, to.lit) = (1.0, 0.0, 0.0, 0.0);
        (to.x, to.y, to.r) = FIRST_SUN;
        self.pressed = false;
        self.drop.feel(Feel(0.75, 0.34));
        self.fill(Some(Inside::Press), None, 0.5);
        self.focus_on(Act::PressDrop);
    }

    pub(super) fn arrange_hello(&mut self) {
        // It lies on the flat stone.
        let (y, size) = first_drop(self.h);
        let clear = if self.narrow() && self.dark() { 0.45 } else { 1.0 };
        self.drop_to(Goal::round(self.w / 2.0, y, size).clear(clear));
    }

    /// It answers the press first, and only then changes shape.
    pub(super) fn press_drop(&mut self) {
        if std::mem::replace(&mut self.pressed, true) {
            return;
        }
        self.sound(Cue::Start);
        let answers = self.beat(0.14);
        self.after(answers, |play| play.go(Step::Name, false));
    }

    pub(super) fn ask_name(&mut self) {
        self.sky.pace = 4.4;
        (self.sky.to.gem, self.sky.to.pan, self.sky.to.lift) = (0.8, 0.0, 0.0);
        self.say(
            "What’s this place called?",
            "Your tabs will live in it. You can have more than one.",
            Place::Middle,
        );
        self.drop.feel(Feel(0.55, 0.24));
        self.fill(Some(Inside::Name), None, 0.17);
        let name = self.me.name.clone();
        self.name.set(&name);
        self.name.select_all();
        self.focus_on(Act::NameField);
    }

    pub(super) fn arrange_name(&mut self) {
        let wide = (self.w - 40.0).min(440.0);
        self.drop_to(Goal::new(self.w / 2.0, self.h * 0.6, wide, 76.0, 38.0).clear(0.35));
    }

    pub(super) fn name_done(&mut self) {
        let name = self.name.text.trim();
        self.me.name = if name.is_empty() { "Home".into() } else { name.into() };
        self.give_name(self.me.name.clone());
        self.wake_town(false);
        self.go(Step::Light, false);
    }

    /* The sun */

    /// How far to either side the sun can be hung in this window.
    fn sun_reach(&self) -> f32 {
        (self.w / self.h / 2.0 - 0.12).min(0.72)
    }

    fn light_name(&self) -> String {
        let night = if self.dark() { ", by night" } else { "" };
        format!("{}{night}.", PALETTES[self.me.light].name)
    }

    pub(super) fn hang_sun(&mut self) {
        let reach = self.sun_reach();
        // It hangs where it was left.
        let (x, y) = self.sun.unwrap_or(if self.dark() { (0.1, -0.12) } else { (0.0, 0.02) });
        self.sky.pace = 4.4;
        let to = &mut self.sky.to;
        (to.x, to.y, to.r) = (x.clamp(-reach, reach), y, if self.w < 600.0 { 0.09 } else { 0.115 });
        (to.pan, to.lift, to.gem) = (0.5, 1.0, 0.0);
        let across = to.x / reach;
        self.wake_town(false);
        if self.sun.is_some() {
            self.light_from(across, y);
        } else {
            self.me.light = light_at(across);
        }
        let about = format!("Hang the sun over {}. High is day, low is night.", self.place_name());
        self.say(self.light_name(), about, Place::Middle);
        self.fill(Some(Inside::Sun), None, 0.42);
        self.clue = super::play::Phrase::new("Drag it");
        self.drop.feel(Feel(0.4, 0.1));
        self.after(0.45, |play| {
            play.drop.feel(Feel(0.16, 0.05));
        });
        self.focus_on(Act::Sun);
    }

    pub(super) fn arrange_light(&mut self) {
        let now = self.sky.now();
        let (x, y) = self.to_stage(now.x, now.y);
        let size = now.r * self.h * 2.4;
        // The drop is around the sun, also in the hand: the hand moves the sun.
        self.drop.to(Goal::round(x, y, size).clear(1.0));
    }

    fn light_from(&mut self, across: f32, y: f32) {
        let hung = hang(across, y, self.me.light);
        self.me.light = hung.light;
        self.me.dark = Some(hung.night > if self.dark() { 0.4 } else { 0.6 });
        self.night = Some(hung.night);
        self.sky.colours_to = hung.colours;
    }

    pub(super) fn hang_at(&mut self, x: f32, y: f32) {
        let reach = self.sun_reach();
        let (x, y) = (x.clamp(-reach, reach), y.clamp(LOWEST, HIGHEST));
        let was = self.me.light;
        self.light_from(x / reach, y);
        if self.me.light != was {
            self.sound(Cue::Light(self.me.light));
        }
        self.sky.pace = 13.0;
        (self.sky.to.x, self.sky.to.y) = (x, y);
        self.drop.feel(Feel(0.16, 0.05));
        let (title, after) = (self.light_name(), self.beat(0.2));
        if let Some(said) = self.saying() {
            said.title.change(title, after);
        }
    }

    /// What to do with it is written on the sun, and steps aside while it's carried.
    pub(super) fn sun_let_go(&mut self, clue: &str) {
        let after = self.beat(0.2);
        self.clue.change(clue, after);
        if let Some(said) = self.saying() {
            said.text
                .change("Drag on for other colours, or press it to keep this one.", after);
        }
    }

    pub(super) fn keep_light(&mut self) {
        self.sun = Some((self.sky.to.x, self.sky.to.y));
        let dark = self.dark();
        self.me.dark = Some(dark);
        self.night = None;
        self.give_light();
        self.go(Step::Move, false);
    }

    pub(super) fn sun_key(&mut self, key: Key) -> bool {
        let (x, y) = match key {
            Key::Left => (-0.06, 0.0),
            Key::Right => (0.06, 0.0),
            Key::Up => (0.0, 0.03),
            Key::Down => (0.0, -0.03),
            _ => return false,
        };
        self.focus_on(Act::Sun);
        self.hang_at(self.sky.to.x + x, self.sky.to.y + y);
        self.sun_let_go("Enter to keep");
        true
    }

    /// What a screen reader says the sun is at.
    pub(super) fn sun_said(&self) -> String {
        let when = if self.dark() { "night" } else { "day" };
        format!(
            "The sun, {} by {when}. Arrows move it, Enter keeps it",
            PALETTES[self.me.light].name
        )
    }
}
