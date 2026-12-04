/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Glance's motion, as the old Zendia computed it (`ZenGlanceManager.mjs` and `ZenUIManager.mjs`).
//!
//! Zen ran each animation through `Element.animate`: a spring sampled into evenly spaced keyframes and played
//! linearly, or the card's 91-keyframe arc played with a CSS easing over the whole run. The functions here give the
//! same values for a time since the animation started.

use crate::ui::theme::motion::cubic_bezier;

/// `zen.glance.animation-duration`.
pub const ANIMATION_MS: f32 = 350.0;
/// How springy the card's arc and the page behind it are on open (`GLANCE_OPEN_BOUNCE`).
pub const OPEN_BOUNCE: f32 = 0.2;
/// How far the page behind shrinks (`GLANCE_BACKGROUND_SCALE`).
pub const BACKGROUND_SCALE: f32 = 0.97;
/// How faded the page behind gets.
pub const BACKGROUND_OPACITY: f32 = 0.3;
/// The card's share of the page's width.
pub const WIDTH_PERCENT: f32 = 0.8;
/// How long the buttons take to come in (`#animateOverlayButtons`), after waiting [`ANIMATION_MS`] less this.
pub const BUTTONS_IN_MS: f32 = 200.0;
/// How far beside their place the buttons come in from.
pub const BUTTONS_IN_OFFSET: f32 = 20.0;
/// How long the buttons take to fade out on close, and their spring's bounce.
pub const BUTTONS_OUT_MS: f32 = 120.0;
pub const BUTTONS_OUT_BOUNCE: f32 = 0.25;
/// How long the page fades in over the link's picture, when there is one (a quarter of [`ANIMATION_MS`]).
pub const CONTENT_IN_MS: f32 = ANIMATION_MS / 4.0;
/// How long the page fades out on close (`[fade-out] .browserStack { transition: opacity 0.15s ease-in-out }`).
pub const CONTENT_OUT_MS: f32 = 150.0;
/// The expanded tab's pulse (`#animateFullOpen`: `scale: [1, 1.005, 1]` over 250ms, ease-in-out).
pub const EXPAND_MS: f32 = 250.0;
pub const EXPAND_SCALE: f32 = 1.005;

const ARC_STEPS: usize = 90;
const MAX_ARC_HEIGHT: f32 = 30.0;
const ARC_HEIGHT_RATIO: f32 = 0.4;
const SPRING_SETTLE_DISTANCE: f64 = 0.01;

/// CSS `ease-in-out`.
pub fn ease_in_out(t: f32) -> f32 {
    cubic_bezier(0.42, 0.0, 0.58, 1.0, t)
}

/// CSS `ease-out`.
pub fn ease_out(t: f32) -> f32 {
    cubic_bezier(0.0, 0.0, 0.58, 1.0, t)
}

/// CSS `ease`.
pub fn ease(t: f32) -> f32 {
    cubic_bezier(0.25, 0.1, 0.25, 1.0, t)
}

/// A unit spring released from rest, sampled at 120Hz (`springProgress`).
#[derive(Clone, Debug, PartialEq)]
pub struct Spring {
    pub progress: Vec<f32>,
    /// Milliseconds the samples span, until the spring is still.
    pub duration_ms: f32,
}

impl Spring {
    /// The spring that visibly arrives after `duration_ms` (Motion's `visualDuration`) with `bounce` from 0 to 1.
    /// Only animation timing depends on these float methods, so a last-digit difference between C libraries is fine.
    #[allow(clippy::disallowed_methods)]
    pub fn new(duration_ms: f32, bounce: f32) -> Self {
        let duration = f64::from(duration_ms);
        let damping_ratio = (1.0 - f64::from(bounce)).clamp(0.05, 1.0);
        let omega = (2.0 * std::f64::consts::PI) / ((duration / 1000.0) * 1.2);
        let seconds = if damping_ratio < 1.0 {
            -((SPRING_SETTLE_DISTANCE * (1.0 - damping_ratio.powi(2)).sqrt()) / damping_ratio).ln()
                / (damping_ratio * omega)
        } else {
            let (mut low, mut high) = (0.0_f64, 100.0_f64);
            for _ in 0..60 {
                let mid = (low + high) / 2.0;
                if (-mid).exp() * (1.0 + mid) > SPRING_SETTLE_DISTANCE {
                    low = mid;
                } else {
                    high = mid;
                }
            }
            (low + high) / 2.0 / omega
        };
        let samples = ((seconds * 120.0).ceil() as usize).max(12);
        let mut progress = Vec::with_capacity(samples + 1);
        for i in 0..=samples {
            let t = (i as f64 / samples as f64) * seconds;
            let decay = (-damping_ratio * omega * t).exp();
            let value = if damping_ratio < 1.0 {
                let omega_d = omega * (1.0 - damping_ratio.powi(2)).sqrt();
                1.0 - decay * ((omega_d * t).cos() + ((damping_ratio * omega) / omega_d) * (omega_d * t).sin())
            } else {
                1.0 - decay * (1.0 + omega * t)
            };
            progress.push(value as f32);
        }
        progress[samples] = 1.0;
        Self {
            progress,
            duration_ms: (seconds * 1000.0) as f32,
        }
    }

