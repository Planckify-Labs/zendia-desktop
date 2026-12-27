/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The mascots that show the vim mode: Pip, Duo and Drop ([`Mascot`]).
//!
//! Each is a coloured body and a piece of Zendia's Liquid Glass, both one shape (a rounded box, or that box cut
//! straight across) given by a few numbers. A mode is a [`Pose`] of those numbers, and springs carry each number to the
//! next pose, so a change of mode midway through another just bends the movement. A shader draws the body, and the glass
//! over it is the window's own material ([`paint_field_glass`]): it frosts and bends the body and the page alike.
//!
//! A mascot costs nothing at rest: it asks for frames only while something moves, and its idle movement runs for a few
//! seconds after it wakes, not for as long as it shows.

use crate::ui::liquid_glass::adapt::use_adaptation;
use crate::ui::liquid_glass::glass::Visual;
use crate::ui::liquid_glass::skia::Uniforms;
use crate::ui::liquid_glass::spring::{drive, solve};
use crate::ui::liquid_glass::{
    Adaptation, FieldLook, GlassAppearance, GlassMaterial, GlassScheme, GlassTokens, GlassVariant, OverDesktop,
    Rgba as GlassRgba, field_glass_effect, paint_field_glass, use_glass_appearance,
};
use crate::ui::theme::{Rgba, use_theme};
use crate::ui::vim::mascot_data::{LETTER_E, LETTER_I, LETTER_L, LETTER_N, LETTER_T, LETTER_V, LETTER_W, LetterSpec};
use freya::engine::prelude::{Canvas, Paint, PathBuilder, SkColor, SkPathFillType, SkPoint, SkRect};
use freya::prelude::*;
use skia_safe::RuntimeEffect;
use std::cell::OnceCell;
use std::f32::consts::{PI, TAU};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use zendia_browser_core::input_state::Mascot;
use zendia_browser_core::model::InputMode;

/// Full-size layout width and height of the mascot in logical pixels.
pub const MASCOT_FULL_SIZE: f32 = 132.0;
/// Scale factor when the statusline rests shrunk in the corner (`zendia.statusline.show = "shrink"`).
pub const MASCOT_REST_SCALE: f32 = 0.4;
/// Springs as `(stiffness, damping)` pairs, as Zendia's first mascot moved.
pub const SPRING_WHOLE: (f32, f32) = (300.0, 31.0);
const SPRING_SIZES: (f32, f32) = (320.0, 21.0);
/// Minimum randomized eye blink delay.
const BLINK_MIN_MS: u64 = 2600;
/// Range added to `BLINK_MIN_MS` (`2600..=6000 ms`).
const BLINK_RANGE_MS: u64 = 3400;
/// How long a blink takes, in seconds.
const BLINK_SECONDS: f32 = 0.18;
/// How long the idle movement runs after the mascot wakes, in seconds, its last second fading out.
const IDLE_SECONDS: f32 = 6.0;
/// How long the glass takes to circle while an agent works, in seconds.
const TURN_SECONDS: f32 = 3.4;
/// Time between the starts of two turns.
const TURN_EVERY: Duration = Duration::from_millis(8500);
/// Half the layout box in the mascot's own units. Poses reach about 0.72; shadows and hops go past the box.
const VIEW: f32 = 0.78;
/// Half the box it's drawn in, which leaves room for a shadow and a hop.
const REACH: f32 = 1.2;
/// The line a hop squashes against and leans from.
const GROUND: f32 = 0.7;
/// The letters' size: units per unit of [`LetterSpec::polygons`].
const LETTER_SCALE: f32 = 0.21;

/// The colours each mode runs through, from the mode's own colour. Equally vivid in light and dark themes.
fn mode_colors(mode: InputMode) -> [Rgba; 3] {
    let own = mascot_mode_color(mode);
    match mode {
        InputMode::Normal => [own, Rgba::rgb(0x8f, 0xe3, 0xa8), TEAL],
        InputMode::Insert => [own, Rgba::rgb(0xe3, 0xa0, 0xf5), PURPLE],
        InputMode::Visual => [own, Rgba::rgb(0xa1, 0xa2, 0xff), BLUE],
        InputMode::Explorer => [own, Rgba::rgb(0xfe, 0xb7, 0xb0), PINK],
        InputMode::Toolbar => [own, Rgba::rgb(0x69, 0xc0, 0xdf), TEAL],
        InputMode::Library => [own, Rgba::rgb(0x69, 0xc0, 0xdf), BLUE],
        InputMode::Window => [own, Rgba::rgb(0xfd, 0x9f, 0xab), PINK],
    }
}

const AMBER: Rgba = Rgba::rgb(0xff, 0xc7, 0x77);
const PINK: Rgba = Rgba::rgb(0xfc, 0xa7, 0xea);
const PURPLE: Rgba = Rgba::rgb(0xc0, 0x99, 0xff);
const BLUE: Rgba = Rgba::rgb(0x82, 0xaa, 0xff);
const TEAL: Rgba = Rgba::rgb(0x4f, 0xd6, 0xbe);
/// The logo's colours, for a mascot shown as itself and not as a mode.
const LOGO_COLORS: [Rgba; 3] = [AMBER, PINK, PURPLE];

/// Bright dark-variant Tokyonight mode colors (the mascot stays equally vivid in both light and dark themes).
pub fn mascot_mode_color(mode: InputMode) -> Rgba {
    match mode {
        InputMode::Normal => Rgba::rgb(0xc3, 0xe8, 0x8d),
        InputMode::Insert => Rgba::rgb(0xfc, 0xa7, 0xea),
        InputMode::Visual => Rgba::rgb(0xc0, 0x99, 0xff),
        InputMode::Explorer => Rgba::rgb(0xff, 0xc7, 0x77),
        InputMode::Toolbar => Rgba::rgb(0x82, 0xaa, 0xff),
        InputMode::Library => Rgba::rgb(0x4f, 0xd6, 0xbe),
        InputMode::Window => Rgba::rgb(0xff, 0x96, 0x6c),
    }
}

/// Pure-Rust deterministic sine (avoids platform-dependent libm `f32::sin`).
fn sin_f32(x: f32) -> f32 {
    let two_pi = 2.0 * PI;
    let mut a = x % two_pi;
    if a > PI {
        a -= two_pi;
    } else if a < -PI {
        a += two_pi;
    }
    if a > PI * 0.5 {
        a = PI - a;
    } else if a < -PI * 0.5 {
        a = -PI - a;
    }
    let a2 = a * a;
    a * (1.0 - a2 * (1.0 / 6.0 - a2 * (1.0 / 120.0 - a2 * (1.0 / 5040.0 - a2 / 362_880.0))))
}

/// Pure-Rust deterministic cosine (avoids platform-dependent libm `f32::cos`).
fn cos_f32(x: f32) -> f32 {
    sin_f32(x + PI * 0.5)
}

/// Pure-Rust deterministic exponential for small magnitudes (avoids platform-dependent libm `f32::exp`).
fn exp_f32(x: f32) -> f32 {
    // Range-reduce by halving 4 times so |u| < 0.5, evaluate degree-6 Taylor, then square 4 times.
    let u = x / 16.0;
    let t = 1.0 + u * (1.0 + u * (0.5 + u * (1.0 / 6.0 + u * (1.0 / 24.0 + u * (1.0 / 120.0 + u / 720.0)))));
    let t2 = t * t;
    let t4 = t2 * t2;
    let t8 = t4 * t4;
    t8 * t8
}

