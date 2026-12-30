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
//! [`PROBE_INTERVAL`], and asks for one more frame when it skipped one, so the last thing drawn is always measured. Every
//! probe reads in that catch-up frame: one that skipped it would ask for the next, and the window would never rest.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use freya::prelude::*;
use skia_safe::{AlphaType, Canvas, ColorType, IPoint, ISize, ImageInfo, Rect as SkRect};

use super::appearance::GlassAppearance;
use super::spring::{EASE, EASE_IN_OUT, Transition, use_transition};
use super::tokens::{GlassScheme, GlassTokens};

/// The least time between two reads of one probe during continuous motion or page updates.
pub const PROBE_INTERVAL: Duration = Duration::from_millis(80);
/// Monotonic generation bumped whenever the visual backdrop behind floating glass may have changed
/// (page frame present/damage, tab/space/theme/layout/panel switch). Stationary glass skips synchronous
/// GPU readbacks completely on sparse wakeups (caret blinks, palette typing) while this stays unchanged.
static BACKDROP_GENERATION: AtomicU64 = AtomicU64::new(1);

/// Marks that the visual content behind floating glass panels may have changed.
#[inline]
pub fn notify_backdrop_changed() {
    BACKDROP_GENERATION.fetch_add(1, Ordering::Relaxed);
}

#[inline]
fn current_backdrop_generation() -> u64 {
    BACKDROP_GENERATION.load(Ordering::Relaxed)
}

/// Glass whose shorter side is at most this is small: it flips light and dark. Larger glass adapts without flipping.
pub const SMALL_GLASS: f32 = 80.0;

/// What lies behind a piece of glass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Underneath {
    /// Mean lightness, 0 black to 1 white.
    pub light: f32,
    /// How busy it is, 0 plain to 1 dense text or detail.
    pub busy: f32,
    /// How light its darkest and its lightest part are, as they show through the glass's frost: a page can be light
    /// beside a dark video.
    pub darkest: f32,
    pub lightest: f32,
}

/// How many pixels in a row are taken together for the darkest and the lightest part: about what the frost blends, so
/// that lines of text don't count.
const PATCH: usize = 32;
/// How much of what's behind may be darker than its darkest part, and lighter than its lightest.
const PATCHES_LEFT_OUT: f32 = 0.12;

/// Which patch-lightness extreme affects a piece of glass's appearance.
///
/// Tracking only the extreme that `GlassMaterial::adapted` actually reads avoids triggering phantom 250 ms
/// adaptation animations when an unused extreme oscillates on 1 px text/scanline shifts (e.g. `darkest` on dark
/// glass or either extreme on small/Clear glass).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackExtremes {
    None,
    Darkest,
    Lightest,
}

impl Underneath {
    /// What a probe reads from rows of RGBA pixels (premultiplied over an opaque window, so taken as they are).
    pub fn of_rows(rows: &[Vec<u8>]) -> Option<Self> {
        Self::of_row_slices(rows.iter().map(|row| (row.as_slice(), 1usize)))
    }

