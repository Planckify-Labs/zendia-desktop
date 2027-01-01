// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! When queues start and stop by the clock, and what happens when a queue is done. Times are wall-clock times in the
//! system's time zone: a schedule at 02:30 on the night clocks spring forward runs at 03:30, and a schedule in the hour
//! that repeats in autumn runs at its first 02:30.

use jiff::civil::{Date, Time};
pub use jiff::tz::TimeZone;
use jiff::{Timestamp, Zoned};
use serde::{Deserialize, Serialize};

/// A time of day, minutes after midnight.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ClockTime {
    pub hour: u8,
    pub minute: u8,
}

impl ClockTime {
    pub fn new(hour: u8, minute: u8) -> Self {
        Self {
            hour: hour.min(23),
            minute: minute.min(59),
        }
    }

    /// Reads `23:05` or `7:30`.
    pub fn parse(text: &str) -> Option<Self> {
        let (h, m) = text.trim().split_once(':')?;
        let (h, m): (u8, u8) = (h.trim().parse().ok()?, m.trim().parse().ok()?);
        (h < 24 && m < 60).then_some(Self { hour: h, minute: m })
    }

    pub fn label(&self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }

    fn civil(&self) -> Time {
        Time::new(self.hour as i8, self.minute as i8, 0, 0).unwrap_or(Time::midnight())
    }
}

/// What to do when a queue has nothing left.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WhenDone {
    #[default]
    Nothing,
    Notify,
    Sound,
    QuitZendia,
    Sleep,
    Hibernate,
    ShutDown,
}

impl WhenDone {
    pub const ALL: [WhenDone; 7] = [
        Self::Nothing,
        Self::Notify,
        Self::Sound,
        Self::QuitZendia,
        Self::Sleep,
        Self::Hibernate,
        Self::ShutDown,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Nothing => "Nothing",
            Self::Notify => "Show a notification",
            Self::Sound => "Play a sound",
            Self::QuitZendia => "Quit Zendia",
            Self::Sleep => "Put the computer to sleep",
            Self::Hibernate => "Hibernate the computer",
            Self::ShutDown => "Shut down the computer",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Nothing => "nothing",
            Self::Notify => "notify",
            Self::Sound => "sound",
            Self::QuitZendia => "quit",
            Self::Sleep => "sleep",
            Self::Hibernate => "hibernate",
            Self::ShutDown => "shutdown",
        }
    }

    pub fn from_id(id: &str) -> Self {
        Self::ALL.into_iter().find(|w| w.id() == id).unwrap_or_default()
    }

    /// Actions that end the session get a warning that can be cancelled first.
    pub fn needs_warning(self) -> bool {
        matches!(self, Self::QuitZendia | Self::Sleep | Self::Hibernate | Self::ShutDown)
    }
}

/// Seconds the warning before quitting, sleeping, hibernating or shutting down gives.
pub const POWER_WARNING_SECS: u64 = 30;

/// A queue's timetable.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schedule {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub start: Option<ClockTime>,
    #[serde(default)]
    pub stop: Option<ClockTime>,
    /// Weekdays it runs on, Monday = 0; empty runs every day.
    #[serde(default)]
    pub days: Vec<u8>,
    /// Runs on one date only (`once`) instead of every matching day.
    #[serde(default)]
    pub once_on: Option<(i16, u8, u8)>,
    /// Asks the system to wake the computer for the start time.
    #[serde(default)]
    pub wake: bool,
    /// The start already fired, so a restart does not fire it again (Unix seconds of the start).
    #[serde(default)]
    pub last_start_fired: Option<u64>,
    #[serde(default)]
    pub last_stop_fired: Option<u64>,
}

fn day_allowed(days: &[u8], date: Date) -> bool {
    days.is_empty() || days.contains(&(date.weekday().to_monday_zero_offset() as u8))
}

/// The instant a wall-clock time on `date` happens in `tz` (the later side of a gap, the first of a repeated hour).
fn instant(tz: &TimeZone, date: Date, at: ClockTime) -> Option<u64> {
    let zoned = date.to_datetime(at.civil()).to_zoned(tz.clone()).ok()?;
    u64::try_from(zoned.timestamp().as_second()).ok()
}

