/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What moves things on the stage: springs, given by how long they take and how much they bounce (as the app's own,
//! `liquid_glass/motion.rs`), and fades. All of them are stepped by the stage's one loop and say when they've stopped.

use std::f32::consts::TAU;

/// How a spring feels: how long it takes, in seconds, and how much it bounces (0 not at all).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Feel(pub f32, pub f32);

#[derive(Clone, Copy, Debug)]
pub struct Spring {
    pub v: f32,
    pub to: f32,
    pub speed: f32,
    feel: Feel,
    /// How large its numbers are, for knowing when it has as good as stopped.
    scale: f32,
}

impl Spring {
    pub fn new(v: f32, feel: Feel, scale: f32) -> Self {
        Self {
            v,
            to: v,
            speed: 0.0,
            feel,
            scale,
        }
    }

    pub fn feel(&mut self, feel: Feel) {
        self.feel = feel;
    }

    pub fn jump(&mut self, v: f32) {
        (self.v, self.to, self.speed) = (v, v, 0.0);
    }

    pub fn resting(&self) -> bool {
        self.v == self.to && self.speed == 0.0
    }

    /// Moves on by `dt` seconds; false once it has stopped.
    pub fn step(&mut self, dt: f32) -> bool {
        if self.resting() {
            return false;
        }
        let Feel(time, bounce) = self.feel;
        let (w, z) = (TAU / time.max(0.01), 1.0 - bounce);
        let parts = (dt * 240.0).ceil().max(1.0);
        let h = dt / parts;
        for _ in 0..parts as usize {
            self.speed += (w * w * (self.to - self.v) - 2.0 * z * w * self.speed) * h;
            self.v += self.speed * h;
        }
        if (self.to - self.v).abs() < 0.0005 * self.scale && self.speed.abs() < 0.005 * self.scale {
            self.jump(self.to);
            return false;
        }
        true
    }
}

/// A number that goes to its goal without ever passing it. The sky is made of these.
#[derive(Clone, Copy, Debug, Default)]
pub struct Follow {
    pub v: f32,
    pub to: f32,
    pub speed: f32,
}

impl Follow {
    pub fn jump(&mut self, v: f32) {
        (self.v, self.to, self.speed) = (v, v, 0.0);
    }

    pub fn step(&mut self, dt: f32, pace: f32) -> bool {
        if self.v == self.to && self.speed == 0.0 {
            return false;
        }
        // Critically damped, solved exactly, so a slow frame can't upset it.
        let away = self.v - self.to;
        let drift = self.speed + pace * away;
        let fall = (-pace * dt).exp();
        self.v = self.to + (away + drift * dt) * fall;
        self.speed = (self.speed - pace * drift * dt) * fall;
        if (self.v - self.to).abs() <= 0.0005 && self.speed.abs() <= 0.002 {
            self.jump(self.to);
            return false;
        }
        true
    }
}

/// How a fade runs between its ends.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Curve {
    /// CSS's `ease`.
    Ease,
    /// Fast at first, then settling: `cubic-bezier(.2, .8, .2, 1)`.
    Out,
}

impl Curve {
    pub fn at(self, t: f32) -> f32 {
        let (x1, y1, x2, y2) = match self {
            Curve::Ease => (0.25, 0.1, 0.25, 1.0),
            Curve::Out => (0.2, 0.8, 0.2, 1.0),
        };
        crate::ui::liquid_glass::spring::cubic_bezier(x1, y1, x2, y2, t)
    }
}

/// A number that goes to its goal in a set time.
#[derive(Clone, Copy, Debug)]
pub struct Fade {
    from: f32,
    pub to: f32,
    time: f32,
    delay: f32,
    passed: f32,
    curve: Curve,
}

impl Fade {
    pub fn at(v: f32) -> Self {
        Self {
            from: v,
            to: v,
            time: 0.0,
            delay: 0.0,
            passed: 0.0,
            curve: Curve::Ease,
        }
    }

    pub fn between(from: f32, to: f32, time: f32, delay: f32, curve: Curve) -> Self {
        Self {
            from,
            to,
            time,
            delay,
            passed: 0.0,
            curve,
        }
    }