    /// The visual duration to give a spring so it is still after `duration_ms` (`springVisualDuration`).
    pub fn visual_duration(duration_ms: f32, bounce: f32) -> f32 {
        let settle_ratio = Self::new(1000.0, bounce).duration_ms / 1000.0;
        duration_ms / settle_ratio
    }

    /// The spring's progress `elapsed_ms` after it started, played linearly through its samples (`animateSpring`).
    pub fn at(&self, elapsed_ms: f32) -> f32 {
        if elapsed_ms <= 0.0 {
            return self.progress[0];
        }
        if elapsed_ms >= self.duration_ms {
            return 1.0;
        }
        sample(&self.progress, elapsed_ms / self.duration_ms)
    }
}

/// Linear interpolation through evenly spaced keyframes at `progress` from 0 to 1.
fn sample(values: &[f32], progress: f32) -> f32 {
    let last = values.len() - 1;
    let position = progress.clamp(0.0, 1.0) * last as f32;
    let index = (position.floor() as usize).min(last);
    if index == last {
        return values[last];
    }
    let local = position - index as f32;
    values[index] + (values[index + 1] - values[index]) * local
}

/// The spring the card's opening arc follows, and the page behind it on open.
pub fn opening_spring() -> Spring {
    Spring::new(Spring::visual_duration(ANIMATION_MS, OPEN_BOUNCE), OPEN_BOUNCE)
}

/// A box on the page area, in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Box2 {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Where the card is drawn: its top-left corner, and how much its full size (the page's width times
/// [`WIDTH_PERCENT`], the page's height) is scaled on each axis, from that corner.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CardFrame {
    pub x: f32,
    pub y: f32,
    pub scale_x: f32,
    pub scale_y: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Opening,
    Closing,
}

/// The card's keyframes between the link and its open place (`#createGlanceArcSequence`).
///
/// `area` is the page area's size, `window_height` the window's, and `with_preview` whether the link's picture is
/// shown in the card, which makes the start box as tall as the picture keeps its proportions.
#[derive(Clone, Debug, PartialEq)]
pub struct ArcSequence {
    frames: Vec<CardFrame>,
    direction: Direction,
}

impl ArcSequence {
    pub fn new(link: Box2, direction: Direction, area: (f32, f32), window_height: f32, with_preview: bool) -> Self {
        let Box2 {
            x: mut client_x,
            y: mut client_y,
            width,
            mut height,
        } = link;
        let (panel_width, panel_height) = area;
        let ref_width = panel_width * WIDTH_PERCENT;
        let ref_height = panel_height;

        if with_preview && width > 0.0 && height > 0.0 {
            // The picture fills the card's width, so the box grows to its proportions.
            let aspect_ratio = width / height;
            let height_ratio = ref_height / (ref_width / aspect_ratio);
            let original_height = height;
            if height_ratio > 1.0 {
                height *= height_ratio;
                client_y -= (height - original_height) / 2.0;
            }
        }

        let open = (panel_width / 2.0, panel_height / 2.0, ref_width, ref_height);
        let (start, end) = match direction {
            Direction::Opening => ((client_x + width / 2.0, client_y + height / 2.0, width, height), open),
            Direction::Closing => {
                // Zen rounded the link's center down on the way back.
                client_x = (client_x + width / 2.0).floor();
                client_y = (client_y + height / 2.0).floor();
                (open, (client_x, client_y, width, height))
            }
        };

        let distance = ((end.0 - start.0).powi(2) + (end.1 - start.1).powi(2)).sqrt();
        // Arc toward the side with more room (`#calculateOptimalArc`).
        let available_top = start.1.min(end.1);
        let available_bottom = window_height - start.1.max(end.1);
        let arc_downward = available_bottom > available_top;
        let available = if arc_downward { available_bottom } else { available_top };
        let arc_height = (distance * ARC_HEIGHT_RATIO).min(MAX_ARC_HEIGHT).min(available * 0.6);
        let arc_direction = if arc_downward { 1.0 } else { -1.0 };

        let spring = opening_spring();
        let frames = (0..=ARC_STEPS)
            .map(|i| {
                let progress = i as f32 / ARC_STEPS as f32;
                let eased = match direction {
                    Direction::Opening => {
                        let samples = &spring.progress;
                        samples[(progress * (samples.len() - 1) as f32).round() as usize]
                    }
                    Direction::Closing => 1.0 - (1.0 - progress).powi(6),
                };
                let current_width = start.2 + (end.2 - start.2) * eased;
                let current_height = start.3 + (end.3 - start.3) * eased;
                let x = start.0 + (end.0 - start.0) * eased;
                let y = start.1
                    + (end.1 - start.1) * eased
                    + arc_direction * arc_height * (1.0 - (2.0 * eased - 1.0).powi(2));
                CardFrame {
                    x: x - current_width / 2.0,
                    y: y - current_height / 2.0,
                    scale_x: if ref_width > 0.0 {
                        current_width / ref_width
                    } else {
                        0.0
                    },
                    scale_y: if ref_height > 0.0 {
                        current_height / ref_height
                    } else {
                        0.0
                    },
                }
            })
            .collect();
        Self { frames, direction }
    }