/// The next time `at` happens at or after `now` on an allowed day (or on the one date).
fn next_time(schedule: &Schedule, at: ClockTime, now: u64, tz: &TimeZone) -> Option<u64> {
    let today = Timestamp::from_second(now as i64).ok()?.to_zoned(tz.clone()).date();
    if let Some((y, m, d)) = schedule.once_on {
        let date = Date::new(y, m as i8, d as i8).ok()?;
        return instant(tz, date, at).filter(|t| *t >= now);
    }
    let mut date = today;
    for _ in 0..8 {
        if day_allowed(&schedule.days, date)
            && let Some(t) = instant(tz, date, at)
            && t >= now
        {
            return Some(t);
        }
        date = date.tomorrow().ok()?;
    }
    None
}

impl Schedule {
    /// The next start at or after `now`.
    pub fn next_start(&self, now: u64, tz: &TimeZone) -> Option<u64> {
        if !self.enabled {
            return None;
        }
        next_time(self, self.start?, now, tz)
    }

    /// The next stop at or after `now`.
    pub fn next_stop(&self, now: u64, tz: &TimeZone) -> Option<u64> {
        if !self.enabled {
            return None;
        }
        // A stop time on a day the queue runs, or the morning after (23:00 to 06:00 stops on the next day).
        let stop = self.stop?;
        let crosses_midnight = self.start.is_some_and(|s| stop <= s);
        if crosses_midnight && !self.days.is_empty() {
            let mut shifted = self.clone();
            shifted.days = self.days.iter().map(|d| (d + 1) % 7).collect();
            if let Some((y, m, d)) = self.once_on {
                let next = Date::new(y, m as i8, d as i8).ok()?.tomorrow().ok()?;
                shifted.once_on = Some((next.year(), next.month() as u8, next.day() as u8));
            }
            return next_time(&shifted, stop, now, tz);
        }
        next_time(self, stop, now, tz)
    }