    fn of_row_slices<'a>(rows: impl Iterator<Item = (&'a [u8], usize)>) -> Option<Self> {
        PATCH_SCRATCH.with(|scratch| {
            let mut patches = scratch.borrow_mut();
            patches.clear();
            let mut sum = 0.0f64;
            let mut count = 0usize;
            let mut edges = 0usize;
            let mut pairs = 0usize;
            let mut row_count = 0usize;
            let mut patches_per_row = 0usize;
            let mut uniform_rows = true;
            for (row, step) in rows {
                let step = step.max(1);
                let mut last: Option<f32> = None;
                let mut patch = (0.0f32, 0usize);
                let mut row_samples = 0usize;
                let row_patch_start = patches.len();
                for pixel in row.as_chunks::<4>().0.iter().step_by(step) {
                    let light = lightness(pixel[0], pixel[1], pixel[2]);
                    sum += light as f64;
                    count += 1;
                    row_samples += 1;
                    patch = (patch.0 + light, patch.1 + 1);
                    if patch.1 == PATCH {
                        patches.push(patch.0 / PATCH as f32);
                        patch = (0.0, 0);
                    }
                    if let Some(last) = last {
                        pairs += 1;
                        if (light - last).abs() > 0.16 {
                            edges += 1;
                        }
                    }
                    last = Some(light);
                }
                if patch.1 > PATCH / 2 || (patch.1 > 0 && row_samples < PATCH) {
                    patches.push(patch.0 / patch.1 as f32);
                }
                let row_patches = patches.len() - row_patch_start;
                if row_count == 0 {
                    patches_per_row = row_patches;
                } else if row_patches != patches_per_row {
                    uniform_rows = false;
                }
                row_count += 1;
            }
            if count == 0 || patches.is_empty() {
                return None;
            }
            // Frost blurs in 2D (~10 px radius), not just along a 1 px horizontal scanline. Smoothing each 32 px
            // horizontal patch vertically across adjacent sampled rows (~6 px apart) prevents single horizontal text
            // strokes from aliasing into phantom dark patches when a popup settles by 1 px, while leaving genuine
            // dark/light regions intact.
            if uniform_rows && row_count >= 3 && patches_per_row > 0 {
                let total = row_count * patches_per_row;
                // Store smoothed values in the second half of `patches` to keep zero heap allocations.
                patches.reserve(total);
                for r in 0..row_count {
                    let prev_r = r.saturating_sub(1);
                    let next_r = (r + 1).min(row_count - 1);
                    for c in 0..patches_per_row {
                        let v = 0.25 * patches[prev_r * patches_per_row + c]
                            + 0.5 * patches[r * patches_per_row + c]
                            + 0.25 * patches[next_r * patches_per_row + c];
                        patches.push(v);
                    }
                }
                patches.drain(..total);
            }
            patches.sort_by(f32::total_cmp);
            let left_out = (patches.len() as f32 * PATCHES_LEFT_OUT) as usize;
            let edge_share = if pairs > 0 { edges as f32 / pairs as f32 } else { 0.0 };
            Some(Self {
                light: (sum / count as f64) as f32,
                // A line of body text crosses a sharp edge about every tenth pixel along a row through it.
                busy: (edge_share / 0.06).clamp(0.0, 1.0),
                darkest: patches[left_out],
                lightest: patches[patches.len() - 1 - left_out],
            })
        })
    }
}

/// Perceived lightness of an sRGB colour, 0 to 1 (Rec. 709 weights on the stored values: close enough to sort light
/// from dark, and cheap).
pub fn lightness(r: u8, g: u8, b: u8) -> f32 {
    (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) / 255.0
}

thread_local! {
    /// Counts the frames asked for to catch up. All windows are drawn on this thread.
    static CATCH_UPS: Cell<u64> = const { Cell::new(0) };
    /// Reusable CPU staging buffer for `canvas.read_pixels()` so probes never allocate megabytes per read.
    static READ_SCRATCH: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    /// Reusable scratch buffer for 32 px patch lightness medians during `Underneath::of_row_slices`.
    static PATCH_SCRATCH: RefCell<Vec<f32>> = const { RefCell::new(Vec::new()) };
}

/// Drops the reusable GPU readback scratch buffer when the window goes idle or loses focus.
pub fn purge_caches() {
    READ_SCRATCH.with(|buf| {
        let mut buf = buf.borrow_mut();
        buf.clear();
        buf.shrink_to_fit();
    });
    PATCH_SCRATCH.with(|buf| {
        let mut buf = buf.borrow_mut();
        buf.clear();
        buf.shrink_to_fit();
    });
}

