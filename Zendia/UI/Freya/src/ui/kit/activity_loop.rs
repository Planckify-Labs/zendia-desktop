/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Motion that goes on for as long as something lasts: a tab that plays sound, an agent at work.
//!
//! A window is always drawn as a whole, with all its glass. `use_animation` asks for that at every tick of the display,
//! which is right for a moment, but not for an icon of 16 px that moves for as long as a video plays: that made each
//! video twice as expensive, and brought slow GPUs to a halt. So here the time is read as the icon is painted. Whatever
//! else draws the window, such as a video's frames, moves the icon along for nothing, and only a window that has been
//! still for a while is drawn for the icon's sake.

use std::future::{Future, poll_fn};
use std::pin::pin;
use std::task::Poll;
use std::time::{Duration, Instant};

use freya::prelude::*;

/// How often a loop moves when nothing else draws the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    /// For what grows, sways or fades slowly, and can last for hours.
    Calm,
    /// For what turns or travels, which looks jerky at a calm pace.
    Lively,
}

impl Pace {
    fn longest_stillness(self) -> Duration {
        match self {
            Self::Calm => Duration::from_millis(66),
            Self::Lively => Duration::from_millis(33),
        }
    }
}

/// A loop that runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ActivityLoop {
    started: Instant,
    cycle: Duration,
}

impl ActivityLoop {
    /// How far the cycle has got now, from 0 to 1. For use while painting.
    pub fn phase(&self) -> f32 {
        phase_after(self.started.elapsed(), self.cycle)
    }
}

fn phase_after(elapsed: Duration, cycle: Duration) -> f32 {
    let cycle = cycle.as_secs_f64().max(f64::EPSILON);
    ((elapsed.as_secs_f64() / cycle).fract()) as f32
}

/// Where a pulse is at `phase`: from `low` up to 1 and back, easing at both ends.
fn pulse_at(phase: f32, low: f32) -> f32 {
    let up = 0.5 - 0.5 * f64::cos(f64::from(phase) * std::f64::consts::TAU) as f32;
    low + (1.0 - low) * up
}

/// Waits for the window's next frame, but no longer than `time`. Returns whether there was one.
async fn frame_within(ticker: &RenderingTicker, time: Duration) -> bool {
    let mut frame = pin!(ticker.tick());
    let mut timeout = pin!(timer(time));
    poll_fn(|context| {
        if frame.as_mut().poll(context).is_ready() {
            return Poll::Ready(true);
        }
        timeout.as_mut().poll(context).map(|()| false)
    })
    .await
}

/// Runs what `make_task` returns while `active`, from the start each time `active` changes.
fn use_task_while<F: Future<Output = ()> + 'static>(
    active: bool,
    mut make_task: impl FnMut(RenderingTicker, PlatformWindow) -> F + 'static,
) {
    let mut task = use_state(|| None::<TaskHandle>);
    use_side_effect_with_deps(&active, move |&active| {
        if let Some(task) = task.write().take() {
            task.cancel();
        }
        if active {
            // Read where frames come from here, not in the task: there the window may not be known.
            let handle = spawn(make_task(RenderingTicker::get(), Platform::get().current_window()));
            task.set(Some(handle));
        }
    });
}

/// A loop of `cycle` that starts when `active` becomes true, for painting with [`ActivityLoop::phase`].
///
/// It asks for a frame only when the window has been still for as long as `pace` allows, and then waits for that frame:
/// a window that isn't drawn, such as a minimized one, costs nothing.
pub fn use_activity_loop(active: bool, cycle: Duration, pace: Pace) -> Option<ActivityLoop> {
    let mut started = use_state(|| None::<Instant>);
    if active != started.peek().is_some() {
        started.set(active.then(Instant::now));
    }
    let mut current_pace = use_state(|| pace);
    if *current_pace.peek() != pace {
        current_pace.set(pace);
    }
    use_task_while(active, move |ticker, window| async move {
        loop {
            let stillness = current_pace.peek().longest_stillness();
            if !frame_within(&ticker, stillness).await {
                window.send(UserEvent::RequestRedraw);
                ticker.tick().await;
            }
        }
    });
    let started = *started.peek();
    started.map(|started| ActivityLoop { started, cycle })
}

/// A value that goes from `low` to 1 in `rise` and back, over and over while `active`, and is 1 otherwise. For what
/// can't be painted by a callback.
///
/// NB: A new value makes new elements and so a frame of its own. It therefore keeps its own time, rather than follow
///     the window's frames, which would then never end.
pub fn use_pulse(active: bool, low: f32, rise: Duration) -> f32 {
    let mut value = use_state(|| 1.0f32);
    use_task_while(active, move |ticker, _| async move {
        let started = Instant::now();
        loop {
            value.set(pulse_at(phase_after(started.elapsed(), rise * 2), low));
            ticker.tick().await;
            timer(Pace::Calm.longest_stillness()).await;
        }
    });
    if active { *value.read() } else { 1.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_loop_starts_over_after_each_cycle() {
        let cycle = Duration::from_millis(1400);
        assert_eq!(phase_after(Duration::ZERO, cycle), 0.0);
        assert!((phase_after(Duration::from_millis(700), cycle) - 0.5).abs() < 1e-4);
        assert!((phase_after(Duration::from_millis(1400 * 100_000 + 350), cycle) - 0.25).abs() < 1e-3);
        assert!(phase_after(Duration::from_secs(1), Duration::ZERO).is_finite());
    }

    #[test]
    fn a_pulse_stays_between_its_ends() {
        assert!((pulse_at(0.0, 0.4) - 0.4).abs() < 1e-6);
        assert!((pulse_at(0.5, 0.4) - 1.0).abs() < 1e-6);
        assert!((0..=100).all(|step| (0.4..=1.0001).contains(&pulse_at(step as f32 / 100.0, 0.4))));
    }
}