    /// What the scheduler does at `now`, given when it last looked (`since`): the start or stop that fell in between,
    /// and never one already fired.
    pub fn due(&self, since: u64, now: u64, tz: &TimeZone) -> ScheduleStep {
        if !self.enabled {
            return ScheduleStep::None;
        }
        let start = self
            .next_start(since, tz)
            .filter(|t| *t <= now && Some(*t) != self.last_start_fired);
        let stop = self
            .next_stop(since, tz)
            .filter(|t| *t <= now && Some(*t) != self.last_stop_fired);
        match (start, stop) {
            // Both passed while Zendia was not looking: the later one wins.
            (Some(a), Some(b)) if b > a => ScheduleStep::Stop { at: b },
            (Some(a), _) => ScheduleStep::Start { at: a },
            (None, Some(b)) => ScheduleStep::Stop { at: b },
            (None, None) => ScheduleStep::None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScheduleStep {
    None,
    Start { at: u64 },
    Stop { at: u64 },
}

/// The system's time zone.
pub fn system_time_zone() -> TimeZone {
    TimeZone::system()
}

/// A local date and time as text, for the queue panel.
pub fn format_local(unix: u64, tz: &TimeZone) -> String {
    Timestamp::from_second(unix as i64)
        .map(|t| {
            let z: Zoned = t.to_zoned(tz.clone());
            z.strftime("%a %e %b %H:%M").to_string()
        })
        .unwrap_or_default()
}

/// An `OnCalendar=` value for a systemd timer that wakes the computer at `unix` (UTC, so DST cannot move it).
pub fn on_calendar(unix: u64) -> String {
    Timestamp::from_second(unix as i64)
        .map(|t| t.to_zoned(TimeZone::UTC).strftime("%Y-%m-%d %H:%M:%S UTC").to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tz(name: &str) -> TimeZone {
        TimeZone::get(name).unwrap()
    }

    fn at(tz: &TimeZone, y: i16, m: i8, d: i8, h: i8, mi: i8) -> u64 {
        Date::new(y, m, d)
            .unwrap()
            .to_datetime(Time::new(h, mi, 0, 0).unwrap())
            .to_zoned(tz.clone())
            .unwrap()
            .timestamp()
            .as_second() as u64
    }

    fn daily(start: (u8, u8), stop: Option<(u8, u8)>, days: &[u8]) -> Schedule {
        Schedule {
            enabled: true,
            start: Some(ClockTime::new(start.0, start.1)),
            stop: stop.map(|(h, m)| ClockTime::new(h, m)),
            days: days.to_vec(),
            ..Schedule::default()
        }
    }

    #[test]
    fn daily_start_on_chosen_weekdays() {
        let berlin = tz("Europe/Berlin");
        // Wednesday 2026-12-02 at 10:00; the queue runs Mondays and Fridays at 01:30.
        let now = at(&berlin, 2026, 12, 2, 10, 0);
        let s = daily((1, 30), None, &[0, 4]);
        assert_eq!(s.next_start(now, &berlin), Some(at(&berlin, 2026, 12, 4, 1, 30)));
        // Every day: tomorrow, as 01:30 today has passed.
        let every = daily((1, 30), None, &[]);
        assert_eq!(every.next_start(now, &berlin), Some(at(&berlin, 2026, 12, 3, 1, 30)));
        assert_eq!(
            every.next_start(at(&berlin, 2026, 12, 2, 1, 30), &berlin),
            Some(at(&berlin, 2026, 12, 2, 1, 30))
        );
    }

    #[test]
    fn dst_gaps_and_repeated_hours() {
        let berlin = tz("Europe/Berlin");
        // Spring: 2026-03-29 02:00 jumps to 03:00. A 02:30 start happens at 03:30.
        let s = daily((2, 30), None, &[]);
        let before = at(&berlin, 2026, 3, 29, 0, 0);
        let start = s.next_start(before, &berlin).unwrap();
        assert_eq!(start, at(&berlin, 2026, 3, 29, 3, 30));
        // Autumn: 2026-10-25 02:00–03:00 happens twice. The start is the first 02:30 (still summer time, UTC+2).
        let autumn = s.next_start(at(&berlin, 2026, 10, 25, 0, 0), &berlin).unwrap();
        let utc_hour = (autumn % 86_400) / 3600;
        assert_eq!(utc_hour, 0, "02:30 CEST is 00:30 UTC");
        // Over a DST change, two daily starts are 23 or 25 hours apart, not 24.
        // The day after, 02:30 exists again: 23 hours after the shifted 03:30.
        let next = s.next_start(start + 1, &berlin).unwrap();
        assert_eq!(next, at(&berlin, 2026, 3, 30, 2, 30));
        assert_eq!(next - start, 23 * 3600);
        let saturday = daily((12, 0), None, &[])
            .next_start(at(&berlin, 2026, 3, 28, 13, 0), &berlin)
            .unwrap();
        assert_eq!(saturday - at(&berlin, 2026, 3, 28, 12, 0), 23 * 3600);
    }

    #[test]
    fn a_window_across_midnight_stops_the_next_morning() {
        let ny = tz("America/New_York");
        // Fridays 23:00 to 06:00: the stop is Saturday 06:00.
        let s = daily((23, 0), Some((6, 0)), &[4]);
        let now = at(&ny, 2026, 12, 4, 22, 0);
        assert_eq!(s.next_start(now, &ny), Some(at(&ny, 2026, 12, 4, 23, 0)));
        assert_eq!(s.next_stop(now, &ny), Some(at(&ny, 2026, 12, 5, 6, 0)));
    }

    #[test]
    fn once_and_what_is_due_between_ticks() {
        let berlin = tz("Europe/Berlin");
        let mut s = daily((9, 0), Some((17, 0)), &[]);
        s.once_on = Some((2026, 12, 24));
        let morning = at(&berlin, 2026, 12, 24, 8, 59);
        assert_eq!(s.due(morning, morning + 30, &berlin), ScheduleStep::None);
        let nine = at(&berlin, 2026, 12, 24, 9, 0);
        assert_eq!(s.due(morning, nine + 10, &berlin), ScheduleStep::Start { at: nine });
        s.last_start_fired = Some(nine);
        assert_eq!(s.due(nine, nine + 60, &berlin), ScheduleStep::None, "fired once");
        // Asleep all day: both passed, the stop is the one that counts.
        let five = at(&berlin, 2026, 12, 24, 17, 0);
        s.last_start_fired = None;
        assert_eq!(s.due(morning, five + 600, &berlin), ScheduleStep::Stop { at: five });
        assert_eq!(s.next_start(five, &berlin), None, "a one-off does not come back");
    }

    #[test]
    fn clock_times_and_wake_calendar() {
        assert_eq!(ClockTime::parse("7:05").unwrap().label(), "07:05");
        assert_eq!(ClockTime::parse("24:00"), None);
        assert_eq!(on_calendar(1_764_756_000), "2025-12-03 10:00:00 UTC");
        assert!(WhenDone::ShutDown.needs_warning() && !WhenDone::Notify.needs_warning());
        assert_eq!(WhenDone::from_id("sleep"), WhenDone::Sleep);
    }
}
