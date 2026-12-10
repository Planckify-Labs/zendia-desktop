/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Settings → Keyboard Shortcuts: Firefox's `about:keyboard` (which the old Zendia used, with Zen's shortcuts added)
//! for the standard keymap. Search, change a shortcut by pressing the new key ("Press new key:", "Invalid"), clear
//! it, restore it, restore all, and the "Remove another shortcut?" question when the key is already used.

use crate::input;
use crate::ui::core_view::{CoreView, use_core};
use crate::ui::kit::KeyLabel;
use crate::ui::kit::text_field::TextField;
use crate::ui::settings::controls::{
    SettingsButton, section_heading_with_action, settings_card, settings_group_section, subsection_heading,
};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use std::cell::Cell;
use zendia_browser_core::commands::Command;
use zendia_browser_core::shortcuts::{CapturedKey, ShortcutEntry, capture_key, conflicts, shortcut_entries};

thread_local! {
    static RECORDING: Cell<bool> = const { Cell::new(false) };
}

/// Whether a shortcut is being recorded: the Settings window's own keys (Escape closes it) step aside.
pub fn is_recording() -> bool {
    RECORDING.with(Cell::get)
}

/// A key that another shortcut already uses, waiting for "Use anyway" or "Cancel".
#[derive(Clone, PartialEq)]
struct PendingConflict {
    id: String,
    key: String,
    others: Vec<ShortcutEntry>,
}

fn set_keys(core: &CoreView, id: &str, keys: Option<Vec<String>>) {
    core.invoke_or_log(Command::ShortcutSet {
        id: id.to_string(),
        keys,
    });
}

#[derive(Clone, PartialEq)]
pub struct ShortcutsGroup;

impl Component for ShortcutsGroup {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let query = use_state(String::new);
        let mut recording = use_state(|| None::<String>);
        let mut invalid = use_state(|| false);
        let mut conflict = use_state(|| None::<PendingConflict>);
        let mut confirm_restore_all = use_state(|| false);
        // The page takes keyboard focus while recording, so the key goes through Freya's ordinary key path.
        let capture_a11y = use_a11y();

        let overrides = core.model().read().shortcut_overrides.clone();
        let entries = shortcut_entries(&overrides);
        let recording_id = recording.read().clone();
        RECORDING.with(|flag| flag.set(recording_id.is_some()));

        let key_core = core.clone();
        let on_key_down = move |e: Event<KeyboardEventData>| {
            let Some(id) = recording.peek().clone() else {
                return;
            };
            // A modifier on its own waits for the key that goes with it.
            let Some(stroke) = input::key_stroke_from_event(&e.key, e.code, e.modifiers) else {
                return;
            };
            e.stop_propagation();
            e.prevent_default();
            match capture_key(stroke) {
                CapturedKey::Cancel => {
                    recording.set(None);
                    invalid.set(false);
                }
                CapturedKey::Invalid => invalid.set(true),
                CapturedKey::Valid(key) => {
                    let others = conflicts(&key_core.model().peek().shortcut_overrides, &id, &key);
                    recording.set(None);
                    invalid.set(false);
                    if others.is_empty() {
                        set_keys(&key_core, &id, Some(vec![key]));
                    } else {
                        conflict.set(Some(PendingConflict { id, key, others }));
                    }
                }
            }
        };

        let needle = query.read().trim().to_lowercase();
        let visible: Vec<&ShortcutEntry> = entries
            .iter()
            .filter(|entry| {
                needle.is_empty()
                    || entry.title.to_lowercase().contains(&needle)
                    || entry.keys.iter().any(|key| {
                        zendia_browser_core::shortcuts::display_key(key)
                            .to_lowercase()
                            .contains(&needle)
                    })
            })
            .collect();
        let mut categories: Vec<&'static str> = Vec::new();
        for entry in &visible {
            if !categories.contains(&entry.category) {
                categories.push(entry.category);
            }
        }

        let muted = theme.color(ThemeRole::TextMuted);
        let text = theme.color(ThemeRole::Text);
        let danger = theme.color(ThemeRole::Danger);
        let well = theme.rgba(ThemeRole::Text).with_alpha(0.06).to_color();

        let mut children: Vec<Element> = Vec::new();
        let restore_all_core = core.clone();
        children.push(section_heading_with_action(
            "Keyboard Shortcuts",
            Some("Control how you move around and interact with Zendia."),
            Some(
                SettingsButton::new("Restore defaults", move |_| confirm_restore_all.set(true))
                    .disabled(overrides.is_empty())
                    .into_element(),
            ),
        ));

        if *confirm_restore_all.read() {
            children.push(settings_card(vec![
                label()
                    .text("Restore defaults?")
                    .font_size(14.0)
                    .color(text)
                    .into_element(),
                label()
                    .text("Any custom keyboard shortcuts you’ve created will be removed.")
                    .font_size(12.5)
                    .color(muted)
                    .into_element(),
                rect()
                    .direction(Direction::Horizontal)
                    .spacing(8.0)
                    .child(
                        SettingsButton::new("Restore defaults", move |_| {
                            restore_all_core.invoke_or_log(Command::ShortcutsRestoreAll);
                            confirm_restore_all.set(false);
                        })
                        .primary(true),
                    )
                    .child(SettingsButton::new("Cancel", move |_| confirm_restore_all.set(false)))
                    .into_element(),
            ]));
        }