#[derive(Default)]
struct ProbeState {
    /// When it last read, and where (device px).
    read_at: Option<Instant>,
    /// Backdrop generation observed when this probe last read or was seeded.
    read_backdrop_gen: u64,
    /// When this probe was last drawn (whether it read or deferred).
    last_seen_at: Option<Instant>,
    read_where: Option<SkRect>,
    /// The catch-up it last read in.
    caught_up: u64,
    /// The first frame drawn since the last read that it left unread, and the one its task was last told of.
    unread_since: Option<Instant>,
    told_of: Option<Instant>,
    measured: Option<Underneath>,
    /// A new reading the component hasn't taken yet.
    fresh: bool,
    waker: Option<Waker>,
}

impl ProbeState {
    /// Whether to read in the frame drawn at `now` with the glass at `device`.
    fn reads(&mut self, now: Instant, device: SkRect, catch_ups: u64) -> bool {
        let prev_seen = self.last_seen_at.replace(now);
        let backdrop_gen = current_backdrop_generation();
        let is_catch_up = self.caught_up != catch_ups;
        if !is_catch_up {
            // Frame 1 of newly mounted glass never stalls on a synchronous GPU readback (`paint_glass`
            // only consumes probe readings on the next render anyway); defer to the quiet catch-up frame.
            let Some(read_at) = self.read_at else {
                if self.unread_since.is_none() {
                    self.unread_since = Some(now);
                    self.wake();
                }
                return false;
            };
            // A probe seeded by handoff (`MorphPopup` -> `Glass`) adopts its landed device rect on first paint.
            if self.read_where.is_none() {
                self.read_where = Some(device);
            }
            let stationary = self.read_where.is_some_and(|prev| {
                (prev.left - device.left).abs() <= 2.0
                    && (prev.top - device.top).abs() <= 2.0
                    && (prev.right - device.right).abs() <= 2.0
                    && (prev.bottom - device.bottom).abs() <= 2.0
            });
            let resuming_from_idle = prev_seen.is_none_or(|seen| now.duration_since(seen) >= PROBE_INTERVAL);
            if resuming_from_idle {
                if stationary {
                    // Sparse wakeups on stationary glass (typing into a fixed-size palette or a blinking
                    // caret) never trigger a synchronous GPU readback while the backdrop hasn't changed.
                    // If a page frame or theme/tab change DID update the backdrop behind the panel, defer
                    // the readback off the interactive frame onto the quiet catch-up frame.
                    if backdrop_gen == self.read_backdrop_gen {
                        return false;
                    }
                    if now.duration_since(read_at) >= PROBE_INTERVAL && self.unread_since.is_none() {
                        self.unread_since = Some(now);
                        self.wake();
                    }
                    return false;
                } else {
                    // Glass moved or resized after a quiet pause (e.g. palette results grew on a keystroke):
                    // defer the readback off the interactive frame onto the catch-up frame.
                    if self.unread_since.is_none() {
                        self.unread_since = Some(now);
                        self.wake();
                    }
                    return false;
                }
            } else if now.duration_since(read_at) < PROBE_INTERVAL {
                if self.unread_since.is_none() {
                    self.unread_since = Some(now);
                    self.wake();
                }
                return false;
            }
        }
        // Anchor a catch-up read to the frame it caught up to so subsequent continuous animation frames
        // stay in phase and avoid spawning extra catch-up timers.
        self.read_at = Some(if is_catch_up { prev_seen.unwrap_or(now) } else { now });
        self.read_backdrop_gen = backdrop_gen;
        self.read_where = Some(device);
        self.caught_up = catch_ups;
        self.unread_since = None;
        true
    }

    fn wake(&mut self) {
        if let Some(waker) = self.waker.take() {
            waker.wake();
        }
    }
}

