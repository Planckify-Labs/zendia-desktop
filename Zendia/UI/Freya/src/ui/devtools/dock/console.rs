/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Console panel (and Split Console drawer): severity & text filters with counts, Persist Logs, expandable
//! `ObjectActor` property trees, stack traces, and REPL with Up/Down command history and Tab autocomplete.

use super::{copy_to_clipboard, subtab_pill};
use crate::devtools_client::{ConsoleLevel, DevToolsClientCommand, DevToolsSessionController, DevToolsSnapshot};
use crate::ui::devtools::{GlassActionButton, GlassActionTone};
use crate::ui::kit::TextField;
use crate::ui::theme::{ResolvedTheme, ThemeRole};
use freya::prelude::*;
use std::collections::HashSet;
use std::sync::Arc;

pub(super) struct ConsoleUiState {
    pub input: State<String>,
    pub filter: State<Option<ConsoleLevel>>,
    pub search: State<String>,
    pub history: State<Vec<String>>,
    pub hist_idx: State<Option<usize>>,
    pub expanded_objects: State<HashSet<String>>,
}

pub(super) fn render(
    theme: &ResolvedTheme,
    snapshot: &DevToolsSnapshot,
    session: Option<Arc<DevToolsSessionController>>,
    mut ui: ConsoleUiState,
    compact_drawer: bool,
) -> Element {
    let active_filter = *ui.filter.read();
    let search_q = ui.search.read().trim().to_ascii_lowercase();
    let clear_sess = session.clone();
    let persist_sess = session.clone();
    let eval_sess_submit = session.clone();
    let eval_sess_btn = session.clone();
    let ac_sess = session.clone();

    let err_count = snapshot
        .console_entries
        .iter()
        .filter(|e| e.level == ConsoleLevel::Error)
        .count();
    let warn_count = snapshot
        .console_entries
        .iter()
        .filter(|e| e.level == ConsoleLevel::Warn)
        .count();

    let persist_on = snapshot.persist_logs;
    let toolbar = rect()
        .width(Size::fill())
        .padding(Gaps::new(if compact_drawer { 3.0 } else { 5.0 }, 8.0, 3.0, 8.0))
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .cross_align(Alignment::center())
        .spacing(4.0)
        .overflow(Overflow::Clip)
        .child(subtab_pill(theme, "All", active_filter.is_none(), move |_| {
            ui.filter.set(None)
        }))
        .child(subtab_pill(
            theme,
            if err_count > 0 {
                format!("Errors ({err_count})")
            } else {
                "Errors".to_string()
            },
            active_filter == Some(ConsoleLevel::Error),
            move |_| ui.filter.set(Some(ConsoleLevel::Error)),
        ))
        .child(subtab_pill(
            theme,
            if warn_count > 0 {
                format!("Warnings ({warn_count})")
            } else {
                "Warnings".to_string()
            },
            active_filter == Some(ConsoleLevel::Warn),
            move |_| ui.filter.set(Some(ConsoleLevel::Warn)),
        ))
        .maybe_child((!compact_drawer).then(|| {
            subtab_pill(theme, "Logs", active_filter == Some(ConsoleLevel::Log), move |_| {
                ui.filter.set(Some(ConsoleLevel::Log))
            })
        }))
        .child(
            rect().width(Size::flex(1.0)).child(
                TextField::new(ui.search)
                    .placeholder("Filter output…")
                    .padding(Gaps::new(3.0, 7.0, 3.0, 7.0))
                    .corner_radius(CornerRadius::new_all(5.0))
                    .background(theme.color(ThemeRole::Hover)),
            ),
        )
        .maybe_child((!compact_drawer).then(|| {
            GlassActionButton::new(if persist_on { "Persist ✓" } else { "Persist" })
                .tone(if persist_on {
                    GlassActionTone::Primary
                } else {
                    GlassActionTone::Ghost
                })
                .compact(true)
                .on_press(move |_| {
                    if let Some(ref sess) = persist_sess {
                        sess.send(DevToolsClientCommand::SetPersistLogs(!persist_on));
                    }
                })
        }))
        .child(
            GlassActionButton::new("Clear")
                .tone(GlassActionTone::Ghost)
                .compact(true)
                .on_press(move |_| {
                    if let Some(ref sess) = clear_sess {
                        sess.send(DevToolsClientCommand::ClearConsole);
                    }
                }),
        );

    let mut log_list = rect()
        .width(Size::fill())
        .padding(Gaps::new(4.0, 8.0, 6.0, 8.0))
        .spacing(3.0);

    let filtered: Vec<_> = snapshot
        .console_entries
        .iter()
        .filter(|e| active_filter.is_none_or(|lvl| e.level == lvl))
        .filter(|e| search_q.is_empty() || e.text.to_ascii_lowercase().contains(&search_q))
        .collect();

    if filtered.is_empty() {
        log_list = log_list.child(
            label()
                .text("Console is empty. Evaluate JavaScript below (Up/Down for history, Tab for autocomplete).")
                .font_size(11.5)
                .color(theme.color(ThemeRole::TextMuted)),
        );
    } else {
        for entry in filtered {
            let (badge_col, row_bg) = match entry.level {
                ConsoleLevel::Error => (
                    theme.color(ThemeRole::Danger),
                    theme.rgba(ThemeRole::Danger).with_alpha(0.10).to_color(),
                ),
                ConsoleLevel::Warn => (
                    theme.color(ThemeRole::Warning),
                    theme.rgba(ThemeRole::Warning).with_alpha(0.10).to_color(),
                ),
                ConsoleLevel::Info => (theme.color(ThemeRole::Info), Color::TRANSPARENT),
                ConsoleLevel::Input => (theme.color(ThemeRole::Accent), Color::TRANSPARENT),
                ConsoleLevel::Result => (theme.color(ThemeRole::Success), Color::TRANSPARENT),
                _ => (theme.color(ThemeRole::TextMuted), Color::TRANSPARENT),
            };
            let copy_txt = entry.text.clone();
            let mut item_col = rect()
                .key(format!("con-{}", entry.id))
                .width(Size::fill())
                .padding(Gaps::new(3.0, 8.0, 3.0, 8.0))
                .corner_radius(CornerRadius::new_all(5.0))
                .background(row_bg)
                .spacing(2.0)
                .child(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(8.0)
                        .child(
                            label()
                                .text(entry.level.label())
                                .width(Size::px(36.0))
                                .font_size(11.0)
                                .font_family("monospace")
                                .font_weight(FontWeight::BOLD)
                                .color(badge_col)
                                .max_lines(1),
                        )
                        .child(
                            label()
                                .text(entry.text.clone())
                                .width(Size::flex(1.0))
                                .font_size(12.0)
                                .font_family("monospace")
                                .color(theme.color(ThemeRole::Text)),
                        )
                        .maybe_child(entry.source.as_ref().map(|src| {
                            label()
                                .text(src.clone())
                                .font_size(10.5)
                                .font_family("monospace")
                                .color(theme.color(ThemeRole::TextMuted))
                                .max_lines(1)
                        }))
                        .child(
                            rect()
                                .padding(Gaps::new(1.0, 4.0, 1.0, 4.0))
                                .cursor(CursorIcon::Pointer)
                                .on_press(move |_| copy_to_clipboard(copy_txt.clone()))
                                .child(
                                    label()
                                        .text("⧉")
                                        .font_size(10.5)
                                        .color(theme.color(ThemeRole::TextMuted)),
                                ),
                        ),
                );

            // Expandable ObjectActor properties for object/array/DOM grips
            for (obj_actor, obj_label) in &entry.object_actors {
                let is_open = ui.expanded_objects.read().contains(obj_actor);
                let toggle_actor = obj_actor.clone();
                let s_obj = session.clone();
                let mut exp_state = ui.expanded_objects;
                item_col = item_col.child(
                    rect()
                        .padding(Gaps::new(1.0, 0.0, 1.0, 44.0))
                        .cursor(CursorIcon::Pointer)
                        .on_press(move |_| {
                            let mut next = exp_state.peek().clone();
                            if next.contains(&toggle_actor) {
                                next.remove(&toggle_actor);
                            } else {
                                next.insert(toggle_actor.clone());
                                if let Some(ref s) = s_obj {
                                    s.send(DevToolsClientCommand::ExpandObject {
                                        actor: toggle_actor.clone(),
                                    });
                                }
                            }
                            exp_state.set(next);
                        })
                        .child(
                            label()
                                .text(format!("{} {obj_label}", if is_open { "▾" } else { "▸" }))
                                .font_size(11.0)
                                .font_family("monospace")
                                .color(theme.color(ThemeRole::Info)),
                        ),
                );
                if is_open && let Some(props) = snapshot.expanded_objects.get(obj_actor) {
                    for p in props.iter().take(40) {
                        item_col = item_col.child(
                            rect()
                                .padding(Gaps::new(1.0, 0.0, 1.0, 60.0))
                                .direction(Direction::Horizontal)
                                .spacing(6.0)
                                .child(
                                    label()
                                        .text(format!("{}:", p.name))
                                        .font_size(11.0)
                                        .font_family("monospace")
                                        .color(if p.is_prototype {
                                            theme.color(ThemeRole::TextMuted)
                                        } else {
                                            theme.color(ThemeRole::Accent)
                                        }),
                                )
                                .child(
                                    label()
                                        .text(p.preview.clone())
                                        .font_size(11.0)
                                        .font_family("monospace")
                                        .color(theme.color(ThemeRole::Text)),
                                ),
                        );
                    }
                }
            }

            // Stack trace lines (for errors / console.trace)
            for frame in entry.stacktrace.iter().take(6) {
                let loc = if frame.filename.is_empty() {
                    frame.function_name.clone()
                } else {
                    format!(
                        "at {} ({}:{}:{})",
                        frame.function_name, frame.filename, frame.line, frame.column
                    )
                };
                item_col = item_col.child(
                    rect().padding(Gaps::new(0.0, 0.0, 0.0, 44.0)).child(
                        label()
                            .text(loc)
                            .font_size(10.5)
                            .font_family("monospace")
                            .color(theme.color(ThemeRole::TextMuted))
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    ),
                );
            }

            log_list = log_list.child(item_col);
        }
    }

    // Autocomplete chips bar when matches are available
    let ac_bar = (!snapshot.autocomplete_matches.is_empty()).then(|| {
        let mut row = rect()
            .width(Size::fill())
            .padding(Gaps::new(3.0, 10.0, 3.0, 26.0))
            .direction(Direction::Horizontal)
            .spacing(6.0)
            .overflow(Overflow::Clip);
        for m in snapshot.autocomplete_matches.iter().take(8) {
            let suggestion = m.clone();
            let mut inp = ui.input;
            row = row.child(
                rect()
                    .padding(Gaps::new(2.0, 7.0, 2.0, 7.0))
                    .corner_radius(CornerRadius::new_all(5.0))
                    .background(theme.color(ThemeRole::Selection))
                    .cursor(CursorIcon::Pointer)
                    .on_press(move |_| {
                        let cur = inp.peek().clone();
                        let next = apply_completion(&cur, &suggestion);
                        inp.set(next);
                    })
                    .child(
                        label()
                            .text(m.clone())
                            .font_size(11.0)
                            .font_family("monospace")
                            .color(theme.color(ThemeRole::Text)),
                    ),
            );
        }
        row
    });

    let active_frame = snapshot
        .debug_paused
        .then(|| snapshot.selected_frame_actor.clone())
        .flatten();
    let frame_submit = active_frame.clone();
    let frame_btn = active_frame;
    let mut hist_submit = ui.history;
    let mut idx_submit = ui.hist_idx;
    let mut hist_btn = ui.history;
    let mut idx_btn = ui.hist_idx;
    let mut input_key = ui.input;
    let hist_key = ui.history;
    let mut idx_key = ui.hist_idx;

    let prompt_bar = rect()
        .width(Size::fill())
        .padding(Gaps::new(5.0, 10.0, 5.0, 10.0))
        .border(
            Border::new()
                .width(1.0)
                .alignment(BorderAlignment::Inner)
                .fill(theme.color(ThemeRole::BorderSubtle)),
        )
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .cross_align(Alignment::center())
        .spacing(8.0)
        .on_key_down(move |e: Event<KeyboardEventData>| match e.key {
            Key::Named(NamedKey::ArrowUp) => {
                let h = hist_key.peek().clone();
                let cur_idx = *idx_key.peek();
                if !h.is_empty() {
                    let next_i = match cur_idx {
                        None => h.len() - 1,
                        Some(i) => i.saturating_sub(1),
                    };
                    idx_key.set(Some(next_i));
                    input_key.set(h[next_i].clone());
                }
            }
            Key::Named(NamedKey::ArrowDown) => {
                let h = hist_key.peek().clone();
                let cur_idx = *idx_key.peek();
                if let Some(i) = cur_idx {
                    if i + 1 < h.len() {
                        idx_key.set(Some(i + 1));
                        input_key.set(h[i + 1].clone());
                    } else {
                        idx_key.set(None);
                        input_key.set(String::new());
                    }
                }
            }
            Key::Named(NamedKey::Tab) => {
                e.stop_propagation();
                let txt = input_key.peek().clone();
                if let Some(ref s) = ac_sess {
                    s.send(DevToolsClientCommand::Autocomplete {
                        cursor: txt.len(),
                        text: txt,
                    });
                }
            }
            _ => {}
        })
        .child(
            label()
                .text(if snapshot.debug_paused { "⏸›" } else { "›" })
                .font_size(14.0)
                .font_weight(FontWeight::BOLD)
                .color(if snapshot.debug_paused {
                    theme.color(ThemeRole::Warning)
                } else {
                    theme.color(ThemeRole::Accent)
                }),
        )
        .child(
            rect().width(Size::flex(1.0)).child(
                TextField::new(ui.input)
                    .placeholder(if snapshot.debug_paused {
                        "Evaluate in paused frame… (Tab autocomplete)"
                    } else {
                        "Evaluate JavaScript… (↑↓ history, Tab autocomplete)"
                    })
                    .padding(Gaps::new(4.0, 8.0, 4.0, 8.0))
                    .corner_radius(CornerRadius::new_all(6.0))
                    .background(theme.color(ThemeRole::Hover))
                    .on_submit(move |expr: String| {
                        let trimmed = expr.trim().to_string();
                        if !trimmed.is_empty() {
                            let mut h = hist_submit.peek().clone();
                            if h.last().map(String::as_str) != Some(trimmed.as_str()) {
                                h.push(trimmed.clone());
                            }
                            hist_submit.set(h);
                            idx_submit.set(None);
                            if let Some(ref sess) = eval_sess_submit {
                                sess.send(DevToolsClientCommand::EvalJs {
                                    expression: trimmed,
                                    frame_actor: frame_submit.clone(),
                                });
                            }
                        }
                        ui.input.set(String::new());
                    }),
            ),
        )
        .child(
            GlassActionButton::new("Run")
                .tone(GlassActionTone::Primary)
                .compact(true)
                .on_press(move |_| {
                    let trimmed = ui.input.peek().trim().to_string();
                    if !trimmed.is_empty() {
                        let mut h = hist_btn.peek().clone();
                        if h.last().map(String::as_str) != Some(trimmed.as_str()) {
                            h.push(trimmed.clone());
                        }
                        hist_btn.set(h);
                        idx_btn.set(None);
                        if let Some(ref sess) = eval_sess_btn {
                            sess.send(DevToolsClientCommand::EvalJs {
                                expression: trimmed,
                                frame_actor: frame_btn.clone(),
                            });
                        }
                    }
                    ui.input.set(String::new());
                }),
        );

    rect()
        .width(Size::fill())
        .height(Size::fill())
        .content(Content::Flex)
        .direction(Direction::Vertical)
        .child(toolbar)
        .child(
            ScrollView::new()
                .width(Size::fill())
                .height(Size::flex(1.0))
                .child(log_list),
        )
        .maybe_child(ac_bar)
        .child(prompt_bar)
        .into_element()
}

fn apply_completion(input: &str, match_word: &str) -> String {
    if let Some(dot) = input.rfind('.') {
        format!("{}{}", &input[..=dot], match_word)
    } else {
        match_word.to_string()
    }
}
