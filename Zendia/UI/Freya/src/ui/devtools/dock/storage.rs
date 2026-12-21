/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Storage Inspector panel: Cookies, Local Storage, Session Storage, and IndexedDB drill-down with Add, Delete,
//! Clear, filter search, and pretty-printed value preview.

use super::{copy_to_clipboard, subtab_pill};
use crate::devtools_client::{
    DevToolsClientCommand, DevToolsSessionController, DevToolsSnapshot, StorageEntry, StorageKind, pretty_print_if_json,
};
use crate::ui::devtools::{GlassActionButton, GlassActionTone};
use crate::ui::kit::{DEFAULT_OVERSCAN_PX, TextField, build_prefix_tops, compute_variable_window};
use crate::ui::theme::{ResolvedTheme, ThemeRole};
use freya::prelude::*;
use std::rc::Rc;
use std::sync::Arc;

const STORAGE_HEADER_HEIGHT: f32 = 28.0;
const STORAGE_ROW_HEIGHT: f32 = 28.0;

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

    let scroll = use_scroll_controller(ScrollConfig::default);
    let mut viewport_height = use_state(|| 360.0f32);

    if hosts.is_empty() {
        table = table.child(
            label()
                .text(format!("No {} data recorded for this tab.", active_kind.label()))
                .font_size(12.0)
                .color(theme.color(ThemeRole::TextMuted)),
        );
    } else {
        let mut flat_rows: Vec<StorageFlatRow> = Vec::new();
        let mut flat_heights: Vec<f32> = Vec::new();
        for host in hosts {
            let items = snapshot
                .storage_items
                .get(&(active_kind, host.clone()))
                .cloned()
                .unwrap_or_default();
            flat_rows.push(StorageFlatRow::Header {
                host: host.clone(),
                count: items.len(),
            });
            flat_heights.push(STORAGE_HEADER_HEIGHT);
            for item in items {
                if !q.is_empty()
                    && !item.name.to_ascii_lowercase().contains(&q)
                    && !item.value.to_ascii_lowercase().contains(&q)
                {
                    continue;
                }
                flat_rows.push(StorageFlatRow::Item(item));
                flat_heights.push(STORAGE_ROW_HEIGHT);
            }
        }
        let prefix_tops = Rc::new(build_prefix_tops(flat_heights));
        table = table.child(StorageVirtualList {
            rows: Rc::new(flat_rows),
            prefix_tops,
            scroll,
            viewport_height: *viewport_height.read(),
            active_kind,
            selected_name: ui.selected_row.read().as_ref().map(|(n, _)| n.clone()),
            selected_row: ui.selected_row,
            session,
            is_narrow,
            theme: theme.clone(),
        });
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
                                .child(table),
                        ),
                )
                .maybe_child(preview_pane),
        )
        .into_element()
}

#[derive(Clone, PartialEq)]
enum StorageFlatRow {
    Header { host: String, count: usize },
    Item(StorageEntry),
}

#[derive(Clone)]
struct StorageVirtualList {
    rows: Rc<Vec<StorageFlatRow>>,
    prefix_tops: Rc<Vec<f32>>,
    scroll: ScrollController,
    viewport_height: f32,
    active_kind: StorageKind,
    selected_name: Option<String>,
    selected_row: State<Option<(String, String)>>,
    session: Option<Arc<DevToolsSessionController>>,
    is_narrow: bool,
    theme: ResolvedTheme,
}

impl PartialEq for StorageVirtualList {
    fn eq(&self, other: &Self) -> bool {
        self.rows == other.rows
            && self.prefix_tops == other.prefix_tops
            && self.scroll == other.scroll
            && (self.viewport_height - other.viewport_height).abs() < 0.5
            && self.active_kind == other.active_kind
            && self.selected_name == other.selected_name
            && self.is_narrow == other.is_narrow
            && self.theme == other.theme
    }
}

impl Component for StorageVirtualList {
    fn render(&self) -> impl IntoElement {
        let (_, scroll_y): (i32, i32) = self.scroll.into();
        let win = compute_variable_window(&self.prefix_tops, scroll_y, self.viewport_height, DEFAULT_OVERSCAN_PX);
        let theme = &self.theme;
        let active_kind = self.active_kind;
        let mut slice = rect().width(Size::fill());
        for idx in win.range {
            match &self.rows[idx] {
                StorageFlatRow::Header { host, count } => {
                    let clear_sess = self.session.clone();
                    let clear_host = host.clone();
                    slice = slice.child(
                        rect()
                            .key(format!("st-hdr-{host}"))
                            .width(Size::fill())
                            .height(Size::px(STORAGE_HEADER_HEIGHT))
                            .padding(Gaps::new(0.0, 0.0, 2.0, 0.0))
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::center())
                            .spacing(8.0)
                            .child(
                                label()
                                    .text(format!("{host} ({count})"))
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
                }
                StorageFlatRow::Item(item) => {
                    let del_sess = self.session.clone();
                    let del_host = item.host.clone();
                    let del_key = if active_kind == StorageKind::Cookies {
                        item.unique_key.clone()
                    } else {
                        item.name.clone()
                    };
                    let is_sel = self.selected_name.as_deref() == Some(item.name.as_str());
                    let sel_name = item.name.clone();
                    let sel_val = item.value.clone();
                    let mut sel_state = self.selected_row;
                    let idb_sess = self.session.clone();
                    let idb_host = item.host.clone();
                    let idb_sub = item.idb_subpath.clone();

                    slice = slice.child(
                        rect()
                            .key(format!("st-{}-{}-{}", active_kind.label(), item.host, item.unique_key))
                            .width(Size::fill())
                            .height(Size::px(STORAGE_ROW_HEIGHT))
                            .padding(Gaps::new(0.0, 0.0, 4.0, 0.0))
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .height(Size::fill())
                                    .padding(Gaps::new(0.0, 8.0, 0.0, 8.0))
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
                                            .width(Size::px(if self.is_narrow { 100.0 } else { 160.0 }))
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
                                    .maybe_child((!item.extra.is_empty() && !self.is_narrow).then(|| {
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
                            ),
                    );
                }
            }
        }

        rect()
            .width(Size::fill())
            .maybe_child((win.top_spacer > 0.0).then(|| {
                rect()
                    .width(Size::fill())
                    .height(Size::px(win.top_spacer))
            }))
            .child(slice)
            .maybe_child((win.bottom_spacer > 0.0).then(|| {
                rect()
                    .width(Size::fill())
                    .height(Size::px(win.bottom_spacer))
            }))
    }
}