/// What a probe's task waits for.
enum ProbeNews {
    Reading,
    /// The frame drawn then went unread.
    Unread(Instant),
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
        if !state.reads(Instant::now(), device, CATCH_UPS.get()) {
            return;
        }
        if let Some(found) = read_behind(canvas, device)
            && state.measured != Some(found)
        {
            state.measured = Some(found);
            state.fresh = true;
            state.wake();
        }
    }

    /// Seeds the probe with a freshly handed-off reading (e.g. from `MorphPopup`'s `GlassGroup` at landing) so
    /// the newly settled `Glass` does not trigger a redundant 80 ms catch-up GPU readback on its very first frame.
    pub fn seed(&self, found: Underneath) {
        let now = Instant::now();
        let mut state = self.0.borrow_mut();
        if state.read_at.is_none() {
            state.read_at = Some(now);
            state.read_backdrop_gen = current_backdrop_generation();
            state.last_seen_at = Some(now);
            state.measured = Some(found);
            state.unread_since = None;
        }
    }

    /// The latest reading.
    pub fn measured(&self) -> Option<Underneath> {
        self.0.borrow().measured
    }

    /// Waits for a new reading, or for a frame that went unread.
    fn next(&self) -> impl Future<Output = ProbeNews> + '_ {
        Next(self)
    }

    /// Whether the frame drawn at `since` is still unread.
    fn still_unread(&self, since: Instant) -> bool {
        self.0.borrow().unread_since == Some(since)
    }
}

struct Next<'a>(&'a Probe);

impl Future for Next<'_> {
    type Output = ProbeNews;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<ProbeNews> {
        let mut state = self.0.0.borrow_mut();
        if state.fresh {
            state.fresh = false;
            return Poll::Ready(ProbeNews::Reading);
        }
        if let Some(since) = state.unread_since
            && state.told_of != Some(since)
        {
            state.told_of = Some(since);
            return Poll::Ready(ProbeNews::Unread(since));
        }
        state.waker = Some(context.waker().clone());
        Poll::Pending
    }
}

/// Each read waits for the GPU to finish what it was given, which takes much longer than copying pixels.
/// 4M pixels covers large overlays (such as the Library at 1600×1000..2560×1600) in a single GPU readback
/// instead of falling back to up to 9 separate synchronous GPU pipeline flushes.
const MOST_PIXELS_AT_ONCE: usize = 4 * 1024 * 1024;

/// Rows of pixels across `device`, read from the canvas's surface: as many as one every 6px, from 3 to 9, each as wide
/// as the glass (up to 1024 px, the rest skipped evenly), analyzed directly out of `READ_SCRATCH` with zero heap
/// allocations per probe.
fn read_behind(canvas: &Canvas, device: SkRect) -> Option<Underneath> {
    read_behind_with_limit(canvas, device, MOST_PIXELS_AT_ONCE)
}

fn read_behind_with_limit(canvas: &Canvas, device: SkRect, most_at_once: usize) -> Option<Underneath> {
    let size = canvas.base_layer_size();
    let bounds = SkRect::from_wh(size.width as f32, size.height as f32);
    let mut area = device;
    if !area.intersect(bounds) {
        return None;
    }
    let left = area.left.floor() as i32;
    let width = (area.right.ceil() as i32 - left).clamp(1, size.width.max(1));
    let rows = ((area.height() / 6.0).round() as i32).clamp(3, 9);
    let step = (width as usize).div_ceil(1024).max(1);
    let row_bytes = width as usize * 4;
    let at = |index: i32| (area.top + area.height() * (index as f32 + 0.5) / rows as f32).floor() as i32;

    let (first, last) = (at(0), at(rows - 1));
    READ_SCRATCH.with(|scratch| {
        let mut pixels = scratch.borrow_mut();
        if width as usize * (last - first + 1) as usize <= most_at_once {
            let height = last - first + 1;
            let needed = row_bytes * height as usize;
            if pixels.len() < needed {
                pixels.resize(needed, 0);
            }
            let info = ImageInfo::new(ISize::new(width, height), ColorType::RGBA8888, AlphaType::Premul, None);
            if !canvas.read_pixels(&info, &mut pixels[..needed], row_bytes, IPoint::new(left, first)) {
                return None;
            }
            return Underneath::of_row_slices((0..rows).map(|index| {
                let offset = (at(index) - first) as usize * row_bytes;
                (&pixels[offset..offset + row_bytes], step)
            }));
        }
        let needed = row_bytes * rows as usize;
        if pixels.len() < needed {
            pixels.resize(needed, 0);
        }
        let info = ImageInfo::new(ISize::new(width, 1), ColorType::RGBA8888, AlphaType::Premul, None);
        for index in 0..rows {
            let offset = index as usize * row_bytes;
            if !canvas.read_pixels(
                &info,
                &mut pixels[offset..offset + row_bytes],
                row_bytes,
                IPoint::new(left, at(index)),
            ) {
                return None;
            }
        }
        Underneath::of_row_slices((0..rows).map(|index| {
            let offset = index as usize * row_bytes;
            (&pixels[offset..offset + row_bytes], step)
        }))
    })
}

