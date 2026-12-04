/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Glass that adapts to what's behind it, as Apple's does: "each layer continuously adapts based on what's behind
//! it" (WWDC25 219).
//!
//! As a piece of glass is drawn, a [`Probe`] reads a few rows of the pixels already drawn behind it: how light they
//! are, and how busy (text and detailed pictures change sharply from pixel to pixel; a plain page doesn't). From that:
//!
//! - small glass (bars, buttons) flips between light and dark, its glyphs with it; large glass (menus, sidebars)
//!   never flips, because "transitions like these would be distracting";
//! - over busy content the glass frosts and tints a little more and its shadow rises; over a plain page the shadow
//!   falls;
//! - Clear glass knows when it needs its dimming layer.
//!
//! Reading pixels back is cheap on the CPU and a small stall on the GPU, so a probe reads at most every
//! [`PROBE_INTERVAL`], and asks for one more frame when it skipped one, so the last thing drawn is always measured.

use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use freya::prelude::*;
use skia_safe::{AlphaType, Canvas, ColorType, IPoint, ISize, ImageInfo, Rect as SkRect};

use super::appearance::GlassAppearance;
use super::spring::{EASE, EASE_IN_OUT, Transition, use_transition};
use super::tokens::{GlassScheme, GlassTokens};

/// The least time between two reads of one probe.
pub const PROBE_INTERVAL: Duration = Duration::from_millis(80);

/// Glass whose shorter side is at most this is small: it flips light and dark. Larger glass adapts without flipping.
pub const SMALL_GLASS: f32 = 80.0;

/// What lies behind a piece of glass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Underneath {
    /// Mean lightness, 0 black to 1 white.
    pub light: f32,
    /// How busy it is, 0 plain to 1 dense text or detail.
    pub busy: f32,
}

impl Underneath {
    /// What a probe reads from rows of RGBA pixels (premultiplied over an opaque window, so taken as they are).
    pub fn of_rows(rows: &[Vec<u8>]) -> Option<Self> {
        let mut sum = 0.0f64;
        let mut count = 0usize;
        let mut edges = 0usize;
        let mut pairs = 0usize;
        for row in rows {
            let mut last: Option<f32> = None;
            for pixel in row.as_chunks::<4>().0 {
                let light = lightness(pixel[0], pixel[1], pixel[2]);
                sum += light as f64;
                count += 1;
                if let Some(last) = last {
                    pairs += 1;
                    if (light - last).abs() > 0.16 {
                        edges += 1;
                    }
                }
                last = Some(light);
            }
        }
        if count == 0 {
            return None;
        }
        let edge_share = if pairs > 0 { edges as f32 / pairs as f32 } else { 0.0 };
        Some(Self {
            light: (sum / count as f64) as f32,
            // A line of body text crosses a sharp edge about every tenth pixel along a row through it.
            busy: (edge_share / 0.06).clamp(0.0, 1.0),
        })
    }
}

/// Perceived lightness of an sRGB colour, 0 to 1 (Rec. 709 weights on the stored values: close enough to sort light
/// from dark, and cheap).
pub fn lightness(r: u8, g: u8, b: u8) -> f32 {
    (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) / 255.0
}

#[derive(Default)]
struct ProbeState {
    /// When it last read, and where (device px).
    read_at: Option<Instant>,
    read_where: Option<SkRect>,
    measured: Option<Underneath>,
    /// A new reading the component hasn't taken yet.
    fresh: bool,
    /// A frame went unread: one more is wanted.
    owed: bool,
    waker: Option<Waker>,
}

/// Reads what's behind a piece of glass as it's drawn. Clone it into the glass's render callback.
#[derive(Clone, Default)]
pub struct Probe(Rc<RefCell<ProbeState>>);

