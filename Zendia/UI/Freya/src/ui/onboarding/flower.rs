/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The flower mascot's geometry, morphing between its six pose drawings. Only onboarding still shows the flower; the
//! rest of the browser shows the characters in [`crate::ui::vim::mascot`].

use crate::ui::onboarding::theme::{exp_f32, sin_f32};
use crate::ui::vim::mascot::spring_response;
use crate::ui::vim::mascot_data::{DRAWINGS, LetterSpec};
use std::f32::consts::PI;
use std::time::Duration;
use zendia_browser_core::model::InputMode;

/// Duration of the jelly morph between modes.
pub const MASCOT_MORPH_DURATION: Duration = Duration::from_millis(640);
/// Spring oscillation frequency in cycles per normalized duration (wobble).
const SPRING_FREQUENCY: f32 = 2.4;
/// Exact fork 2nd-order spring `(stiffness, damping)` pairs (`ZendiaMascot.sys.mjs`, `SL-04`).
pub const SPRING_HEAD: (f32, f32) = (560.0, 20.0);
pub const SPRING_CELLS: (f32, f32) = (500.0, 18.0);
pub const SPRING_LETTER: (f32, f32) = (600.0, 21.0);

/// Maps any [`InputMode`] to one of the six pose drawings (`Window` wears `Normal`'s pose in orange).
pub fn pose_index(mode: InputMode) -> usize {
    match mode {
        InputMode::Normal | InputMode::Window => 0,
        InputMode::Insert => 1,
        InputMode::Visual => 2,
        InputMode::Explorer => 3,
        InputMode::Toolbar => 4,
        InputMode::Library => 5,
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn hypot_f32(dx: f32, dy: f32) -> f32 {
    (dx * dx + dy * dy).sqrt()
}

fn cubic_ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// Underdamped jelly spring that overshoots and settles gently (uses the fork's cell spring `500/18`).
pub fn jelly_spring(t: f32) -> f32 {
    spring_response(t, SPRING_CELLS, 0.64)
}

/// Decaying sine wobble driving squash-and-stretch during a morph.
fn jelly_wobble(t: f32) -> f32 {
    if t <= 0.0 || t >= 1.0 {
        0.0
    } else {
        exp_f32(-5.0 * t) * sin_f32(2.0 * PI * SPRING_FREQUENCY * t)
    }
}

fn centroid(pts: &[[f32; 2]]) -> [f32; 2] {
    if pts.is_empty() {
        return [512.0, 512.0];
    }
    let inv = 1.0 / pts.len() as f32;
    let mut sx = 0.0;
    let mut sy = 0.0;
    for &[x, y] in pts {
        sx += x;
        sy += y;
    }
    [sx * inv, sy * inv]
}

fn squash_points(pts: &mut [[f32; 2]], center: [f32; 2], axis: [f32; 2], amount: f32) {
    if amount.abs() < 1e-5 {
        return;
    }
    let [cx, cy] = center;
    let [ux, uy] = axis;
    for pt in pts.iter_mut() {
        let dx = pt[0] - cx;
        let dy = pt[1] - cy;
        let along = (dx * ux + dy * uy) * (1.0 + amount);
        let across = (-dx * uy + dy * ux) * (1.0 - amount * 0.8);
        pt[0] = cx + along * ux - across * uy;
        pt[1] = cy + along * uy + across * ux;
    }
}

/// One active mode letter ready to be painted on the 1024 grid.
#[derive(Clone)]
pub struct LetterFrame {
    pub spec: &'static LetterSpec,
    pub scale: f32,
}

/// Interpolated mascot frame on the 1024 emblem grid.
#[derive(Clone)]
pub struct MascotFrame {
    pub cells: [Vec<[f32; 2]>; 6],
    pub head: Vec<[f32; 2]>,
    pub color_t: f32,
    pub eyes: [([f32; 2], [f32; 2], f32); 2],
    pub letters: Vec<LetterFrame>,
}

/// Computes the mascot's interpolated geometry between `from` and `to` at progress `t` in `0.0..=1.0`.
pub fn compute_mascot_frame(from: InputMode, to: InputMode, t: f32, blink: f32) -> MascotFrame {
    let t = t.clamp(0.0, 1.0);
    let from_idx = pose_index(from);
    let to_idx = pose_index(to);
    let still = from_idx == to_idx;
    let a = DRAWINGS[from_idx];
    let b = DRAWINGS[to_idx];
    let moved = if still {
        1.0
    } else {
        spring_response(t, SPRING_HEAD, 0.64)
    };

    let mut head: Vec<[f32; 2]> = a
        .head
        .iter()
        .zip(b.head.iter())
        .map(|(&pa, &pb)| [lerp(pa[0], pb[0], moved), lerp(pa[1], pb[1], moved)])
        .collect();
    let head_center = centroid(&head);
    let jiggle = if still { 0.0 } else { 0.06 * jelly_wobble(t) };
    squash_points(&mut head, head_center, [0.0, 1.0], jiggle);

    let cells: [Vec<[f32; 2]>; 6] = std::array::from_fn(|i| {
        let dist = i.abs_diff(to_idx);
        let steps = dist.min(6 - dist) as f32;
        let local = if still {
            1.0
        } else {
            ((t - steps * 0.04) / (1.0 - 0.12)).clamp(0.0, 1.0)
        };
        let sprung = if still { 1.0 } else { jelly_spring(local) };
        let mut pts: Vec<[f32; 2]> = a.cells[i]
            .iter()
            .zip(b.cells[i].iter())
            .map(|(&pa, &pb)| [lerp(pa[0], pb[0], sprung), lerp(pa[1], pb[1], sprung)])
            .collect();
        if !still {
            let c = centroid(&pts);
            let dx = c[0] - head_center[0];
            let dy = c[1] - head_center[1];
            let len = hypot_f32(dx, dy).max(1.0);
            let amp = if i == to_idx || i == from_idx { 0.11 } else { 0.05 };
            squash_points(&mut pts, c, [dx / len, dy / len], amp * jelly_wobble(local));
        }
        pts
    });

    // Apply per-cell staggered pop (`VIM-SL-01`) and area-weighted shrink/grow ripple (`VIM-SL-02`).
    let blink = blink.clamp(0.0, 1.0);
    let eyes = std::array::from_fn(|i| {
        let ea = a.eyes[i];
        let eb = b.eyes[i];
        let mut p0 = [lerp(ea[0], eb[0], moved), lerp(ea[1], eb[1], moved)];
        let mut p1 = [lerp(ea[2], eb[2], moved), lerp(ea[3], eb[3], moved)];
        if blink > 0.0 {
            let mid_y = 0.5 * (p0[1] + p1[1]);
            let half = ((p1[1] - p0[1]).abs() * 0.5).max(1.0);
            p0[1] = mid_y - half * (1.0 - blink);
            p1[1] = mid_y + half * (1.0 - blink);
        }
        let mut pair = [p0, p1];
        squash_points(&mut pair, head_center, [0.0, 1.0], jiggle);
        if hypot_f32(pair[1][0] - pair[0][0], pair[1][1] - pair[0][1]) < 0.01 {
            pair[1][0] += 0.01;
        }
        let width = (lerp(ea[4], eb[4], moved.clamp(0.0, 1.0)) * (1.0 - 0.3 * blink)).max(0.0);
        (pair[0], pair[1], width)
    });

    let mut letters = Vec::with_capacity(2);
    if still {
        letters.push(LetterFrame {
            spec: &b.letter,
            scale: b.letter.size,
        });
    } else {
        let out_k = 1.0 - cubic_ease((t / 0.3).clamp(0.0, 1.0));
        if out_k > 0.001 {
            letters.push(LetterFrame {
                spec: &a.letter,
                scale: a.letter.size * out_k,
            });
        }
        let in_k = spring_response(((t - 0.18) / 0.82).clamp(0.0, 1.0), SPRING_LETTER, 0.52);
        if in_k > 0.001 {
            letters.push(LetterFrame {
                spec: &b.letter,
                scale: b.letter.size * in_k,
            });
        }
    }

    let color_t = if from == to { 1.0 } else { cubic_ease(t) };
    MascotFrame {
        cells,
        head,
        color_t,
        eyes,
        letters,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jelly_spring_starts_at_zero_overshoots_and_lands_at_one() {
        assert_eq!(jelly_spring(0.0), 0.0);
        assert_eq!(jelly_spring(1.0), 1.0);
        // Overshoots above 1.0 mid-flight around the first half-cycle.
        let peak = (1..100).map(|i| jelly_spring(i as f32 / 100.0)).fold(0.0_f32, f32::max);
        assert!(peak > 1.05, "expected jelly overshoot > 1.05, got {peak}");
    }

    #[test]
    fn computes_valid_frames_for_all_modes_and_transitions() {
        for mode in [
            InputMode::Normal,
            InputMode::Insert,
            InputMode::Visual,
            InputMode::Explorer,
            InputMode::Toolbar,
            InputMode::Library,
            InputMode::Window,
        ] {
            let resting = compute_mascot_frame(mode, mode, 1.0, 0.0);
            assert_eq!(resting.head.len(), 120);
            assert_eq!(resting.letters.len(), 1);
            for cell in &resting.cells {
                assert_eq!(cell.len(), 72);
            }
        }

        let mid = compute_mascot_frame(InputMode::Normal, InputMode::Insert, 0.25, 0.0);
        assert_eq!(mid.letters.len(), 2, "mid-morph blends outgoing and incoming letters");
        let blinking = compute_mascot_frame(InputMode::Normal, InputMode::Normal, 1.0, 1.0);
        assert!((blinking.eyes[0].0[1] - blinking.eyes[0].1[1]).abs() < 1e-3);
    }
}
