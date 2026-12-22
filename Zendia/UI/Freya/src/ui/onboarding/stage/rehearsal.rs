/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! While the stage rests, what may be done next is played through where nobody sees it, a few pictures a frame. The
//! graphics card then knows every shader, and the icons, words and marks are drawn already when they're needed in the
//! middle of a movement. What's half there is drawn differently from what's settled, so each movement is gone through as
//! a whole.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::mem::{replace, take};
use std::time::{Duration, Instant};

use skia_safe::{Canvas, Color, Rect};

use super::glass::surface_like;
use super::motion::Fade;
use super::play::{Act, Play, Step};

/// What's gone through: the moment, what's been done in it, and what's done now. What can be done in the moment that's on
/// comes first, and then this order holds: what has the most to prepare soon follows the first few, for whoever is quick.
const SCENES: [(Step, &[Act], Act); 16] = [
    (Step::Hello, &[], Act::PressDrop),
    (Step::Name, &[], Act::NameDone),
    (Step::Apps, &[], Act::Enough),
    (Step::Ready, &[], Act::ShowMe),
    (Step::Light, &[], Act::Sun),
    (Step::Move, &[], Act::Source(0)),
    (Step::Move, &[], Act::Nothing),
    (Step::Apps, &[], Act::Site(0)),
    (Step::Ready, &[], Act::Start),
    (Step::Ads, &[], Act::Go(Step::Errand)),
    (Step::Errand, &[], Act::Send),
    (Step::Errand, &[Act::Send], Act::Go(Step::Command)),
    (Step::Command, &[], Act::OpenBar),
    (Step::Command, &[], Act::Go(Step::Keys)),
    (Step::Keys, &[], Act::SeeKeys),
    (Step::Keys, &[], Act::NoKeys),
];

/// How long the stage rests before it goes on rehearsing, s.
const REST: f32 = 0.12;
/// How far the scene goes on from one picture to the next, in frames of a 60th of a second: most happens at first.
const AT_FIRST: usize = 4;
const LATER: usize = 12;
/// How long the first part is, s.
const FIRST_PART: f32 = 1.2;
/// How long a scene may be, s.
const LONGEST: f32 = 6.0;
/// A frame that took no longer than this leaves time for more than one picture in the next.
const IN_TIME: Duration = Duration::from_millis(20);
/// For how many more pictures what a scene ends with is kept without being used.
const KEPT_FOR: u64 = 60 * 120;

#[derive(Default)]
pub struct Rehearsal {
    /// The scenes that have been gone through, a bit each.
    done: Cell<u32>,
    /// Whether it's going on now.
    on: Cell<bool>,
    scene: RefCell<Option<Box<Scene>>>,
    /// When it last drew something.
    drew: Cell<Option<Instant>>,
}

/// A scene that's being gone through, on a stage of its own.
struct Scene {
    index: usize,
    play: Play,
    played: f32,
    eases: HashMap<u64, Fade>,
}

impl Scene {
    fn new(of: &Play, index: usize) -> Self {
        let (step, before, act) = &SCENES[index];
        let (w, h) = of.size();
        let mut play = Play::new(of.facts.clone(), of.me.clone(), w, h, *step);
        play.resize(w, h, of.dpr);
        play.kept = of.kept.clone();
        play.quality = 0.25;
        if let Some(someone) = &of.guide.someone {
            play.meet(someone.another());
        }
        play.settle();
        for act in before.iter() {
            play.act(act.clone(), true);
            play.settle();
        }
        play.act(act.clone(), true);
        Self {
            index,
            play,
            played: 0.0,
            eases: HashMap::new(),
        }
    }

    /// Goes on to the next picture. False once there's none after it.
    fn go_on(&mut self) -> bool {
        let frames = if self.played < FIRST_PART { AT_FIRST } else { LATER };
        let mut moving = false;
        for _ in 0..frames {
            moving = self.play.advance(1.0 / 60.0);
        }
        self.played += frames as f32 / 60.0;
        self.played < LONGEST && (moving || !self.play.rests_for(1.5))
    }
}

impl Play {
    fn to_rehearse(&self) -> Option<usize> {
        let (done, now) = (self.rehearsal.done.get(), self.step_now());
        let next = |fits: fn(Step, Step) -> bool| {
            (0..SCENES.len()).find(|index| done & (1 << index) == 0 && fits(SCENES[*index].0, now))
        };
        next(|step, now| step == now).or_else(|| next(|step, now| step > now))
    }

    /// Whether nothing is to happen by itself in the next `secs`.
    pub fn rests_for(&self, secs: f32) -> bool {
        self.next_due().is_none_or(|due| due > secs)
    }

    /// How long until the loop is to come back, though nothing moves.
    pub fn wakes_in(&self) -> Option<f32> {
        let rehearses = self.to_rehearse().map(|_| REST);
        self.next_due().into_iter().chain(rehearses).min_by(f32::total_cmp)
    }

    /// The stage has rested: from now on every frame may take a little longer, until something moves.
    pub fn may_rehearse(&self) {
        self.rehearsal
            .on
            .set(self.rests_for(0.05) && self.to_rehearse().is_some());
    }

