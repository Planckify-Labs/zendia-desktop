/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Work-list continuation loop policy (`decide_next`, `round_budget`).
//!
//! Ported from `ZendiaAgentLoop.sys.mjs`.

use crate::work::WorkList;

pub const NEXT_TURN_MS: u64 = 1500;
pub const DEFAULT_STALLS: usize = 3;
const ROUNDS_PER_ITEM: usize = 2;
const EXTRA_ROUNDS: usize = 5;
const MAX_ROUNDS: usize = 400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopAction {
    Continue,
    Wait,
    Stop,
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoopDecision {
    pub action: LoopAction,
    pub reason: String,
}

#[derive(Clone, Debug)]
pub struct TurnOutcome {
    pub error: Option<String>,
    pub by_user: bool,
    pub stopped_by_user: bool,
    pub discarded: bool,
    pub captcha_holds: bool,
    pub max_stalls: usize,
}

pub fn round_budget(work: &WorkList) -> usize {
    MAX_ROUNDS.min(
        work.items
            .len()
            .saturating_mul(ROUNDS_PER_ITEM)
            .saturating_add(EXTRA_ROUNDS),
    )
}

pub fn decide_next(work: Option<&mut WorkList>, turn: &TurnOutcome) -> LoopDecision {
    let Some(work) = work else {
        return LoopDecision {
            action: LoopAction::Wait,
            reason: "no work list".to_string(),
        };
    };
    if turn.discarded || turn.stopped_by_user {
        return LoopDecision {
            action: LoopAction::Stop,
            reason: "stopped by the user".to_string(),
        };
    }
    if let Some(ref err) = turn.error {
        return LoopDecision {
            action: LoopAction::Stop,
            reason: format!("the turn failed: {err}"),
        };
    }
    if turn.by_user {
        work.rounds = 0;
        work.stalls = 0;
        if !work.touched {
            return LoopDecision {
                action: LoopAction::Wait,
                reason: "the user asked something else".to_string(),
            };
        }
    }
    if turn.captcha_holds {
        return LoopDecision {
            action: LoopAction::Wait,
            reason: "a challenge holds the tab up".to_string(),
        };
    }
    let progress_count = (work.final_count() + work.blocked().len()) as isize;
    if progress_count > work.last_final {
        work.stalls = 0;
    } else {
        work.stalls += 1;
    }
    work.last_final = progress_count;
    work.rounds += 1;
    if work.complete() {
        return LoopDecision {
            action: LoopAction::Done,
            reason: "every item is finished".to_string(),
        };
    }
    if work.pending().is_empty() {
        return LoopDecision {
            action: LoopAction::Wait,
            reason: "the rest waits on the user".to_string(),
        };
    }
    let max_stalls = turn.max_stalls.max(1);
    if work.stalls >= max_stalls {
        return LoopDecision {
            action: LoopAction::Stop,
            reason: format!("no item was finished in {} turns in a row", work.stalls),
        };
    }
    let budget = round_budget(work);
    if work.rounds > budget {
        return LoopDecision {
            action: LoopAction::Stop,
            reason: format!("the list used its {budget} turns"),
        };
    }
    LoopDecision {
        action: LoopAction::Continue,
        reason: "items are pending".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn stalls_and_captcha_wait_match_fork_rules() {
        let mut work = WorkList::new("Test", &json!(["a", "b"]), "", "do both").unwrap();
        let outcome = TurnOutcome {
            error: None,
            by_user: true,
            stopped_by_user: false,
            discarded: false,
            captcha_holds: false,
            max_stalls: DEFAULT_STALLS,
        };
        // First turn that created the list counts as progress (last_final = -1 -> 0).
        assert_eq!(decide_next(Some(&mut work), &outcome).action, LoopAction::Continue);
        assert_eq!(work.stalls, 0);

        // Next 3 turns with no progress trigger Stop.
        let cont = TurnOutcome {
            by_user: false,
            ..outcome.clone()
        };
        assert_eq!(decide_next(Some(&mut work), &cont).action, LoopAction::Continue);
        assert_eq!(decide_next(Some(&mut work), &cont).action, LoopAction::Continue);
        assert_eq!(decide_next(Some(&mut work), &cont).action, LoopAction::Stop);

        // Challenge holds -> Wait without consuming stalls or round budget.
        work.stalls = 0;
        let rounds_before = work.rounds;
        let cap = TurnOutcome {
            captcha_holds: true,
            ..cont.clone()
        };
        assert_eq!(decide_next(Some(&mut work), &cap).action, LoopAction::Wait);
        assert_eq!(work.stalls, 0);
        assert_eq!(work.rounds, rounds_before);

        // Marking an item blocked counts as progress and resets stall count.
        work.stalls = 2;
        work.update("w1", "blocked", "needs sign-in").unwrap();
        assert_eq!(decide_next(Some(&mut work), &cont).action, LoopAction::Continue);
        assert_eq!(work.stalls, 0);
    }
}
