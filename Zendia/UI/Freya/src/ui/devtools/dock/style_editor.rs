/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Style Editor panel backed by Ladybird's `StyleSheetsActor`: lists page stylesheets and renders line-numbered CSS.

use super::copy_to_clipboard;
use crate::devtools_client::{DevToolsClientCommand, DevToolsSessionController, DevToolsSnapshot};
use crate::ui::devtools::{GlassActionButton, GlassActionTone};
use crate::ui::kit::TextField;
use crate::ui::theme::{ResolvedTheme, ThemeRole};
use freya::prelude::*;
use std::sync::Arc;

pub(super) fn render(
    theme: &ResolvedTheme,
    snapshot: &DevToolsSnapshot,
    session: Option<Arc<DevToolsSessionController>>,
    filter: State<String>,
    is_narrow: bool,
) -> Element {
    let q = filter.read().trim().to_ascii_lowercase();

    let mut list = rect()
        .width(Size::fill())
        .padding(Gaps::new(4.0, 6.0, 8.0, 6.0))
        .spacing(2.0);
    if snapshot.stylesheets.is_empty() {
        list = list.child(
            label()
                .text("No stylesheets loaded for this page.")
                .font_size(12.0)
                .color(theme.color(ThemeRole::TextMuted)),
        );
    } else {
        for sheet in &snapshot.stylesheets {
            if !q.is_empty()
                && !sheet.display_name.to_ascii_lowercase().contains(&q)
                && !sheet
                    .href
                    .as_deref()
                    .unwrap_or_default()
                    .to_ascii_lowercase()
                    .contains(&q)
            {
                continue;
            }
            let selected = snapshot.selected_stylesheet.as_deref() == Some(sheet.resource_id.as_str());
            let s_sel = session.clone();
            let rid = sheet.resource_id.clone();
            list = list.child(
                rect()
                    .key(format!("ss-{}", sheet.resource_id))
                    .width(Size::fill())
                    .padding(Gaps::new(5.0, 8.0, 5.0, 8.0))
                    .corner_radius(CornerRadius::new_all(6.0))
                    .background(if selected {
                        theme.color(ThemeRole::Selection)
                    } else {
                        Color::TRANSPARENT
                    })
                    .cursor(CursorIcon::Pointer)
                    .on_press(move |_| {
                        if let Some(ref s) = s_sel {
                            s.send(DevToolsClientCommand::SelectStyleSheet {
                                resource_id: rid.clone(),
                            });
                        }
                    })
                    .spacing(1.0)
                    .child(
                        label()
                            .text(sheet.display_name.clone())
                            .font_size(11.5)
                            .font_family("monospace")
                            .font_weight(if selected {
                                FontWeight::SEMI_BOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .color(theme.color(ThemeRole::Text))
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    )
                    .child(
                        label()
                            .text(format!(
                                "{} rules{}",
                                sheet.rule_count,
                                if sheet.system { " · system" } else { "" }
                            ))
                            .font_size(10.5)
                            .color(theme.color(ThemeRole::TextMuted))
                            .max_lines(1),
                    ),
            );
        }
    }

    let left = rect()
        .width(if is_narrow { Size::fill() } else { Size::px(220.0) })
        .height(if is_narrow { Size::px(120.0) } else { Size::fill() })
        .overflow(Overflow::Clip)
        .content(Content::Flex)
        .direction(Direction::Vertical)
        .child(
            rect().width(Size::fill()).padding(Gaps::new(6.0, 6.0, 4.0, 6.0)).child(
                TextField::new(filter)
                    .placeholder("Filter stylesheets…")
                    .padding(Gaps::new(3.0, 7.0, 3.0, 7.0))
                    .corner_radius(CornerRadius::new_all(5.0))
                    .background(theme.color(ThemeRole::Hover)),
            ),
        )
        .child(
            ScrollView::new()
                .width(Size::fill())
                .height(Size::flex(1.0))
                .child(list),
        );

    let active_text = snapshot
        .selected_stylesheet
        .as_deref()
        .and_then(|rid| snapshot.stylesheet_texts.get(rid))
        .cloned();
    let copy_css = active_text.clone().unwrap_or_default();

    let mut code = rect()
        .width(Size::fill())
        .padding(Gaps::new(6.0, 10.0, 10.0, 8.0))
        .spacing(1.0);
    if let Some(ref css) = active_text {
        for (idx, line_str) in css.lines().take(500).enumerate() {
            code = code.child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .spacing(10.0)
                    .child(
                        label()
                            .text(format!("{:>4}", idx + 1))
                            .width(Size::px(36.0))
                            .font_size(11.0)
                            .font_family("monospace")
                            .color(theme.color(ThemeRole::TextMuted))
                            .max_lines(1),
                    )
                    .child(
                        label()
                            .text(line_str.to_string())
                            .width(Size::flex(1.0))
                            .font_size(11.5)
                            .font_family("monospace")
                            .color(theme.color(ThemeRole::Text)),
                    ),
            );
        }
    } else {
        code = code.child(
            label()
                .text("Select a stylesheet to inspect its CSS source.")
                .font_size(12.0)
                .color(theme.color(ThemeRole::TextMuted)),
        );
    }

    let right = rect()
        .width(if is_narrow { Size::fill() } else { Size::flex(1.0) })
        .height(if is_narrow { Size::flex(1.0) } else { Size::fill() })
        .overflow(Overflow::Clip)
        .content(Content::Flex)
        .direction(Direction::Vertical)
        .child(
            rect()
                .width(Size::fill())
                .padding(Gaps::new(5.0, 10.0, 4.0, 10.0))
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .child(
                    label()
                        .text(
                            snapshot
                                .selected_stylesheet
                                .as_deref()
                                .and_then(|rid| snapshot.stylesheets.iter().find(|s| s.resource_id == rid))
                                .map(|s| s.href.clone().unwrap_or_else(|| s.display_name.clone()))
                                .unwrap_or_else(|| "Style Editor".to_string()),
                        )
                        .width(Size::flex(1.0))
                        .font_size(11.0)
                        .font_family("monospace")
                        .color(theme.color(ThemeRole::TextMuted))
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis),
                )
                .child(
                    GlassActionButton::new("Copy CSS")
                        .tone(GlassActionTone::Ghost)
                        .compact(true)
                        .on_press(move |_| copy_to_clipboard(copy_css.clone())),
                ),
        )
        .child(
            ScrollView::new()
                .width(Size::fill())
                .height(Size::flex(1.0))
                .child(code),
        );

    rect()
        .width(Size::fill())
        .height(Size::fill())
        .direction(if is_narrow {
            Direction::Vertical
        } else {
            Direction::Horizontal
        })
        .content(Content::Flex)
        .child(left)
        .child(
            rect()
                .width(if is_narrow { Size::fill() } else { Size::px(1.0) })
                .height(if is_narrow { Size::px(1.0) } else { Size::fill() })
                .background(theme.color(ThemeRole::Border)),
        )
        .child(right)
        .into_element()
}
