/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! How long the user has not touched the computer, and whether the screen is locked, for extensions (`chrome.idle`).
//!
//! Nothing runs until an extension asks. Then one thread sleeps until the next moment that matters: when the user could
//! have been idle for one of the intervals, or, where the system does not tell of it, a look at whether they are back.
//!
//! - Wayland: the compositor tells (`ext-idle-notify-v1`), or on GNOME, Mutter is asked.
//! - X11: the server is asked (MIT-SCREEN-SAVER).
//! - Windows: `GetLastInputInfo`, and whether the input desktop can be opened, which it can't while locked.
//! - The lock on Linux: logind's `LockedHint`, and the desktop's screen saver service.
//!
//! FIXME: Nothing is reported on macOS, where the user counts as active.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

/// The shortest time an extension may ask for; below it the user is active.
const MIN_IDLE: Duration = Duration::from_secs(15);
/// How often to look whether the user is back, where the system does not tell.
const RETURN_POLL: Duration = Duration::from_secs(1);
/// Past the moment the user could be idle, so that the look finds them so.
const SLACK: Duration = Duration::from_millis(50);

/// The user became idle for one of the intervals watched, came back, or locked or unlocked the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IdleReport {
    /// How long the user has been idle; 0 while active.
    pub idle_seconds: u64,
    pub locked: bool,
}

pub type IdleCallback = Arc<dyn Fn(IdleReport) + Send + Sync>;

/// Something the watching thread wakes for.
enum Wake {
    /// Watch for these intervals, in seconds; none stops watching.
    Intervals(Vec<u64>),
    /// The system told of a change.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Changed,
}

/// Where the state comes from.
trait IdleSource {
    /// How long the user has been idle. May be 0 for an idle time below [`MIN_IDLE`].
    fn idle(&mut self) -> Duration;
    fn locked(&mut self) -> bool;
    /// Whether [`Wake::Changed`] tells when the user goes idle and comes back, so that no one has to look.
    fn tells(&self) -> bool;
    /// The longest time to go without a look.
    fn longest_wait(&self) -> Option<Duration> {
        None
    }
}

/// Watches the user on its own thread, which starts with the first interval.
pub struct IdleWatcher {
    wake: Sender<Wake>,
}

impl IdleWatcher {
    pub fn new(callback: IdleCallback) -> Self {
        Self::with_source(callback, platform::source)
    }

    fn with_source(
        callback: IdleCallback,
        source: impl FnOnce(Sender<Wake>) -> Option<Box<dyn IdleSource>> + Send + 'static,
    ) -> Self {
        let (wake, inbox) = channel();
        let nudge = wake.clone();
        let spawned = std::thread::Builder::new()
            .name("zendia-idle".into())
            .spawn(move || watch(&inbox, nudge, source, &callback));
        if let Err(error) = spawned {
            eprintln!("zendia: cannot watch for idle time: {error}");
        }
        Self { wake }
    }

    /// Reports when the user has been idle for one of `seconds` (and for 15 seconds, the least that counts as idle).
    pub fn watch_intervals(&self, seconds: Vec<u64>) {
        let _ = self.wake.send(Wake::Intervals(seconds));
    }
}

