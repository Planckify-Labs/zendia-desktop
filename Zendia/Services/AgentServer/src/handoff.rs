/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Human-in-the-loop CAPTCHA handoff: detects when a main-agent turn ends while a CAPTCHA holds up its tab,
//! waits for the user to solve or clear it, and resumes the agent with `carry_on_prompt` / `continue_prompt`.
//!
//! Ported from `ZendiaAgentHandoff.sys.mjs`.

use std::collections::{BTreeMap, BTreeSet};

pub const GONE_SETTLE_MS: u64 = 2000;
pub const IDLE_SETTLE_MS: u64 = 3000;

/// Live CAPTCHA state snapshot for one tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabCaptchaState {
    pub state: String,
    pub how: Option<String>,
    pub has_detections: bool,
}

/// Whether `state` is one that holds up the tab until the user solves it (`ZendiaCaptcha.holdsUp`).
pub fn holds_up(state: &str) -> bool {
    matches!(state, "open" | "unchecked" | "failed" | "shown" | "checking")
}

/// Whether the tab is clear of any CAPTCHA.
pub fn cleared_state(state: &str, has_detections: bool) -> bool {
    if state == "solved" {
        return true;
    }
    state == "none" && !has_detections
}

/// Builds the prompt that resumes the main agent once the user has cleared the CAPTCHA.
pub fn carry_on_prompt(title: &str, url: &str, request: &str, how: &str) -> String {
    [
        format!(
            "The browser's CAPTCHA assistant reports back: the CAPTCHA that stopped you on the tab \"{title}\" ({url}) is cleared now: {how}."
        ),
        format!("The request you were working on, in the user's words: \"{request}\""),
        "Observe the tab again and carry on with that request from where the CAPTCHA stopped you, by the same rules as before. If it is already done, say so in one sentence and do nothing more. Should a CAPTCHA stop you again, say so in one sentence and end your turn: the assistant shows it to the user and reports back once it is cleared.".to_string(),
    ]
    .join("\n\n")
}

/// Tracks per-tab CAPTCHA state and which tabs are waiting on the user to clear a CAPTCHA so their agent can resume.
#[derive(Default)]
pub struct HandoffTracker {
    pub states: BTreeMap<u64, TabCaptchaState>,
    pub held: BTreeSet<u64>,
    pub cleared: BTreeSet<u64>,
    pub pending_generation: BTreeMap<u64, u64>,
}

impl HandoffTracker {
    pub fn captcha_holds(&self, tab_id: u64) -> bool {
        self.states
            .get(&tab_id)
            .is_some_and(|s| holds_up(&s.state) || !cleared_state(&s.state, s.has_detections))
    }

    #[cfg(test)]
    pub fn is_held(&self, tab_id: u64) -> bool {
        self.held.contains(&tab_id)
    }

    /// Updates a tab's CAPTCHA state. Returns `Some(wait_ms)` if a gone-settle timer should fire before marking cleared,
    /// or `Some(0)` if the tab is immediately solved/cleared and eligible for carry-on.
    pub fn on_captcha_state(
        &mut self,
        tab_id: u64,
        state: Option<String>,
        how: Option<String>,
        has_detections: bool,
    ) -> Option<u64> {
        let st = state.unwrap_or_else(|| "none".to_string());
        let entry = TabCaptchaState {
            state: st.clone(),
            how,
            has_detections,
        };
        self.states.insert(tab_id, entry);
        let generation = self.pending_generation.entry(tab_id).or_insert(0);
        *generation = generation.wrapping_add(1);

        if st == "solved" {
            self.cleared.insert(tab_id);
            Some(0)
        } else if cleared_state(&st, has_detections) {
            Some(GONE_SETTLE_MS)
        } else {
            self.cleared.remove(&tab_id);
            None
        }
    }

    pub fn generation(&self, tab_id: u64) -> u64 {
        self.pending_generation.get(&tab_id).copied().unwrap_or(0)
    }

    pub fn confirm_gone_if_current(&mut self, tab_id: u64, expected_gen: u64) -> bool {
        if self.generation(tab_id) != expected_gen {
            return false;
        }
        let still_cleared = self
            .states
            .get(&tab_id)
            .is_some_and(|s| cleared_state(&s.state, s.has_detections));
        if still_cleared {
            self.cleared.insert(tab_id);
            true
        } else {
            false
        }
    }

    pub fn on_turn_started(&mut self, tabs: &[u64]) {
        for &tab in tabs {
            self.held.remove(&tab);
        }
    }

    pub fn on_turn_ended(&mut self, primary_tab: Option<u64>) {
        if let Some(tab_id) = primary_tab
            && let Some(last) = self.states.get(&tab_id)
            && (holds_up(&last.state) || !cleared_state(&last.state, last.has_detections))
        {
            self.held.insert(tab_id);
            self.cleared.remove(&tab_id);
        }
    }

    pub fn ready_for_carry_on(&self, tab_id: u64) -> bool {
        self.held.contains(&tab_id) && self.cleared.contains(&tab_id)
    }

    pub fn take_carry_on_how(&mut self, tab_id: u64) -> String {
        self.held.remove(&tab_id);
        self.cleared.remove(&tab_id);
        let last = self.states.get(&tab_id);
        if let Some(how) = last.and_then(|s| s.how.clone()).filter(|h| !h.is_empty()) {
            return how;
        }
        if last.is_some_and(|s| s.state == "solved") {
            "it passed".to_string()
        } else {
            "it is gone from the page".to_string()
        }
    }

    pub fn on_tab_closed(&mut self, tab_id: u64) {
        self.states.remove(&tab_id);
        self.held.remove(&tab_id);
        self.cleared.remove(&tab_id);
        self.pending_generation.remove(&tab_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_holds_on_captcha_and_clears_when_solved() {
        let mut h = HandoffTracker::default();
        h.on_captcha_state(5, Some("open".to_string()), None, true);
        assert!(h.captcha_holds(5));
        h.on_turn_ended(Some(5));
        assert!(h.is_held(5));
        assert!(!h.ready_for_carry_on(5));

        let delay = h.on_captcha_state(
            5,
            Some("solved".to_string()),
            Some("checkbox ticked".to_string()),
            false,
        );
        assert_eq!(delay, Some(0));
        assert!(h.ready_for_carry_on(5));
        assert_eq!(h.take_carry_on_how(5), "checkbox ticked");
        assert!(!h.is_held(5));
    }
}
