// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The address bar learns which actions you use (Zen's `ZenUBResultsLearner`). Every action the bar showed while you
//! typed counts as seen; when you pick a result, the action you picked (if any) gains a point, up to
//! [`PRIORITIZE_MAX`], and each other action seen loses one, down to [`DEPRIORITIZE_MAX`]. An action with points comes
//! first, as the result Enter runs; one with fewer than none sinks that many places. Kept in
//! `<profile>/address-bar-learner.json` (Zen keeps it in the `zen.urlbar.suggestions-learner` preference).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const PRIORITIZE_MAX: i32 = 5;
pub const DEPRIORITIZE_MAX: i32 = -5;

/// Action id (the address bar result's id, `action:<entry>`) → score.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct ResultsLearner(pub BTreeMap<String, i32>);

impl ResultsLearner {
    /// Records a finished address bar session: `used` is the action picked, if the picked result was one.
    pub fn record(&mut self, used: Option<&str>, seen: &[String]) {
        if let Some(used) = used {
            let score = self.0.entry(used.to_string()).or_insert(0);
            *score = (*score + 1).min(PRIORITIZE_MAX);
        }
        for id in seen {
            if Some(id.as_str()) == used {
                continue;
            }
            match self.0.get(id).copied() {
                None => {
                    self.0.insert(id.clone(), -1);
                }
                Some(score) => {
                    let next = (score - 1).max(DEPRIORITIZE_MAX);
                    // A neutral score is the same as none: drop it.
                    if next == 0 {
                        self.0.remove(id);
                    } else {
                        self.0.insert(id.clone(), next);
                    }
                }
            }
        }
    }

    pub fn score(&self, id: &str) -> i32 {
        self.0.get(id).copied().unwrap_or(0)
    }

    /// The action comes first: the user picks it.
    pub fn prioritized(&self, id: &str) -> bool {
        self.score(id) > 0
    }

    /// How many places a disliked action sinks (Zen's `getDeprioritizeIndex`).
    pub fn sink(&self, id: &str) -> i32 {
        (-self.score(id)).max(0)
    }
}

pub fn learner_profile_path() -> Option<PathBuf> {
    crate::profiles::active_profile_file("address-bar-learner.json")
}

pub fn load_learner(path: &Path) -> ResultsLearner {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn save_learner(path: &Path, learner: &ResultsLearner) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(learner).map_err(std::io::Error::other)?)?;
    std::fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_rise_and_ignored_actions_sink_within_bounds() {
        let mut learner = ResultsLearner::default();
        let seen = vec!["action:a".to_string(), "action:b".to_string()];
        learner.record(Some("action:a"), &seen);
        assert_eq!((learner.score("action:a"), learner.score("action:b")), (1, -1));
        for _ in 0..10 {
            learner.record(Some("action:a"), &seen);
        }
        assert_eq!(
            (learner.score("action:a"), learner.score("action:b")),
            (PRIORITIZE_MAX, DEPRIORITIZE_MAX)
        );
        assert!(learner.prioritized("action:a"));
        assert_eq!(learner.sink("action:b"), 5);
        // A pick that is no action still counts the actions seen as passed over; back at neutral they are forgotten.
        let mut neutral = ResultsLearner::default();
        neutral.record(Some("action:c"), &["action:c".to_string()]);
        neutral.record(None, &["action:c".to_string()]);
        assert!(neutral.0.is_empty());
    }
}
