/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Storage Inspector panel: Cookies, Local Storage, Session Storage, and IndexedDB drill-down with Add, Delete,
//! Clear, filter search, and pretty-printed value preview.

use super::{copy_to_clipboard, subtab_pill};
use crate::devtools_client::{
    DevToolsClientCommand, DevToolsSessionController, DevToolsSnapshot, StorageKind, pretty_print_if_json,
};
use crate::ui::devtools::{GlassActionButton, GlassActionTone};
use crate::ui::kit::TextField;
use crate::ui::theme::{ResolvedTheme, ThemeRole};
use freya::prelude::*;
use std::sync::Arc;

pub(super) struct StorageUiState {
    pub selected_kind: State<StorageKind>,
    pub filter: State<String>,
    pub selected_row: State<Option<(String, String)>>,
    pub add_name: State<String>,
    pub add_val: State<String>,
    pub add_open: State<bool>,
}

pub(super) fn render(
    theme: &ResolvedTheme,
    snapshot: &DevToolsSnapshot,
    session: Option<Arc<DevToolsSessionController>>,
    mut ui: StorageUiState,
    is_narrow: bool,
) -> Element {
    let active_kind = *ui.selected_kind.read();
    let q = ui.filter.read().trim().to_ascii_lowercase();
    let refresh_sess = session.clone();
    let add_open = *ui.add_open.read();

    let mut kind_bar = rect()
        .width(Size::fill())
        .padding(Gaps::new(5.0, 8.0, 4.0, 8.0))
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .cross_align(Alignment::center())
        .spacing(4.0)
        .overflow(Overflow::Clip);

    for &kind in StorageKind::ALL {
        let lbl = if is_narrow { kind.short_label() } else { kind.label() };
        kind_bar = kind_bar.child(subtab_pill(theme, lbl, kind == active_kind, move |_| {
            ui.selected_kind.set(kind);
            ui.selected_row.set(None);
        }));
    }

    let can_add = active_kind != StorageKind::IndexedDb;
    kind_bar = kind_bar
        .child(rect().width(Size::flex(1.0)))
        .maybe_child(can_add.then(|| {
            let mut ao = ui.add_open;
            GlassActionButton::new("+ Add")
                .tone(if add_open {
                    GlassActionTone::Primary
                } else {
                    GlassActionTone::Ghost
                })
                .compact(true)
                .on_press(move |_| ao.toggle())
        }))
        .child(
            GlassActionButton::new("Refresh")
                .tone(GlassActionTone::Ghost)
                .compact(true)
                .on_press(move |_| {
                    if let Some(ref sess) = refresh_sess {
                        sess.send(DevToolsClientCommand::RefreshStorage);
                    }
                }),
        );

    let hosts = snapshot.storage_hosts.get(&active_kind).cloned().unwrap_or_default();
    let first_host = hosts.first().cloned().unwrap_or_default();

    let add_form = (add_open && can_add && !first_host.is_empty()).then(|| {
        let s_add = session.clone();
        let host = first_host.clone();
        let mut an = ui.add_name;
        let mut av = ui.add_val;
        let mut ao = ui.add_open;
        rect()
            .width(Size::fill())
            .padding(Gaps::new(4.0, 8.0, 4.0, 8.0))
            .background(theme.color(ThemeRole::Hover))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(6.0)
            .child(
                rect().width(Size::px(140.0)).child(
                    TextField::new(an)
                        .placeholder("Key / Name")
                        .padding(Gaps::new(3.0, 6.0, 3.0, 6.0))
                        .corner_radius(CornerRadius::new_all(5.0))
                        .background(theme.color(ThemeRole::Surface)),
                ),
            )
            .child(
                rect().width(Size::flex(1.0)).child(
                    TextField::new(av)
                        .placeholder("Value")
                        .padding(Gaps::new(3.0, 6.0, 3.0, 6.0))
                        .corner_radius(CornerRadius::new_all(5.0))
                        .background(theme.color(ThemeRole::Surface)),
                ),
            )
            .child(
                GlassActionButton::new("Save")
                    .tone(GlassActionTone::Primary)
                    .compact(true)
                    .on_press(move |_| {
                        let k = an.peek().trim().to_string();
                        let v = av.peek().clone();
                        if !k.is_empty()
                            && let Some(ref s) = s_add
                        {
                            s.send(DevToolsClientCommand::AddStorageItem {
                                kind: active_kind,
                                host: host.clone(),
                                name: k,
                                value: v,
                            });
                            an.set(String::new());
                            av.set(String::new());
                            ao.set(false);
                        }
                    }),
            )
    });

    let filter_row = rect().width(Size::fill()).padding(Gaps::new(0.0, 8.0, 4.0, 8.0)).child(
        TextField::new(ui.filter)
            .placeholder("Filter storage keys or values…")
            .padding(Gaps::new(3.0, 7.0, 3.0, 7.0))
            .corner_radius(CornerRadius::new_all(5.0))
            .background(theme.color(ThemeRole::Hover)),
    );

    let mut table = rect()
        .width(Size::fill())
        .padding(Gaps::new(4.0, 8.0, 10.0, 8.0))
        .spacing(5.0);

    // IndexedDB breadcrumb back button when drilled into a database/objectStore
    if active_kind == StorageKind::IndexedDb
        && let Some((ref idb_host, ref idb_path)) = snapshot.idb_current_path
    {
        let s_back = session.clone();
        let h_back = idb_host.clone();
        table = table.child(
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .spacing(6.0)
                .child(
                    GlassActionButton::new("← Databases")
                        .tone(GlassActionTone::Secondary)
                        .compact(true)
                        .on_press(move |_| {
                            if let Some(ref s) = s_back {
                                s.send(DevToolsClientCommand::OpenIndexedDbPath {
                                    host: h_back.clone(),
                                    path: None,
                                });
                            }
                        }),
                )
                .child(
                    label()
                        .text(idb_path.clone())
                        .width(Size::flex(1.0))
                        .font_size(11.0)
                        .font_family("monospace")
                        .color(theme.color(ThemeRole::TextMuted))
                        .max_lines(1),
                ),
        );
    }

    if hosts.is_empty() {
        table = table.child(
            label()
                .text(format!("No {} data recorded for this tab.", active_kind.label()))
                .font_size(12.0)
                .color(theme.color(ThemeRole::TextMuted)),
        );
    } else {
        for host in hosts {
            let items = snapshot
                .storage_items
                .get(&(active_kind, host.clone()))
                .cloned()
                .unwrap_or_default();
            let clear_sess = session.clone();
            let clear_host = host.clone();
            table = table.child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .child(
                        label()
                            .text(format!("{host} ({})", items.len()))
                            .width(Size::flex(1.0))
                            .font_size(11.5)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(theme.color(ThemeRole::TextMuted))
                            .max_lines(1),
                    )
                    .child(
                        GlassActionButton::new("Clear")
                            .tone(GlassActionTone::Ghost)
                            .compact(true)
                            .on_press(move |_| {
                                if let Some(ref sess) = clear_sess {
                                    sess.send(DevToolsClientCommand::ClearStorage {
                                        kind: active_kind,
                                        host: clear_host.clone(),
                                    });
                                }
                            }),
                    ),
            );
            for item in items {
                if !q.is_empty()
                    && !item.name.to_ascii_lowercase().contains(&q)
                    && !item.value.to_ascii_lowercase().contains(&q)
                {
                    continue;
                }
                let del_sess = session.clone();
                let del_host = item.host.clone();
                let del_key = if active_kind == StorageKind::Cookies {
                    item.unique_key.clone()
                } else {
                    item.name.clone()
                };
                let is_sel = ui.selected_row.read().as_ref().is_some_and(|(n, _)| n == &item.name);
                let sel_name = item.name.clone();
                let sel_val = item.value.clone();
                let mut sel_state = ui.selected_row;
                let idb_sess = session.clone();
                let idb_host = item.host.clone();
                let idb_sub = item.idb_subpath.clone();

                table = table.child(
                    rect()
                        .key(format!("st-{}-{}-{}", active_kind.label(), item.host, item.unique_key))
                        .width(Size::fill())
                        .padding(Gaps::new(4.0, 8.0, 4.0, 8.0))
                        .corner_radius(CornerRadius::new_all(5.0))
                        .background(if is_sel {
                            theme.color(ThemeRole::Selection)
                        } else {
                            theme.color(ThemeRole::Hover)
                        })
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(8.0)
                        .cursor(CursorIcon::Pointer)
                        .on_press(move |_| {
                            if active_kind == StorageKind::IndexedDb
                                && let Some(ref sub) = idb_sub
                                && let Some(ref s) = idb_sess
                            {
                                s.send(DevToolsClientCommand::OpenIndexedDbPath {
                                    host: idb_host.clone(),
                                    path: Some(sub.clone()),
                                });
                            }
                            sel_state.set(Some((sel_name.clone(), sel_val.clone())));
                        })
                        .child(
                            label()
                                .text(item.name.clone())
                                .width(Size::px(if is_narrow { 100.0 } else { 160.0 }))
                                .font_size(11.5)
                                .font_family("monospace")
                                .font_weight(FontWeight::SEMI_BOLD)
                                .color(theme.color(ThemeRole::Info))
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis),
                        )
                        .child(
                            label()
                                .text(item.value.clone())
                                .width(Size::flex(1.0))
                                .font_size(11.5)
                                .font_family("monospace")
                                .color(theme.color(ThemeRole::Text))
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis),
                        )
                        .maybe_child((!item.extra.is_empty() && !is_narrow).then(|| {
                            label()
                                .text(item.extra.clone())
                                .font_size(10.5)
                                .color(theme.color(ThemeRole::TextMuted))
                                .max_lines(1)
                        }))
                        .child(
                            GlassActionButton::new("Delete")
                                .tone(GlassActionTone::Ghost)
                                .compact(true)
                                .on_press(move |e: Event<PressEventData>| {
                                    e.stop_propagation();
                                    if let Some(ref sess) = del_sess {
                                        sess.send(DevToolsClientCommand::RemoveStorageItem {
                                            kind: active_kind,
                                            host: del_host.clone(),
                                            name: del_key.clone(),
                                        });
                                    }
                                }),
                        ),
                );
            }
        }
    }

    let preview_pane = ui.selected_row.read().clone().map(|(k, v)| {
        let pretty = pretty_print_if_json(&v);
        let copy_v = v.clone();
        rect()
            .width(if is_narrow { Size::fill() } else { Size::px(260.0) })
            .height(if is_narrow { Size::px(110.0) } else { Size::fill() })
            .overflow(Overflow::Clip)
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(theme.color(ThemeRole::Border)),
            )
            .content(Content::Flex)
            .direction(Direction::Vertical)
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(5.0, 8.0, 4.0, 8.0))
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .child(
                        label()
                            .text(k)
                            .width(Size::flex(1.0))
                            .font_size(11.5)
                            .font_family("monospace")
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(theme.color(ThemeRole::Info))
                            .max_lines(1),
                    )
                    .child(
                        GlassActionButton::new("Copy")
                            .tone(GlassActionTone::Ghost)
                            .compact(true)
                            .on_press(move |_| copy_to_clipboard(copy_v.clone())),
                    ),
            )
            .child(
                ScrollView::new().width(Size::fill()).height(Size::flex(1.0)).child(
                    rect().width(Size::fill()).padding(Gaps::new(4.0, 8.0, 8.0, 8.0)).child(
                        label()
                            .text(pretty)
                            .font_size(11.0)
                            .font_family("monospace")
                            .color(theme.color(ThemeRole::Text)),
                    ),
                ),
            )
    });

    rect()
        .width(Size::fill())
        .height(Size::fill())
        .content(Content::Flex)
        .direction(Direction::Vertical)
        .child(kind_bar)
        .maybe_child(add_form)
        .child(filter_row)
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
                        .width(if is_narrow { Size::fill() } else { Size::flex(1.0) })
                        .height(if is_narrow { Size::flex(1.0) } else { Size::fill() })
                        .overflow(Overflow::Clip)
                        .child(ScrollView::new().width(Size::fill()).height(Size::fill()).child(table)),
                )
                .maybe_child(preview_pane),
        )
        .into_element()
}