        if let Some(pending) = conflict.read().clone() {
            let names: Vec<String> = pending.others.iter().map(|other| other.title.clone()).collect();
            let use_core_anyway = core.clone();
            children.push(settings_card(vec![
                label()
                    .text("Remove another shortcut?")
                    .font_size(14.0)
                    .color(text)
                    .into_element(),
                label()
                    .text(format!("This key is already used by “{}”.", names.join("”, “")))
                    .font_size(12.5)
                    .color(muted)
                    .into_element(),
                rect()
                    .direction(Direction::Horizontal)
                    .spacing(8.0)
                    .child(
                        SettingsButton::new("Use anyway", move |_| {
                            for other in &pending.others {
                                let rest: Vec<String> =
                                    other.keys.iter().filter(|k| **k != pending.key).cloned().collect();
                                set_keys(&use_core_anyway, &other.id, Some(rest));
                            }
                            set_keys(&use_core_anyway, &pending.id, Some(vec![pending.key.clone()]));
                            conflict.set(None);
                        })
                        .primary(true),
                    )
                    .child(SettingsButton::new("Cancel", move |_| conflict.set(None)))
                    .into_element(),
            ]));
        }

        children.push(
            TextField::new(query)
                .placeholder("Search shortcuts")
                .width(Size::fill())
                .background(well)
                .focus_background(well)
                .border(theme.rgba(ThemeRole::Text).with_alpha(0.16).to_color(), 1.0)
                .focus_border(theme.color(ThemeRole::Accent), 1.5)
                .corner_radius(CornerRadius::new_all(8.0))
                .padding(Gaps::new(6.0, 10.0, 6.0, 10.0))
                .into_element(),
        );

        for category in categories {
            children.push(subsection_heading(category, None));
            let rows: Vec<Element> = visible
                .iter()
                .filter(|entry| entry.category == category)
                .map(|entry| {
                    let is_recording = recording_id.as_deref() == Some(entry.id.as_str());
                    let keys_area: Element = if is_recording {
                        rect()
                            .direction(Direction::Horizontal)
                            .spacing(8.0)
                            .child(label().text("Press new key:").font_size(12.5).color(text))
                            .maybe_child(
                                (*invalid.read()).then(|| label().text("Invalid").font_size(12.5).color(danger)),
                            )
                            .into_element()
                    } else if entry.keys.is_empty() {
                        label().text("Add shortcut").font_size(12.5).color(muted).into_element()
                    } else {
                        // Alternatives read "Ctrl+L or Alt+D", not as one long chord.
                        let mut parts: Vec<Element> = Vec::new();
                        for (index, key) in entry.keys.iter().enumerate() {
                            if index > 0 {
                                parts.push(label().text("or").font_size(11.5).color(muted).into_element());
                            }
                            parts.push(KeyLabel::new(key.clone()).into_element());
                        }
                        rect()
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(6.0)
                            .children(parts)
                            .into_element()
                    };
                    let edit_id = entry.id.clone();
                    let clear_id = entry.id.clone();
                    let restore_id = entry.id.clone();
                    let clear_core = core.clone();
                    let restore_core = core.clone();
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(10.0)
                        .padding(Gaps::new(4.0, 0.0, 4.0, 0.0))
                        .child(
                            label()
                                .width(Size::flex(1.0))
                                .text(entry.title.clone())
                                .font_size(13.0)
                                .color(text),
                        )
                        .child(keys_area)
                        .child(
                            SettingsButton::new(if is_recording { "Cancel" } else { "Edit" }, move |_| {
                                invalid.set(false);
                                if recording.peek().as_deref() == Some(edit_id.as_str()) {
                                    recording.set(None);
                                } else {
                                    conflict.set(None);
                                    recording.set(Some(edit_id.clone()));
                                    capture_a11y.request_focus();
                                }
                            })
                            .primary(is_recording),
                        )
                        .maybe_child((!entry.keys.is_empty() && !is_recording).then(|| {
                            SettingsButton::new("Clear", move |_| set_keys(&clear_core, &clear_id, Some(Vec::new())))
                        }))
                        .maybe_child((entry.changed && !is_recording).then(|| {
                            SettingsButton::new("Restore", move |_| set_keys(&restore_core, &restore_id, None))
                        }))
                        .key(entry.id.clone())
                        .into_element()
                })
                .collect();
            children.push(settings_card(rows));
        }

        rect()
            .width(Size::fill())
            .a11y_id(capture_a11y)
            .a11y_focusable(true)
            .on_key_down(on_key_down)
            .child(settings_group_section(children))
    }
}
