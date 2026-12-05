/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! How glass moves (Zendia/Documentation/LiquidGlassMotion.md): springs named by how they feel, and the physics of
//! gestures: a pointer's speed, rubber bands past an edge, and where a throw comes to rest.
//!
//! Springs are given as Apple gives them (WWDC23 "Animate with springs"): a perceptual `duration` (how fast it feels)
//! and a `bounce` from -1 to 1 (0 no overshoot, 0.15 brisk, 0.3 bouncy). glisse's springs, tuned as stiffness and
//! damping, are kept as they are. Every token is in [`tokens`], so the whole UI is tuned from one table, and Reduce
//! Motion is applied in one place ([`SpringSpec::motion`]): no bounce, ever.
//!
//! The rules: only geometry bounces, never light, colour or opacity; bounce follows momentum (a click lands with
//! almost none, a throw or a rubber band past an end may bounce); every gesture hands its speed to the spring.

use std::f32::consts::PI;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;

/// How fast time passes for glass's springs and transitions, as f32 bits; 0 until first read.
static TIME_SCALE: AtomicU32 = AtomicU32::new(0);

/// How fast time passes for glass's motion: 1 normally; below 1 in slow motion, to watch a morph or take screenshots
/// of one. Starts from `ZENDIA_SLOW_MOTION` (how many times slower) if it's set.
pub fn time_scale() -> f32 {
    let bits = TIME_SCALE.load(Ordering::Relaxed);
    if bits != 0 {
        return f32::from_bits(bits);
    }
    let scale = std::env::var("ZENDIA_SLOW_MOTION")
        .ok()
        .and_then(|value| value.parse::<f32>().ok())
        .filter(|slower| *slower >= 1.0)
        .map(|slower| 1.0 / slower)
        .unwrap_or(1.0);
    TIME_SCALE.store(scale.to_bits(), Ordering::Relaxed);
    scale
}

/// Sets how fast time passes for glass's motion (1 normal, 0.1 ten times slower).
pub fn set_time_scale(scale: f32) {
    TIME_SCALE.store(scale.clamp(0.01, 1.0).to_bits(), Ordering::Relaxed);
}

/// A spring, as how it feels or as glisse's physics.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SpringSpec {
    /// A perceptual duration in seconds and a bounce from -1 to 1.
    Feel { duration: f32, bounce: f32 },
    /// Stiffness and damping, mass 1.
    Physics { stiffness: f32, damping: f32 },
}

impl SpringSpec {
    pub const fn new(duration: f32, bounce: f32) -> Self {
        SpringSpec::Feel { duration, bounce }
    }

    pub const fn physics(stiffness: f32, damping: f32) -> Self {
        SpringSpec::Physics { stiffness, damping }
    }

    /// Stiffness: `(2π / duration)²`.
    pub fn stiffness(&self) -> f32 {
        match *self {
            SpringSpec::Feel { duration, .. } => (2.0 * PI / duration.max(0.001)).powi(2),
            SpringSpec::Physics { stiffness, .. } => stiffness,
        }
    }

    /// The damping ratio: `1 − bounce`, or `1 / (1 + bounce)` for a negative bounce (overdamped).
    pub fn damping_ratio(&self) -> f32 {
        match *self {
            SpringSpec::Feel { bounce, .. } => {
                let bounce = bounce.clamp(-0.99, 1.0);
                if bounce >= 0.0 {
                    1.0 - bounce
                } else {
                    1.0 / (1.0 + bounce)
                }
            }
            SpringSpec::Physics { stiffness, damping } => damping / (2.0 * stiffness.max(1e-6).sqrt()),
        }
    }

    /// Damping: `2 ζ √k`.
    pub fn damping(&self) -> f32 {
        match *self {
            SpringSpec::Feel { .. } => 2.0 * self.damping_ratio() * self.stiffness().sqrt(),
            SpringSpec::Physics { damping, .. } => damping,
        }
    }

