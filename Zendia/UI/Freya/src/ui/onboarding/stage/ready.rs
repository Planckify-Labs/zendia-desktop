/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Set up. The drop comes out of the sidebar and parts in two: straight to the web, or a look round first. And whoever
//! lives with the browser, who shows people round.

use skia_safe::Canvas;

use super::facts::Who;
use super::motion::{Curve, Fade, Feel, Goal};
use super::play::{Act, Id, Inside, Place, Play, Step, What};

/// What the keys do now, which whoever lives with them shows by their shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Mode {
    #[default]
    Browse,
    Type,
    Select,
}

/// One of the app's mascots, moved by the stage's loop and drawn on its canvas.
pub trait Someone {
    /// Someone of the same kind, for the stage that's rehearsed on.
    fn another(&self) -> Box<dyn Someone>;
    fn be(&mut self, who: Who, mode: Mode, portrait: bool);
    fn hop(&mut self);
    fn tap(&mut self);
    fn blink(&mut self);
    /// Where the pointer is from its middle, px.
    fn look(&mut self, x: f32, y: f32);
    fn step(&mut self, dt: f32, still: bool) -> bool;
    /// Draws it `size` px wide, its top left at the canvas's origin.
    fn paint(&self, canvas: &Canvas, size: f32, scale: f32);
}

#[derive(Default)]
pub struct Ready {
    pub someone: Option<Box<dyn Someone>>,
    /// The things Pip has around: an ad, an agent, two keys.
    pub things: Option<[Fade; 3]>,
    pub there: Option<Fade>,
    /// Where it stands, px, for its eyes.
    pub middle: Option<(f32, f32)>,
}

impl Ready {
    pub fn asleep(&mut self) {
        self.things = None;
        self.middle = None;
        if let Some(there) = &mut self.there {
            there.go(0.0, 0.16, 0.0);
        }
    }

    pub fn step(&mut self, dt: f32) -> bool {
        let mut moving = false;
        for fade in self.things.iter_mut().flatten().chain(&mut self.there) {
            moving |= fade.step(dt);
        }
        if self
            .there
            .as_ref()
            .is_some_and(|there| there.to == 0.0 && !there.moving())
        {
            self.there = None;
        }
        moving
    }
}

impl Play {
    /// Brings someone to the stage. Without anyone, it does without.
    pub fn meet(&mut self, someone: Box<dyn Someone>) {
        self.guide.someone = Some(someone);
        if self.step == Step::Ready {
            self.pip_comes();
        }
    }

    pub(super) fn be_ready(&mut self) {
        self.behind(1.54);
        let name = self.place_name();
        if let Some(window) = &mut self.window {
            window.name = name.clone();
        }
        self.say(
            format!("{name} is ready."),
            "Go straight in, or let Pip show you four things first.",
            Place::Beside,
        );
        let nook = self.nook();
        let from = Goal::round(nook.x, nook.y, 40.0).clear(0.5);
        self.drop_there = true;
        self.drop.jump(from);
        self.drop.feel(Feel(0.75, 0.28));
        self.fill(Some(Inside::Start), None, 0.38);
        self.add(Id::Guide, What::Guide, from, Feel(0.75, 0.28), 12);
        self.focus_on(Act::Start);
        let comes = self.beat(0.52);
        self.after(comes, |play| play.pip_comes());
    }

    fn pip_comes(&mut self) {
        let still = self.still();
        self.guide.things = Some(std::array::from_fn(|at| {
            let time = if still { 0.0 } else { 0.5 };
            Fade::between(0.0, 1.0, time, 0.06 * at as f32, Curve::Out)
        }));
        self.guide.there = Some(Fade::at(1.0));
        if let Some(someone) = &mut self.guide.someone {
            someone.be(Who::Pip, Mode::Browse, true);
            someone.hop();
        }
        self.blink_soon();
    }

    /// It blinks now and then, as it does in the browser.
    pub(super) fn blink_soon(&mut self) {
        if self.still() {
            return;
        }
        let when = 2.6 + (self.clock * 7.3).fract() as f32 * 3.4;
        self.after(when, |play| {
            if play.guide.there.is_some_and(|there| there.to > 0.0) {
                if let Some(someone) = &mut play.guide.someone {
                    someone.blink();
                }
                play.blink_soon();
            }
        });
    }

    pub(super) fn arrange_ready(&mut self) {
        let (w, h, narrow) = (self.w, self.h, self.narrow());
        let mid = self.across((self.taken() + w) / 2.0);
        let under = self.said_bottom();
        let room = h - if narrow { 104.0 } else { 0.0 } - under;
        let size = ((w - 64.0) / 2.0).min(room - 44.0).min(272.0).max(150.0);
        let y = under + (size / 2.0 + 20.0).max(room * 0.46);
        let apart = size / 2.0 + if narrow { 25.0 } else { 30.0 };
        // By night the glass is a little deeper, for the words.
        let clear = if self.dark() { 0.12 } else { 0.5 };
        self.drop_to(Goal::round(mid - apart, y, size).clear(clear));
        self.send(Id::Guide, Goal::round(mid + apart, y, size).clear(clear));
    }

    /// Whoever is there follows the pointer.
    pub(super) fn follow_eyes(&mut self) -> bool {
        let (Some((x, y)), Some((mx, my))) = (self.pointer, self.guide.middle) else {
            return false;
        };
        if let Some(someone) = &mut self.guide.someone {
            someone.look(x - mx, y - my);
        }
        true
    }

    /// And is glad to be asked.
    pub(super) fn hovered(&mut self) -> bool {
        let over = self.step == Step::Ready && self.hover == Some(Act::ShowMe);
        if over && !std::mem::replace(&mut self.pressed, true) {
            if let Some(someone) = &mut self.guide.someone {
                someone.hop();
            }
            return true;
        }
        if !over && self.step == Step::Ready {
            self.pressed = false;
        }
        false
    }

    pub(super) fn step_someone(&mut self, dt: f32) -> bool {
        let still = self.still();
        match (&self.guide.there, &mut self.guide.someone) {
            (Some(_), Some(someone)) => someone.step(dt, still),
            _ => false,
        }
    }
}