    pub fn v(&self) -> f32 {
        if self.passed >= self.delay + self.time {
            return self.to;
        }
        let t = ((self.passed - self.delay) / self.time.max(1e-3)).clamp(0.0, 1.0);
        self.from + (self.to - self.from) * self.curve.at(t)
    }

    /// Sets off for `to` from wherever it is now, unless it's already on its way there.
    pub fn go(&mut self, to: f32, time: f32, delay: f32) {
        if self.to == to {
            return;
        }
        *self = Self::between(self.v(), to, time, delay, self.curve);
    }

    pub fn finish(&mut self) {
        self.passed = self.delay + self.time;
    }

    pub fn moving(&self) -> bool {
        self.passed < self.delay + self.time
    }

    pub fn step(&mut self, dt: f32) -> bool {
        if self.moving() {
            self.passed += dt;
        }
        self.moving()
    }
}

/// Where a piece of glass is: its middle, its size, its corner and how clear it is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Goal {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub r: f32,
    pub c: f32,
}

impl Goal {
    pub fn new(x: f32, y: f32, w: f32, h: f32, r: f32) -> Self {
        Self { x, y, w, h, r, c: 0.0 }
    }

    pub fn round(x: f32, y: f32, size: f32) -> Self {
        Self::new(x, y, size, size, size / 2.0)
    }

    pub fn clear(self, c: f32) -> Self {
        Self { c, ..self }
    }

    pub fn left(&self) -> f32 {
        self.x - self.w / 2.0
    }

    pub fn top(&self) -> f32 {
        self.y - self.h / 2.0
    }

    pub fn right(&self) -> f32 {
        self.x + self.w / 2.0
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h / 2.0
    }

    pub fn holds(&self, x: f32, y: f32) -> bool {
        (x - self.x).abs() <= self.w / 2.0 && (y - self.y).abs() <= self.h / 2.0
    }
}

/// How a piece answers a press, beside where it's going: its two scales, and a small pull after the pointer.
#[derive(Clone, Copy, Debug)]
struct Gel {
    w: Spring,
    h: Spring,
    x: Spring,
    y: Spring,
}

pub const PRESS: Feel = Feel(0.31, 0.29);
pub const RELEASE: Feel = Feel(0.41, 0.22);
/// A piece moving at this many px a second would stretch to twice its length; `STRETCH` is the most it does.
const STRETCH_SPEED: f32 = 5200.0;
const STRETCH: f32 = 0.24;
/// Panels don't stretch.
const STRETCH_SIZE: f32 = 190.0;

/// A piece of glass whose box is on springs. It stretches along the way it moves, and keeps its volume.
#[derive(Clone, Copy, Debug)]
pub struct Piece {
    springs: [Spring; 6],
    gel: Gel,
    pub life: Fade,
}

impl Piece {
    pub fn new(at: Goal, feel: Feel) -> Self {
        let spring = |v: f32, scale: f32| Spring::new(v, feel, scale);
        Self {
            springs: [
                spring(at.x, 100.0),
                spring(at.y, 100.0),
                spring(at.w, 100.0),
                spring(at.h, 100.0),
                spring(at.r, 100.0),
                spring(at.c, 1.0),
            ],
            gel: Gel {
                w: Spring::new(1.0, RELEASE, 1.0),
                h: Spring::new(1.0, RELEASE, 1.0),
                x: Spring::new(0.0, RELEASE, 10.0),
                y: Spring::new(0.0, RELEASE, 10.0),
            },
            life: Fade::at(1.0),
        }
    }

    fn list(at: Goal) -> [f32; 6] {
        [at.x, at.y, at.w, at.h, at.r, at.c]
    }

    fn goal(v: [f32; 6]) -> Goal {
        let [x, y, w, h, r, c] = v;
        Goal { x, y, w, h, r, c }
    }

    /// Sets off for `to`; once there, asking again asks for nothing.
    pub fn to(&mut self, to: Goal) -> &mut Self {
        for (spring, v) in self.springs.iter_mut().zip(Self::list(to)) {
            spring.to = v;
        }
        self
    }

    pub fn feel(&mut self, feel: Feel) -> &mut Self {
        self.springs.iter_mut().for_each(|spring| spring.feel(feel));
        self
    }

