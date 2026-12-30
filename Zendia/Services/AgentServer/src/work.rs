/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Structured work list for multi-item requests (`work_plan`, `work_update`).
//!
//! Ported from `ZendiaAgentWork.sys.mjs`.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const WORK_TOOLS: &[&str] = &["work_plan", "work_update"];
pub const ITEM_STATES: &[&str] = &["pending", "done", "failed", "skipped", "blocked"];

const MAX_ITEMS: usize = 500;
const MAX_TITLE: usize = 200;
const MAX_RESULT: usize = 600;
const MAX_GOAL: usize = 400;
const LIST_IN_FULL: usize = 40;
const SHOW_NEXT: usize = 10;
const SHOW_DONE: usize = 5;

pub const WORK_INSTRUCTIONS: &str = r#"Work lists, for requests that ask for many of something:
- When the request asks for several of something (a number of accounts, items to research, applications across sites, every entry of a list), call work_plan first with one item per unit of work, then work through the items one at a time. For "apply to 10 jobs on at least 5 platforms", that is 10 items with the platform as each one's group, at least 5 groups.
- After each item, read the page for its result and call work_update before you take the next. After a submit, the result can show above or below where you are: read the outline or the whole page before you decide it did not work. Mark done only with what the page showed in this turn.
- Do as many items as you can in a turn. Do not stop to ask the user whether to go on: the browser starts your next turn with the list until every item is done, failed or waits on the user. Mark an item blocked, with what they must do, only for what only the user can do (a login the user must do themselves, a secret they did not give you, a payment they must make, a code sent to them), and go on with the other items."#;