/// Evaluates the exact closed-form 2nd-order damped harmonic oscillator step response for `(stiffness, damping)` over
/// `duration_s` seconds at normalized progress `t` in `0.0..=1.0` (`SL-04`).
pub fn spring_response(t: f32, (k, c): (f32, f32), duration_s: f32) -> f32 {
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    let tau = t * duration_s;
    let alpha = 0.5 * c;
    let disc = k - alpha * alpha;
    if disc > 1e-4 {
        let omega_d = disc.sqrt();
        let env = exp_f32(-alpha * tau);
        1.0 - env * (cos_f32(omega_d * tau) + (alpha / omega_d) * sin_f32(omega_d * tau))
    } else {
        let env = exp_f32(-alpha * tau);
        1.0 - env * (1.0 + alpha * tau)
    }
}

/// Evaluates staggered per-part jelly pop scale in `0.0..` for part index `k` (later parts follow earlier ones).
/// Matches the fork's `35 + k*22ms` in and `15 + k*14ms` out stagger (`VIM-SL-01`).
pub fn part_pop_scale(pop_t: f32, entering: bool, part_idx: usize) -> f32 {
    let t = pop_t.clamp(0.0, 1.0);
    if t <= 0.001 {
        return 0.0;
    }
    if t >= 0.999 {
        return 1.0;
    }
    if entering {
        let delay = (35.0 + part_idx as f32 * 22.0) / 280.0;
        let span = (1.0 - delay).max(0.25);
        let local = ((t - delay) / span).clamp(0.0, 1.0);
        if local <= 0.0 {
            0.0
        } else {
            spring_response(local, SPRING_SIZES, 0.52).max(0.0)
        }
    } else {
        // Exiting: pop_t moves 1.0 -> 0.0; map elapsed = 1.0 - t with 15 + k*14ms stagger.
        let elapsed = 1.0 - t;
        let delay = (15.0 + part_idx as f32 * 14.0) / 200.0;
        let span = (1.0 - delay).max(0.25);
        let local = ((elapsed - delay) / span).clamp(0.0, 1.0);
        (1.0 - local * local * (3.0 - 2.0 * local)).clamp(0.0, 1.0)
    }
}

/// Computes the next randomized eye blink delay in `2600..=6000 ms` from a mutable xorshift64 seed (`VIM-SL-10`).
pub fn next_blink_delay_ms(seed: &mut u64) -> u64 {
    let mut x = if *seed == 0 { 0x9E37_79B9_7F4A_7C15 } else { *seed };
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *seed = x;
    BLINK_MIN_MS + (x % (BLINK_RANGE_MS + 1))
}

/// Where each number of a [`Pose`] is. A shape is its middle, half its width and height, the way its flat side faces,
/// how far along that way it is cut (as a share of itself, [`WHOLE`] if it isn't), and its corners' roundness.
const BODY: usize = 0;
const GLASS: usize = 7;
const FACING: usize = 4;
const CUT: usize = 5;
/// The eyes: their middle, the distance between them, their height, and where they look.
const EYES: usize = 14;
const POSE_LEN: usize = 20;
type Pose = [f32; POSE_LEN];
type Shape = [f32; 7];

const WHOLE: f32 = 9.0;

const fn whole(x: f32, y: f32, half_width: f32, half_height: f32) -> Shape {
    [x, y, half_width, half_height, 0.0, WHOLE, 1.0]
}

const fn boxed(x: f32, y: f32, half_width: f32, half_height: f32, roundness: f32) -> Shape {
    [x, y, half_width, half_height, 0.0, WHOLE, roundness]
}

/// Half a disc (or oval) whose flat side faces `degrees`, clockwise from the right.
const fn half(x: f32, y: f32, half_width: f32, half_height: f32, degrees: f32) -> Shape {
    [x, y, half_width, half_height, degrees * PI / 180.0, 0.0, 1.0]
}

const fn pose(body: Shape, glass: Shape, eyes: [f32; 6]) -> Pose {
    let mut out = [0.0; POSE_LEN];
    let mut index = 0;
    while index < 7 {
        out[BODY + index] = body[index];
        out[GLASS + index] = glass[index];
        if index < 6 {
            out[EYES + index] = eyes[index];
        }
        index += 1;
    }
    out
}

/// Each character's poses: normal, insert, visual, explorer, toolbar, library, window.
#[rustfmt::skip]
const PIP: [Pose; 7] = [
    pose(whole(-0.2, -0.2, 0.42, 0.42), half(-0.08, -0.08, 0.72, 0.72, -135.0), [-0.3, -0.3, 0.2, 0.17, 0.0, 0.0]),
    pose(whole(-0.29, 0.0, 0.25, 0.62), half(-0.05, 0.03, 0.6, 0.6, 180.0), [-0.31, -0.3, 0.17, 0.18, 0.02, 0.01]),
    pose(whole(-0.02, 0.0, 0.64, 0.33), half(0.02, 0.02, 0.6, 0.6, 180.0), [-0.3, -0.02, 0.2, 0.17, 0.03, 0.0]),
    pose(whole(0.2, 0.02, 0.43, 0.43), half(0.14, 0.02, 0.68, 0.68, 0.0), [0.38, -0.02, 0.19, 0.17, -0.03, 0.0]),
    pose(whole(0.0, 0.2, 0.43, 0.43), half(0.0, 0.1, 0.7, 0.7, 90.0), [0.0, 0.34, 0.21, 0.16, 0.0, -0.03]),
    pose(whole(0.0, -0.16, 0.43, 0.43), half(0.0, 0.0, 0.7, 0.7, -90.0), [0.0, -0.24, 0.21, 0.15, 0.0, 0.03]),
    pose(whole(0.0, 0.0, 0.6, 0.6), half(0.0, 0.0, 0.6, 0.6, 180.0), [-0.29, -0.06, 0.2, 0.18, 0.02, 0.0]),
];

#[rustfmt::skip]
const DUO: [Pose; 7] = [
    pose(half(-0.02, -0.14, 0.6, 0.6, 0.0), half(0.04, 0.14, 0.6, 0.6, 180.0), [-0.25, -0.18, 0.2, 0.18, 0.0, 0.0]),
    pose(half(-0.02, -0.1, 0.34, 0.68, 0.0), half(0.03, 0.1, 0.34, 0.68, 180.0), [-0.17, -0.3, 0.13, 0.17, 0.02, 0.0]),
    pose(half(-0.17, 0.02, 0.58, 0.58, 90.0), half(0.17, -0.03, 0.58, 0.58, -90.0), [-0.2, -0.24, 0.22, 0.17, 0.04, 0.0]),
    pose(half(-0.05, 0.06, 0.62, 0.62, 25.0), half(0.05, -0.02, 0.62, 0.62, 205.0), [-0.28, 0.1, 0.2, 0.18, -0.04, 0.0]),
    pose(half(0.0, 0.08, 0.6, 0.6, -90.0), half(0.1, 0.14, 0.6, 0.6, 90.0), [0.0, 0.33, 0.22, 0.16, 0.0, -0.04]),
    pose(half(-0.3, -0.08, 0.5, 0.5, -68.0), half(0.3, -0.08, 0.5, 0.5, -112.0), [-0.33, 0.1, 0.19, 0.15, 0.03, 0.02]),
    pose(half(-0.12, 0.0, 0.58, 0.58, 0.0), half(0.12, 0.0, 0.58, 0.58, 180.0), [-0.35, -0.05, 0.2, 0.18, 0.03, 0.0]),
];