    /// Whether it's rehearsing, so the frames have to go on though nothing moves.
    pub fn rehearses(&self) -> bool {
        self.rehearsal.on.get()
    }

    /// Something moves now, so not in this frame.
    pub fn no_rehearsal(&self) {
        self.rehearsal.on.set(false);
        self.rehearsal.drew.set(None);
    }

    /// Goes on with the scene that's due and has its next picture drawn. Whether that was its last one, or None if
    /// there's nothing left to go through.
    fn next_picture(&self, draw: impl FnOnce(&Play)) -> Option<bool> {
        let index = self.to_rehearse()?;
        let mut kept_scene = self.rehearsal.scene.borrow_mut();
        let scene = kept_scene
            .take_if(|scene| scene.index == index && scene.play.size() == self.size() && scene.play.dpr == self.dpr);
        // The words and marks it draws are for the real stage. What's under the pointer is that one's own.
        let (hits, eases, easing) = {
            let mut kept = self.kept.borrow_mut();
            let eases = scene.as_ref().map(|scene| scene.eases.clone()).unwrap_or_default();
            (take(&mut kept.hits), replace(&mut kept.eases, eases), kept.easing)
        };
        let mut scene = scene.unwrap_or_else(|| Box::new(Scene::new(self, index)));
        let is_last = !scene.go_on();
        // What's only there on the way comes in many sizes, too many to keep.
        self.kept.borrow_mut().ahead = if is_last { KEPT_FOR } else { 0 };
        draw(&scene.play);
        {
            let mut kept = self.kept.borrow_mut();
            scene.eases = replace(&mut kept.eases, eases);
            (kept.hits, kept.easing, kept.ahead) = (hits, easing, 0);
        }
        if is_last {
            self.rehearsal.done.set(self.rehearsal.done.get() | (1 << index));
        }
        *kept_scene = (!is_last).then_some(scene);
        Some(is_last)
    }

    /// Draws what's next under what `canvas` gets in this frame.
    pub(super) fn rehearse(&self, canvas: &Canvas) {
        if !self.rehearses() {
            return;
        }
        // Without a graphics card there's no shader to prepare, and drawing takes long.
        if canvas.recording_context().is_none() {
            self.rehearsal.done.set(u32::MAX);
        }
        let before = self.rehearsal.drew.replace(Some(Instant::now()));
        let has_time = before.is_some_and(|before| before.elapsed() < IN_TIME);
        for _ in 0..if has_time { 3 } else { 1 } {
            if self.draw_next(canvas).is_none() {
                return self.no_rehearsal();
            }
        }
    }

    fn draw_next(&self, canvas: &Canvas) -> Option<bool> {
        self.next_picture(|play| {
            let (wide, tall) = play.px();
            let Some(mut surface) = surface_like(canvas, wide, tall) else {
                return;
            };
            surface.canvas().clear(Color::TRANSPARENT);
            // The browser shows through the last moment, so there's something behind it here as well.
            let beneath = (play.step_now() == Step::End).then(|| surface.image_snapshot());
            play.paint(surface.canvas(), beneath.as_ref());
            // The card is only given what ends up on the window. The valley covers it at once.
            canvas.draw_image_rect(
                surface.image_snapshot(),
                None,
                Rect::from_wh(1.0, 1.0),
                &skia_safe::Paint::default(),
            );
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::onboarding::stage::facts::{Answers, Facts};

    #[test]
    fn every_movement_ahead_is_gone_through_and_comes_to_an_end() {
        let mut play = Play::new(Facts::default(), Answers::default(), 1440.0, 900.0, Step::Hello);
        play.settle();
        let (mut pictures, mut scenes) = (0, 0);
        while let Some(is_last) = play.next_picture(|_| {}) {
            pictures += 1;
            scenes += usize::from(is_last);
            assert!(pictures < 60 * 12, "too much to go through at Hello");
        }
        assert_eq!(scenes, SCENES.len());
        assert_eq!(play.wakes_in(), play.next_due());
    }

    #[test]
    fn what_lies_behind_is_left_out() {
        let play = Play::new(Facts::default(), Answers::default(), 1440.0, 900.0, Step::Keys);
        assert_eq!(play.to_rehearse().map(|index| SCENES[index].0), Some(Step::Keys));
        play.rehearsal.done.set(1 << 14 | 1 << 15);
        assert_eq!(play.to_rehearse(), None);
    }

    #[test]
    fn what_can_be_done_now_comes_first() {
        let play = Play::new(Facts::default(), Answers::default(), 1440.0, 900.0, Step::Move);
        let mut steps = Vec::new();
        while let Some(index) = play.to_rehearse() {
            steps.push(SCENES[index].0);
            play.rehearsal.done.set(play.rehearsal.done.get() | 1 << index);
        }
        assert_eq!(steps[..4], [Step::Move, Step::Move, Step::Apps, Step::Ready]);
        assert_eq!(steps.len(), SCENES.len() - 3);
    }
}