impl PartialEq for Probe {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Probe {
    /// Reads the pixels behind `device` (device px), unless it read very lately and the glass hasn't moved. Call it
    /// before drawing the glass, so only what's behind it is read.
    pub fn measure(&self, canvas: &Canvas, device: SkRect) {
        let mut state = self.0.borrow_mut();
        let now = Instant::now();
        let moved = state.read_where.is_none_or(|was| {
            (was.left - device.left).abs() > 2.0
                || (was.top - device.top).abs() > 2.0
                || (was.width() - device.width()).abs() > 2.0
                || (was.height() - device.height()).abs() > 2.0
        });
        let due = state.read_at.is_none_or(|at| now.duration_since(at) >= PROBE_INTERVAL);
        if !due && !moved {
            if !state.owed {
                state.owed = true;
                if let Some(waker) = state.waker.take() {
                    waker.wake();
                }
            }
            return;
        }
        state.read_at = Some(now);
        state.read_where = Some(device);
        state.owed = false;
        if let Some(found) = read_behind(canvas, device)
            && state.measured != Some(found)
        {
            state.measured = Some(found);
            state.fresh = true;
            if let Some(waker) = state.waker.take() {
                waker.wake();
            }
        }
    }

    /// The latest reading.
    pub fn measured(&self) -> Option<Underneath> {
        self.0.borrow().measured
    }

    /// Waits for a new reading or an owed frame; returns which (`true` for a reading).
    fn next(&self) -> impl Future<Output = bool> + '_ {
        Next(self)
    }
}

struct Next<'a>(&'a Probe);

impl Future for Next<'_> {
    type Output = bool;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<bool> {
        let mut state = self.0.0.borrow_mut();
        if state.fresh {
            state.fresh = false;
            return Poll::Ready(true);
        }
        if state.owed {
            state.owed = false;
            return Poll::Ready(false);
        }
        state.waker = Some(context.waker().clone());
        Poll::Pending
    }
}

/// Rows of pixels across `device`, read from the canvas's surface: as many as one every 6px, from 3 to 9, each as wide
/// as the glass (up to 1024 px, the rest skipped evenly).
fn read_behind(canvas: &Canvas, device: SkRect) -> Option<Underneath> {
    let size = canvas.base_layer_size();
    let bounds = SkRect::from_wh(size.width as f32, size.height as f32);
    let mut area = device;
    if !area.intersect(bounds) {
        return None;
    }
    let left = area.left.floor() as i32;
    let width = (area.right.ceil() as i32 - left).clamp(1, size.width.max(1));
    let rows = ((area.height() / 6.0).round() as i32).clamp(3, 9);
    let info = ImageInfo::new(ISize::new(width, 1), ColorType::RGBA8888, AlphaType::Premul, None);
    let step = (width as usize).div_ceil(1024).max(1);
    let mut read = Vec::with_capacity(rows as usize);
    for index in 0..rows {
        let y = (area.top + area.height() * (index as f32 + 0.5) / rows as f32).floor() as i32;
        let mut row = vec![0u8; width as usize * 4];
        if !canvas.read_pixels(&info, &mut row, width as usize * 4, IPoint::new(left, y)) {
            return None;
        }
        if step > 1 {
            row = row.as_chunks::<4>().0.iter().step_by(step).flatten().copied().collect();
        }
        read.push(row);
    }
    Underneath::of_rows(&read)
}

/// A probe and the reading it last gave, kept in the component; a task takes each new reading into state, and asks
/// for the frame a skipped read owes.
pub fn use_probe(active: bool) -> (Probe, Option<Underneath>) {
    let probe = use_hook(Probe::default);
    let mut seen = use_state(|| None::<Underneath>);
    let mut started = use_state(|| false);
    if active && !*started.peek() {
        started.set(true);
        let probe = probe.clone();
        let window = Platform::get().current_window();
        spawn(async move {
            loop {
                if probe.next().await {
                    let found = probe.measured();
                    // Small changes aren't worth a render.
                    let worth = match (*seen.peek(), found) {
                        (Some(was), Some(now)) => {
                            (was.light - now.light).abs() > 0.02 || (was.busy - now.busy).abs() > 0.05
                        }
                        (was, now) => was != now,
                    };
                    if worth {
                        seen.set(found);
                    }
                } else {
                    timer(PROBE_INTERVAL).await;
                    window.send(UserEvent::RequestRedraw);
                }
            }
        });
    }
    let reading = if active { *seen.read() } else { None };
    (probe, reading)
}

