/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Where a tab's page load is, for the load bar over the page card (`Zendia/Documentation/LoadBar.md`).
//!
//! The engine reports no byte progress, only that a tab started or stopped loading, that a new document took over
//! (its title and favicon reset) and that the load finished. That is enough to say what a person wants to know: is
//! the site answering, is the page coming in, is something slow, and did it end well.

use std::time::{Duration, Instant};

/// After this long without an answer from the site, the load counts as slow.
pub const SLOW_TO_ANSWER: Duration = Duration::from_millis(3000);
/// After this long building the page, the load counts as slow.
pub const SLOW_TO_BUILD: Duration = Duration::from_millis(8000);
/// How long a just-ended load still shows how it ended.
pub const OUTCOME_LINGER: Duration = Duration::from_millis(900);

/// What the load is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadPhase {
    /// The request is out and the site has not answered yet.
    Waiting,
    /// The site answered: a new document took over and is being built.
    Building,
}

/// How a load ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadOutcome {
    /// The page finished loading.
    Finished,
    /// Loading stopped without finishing: the person pressed stop, or the navigation was cancelled.
    Stopped,
    /// The page's process crashed while it loaded.
    Crashed,
}

/// One load of a tab's page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageLoad {
    /// Counts loads, so a view plays each ending once.
    pub seq: u64,
    pub phase: LoadPhase,
    pub started: Instant,
    /// When the site answered (the phase became [`LoadPhase::Building`]).
    pub answered: Option<Instant>,
    /// How and when the load ended; `None` while it runs.
    pub ended: Option<(LoadOutcome, Instant)>,
}

/// What the load bar says, derived from a [`PageLoad`] at a moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadSignal {
    /// Waiting for the site to answer.
    Waiting,
    /// The page is coming in.
    Building,
    /// Still waiting for an answer, or building for a long time.
    Slow,
    Finished,
    Stopped,
    Crashed,
}

impl PageLoad {
    pub fn new(seq: u64, now: Instant) -> Self {
        Self {
            seq,
            phase: LoadPhase::Waiting,
            started: now,
            answered: None,
            ended: None,
        }
    }

    pub fn is_running(&self) -> bool {
        self.ended.is_none()
    }

    /// The site answered: the page is now being built. Only a running, waiting load moves on.
    pub fn answer(&mut self, now: Instant) -> bool {
        if self.ended.is_some() || self.phase == LoadPhase::Building {
            return false;
        }
        self.phase = LoadPhase::Building;
        self.answered = Some(now);
        true
    }

    /// Ends the load. A finish may upgrade a stop reported a moment earlier: the engine reports "not loading" just
    /// before it reports the finished load, so a stop is only final once no finish follows it.
    pub fn end(&mut self, outcome: LoadOutcome, now: Instant) -> bool {
        match self.ended {
            None => {
                self.ended = Some((outcome, now));
                true
            }
            Some((LoadOutcome::Stopped, at)) if outcome != LoadOutcome::Stopped => {
                self.ended = Some((outcome, at));
                true
            }
            Some(_) => false,
        }
    }

    /// What the bar should say at `now`, or `None` once an ended load has nothing more to show.
    pub fn signal(&self, now: Instant) -> Option<LoadSignal> {
        if let Some((outcome, at)) = self.ended {
            if now.saturating_duration_since(at) > OUTCOME_LINGER {
                return None;
            }
            return Some(match outcome {
                LoadOutcome::Finished => LoadSignal::Finished,
                LoadOutcome::Stopped => LoadSignal::Stopped,
                LoadOutcome::Crashed => LoadSignal::Crashed,
            });
        }
        Some(match (self.phase, self.answered) {
            (LoadPhase::Waiting, _) if now.saturating_duration_since(self.started) >= SLOW_TO_ANSWER => {
                LoadSignal::Slow
            }
            (LoadPhase::Waiting, _) => LoadSignal::Waiting,
            (LoadPhase::Building, Some(at)) if now.saturating_duration_since(at) >= SLOW_TO_BUILD => LoadSignal::Slow,
            (LoadPhase::Building, _) => LoadSignal::Building,
        })
    }