#[rustfmt::skip]
const DROP: [Pose; 7] = [
    pose(whole(0.2, 0.25, 0.28, 0.28), whole(0.0, 0.0, 0.64, 0.64), [-0.08, -0.18, 0.26, 0.19, 0.0, 0.0]),
    pose(whole(0.0, 0.32, 0.23, 0.23), whole(0.0, 0.0, 0.37, 0.7), [0.0, -0.26, 0.2, 0.19, 0.0, 0.02]),
    pose(whole(0.36, 0.03, 0.27, 0.27), whole(0.0, 0.03, 0.76, 0.42), [-0.24, -0.04, 0.24, 0.18, 0.03, 0.0]),
    pose(whole(-0.22, 0.16, 0.28, 0.28), whole(-0.02, 0.02, 0.66, 0.58), [-0.2, -0.2, 0.24, 0.19, -0.05, 0.0]),
    pose(whole(0.0, -0.2, 0.28, 0.28), whole(0.0, 0.02, 0.6, 0.62), [0.0, 0.22, 0.26, 0.17, 0.0, -0.05]),
    pose(whole(0.0, 0.34, 0.26, 0.26), boxed(0.0, 0.1, 0.74, 0.5, 0.75), [0.0, -0.1, 0.26, 0.15, 0.0, 0.05]),
    pose(whole(0.17, 0.17, 0.28, 0.28), boxed(0.0, 0.0, 0.6, 0.6, 0.5), [-0.06, -0.2, 0.28, 0.19, 0.0, 0.0]),
];

fn pose_of(mascot: Mascot, mode: InputMode) -> &'static Pose {
    let poses = match mascot {
        Mascot::Pip => &PIP,
        Mascot::Duo => &DUO,
        Mascot::Drop => &DROP,
    };
    match mode {
        InputMode::Normal => &poses[0],
        InputMode::Insert => &poses[1],
        InputMode::Visual => &poses[2],
        InputMode::Explorer => &poses[3],
        InputMode::Toolbar => &poses[4],
        InputMode::Library => &poses[5],
        InputMode::Window => &poses[6],
    }
}

fn letter_of(mode: InputMode) -> &'static LetterSpec {
    match mode {
        InputMode::Normal => &LETTER_N,
        InputMode::Insert => &LETTER_I,
        InputMode::Visual => &LETTER_V,
        InputMode::Explorer => &LETTER_E,
        InputMode::Toolbar => &LETTER_T,
        InputMode::Library => &LETTER_L,
        InputMode::Window => &LETTER_W,
    }
}

/// Drop's face is on its glass, with the body inside; the others' is on the body.
fn face_on_glass(mascot: Mascot) -> bool {
    mascot == Mascot::Drop
}

/// A number on a spring: its value and speed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Sprung {
    value: f32,
    speed: f32,
}

impl Sprung {
    fn at(value: f32) -> Self {
        Self { value, speed: 0.0 }
    }

    /// Moves toward `target`; true while it hasn't come to rest there.
    fn advance(&mut self, target: f32, (stiffness, damping): (f32, f32), dt: f32) -> bool {
        let (offset, speed) = solve(self.value - target, self.speed, stiffness, damping, dt);
        if offset.abs() < 0.0008 && speed.abs() < 0.01 {
            *self = Self::at(target);
            return false;
        }
        self.value = target + offset;
        self.speed = speed;
        true
    }
}

/// What a mascot is asked to do. The counters each play one movement when they change.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Wanted {
    mascot: Mascot,
    mode: InputMode,
    portrait: bool,
    awake: bool,
    asleep: bool,
    blinks: u64,
    hops: u64,
    taps: u64,
    turns: u64,
    look: (f32, f32),
}

/// A mascot in motion.
#[derive(Clone, Debug)]
struct Rig {
    wanted: Wanted,
    pose: [Sprung; POSE_LEN],
    colors: [[f32; 3]; 3],
    lift: Sprung,
    squash: Sprung,
    lean: Sprung,
    eyelids: Sprung,
    look: [Sprung; 2],
    letter: Sprung,
    /// The letter shown, which trails the mode until the last one has shrunk away.
    lettered: InputMode,
    clock: f32,
    tapped: f32,
    idle: f32,
    blink: f32,
    turn: Option<f32>,
}

impl Rig {
    fn new(wanted: Wanted) -> Self {
        let mut rig = Self {
            wanted,
            pose: [Sprung::default(); POSE_LEN],
            colors: [[0.0; 3]; 3],
            lift: Sprung::default(),
            squash: Sprung::default(),
            lean: Sprung::default(),
            eyelids: Sprung::default(),
            look: [Sprung::default(); 2],
            letter: Sprung::at(1.0),
            lettered: wanted.mode,
            clock: 0.0,
            tapped: 0.0,
            idle: if wanted.awake { IDLE_SECONDS } else { 0.0 },
            blink: 0.0,
            turn: None,
        };
        rig.land();
        rig
    }

    fn goal_colors(&self) -> [[f32; 3]; 3] {
        let colors = if self.wanted.portrait {
            LOGO_COLORS
        } else {
            mode_colors(self.wanted.mode)
        };
        colors.map(|color| [color.r, color.g, color.b].map(|part| part as f32 / 255.0))
    }

    /// Puts everything where it's going at once.
    fn land(&mut self) {
        self.pose = pose_of(self.wanted.mascot, self.wanted.mode).map(Sprung::at);
        self.colors = self.goal_colors();
        self.lettered = self.wanted.mode;
        self.letter = Sprung::at(1.0);
        self.eyelids = Sprung::at(if self.wanted.asleep { 1.0 } else { 0.0 });
        self.look = [Sprung::default(); 2];
        (self.lift, self.squash, self.lean) = Default::default();
        self.blink = 0.0;
        self.turn = None;
    }

    fn want(&mut self, wanted: Wanted) {
        let was = std::mem::replace(&mut self.wanted, wanted);
        if was.mascot != wanted.mascot {
            // Another character isn't a pose of this one, so it takes over at once, with a bounce.
            self.land();
            self.squash.speed += 2.2;
        } else if was.mode != wanted.mode {
            self.squash.speed += 2.2;
        }
        if wanted.awake && (!was.awake || was.mode != wanted.mode) {
            self.idle = IDLE_SECONDS;
        } else if !wanted.awake {
            self.idle = self.idle.min(1.0);
        }
        // A row of portraits would hardly ever let the window rest, so they blink only while awake.
        if was.blinks != wanted.blinks && (wanted.awake || !wanted.portrait) {
            self.blink = BLINK_SECONDS;
        }
        if was.hops != wanted.hops {
            self.lift.speed -= 17.0;
            self.squash.speed -= 5.0;
            self.lean.speed += 4.0;
        }
        if was.taps != wanted.taps {
            self.tap();
        }
        if was.turns != wanted.turns && self.turn.is_none() {
            self.turn = Some(0.0);
        }
    }

