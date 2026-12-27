/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The page that dictation is done with takes a while to load, so whoever dictates now and then finds it loaded: soon
//! after the start, and all the time from then on. Nobody else pays for a page they don't use.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

/// Whoever has dictated within this time will do so again.
const USED_LATELY: Duration = Duration::from_secs(3 * 24 * 60 * 60);
/// The agent panel loads the page as well, for whoever may want to dictate now.
const WANTED_SINCE_PANEL: Duration = Duration::from_secs(60 * 60);
/// What a site hands out with its page expires. An old page looks ready and then can't connect.
const FRESH_FOR: Duration = Duration::from_secs(3 * 60 * 60);
/// There may be no network yet after the computer woke up. Each time it fails, the next try waits twice as long.
const TRY_AGAIN_AFTER: Duration = Duration::from_secs(50);
const MOST_DOUBLINGS: u32 = 6;
/// A site that wanted the user to sign in may not any more.
const SIGNED_OUT_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// What is kept from one start to the next, in `dictation.json` of the profile.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Remembered {
    pub used_at: Option<SystemTime>,
    /// Sites the user was not signed in to, and when.
    pub signed_out: HashMap<String, SystemTime>,
}

impl Remembered {
    fn path() -> Option<PathBuf> {
        zendia_browser_core::profiles::active_profile_file("dictation.json")
    }

    pub fn load() -> Self {
        let mut remembered: Self = Self::path()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        remembered
            .signed_out
            .retain(|_, at| age(Some(*at)).is_some_and(|age| age < SIGNED_OUT_FOR));
        remembered
    }

    pub fn save(&self) {
        let Some(path) = Self::path() else {
            return;
        };
        let save = || -> std::io::Result<()> {
            let new = path.with_extension("json.tmp");
            std::fs::write(&new, serde_json::to_vec(self).map_err(std::io::Error::other)?)?;
            std::fs::rename(new, &path)
        };
        if let Err(error) = save() {
            eprintln!("zendia: Unable to save when dictation was used: {error}");
        }
    }

    pub fn is_used_lately(&self) -> bool {
        age(self.used_at).is_some_and(|age| age < USED_LATELY)
    }
}

/// `None` for what never was. A clock that was set back makes it new, not old.
pub fn age(at: Option<SystemTime>) -> Option<Duration> {
    at.map(|at| at.elapsed().unwrap_or_default().saturating_mul(speed()))
}

/// Tests let the hours pass faster with `ZENDIA_DICTATION_UPKEEP_SPEED`.
pub fn speed() -> u32 {
    static SPEED: OnceLock<u32> = OnceLock::new();
    *SPEED.get_or_init(|| {
        std::env::var("ZENDIA_DICTATION_UPKEEP_SPEED")
            .ok()
            .and_then(|speed| speed.parse().ok())
            .unwrap_or(1)
            .max(1)
    })
}

/// How long ago things happened to the page, if they did.
#[derive(Clone, Copy, Debug, Default)]
pub struct PageAges {
    pub used: Option<Duration>,
    pub panel_opened: Option<Duration>,
    /// `None` if there is no page.
    pub loaded: Option<Duration>,
    /// And how often in a row.
    pub failed: Option<(Duration, u32)>,
    /// Whether the user wants pages loaded ahead at all.
    pub may_load: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Upkeep {
    Nothing,
    Load,
    LoadAgain,
    LetGo,
}

pub fn upkeep(ages: &PageAges) -> Upkeep {
    let is_used = ages.used.is_some_and(|age| age < USED_LATELY);
    let is_wanted = is_used || ages.panel_opened.is_some_and(|age| age < WANTED_SINCE_PANEL);
    let may_try = ages
        .failed
        .is_none_or(|(age, times)| age > TRY_AGAIN_AFTER * (1 << times.saturating_sub(1).min(MOST_DOUBLINGS)));
    match ages.loaded {
        None if is_used && ages.may_load && may_try => Upkeep::Load,
        None => Upkeep::Nothing,
        Some(_) if !is_wanted => Upkeep::LetGo,
        Some(age) if age > FRESH_FOR && ages.used.is_none_or(|used| used > Duration::from_secs(60)) => {
            if ages.may_load {
                Upkeep::LoadAgain
            } else {
                Upkeep::LetGo
            }
        }
        Some(_) => Upkeep::Nothing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn hours(hours: u64) -> Option<Duration> {
        Some(Duration::from_secs(hours * 60 * 60))
    }

    #[test]
    fn only_those_who_dictate_have_a_page_waiting() {
        assert_eq!(upkeep(&PageAges::default()), Upkeep::Nothing);
        let mut ages = PageAges {
            used: hours(20),
            may_load: true,
            ..Default::default()
        };
        assert_eq!(upkeep(&ages), Upkeep::Load);
        ages.loaded = hours(0);
        assert_eq!(upkeep(&ages), Upkeep::Nothing);
        ages.used = hours(100);
        assert_eq!(upkeep(&ages), Upkeep::LetGo);
        ages.loaded = None;
        assert_eq!(upkeep(&ages), Upkeep::Nothing);
    }

    #[test]
    fn the_panel_wants_a_page_for_a_while() {
        let mut ages = PageAges {
            panel_opened: hours(0),
            loaded: hours(0),
            ..Default::default()
        };
        assert_eq!(upkeep(&ages), Upkeep::Nothing);
        ages.panel_opened = hours(2);
        assert_eq!(upkeep(&ages), Upkeep::LetGo);
    }

    #[test]
    fn an_old_page_is_loaded_again_but_not_while_it_is_used() {
        let mut ages = PageAges {
            used: hours(5),
            loaded: hours(4),
            may_load: true,
            ..Default::default()
        };
        assert_eq!(upkeep(&ages), Upkeep::LoadAgain);
        ages.may_load = false;
        assert_eq!(upkeep(&ages), Upkeep::LetGo);
        ages.used = Some(Duration::from_secs(5));
        assert_eq!(upkeep(&ages), Upkeep::Nothing);
    }

    #[test]
    fn a_page_that_does_not_load_is_not_asked_for_all_the_time() {
        let mut ages = PageAges {
            used: hours(1),
            may_load: true,
            ..Default::default()
        };
        let mut at = |seconds, times| {
            ages.failed = Some((Duration::from_secs(seconds), times));
            upkeep(&ages)
        };
        assert_eq!(at(30, 1), Upkeep::Nothing);
        assert_eq!(at(60, 1), Upkeep::Load);
        assert_eq!(at(60, 2), Upkeep::Nothing);
        assert_eq!(at(120, 2), Upkeep::Load);
        assert_eq!(at(50 * 60, u32::MAX), Upkeep::Nothing);
        assert_eq!(at(60 * 60, u32::MAX), Upkeep::Load);
    }

    #[test]
    fn what_is_remembered_survives_a_start() {
        let remembered = Remembered {
            used_at: Some(SystemTime::now()),
            signed_out: HashMap::from([("gemini".to_string(), SystemTime::now())]),
        };
        assert!(remembered.is_used_lately());
        let bytes = serde_json::to_vec(&remembered).unwrap();
        assert_eq!(serde_json::from_slice::<Remembered>(&bytes).unwrap(), remembered);
        assert_eq!(
            serde_json::from_slice::<Remembered>(b"{}").unwrap(),
            Remembered::default()
        );
    }
}
