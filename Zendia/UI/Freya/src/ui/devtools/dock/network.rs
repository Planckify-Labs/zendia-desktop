/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Network Monitor panel: category filter pills, Persist Logs, inline waterfall timing bars, summary footer,
//! and tabbed detail inspector (Headers, Request, Response with pretty-printed JSON, Timings) + Copy as cURL.

use super::{copy_to_clipboard, subtab_pill};
use crate::devtools_client::{
    DevToolsClientCommand, DevToolsSessionController, DevToolsSnapshot, NetworkEntry, pretty_print_if_json,
};
use crate::ui::devtools::{GlassActionButton, GlassActionTone};
use crate::ui::kit::{DEFAULT_OVERSCAN_PX, TextField, compute_fixed_window};
use crate::ui::theme::{ResolvedTheme, ThemeRole};
use freya::prelude::*;
use std::rc::Rc;
use std::sync::Arc;

const NET_ROW_HEIGHT: f32 = 24.0;
const NET_ROW_GAP: f32 = 2.0;

const CATEGORIES: &[(&str, &str)] = &[
    ("all", "All"),
    ("html", "HTML"),
    ("css", "CSS"),
    ("js", "JS"),
    ("xhr", "XHR"),
    ("images", "Images"),
    ("media", "Media"),
    ("fonts", "Fonts"),
    ("other", "Other"),
];

pub(super) struct NetworkUiState {
    pub filter: State<String>,
    pub category: State<String>,
    pub detail_tab: State<u8>,
    pub scroll: ScrollController,
    pub viewport_height: State<f32>,
}