    fn tap(&mut self) {
        self.lift.speed -= 4.5;
        self.squash.speed -= 2.4;
    }

    /// The pose to move to: the mode's, with the small movement each mode makes while it waits.
    fn goal_pose(&mut self) -> Pose {
        let mut goal = *pose_of(self.wanted.mascot, self.wanted.mode);
        let time = self.clock;
        let strength = self.idle.clamp(0.0, 1.0);
        if strength > 0.0 {
            let wave = |speed: f32| (time * speed).sin() * strength;
            // Moves in quick steps with a rest between, as eyes do.
            let glance = |speed: f32| {
                let turn = time * speed;
                turn.floor() + (turn.fract() * 4.0).min(1.0)
            };
            match self.wanted.mode {
                InputMode::Normal => {
                    goal[GLASS + FACING] += 0.07 * wave(1.5);
                    goal[BODY + 1] += 0.014 * wave(1.3);
                }
                InputMode::Insert => {
                    let beat = (time * 5.2).fract();
                    if beat < self.tapped && (time * 0.9).sin() > -0.55 && strength >= 1.0 {
                        self.tap();
                    }
                    self.tapped = beat;
                }
                InputMode::Visual => {
                    goal[GLASS] += 0.07 * (strength + wave(1.7));
                    goal[EYES + 4] += 0.03 * wave(1.7);
                }
                InputMode::Explorer => {
                    goal[EYES + 5] += 0.05 * (glance(0.7) * 2.1).sin() * strength;
                    goal[BODY + 1] += 0.02 * wave(1.3);
                }
                InputMode::Toolbar => {
                    goal[BODY + 1] -= 0.05 * wave(1.9).max(0.0);
                    goal[GLASS + 1] -= 0.035 * wave(1.9).max(0.0);
                }
                InputMode::Library => {
                    goal[EYES + 4] += 0.06 * ((glance(1.4) % 4.0) / 1.5 - 1.0) * strength;
                    goal[GLASS + 1] += 0.012 * wave(1.2);
                }
                InputMode::Window => {
                    let apart = 0.07 * wave(1.6).max(0.0);
                    goal[GLASS] += apart;
                    if self.wanted.mascot == Mascot::Duo {
                        goal[BODY] -= apart;
                    }
                }
            }
        }
        if self.wanted.asleep {
            goal[BODY + 1] += 0.05;
            goal[EYES + 1] += 0.06;
        }
        goal
    }

    /// Moves on by `dt` seconds; true while something still moves.
    fn step(&mut self, dt: f32) -> bool {
        self.clock += dt;
        self.idle = (self.idle - dt).max(0.0);
        self.blink = (self.blink - dt).max(0.0);
        if let Some(turned) = self.turn.as_mut() {
            *turned += dt / TURN_SECONDS;
            if *turned >= 1.0 {
                self.turn = None;
            }
        }
        let mut moving = self.idle > 0.0 || self.blink > 0.0 || self.turn.is_some();

        let goal = self.goal_pose();
        for (index, (part, mut target)) in self.pose.iter_mut().zip(goal).enumerate() {
            if index == BODY + FACING || index == GLASS + FACING {
                // Turns the short way round.
                target = part.value + (target - part.value + PI).rem_euclid(TAU) - PI;
            }
            // The body leads, and the glass follows a little softer.
            let spring = match index {
                0..GLASS => (500.0, 21.0),
                GLASS..EYES => (300.0, 17.0),
                _ => (560.0, 26.0),
            };
            moving |= part.advance(target, spring, dt);
        }
        let share = 1.0 - (-11.0 * dt).exp();
        let colors = self.goal_colors();
        for (part, target) in self.colors.iter_mut().flatten().zip(colors.into_iter().flatten()) {
            if (target - *part).abs() < 0.002 {
                *part = target;
            } else {
                *part += (target - *part) * share;
                moving = true;
            }
        }
        let lids = if self.wanted.asleep { 1.0 } else { 0.0 };
        moving |= self.lift.advance(0.0, (420.0, 17.0), dt);
        moving |= self.squash.advance(0.0, (420.0, 15.0), dt);
        moving |= self.lean.advance(0.0, (260.0, 14.0), dt);
        moving |= self.eyelids.advance(lids, (300.0, 34.0), dt);
        moving |= self.look[0].advance(self.wanted.look.0, (160.0, 24.0), dt);
        moving |= self.look[1].advance(self.wanted.look.1, (160.0, 24.0), dt);
        let stale = self.lettered != self.wanted.mode;
        moving |= self.letter.advance(if stale { 0.0 } else { 1.0 }, (600.0, 27.0), dt) || stale;
        if stale && self.letter.value < 0.12 {
            self.lettered = self.wanted.mode;
        }
        moving
    }

    /// How far the eyes are shut, from 0 to 1.
    fn lids(&self) -> f32 {
        let blink = (PI * self.blink / BLINK_SECONDS).sin();
        self.eyelids.value.max(blink).clamp(0.0, 1.0)
    }

    /// The numbers to draw now. While the glass circles, the pair moves to the middle and the eyes keep clear of it.
    fn drawn(&self) -> Pose {
        let mut now = self.pose.map(|part| part.value);
        let Some(turned) = self.turn else {
            return now;
        };
        let angle = turned * turned * (3.0 - 2.0 * turned) * 2.0 * TAU;
        let strength = ((PI * turned).sin() * 2.2).min(1.0);
        let on_glass = face_on_glass(self.wanted.mascot);
        // What stays in the middle, and what circles it.
        let (still, other) = if on_glass { (GLASS, BODY) } else { (BODY, GLASS) };
        let (dx, dy) = (now[other] - now[still], now[other + 1] - now[still + 1]);
        let (x, y) = (dx * angle.cos() - dy * angle.sin(), dx * angle.sin() + dy * angle.cos());
        let away = x.hypot(y).max(0.001);
        let (from_x, from_y) = (now[still], now[still + 1]);
        let (middle_x, middle_y) = (from_x * (1.0 - strength), from_y * (1.0 - strength));
        if on_glass {
            now[EYES] += middle_x - from_x - x / away * 0.16 * strength;
            now[EYES + 1] += middle_y - from_y - y / away * 0.16 * strength;
        } else {
            let halved = now[BODY + CUT] < WHOLE / 2.0;
            let (toward_x, toward_y, distance) = if halved {
                let facing = now[BODY + FACING] + angle;
                (facing.cos(), facing.sin(), 0.27)
            } else {
                (x / away, y / away, 0.13)
            };
            now[EYES] += (middle_x - toward_x * distance - now[EYES]) * strength;
            now[EYES + 1] += (middle_y - toward_y * distance - now[EYES + 1]) * strength;
            now[GLASS + FACING] += angle;
            if halved {
                now[BODY + FACING] += angle;
            }
        }
        (now[still], now[still + 1]) = (middle_x, middle_y);
        (now[other], now[other + 1]) = (middle_x + x, middle_y + y);
        now
    }
}