    /// The perceptual duration, seconds: `2π / √k`.
    pub fn duration(&self) -> f32 {
        match *self {
            SpringSpec::Feel { duration, .. } => duration,
            SpringSpec::Physics { stiffness, .. } => 2.0 * PI / stiffness.max(1e-6).sqrt(),
        }
    }

    /// The bounce: `1 − ζ`, or `1/ζ − 1` when overdamped.
    pub fn bounce(&self) -> f32 {
        match *self {
            SpringSpec::Feel { bounce, .. } => bounce,
            SpringSpec::Physics { .. } => {
                let ratio = self.damping_ratio();
                if ratio <= 1.0 { 1.0 - ratio } else { 1.0 / ratio - 1.0 }
            }
        }
    }

    /// The same spring without overshoot: Reduce Motion's spring.
    pub fn without_bounce(self) -> Self {
        match self {
            SpringSpec::Feel { duration, bounce } => SpringSpec::Feel {
                duration,
                bounce: bounce.min(0.0),
            },
            SpringSpec::Physics { stiffness, damping } => SpringSpec::Physics {
                stiffness,
                damping: damping.max(2.0 * stiffness.sqrt()),
            },
        }
    }

    /// This spring with the person's motion setting applied: with Reduce Motion, no bounce.
    pub fn motion(self, reduce_motion: bool) -> Self {
        if reduce_motion { self.without_bounce() } else { self }
    }
}

/// Every spring and gesture constant glass moves by.
pub mod tokens {
    use super::SpringSpec;

    /// The tab lens sliding to a tab it was sent to (glisse's `REST`): 0.20s, bounce 0.08.
    pub const SELECT: SpringSpec = SpringSpec::physics(1024.0, 58.9);
    /// The tab lens settling down from lifted (`REST`): 0.24s, bounce 0.08.
    pub const SELECT_LIFT: SpringSpec = SpringSpec::physics(676.0, 47.8);
    /// The tab lens following a drag (glisse's `DRAG`): 0.13s, bounce 0.06.
    pub const TRACK: SpringSpec = SpringSpec::physics(2500.0, 94.0);
    /// The tab lens lifting while held (`DRAG`): 0.26s, bounce 0.08.
    pub const TRACK_LIFT: SpringSpec = SpringSpec::physics(576.0, 44.2);
    /// Glass flexing under a press (glisse's `POINTER.press`): 0.31s, bounce 0.29.
    pub const PRESS: SpringSpec = SpringSpec::physics(417.6, 29.2);
    /// Glass letting go of a press (`POINTER.release`): 0.41s, bounce 0.22.
    pub const RELEASE: SpringSpec = SpringSpec::physics(230.0, 23.7);
    /// The slider's thumb lifting into a lens: 0.14s, bounce 0.11.
    pub const THUMB_LIFT: SpringSpec = SpringSpec::physics(2000.0, 80.0);
    /// A thumb or handle following the pointer: close enough to feel attached, smooth enough to have a speed.
    pub const FOLLOW: SpringSpec = SpringSpec::new(0.07, 0.0);
    /// What was thrown, gliding on to where it comes to rest.
    pub const GLIDE: SpringSpec = SpringSpec::new(0.45, 0.1);
    /// Springing back from past an end: the one place a bounce says "nothing further".
    pub const REBOUND: SpringSpec = SpringSpec::new(0.4, 0.3);
    /// The gel's stretch with speed, and its squash as it stops.
    pub const JELLY: SpringSpec = SpringSpec::new(0.3, 0.3);
    /// A shape morphing open out of another (a menu out of its button).
    pub const MORPH_OPEN: SpringSpec = SpringSpec::new(0.38, 0.15);
    /// A shape morphing back into the one it came from.
    pub const MORPH_CLOSE: SpringSpec = SpringSpec::new(0.3, 0.0);
    /// A shape moving to a new place in its group.
    pub const MOVE: SpringSpec = SpringSpec::new(0.35, 0.1);
    /// A panel or sheet settling on a detent.
    pub const DETENT: SpringSpec = SpringSpec::new(0.42, 0.08);

