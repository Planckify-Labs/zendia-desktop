// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The calendar behind the date picker of `<input type=date|month|week|time|datetime-local>`: reading and writing
//! the input's value formats, the days of a month laid out by week, ISO weeks, and the input's limits.
//!
//! Values follow HTML's formats: `2026-12-07`, `2026-12`, `2026-W49`, `13:05`, `13:05:09`, `13:05:09.250`,
//! `2026-12-07T13:05`. The page sanitizes what the picker sends, as upstream's picker relies on too.

use crate::page_dialog::DateInputKind;
use jiff::tz::TimeZone;

/// A day of the proleptic Gregorian calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CivilDate {
    pub year: i32,
    /// 1 to 12.
    pub month: u32,
    /// 1 to 31.
    pub day: u32,
}

/// A time of day, with the precision the value had (`13:05` stays without seconds).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeOfDay {
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub millisecond: u32,
    pub precision: TimePrecision,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum TimePrecision {
    Minutes,
    Seconds,
    Milliseconds,
}

impl CivilDate {
    /// The calendar day of `unix_secs` in `tz`.
    pub fn from_unix(unix_secs: u64, tz: &TimeZone) -> Self {
        Self::from_days_since_epoch(crate::history::day_index(unix_secs, tz))
    }

    pub fn new(year: i32, month: u32, day: u32) -> Option<Self> {
        ((1..=12).contains(&month) && day >= 1 && day <= days_in_month(year, month)).then_some(Self {
            year,
            month,
            day,
        })
    }

    /// Days since 1970-01-01 (Howard Hinnant's `days_from_civil`).
    pub fn days_since_epoch(self) -> i64 {
        let y = i64::from(self.year) - i64::from(self.month <= 2);
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let m = i64::from(self.month);
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(self.day) - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }

    pub fn from_days_since_epoch(days: i64) -> Self {
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        let year = (yoe + era * 400 + i64::from(month <= 2)) as i32;
        Self { year, month, day }
    }

    /// 0 for Monday through 6 for Sunday.
    pub fn weekday_from_monday(self) -> u32 {
        // 1970-01-01 was a Thursday (3).
        (self.days_since_epoch() + 3).rem_euclid(7) as u32
    }

    pub fn add_days(self, days: i64) -> Self {
        Self::from_days_since_epoch(self.days_since_epoch() + days)
    }

    /// The same day `months` later, or the month's last day when it is shorter.
    pub fn add_months(self, months: i32) -> Self {
        let index = self.year * 12 + self.month as i32 - 1 + months;
        let year = index.div_euclid(12);
        let month = index.rem_euclid(12) as u32 + 1;
        Self {
            year,
            month,
            day: self.day.min(days_in_month(year, month)),
        }
    }

    /// The ISO 8601 week this day is in: `(week-based year, week)`.
    pub fn iso_week(self) -> (i32, u32) {
        let thursday = self.add_days(3 - i64::from(self.weekday_from_monday()));
        let first = CivilDate {
            year: thursday.year,
            month: 1,
            day: 1,
        };
        let week = ((thursday.days_since_epoch() - first.days_since_epoch()) / 7 + 1) as u32;
        (thursday.year, week)
    }

    /// The Monday of ISO week `week` of `year`.
    pub fn from_iso_week(year: i32, week: u32) -> Option<Self> {
        if week == 0 || week > iso_weeks_in_year(year) {
            return None;
        }
        // The first ISO week holds January 4th.
        let january_fourth = CivilDate { year, month: 1, day: 4 };
        Some(january_fourth.add_days(-i64::from(january_fourth.weekday_from_monday()) + i64::from(week - 1) * 7))
    }
}

pub fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// 52 or 53.
pub fn iso_weeks_in_year(year: i32) -> u32 {
    CivilDate {
        year,
        month: 12,
        day: 28,
    }
    .iso_week()
    .1
}

pub const MONTH_NAMES: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// Weekday initials from Sunday, as an English calendar shows them.
pub const WEEKDAY_SHORT_FROM_SUNDAY: [&str; 7] = ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"];

/// What a picker for `kind` holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PickerValue {
    pub date: Option<CivilDate>,
    pub time: Option<TimeOfDay>,
}

impl DateInputKind {
    pub const fn picks_date(self) -> bool {
        !matches!(self, Self::Time)
    }

    pub const fn picks_time(self) -> bool {
        matches!(self, Self::Time | Self::DateTimeLocal)
    }

    /// Weeks start on Monday for week inputs (ISO weeks), on Sunday otherwise (the UI is English, US).
    pub const fn first_weekday_is_monday(self) -> bool {
        matches!(self, Self::Week)
    }
}