fn watch(
    inbox: &Receiver<Wake>,
    nudge: Sender<Wake>,
    make_source: impl FnOnce(Sender<Wake>) -> Option<Box<dyn IdleSource>>,
    callback: &IdleCallback,
) {
    let mut make_source = Some((make_source, nudge));
    let mut source: Option<Box<dyn IdleSource>> = None;
    let mut thresholds: Vec<Duration> = Vec::new();
    let mut last: Option<(usize, bool)> = None;
    let mut wait = None;
    loop {
        let message = match wait {
            Some(wait) => inbox.recv_timeout(wait),
            None => inbox.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match message {
            Ok(Wake::Intervals(seconds)) => {
                thresholds = thresholds_for(&seconds);
                last = None;
                if !thresholds.is_empty()
                    && let Some((make_source, nudge)) = make_source.take()
                {
                    source = make_source(nudge);
                    if source.is_none() {
                        eprintln!(
                            "zendia: this system does not tell how long the user is idle; extensions see them active"
                        );
                    }
                }
            }
            Ok(Wake::Changed) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let Some(source) = source.as_mut().filter(|_| !thresholds.is_empty()) else {
            wait = None;
            continue;
        };
        let idle = source.idle();
        let state = (passed(&thresholds, idle), source.locked());
        if last != Some(state) {
            last = Some(state);
            let idle_seconds = if state.0 == 0 { 0 } else { idle.as_secs() };
            callback(IdleReport {
                idle_seconds,
                locked: state.1,
            });
        }
        wait = next_look(&thresholds, idle, source.tells());
        if let Some(longest) = source.longest_wait() {
            wait = Some(wait.map_or(longest, |wait| wait.min(longest)));
        }
    }
}

/// The idle times to report, shortest first.
fn thresholds_for(seconds: &[u64]) -> Vec<Duration> {
    if seconds.is_empty() {
        return Vec::new();
    }
    let mut thresholds: Vec<Duration> = seconds.iter().map(|s| Duration::from_secs(*s).max(MIN_IDLE)).collect();
    thresholds.push(MIN_IDLE);
    thresholds.sort_unstable();
    thresholds.dedup();
    thresholds
}

fn passed(thresholds: &[Duration], idle: Duration) -> usize {
    thresholds.iter().filter(|threshold| idle >= **threshold).count()
}

/// How long to sleep; `None` until told.
fn next_look(thresholds: &[Duration], idle: Duration, tells: bool) -> Option<Duration> {
    let is_idle = idle >= MIN_IDLE;
    let next = thresholds.iter().find(|threshold| idle < **threshold);
    let until_next = next.map(|threshold| *threshold - idle + SLACK);
    match (tells, is_idle) {
        // Going idle and coming back are told; the longer intervals pass by themselves.
        (true, false) => None,
        (true, true) => until_next,
        (false, false) => until_next,
        (false, true) => Some(until_next.map_or(RETURN_POLL, |wait| wait.min(RETURN_POLL))),
    }
}

#[cfg(target_os = "linux")]
#[path = "idle/linux.rs"]
mod platform;

#[cfg(target_os = "windows")]
#[path = "idle/windows.rs"]
mod platform;

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
mod platform {
    use super::{IdleSource, Sender, Wake};

    pub(super) fn source(_nudge: Sender<Wake>) -> Option<Box<dyn IdleSource>> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::Instant;

    const fn secs(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    #[test]
    fn it_sleeps_until_something_can_have_changed() {
        let thresholds = thresholds_for(&[60, 5, 60]);
        assert_eq!(thresholds, [secs(15), secs(60)]);
        assert!(thresholds_for(&[]).is_empty());
        assert_eq!(
            [0, 14, 15, 60, 90].map(|s| passed(&thresholds, secs(s))),
            [0, 0, 1, 2, 2]
        );

        // Told: nothing to do while active, nor once every interval has passed.
        assert_eq!(next_look(&thresholds, secs(0), true), None);
        assert_eq!(next_look(&thresholds, secs(20), true), Some(secs(40) + SLACK));
        assert_eq!(next_look(&thresholds, secs(60), true), None);
        // Not told: once the user could be idle, then each second until they are back.
        assert_eq!(next_look(&thresholds, secs(5), false), Some(secs(10) + SLACK));
        assert_eq!(next_look(&thresholds, secs(20), false), Some(RETURN_POLL));
        assert_eq!(next_look(&thresholds, secs(90), false), Some(RETURN_POLL));
    }

    /// A user who is as idle, and a screen as locked, as the test says.
    struct Pretend(Arc<Mutex<(Duration, bool)>>);

    impl IdleSource for Pretend {
        fn idle(&mut self) -> Duration {
            self.0.lock().unwrap().0
        }
        fn locked(&mut self) -> bool {
            self.0.lock().unwrap().1
        }
        fn tells(&self) -> bool {
            true
        }
    }

    #[test]
    fn it_reports_changes_once_and_only_while_asked() {
        let user = Arc::new(Mutex::new((secs(0), false)));
        let (reports, seen) = channel();
        let reports = Mutex::new(reports);
        let (hand_over, nudged) = channel();
        let source_user = Arc::clone(&user);
        let watcher = IdleWatcher::with_source(
            Arc::new(move |report| reports.lock().unwrap().send(report).unwrap()),
            move |nudge| {
                hand_over.send(nudge).unwrap();
                Some(Box::new(Pretend(source_user)))
            },
        );
        assert!(
            nudged.recv_timeout(Duration::from_millis(100)).is_err(),
            "nothing runs until asked"
        );
        watcher.watch_intervals(vec![60]);
        let nudge = nudged.recv_timeout(secs(5)).unwrap();
        let is = |idle: u64, locked: bool| {
            *user.lock().unwrap() = (secs(idle), locked);
            nudge.send(Wake::Changed).unwrap();
        };
        let next = || seen.recv_timeout(secs(5)).unwrap();
        let report = |idle_seconds, locked| IdleReport { idle_seconds, locked };
        assert_eq!(next(), report(0, false), "where it starts");
        is(3, false);
        is(16, false);
        assert_eq!(next(), report(16, false));
        is(17, false);
        is(17, true);
        assert_eq!(next(), report(17, true));
        is(61, true);
        assert_eq!(next(), report(61, true));
        is(0, false);
        assert_eq!(next(), report(0, false));

        // Asking again reports where it stands, so by then no earlier change is left to be looked at.
        watcher.watch_intervals(vec![60]);
        assert_eq!(next(), report(0, false));
        watcher.watch_intervals(vec![]);
        is(90, true);
        let quiet = Instant::now();
        assert!(seen.recv_timeout(Duration::from_millis(200)).is_err());
        assert!(quiet.elapsed() >= Duration::from_millis(200));
    }
}
