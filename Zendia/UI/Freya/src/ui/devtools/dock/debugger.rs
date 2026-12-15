/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! JavaScript Debugger panel backed by Ladybird's `ThreadActor`, `SourceActor`, `BreakpointListActor`,
//! `DebuggerFrameActor`, `EnvironmentActor`, and `ThreadConfigurationActor`.

use crate::devtools_client::{DevToolsClientCommand, DevToolsSessionController, DevToolsSnapshot, ResumeLimit};
use crate::ui::devtools::{GlassActionButton, GlassActionTone};
use crate::ui::kit::TextField;
use crate::ui::theme::{ResolvedTheme, ThemeRole};
use freya::prelude::*;
use std::sync::Arc;

pub(super) fn render(
    theme: &ResolvedTheme,
    snapshot: &DevToolsSnapshot,
    session: Option<Arc<DevToolsSessionController>>,
    source_filter: State<String>,
    is_narrow: bool,
) -> Element {
    let query = source_filter.read().trim().to_ascii_lowercase();

    // Top execution control bar
    let s_resume = session.clone();
    let s_over = session.clone();
    let s_into = session.clone();
    let s_out = session.clone();
    let s_exc = session.clone();
    let paused = snapshot.debug_paused;
    let pause_exc = snapshot.pause_on_exceptions;
    let ignore_caught = snapshot.ignore_caught_exceptions;

    let controls = rect()
        .width(Size::fill())
        .padding(Gaps::new(5.0, 8.0, 5.0, 8.0))
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .cross_align(Alignment::center())
        .spacing(5.0)
        .overflow(Overflow::Clip)
        .child(
            GlassActionButton::new(if paused { "▶ Resume" } else { "⏸ Pause" })
                .tone(if paused {
                    GlassActionTone::Primary
                } else {
                    GlassActionTone::Secondary
                })
                .compact(true)
                .on_press(move |_| {
                    if let Some(ref s) = s_resume {
                        if paused {
                            s.send(DevToolsClientCommand::DebuggerResume {
                                limit: ResumeLimit::Continue,
                            });
                        } else {
                            s.send(DevToolsClientCommand::DebuggerPause);
                        }
                    }
                }),
        )
        .child(
            GlassActionButton::new("↷ Over")
                .tone(GlassActionTone::Ghost)
                .compact(true)
                .on_press(move |_| {
                    if paused && let Some(ref s) = s_over {
                        s.send(DevToolsClientCommand::DebuggerResume {
                            limit: ResumeLimit::StepOver,
                        });
                    }
                }),
        )
        .child(
            GlassActionButton::new("↓ Into")
                .tone(GlassActionTone::Ghost)
                .compact(true)
                .on_press(move |_| {
                    if paused && let Some(ref s) = s_into {
                        s.send(DevToolsClientCommand::DebuggerResume {
                            limit: ResumeLimit::StepInto,
                        });
                    }
                }),
        )
        .child(
            GlassActionButton::new("↑ Out")
                .tone(GlassActionTone::Ghost)
                .compact(true)
                .on_press(move |_| {
                    if paused && let Some(ref s) = s_out {
                        s.send(DevToolsClientCommand::DebuggerResume {
                            limit: ResumeLimit::StepOut,
                        });
                    }
                }),
        )
        .maybe_child(paused.then(|| {
            label()
                .text(format!("Paused ({})", snapshot.debug_pause_reason))
                .font_size(11.0)
                .font_weight(FontWeight::SEMI_BOLD)
                .color(theme.color(ThemeRole::Warning))
                .max_lines(1)
        }))
        .child(rect().width(Size::flex(1.0)))
        .child(
            GlassActionButton::new(if pause_exc {
                "Exceptions ✓"
            } else {
                "Pause on Exceptions"
            })
            .tone(if pause_exc {
                GlassActionTone::Primary
            } else {
                GlassActionTone::Ghost
            })
            .compact(true)
            .on_press(move |_| {
                if let Some(ref s) = s_exc {
                    s.send(DevToolsClientCommand::SetPauseOnExceptions {
                        pause: !pause_exc,
                        ignore_caught,
                    });
                }
            }),
        );

    // Sources list
    let mut src_list = rect()
        .width(Size::fill())
        .padding(Gaps::new(4.0, 6.0, 8.0, 6.0))
        .spacing(2.0);
    if snapshot.sources.is_empty() {
        src_list = src_list.child(
            label()
                .text("No JavaScript sources loaded.")
                .font_size(11.5)
                .color(theme.color(ThemeRole::TextMuted)),
        );
    } else {
        for src in &snapshot.sources {
            if !query.is_empty()
                && !src.display_name.to_ascii_lowercase().contains(&query)
                && !src.url.to_ascii_lowercase().contains(&query)
            {
                continue;
            }
            let selected = snapshot.selected_source.as_deref() == Some(src.actor.as_str());
            let s_sel = session.clone();
            let a_sel = src.actor.clone();
            src_list = src_list.child(
                rect()
                    .key(format!("src-{}", src.actor))
                    .width(Size::fill())
                    .padding(Gaps::new(4.0, 7.0, 4.0, 7.0))
                    .corner_radius(CornerRadius::new_all(5.0))
                    .background(if selected {
                        theme.color(ThemeRole::Selection)
                    } else {
                        Color::TRANSPARENT
                    })
                    .cursor(CursorIcon::Pointer)
                    .on_press(move |_| {
                        if let Some(ref s) = s_sel {
                            s.send(DevToolsClientCommand::SelectSource { actor: a_sel.clone() });
                        }
                    })
                    .child(
                        label()
                            .text(src.display_name.clone())
                            .font_size(11.5)
                            .font_family("monospace")
                            .color(if selected {
                                theme.color(ThemeRole::Text)
                            } else {
                                theme.color(ThemeRole::TextMuted)
                            })
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    ),
            );
        }
    }

    let sources_pane = rect()
        .width(if is_narrow { Size::fill() } else { Size::px(200.0) })
        .height(if is_narrow { Size::px(110.0) } else { Size::fill() })
        .overflow(Overflow::Clip)
        .content(Content::Flex)
        .direction(Direction::Vertical)
        .child(
            rect().width(Size::fill()).padding(Gaps::new(4.0, 6.0, 4.0, 6.0)).child(
                TextField::new(source_filter)
                    .placeholder("Filter sources…")
                    .padding(Gaps::new(3.0, 6.0, 3.0, 6.0))
                    .corner_radius(CornerRadius::new_all(5.0))
                    .background(theme.color(ThemeRole::Hover)),
            ),
        )
        .child(
            ScrollView::new()
                .width(Size::fill())
                .height(Size::flex(1.0))
                .child(src_list),
        );

    // Center source viewer with clickable breakpoint gutter
    let active_src = snapshot
        .selected_source
        .as_deref()
        .and_then(|a| snapshot.sources.iter().find(|s| s.actor == a));
    let paused_line = snapshot
        .selected_frame_actor
        .as_deref()
        .and_then(|fa| snapshot.debug_frames.iter().find(|f| f.actor == fa))
        .filter(|f| snapshot.selected_source.as_deref() == Some(f.source_actor.as_str()))
        .map(|f| f.line);

    let mut code_lines = rect()
        .width(Size::fill())
        .padding(Gaps::new(4.0, 8.0, 10.0, 4.0))
        .spacing(1.0);

    if let Some(src) = active_src {
        if let Some(text) = snapshot.source_texts.get(&src.actor) {
            let breakable = snapshot.breakable_lines.get(&src.actor);
            for (idx, line_str) in text.lines().take(500).enumerate() {
                let line_no = src.start_line + idx as u32;
                let has_bp = snapshot.breakpoints.iter().any(|b| {
                    (b.source_actor == src.actor || (!src.url.is_empty() && b.source_url == src.url))
                        && b.line == line_no
                });
                let is_paused_here = paused_line == Some(line_no);
                let is_breakable = breakable.is_none_or(|set| set.is_empty() || set.contains(&line_no));
                let s_bp = session.clone();
                let sa = src.actor.clone();
                let su = src.url.clone();

                code_lines = code_lines.child(
                    rect()
                        .key(format!("ln-{}-{line_no}", src.actor))
                        .width(Size::fill())
                        .padding(Gaps::new(1.0, 6.0, 1.0, 4.0))
                        .background(if is_paused_here {
                            theme.rgba(ThemeRole::Warning).with_alpha(0.22).to_color()
                        } else {
                            Color::TRANSPARENT
                        })
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(8.0)
                        .child(
                            rect()
                                .width(Size::px(42.0))
                                .padding(Gaps::new(0.0, 5.0, 0.0, 4.0))
                                .corner_radius(CornerRadius::new_all(4.0))
                                .background(if has_bp {
                                    theme.color(ThemeRole::Accent)
                                } else {
                                    Color::TRANSPARENT
                                })
                                .cursor(if is_breakable {
                                    CursorIcon::Pointer
                                } else {
                                    CursorIcon::Default
                                })
                                .on_press(move |_| {
                                    if let Some(ref s) = s_bp {
                                        s.send(DevToolsClientCommand::ToggleBreakpoint {
                                            source_actor: sa.clone(),
                                            source_url: su.clone(),
                                            line: line_no,
                                        });
                                    }
                                })
                                .child(
                                    label()
                                        .text(format!("{line_no:>4}"))
                                        .font_size(11.0)
                                        .font_family("monospace")
                                        .color(if has_bp {
                                            theme.color(ThemeRole::TextOnAccent)
                                        } else {
                                            theme.color(ThemeRole::TextMuted)
                                        })
                                        .max_lines(1),
                                ),
                        )
                        .child(
                            label()
                                .text(line_str.to_string())
                                .width(Size::flex(1.0))
                                .font_size(11.5)
                                .font_family("monospace")
                                .color(theme.color(ThemeRole::Text))
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis),
                        ),
                );
            }
        } else {
            code_lines = code_lines.child(
                label()
                    .text("Loading source…")
                    .font_size(12.0)
                    .color(theme.color(ThemeRole::TextMuted)),
            );
        }
    } else {
        code_lines = code_lines.child(
            label()
                .text("Select a source file on the left. Click any line number to set a breakpoint.")
                .font_size(12.0)
                .color(theme.color(ThemeRole::TextMuted)),
        );
    }

    let code_pane = rect()
        .width(if is_narrow { Size::fill() } else { Size::flex(1.5) })
        .height(if is_narrow { Size::flex(1.2) } else { Size::fill() })
        .overflow(Overflow::Clip)
        .child(
            ScrollView::new()
                .width(Size::fill())
                .height(Size::fill())
                .child(code_lines),
        );

    // Right sidebar: Call Stack, Scopes, Breakpoints
    let mut right_body = rect()
        .width(Size::fill())
        .padding(Gaps::new(6.0, 8.0, 10.0, 8.0))
        .spacing(6.0);

    right_body = right_body.child(
        label()
            .text("Call Stack")
            .font_size(11.0)
            .font_weight(FontWeight::SEMI_BOLD)
            .color(theme.color(ThemeRole::TextMuted)),
    );
    if snapshot.debug_frames.is_empty() {
        right_body = right_body.child(
            label()
                .text("Not paused.")
                .font_size(11.0)
                .color(theme.color(ThemeRole::TextMuted)),
        );
    } else {
        for frame in &snapshot.debug_frames {
            let sel = snapshot.selected_frame_actor.as_deref() == Some(frame.actor.as_str());
            let s_f = session.clone();
            let fa = frame.actor.clone();
            right_body = right_body.child(
                rect()
                    .key(format!("fr-{}", frame.actor))
                    .width(Size::fill())
                    .padding(Gaps::new(3.0, 6.0, 3.0, 6.0))
                    .corner_radius(CornerRadius::new_all(5.0))
                    .background(if sel {
                        theme.color(ThemeRole::Selection)
                    } else {
                        Color::TRANSPARENT
                    })
                    .cursor(CursorIcon::Pointer)
                    .on_press(move |_| {
                        if let Some(ref s) = s_f {
                            s.send(DevToolsClientCommand::SelectDebugFrame {
                                frame_actor: fa.clone(),
                            });
                        }
                    })
                    .child(
                        label()
                            .text(format!("{} :{}:{}", frame.display_name, frame.line, frame.column))
                            .font_size(11.0)
                            .font_family("monospace")
                            .color(theme.color(ThemeRole::Text))
                            .max_lines(1),
                    ),
            );
        }
    }

    right_body = right_body.child(
        label()
            .text("Scopes")
            .font_size(11.0)
            .font_weight(FontWeight::SEMI_BOLD)
            .color(theme.color(ThemeRole::TextMuted)),
    );
    if snapshot.debug_scopes.is_empty() {
        right_body = right_body.child(
            label()
                .text("Pause execution to inspect local variables.")
                .font_size(11.0)
                .color(theme.color(ThemeRole::TextMuted)),
        );
    } else {
        for scope in &snapshot.debug_scopes {
            right_body = right_body.child(
                label()
                    .text(scope.title.clone())
                    .font_size(11.0)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .color(theme.color(ThemeRole::Info)),
            );
            for b in scope.bindings.iter().take(24) {
                right_body = right_body.child(
                    label()
                        .text(format!("  {}: {}", b.name, b.preview))
                        .font_size(11.0)
                        .font_family("monospace")
                        .color(theme.color(ThemeRole::Text))
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis),
                );
            }
        }
    }

    right_body = right_body.child(
        label()
            .text(format!("Breakpoints ({})", snapshot.breakpoints.len()))
            .font_size(11.0)
            .font_weight(FontWeight::SEMI_BOLD)
            .color(theme.color(ThemeRole::TextMuted)),
    );
    for bp in &snapshot.breakpoints {
        let s_rm = session.clone();
        let sa = bp.source_actor.clone();
        let su = bp.source_url.clone();
        let line = bp.line;
        let short = bp.source_url.rsplit('/').next().unwrap_or(&bp.source_actor);
        right_body = right_body.child(
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .spacing(6.0)
                .child(
                    label()
                        .text(format!("{short}:{line}"))
                        .width(Size::flex(1.0))
                        .font_size(11.0)
                        .font_family("monospace")
                        .color(theme.color(ThemeRole::Accent))
                        .max_lines(1),
                )
                .child(
                    rect()
                        .cursor(CursorIcon::Pointer)
                        .on_press(move |_| {
                            if let Some(ref s) = s_rm {
                                s.send(DevToolsClientCommand::ToggleBreakpoint {
                                    source_actor: sa.clone(),
                                    source_url: su.clone(),
                                    line,
                                });
                            }
                        })
                        .child(
                            label()
                                .text("✕")
                                .font_size(10.5)
                                .color(theme.color(ThemeRole::TextMuted)),
                        ),
                ),
        );
    }

    let side_pane = rect()
        .width(if is_narrow { Size::fill() } else { Size::px(240.0) })
        .height(if is_narrow { Size::flex(0.9) } else { Size::fill() })
        .overflow(Overflow::Clip)
        .child(
            ScrollView::new()
                .width(Size::fill())
                .height(Size::fill())
                .child(right_body),
        );

    rect()
        .width(Size::fill())
        .height(Size::fill())
        .content(Content::Flex)
        .direction(Direction::Vertical)
        .child(controls)
        .child(
            rect()
                .width(Size::fill())
                .height(Size::px(1.0))
                .background(theme.color(ThemeRole::BorderSubtle)),
        )
        .child(
            rect()
                .width(Size::fill())
                .height(Size::flex(1.0))
                .direction(if is_narrow {
                    Direction::Vertical
                } else {
                    Direction::Horizontal
                })
                .content(Content::Flex)
                .child(sources_pane)
                .child(
                    rect()
                        .width(if is_narrow { Size::fill() } else { Size::px(1.0) })
                        .height(if is_narrow { Size::px(1.0) } else { Size::fill() })
                        .background(theme.color(ThemeRole::Border)),
                )
                .child(code_pane)
                .child(
                    rect()
                        .width(if is_narrow { Size::fill() } else { Size::px(1.0) })
                        .height(if is_narrow { Size::px(1.0) } else { Size::fill() })
                        .background(theme.color(ThemeRole::Border)),
                )
                .child(side_pane),
        )
        .into_element()
}