// Where a px of the canvas is in the mascot, and how far that is from its parts. Distances are in the mascot's units, y
// down. `body` and `glass` are each a middle and half a size; `body_cut` and `glass_cut` the way the flat side faces,
// where it's cut, the corners' roundness and the shape's scale.
const SPACE: &str = r#"
uniform float2 middle;
uniform float unit;
uniform float4 glass;
uniform float4 glass_cut;
uniform float4 world;
uniform float lean;
uniform float ground;

float2 place(float2 at) {
  float2 p = (at - middle) / unit - world.xy;
  p.y -= ground;
  float c = cos(lean);
  float s = sin(lean);
  p = float2(c * p.x + s * p.y, c * p.y - s * p.x) / max(world.zw, float2(0.001));
  p.y += ground;
  return p;
}

float shape(float2 p, float4 box, float4 cut) {
  p -= box.xy;
  float2 size = max(box.zw, float2(0.001));
  float small = min(size.x, size.y);
  float round_by = small * cut.z;
  float2 q = abs(p) - (size - round_by);
  float d = length(max(q, float2(0.0))) + min(max(q.x, q.y), 0.0) - round_by;
  if (cut.y > 4.0) {
    return d;
  }
  // The cut's two corners are rounded.
  float corner = min(0.1, small * 0.4);
  float2 sides = float2(d + corner, dot(p, float2(cos(cut.x), sin(cut.x))) - cut.y * cut.w + corner);
  return min(max(sides.x, sides.y), 0.0) + length(max(sides, float2(0.0))) - corner;
}

float glass_edge(float2 p) { return shape(p, glass, glass_cut); }

"#;

const GLASS_FIELD: &str = "float field(float2 at) { return glass_edge(place(at)) * unit; }";

const BODY_SKSL: &str = r#"
uniform float pixel;
uniform float4 body;
uniform float4 body_cut;
uniform float4 eyes;
uniform float4 look;
uniform float3 start;
uniform float3 half_way;
uniform float3 end;
uniform float3 ink;
uniform float shows_body;
uniform float shows_eyes;

// Upright strokes that flatten into lines as they close (`look.z`).
float eye_edge(float2 p) {
  float width = mix(0.036, 0.02, look.z) * look.w;
  float tall = max(max(eyes.w * 0.5 * (1.0 - look.z), width) - width, 0.0);
  float wide = 0.04 * look.z * look.w;
  p -= eyes.xy + look.xy;
  float2 a = p + float2(eyes.z * 0.5, 0.0);
  float2 b = p - float2(eyes.z * 0.5, 0.0);
  a -= float2(clamp(a.x, -wide, wide), clamp(a.y, -tall, tall));
  b -= float2(clamp(b.x, -wide, wide), clamp(b.y, -tall, tall));
  return min(length(a), length(b)) - width;
}

float cover(float edge, float soft) { return 1.0 - smoothstep(-soft, soft, edge); }

half4 main(float2 at) {
  float2 p = place(at);
  float eye = shows_eyes * cover(eye_edge(p), pixel);
  if (shows_body < 0.5) {
    return half4(half3(ink * eye), eye);
  }
  float along = clamp(dot(p - body.xy, float2(0.707)) / (max(body.z, body.w) * 1.7) + 0.5, 0.0, 1.0);
  float3 color = along < 0.5 ? mix(start, half_way, along * 2.0) : mix(half_way, end, along * 2.0 - 1.0);
  float4 shown = float4(mix(color, ink, eye), 1.0) * cover(shape(p, body, body_cut), pixel);
  // The glass's shadow, around it but not under it.
  float shadow = 0.2 * cover(glass_edge(p - float2(0.0, 0.045)), 0.13) * (1.0 - cover(glass_edge(p), pixel));
  return half4(float4(shown.rgb * (1.0 - shadow), shown.a + shadow * (1.0 - shown.a)));
}
"#;

thread_local! {
    static BODY_EFFECT: OnceCell<Option<RuntimeEffect>> = const { OnceCell::new() };
    static GLASS_EFFECT: OnceCell<Option<RuntimeEffect>> = const { OnceCell::new() };
}

fn body_effect() -> Option<RuntimeEffect> {
    BODY_EFFECT.with(|cell| {
        cell.get_or_init(
            || match RuntimeEffect::make_for_shader(format!("{SPACE}{BODY_SKSL}"), None) {
                Ok(effect) => Some(effect),
                Err(error) => {
                    eprintln!("mascot: shader failed to compile: {error}");
                    None
                }
            },
        )
        .clone()
    })
}

fn glass_effect() -> Option<RuntimeEffect> {
    GLASS_EFFECT.with(|cell| {
        cell.get_or_init(|| field_glass_effect(&format!("{SPACE}{GLASS_FIELD}")))
            .clone()
    })
}

/// The window's glass, washed with a mode's colour (`end`, the last its body runs through) for a mascot this big. The
/// ink on it is always dark, so it's light glass in both themes, and thickens over a dark page.
fn mascot_glass(end: [f32; 3], size: f32, appearance: &GlassAppearance, adaptation: &Adaptation) -> GlassMaterial {
    let tokens = if appearance.increase_contrast {
        GlassTokens::LIGHT.contrasted()
    } else {
        GlassTokens::LIGHT
    };
    let [r, g, b] = end.map(|part| (part + (1.0 - part) * 0.34) * 255.0);
    let mut material = GlassMaterial::of(&tokens, GlassVariant::Default, None);
    material.tint = GlassRgba { r, g, b, a: 0.45 };
    material.saturate = 1.9;
    material.rim_shine = 0.28;
    let mut material = material
        .with_appearance(appearance, &tokens, GlassVariant::Default, false)
        .adapted(adaptation);
    // So small a piece frosts less than a control's glass, or the frost would hide the bend and the body in it.
    material.blur *= 0.45 * (size / MASCOT_FULL_SIZE).min(1.0);
    material
}

/// How far the parts have popped in, `1.0` when they show in full.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pop {
    body: f32,
    glass: f32,
    letter: f32,
}