    pub fn jump(&mut self, to: Goal) {
        for (spring, v) in self.springs.iter_mut().zip(Self::list(to)) {
            spring.jump(v);
        }
    }

    pub fn now(&self) -> Goal {
        Self::goal(self.springs.map(|spring| spring.v))
    }

    pub fn aim(&self) -> Goal {
        Self::goal(self.springs.map(|spring| spring.to))
    }

    pub fn speed(&self) -> (f32, f32) {
        (self.springs[0].speed, self.springs[1].speed)
    }

    /// A push on its width and height, as when something runs into it.
    pub fn bump(&mut self, wide: f32, tall: f32) {
        self.springs[2].speed += wide;
        self.springs[3].speed += tall;
    }

    pub fn flex(&mut self, [w, h, x, y]: [f32; 4], feel: Feel) {
        let gel = &mut self.gel;
        for (spring, to) in [(&mut gel.w, w), (&mut gel.h, h), (&mut gel.x, x), (&mut gel.y, y)] {
            spring.feel(feel);
            spring.to = to;
        }
    }

    /// Moves on by `dt`; false once it's at rest.
    pub fn step(&mut self, dt: f32, still: bool) -> bool {
        let gel = &mut self.gel;
        let all = self
            .springs
            .iter_mut()
            .chain([&mut gel.w, &mut gel.h, &mut gel.x, &mut gel.y]);
        if still {
            all.for_each(|spring| spring.jump(spring.to));
            self.life.finish();
            return false;
        }
        let mut moving = false;
        for spring in all {
            moving |= spring.step(dt);
        }
        moving | self.life.step(dt)
    }

    /// Its box as it's drawn: stretched by its speed, and answering a press.
    pub fn shown(&self) -> Goal {
        let now = self.now();
        let (sx, sy) = self.speed();
        let fast = sx.hypot(sy);
        let pull = if now.w.min(now.h) < STRETCH_SIZE {
            (fast / STRETCH_SPEED).min(STRETCH)
        } else {
            0.0
        };
        let along = if fast > 1.0 { sx.abs() / fast } else { 0.0 };
        let gel = &self.gel;
        Goal {
            x: now.x + gel.x.v,
            y: now.y + gel.y.v,
            w: (now.w * (1.0 + pull * (along - (1.0 - along) * 0.6)) * gel.w.v).max(0.0),
            h: (now.h * (1.0 + pull * (1.0 - along - along * 0.6)) * gel.h.v).max(0.0),
            r: (now.r * gel.w.v.max(gel.h.v).max(1.0)).max(0.0),
            c: now.c.clamp(0.0, 1.0),
        }
    }

    /// How much larger than at rest a press has made it, for what's written on it.
    pub fn grown(&self) -> f32 {
        (self.gel.w.v + self.gel.h.v) / 2.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spring_arrives_and_stops() {
        let mut spring = Spring::new(0.0, Feel(0.5, 0.2), 100.0);
        spring.to = 300.0;
        let mut most = 0.0f32;
        let mut frames = 0;
        while spring.step(1.0 / 60.0) {
            most = most.max(spring.v);
            frames += 1;
            assert!(frames < 240, "it never stopped");
        }
        assert_eq!(spring.v, 300.0);
        assert!(most > 300.0 && most < 330.0, "it bounced to {most}");
        assert!(!spring.step(1.0 / 60.0));
    }

    #[test]
    fn the_sky_never_passes_its_goal_whatever_the_frame_rate() {
        for dt in [0.004, 0.0167, 0.034] {
            let mut pan = Follow::default();
            pan.to = 1.0;
            for _ in 0..2000 {
                if !pan.step(dt, 4.4) {
                    break;
                }
                assert!(pan.v <= 1.0001);
            }
            assert_eq!(pan.v, 1.0);
        }
    }

    #[test]
    fn a_fade_turned_round_midway_goes_on_from_where_it_was() {
        let mut fade = Fade::at(0.0);
        fade.go(1.0, 0.2, 0.0);
        fade.step(0.1);
        let midway = fade.v();
        assert!(midway > 0.1 && midway < 1.0);
        fade.go(0.0, 0.2, 0.0);
        assert!((fade.v() - midway).abs() < 1e-4);
        while fade.step(0.05) {}
        assert_eq!(fade.v(), 0.0);
    }
}