    /// The most the gel stretches with speed, as a share of its length.
    pub const STRETCH_MOST: f32 = 0.22;
    /// The speed, px/s, at which it stretches half its most.
    pub const STRETCH_HALF_SPEED: f32 = 1400.0;
    /// How far past an end the rubber band gives, as a share of the size it's measured against (UIScrollView's 0.55).
    pub const RUBBER: f32 = 0.55;
    /// How far a pointer moves before a press becomes a drag, px.
    pub const DRAG_SLOP: f32 = 6.0;
    /// Seconds over which content fades as its glass morphs or appears with Reduce Motion.
    pub const CONTENT_FADE: f32 = 0.2;
}

/// `UIScrollView.DecelerationRate.normal`: a throw loses 0.2% of its speed each millisecond.
pub const DECELERATION_NORMAL: f32 = 0.998;
/// `UIScrollView.DecelerationRate.fast`: for small controls, where the normal rate throws too far.
pub const DECELERATION_FAST: f32 = 0.99;

/// How much further something thrown at `velocity` (units a second) goes before it stops, slowing at `rate` a
/// millisecond (WWDC18 "Designing Fluid Interfaces").
pub fn project(velocity: f32, rate: f32) -> f32 {
    let rate = rate.clamp(0.0, 0.9999);
    (velocity / 1000.0) * rate / (1.0 - rate)
}

/// How far something moves when pulled `overshoot` past an edge, against a size `dimension`: it gives less the
/// further it's pulled, never more than `dimension` (UIScrollView's rubber band).
pub fn rubber_band(overshoot: f32, dimension: f32) -> f32 {
    if dimension <= 0.0 {
        return 0.0;
    }
    let pulled = overshoot.abs();
    let given = (1.0 - 1.0 / (pulled * tokens::RUBBER / dimension + 1.0)) * dimension;
    given.copysign(overshoot)
}

/// `value` held to `min..=max`, rubber-banding past either end against `dimension`.
pub fn rubber_clamp(value: f32, min: f32, max: f32, dimension: f32) -> f32 {
    if value < min {
        min + rubber_band(value - min, dimension)
    } else if value > max {
        max + rubber_band(value - max, dimension)
    } else {
        value
    }
}

/// How much the gel stretches at `speed` (px/s, either sign): it rises quickly, then levels off at its most.
pub fn stretch_for(speed: f32) -> f32 {
    let speed = speed.abs();
    tokens::STRETCH_MOST * (1.0 - 1.0 / (1.0 + speed / tokens::STRETCH_HALF_SPEED))
}

/// The detent nearest where something at `position` thrown at `velocity` comes to rest.
pub fn pick_detent(detents: &[f32], position: f32, velocity: f32, rate: f32) -> Option<usize> {
    let rest = position + project(velocity, rate);
    detents
        .iter()
        .enumerate()
        .min_by(|a, b| (a.1 - rest).abs().total_cmp(&(b.1 - rest).abs()))
        .map(|(index, _)| index)
}