    /// How long the arc runs: the opening spring until it is still, or [`ANIMATION_MS`] back.
    pub fn duration_ms(&self) -> f32 {
        match self.direction {
            Direction::Opening => opening_spring().duration_ms,
            Direction::Closing => ANIMATION_MS,
        }
    }

    /// The card `elapsed_ms` after the arc started: the keyframes, played with CSS `ease-in-out` on the way out and
    /// `ease-out` on the way back.
    pub fn at(&self, elapsed_ms: f32) -> CardFrame {
        let linear = (elapsed_ms / self.duration_ms()).clamp(0.0, 1.0);
        let progress = match self.direction {
            Direction::Opening => ease_in_out(linear),
            Direction::Closing => ease_out(linear),
        };
        let last = self.frames.len() - 1;
        let position = progress * last as f32;
        let index = (position.floor() as usize).min(last);
        if index == last {
            return self.frames[last];
        }
        let (a, b) = (self.frames[index], self.frames[index + 1]);
        let t = position - index as f32;
        let lerp = |from: f32, to: f32| from + (to - from) * t;
        CardFrame {
            x: lerp(a.x, b.x),
            y: lerp(a.y, b.y),
            scale_x: lerp(a.scale_x, b.scale_x),
            scale_y: lerp(a.scale_y, b.scale_y),
        }
    }
}

/// The card's open place.
pub fn open_frame(area: (f32, f32)) -> CardFrame {
    CardFrame {
        x: area.0 / 2.0 - area.0 * WIDTH_PERCENT / 2.0,
        y: 0.0,
        scale_x: 1.0,
        scale_y: 1.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_settles_and_bounces_like_zen() {
        let spring = Spring::new(300.0, 0.0);
        assert_eq!(*spring.progress.last().unwrap(), 1.0);
        assert!(
            spring.progress.iter().all(|p| *p <= 1.0 + 1e-6),
            "no bounce, no overshoot"
        );

        let bouncy = opening_spring();
        assert!(
            (bouncy.duration_ms - ANIMATION_MS).abs() < 0.5,
            "the opening spring is still after 350ms"
        );
        assert!(bouncy.progress.iter().any(|p| *p > 1.0), "it overshoots");
        assert_eq!(bouncy.at(0.0), 0.0);
        assert_eq!(bouncy.at(1000.0), 1.0);
    }

    #[test]
    fn arc_starts_on_the_link_and_ends_in_place() {
        let area = (1000.0, 800.0);
        let link = Box2 {
            x: 100.0,
            y: 600.0,
            width: 200.0,
            height: 20.0,
        };
        let open = ArcSequence::new(link, Direction::Opening, area, 900.0, false);
        let first = open.at(0.0);
        assert!((first.x - 100.0).abs() < 1e-3 && (first.y - 600.0).abs() < 1e-3);
        assert!((first.scale_x - 0.25).abs() < 1e-4 && (first.scale_y - 0.025).abs() < 1e-4);
        let last = open.at(open.duration_ms());
        assert_eq!(last, open_frame(area));

        let close = ArcSequence::new(link, Direction::Closing, area, 900.0, false);
        assert_eq!(close.at(0.0), open_frame(area));
        let back = close.at(ANIMATION_MS);
        assert!((back.x - 100.0).abs() < 1e-3 && (back.y - 600.0).abs() < 1e-3);
    }

    #[test]
    fn a_picture_keeps_its_proportions() {
        let area = (1000.0, 800.0);
        let link = Box2 {
            x: 100.0,
            y: 600.0,
            width: 200.0,
            height: 20.0,
        };
        let open = ArcSequence::new(link, Direction::Opening, area, 900.0, true);
        let first = open.at(0.0);
        // The 800 by 800 card at the link's width is 200 by 200, centered on the link.
        assert!((first.scale_x - 0.25).abs() < 1e-4);
        assert!((first.scale_y * 800.0 - 200.0).abs() < 1e-2);
        assert!((first.y - (610.0 - 100.0)).abs() < 1e-2);
    }
}
