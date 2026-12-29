/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Challenge handoff prompt and helper predicates shared with the browser subagent module.
//!
//! Ported from `ZendiaAgentHandoff.sys.mjs`.

/// Builds the prompt that resumes the main agent once the user has cleared the challenge.
pub fn carry_on_prompt(title: &str, url: &str, request: &str, how: &str) -> String {
    [
        format!(
            "The browser reports back: the challenge that stopped you on the tab \"{title}\" ({url}) is cleared now: {how}."
        ),
        format!("The request you were working on, in the user's words: \"{request}\""),
        "Observe the tab again and carry on with that request from where the challenge stopped you, by the same rules as before. If it is already done, say so in one sentence and do nothing more. Should a challenge stop you again, say so in one sentence and end your turn: the browser shows it to the user and reports back once it is cleared.".to_string(),
    ]
    .join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn carry_on_prompt_formats_tab_request_and_reason() {
        let prompt = carry_on_prompt(
            "Checkout",
            "https://shop.example/checkout",
            "Finish placing the order",
            "checkbox ticked",
        );
        assert!(prompt.contains("\"Checkout\" (https://shop.example/checkout)"));
        assert!(prompt.contains("is cleared now: checkbox ticked."));
        assert!(prompt.contains("\"Finish placing the order\""));
        assert!(prompt.contains("Observe the tab again and carry on"));
    }
}