pub(super) fn render(
    theme: &ResolvedTheme,
    snapshot: &DevToolsSnapshot,
    session: Option<Arc<DevToolsSessionController>>,
    ui: NetworkUiState,
    is_narrow: bool,
) -> Element {
    let NetworkUiState {
        filter,
        mut category,
        mut detail_tab,
        scroll,
        mut viewport_height,
    } = ui;
    let query = filter.read().trim().to_ascii_lowercase();
    let active_cat = category.read().clone();
    let clear_sess = session.clone();
    let persist_sess = session.clone();
    let persist_on = snapshot.persist_logs;

    let mut cat_strip = rect()
        .width(Size::fill())
        .padding(Gaps::new(0.0, 8.0, 4.0, 8.0))
        .direction(Direction::Horizontal)
        .cross_align(Alignment::center())
        .spacing(3.0)
        .overflow(Overflow::Clip);
    for &(id, lbl) in CATEGORIES {
        let sel = active_cat == id;
        let id_str = id.to_string();
        cat_strip = cat_strip.child(subtab_pill(theme, lbl, sel, move |_| {
            category.set(id_str.clone());
        }));
    }

    let toolbar = rect()
        .width(Size::fill())
        .padding(Gaps::new(5.0, 8.0, 4.0, 8.0))
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .cross_align(Alignment::center())
        .spacing(6.0)
        .child(
            rect().width(Size::flex(1.0)).child(
                TextField::new(filter)
                    .placeholder("Filter URL, method, status, MIME…")
                    .padding(Gaps::new(3.0, 8.0, 3.0, 8.0))
                    .corner_radius(CornerRadius::new_all(6.0))
                    .background(theme.color(ThemeRole::Hover)),
            ),
        )
        .child(
            GlassActionButton::new(if persist_on { "Persist ✓" } else { "Persist" })
                .tone(if persist_on {
                    GlassActionTone::Primary
                } else {
                    GlassActionTone::Ghost
                })
                .compact(true)
                .on_press(move |_| {
                    if let Some(ref s) = persist_sess {
                        s.send(DevToolsClientCommand::SetPersistLogs(!persist_on));
                    }
                }),
        )
        .child(
            GlassActionButton::new("Clear")
                .tone(GlassActionTone::Ghost)
                .compact(true)
                .on_press(move |_| {
                    if let Some(ref sess) = clear_sess {
                        sess.send(DevToolsClientCommand::ClearNetwork);
                    }
                }),
        );

    let filtered: Vec<&NetworkEntry> = snapshot
        .network_entries
        .iter()
        .filter(|e| active_cat == "all" || e.category() == active_cat)
        .filter(|e| {
            query.is_empty()
                || e.url.to_ascii_lowercase().contains(&query)
                || e.method.to_ascii_lowercase().contains(&query)
                || e.mime_type.to_ascii_lowercase().contains(&query)
                || e.status.to_string().contains(&query)
        })
        .collect();

    let min_start = filtered
        .iter()
        .filter(|e| e.started_ms > 0)
        .map(|e| e.started_ms)
        .min()
        .unwrap_or(0);
    let max_end = filtered
        .iter()
        .map(|e| e.started_ms.saturating_sub(min_start) + e.total_time_ms as i64)
        .max()
        .unwrap_or(1)
        .max(1);

    let total_bytes: u64 = filtered.iter().map(|e| e.content_size).sum();
    let total_ms: u64 = filtered.iter().map(|e| e.total_time_ms).max().unwrap_or(0);

    let list_body: Element = if filtered.is_empty() {
        rect()
            .width(Size::fill())
            .padding(Gaps::new(2.0, 6.0, 8.0, 6.0))
            .child(
                label()
                    .text("No network requests recorded. Reload or interact with the page.")
                    .font_size(12.0)
                    .color(theme.color(ThemeRole::TextMuted)),
            )
            .into_element()
    } else {
        let entries: Rc<Vec<NetworkEntry>> = Rc::new(filtered.iter().copied().cloned().collect());
        NetworkVirtualList {
            entries,
            scroll,
            viewport_height: *viewport_height.read(),
            selected_actor: snapshot.selected_network_actor.clone(),
            session,
            min_start,
            max_end,
            is_narrow,
            theme: theme.clone(),
        }
        .into_element()
    };

    let dtab = *detail_tab.read();
    let detail_pane = snapshot
        .selected_network_actor
        .as_deref()
        .and_then(|a| snapshot.network_entries.iter().find(|e| e.actor == a))
        .map(|entry| {
            let url_copy = entry.url.clone();
            let curl_copy = entry.to_curl();
            let resp_copy = entry.response_body.clone().unwrap_or_default();

            let tab_bar = rect()
                .width(Size::fill())
                .padding(Gaps::new(5.0, 8.0, 4.0, 8.0))
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .spacing(4.0)
                .overflow(Overflow::Clip)
                .child(subtab_pill(theme, "Headers", dtab == 0, move |_| detail_tab.set(0)))
                .child(subtab_pill(theme, "Request", dtab == 1, move |_| detail_tab.set(1)))
                .child(subtab_pill(theme, "Response", dtab == 2, move |_| detail_tab.set(2)))
                .child(subtab_pill(theme, "Timings", dtab == 3, move |_| detail_tab.set(3)))
                .child(rect().width(Size::flex(1.0)))
                .child(
                    GlassActionButton::new("cURL")
                        .tone(GlassActionTone::Ghost)
                        .compact(true)
                        .on_press(move |_| copy_to_clipboard(curl_copy.clone())),
                );

            let mut body = rect()
                .width(Size::fill())
                .padding(Gaps::new(6.0, 10.0, 10.0, 10.0))
                .spacing(6.0);

            match dtab {
                0 => {
                    body = body
                        .child(
                            rect()
                                .width(Size::fill())
                                .direction(Direction::Horizontal)
                                .content(Content::Flex)
                                .cross_align(Alignment::center())
                                .spacing(6.0)
                                .child(
                                    label()
                                        .text(format!("{} {} ({})", entry.method, entry.url, entry.status))
                                        .width(Size::flex(1.0))
                                        .font_size(11.5)
                                        .font_family("monospace")
                                        .font_weight(FontWeight::SEMI_BOLD)
                                        .color(theme.color(ThemeRole::Text)),
                                )
                                .child(
                                    GlassActionButton::new("Copy URL")
                                        .tone(GlassActionTone::Ghost)
                                        .compact(true)
                                        .on_press(move |_| copy_to_clipboard(url_copy.clone())),
                                ),
                        )
                        .child(
                            label()
                                .text(format!("Response Headers ({})", entry.response_headers.len()))
                                .font_size(11.0)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .color(theme.color(ThemeRole::TextMuted)),
                        );
                    for (k, v) in &entry.response_headers {
                        body = body.child(header_row(theme, k, v));
                    }
                    body = body.child(
                        label()
                            .text(format!("Request Headers ({})", entry.request_headers.len()))
                            .font_size(11.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(theme.color(ThemeRole::TextMuted)),
                    );
                    for (k, v) in &entry.request_headers {
                        body = body.child(header_row(theme, k, v));
                    }
                }
                1 => {
                    if let Some((_, qs)) = entry.url.split_once('?')
                        && !qs.is_empty()
                    {
                        body = body.child(
                            label()
                                .text("Query Parameters")
                                .font_size(11.0)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .color(theme.color(ThemeRole::TextMuted)),
                        );
                        for pair in qs.split('&') {
                            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                            body = body.child(header_row(theme, k, v));
                        }
                    }
                    body = body.child(
                        label()
                            .text("Request Payload")
                            .font_size(11.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(theme.color(ThemeRole::TextMuted)),
                    );
                    let payload = entry
                        .request_body
                        .as_deref()
                        .map(pretty_print_if_json)
                        .unwrap_or_else(|| "No request body.".to_string());
                    body = body.child(
                        label()
                            .text(payload)
                            .font_size(11.0)
                            .font_family("monospace")
                            .color(theme.color(ThemeRole::Text)),
                    );
                }
                2 => {
                    if let Some(ref resp) = entry.response_body {
                        let formatted = if entry.response_is_base64 {
                            format!("[base64 payload, {} bytes]", resp.len())
                        } else {
                            pretty_print_if_json(resp).chars().take(4000).collect()
                        };
                        body = body
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .direction(Direction::Horizontal)
                                    .content(Content::Flex)
                                    .cross_align(Alignment::center())
                                    .child(
                                        label()
                                            .text(format!("{} · {}", entry.mime_type, format_bytes(entry.content_size)))
                                            .width(Size::flex(1.0))
                                            .font_size(11.0)
                                            .color(theme.color(ThemeRole::TextMuted)),
                                    )
                                    .child(
                                        GlassActionButton::new("Copy Body")
                                            .tone(GlassActionTone::Ghost)
                                            .compact(true)
                                            .on_press(move |_| copy_to_clipboard(resp_copy.clone())),
                                    ),
                            )
                            .child(
                                label()
                                    .text(formatted)
                                    .font_size(11.0)
                                    .font_family("monospace")
                                    .color(theme.color(ThemeRole::Text)),
                            );
                    } else {
                        body = body.child(
                            label()
                                .text("No response body available.")
                                .font_size(11.5)
                                .color(theme.color(ThemeRole::TextMuted)),
                        );
                    }
                }
                _ => {
                    if let Some(ref t) = entry.timings {
                        let total = t.total_time.max(1) as f32;
                        let phases = [
                            ("Blocked", t.blocked, theme.color(ThemeRole::TextMuted)),
                            ("DNS Lookup", t.dns, theme.color(ThemeRole::Info)),
                            ("Connecting", t.connect, theme.color(ThemeRole::Warning)),
                            ("TLS / SSL", t.ssl, theme.color(ThemeRole::Accent)),
                            ("Sending", t.send, theme.color(ThemeRole::Success)),
                            ("Waiting (TTFB)", t.wait, theme.color(ThemeRole::Info)),
                            ("Receiving", t.receive, theme.color(ThemeRole::Success)),
                        ];
                        for (name, ms, col) in phases {
                            let pct = ((ms.max(0) as f32 / total) * 140.0).clamp(2.0, 140.0);
                            body = body.child(
                                rect()
                                    .width(Size::fill())
                                    .direction(Direction::Horizontal)
                                    .content(Content::Flex)
                                    .cross_align(Alignment::center())
                                    .spacing(8.0)
                                    .child(
                                        label()
                                            .text(name)
                                            .width(Size::px(110.0))
                                            .font_size(11.0)
                                            .color(theme.color(ThemeRole::TextMuted)),
                                    )
                                    .child(
                                        rect()
                                            .width(Size::px(pct))
                                            .height(Size::px(8.0))
                                            .corner_radius(CornerRadius::new_all(3.0))
                                            .background(col),
                                    )
                                    .child(rect().width(Size::flex(1.0)))
                                    .child(
                                        label()
                                            .text(format!("{ms} ms"))
                                            .font_size(11.0)
                                            .font_family("monospace")
                                            .color(theme.color(ThemeRole::Text)),
                                    ),
                            );
                        }
                        body = body.child(
                            label()
                                .text(format!("Total: {} ms", t.total_time))
                                .font_size(11.5)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .font_family("monospace")
                                .color(theme.color(ThemeRole::Text)),
                        );
                    } else {
                        body = body.child(
                            label()
                                .text("Waiting for timing metrics…")
                                .font_size(11.5)
                                .color(theme.color(ThemeRole::TextMuted)),
                        );
                    }
                }
            }

            rect()
                .width(if is_narrow { Size::fill() } else { Size::flex(0.95) })
                .height(if is_narrow { Size::flex(1.0) } else { Size::fill() })
                .overflow(Overflow::Clip)
                .content(Content::Flex)
                .direction(Direction::Vertical)
                .border(
                    Border::new()
                        .width(1.0)
                        .alignment(BorderAlignment::Inner)
                        .fill(theme.color(ThemeRole::Border)),
                )
                .child(tab_bar)
                .child(
                    ScrollView::new()
                        .width(Size::fill())
                        .height(Size::flex(1.0))
                        .child(body),
                )
        });

    let footer = rect()
        .width(Size::fill())
        .padding(Gaps::new(3.0, 10.0, 3.0, 10.0))
        .background(theme.color(ThemeRole::Hover))
        .direction(Direction::Horizontal)
        .spacing(12.0)
        .child(
            label()
                .text(format!(
                    "{} / {} requests  ·  {}  ·  max {} ms",
                    filtered.len(),
                    snapshot.network_entries.len(),
                    format_bytes(total_bytes),
                    total_ms
                ))
                .font_size(11.0)
                .font_family("monospace")
                .color(theme.color(ThemeRole::TextMuted))
                .max_lines(1),
        );

    rect()
        .width(Size::fill())
        .height(Size::fill())
        .content(Content::Flex)
        .direction(Direction::Vertical)
        .child(toolbar)
        .child(cat_strip)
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
                .child(
                    rect()
                        .width(if is_narrow { Size::fill() } else { Size::flex(1.25) })
                        .height(if is_narrow { Size::flex(1.1) } else { Size::fill() })
                        .overflow(Overflow::Clip)
                        .on_sized(move |e: Event<SizedEventData>| {
                            let h = e.area.height();
                            if (*viewport_height.peek() - h).abs() > 1.0 {
                                viewport_height.set(h);
                            }
                        })
                        .child(
                            ScrollView::new_controlled(scroll)
                                .width(Size::fill())
                                .height(Size::fill())
                                .child(list_body),
                        ),
                )
                .maybe_child(detail_pane),
        )
        .child(footer)
        .into_element()
}

