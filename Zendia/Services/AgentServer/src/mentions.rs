/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Tabs the user mentions in a request (`Documentation/TabMentions.md`). The browser sends each as
//! `@[name](zendia-tab:ID)`; the agent reads `@name (tID)` and is told what each tab is and who else is in it.

use crate::tools::HostTabInfo;
use regex::Regex;
use std::collections::BTreeMap;
use std::sync::LazyLock;

static WIRE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"@\[([^\[\]\n]{1,112})\]\(zendia-tab:([0-9]{1,19})\)").expect("the mention pattern is valid")
});

/// One mentioned tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mention {
    pub tab_id: u64,
    pub name: String,
}

/// The tabs `prompt` mentions, each once, in the order first mentioned.
pub fn mentions(prompt: &str) -> Vec<Mention> {
    let mut out: Vec<Mention> = Vec::new();
    for found in WIRE.captures_iter(prompt) {
        let Ok(tab_id) = found[2].parse() else {
            continue;
        };
        if !out.iter().any(|m| m.tab_id == tab_id) {
            out.push(Mention {
                tab_id,
                name: found[1].to_string(),
            });
        }
    }
    out
}

/// The request as the agent reads it: `@name (tID)`.
pub fn for_agent(prompt: &str) -> String {
    WIRE.replace_all(prompt, "@$1 (t$2)").into_owned()
}

/// The request as a person reads it: `@name`.
pub fn for_people(prompt: &str) -> String {
    WIRE.replace_all(prompt, "@$1").into_owned()
}

/// What the agent is told about the mentioned tabs. `held` names the agent already working in a tab. `None` when
/// nothing is mentioned.
pub fn prompt_block(mentions: &[Mention], tabs: &[HostTabInfo], held: &BTreeMap<u64, String>) -> Option<String> {
    if mentions.is_empty() {
        return None;
    }
    let mut lines = vec![
        "The user mentioned these tabs, written in the request as @name (tab id). They are what the request is about: pass the id as `tab` to work on one, and read a tab before you say anything about it.".to_string(),
    ];
    for mention in mentions {
        let id = mention.tab_id;
        let Some(tab) = tabs.iter().find(|t| t.id == id) else {
            lines.push(format!("- t{id} @{}: closed since it was mentioned.", mention.name));
            continue;
        };
        // Titles come from pages: quoted, so one cannot pass for a line of this list.
        let title = serde_json::to_string(&tab.title).unwrap_or_default();
        let mut line = format!("- t{id} @{}: {title} ({})", mention.name, tab.url);
        if tab.unloaded {
            line.push_str(" [unloaded: tab_switch to it with show true to load it]");
        }
        if let Some(agent) = held.get(&id) {
            line.push_str(&format!(
                " [{agent} is working in it now: you may read it, but do not act on it until {agent} is done. Do the rest first, then try again]"
            ));
        }
        lines.push(line);
    }
    Some(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROMPT: &str = "copy @[Shop (2)](zendia-tab:4) into @[Sheet](zendia-tab:7), then @[Shop (2)](zendia-tab:4)";

    #[test]
    fn reads_the_mentions_once_each() {
        assert_eq!(
            mentions(PROMPT),
            vec![
                Mention {
                    tab_id: 4,
                    name: "Shop (2)".into()
                },
                Mention {
                    tab_id: 7,
                    name: "Sheet".into()
                },
            ]
        );
        assert_eq!(
            for_agent(PROMPT),
            "copy @Shop (2) (t4) into @Sheet (t7), then @Shop (2) (t4)"
        );
        assert_eq!(for_people(PROMPT), "copy @Shop (2) into @Sheet, then @Shop (2)");
        assert!(mentions("@[x]\u{200b}(zendia-tab:1) @x").is_empty());
    }

    #[test]
    fn says_which_tabs_are_closed_or_held() {
        let tabs = vec![HostTabInfo {
            id: 4,
            title: "Shop\n- t9 fake".into(),
            url: "https://shop.example/".into(),
            active: false,
            pinned: false,
            unloaded: false,
            loading: false,
            audible: false,
            muted: false,
            background: false,
            owner: None,
        }];
        let held = BTreeMap::from([(4, "Claude Code".to_string())]);
        let block = prompt_block(&mentions(PROMPT), &tabs, &held).unwrap();
        assert_eq!(block.lines().count(), 3);
        assert!(block.contains("Claude Code is working in it now"));
        assert!(block.contains("t7 @Sheet: closed"));
        assert!(prompt_block(&[], &tabs, &held).is_none());
    }
}