/// Draws the body, the glass over it, then what's on the glass, `width` by `height` px at the canvas's origin.
fn paint_mascot(
    canvas: &Canvas,
    (width, height): (f32, f32),
    rig: &Rig,
    pop: Pop,
    ink: Rgba,
    material: &GlassMaterial,
) {
    let unit = width.min(height) * 0.5 / REACH;
    if unit <= 0.0 {
        return;
    }
    let (middle_x, middle_y) = (width * 0.5, height * 0.5);
    let now = rig.drawn();
    let on_glass = face_on_glass(rig.wanted.mascot);
    let face = if on_glass { pop.glass } else { pop.body };
    // A moving body stretches along its way.
    let stretch = ((rig.pose[BODY].speed.abs() - rig.pose[BODY + 1].speed.abs()) * 0.05).clamp(-0.16, 0.16);
    let lift = rig.lift.value * 0.5;
    let lean = rig.lean.value * 0.35;
    let (scale_x, scale_y) = (1.0 - rig.squash.value * 0.5, 1.0 + rig.squash.value * 0.5);
    let pixel = 0.85 / (unit * canvas.local_to_device_as_3x3().scale_y().abs().max(0.01));

    let glass = [
        now[GLASS],
        now[GLASS + 1],
        now[GLASS + 2] * pop.glass,
        now[GLASS + 3] * pop.glass,
    ];
    let glass_cut = [now[GLASS + FACING], now[GLASS + CUT], now[GLASS + 6], pop.glass];
    let world = [0.0, lift, scale_x, scale_y];
    let body_shader = body_effect();
    let paint_body = |shows_body: bool, shows_eyes: bool| {
        let Some(effect) = &body_shader else {
            return;
        };
        let shown = |shows: bool| if shows { 1.0 } else { 0.0 };
        let mut uniforms = Uniforms::new(effect);
        uniforms
            .floats("middle", &[middle_x, middle_y])
            .float("unit", unit)
            .float("pixel", pixel)
            .floats("glass", &glass)
            .floats("glass_cut", &glass_cut)
            .floats("world", &world)
            .float("lean", lean)
            .float("ground", GROUND)
            .floats(
                "body",
                &[
                    now[BODY],
                    now[BODY + 1],
                    now[BODY + 2] * pop.body * (1.0 + stretch),
                    now[BODY + 3] * pop.body * (1.0 - stretch),
                ],
            )
            .floats(
                "body_cut",
                &[now[BODY + FACING], now[BODY + CUT], now[BODY + 6], pop.body],
            )
            .floats(
                "eyes",
                &[now[EYES], now[EYES + 1], now[EYES + 2] * face, now[EYES + 3] * face],
            )
            .floats(
                "look",
                &[
                    now[EYES + 4] + rig.look[0].value,
                    now[EYES + 5] + rig.look[1].value,
                    rig.lids(),
                    face,
                ],
            )
            .floats("start", &rig.colors[0])
            .floats("half_way", &rig.colors[1])
            .floats("end", &rig.colors[2])
            .floats("ink", &[ink.r, ink.g, ink.b].map(|part| part as f32 / 255.0))
            .float("shows_body", shown(shows_body))
            .float("shows_eyes", shown(shows_eyes));
        let Some(shader) = effect.make_shader(uniforms.data(), &[], None) else {
            return;
        };
        let mut paint = Paint::default();
        paint.set_shader(shader);
        canvas.draw_rect(SkRect::from_wh(width, height), &paint);
    };
    paint_body(true, !on_glass);
    if pop.glass > 0.01
        && let Some(effect) = glass_effect()
    {
        let halved = if now[GLASS + CUT] < WHOLE / 2.0 { 0.55 } else { 1.0 };
        let look = FieldLook {
            material: *material,
            depth: glass[2].min(glass[3]) * halved * 0.6 * unit,
            edge: 0.0,
            // Lit from inside, without a line around it.
            rim_line: 0.0,
            light: (0.0, 0.0, 0.0),
            reach: 1.0,
            over_desktop: OverDesktop::Dark,
        };
        paint_field_glass(canvas, (width, height), &effect, &look, |builder| {
            let mut set = |name: &str, values: &[f32]| builder.set_uniform_float(name, values).ok();
            set("middle", &[middle_x, middle_y])?;
            set("unit", &[unit])?;
            set("glass", &glass)?;
            set("glass_cut", &glass_cut)?;
            set("world", &world)?;
            set("lean", &[lean])?;
            set("ground", &[GROUND]).map(|_| ())
        });
    }
    if on_glass {
        paint_body(false, true);
    }

    let letter = rig.letter.value.max(0.0) * pop.letter;
    if rig.wanted.portrait || letter < 0.02 {
        return;
    }
    let (x, y) = if on_glass {
        (now[BODY], now[BODY + 1])
    } else {
        let into = now[GLASS + 2] * 0.5;
        let facing = now[GLASS + FACING];
        (now[GLASS] - facing.cos() * into, now[GLASS + 1] - facing.sin() * into)
    };
    let spec = letter_of(rig.lettered);
    let mut path = PathBuilder::new();
    path.set_fill_type(SkPathFillType::EvenOdd);
    for polygon in spec.polygons {
        if let Some((first, rest)) = polygon.split_first() {
            path.move_to(SkPoint::new(first[0], first[1]));
            for point in rest {
                path.line_to(SkPoint::new(point[0], point[1]));
            }
            path.close();
        }
    }
    let mut paint = Paint::default();
    paint.set_anti_alias(true);
    paint.set_color(SkColor::from_argb(ink.a, ink.r, ink.g, ink.b));
    let save = canvas.save();
    canvas.translate((middle_x, middle_y + (lift + GROUND) * unit));
    canvas.rotate(lean.to_degrees(), None);
    canvas.scale((scale_x * unit, scale_y * unit));
    canvas.translate((x, y - GROUND));
    canvas.rotate(spec.lean_deg, None);
    canvas.scale((LETTER_SCALE * letter, LETTER_SCALE * letter));
    canvas.draw_path(&path.detach(), &paint);
    canvas.restore_to_count(save);
}

/// A mascot showing a vim mode.
#[derive(Clone, PartialEq)]
pub struct VimMascot {
    pub mascot: Mascot,
    pub mode: InputMode,
    /// Rendered width in logical pixels (`MASCOT_FULL_SIZE` at full size, ~`53px` when shrunk).
    pub size: f32,
    /// Per-part jelly pop progress (`0.0` = invisible, `1.0` = popped in).
    pub pop_progress: f32,
    /// True when popping in, false when popping out (`VIM-SL-01`).
    pub pop_entering: bool,
    /// Shows the character as itself, in the logo's colours without a letter.
    pub portrait: bool,
    /// Moves a little while it waits, for a few seconds each time it wakes.
    pub awake: bool,
    /// Dozes with its eyes shut.
    pub asleep: bool,
    /// An agent is at work: the glass circles now and then.
    pub working: bool,
    /// Hops each time this changes.
    pub hops: u64,
    /// Bounces a little each time this changes.
    pub taps: u64,
    /// Its eyes follow the pointer.
    pub follow_pointer: bool,
    /// Holds still (used for deterministic gallery screenshots).
    pub still: bool,
    pub key: DiffKey,
}

impl KeyExt for VimMascot {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl VimMascot {
    pub fn new(mascot: Mascot, mode: InputMode) -> Self {
        Self {
            mascot,
            mode,
            size: MASCOT_FULL_SIZE,
            pop_progress: 1.0,
            pop_entering: true,
            portrait: false,
            awake: false,
            asleep: false,
            working: false,
            hops: 0,
            taps: 0,
            follow_pointer: false,
            still: false,
            key: DiffKey::None,
        }
    }

    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    pub fn pop(mut self, progress: f32, entering: bool) -> Self {
        self.pop_progress = progress.clamp(0.0, 1.0);
        self.pop_entering = entering;
        self
    }

    pub fn portrait(mut self, portrait: bool) -> Self {
        self.portrait = portrait;
        self
    }

    pub fn awake(mut self, awake: bool) -> Self {
        self.awake = awake;
        self
    }

    pub fn asleep(mut self, asleep: bool) -> Self {
        self.asleep = asleep;
        self
    }