fn clean(value: &str, max: usize) -> String {
    let mut out = String::new();
    let mut in_ws = false;
    for ch in value.chars() {
        if ch.is_whitespace() {
            if !out.is_empty() && !in_ws {
                out.push(' ');
                in_ws = true;
            }
        } else {
            out.push(ch);
            in_ws = false;
        }
    }
    let trimmed = out.trim();
    trimmed.chars().take(max).collect()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkItem {
    pub id: String,
    pub title: String,
    pub group: String,
    pub status: String,
    pub result: String,
}

#[derive(Clone, Debug)]
pub struct WorkList {
    pub goal: String,
    pub done_when: String,
    pub request: String,
    pub items: Vec<WorkItem>,
    pub rounds: usize,
    pub stalls: usize,
    pub last_final: isize,
    pub touched: bool,
    pub paused: Option<String>,
}

impl WorkList {
    pub fn new(goal: &str, items: &Value, done_when: &str, request: &str) -> Result<Self, String> {
        let mut list = Self {
            goal: clean(goal, MAX_GOAL),
            done_when: clean(done_when, MAX_RESULT),
            request: clean(request, 2000),
            items: Vec::new(),
            rounds: 0,
            stalls: 0,
            last_final: -1,
            touched: true,
            paused: None,
        };
        list.add(items)?;
        if list.items.is_empty() {
            return Err("work_plan needs items: one for each unit of work.".to_string());
        }
        Ok(list)
    }

    pub fn add(&mut self, items: &Value) -> Result<Vec<WorkItem>, String> {
        let Some(arr) = items.as_array() else {
            return Err("items must be an array of item titles.".to_string());
        };
        let mut added = Vec::new();
        for item in arr {
            if self.items.len() >= MAX_ITEMS {
                return Err(format!("A work list holds at most {MAX_ITEMS} items."));
            }
            let (raw_title, raw_group) = if let Some(obj) = item.as_object() {
                (
                    obj.get("title").and_then(Value::as_str).unwrap_or(""),
                    obj.get("group").and_then(Value::as_str).unwrap_or(""),
                )
            } else {
                (item.as_str().unwrap_or(""), "")
            };
            let title = clean(raw_title, MAX_TITLE);
            if title.is_empty() {
                continue;
            }
            let group = clean(raw_group, MAX_TITLE);
            let entry = WorkItem {
                id: format!("w{}", self.items.len() + 1),
                title,
                group,
                status: "pending".to_string(),
                result: String::new(),
            };
            self.items.push(entry.clone());
            added.push(entry);
        }
        self.touched = true;
        Ok(added)
    }

    pub fn update(&mut self, id: &str, status: &str, result: &str) -> Result<WorkItem, String> {
        let id = id.trim();
        let first_id = self.items.first().map(|i| i.id.clone()).unwrap_or_default();
        let last_id = self.items.last().map(|i| i.id.clone()).unwrap_or_default();
        let Some(item) = self.items.iter_mut().find(|entry| entry.id == id) else {
            return Err(format!("There is no item {id}. The items are {first_id} to {last_id}."));
        };
        let status = status.trim();
        if !ITEM_STATES.contains(&status) || status == "pending" {
            return Err("status must be done, failed, skipped or blocked.".to_string());
        }
        let result = clean(result, MAX_RESULT);
        if status != "skipped" && result.is_empty() {
            return Err(match status {
                "done" => {
                    "Say in result what the page showed that proves it done (a confirmation, an id, the saved entry)."
                }
                "blocked" => "Say in result what the user must do.",
                _ => "Say in result why it failed.",
            }
            .to_string());
        }
        item.status = status.to_string();
        item.result = result;
        let cloned = item.clone();
        self.touched = true;
        Ok(cloned)
    }

    pub fn count(&self, status: &str) -> usize {
        self.items.iter().filter(|i| i.status == status).count()
    }

    pub fn final_count(&self) -> usize {
        self.items
            .iter()
            .filter(|i| matches!(i.status.as_str(), "done" | "failed" | "skipped"))
            .count()
    }

    pub fn pending(&self) -> Vec<&WorkItem> {
        self.items.iter().filter(|i| i.status == "pending").collect()
    }

    pub fn blocked(&self) -> Vec<&WorkItem> {
        self.items.iter().filter(|i| i.status == "blocked").collect()
    }

    pub fn complete(&self) -> bool {
        self.final_count() == self.items.len()
    }

    pub fn progress(&self) -> String {
        let mut parts = vec![format!("{} of {} done", self.count("done"), self.items.len())];
        for status in ["failed", "skipped", "blocked"] {
            let n = self.count(status);
            if n > 0 {
                parts.push(format!("{n} {status}"));
            }
        }
        parts.join(", ")
    }

    fn line(item: &WorkItem) -> String {
        let group = if item.group.is_empty() {
            String::new()
        } else {
            format!(" [{}]", item.group)
        };
        let result = if item.result.is_empty() {
            String::new()
        } else {
            format!(": {}", item.result)
        };
        format!("- {} {}: {}{}{}", item.id, item.status, item.title, group, result)
    }

    pub fn text(&self) -> String {
        let done_when = if self.done_when.is_empty() {
            String::new()
        } else {
            format!(" An item is done when: {}.", self.done_when)
        };
        let head = format!("Work list for \"{}\": {}.{}", self.goal, self.progress(), done_when);
        if self.items.len() <= LIST_IN_FULL {
            let mut lines = vec![head];
            lines.extend(self.items.iter().map(Self::line));
            return lines.join("\n");
        }
        let mut lines = vec![head];
        let done: Vec<&WorkItem> = self
            .items
            .iter()
            .filter(|i| matches!(i.status.as_str(), "done" | "failed" | "skipped"))
            .collect();
        if !done.is_empty() {
            lines.push(format!("Last finished ({} in all):", done.len()));
            let start = done.len().saturating_sub(SHOW_DONE);
            lines.extend(done[start..].iter().map(|i| Self::line(i)));
        }
        let blocked = self.blocked();
        if !blocked.is_empty() {
            lines.push("Waiting on the user:".to_string());
            lines.extend(blocked.iter().map(|i| Self::line(i)));
        }
        let pending = self.pending();
        if !pending.is_empty() {
            lines.push(format!("Next ({} pending in all):", pending.len()));
            lines.extend(pending.iter().take(SHOW_NEXT).map(|i| Self::line(i)));
        }
        lines.join("\n")
    }

    pub fn reply(&self) -> String {
        let pending = self.pending();
        if let Some(next) = pending.first() {
            let group = if next.group.is_empty() {
                String::new()
            } else {
                format!(" [{}]", next.group)
            };
            return format!(
                "{}. Next: {} \"{}\"{}. Go on with it now; do not stop to ask the user whether to continue.",
                self.progress(),
                next.id,
                next.title,
                group
            );
        }
        if !self.blocked().is_empty() {
            return format!(
                "{}. Every other item is finished; the rest waits on the user. Tell them what to do for each and end your turn.",
                self.progress()
            );
        }
        format!(
            "{}. Every item is finished: answer the user with what was done, in a few sentences.",
            self.progress()
        )
    }

    /// Formats the work list as a `ui_table`-compatible JSON object for the UI panel.
    pub fn table_json(&self) -> Value {
        let title: String = format!("Work: {} ({})", self.goal, self.progress())
            .chars()
            .take(120)
            .collect();
        let rows: Vec<Value> = self
            .items
            .iter()
            .map(|item| {
                let label = if item.group.is_empty() {
                    item.title.clone()
                } else {
                    format!("{} [{}]", item.title, item.group)
                };
                json!({
                    "cells": [item.id, label, item.status, item.result],
                    "tab": null,
                    "url": null,
                })
            })
            .collect();
        json!({
            "kind": "table",
            "id": "work-list",
            "title": title,
            "columns": ["#", "Item", "Status", "Result"],
            "rows": rows,
            "note": "",
        })
    }
}

pub fn work_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "work_plan",
            "description": "Write down a request that asks for several of something as a work list, before you start: one item for each unit of work. \"Create 3 accounts\" is 3 items; \"research 78 content types on the feed\" is 78; \"apply to 10 jobs on at least 5 platforms\" is 10 items, each with the platform as its group, at least 5 groups. The browser shows the list to the user and keeps you working through it turn after turn until every item is done, failed or waits on the user. Call it again to replace the list, or with append true to add items you found.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "goal": {
                        "type": "string",
                        "description": "The request in a short sentence"
                    },
                    "items": {
                        "type": "array",
                        "description": "The items, in order: titles such as \"Account 1\", or {\"title\", \"group\"} with group naming the site or platform",
                        "items": {
                            "anyOf": [
                                { "type": "string" },
                                {
                                    "type": "object",
                                    "properties": {
                                        "title": { "type": "string" },
                                        "group": { "type": "string" }
                                    },
                                    "required": ["title"]
                                }
                            ]
                        }
                    },
                    "done_when": {
                        "type": "string",
                        "description": "What a page shows when an item is done, such as \"the success message with the account config\""
                    },
                    "append": {
                        "type": "boolean",
                        "description": "Add the items to the list instead of replacing it"
                    }
                },
                "required": ["items"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "work_update",
            "description": "Mark an item of the work list once you know how it ended, before you take the next one. done needs result: what the page showed that proves it (a confirmation, an id, the saved entry), read in this turn. failed says why; blocked says what the user must do (a login, a payment, a code sent to them) and the list goes on without it until they answer; skipped is for an item that turned out not to apply.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "The item's id, such as w2" },
                    "status": {
                        "type": "string",
                        "enum": ["done", "failed", "skipped", "blocked"]
                    },
                    "result": { "type": "string" }
                },
                "required": ["id", "status"],
                "additionalProperties": false
            }
        }),
    ]
}