/// How a piece of glass has adapted to what's behind it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Adaptation {
    /// How far its scheme has gone to dark, 0 light to 1 dark (eased between when it flips).
    pub dark: f32,
    /// How busy what's behind it is, eased.
    pub busy: f32,
    /// How light what's behind it is, eased.
    pub light: f32,
    /// Whether it adapts at all.
    pub active: bool,
    /// Whether it flips between light and dark (small glass does; large glass and Clear glass don't).
    pub flips: bool,
}

impl Adaptation {
    /// Glass that doesn't adapt: it keeps `scheme`.
    pub fn fixed(scheme: GlassScheme) -> Self {
        Self {
            dark: if scheme == GlassScheme::Dark { 1.0 } else { 0.0 },
            busy: 0.0,
            light: 0.5,
            active: false,
            flips: false,
        }
    }

    /// The tokens for this much dark.
    pub fn tokens(&self, given: &GlassTokens) -> GlassTokens {
        if !self.active || !self.flips {
            return *given;
        }
        GlassTokens::LIGHT.blend(&GlassTokens::DARK, self.dark)
    }
}

// Where small glass flips: to dark below this lightness, back to light above the other.
const TO_DARK: f32 = 0.4;
const TO_LIGHT: f32 = 0.6;

/// Adapts glass to what its probe reads. `small` glass flips; `given` is the scheme it takes when it doesn't adapt,
/// and the one large glass keeps. Returns the probe to measure with in the render callback.
pub fn use_adaptation(
    enabled: bool,
    small: bool,
    given: GlassScheme,
    appearance: &GlassAppearance,
) -> (Probe, Adaptation) {
    let active = enabled && appearance.adaptive;
    let (probe, reading) = use_probe(active);
    let mut dark: Transition = use_transition(if given == GlassScheme::Dark { 1.0 } else { 0.0 });
    let mut busy: Transition = use_transition(0.0);
    let mut light: Transition = use_transition(0.5);
    // A flip eases over 0.3s; with Reduce Motion it's a plain cross-fade of the same length.
    let flip = if appearance.reduce_motion { 0.2 } else { 0.3 };

    let target_dark = match (active, small, reading) {
        (true, true, Some(reading)) => {
            // Each way it flips only past its own threshold, so content near the middle doesn't make it flicker.
            let now_dark = dark.target() > 0.5;
            let goes_dark = if now_dark {
                reading.light <= TO_LIGHT
            } else {
                reading.light < TO_DARK
            };
            if goes_dark { 1.0 } else { 0.0 }
        }
        _ => {
            if given == GlassScheme::Dark {
                1.0
            } else {
                0.0
            }
        }
    };
    set_eased(&mut dark, target_dark, flip, EASE_IN_OUT);
    if let Some(reading) = reading {
        set_eased(&mut busy, reading.busy, 0.25, EASE);
        set_eased(&mut light, reading.light, 0.25, EASE);
    }
    (
        probe,
        Adaptation {
            dark: dark.value(),
            busy: if active { busy.value() } else { 0.0 },
            light: if active { light.value() } else { 0.5 },
            active,
            flips: active && small,
        },
    )
}

/// Starts a transition only when its target changes, so a render that sets the same target again doesn't render
/// once more.
fn set_eased(transition: &mut Transition, to: f32, seconds: f32, ease: [f32; 4]) {
    if transition.target() != to {
        transition.set(to, seconds, ease);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(values: &[u8]) -> Vec<u8> {
        values.iter().flat_map(|&v| [v, v, v, 255]).collect()
    }

    #[test]
    fn plain_pages_are_light_and_calm() {
        let found = Underneath::of_rows(&[row(&[255; 64]), row(&[250; 64])]).unwrap();
        assert!(found.light > 0.97);
        assert_eq!(found.busy, 0.0);
    }

    #[test]
    fn text_is_busy() {
        // Dark strokes every eighth pixel, as a line of text.
        let mut values = [255u8; 64];
        for x in (0..64).step_by(8) {
            values[x] = 20;
        }
        let found = Underneath::of_rows(&[row(&values)]).unwrap();
        assert!(found.busy > 0.9, "{found:?}");
        assert!(found.light > 0.8);
    }

    #[test]
    fn dark_pictures_are_dark() {
        let found = Underneath::of_rows(&[row(&[30; 32])]).unwrap();
        assert!(found.light < 0.2);
    }
}