/// Reads an input's value (anything that does not parse is left out).
pub fn parse_value(kind: DateInputKind, value: &str) -> PickerValue {
    let value = value.trim();
    match kind {
        DateInputKind::Date => PickerValue {
            date: parse_date(value),
            time: None,
        },
        DateInputKind::Month => PickerValue {
            date: parse_month(value),
            time: None,
        },
        DateInputKind::Week => PickerValue {
            date: parse_week(value),
            time: None,
        },
        DateInputKind::Time => PickerValue {
            date: None,
            time: parse_time(value),
        },
        DateInputKind::DateTimeLocal => {
            let (date, time) = value.split_once(['T', ' ']).unwrap_or((value, ""));
            PickerValue {
                date: parse_date(date),
                time: parse_time(time),
            }
        }
    }
}

/// Writes a picker's value in the input's format. A date-and-time input with no time picked gets midnight.
pub fn format_value(kind: DateInputKind, value: PickerValue) -> Option<String> {
    let date = value.date;
    let time = value.time;
    Some(match kind {
        DateInputKind::Date => format_date(date?),
        DateInputKind::Month => {
            let date = date?;
            format!("{:04}-{:02}", date.year, date.month)
        }
        DateInputKind::Week => {
            let (year, week) = date?.iso_week();
            format!("{year:04}-W{week:02}")
        }
        DateInputKind::Time => format_time(time?),
        DateInputKind::DateTimeLocal => {
            let time = time.unwrap_or(TimeOfDay {
                hour: 0,
                minute: 0,
                second: 0,
                millisecond: 0,
                precision: TimePrecision::Minutes,
            });
            format!("{}T{}", format_date(date?), format_time(time))
        }
    })
}

fn format_date(date: CivilDate) -> String {
    format!("{:04}-{:02}-{:02}", date.year, date.month, date.day)
}

fn format_time(time: TimeOfDay) -> String {
    match time.precision {
        TimePrecision::Minutes => format!("{:02}:{:02}", time.hour, time.minute),
        TimePrecision::Seconds => format!("{:02}:{:02}:{:02}", time.hour, time.minute, time.second),
        TimePrecision::Milliseconds => format!(
            "{:02}:{:02}:{:02}.{:03}",
            time.hour, time.minute, time.second, time.millisecond
        ),
    }
}

fn number<T: std::str::FromStr>(text: &str, digits: std::ops::RangeInclusive<usize>) -> Option<T> {
    (digits.contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

pub fn parse_date(text: &str) -> Option<CivilDate> {
    let mut parts = text.splitn(3, '-');
    let year = number(parts.next()?, 4..=6)?;
    let month = number(parts.next()?, 2..=2)?;
    let day = number(parts.next()?, 2..=2)?;
    CivilDate::new(year, month, day)
}

fn parse_month(text: &str) -> Option<CivilDate> {
    let (year, month) = text.split_once('-')?;
    CivilDate::new(number(year, 4..=6)?, number(month, 2..=2)?, 1)
}

fn parse_week(text: &str) -> Option<CivilDate> {
    let (year, week) = text.split_once("-W")?;
    CivilDate::from_iso_week(number(year, 4..=6)?, number(week, 2..=2)?)
}

pub fn parse_time(text: &str) -> Option<TimeOfDay> {
    let mut parts = text.splitn(3, ':');
    let hour: u32 = number(parts.next()?, 2..=2)?;
    let minute: u32 = number(parts.next()?, 2..=2)?;
    let (second, millisecond, precision) = match parts.next() {
        None => (0, 0, TimePrecision::Minutes),
        Some(rest) => match rest.split_once('.') {
            None => (number(rest, 2..=2)?, 0, TimePrecision::Seconds),
            Some((second, fraction)) => {
                let digits: u32 = number(fraction, 1..=3)?;
                let millisecond = digits * 10u32.pow(3 - fraction.len() as u32);
                (number(second, 2..=2)?, millisecond, TimePrecision::Milliseconds)
            }
        },
    };
    (hour < 24 && minute < 60 && second < 60).then_some(TimeOfDay {
        hour,
        minute,
        second,
        millisecond,
        precision,
    })
}

/// One cell of a month shown as weeks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DayCell {
    pub date: CivilDate,
    /// Part of the month shown (not a neighbour's day filling the first or last week).
    pub in_month: bool,
}

/// The month of `year`/`month` as six weeks of seven days, from Monday or Sunday.
pub fn month_grid(year: i32, month: u32, monday_first: bool) -> Vec<DayCell> {
    let first = CivilDate { year, month, day: 1 };
    let weekday = first.weekday_from_monday();
    let lead = if monday_first { weekday } else { (weekday + 1) % 7 };
    let start = first.add_days(-i64::from(lead));
    (0..42)
        .map(|i| {
            let date = start.add_days(i);
            DayCell {
                date,
                in_month: date.month == month && date.year == year,
            }
        })
        .collect()
}

/// The limits of an input as dates: what `min` and `max` allow.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DateLimits {
    pub min: Option<CivilDate>,
    pub max: Option<CivilDate>,
}