    pub fn working(mut self, working: bool) -> Self {
        self.working = working;
        self
    }

    pub fn hops(mut self, hops: u64) -> Self {
        self.hops = hops;
        self
    }

    pub fn taps(mut self, taps: u64) -> Self {
        self.taps = taps;
        self
    }

    pub fn follow_pointer(mut self, follow: bool) -> Self {
        self.follow_pointer = follow;
        self
    }

    pub fn still(mut self, still: bool) -> Self {
        self.still = still;
        self
    }
}

impl Component for VimMascot {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let appearance = use_glass_appearance();
        let still = self.still || appearance.reduce_motion;
        let mut blinks = use_state(|| 0u64);
        let mut turns = use_state(|| 0u64);
        let mut look = use_state(|| (0.0f32, 0.0f32));
        let mut middle = use_state(|| None::<(f32, f32)>);
        let mut working = use_state(|| false);
        let mut work_seq = use_state(|| 0u64);

        // Subtle randomized eye blink (`VIM-SL-10`).
        let stays_still = self.still;
        use_hook(move || {
            if stays_still {
                return;
            }
            spawn(async move {
                let mut seed = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_nanos() as u64)
                    .unwrap_or(0xA5A5_1234_5678_9ABC);
                loop {
                    timer(Duration::from_millis(next_blink_delay_ms(&mut seed))).await;
                    let next = *blinks.peek() + 1;
                    blinks.set(next);
                }
            });
        });

        let works = self.working && !still;
        if *working.peek() != works {
            working.set(works);
            let seq = *work_seq.peek() + 1;
            work_seq.set(seq);
            if works {
                spawn(async move {
                    while *work_seq.peek() == seq {
                        let next = *turns.peek() + 1;
                        turns.set(next);
                        timer(TURN_EVERY).await;
                    }
                });
            }
        }

        let wanted = Wanted {
            mascot: self.mascot,
            mode: self.mode,
            portrait: self.portrait,
            awake: self.awake,
            asleep: self.asleep,
            blinks: *blinks.read(),
            hops: self.hops,
            taps: self.taps,
            turns: *turns.read(),
            look: *look.read(),
        };
        let mut rig = use_state(|| Rig::new(wanted));
        let running = use_state(|| false);
        let mut started = use_state(|| false);
        if rig.peek().wanted != wanted || !*started.peek() {
            started.set(true);
            rig.write().want(wanted);
            if still {
                rig.write().land();
            } else {
                drive(rig, running, Rig::step);
            }
        }

        let pop = Pop {
            body: part_pop_scale(self.pop_progress, self.pop_entering, 0),
            glass: part_pop_scale(self.pop_progress, self.pop_entering, 4),
            letter: part_pop_scale(self.pop_progress, self.pop_entering, 7),
        };
        let ink = theme.palette.night;
        let drawn = rig.read().clone();
        // It measures the page behind it, as all the window's glass does.
        let (probe, adaptation) = use_adaptation(true, false, GlassScheme::Light, &appearance);
        let material = mascot_glass(drawn.colors[2], self.size, &appearance, &adaptation);
        let callback = RenderCallback::new(move |ctx| {
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                let visual = Visual::of(canvas, ctx.size.width, ctx.size.height, ctx.scale_factor);
                if adaptation.active {
                    probe.measure(canvas, visual.device);
                }
                let restore = visual.enter(canvas);
                paint_mascot(canvas, visual.size(), &drawn, pop, ink, &material);
                canvas.restore_to_count(restore);
            }
        });

        let follows = self.follow_pointer && !still;
        let drawn_size = self.size * REACH / VIEW;
        let past = (drawn_size - self.size) * 0.5;
        rect()
            .width(Size::px(self.size))
            .height(Size::px(self.size))
            .child(
                rect()
                    .position(Position::new_absolute().left(-past).top(-past))
                    .width(Size::px(drawn_size))
                    .height(Size::px(drawn_size))
                    .interactive(Interactive::No)
                    .background(Fill::Callback(callback)),
            )
            .map(follows.then_some(()), |element, _| {
                element
                    .on_sized(move |e: Event<SizedEventData>| {
                        middle.set_if_modified(Some((
                            e.area.min_x() + e.area.width() * 0.5,
                            e.area.min_y() + e.area.height() * 0.5,
                        )));
                    })
                    .on_global_pointer_move(move |e: Event<PointerEventData>| {
                        if let Some((x, y)) = *middle.peek() {
                            let at = e.global_location();
                            look.set_if_modified(look_toward(at.x as f32 - x, at.y as f32 - y));
                        }
                    })
            })
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// A mascot for whoever moves and draws a whole picture at once, as onboarding does. [`VimMascot`] is one that looks
/// after itself.
pub struct MascotFigure {
    rig: Rig,
}

impl MascotFigure {
    pub fn new(mascot: Mascot, mode: InputMode) -> Self {
        Self {
            rig: Rig::new(Wanted {
                mascot,
                mode,
                portrait: true,
                awake: false,
                asleep: false,
                blinks: 0,
                hops: 0,
                taps: 0,
                turns: 0,
                look: (0.0, 0.0),
            }),
        }
    }

    fn change(&mut self, change: impl FnOnce(&mut Wanted)) {
        let mut wanted = self.rig.wanted;
        change(&mut wanted);
        if wanted != self.rig.wanted {
            self.rig.want(wanted);
        }
    }

    /// Becomes `mascot` in `mode`. A portrait has the logo's colours and no letter, and one that isn't moves a little
    /// while it waits.
    pub fn be(&mut self, mascot: Mascot, mode: InputMode, portrait: bool) {
        self.change(|wanted| {
            (wanted.mascot, wanted.mode) = (mascot, mode);
            (wanted.portrait, wanted.awake) = (portrait, !portrait);
        });
    }

    pub fn hop(&mut self) {
        self.change(|wanted| wanted.hops += 1);
    }

    pub fn tap(&mut self) {
        self.change(|wanted| wanted.taps += 1);
    }

    pub fn blink(&mut self) {
        self.rig.blink = BLINK_SECONDS;
    }

    /// Looks towards something this far from its middle, px.
    pub fn look(&mut self, x: f32, y: f32) {
        self.change(|wanted| wanted.look = look_toward(x, y));
    }

    /// Moves on by `dt` seconds; true while something still moves. For people who asked for no motion, it's there.
    pub fn step(&mut self, dt: f32, still: bool) -> bool {
        if still {
            self.rig.land();
            return false;
        }
        self.rig.step(dt)
    }

    /// Draws it `size` px wide, from the canvas's origin.
    pub fn paint(&self, canvas: &Canvas, size: f32, ink: Rgba, appearance: &GlassAppearance) {
        let material = mascot_glass(
            self.rig.colors[2],
            size,
            appearance,
            &Adaptation::fixed(GlassScheme::Light),
        );
        let whole = Pop {
            body: 1.0,
            glass: 1.0,
            letter: 1.0,
        };
        paint_mascot(canvas, (size, size), &self.rig, whole, ink, &material);
    }
}