/// `t` eased smoothly from 0 at `edge0` to 1 at `edge1`.
pub fn smoothstep(edge0: f32, edge1: f32, t: f32) -> f32 {
    if edge1 <= edge0 {
        return if t >= edge1 { 1.0 } else { 0.0 };
    }
    let x = ((t - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Samples kept by a [`VelocityTracker`].
const SAMPLES: usize = 8;
/// How far back a release's speed is measured: a pointer held still this long before letting go throws nothing.
const WINDOW: f32 = 0.1;

/// A pointer's speed, from where it was over the last tenth of a second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VelocityTracker {
    samples: [(f32, f32, f32); SAMPLES],
    count: usize,
    next: usize,
    epoch: Option<Instant>,
}

impl Default for VelocityTracker {
    fn default() -> Self {
        Self {
            samples: [(0.0, 0.0, 0.0); SAMPLES],
            count: 0,
            next: 0,
            epoch: None,
        }
    }
}

impl VelocityTracker {
    /// Forgets everything: a new gesture.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Notes the pointer at `(x, y)` now.
    pub fn add(&mut self, x: f32, y: f32) {
        let now = Instant::now();
        let epoch = *self.epoch.get_or_insert(now);
        self.add_at((now - epoch).as_secs_f32(), x, y);
    }

    /// Notes the pointer at `(x, y)`, `t` seconds into the gesture.
    pub fn add_at(&mut self, t: f32, x: f32, y: f32) {
        self.samples[self.next] = (t, x, y);
        self.next = (self.next + 1) % SAMPLES;
        self.count = (self.count + 1).min(SAMPLES);
    }

    /// Notes where the pointer was let go, and gives its speed then, units a second, as `(x, y)`. The release is a
    /// sample of its own: a pointer held still before letting go has only it in the last tenth of a second, and
    /// throws nothing.
    pub fn release(&mut self, x: f32, y: f32) -> (f32, f32) {
        self.add(x, y);
        self.velocity_at(None)
    }

    /// The speed over the tenth of a second before `now` seconds into the gesture (the latest sample's time if
    /// `None`): a least-squares line through those samples, or nothing if fewer than two fall in it.
    pub fn velocity_at(&self, now: Option<f32>) -> (f32, f32) {
        if self.count < 2 {
            return (0.0, 0.0);
        }
        let ordered: Vec<(f32, f32, f32)> = (0..self.count)
            .map(|i| self.samples[(self.next + SAMPLES - self.count + i) % SAMPLES])
            .collect();
        let now = now.unwrap_or(ordered[ordered.len() - 1].0);
        let recent: Vec<&(f32, f32, f32)> = ordered.iter().filter(|s| s.0 <= now && now - s.0 <= WINDOW).collect();
        if recent.len() < 2 {
            return (0.0, 0.0);
        }
        let n = recent.len() as f32;
        let mean_t = recent.iter().map(|s| s.0).sum::<f32>() / n;
        let mean_x = recent.iter().map(|s| s.1).sum::<f32>() / n;
        let mean_y = recent.iter().map(|s| s.2).sum::<f32>() / n;
        let spread: f32 = recent.iter().map(|s| (s.0 - mean_t).powi(2)).sum();
        if spread <= 1e-9 {
            return (0.0, 0.0);
        }
        let vx = recent.iter().map(|s| (s.0 - mean_t) * (s.1 - mean_x)).sum::<f32>() / spread;
        let vy = recent.iter().map(|s| (s.0 - mean_t) * (s.2 - mean_y)).sum::<f32>() / spread;
        (vx, vy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f32, b: f32, within: f32) -> bool {
        (a - b).abs() <= within
    }

    #[test]
    fn feel_converts_as_swiftui() {
        // Apple's example: Spring(duration: 0.5, bounce: 0.3) is stiffness 157.9, damping 17.6.
        let spring = SpringSpec::new(0.5, 0.3);
        assert!(near(spring.stiffness(), 157.91, 0.01));
        assert!(near(spring.damping(), 17.59, 0.01));
        // Bounce 0 is critically damped; a negative bounce is overdamped.
        assert!(near(SpringSpec::new(0.4, 0.0).damping_ratio(), 1.0, 1e-6));
        assert!(near(SpringSpec::new(0.4, -0.5).damping_ratio(), 2.0, 1e-6));
    }

    #[test]
    fn glisse_springs_in_apples_terms() {
        let select = tokens::SELECT;
        assert!(near(select.duration(), 0.196, 0.001));
        assert!(near(select.bounce(), 0.080, 0.001));
        assert!(near(tokens::PRESS.bounce(), 0.286, 0.001));
        assert!(near(tokens::RELEASE.duration(), 0.414, 0.001));
        // And back: a feel made from them is the same spring.
        let again = SpringSpec::new(select.duration(), select.bounce());
        assert!(near(again.stiffness(), 1024.0, 0.5));
        assert!(near(again.damping(), 58.9, 0.05));
    }

    #[test]
    fn reduce_motion_never_bounces() {
        for spec in [tokens::PRESS, tokens::REBOUND, tokens::JELLY, tokens::SELECT] {
            assert!(spec.motion(true).damping_ratio() >= 1.0 - 1e-5);
            assert_eq!(spec.motion(false), spec);
        }
    }

    #[test]
    fn projection_matches_scroll_views() {
        // 1000 pt/s at the normal rate goes on about 499 pt; at the fast rate about 99.
        assert!(near(project(1000.0, DECELERATION_NORMAL), 499.0, 0.5));
        assert!(near(project(1000.0, DECELERATION_FAST), 99.0, 0.5));
        assert!(near(project(-1000.0, DECELERATION_FAST), -99.0, 0.5));
    }

    #[test]
    fn rubber_band_gives_less_and_less() {
        assert_eq!(rubber_band(0.0, 100.0), 0.0);
        let a = rubber_band(20.0, 100.0);
        let b = rubber_band(40.0, 100.0);
        assert!(a > 0.0 && a < 20.0 * tokens::RUBBER + 0.01);
        assert!(b > a && b - a < a);
        assert!(rubber_band(1e6, 100.0) < 100.0);
        assert_eq!(rubber_band(-20.0, 100.0), -a);
        assert_eq!(rubber_clamp(50.0, 0.0, 100.0, 40.0), 50.0);
        assert!(rubber_clamp(120.0, 0.0, 100.0, 40.0) < 120.0);
        assert!(rubber_clamp(-20.0, 0.0, 100.0, 40.0) > -20.0);
    }

    #[test]
    fn stretch_levels_off() {
        assert_eq!(stretch_for(0.0), 0.0);
        assert!(near(
            stretch_for(tokens::STRETCH_HALF_SPEED),
            tokens::STRETCH_MOST / 2.0,
            1e-5
        ));
        assert!(stretch_for(1e7) < tokens::STRETCH_MOST);
        assert_eq!(stretch_for(-800.0), stretch_for(800.0));
    }

    #[test]
    fn a_flick_picks_the_next_detent() {
        let detents = [0.0, 72.0, 144.0];
        // Let go short of halfway, still, it falls back; thrown, it goes on.
        assert_eq!(pick_detent(&detents, 30.0, 0.0, DECELERATION_FAST), Some(0));
        assert_eq!(pick_detent(&detents, 30.0, 600.0, DECELERATION_FAST), Some(1));
        assert_eq!(pick_detent(&detents, 100.0, -900.0, DECELERATION_FAST), Some(0));
        assert_eq!(pick_detent(&[], 0.0, 0.0, DECELERATION_FAST), None);
    }

    #[test]
    fn tracker_measures_speed() {
        let mut tracker = VelocityTracker::default();
        for i in 0..6 {
            let t = i as f32 / 120.0;
            tracker.add_at(t, 800.0 * t, -200.0 * t);
        }
        let (vx, vy) = tracker.velocity_at(Some(5.0 / 120.0));
        assert!(near(vx, 800.0, 0.5) && near(vy, -200.0, 0.5));
        // Held still before letting go: the release is the only sample left in the window, so no throw.
        let mut held = tracker;
        held.add_at(5.0 / 120.0 + 0.2, 800.0 * 5.0 / 120.0, -200.0 * 5.0 / 120.0);
        assert_eq!(held.velocity_at(None), (0.0, 0.0));
        // Let go on the move, even a frame late, it throws.
        let mut late = tracker;
        late.add_at(5.0 / 120.0 + 0.03, 800.0 * (5.0 / 120.0 + 0.03), 0.0);
        assert!(late.velocity_at(None).0 > 700.0);
        // Old samples fall out of the window: only the last tenth of a second counts.
        let mut turned = VelocityTracker::default();
        turned.add_at(0.0, 0.0, 0.0);
        turned.add_at(0.05, 100.0, 0.0);
        turned.add_at(0.3, 100.0, 0.0);
        turned.add_at(0.32, 90.0, 0.0);
        let (vx, _) = turned.velocity_at(None);
        assert!(near(vx, -500.0, 0.5));
        assert_eq!(VelocityTracker::default().velocity_at(None), (0.0, 0.0));
    }
}