impl DateLimits {
    pub fn parse(kind: DateInputKind, min: &str, max: &str) -> Self {
        let date = |text: &str| parse_value(kind, text).date;
        let max_date = date(max).map(|max| match kind {
            // The whole last month or week counts.
            DateInputKind::Month => CivilDate {
                day: days_in_month(max.year, max.month),
                ..max
            },
            DateInputKind::Week => max.add_days(6),
            _ => max,
        });
        Self {
            min: date(min),
            max: max_date,
        }
    }

    pub fn allows(self, date: CivilDate) -> bool {
        self.min.is_none_or(|min| date >= min) && self.max.is_none_or(|max| date <= max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(year: i32, month: u32, day: u32) -> CivilDate {
        CivilDate::new(year, month, day).unwrap()
    }

    #[test]
    fn the_day_is_the_one_in_the_time_zone() {
        // 23:30 on December 31, 2026 in UTC.
        let at = 1_798_759_800;
        assert_eq!(CivilDate::from_unix(at, &TimeZone::UTC), d(2026, 12, 31));
        let berlin = TimeZone::get("Europe/Berlin").unwrap();
        assert_eq!(CivilDate::from_unix(at, &berlin), d(2027, 1, 1));
    }

    #[test]
    fn days_round_trip_and_weekdays_are_right() {
        assert_eq!(d(1970, 1, 1).days_since_epoch(), 0);
        assert_eq!(
            CivilDate::from_days_since_epoch(d(2026, 12, 7).days_since_epoch()),
            d(2026, 12, 7)
        );
        assert_eq!(d(2026, 12, 7).weekday_from_monday(), 0, "2026-12-07 is a Monday");
        assert_eq!(d(2000, 2, 29).add_days(1), d(2000, 3, 1));
        assert_eq!(d(2026, 1, 31).add_months(1), d(2026, 2, 28));
        assert_eq!(d(2026, 1, 15).add_months(-1), d(2025, 12, 15));
    }

    #[test]
    fn iso_weeks_match_the_standard() {
        assert_eq!(d(2026, 1, 1).iso_week(), (2026, 1));
        assert_eq!(d(2027, 1, 1).iso_week(), (2026, 53));
        assert_eq!(d(2024, 12, 30).iso_week(), (2025, 1));
        assert_eq!(iso_weeks_in_year(2026), 53);
        assert_eq!(CivilDate::from_iso_week(2026, 1), Some(d(2025, 12, 29)));
        assert_eq!(CivilDate::from_iso_week(2025, 53), None);
    }

    #[test]
    fn values_read_and_write_in_each_format() {
        let date = parse_value(DateInputKind::Date, "2026-12-07");
        assert_eq!(format_value(DateInputKind::Date, date).unwrap(), "2026-12-07");
        let month = parse_value(DateInputKind::Month, "2026-02");
        assert_eq!(format_value(DateInputKind::Month, month).unwrap(), "2026-02");
        let week = parse_value(DateInputKind::Week, "2026-W53");
        assert_eq!(format_value(DateInputKind::Week, week).unwrap(), "2026-W53");
        let time = parse_value(DateInputKind::Time, "13:05:09.25");
        assert_eq!(format_value(DateInputKind::Time, time).unwrap(), "13:05:09.250");
        let both = parse_value(DateInputKind::DateTimeLocal, "2026-12-07T08:30");
        assert_eq!(
            format_value(DateInputKind::DateTimeLocal, both).unwrap(),
            "2026-12-07T08:30"
        );
        assert_eq!(parse_value(DateInputKind::Date, "2026-02-30").date, None);
        assert_eq!(parse_value(DateInputKind::Time, "24:00").time, None);
        let only_date = PickerValue {
            date: Some(d(2026, 1, 2)),
            time: None,
        };
        assert_eq!(
            format_value(DateInputKind::DateTimeLocal, only_date).unwrap(),
            "2026-01-02T00:00"
        );
    }

    #[test]
    fn a_month_grid_starts_on_the_week_day_asked() {
        let sunday_first = month_grid(2026, 12, false);
        assert_eq!(sunday_first[0].date, d(2026, 11, 29));
        assert!(!sunday_first[0].in_month);
        assert_eq!(sunday_first[2].date, d(2026, 12, 1));
        let monday_first = month_grid(2026, 12, true);
        assert_eq!(monday_first[0].date, d(2026, 11, 30));
        assert_eq!(monday_first.len(), 42);
    }

    #[test]
    fn limits_cover_whole_months_and_weeks() {
        let limits = DateLimits::parse(DateInputKind::Date, "2026-12-01", "2026-12-24");
        assert!(limits.allows(d(2026, 12, 24)));
        assert!(!limits.allows(d(2026, 12, 25)));
        let months = DateLimits::parse(DateInputKind::Month, "", "2026-02");
        assert!(months.allows(d(2026, 2, 28)));
        assert!(!months.allows(d(2026, 3, 1)));
        assert!(DateLimits::default().allows(d(1, 1, 1)));
    }
}