    /// How far along the page looks, from `0` to `1`. Without byte progress this is an honest estimate: waiting
    /// stays near the start, building eases toward most of the way, and only a finish reaches the end.
    // NB: This only places the load bar's fill, so a last-digit difference between C libraries' `exp` is fine.
    #[allow(clippy::disallowed_methods)]
    pub fn estimate(&self, now: Instant) -> f32 {
        if let Some((LoadOutcome::Finished, _)) = self.ended {
            return 1.0;
        }
        match self.answered {
            None => {
                let waited = now.saturating_duration_since(self.started).as_secs_f32();
                0.08 + 0.12 * (1.0 - (-waited / 1.5).exp())
            }
            Some(at) => {
                let built = now.saturating_duration_since(at).as_secs_f32();
                0.25 + 0.65 * (1.0 - (-built / 1.6).exp())
            }
        }
    }
}

/// A short sentence for assistive technology, such as "Waiting for example.com".
pub fn describe(signal: LoadSignal, host: &str) -> String {
    let host = if host.is_empty() { "the page" } else { host };
    match signal {
        LoadSignal::Waiting => format!("Waiting for {host}"),
        LoadSignal::Building => format!("Loading {host}"),
        LoadSignal::Slow => format!("{host} is slow to load"),
        LoadSignal::Finished => format!("Loaded {host}"),
        LoadSignal::Stopped => format!("Stopped loading {host}"),
        LoadSignal::Crashed => format!("{host} crashed while loading"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waiting_turns_slow_without_an_answer() {
        let t0 = Instant::now();
        let load = PageLoad::new(1, t0);
        assert_eq!(load.signal(t0), Some(LoadSignal::Waiting));
        assert_eq!(load.signal(t0 + SLOW_TO_ANSWER), Some(LoadSignal::Slow));
    }

    #[test]
    fn an_answer_starts_building_and_resets_slowness() {
        let t0 = Instant::now();
        let mut load = PageLoad::new(1, t0);
        assert!(load.answer(t0 + SLOW_TO_ANSWER));
        assert_eq!(load.signal(t0 + SLOW_TO_ANSWER), Some(LoadSignal::Building));
        assert!(!load.answer(t0 + SLOW_TO_ANSWER), "a second answer changes nothing");
        assert_eq!(load.signal(t0 + SLOW_TO_ANSWER + SLOW_TO_BUILD), Some(LoadSignal::Slow));
    }

    #[test]
    fn a_finish_right_after_a_stop_wins() {
        let t0 = Instant::now();
        let mut load = PageLoad::new(1, t0);
        assert!(load.end(LoadOutcome::Stopped, t0));
        assert!(load.end(LoadOutcome::Finished, t0));
        assert_eq!(load.signal(t0), Some(LoadSignal::Finished));
        assert!(!load.end(LoadOutcome::Stopped, t0), "a finished load stays finished");
    }

    #[test]
    fn an_ended_load_fades_from_the_bar() {
        let t0 = Instant::now();
        let mut load = PageLoad::new(1, t0);
        load.end(LoadOutcome::Finished, t0);
        assert_eq!(load.signal(t0 + OUTCOME_LINGER + Duration::from_millis(1)), None);
    }

    #[test]
    fn the_estimate_only_reaches_the_end_on_finish() {
        let t0 = Instant::now();
        let mut load = PageLoad::new(1, t0);
        assert!(load.estimate(t0 + Duration::from_secs(60)) < 0.25);
        load.answer(t0);
        let late = load.estimate(t0 + Duration::from_secs(60));
        assert!(late < 0.91 && late > 0.85);
        load.end(LoadOutcome::Finished, t0);
        assert_eq!(load.estimate(t0), 1.0);
    }
}