pub fn continue_prompt(work: &WorkList) -> String {
    let mut parts = Vec::new();
    if !work.request.is_empty() {
        parts.push(format!(
            "The request you are working on, in the user's words: \"{}\"",
            work.request
        ));
    }
    parts.push(work.text());
    if let Some(next) = work.pending().first() {
        let group = if next.group.is_empty() {
            String::new()
        } else {
            format!(" [{}]", next.group)
        };
        parts.push(format!(
            "Carry on with the next pending item, {} \"{}\"{}, by the same rules as before: observe the tab first, as it may have changed. Read each item's result on the page and call work_update before you take the next, and do as many as you can in this turn. If an item cannot be done, mark it failed with why and move on. Should a challenge on the page stop you, say so in one sentence and end your turn: you are told to carry on once it is cleared.",
            next.id, next.title, group
        ));
    } else {
        parts.push("Every item is finished: answer the user with what was done, in a few sentences.".to_string());
    }
    parts.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_list_tracks_items_updates_and_prompts() {
        let mut work = WorkList::new(
            "Check 2 sites",
            &json!(["Site A", { "title": "Site B", "group": "news" }]),
            "headline read",
            "check both sites",
        )
        .unwrap();
        assert_eq!(work.items.len(), 2);
        assert!(work.update("w1", "done", "").is_err());
        work.update("w1", "done", "Read headline").unwrap();
        assert_eq!(work.progress(), "1 of 2 done");
        assert!(work.reply().contains("w2 \"Site B\" [news]"));
        assert!(continue_prompt(&work).contains("Carry on with the next pending item, w2"));
    }
}