#[derive(Clone)]
struct NetworkVirtualList {
    entries: Rc<Vec<NetworkEntry>>,
    scroll: ScrollController,
    viewport_height: f32,
    selected_actor: Option<String>,
    session: Option<Arc<DevToolsSessionController>>,
    min_start: i64,
    max_end: i64,
    is_narrow: bool,
    theme: ResolvedTheme,
}

impl PartialEq for NetworkVirtualList {
    fn eq(&self, other: &Self) -> bool {
        self.entries == other.entries
            && self.scroll == other.scroll
            && (self.viewport_height - other.viewport_height).abs() < 0.5
            && self.selected_actor == other.selected_actor
            && self.min_start == other.min_start
            && self.max_end == other.max_end
            && self.is_narrow == other.is_narrow
            && self.theme == other.theme
    }
}

impl Component for NetworkVirtualList {
    fn render(&self) -> impl IntoElement {
        let (_, scroll_y): (i32, i32) = self.scroll.into();
        let win = compute_fixed_window(
            self.entries.len(),
            NET_ROW_HEIGHT,
            NET_ROW_GAP,
            scroll_y,
            self.viewport_height,
            DEFAULT_OVERSCAN_PX,
        );
        let theme = &self.theme;
        let mut slice = rect().width(Size::fill()).spacing(NET_ROW_GAP);
        for idx in win.range {
            let entry = &self.entries[idx];
            let selected = self.selected_actor.as_deref() == Some(entry.actor.as_str());
            let status_color = if entry.status >= 400 {
                theme.color(ThemeRole::Danger)
            } else if entry.status >= 300 {
                theme.color(ThemeRole::Warning)
            } else if entry.status > 0 {
                theme.color(ThemeRole::Success)
            } else {
                theme.color(ThemeRole::TextMuted)
            };
            let sel_sess = self.session.clone();
            let sel_actor = entry.actor.clone();
            let size_text = if entry.from_cache {
                "cached".to_string()
            } else {
                format_bytes(entry.content_size)
            };
            let rel_start = entry.started_ms.saturating_sub(self.min_start).max(0) as f32;
            let bar_w = 56.0f32;
            let left_px = ((rel_start / self.max_end as f32) * bar_w).clamp(0.0, bar_w - 4.0);
            let fill_px =
                (((entry.total_time_ms.max(1) as f32) / self.max_end as f32) * bar_w).clamp(4.0, bar_w - left_px);

            slice = slice.child(
                rect()
                    .key(format!("net-{}", entry.actor))
                    .width(Size::fill())
                    .height(Size::px(NET_ROW_HEIGHT))
                    .padding(Gaps::new(0.0, 6.0, 0.0, 6.0))
                    .corner_radius(CornerRadius::new_all(5.0))
                    .background(if selected {
                        theme.color(ThemeRole::Selection)
                    } else {
                        Color::TRANSPARENT
                    })
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(6.0)
                    .cursor(CursorIcon::Pointer)
                    .on_press(move |_| {
                        if let Some(ref sess) = sel_sess {
                            sess.send(DevToolsClientCommand::SelectNetwork {
                                actor: sel_actor.clone(),
                            });
                        }
                    })
                    .child(
                        label()
                            .text(if entry.status > 0 {
                                entry.status.to_string()
                            } else {
                                "…".to_string()
                            })
                            .width(Size::px(32.0))
                            .font_size(11.5)
                            .font_family("monospace")
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(status_color)
                            .max_lines(1),
                    )
                    .child(
                        label()
                            .text(entry.method.clone())
                            .width(Size::px(40.0))
                            .font_size(11.0)
                            .font_family("monospace")
                            .color(theme.color(ThemeRole::TextMuted))
                            .max_lines(1),
                    )
                    .child(
                        label()
                            .text(entry.url.clone())
                            .width(Size::flex(1.0))
                            .font_size(11.5)
                            .font_family("monospace")
                            .color(theme.color(ThemeRole::Text))
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    )
                    .maybe_child((!self.is_narrow).then(|| {
                        label()
                            .text(entry.category())
                            .width(Size::px(44.0))
                            .font_size(10.5)
                            .color(theme.color(ThemeRole::TextMuted))
                            .max_lines(1)
                    }))
                    .child(
                        label()
                            .text(size_text)
                            .width(Size::px(56.0))
                            .font_size(10.5)
                            .font_family("monospace")
                            .color(theme.color(ThemeRole::TextMuted))
                            .max_lines(1),
                    )
                    .child(
                        label()
                            .text(format!("{} ms", entry.total_time_ms))
                            .width(Size::px(46.0))
                            .font_size(10.5)
                            .font_family("monospace")
                            .color(theme.color(ThemeRole::TextMuted))
                            .max_lines(1),
                    )
                    .maybe_child((!self.is_narrow).then(|| {
                        rect()
                            .width(Size::px(bar_w))
                            .height(Size::px(10.0))
                            .corner_radius(CornerRadius::new_all(3.0))
                            .background(theme.color(ThemeRole::Hover))
                            .padding(Gaps::new(2.0, 0.0, 2.0, left_px))
                            .child(
                                rect()
                                    .width(Size::px(fill_px))
                                    .height(Size::px(6.0))
                                    .corner_radius(CornerRadius::new_all(2.0))
                                    .background(status_color),
                            )
                    })),
            );
        }

        rect()
            .width(Size::fill())
            .padding(Gaps::new(2.0, 6.0, 8.0, 6.0))
            .maybe_child((win.top_spacer > 0.0).then(|| rect().width(Size::fill()).height(Size::px(win.top_spacer))))
            .child(slice)
            .maybe_child(
                (win.bottom_spacer > 0.0).then(|| rect().width(Size::fill()).height(Size::px(win.bottom_spacer))),
            )
    }
}

fn header_row(theme: &ResolvedTheme, k: &str, v: &str) -> Element {
    rect()
        .width(Size::fill())
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .spacing(6.0)
        .child(
            label()
                .text(format!("{k}:"))
                .font_size(11.0)
                .font_family("monospace")
                .color(theme.color(ThemeRole::Info))
                .max_lines(1),
        )
        .child(
            label()
                .text(v.to_string())
                .width(Size::flex(1.0))
                .font_size(11.0)
                .font_family("monospace")
                .color(theme.color(ThemeRole::Text))
                .max_lines(2),
        )
        .into_element()
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}