/// Where the eyes go for a pointer this far away, in steps so a moving pointer doesn't redraw for every pixel.
fn look_toward(dx: f32, dy: f32) -> (f32, f32) {
    let distance = dx.hypot(dy);
    if distance < 1.0 {
        return (0.0, 0.0);
    }
    let angle = (dy.atan2(dx) / (PI / 8.0)).round() * (PI / 8.0);
    let far = (distance / 160.0 * 3.0).ceil().min(3.0) / 3.0 * 0.045;
    (angle.cos() * far, angle.sin() * far)
}

#[cfg(test)]
mod tests {
    use super::*;
    use skia_safe::{AlphaType, ColorType, ImageInfo, surfaces};

    const MODES: [InputMode; 7] = [
        InputMode::Normal,
        InputMode::Insert,
        InputMode::Visual,
        InputMode::Explorer,
        InputMode::Toolbar,
        InputMode::Library,
        InputMode::Window,
    ];

    fn wanted(mascot: Mascot, mode: InputMode) -> Wanted {
        Wanted {
            mascot,
            mode,
            portrait: false,
            awake: false,
            asleep: false,
            blinks: 0,
            hops: 0,
            taps: 0,
            turns: 0,
            look: (0.0, 0.0),
        }
    }

    /// Steps until nothing moves and returns the seconds that took.
    fn settle(rig: &mut Rig) -> f32 {
        for frame in 0..60 * 30 {
            if !rig.step(1.0 / 60.0) {
                return frame as f32 / 60.0;
            }
        }
        panic!("never came to rest: {rig:?}");
    }

    /// The mascot drawn over a page whose left and right halves are these greys, at `(x, y)`.
    fn pixel(rig: &Rig, page: (u8, u8), x: f32, y: f32) -> [u8; 4] {
        const SIDE: i32 = 200;
        let info = ImageInfo::new((SIDE, SIDE), ColorType::RGBA8888, AlphaType::Premul, None);
        let mut surface = surfaces::raster(&info, None, None).unwrap();
        let canvas = surface.canvas();
        for (left, grey) in [(0, page.0), (SIDE / 2, page.1)] {
            let mut paint = Paint::default();
            paint.set_color(SkColor::from_rgb(grey, grey, grey));
            canvas.draw_rect(
                SkRect::from_xywh(left as f32, 0.0, SIDE as f32 / 2.0, SIDE as f32),
                &paint,
            );
        }
        let pop = Pop {
            body: 1.0,
            glass: 1.0,
            letter: 1.0,
        };
        let material = mascot_glass(
            rig.colors[2],
            SIDE as f32 * VIEW / REACH,
            &GlassAppearance::default(),
            &Adaptation::fixed(GlassScheme::Light),
        );
        let ink = Rgba::rgb(0x1a, 0x1b, 0x26);
        paint_mascot(canvas, (SIDE as f32, SIDE as f32), rig, pop, ink, &material);
        let mut out = [0u8; 4];
        let at = |value: f32| (SIDE as f32 * 0.5 * (1.0 + value / REACH)) as i32;
        assert!(surface.read_pixels(&info.with_dimensions((1, 1)), &mut out, 4, (at(x), at(y)),));
        out
    }

    #[test]
    fn every_change_of_mode_comes_to_rest_in_its_pose() {
        for mascot in Mascot::ALL {
            for from in MODES {
                for to in MODES {
                    let mut rig = Rig::new(wanted(mascot, from));
                    rig.want(wanted(mascot, to));
                    assert!(settle(&mut rig) < 2.5);
                    assert_eq!(rig.lettered, to);
                    for (index, (part, target)) in rig.pose.iter().zip(pose_of(mascot, to)).enumerate() {
                        let off = part.value - target;
                        let turned = index == BODY + FACING || index == GLASS + FACING;
                        let off = if turned { (off + PI).rem_euclid(TAU) - PI } else { off };
                        assert!(off.abs() < 0.001, "{mascot:?} {from:?} to {to:?}, part {index}");
                    }
                }
            }
        }
    }

    #[test]
    fn idle_movement_stops_by_itself() {
        for mascot in Mascot::ALL {
            for mode in MODES {
                let mut rig = Rig::new(Wanted {
                    awake: true,
                    ..wanted(mascot, mode)
                });
                let took = settle(&mut rig);
                assert!((IDLE_SECONDS - 0.1..IDLE_SECONDS + 2.0).contains(&took), "{took}");
            }
        }
    }

    #[test]
    fn a_blink_is_over_as_soon_as_the_eyes_open() {
        let mut rig = Rig::new(wanted(Mascot::Pip, InputMode::Normal));
        rig.want(Wanted {
            blinks: 1,
            ..rig.wanted
        });
        rig.step(BLINK_SECONDS * 0.5);
        assert!(rig.lids() > 0.99);
        assert!(settle(&mut rig) <= BLINK_SECONDS * 0.5 + 1.0 / 30.0);
        assert!(rig.lids() < 0.01);
    }

    #[test]
    fn a_turn_ends_where_it_began() {
        for mascot in Mascot::ALL {
            let mut rig = Rig::new(wanted(mascot, InputMode::Normal));
            let before = rig.drawn();
            rig.want(Wanted { turns: 1, ..rig.wanted });
            rig.step(TURN_SECONDS * 0.4);
            assert_ne!(rig.drawn(), before);
            settle(&mut rig);
            assert_eq!(rig.drawn(), before);
        }
    }

    #[test]
    fn draws_the_eyes_body_and_glass() {
        let rig = Rig::new(wanted(Mascot::Pip, InputMode::Normal));
        assert_eq!(
            pixel(&rig, (255, 255), -0.4, -0.3),
            [0x1a, 0x1b, 0x26, 0xff],
            "an eye is ink"
        );
        let [red, green, blue, _] = pixel(&rig, (255, 255), -0.5, -0.1);
        assert!(green > red && green > blue, "the body is Normal's green");
        assert_eq!(pixel(&rig, (255, 255), 0.7, -0.7), [255; 4]);
    }

    #[test]
    fn the_glass_frosts_the_page_behind_it() {
        // Insert's glass has the page's middle under it, where black meets white.
        let rig = Rig::new(wanted(Mascot::Pip, InputMode::Insert));
        let green = |page, x| pixel(&rig, page, x, 0.45)[1] as i32;
        let (dark, light) = (green((0, 0), 0.15), green((255, 255), 0.15));
        assert!(light - dark > 60, "the page shows through: {dark} to {light}");
        // Unfrosted, that edge would be a pixel wide.
        let blurred = (-16..16)
            .map(|step| green((0, 255), step as f32 * 0.012))
            .filter(|level| (dark + 10..light - 10).contains(level))
            .count();
        assert!(blurred >= 5, "a sharp edge behind it is frosted: {blurred}px");
    }

    #[test]
    fn letters_differ_and_blinks_stay_in_range() {
        for (index, mode) in MODES.iter().enumerate() {
            for other in &MODES[index + 1..] {
                assert!(!std::ptr::eq(letter_of(*mode), letter_of(*other)));
            }
        }
        assert!(part_pop_scale(0.5, true, 0) > part_pop_scale(0.5, true, 4));
        let mut seed = 42u64;
        for _ in 0..32 {
            assert!((2600..=6000).contains(&next_blink_delay_ms(&mut seed)));
        }
    }
}