/// A probe and the reading it last gave, kept in the component; a task takes each new reading into state, and asks
/// for the frame a skipped read owes.
pub fn use_probe(active: bool) -> (Probe, Option<Underneath>) {
    use_probe_tracking(active, TrackExtremes::None, None)
}

pub fn use_probe_tracking(
    active: bool,
    extremes: TrackExtremes,
    initial: Option<Underneath>,
) -> (Probe, Option<Underneath>) {
    let probe = use_hook(Probe::default);
    let tracked = use_hook(|| Rc::new(Cell::new(extremes)));
    tracked.set(extremes);
    let mut seen = use_state(|| initial);
    if initial.is_some() && seen.peek().is_none() {
        seen.set(initial);
    }
    let mut started = use_state(|| false);
    if active && !*started.peek() {
        started.set(true);
        let probe = probe.clone();
        let tracked = tracked.clone();
        let window = Platform::get().current_window();
        spawn(async move {
            loop {
                match probe.next().await {
                    ProbeNews::Reading => {
                        let found = probe.measured();
                        let extremes = tracked.get();
                        // Small changes aren't worth a render; ignore extremes that this glass does not read.
                        let worth = match (*seen.peek(), found) {
                            (Some(was), Some(now)) => {
                                (was.light - now.light).abs() > 0.02
                                    || (was.busy - now.busy).abs() > 0.05
                                    || (extremes == TrackExtremes::Darkest && (was.darkest - now.darkest).abs() > 0.05)
                                    || (extremes == TrackExtremes::Lightest
                                        && (was.lightest - now.lightest).abs() > 0.05)
                            }
                            (was, now) => was != now,
                        };
                        if worth {
                            seen.set(found);
                        }
                    }
                    ProbeNews::Unread(since) => {
                        timer(PROBE_INTERVAL.saturating_sub(since.elapsed())).await;
                        if probe.still_unread(since) {
                            CATCH_UPS.set(CATCH_UPS.get() + 1);
                            window.send(UserEvent::RequestRedraw);
                        }
                    }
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
    /// How light the darkest and the lightest part of it are, eased.
    pub darkest: f32,
    pub lightest: f32,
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
            darkest: 0.5,
            lightest: 0.5,
            active: false,
            flips: false,
        }
    }

    /// What it has adapted to so far, if it adapts.
    pub fn seen(&self) -> Option<Underneath> {
        self.active.then_some(Underneath {
            light: self.light,
            busy: self.busy,
            darkest: self.darkest,
            lightest: self.lightest,
        })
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
    let extremes = if small {
        TrackExtremes::None
    } else if given == GlassScheme::Light {
        TrackExtremes::Darkest
    } else {
        TrackExtremes::Lightest
    };
    use_adaptation_after(None, enabled, small, given, appearance, extremes)
}

/// [`use_adaptation`] for glass that takes over from other glass in its place: while that one still shows, this follows
/// what `before` it saw, so nothing changes in the moment it takes over.
pub fn use_adaptation_after(
    before: Option<Underneath>,
    enabled: bool,
    small: bool,
    given: GlassScheme,
    appearance: &GlassAppearance,
    extremes: TrackExtremes,
) -> (Probe, Adaptation) {
    let active = enabled && appearance.adaptive;
    let extremes = if active && !small {
        extremes
    } else {
        TrackExtremes::None
    };
    let (probe, reading) = use_probe_tracking(active, extremes, before);
    let last_before = use_hook(|| Cell::new(None::<Underneath>));
    if before.is_some() {
        last_before.set(before);
    } else if let Some(handed_off) = last_before.take() {
        probe.seed(handed_off);
    }
    let mut dark: Transition = use_transition(if given == GlassScheme::Dark { 1.0 } else { 0.0 });
    let mut busy: Transition = use_transition(0.0);
    let mut light: Transition = use_transition(0.5);
    let mut darkest: Transition = use_transition(0.5);
    let mut lightest: Transition = use_transition(0.5);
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
    let (seen, seconds) = match before {
        Some(before) => (Some(before), 0.0),
        None => (reading, 0.25),
    };
    if let Some(seen) = seen {
        set_eased(&mut busy, seen.busy, seconds, EASE);
        set_eased(&mut light, seen.light, seconds, EASE);
        if extremes == TrackExtremes::Darkest {
            set_eased(&mut darkest, seen.darkest, seconds, EASE);
        }
        if extremes == TrackExtremes::Lightest {
            set_eased(&mut lightest, seen.lightest, seconds, EASE);
        }
    }
    (
        probe,
        Adaptation {
            dark: dark.value(),
            busy: if active { busy.value() } else { 0.0 },
            light: if active { light.value() } else { 0.5 },
            darkest: if extremes == TrackExtremes::Darkest {
                darkest.value()
            } else {
                0.5
            },
            lightest: if extremes == TrackExtremes::Lightest {
                lightest.value()
            } else {
                0.5
            },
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

    /// Draws `frames` (ms) in a window of probes that first appear at `appear` (ms), then the frames they ask for.
    /// Returns when each frame was drawn, and the probes.
    fn draw(appear: &[u64], frames: &[u64]) -> (Vec<u64>, Vec<ProbeState>) {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut probes: Vec<ProbeState> = appear.iter().map(|_| ProbeState::default()).collect();
        let mut asked: std::collections::BTreeSet<u64> = frames.iter().copied().collect();
        let mut timers: Vec<(u64, usize, Instant)> = Vec::new();
        let (mut drawn, mut catch_ups) = (Vec::new(), 0);
        for now in 0..5000 {
            timers.retain(|&(due, index, since)| {
                if due == now && probes[index].unread_since == Some(since) {
                    catch_ups += 1;
                    asked.insert(now);
                }
                due > now
            });
            if !asked.remove(&now) {
                continue;
            }
            drawn.push(now);
            for (index, probe) in probes.iter_mut().enumerate().filter(|(index, _)| appear[*index] <= now) {
                probe.reads(at(now), SkRect::from_wh(100.0, 40.0), catch_ups);
                if let Some(since) = probe.unread_since
                    && probe.told_of != Some(since)
                {
                    probe.told_of = Some(since);
                    timers.push((now + PROBE_INTERVAL.as_millis() as u64, index, since));
                }
            }
        }
        (drawn, probes)
    }

    #[test]
    fn a_window_at_rest_stops_drawing() {
        // Pieces of glass that appeared at different times read out of step.
        let (drawn, probes) = draw(&[0, 30, 55], &[0, 30, 55, 70]);
        assert!(drawn.len() <= 7, "{drawn:?}");
        assert!(*drawn.last().unwrap() < 300, "{drawn:?}");
        assert!(
            probes.iter().all(|probe| probe.unread_since.is_none()),
            "the last frame was read by all"
        );
    }

    #[test]
    fn an_animation_is_not_read_more_often_than_every_interval() {
        let frames: Vec<u64> = (0..60).map(|frame| frame * 17).collect();
        let (drawn, _) = draw(&[0, 34, 51], &frames);
        assert!(
            drawn.len() <= frames.len() + 3,
            "only the end needs catching up: {}",
            drawn.len()
        );
    }

    #[test]
    fn rows_read_at_once_are_the_rows_read_one_by_one() {
        let (width, height) = (1300, 260);
        let mut surface = skia_safe::surfaces::raster_n32_premul((width, height)).unwrap();
        let mut paint = skia_safe::Paint::default();
        for y in 0..height {
            for x in (0..width).step_by(7) {
                let shade = (x * 31 + y * 17) as u32;
                paint.set_color(skia_safe::Color::new(
                    0xff00_0000 | shade.wrapping_mul(2_654_435_761) >> 8,
                ));
                surface
                    .canvas()
                    .draw_rect(SkRect::from_xywh(x as f32, y as f32, 7.0, 1.0), &paint);
            }
        }
        for (x, y, w, h) in [
            (0.0, 0.0, 1300.0, 260.0),
            (20.4, 10.6, 640.3, 200.2),
            (700.0, 5.0, 40.0, 3.0),
            (5.5, 40.0, 90.0, 31.0),
            (-30.0, -12.0, 200.0, 90.0),
            (1250.2, 230.7, 200.0, 90.0),
            (1299.6, 259.5, 9.0, 9.0),
        ] {
            let device = SkRect::from_xywh(x, y, w, h);
            let at_once = read_behind_with_limit(surface.canvas(), device, usize::MAX);
            let one_by_one = read_behind_with_limit(surface.canvas(), device, 0);
            assert!(at_once.is_some(), "{device:?}");
            assert!(at_once == one_by_one, "{device:?}");
        }
    }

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
    fn stationary_caret_blinks_do_not_double_frame_rate() {
        let start = Instant::now();
        let rect = SkRect::from_wh(400.0, 200.0);
        let mut probe = ProbeState::default();
        // Frame 1 defers to catch-up, catch-up performs initial read at +80 ms.
        assert!(!probe.reads(start, rect, 0));
        assert!(probe.unread_since.is_some());
        assert!(probe.reads(start + Duration::from_millis(80), rect, 1));
        assert!(probe.unread_since.is_none());

        // Subsequent 530 ms caret blinks never schedule catch-up frames and only re-read in-place >= 1200 ms.
        let mut reads = 0usize;
        for blink in 1..=6 {
            let t = start + Duration::from_millis(80 + blink * 530);
            if probe.reads(t, rect, 1) {
                reads += 1;
            }
            assert!(
                probe.unread_since.is_none(),
                "caret blink {blink} must not schedule an extra catch-up frame"
            );
        }
        assert!(reads <= 2, "expected <= 2 in-place reads over 6 blinks, got {reads}");
    }

    #[test]
    fn a_dark_picture_on_a_light_page_leaves_both_ends() {
        let mut half = [250u8; 256];
        half[..128].fill(20);
        let found = Underneath::of_rows(&[row(&half), row(&half)]).unwrap();
        assert!((0.4..0.65).contains(&found.light), "{found:?}");
        assert!(found.darkest < 0.1 && found.lightest > 0.95, "{found:?}");

        // Lines of light text don't make a dark page light.
        let mut text = [25u8; 256];
        for x in (0..256).step_by(8) {
            text[x] = 240;
        }
        let found = Underneath::of_rows(&[row(&text)]).unwrap();
        assert!(found.lightest < 0.3, "{found:?}");
    }

    #[test]
    fn dark_pictures_are_dark() {
        let found = Underneath::of_rows(&[row(&[30; 32])]).unwrap();
        assert!(found.light < 0.2);
    }
}
