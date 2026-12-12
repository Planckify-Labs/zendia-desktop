/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Declared UI as JSON, as plugins send it: `{"type": "column", "spacing": 8, "children": [...]}`, with nodes
//! `column`, `row`, `panel`, `text`, `icon`, `pill`, `chip`, `button`, `list_row`, `switch` and `toast`. An action is a
//! command name, or `{"command": name, "args": {...}}`; the caller decides what a name runs (`resolve`).

use crate::ui::{UiAction, UiNode, UiRole, UiTone};
use serde_json::Value;

fn text(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

fn optional_text(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_string)
}

fn number(value: &Value, key: &str, default: f32) -> f32 {
    value.get(key).and_then(Value::as_f64).map_or(default, |n| n as f32)
}

fn flag(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn role(value: &Value) -> UiRole {
    match value.get("role").and_then(Value::as_str).unwrap_or_default() {
        "muted" => UiRole::TextMuted,
        "accent" => UiRole::Accent,
        "danger" => UiRole::Danger,
        "warning" => UiRole::Warning,
        "success" => UiRole::Success,
        _ => UiRole::Text,
    }
}

fn tone(value: &Value) -> UiTone {
    match value.get("tone").and_then(Value::as_str).unwrap_or_default() {
        "accent" => UiTone::Accent,
        "success" => UiTone::Success,
        "warning" => UiTone::Warning,
        "danger" => UiTone::Danger,
        _ => UiTone::Neutral,
    }
}

/// The action of `value[key]`, which `resolve` turns from a name and arguments into a command, or refuses.
fn action(
    value: &Value,
    key: &str,
    resolve: &dyn Fn(&str, Vec<(String, String)>) -> Option<UiAction>,
) -> Option<UiAction> {
    let action = value.get(key)?;
    let (name, args) = match action {
        Value::String(name) => (name.clone(), Vec::new()),
        Value::Object(object) => {
            let name = object.get("command")?.as_str()?.to_string();
            let args = object
                .get("args")
                .and_then(Value::as_object)
                .map(|args| {
                    args.iter()
                        .map(|(key, value)| {
                            let value = match value {
                                Value::String(text) => text.clone(),
                                other => other.to_string(),
                            };
                            (key.clone(), value)
                        })
                        .collect()
                })
                .unwrap_or_default();
            (name, args)
        }
        _ => return None,
    };
    resolve(&name, args)
}

fn children(
    value: &Value,
    resolve: &dyn Fn(&str, Vec<(String, String)>) -> Option<UiAction>,
    depth: usize,
) -> Vec<UiNode> {
    value
        .get("children")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|child| node(child, resolve, depth + 1))
                .collect()
        })
        .unwrap_or_default()
}

const MAXIMUM_DEPTH: usize = 32;

fn node(
    value: &Value,
    resolve: &dyn Fn(&str, Vec<(String, String)>) -> Option<UiAction>,
    depth: usize,
) -> Option<UiNode> {
    if depth > MAXIMUM_DEPTH {
        return None;
    }
    Some(match value.get("type")?.as_str()? {
        "column" => UiNode::Column {
            spacing: number(value, "spacing", 8.0),
            padding: number(value, "padding", 0.0),
            children: children(value, resolve, depth),
        },
        "row" => UiNode::Row {
            spacing: number(value, "spacing", 8.0),
            padding: number(value, "padding", 0.0),
            children: children(value, resolve, depth),
        },
        "panel" => UiNode::Panel {
            glass: flag(value, "glass"),
            padding: number(value, "padding", 12.0),
            children: children(value, resolve, depth),
        },
        "text" => UiNode::Text {
            text: text(value, "text"),
            role: role(value),
            size: value.get("size").and_then(Value::as_f64).map(|n| n as f32),
            bold: flag(value, "bold"),
        },
        "icon" => UiNode::Icon {
            name: text(value, "name"),
            size: number(value, "size", 16.0),
            role: role(value),
        },
        "pill" => UiNode::Pill {
            label: text(value, "label"),
            icon: optional_text(value, "icon"),
            tone: tone(value),
            action: action(value, "action", resolve),
        },
        "chip" => UiNode::Chip {
            label: text(value, "label"),
            icon: optional_text(value, "icon"),
            selected: flag(value, "selected"),
            disabled: flag(value, "disabled"),
            tone: tone(value),
            action: action(value, "action", resolve),
        },
        // A labelled button is the kit's pill, accent-filled when it is the panel's main action.
        "button" if !text(value, "label").is_empty() => UiNode::Pill {
            label: text(value, "label"),
            icon: optional_text(value, "icon"),
            tone: if flag(value, "primary") {
                UiTone::Accent
            } else {
                tone(value)
            },
            action: Some(action(value, "action", resolve)?),
        },
        "button" | "icon_button" => UiNode::IconButton {
            icon: text(value, "icon"),
            label: text(value, "label"),
            active: flag(value, "active"),
            disabled: flag(value, "disabled"),
            role: role(value),
            action: action(value, "action", resolve)?,
        },
        "list_row" => UiNode::ListRow {
            label: text(value, "label"),
            detail: optional_text(value, "detail"),
            icon: optional_text(value, "icon"),
            key_hint: optional_text(value, "key_hint"),
            cursor: false,
            selected: flag(value, "selected"),
            disabled: flag(value, "disabled"),
            action: action(value, "action", resolve),
        },
        "switch" => UiNode::Switch {
            label: optional_text(value, "label"),
            checked: flag(value, "checked"),
            disabled: flag(value, "disabled"),
            action: action(value, "action", resolve)?,
        },
        "toast" => UiNode::Toast {
            message: text(value, "message"),
            detail: optional_text(value, "detail"),
            tone: tone(value),
            dismiss_action: action(value, "dismiss_action", resolve),
        },
        _ => return None,
    })
}

/// The declared UI of the JSON, or None if it isn't any.
pub fn ui_node_from_json(
    value: &Value,
    resolve: &dyn Fn(&str, Vec<(String, String)>) -> Option<UiAction>,
) -> Option<UiNode> {
    node(value, resolve, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declared_ui_and_actions() {
        let json: Value = serde_json::from_str(
            r#"{"type":"column","children":[{"type":"text","text":"Hello","bold":true},
                {"type":"pill","label":"Go","action":"go"},{"type":"pill","label":"No","action":"tab.close"}]}"#,
        )
        .unwrap();
        let resolve = |name: &str, args: Vec<(String, String)>| {
            (!name.contains('.')).then(|| UiAction {
                command: format!("plugin.run:{name}"),
                args,
            })
        };
        let UiNode::Column { children, .. } = ui_node_from_json(&json, &resolve).unwrap() else {
            panic!("not a column");
        };
        assert_eq!(children.len(), 3);
        assert!(matches!(&children[1], UiNode::Pill { action: Some(action), .. } if action.command == "plugin.run:go"));
        assert!(matches!(&children[2], UiNode::Pill { action: None, .. }));
    }
}
