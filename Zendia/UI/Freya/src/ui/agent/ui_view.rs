/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Native interactive agent tables (`AgentTableCard`) and declared ModuleApi UI cards (`AgentDeclaredPageCard`).
//!
//! Matches `ZendiaAgentUiView` (`UV-01`, `UV-02`):
//! - Sortable columns with numeric detection, natural numeric string sorting (`natural_cmp`), and hover/focus states.
//! - Conditional search `TextField` filter when `>= 6` rows OR while the filter query is non-empty.
//! - Singular `"1 row"` vs `"{n} rows"` grammar and `Copy CSV` button with hover wash & `1.5 s` `"Copied"` state.
//! - Horizontal `ScrollView` with intrinsic column widths so wide tables never crush columns.
//! - Linked rows honor `row.tab_id` first (`Command::TabActivate`), then safe `http(s)://` `row.url` (`Command::TabNew`),
//!   with keyboard `Enter`/`Space` activation, `:focus-visible` ring, hover tint, and `1.6 s` fresh-row accent flash.

use crate::hub_adapter::HubTabAdapter;
use crate::ui::agent::markdown::copy_to_clipboard;
use crate::ui::core_view::use_core;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::{DeclaredUi, Icon, IconSize, TextField, focus_ring_border, mix_color, use_interactive_feedback};
use crate::ui::liquid_glass::Corners;
use crate::ui::page::PageSurface;
use crate::ui::theme::{ResolvedScheme, ResolvedTheme, ThemeRole, motion, use_theme};
use base64::Engine as _;
use freya::animation::*;
use freya::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use zendia_browser_core::agent::{
    AgentDeclaredPage, AgentHtmlPage, AgentTable, AgentTableRow, TableSort, filter_and_sort_indexed_rows,
    filter_and_sort_rows, is_empty_cell, is_number_column, table_to_csv,
};
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::{Conversation, ConversationId, StepId, StepKind, TabId};

fn is_safe_http_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// Estimates intrinsic minimum widths for each column so wide tables scroll horizontally cleanly (`UV-01`).
fn estimate_ui_table_col_widths(table: &AgentTable) -> Vec<f32> {
    let mut widths: Vec<f32> = table
        .columns
        .iter()
        .map(|col| (col.chars().count() as f32 * 7.5 + 34.0).clamp(84.0, 220.0))
        .collect();
    for row in &table.rows {
        for (idx, cell) in row.cells.iter().enumerate() {
            if idx < widths.len() {
                widths[idx] = widths[idx].max((cell.chars().count() as f32 * 6.8 + 22.0).clamp(84.0, 220.0));
            }
        }
    }
    widths
}

/// Native interactive sortable/filterable agent table card.
#[derive(Clone, PartialEq)]
pub struct AgentTableCard {
    pub table: AgentTable,
    key: DiffKey,
}

impl KeyExt for AgentTableCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl AgentTableCard {
    pub fn new(table: AgentTable) -> Self {
        Self {
            table,
            key: DiffKey::None,
        }
    }
}

impl Component for AgentTableCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let filter_query = use_state(String::new);
        let mut sort_state = use_state(|| None::<TableSort>);
        let mut copied = use_state(|| false);
        let mut seen_row_count = use_state(|| self.table.rows.len());
        let mut fresh_from = use_state(|| self.table.rows.len());
        let mut table_content_h = use_state(|| 0.0f32);

        let total_count = self.table.rows.len();
        if total_count > *seen_row_count.peek() {
            let prev = *seen_row_count.peek();
            fresh_from.set(prev);
            seen_row_count.set(total_count);
        } else if total_count < *seen_row_count.peek() {
            seen_row_count.set(total_count);
            fresh_from.set(total_count);
        }

        let query = filter_query.read().clone();
        let sort = *sort_state.read();
        let visible_rows = filter_and_sort_indexed_rows(&self.table, &query, sort);
        let shown_count = visible_rows.len();
        // UV-01: Keep filter input visible while query is non-empty even if rows drop below 6.
        let show_filter = total_count >= 6 || !query.is_empty();
        let numeric_cols: Vec<bool> = (0..self.table.columns.len())
            .map(|c| is_number_column(&self.table, c))
            .collect();
        let col_widths = estimate_ui_table_col_widths(&self.table);
        let total_table_w: f32 = col_widths.iter().sum();

        let card_bg = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(18, 255, 255, 255),
            ResolvedScheme::Light => Color::from_argb(185, 255, 255, 255),
        };
        let head_bg = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(24, 255, 255, 255),
            ResolvedScheme::Light => Color::from_argb(14, 20, 24, 38),
        };
        let border_col = theme.color(ThemeRole::BorderSubtle);
        let rule_col = theme.color(ThemeRole::MdRule);

        // UV-01: Singular "1 row" vs "N rows".
        let count_label = if !query.trim().is_empty() {
            format!("{shown_count} of {total_count}")
        } else if total_count == 1 {
            "1 row".to_string()
        } else {
            format!("{total_count} rows")
        };

        let is_copied = *copied.read();
        let table_for_csv = self.table.clone();
        let query_for_csv = query.clone();

        let header = rect()
            .width(Size::fill())
            .padding(Gaps::new(8.0, 10.0, 8.0, 10.0))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .main_align(Alignment::SpaceBetween)
            .spacing(8.0)
            .child(
                rect().width(Size::flex(1.0)).overflow(Overflow::Clip).child(
                    label()
                        .width(Size::fill())
                        .text(self.table.title.clone())
                        .font_size(12.5)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .color(theme.color(ThemeRole::Text))
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis),
                ),
            )
            .child(
                rect()
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .child(
                        label()
                            .text(count_label)
                            .font_size(11.0)
                            .color(theme.color(ThemeRole::TextMuted))
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    )
                    .child(CopyCsvButton {
                        copied: is_copied,
                        on_press: EventHandler::new(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            let rows = filter_and_sort_rows(&table_for_csv, &query_for_csv, sort);
                            let csv = table_to_csv(&table_for_csv.columns, &rows);
                            copy_to_clipboard(&csv);
                            copied.set(true);
                            spawn(async move {
                                timer(Duration::from_millis(1500)).await;
                                copied.set(false);
                            });
                        }),
                        key: DiffKey::None,
                    }),
            );

        let filter_bar = show_filter.then(|| {
            rect()
                .width(Size::fill())
                .padding(Gaps::new(0.0, 10.0, 8.0, 10.0))
                .font_size(12.0)
                .child(
                    TextField::new(filter_query)
                        .placeholder("Filter rows…")
                        .width(Size::fill())
                        .height(Size::px(26.0))
                        .padding(Gaps::new(3.0, 8.0, 3.0, 8.0))
                        .corner_radius(CornerRadius::new_all(6.0))
                        .border(theme.color(ThemeRole::Border), 0.5)
                        .focus_border(theme.color(ThemeRole::Accent), 1.0)
                        .color(theme.color(ThemeRole::Text))
                        .placeholder_color(theme.color(ThemeRole::TextMuted)),
                )
        });

        let mut col_header_row = rect()
            .width(Size::px(total_table_w))
            .min_width(Size::percent(100.0))
            .direction(Direction::Horizontal)
            .background(head_bg);

        for (col_idx, col_name) in self.table.columns.iter().enumerate() {
            let is_num = numeric_cols.get(col_idx).copied().unwrap_or(false);
            let cw = col_widths.get(col_idx).copied().unwrap_or(96.0);
            let indicator = match sort {
                Some(TableSort { column, descending }) if column == col_idx => {
                    if descending {
                        " \u{25bc}"
                    } else {
                        " \u{25b2}"
                    }
                }
                _ => "",
            };
            col_header_row = col_header_row.child(SortHeaderCell {
                label: format!("{col_name}{indicator}"),
                width: cw,
                numeric: is_num,
                on_press: EventHandler::new(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    let next = TableSort::toggle(*sort_state.peek(), col_idx);
                    sort_state.set(next);
                }),
                key: DiffKey::from(&format!("sort-col-{col_idx}")),
            });
        }

        let mut rows_col = rect().width(Size::px(total_table_w)).min_width(Size::percent(100.0));
        if visible_rows.is_empty() {
            rows_col = rows_col.child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(12.0, 10.0, 12.0, 10.0))
                    .center()
                    .child(
                        label()
                            .text("No matching rows")
                            .font_size(11.5)
                            .color(theme.color(ThemeRole::TextMuted)),
                    ),
            );
        } else {
            let fresh_threshold = *fresh_from.read();
            for (orig_idx, row) in visible_rows {
                let is_fresh = orig_idx >= fresh_threshold;
                let tab_id_opt = row.tab_id;
                let safe_url = row.url.as_ref().filter(|u| is_safe_http_url(u)).cloned();
                let core_act = core.clone();
                rows_col = rows_col
                    .child(rect().width(Size::fill()).height(Size::px(0.5)).background(rule_col))
                    .child(UiTableRowView {
                        row: row.clone(),
                        col_widths: col_widths.clone(),
                        numeric_cols: numeric_cols.clone(),
                        fresh: is_fresh,
                        on_activate: (tab_id_opt.is_some() || safe_url.is_some()).then(|| {
                            EventHandler::new(move |_| activate_table_row(&core_act, tab_id_opt, safe_url.as_deref()))
                        }),
                        key: DiffKey::from(&format!(
                            "ui-row-{orig_idx}-{}",
                            row.cells.first().map(String::as_str).unwrap_or("")
                        )),
                    });
            }
        }

        let note = self.table.note.as_ref().map(|n| {
            rect()
                .width(Size::fill())
                .padding(Gaps::new(6.0, 10.0, 8.0, 10.0))
                .child(
                    label()
                        .text(n.clone())
                        .font_size(11.0)
                        .color(theme.color(ThemeRole::TextMuted)),
                )
        });

        let est_table_h = ((shown_count.max(1) + 1) as f32 * 28.0 + 4.0).max(56.0);
        let scroll_table_h = {
            let m = *table_content_h.read();
            if m > 1.0 { m } else { est_table_h }
        };

        rect()
            .width(Size::fill())
            .corner_radius(CornerRadius::new_all(12.0))
            .overflow(Overflow::Clip)
            .background(card_bg)
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(border_col),
            )
            .child(header)
            .maybe_child(filter_bar)
            .child(rect().width(Size::fill()).height(Size::px(1.0)).background(border_col))
            .child(
                ScrollView::new()
                    .width(Size::fill())
                    .height(Size::px(scroll_table_h))
                    .direction(Direction::Horizontal)
                    .child(
                        rect()
                            .width(Size::px(total_table_w))
                            .min_width(Size::percent(100.0))
                            .on_sized(move |e: Event<SizedEventData>| {
                                let ch = e.area.size.height;
                                if ch > 1.0 && (ch - *table_content_h.peek()).abs() > 0.5 {
                                    table_content_h.set(ch);
                                }
                            })
                            .child(col_header_row)
                            .child(rows_col),
                    ),
            )
            .maybe_child(note)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

fn activate_table_row(core: &crate::ui::core_view::CoreView, tab_id: Option<TabId>, url: Option<&str>) {
    // UV-01: Try focusTab(row.tab_id) first, then openLink(row.url) for http/https URLs.
    if let Some(tid) = tab_id {
        core.invoke_or_log(Command::TabActivate { tab_id: tid });
        return;
    }
    if let Some(u) = url
        && is_safe_http_url(u)
    {
        core.invoke_or_log(Command::TabNew {
            url: Some(u.to_string()),
            after: None,
            activate: true,
        });
    }
}

#[derive(Clone, PartialEq)]
struct CopyCsvButton {
    copied: bool,
    on_press: EventHandler<Event<PressEventData>>,
    key: DiffKey,
}

impl KeyExt for CopyCsvButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for CopyCsvButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fb = use_interactive_feedback(true);
        let fb_liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let bg = fb.background(
            Color::TRANSPARENT,
            theme.rgba(ThemeRole::Border).with_alpha(0.35).to_color(),
            theme.rgba(ThemeRole::Border).with_alpha(0.50).to_color(),
        );
        let base_border = Border::new()
            .width(0.5)
            .alignment(BorderAlignment::Inner)
            .fill(theme.color(ThemeRole::Border));
        let border = focus_ring_border(matches!(focus(), Focus::Keyboard), &theme, base_border);
        let on_press = self.on_press.clone();

        fb_liquid.attach(
            rect()
                // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                .child(fb_liquid.lift_in(Corners::Fixed(6.0), Gaps::new(0.0, 10.0, 0.0, 10.0)))
                .a11y_id(a11y_id)
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt("Copy table as CSV")
                .height(Size::px(24.0))
                .padding(Gaps::new(0.0, 10.0, 0.0, 10.0))
                .corner_radius(CornerRadius::new_all(6.0))
                .background(bg)
                .border(border)
                .center()
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(fb.on_pointer_over())
                .on_pointer_out(fb.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| on_press.call(e))
                .child(
                    label()
                        .text(if self.copied { "Copied" } else { "Copy CSV" })
                        .font_size(12.0)
                        .font_weight(FontWeight::MEDIUM)
                        .color(if self.copied {
                            theme.color(ThemeRole::Success)
                        } else {
                            theme.color(ThemeRole::Text)
                        }),
                ),
            Some(fb),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct SortHeaderCell {
    label: String,
    width: f32,
    numeric: bool,
    on_press: EventHandler<Event<PressEventData>>,
    key: DiffKey,
}

impl KeyExt for SortHeaderCell {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for SortHeaderCell {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fb = use_interactive_feedback(true);
        let fb_liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let bg = fb.background(
            Color::TRANSPARENT,
            theme.rgba(ThemeRole::Text).with_alpha(0.06).to_color(),
            theme.rgba(ThemeRole::Text).with_alpha(0.12).to_color(),
        );
        let border = focus_ring_border(matches!(focus(), Focus::Keyboard), &theme, Border::new());
        let on_press = self.on_press.clone();

        fb_liquid.attach(
            rect()
                // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                .child(fb_liquid.lift_in(Corners::Fixed(0.0), Gaps::new(5.0, 8.0, 5.0, 8.0)))
                .a11y_id(a11y_id)
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(format!("Sort by {}", self.label))
                .width(Size::px(self.width))
                .overflow(Overflow::Clip)
                .padding(Gaps::new(5.0, 8.0, 5.0, 8.0))
                .background(bg)
                .border(border)
                .direction(Direction::Horizontal)
                .main_align(if self.numeric {
                    Alignment::end()
                } else {
                    Alignment::start()
                })
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(fb.on_pointer_over())
                .on_pointer_out(fb.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| on_press.call(e))
                .child(
                    label()
                        .text(self.label.clone())
                        .font_size(12.0)
                        .font_weight(FontWeight::BOLD)
                        .color(theme.color(ThemeRole::MdTableHead))
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis),
                ),
            Some(fb),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct UiTableRowView {
    row: AgentTableRow,
    col_widths: Vec<f32>,
    numeric_cols: Vec<bool>,
    fresh: bool,
    on_activate: Option<EventHandler<()>>,
    key: DiffKey,
}

impl KeyExt for UiTableRowView {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for UiTableRowView {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let is_linked = self.on_activate.is_some();
        let fb = use_interactive_feedback(is_linked);
        let fb_liquid = use_liquid_press(is_linked);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        // UV-01: 1.6s fresh-row accent flash when new rows arrive.
        let flash = use_animation_with_dependencies(&self.fresh, |conf, fresh| {
            if *fresh {
                conf.on_creation(OnCreation::Run);
            } else {
                conf.on_creation(OnCreation::Finish);
            }
            AnimNum::new(1.0, 0.0)
                .duration(Duration::from_millis(1600))
                .ease(Ease::Out)
                .function(motion::css_ease_out_fn())
        });

        let flash_t = if self.fresh {
            flash.get().value().clamp(0.0, 1.0)
        } else {
            0.0
        };
        let rest_bg = if flash_t > 0.01 {
            theme.rgba(ThemeRole::Accent).with_alpha(0.28 * flash_t).to_color()
        } else {
            Color::TRANSPARENT
        };
        let hover_bg = theme.rgba(ThemeRole::Accent).with_alpha(0.10).to_color();
        let press_bg = theme.rgba(ThemeRole::Accent).with_alpha(0.18).to_color();
        let bg = if is_linked {
            fb.background(rest_bg, hover_bg, press_bg)
        } else {
            mix_color(Color::TRANSPARENT, rest_bg, 1.0)
        };
        let border = focus_ring_border(is_linked && matches!(focus(), Focus::Keyboard), &theme, Border::new());
        let on_press = self.on_activate.clone();
        let on_key = self.on_activate.clone();

        let mut row_el = fb_liquid.attach(
            rect()
                // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                .child(fb_liquid.lift(Corners::Fixed(0.0)))
                .a11y_id(a11y_id)
                .a11y_focusable(is_linked)
                .a11y_role(if is_linked {
                    AccessibilityRole::Button
                } else {
                    AccessibilityRole::Row
                })
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .cross_align(Alignment::start())
                .background(bg)
                .border(border)
                .cursor(if is_linked {
                    CursorIcon::Pointer
                } else {
                    CursorIcon::Default
                })
                .on_pointer_over(fb.on_pointer_over())
                .on_pointer_out(fb.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    if let Some(act) = &on_press {
                        e.stop_propagation();
                        act.call(());
                    }
                })
                .on_key_down(move |e: Event<KeyboardEventData>| {
                    if let Some(act) = &on_key
                        && (e.key == Key::Named(NamedKey::Enter) || matches!(&e.key, Key::Character(c) if c == " "))
                    {
                        e.stop_propagation();
                        e.prevent_default();
                        act.call(());
                    }
                }),
            Some(fb),
        );

        for (col_idx, cw) in self.col_widths.iter().copied().enumerate() {
            let raw_val = self.row.cells.get(col_idx).map(String::as_str).unwrap_or("");
            let is_num = self.numeric_cols.get(col_idx).copied().unwrap_or(false);
            let empty = is_empty_cell(raw_val);
            let display = if empty {
                "\u{2014}".to_string()
            } else {
                raw_val.to_string()
            };
            let text_col = if empty {
                theme.color(ThemeRole::TextMuted)
            } else if col_idx == 0 && is_linked {
                theme.color(ThemeRole::MdLink)
            } else {
                theme.color(ThemeRole::Text)
            };
            row_el = row_el.child(
                rect()
                    .width(Size::px(cw))
                    .overflow(Overflow::Clip)
                    .padding(Gaps::new(5.0, 8.0, 5.0, 8.0))
                    .direction(Direction::Horizontal)
                    .main_align(if is_num { Alignment::end() } else { Alignment::start() })
                    .child(
                        label()
                            .text(display)
                            .font_size(12.0)
                            .color(text_col)
                            .max_lines(2)
                            .text_overflow(TextOverflow::Ellipsis),
                    ),
            );
        }

        row_el
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Native card rendering an agent-published declarative [`zendia_module_api::ui::UiNode`] tree via [`DeclaredUi`].
#[derive(Clone, PartialEq)]
pub struct AgentDeclaredPageCard {
    pub page: AgentDeclaredPage,
    key: DiffKey,
}

impl KeyExt for AgentDeclaredPageCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl AgentDeclaredPageCard {
    pub fn new(page: AgentDeclaredPage) -> Self {
        Self {
            page,
            key: DiffKey::None,
        }
    }
}

impl Component for AgentDeclaredPageCard {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let card_bg = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(18, 255, 255, 255),
            ResolvedScheme::Light => Color::from_argb(190, 255, 255, 255),
        };
        let border_col = theme.color(ThemeRole::BorderSubtle);

        rect()
            .width(Size::fill())
            .corner_radius(CornerRadius::new_all(12.0))
            .overflow(Overflow::Clip)
            .background(card_bg)
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(border_col),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(8.0, 10.0, 8.0, 10.0))
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .main_align(Alignment::SpaceBetween)
                    .spacing(8.0)
                    .child(
                        rect()
                            .width(Size::flex(1.0))
                            .overflow(Overflow::Clip)
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::center())
                            .spacing(6.0)
                            .child(Icon::new("sparkles").size(IconSize::Regular).role(ThemeRole::Accent))
                            .child(
                                rect().width(Size::flex(1.0)).overflow(Overflow::Clip).child(
                                    label()
                                        .width(Size::fill())
                                        .text(self.page.title.clone())
                                        .font_size(12.5)
                                        .font_weight(FontWeight::SEMI_BOLD)
                                        .color(theme.color(ThemeRole::Text))
                                        .max_lines(1)
                                        .text_overflow(TextOverflow::Ellipsis),
                                ),
                            ),
                    )
                    .maybe_child(self.page.draft.then(|| {
                        label()
                            .text("building…")
                            .font_size(11.0)
                            .color(theme.color(ThemeRole::TextMuted))
                    })),
            )
            .child(rect().width(Size::fill()).height(Size::px(1.0)).background(border_col))
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(10.0, 10.0, 10.0, 10.0))
                    .child(DeclaredUi::new(self.page.root.clone())),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

// ============================================================================
// Sandboxed HTML `ui_show` view (`ZendiaAgentUi.sys.mjs` + `ZendiaAgentUiView`)
// ============================================================================

const UI_CDNS: &str = "https://cdnjs.cloudflare.com https://esm.sh https://cdn.jsdelivr.net https://unpkg.com";

const PAGE_CSP: &str = "default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval' https://cdnjs.cloudflare.com https://esm.sh https://cdn.jsdelivr.net https://unpkg.com; style-src 'unsafe-inline' https://cdnjs.cloudflare.com https://esm.sh https://cdn.jsdelivr.net https://unpkg.com; font-src data: https://cdnjs.cloudflare.com https://esm.sh https://cdn.jsdelivr.net https://unpkg.com; img-src data: blob: https:; media-src data: blob: https:; connect-src https://cdnjs.cloudflare.com https://esm.sh https://cdn.jsdelivr.net https://unpkg.com; worker-src blob:; frame-src 'none'; form-action 'none'; base-uri 'none'";

const PREVIEW_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src data: blob: https:; font-src data:";

/// CSP for the outer `data:text/html` shell document hosting `<iframe sandbox="allow-scripts" srcdoc="...">`.
/// In HTML/W3C CSP, an `about:srcdoc` iframe inherits its parent document's CSP list in addition to its own
/// `<meta>` CSP (`ZendiaAgentUi.sys.mjs`: "The frame inherits the shell's CSP, so the shell's is the page's").
/// Therefore the shell must grant the same directives as the inner frame (replacing `frame-src 'none'` with
/// `frame-src about:; child-src about:`), while the inner `frame_doc` still enforces `frame-src 'none'`.
const SHELL_PAGE_CSP: &str = "default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval' https://cdnjs.cloudflare.com https://esm.sh https://cdn.jsdelivr.net https://unpkg.com; style-src 'unsafe-inline' https://cdnjs.cloudflare.com https://esm.sh https://cdn.jsdelivr.net https://unpkg.com; font-src data: https://cdnjs.cloudflare.com https://esm.sh https://cdn.jsdelivr.net https://unpkg.com; img-src data: blob: https:; media-src data: blob: https:; connect-src https://cdnjs.cloudflare.com https://esm.sh https://cdn.jsdelivr.net https://unpkg.com; worker-src blob:; frame-src about:; child-src about:; form-action 'none'; base-uri 'none'";

const SHELL_PREVIEW_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src data: blob: https:; font-src data:; frame-src about:; child-src about:";

/// Bootstrapper injected into non-draft `frame_doc` `<head>` before `page.js` runs (`ZendiaUiChild.sys.mjs` parity):
/// freezes `window.zendia = { sendPrompt, openLink, focusTab }` with user-gesture validation, intercepts `<a href>`
/// clicks to open in new tabs, and reports intrinsic content height via `ResizeObserver` to the parent shell bridge.
const BRIDGE_BOOTSTRAP_JS: &str = r##"(() => {
  if (window.zendia) return;
  let lastClickAt = 0;
  window.addEventListener("pointerdown", e => { if (e.isTrusted) lastClickAt = Date.now(); }, true);
  window.addEventListener("keydown", e => {
    if (e.isTrusted && (e.key === "Enter" || e.key === " ")) lastClickAt = Date.now();
  }, true);
  const hasUserGesture = () => {
    try {
      if (navigator.userActivation && navigator.userActivation.isActive) return true;
    } catch (_) {}
    return Date.now() - lastClickAt < 2500;
  };
  const post = payload => {
    try {
      window.parent.postMessage(Object.assign({ __zendia_ui: true }, payload), "*");
    } catch (_) {}
  };
  const zendia = Object.freeze({
    sendPrompt(text) {
      if (!hasUserGesture()) return Promise.reject(new Error("sendPrompt requires a user click"));
      const s = typeof text === "string" ? text.trim() : "";
      if (!s) return Promise.reject(new Error("sendPrompt requires non-empty text"));
      post({ action: "prompt", text: s.slice(0, 8000) });
      return Promise.resolve({ ok: true });
    },
    openLink(url) {
      if (!hasUserGesture()) return Promise.reject(new Error("openLink requires a user click"));
      const s = typeof url === "string" ? url.trim() : "";
      if (!/^https?:\/\//i.test(s)) return Promise.reject(new Error("openLink requires an http(s) URL"));
      post({ action: "open", url: s });
      return Promise.resolve({ ok: true });
    },
    focusTab(tab) {
      if (!hasUserGesture()) return Promise.reject(new Error("focusTab requires a user click"));
      const raw = typeof tab === "number" ? String(tab) : (typeof tab === "string" ? tab.trim() : "");
      const m = /^t?(\d+)$/i.exec(raw);
      if (!m) return Promise.reject(new Error("focusTab requires a tab id"));
      post({ action: "focus", tab: Number(m[1]) });
      return Promise.resolve({ ok: true });
    },
  });
  Object.defineProperty(window, "zendia", { value: zendia, configurable: false, writable: false });

  document.addEventListener("click", e => {
    if (e.defaultPrevented || e.button !== 0) return;
    const el = e.target && e.target.closest ? e.target.closest("a[href]") : null;
    if (!el) return;
    const rawHref = el.getAttribute("href") || "";
    if (rawHref.startsWith("#")) return;
    e.preventDefault();
    if (/^https?:\/\//i.test(rawHref.trim())) {
      post({ action: "open", url: rawHref.trim() });
    }
  });

  let lastSentH = 0;
  const reportHeight = () => {
    const de = document.documentElement;
    const body = document.body;
    if (!de) return;
    const h = Math.ceil(Math.max(
      body ? body.scrollHeight : 0,
      body ? body.getBoundingClientRect().height : 0,
      de.getBoundingClientRect().height || 0
    ));
    if (h >= 24 && Math.abs(h - lastSentH) >= 2) {
      lastSentH = h;
      post({ action: "height", height: Math.min(900, Math.max(48, h)) });
    }
  };
  window.addEventListener("message", ev => {
    if (ev && ev.data && ev.data.__zendia_ui_ping) {
      lastSentH = 0;
      reportHeight();
    }
  });
  const startMeasure = () => {
    reportHeight();
    if (typeof ResizeObserver === "function") {
      const ro = new ResizeObserver(() => reportHeight());
      if (document.body) ro.observe(document.body);
      else if (document.documentElement) ro.observe(document.documentElement);
    }
    window.addEventListener("load", () => { lastSentH = 0; reportHeight(); });
    setTimeout(reportHeight, 60);
    setTimeout(reportHeight, 300);
  };
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", startMeasure, { once: true });
  } else {
    startMeasure();
  }
})();"##;

const IMPORTMAP_JSON: &str = r#"{"imports":{"three":"https://esm.sh/three","three/":"https://esm.sh/three/","gsap":"https://esm.sh/gsap","gsap/":"https://esm.sh/gsap/","d3":"https://esm.sh/d3","d3/":"https://esm.sh/d3/","chart.js":"https://esm.sh/chart.js","chart.js/":"https://esm.sh/chart.js/"}}"#;

const SVG_HUES: &[(&str, &str)] = &[
    ("purple", "purple"),
    ("teal", "teal"),
    ("coral", "orange"),
    ("pink", "pink"),
    ("gray", "muted"),
    ("blue", "blue"),
    ("green", "green"),
    ("amber", "yellow"),
    ("red", "red"),
];

fn svg_classes_css() -> String {
    let mut out = String::new();
    for (name, hue) in SVG_HUES {
        let c = format!("c-{name}");
        let color = format!("var(--zendia-{hue})");
        out.push_str(&format!(
            "\n.{c} {{ --c-fill: color-mix(in srgb, {color} 16%, var(--zendia-base)); --c-stroke: {color}; --c-text: color-mix(in srgb, {color} 55%, var(--zendia-text)); }}\n\
             svg .{c} > rect, svg .{c} > circle, svg .{c} > ellipse, svg .{c} > path, svg .{c} > polygon,\n\
             svg rect.{c}, svg circle.{c}, svg ellipse.{c}, svg path.{c}, svg polygon.{c} {{ fill: var(--c-fill); stroke: var(--c-stroke); }}\n\
             svg .{c} text.th, svg .{c} text.t {{ fill: var(--c-text); }}\n\
             svg .{c} text.ts {{ fill: var(--c-stroke); }}"
        ));
    }
    out
}

fn base_css() -> String {
    format!(
        r#"
:root {{
  color-scheme: light dark;
  --color-background-primary: var(--zendia-base);
  --color-background-secondary: var(--zendia-raised);
  --color-background-tertiary: color-mix(in srgb, var(--zendia-raised) 55%, var(--zendia-base));
  --color-background-info: color-mix(in srgb, var(--zendia-blue) 16%, var(--zendia-base));
  --color-background-danger: color-mix(in srgb, var(--zendia-red) 16%, var(--zendia-base));
  --color-background-success: color-mix(in srgb, var(--zendia-green) 16%, var(--zendia-base));
  --color-background-warning: color-mix(in srgb, var(--zendia-yellow) 16%, var(--zendia-base));
  --color-text-primary: var(--zendia-text);
  --color-text-secondary: var(--zendia-muted);
  --color-text-tertiary: color-mix(in srgb, var(--zendia-muted) 75%, var(--zendia-base));
  --color-text-info: var(--zendia-blue);
  --color-text-danger: var(--zendia-red);
  --color-text-success: var(--zendia-green);
  --color-text-warning: var(--zendia-yellow);
  --color-border-primary: color-mix(in srgb, var(--zendia-text) 45%, transparent);
  --color-border-secondary: var(--zendia-border);
  --color-border-tertiary: color-mix(in srgb, var(--zendia-border) 70%, transparent);
  --color-border-info: var(--zendia-blue);
  --color-border-danger: var(--zendia-red);
  --color-border-success: var(--zendia-green);
  --color-border-warning: var(--zendia-yellow);
  --color-accent: var(--zendia-accent);
  --font-sans: system-ui, -apple-system, "Segoe UI", Roboto, sans-serif;
  --font-serif: Georgia, "Times New Roman", serif;
  --font-mono: ui-monospace, "SF Mono", "Fira Code", monospace;
  --border-radius-md: 8px;
  --border-radius-lg: 12px;
  --border-radius-xl: 16px;
  --p: var(--color-text-primary);
  --s: var(--color-text-secondary);
  --t: var(--color-text-tertiary);
  --bg2: var(--color-background-secondary);
  --b: var(--color-border-tertiary);
}}
* {{ box-sizing: border-box; margin: 0; }}
html {{ background: var(--color-background-primary); scrollbar-width: thin; scrollbar-color: color-mix(in srgb, var(--zendia-scrollbar) 45%, transparent) transparent; }}
body {{ padding: 12px 14px; font: 14px/1.55 var(--font-sans); color: var(--color-text-primary); overflow-wrap: break-word; }}
h1, h2, h3, h4 {{ font-size: 1em; font-weight: 600; line-height: 1.3; margin-bottom: 6px; }}
p, ul, ol, table, figure {{ margin-bottom: 8px; }}
ul, ol {{ padding-inline-start: 1.4em; }}
small, .muted {{ color: var(--color-text-secondary); }}
code, pre {{ font-family: var(--font-mono); font-size: 0.92em; }}
img, svg, canvas, video {{ max-width: 100%; height: auto; }}
button {{
  font: inherit; font-size: 13px; padding: 5px 14px;
  border: 0.5px solid var(--color-border-secondary); border-radius: var(--border-radius-md);
  background: transparent; color: var(--color-text-primary); cursor: pointer;
  transition: background 0.15s, transform 0.1s;
}}
button:hover {{ background: var(--color-background-secondary); }}
button:active {{ transform: scale(0.98); }}
button:disabled {{ opacity: 0.5; cursor: default; }}
input[type="text"], input[type="number"], input[type="email"], input[type="search"], input[type="date"], textarea, select {{
  font: inherit; font-size: 13px; padding: 5px 10px; height: 32px;
  border: 0.5px solid var(--color-border-tertiary); border-radius: var(--border-radius-md);
  background: var(--color-background-primary); color: var(--color-text-primary);
}}
input:hover, textarea:hover, select:hover {{ border-color: var(--color-border-secondary); }}
:focus-visible {{ outline: 2px solid var(--color-accent); outline-offset: 1px; }}
textarea {{ height: auto; min-height: 72px; resize: vertical; }}
input::placeholder, textarea::placeholder {{ color: var(--color-text-tertiary); }}
input[type="range"], input[type="checkbox"], input[type="radio"], progress {{ accent-color: var(--color-accent); }}
label {{ color: var(--color-text-secondary); font-size: 13px; }}
a {{ color: var(--color-text-info); text-decoration: none; }}
a:hover {{ text-decoration: underline; }}
table {{ border-collapse: collapse; font-size: 13px; }}
th, td {{ padding: 4px 8px; border-bottom: 0.5px solid var(--color-border-tertiary); text-align: start; }}
th {{ color: var(--color-text-secondary); font-weight: 600; }}
svg text.t {{ font: 400 14px var(--font-sans); fill: var(--p); }}
svg text.ts {{ font: 400 12px var(--font-sans); fill: var(--s); }}
svg text.th {{ font: 500 14px var(--font-sans); fill: var(--p); }}
svg .box > rect, svg .box > circle, svg .box > ellipse {{ fill: var(--bg2); stroke: var(--b); }}
svg .node {{ cursor: pointer; }}
svg .node:hover {{ opacity: 0.8; }}
svg .arr {{ stroke: var(--s); stroke-width: 1.5; fill: none; }}
svg .leader {{ stroke: var(--t); stroke-width: 0.5; stroke-dasharray: 4 4; fill: none; }}
@media (prefers-reduced-motion: reduce) {{
  *, *::before, *::after {{ animation-duration: 0.01ms !important; animation-iteration-count: 1 !important; transition: none !important; }}
}}
{}
"#,
        svg_classes_css()
    )
}

fn color_hex(c: Color) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
}

fn theme_css_variables(theme: &ResolvedTheme) -> String {
    let dark = theme.scheme == ResolvedScheme::Dark;
    let pairs: [(&str, String); 14] = [
        ("--zendia-base", color_hex(theme.color(ThemeRole::Surface))),
        ("--zendia-raised", color_hex(theme.color(ThemeRole::SurfaceRaised))),
        ("--zendia-text", color_hex(theme.color(ThemeRole::Text))),
        ("--zendia-muted", color_hex(theme.color(ThemeRole::TextMuted))),
        ("--zendia-border", color_hex(theme.color(ThemeRole::Border))),
        ("--zendia-accent", color_hex(theme.color(ThemeRole::Accent))),
        ("--zendia-scrollbar", color_hex(theme.color(ThemeRole::TextMuted))),
        ("--zendia-blue", if dark { "#89b4fa".into() } else { "#1e66f5".into() }),
        ("--zendia-teal", if dark { "#94e2d5".into() } else { "#179299".into() }),
        ("--zendia-green", if dark { "#a6e3a1".into() } else { "#40a02b".into() }),
        (
            "--zendia-yellow",
            if dark { "#f9e2af".into() } else { "#df8e1d".into() },
        ),
        (
            "--zendia-orange",
            if dark { "#fab387".into() } else { "#fe640b".into() },
        ),
        ("--zendia-red", if dark { "#f38ba8".into() } else { "#d20f39".into() }),
        (
            "--zendia-purple",
            if dark { "#cba6f7".into() } else { "#8839ef".into() },
        ),
    ];
    let pink = if dark { "#f5c2e7" } else { "#ea76cb" };
    let mut vars = pairs
        .iter()
        .map(|(k, v)| format!("{k}: {v};"))
        .collect::<Vec<_>>()
        .join("\n  ");
    vars.push_str(&format!("\n  --zendia-pink: {pink};"));
    vars
}

fn escape_end_tag(text: &str, tag: &str) -> String {
    let needle = format!("</{tag}");
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find(&needle) {
        let idx = pos + rel;
        out.push_str(&text[pos..idx]);
        out.push_str("<\\/");
        out.push_str(&text[idx + 2..idx + needle.len()]);
        pos = idx + needle.len();
    }
    out.push_str(&text[pos..]);
    out
}

fn escape_attr(text: &str) -> String {
    text.replace('&', "&amp;").replace('"', "&quot;")
}

fn strip_partial_html(html: &str) -> String {
    let mut s = html.to_string();
    if let Some(last_lt) = s.rfind('<')
        && !s[last_lt..].contains('>')
    {
        s.truncate(last_lt);
    }
    for tag in ["style", "script", "head"] {
        loop {
            let lower = s.to_ascii_lowercase();
            let open_pat = format!("<{tag}");
            let Some(start) = lower.find(&open_pat) else {
                break;
            };
            let close_pat = format!("</{tag}>");
            if let Some(rel_end) = lower[start..].find(&close_pat) {
                s.replace_range(start..start + rel_end + close_pat.len(), "");
            } else {
                s.truncate(start);
                break;
            }
        }
    }
    s
}

/// Builds the sandboxed `data:text/html;charset=utf-8;base64,...` document for an agent `ui_show` HTML page,
/// matching `ZendiaAgentUi.sys.mjs`'s `pageDocument` / `frameDocument` / `dataAddress`.
pub fn build_agent_html_data_url(page: &AgentHtmlPage, theme: &ResolvedTheme) -> String {
    let _ = UI_CDNS;
    let preview = page.draft;
    let csp = if preview { PREVIEW_CSP } else { PAGE_CSP };
    let shell_csp = if preview { SHELL_PREVIEW_CSP } else { SHELL_PAGE_CSP };
    let vars = theme_css_variables(theme);
    let importmap = if preview {
        String::new()
    } else {
        format!("<script type=\"importmap\">{IMPORTMAP_JSON}</script><script>{BRIDGE_BOOTSTRAP_JS}</script>")
    };
    let extra_css = if page.css.is_empty() {
        String::new()
    } else {
        format!("<style>{}</style>", escape_end_tag(&page.css, "style"))
    };
    let body = if preview {
        strip_partial_html(&page.html)
    } else {
        page.html.clone()
    };
    let script = if !preview && !page.js.is_empty() {
        format!("<script>{}</script>", escape_end_tag(&page.js, "script"))
    } else {
        String::new()
    };
    let frame_doc = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"{csp}\"><meta name=\"color-scheme\" content=\"light dark\">{importmap}<style>:root {{\n  {vars}\n}}{}</style>{extra_css}</head><body>{body}{script}</body></html>",
        base_css()
    );
    let iframe_sandbox = if preview { "" } else { "allow-scripts" };
    let shell_doc = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"{shell_csp}\"><style>html, body {{ margin: 0; height: 100%; overflow: hidden; }} iframe {{ display: block; width: 100%; height: 100%; border: 0; }}</style></head><body><iframe sandbox=\"{iframe_sandbox}\" srcdoc=\"{}\"></iframe></body></html>",
        escape_attr(&frame_doc)
    );
    let encoded = base64::engine::general_purpose::STANDARD.encode(shell_doc.as_bytes());
    format!("data:text/html;charset=utf-8;base64,{encoded}")
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AgentUiViewEntry {
    view_id: u64,
    revision: u64,
    scheme: ResolvedScheme,
    draft: bool,
    page_id: String,
}

type AgentUiViewMap = HashMap<(ConversationId, StepId), AgentUiViewEntry>;

/// Window-local registry mapping each `(ConversationId, StepId)` to its auxiliary Hub view id and last rendered
/// `(revision, scheme, draft, page_id)` so sandboxed `ui_show` pages stay live, reuse their view when drafts finalize,
/// and destroy their Hub view when conversations or steps are removed.
#[derive(Clone, Copy)]
pub struct AgentUiViewRegistry {
    adapter: State<Option<Arc<HubTabAdapter>>>,
    views: State<AgentUiViewMap>,
}

impl PartialEq for AgentUiViewRegistry {
    fn eq(&self, other: &Self) -> bool {
        self.views == other.views
    }
}

impl AgentUiViewRegistry {
    /// Returns whether this window is connected to a live Hub process (as opposed to `zendia-gallery`).
    pub fn has_live_hub(&self) -> bool {
        self.adapter.peek().is_some()
    }

    /// Ensures an auxiliary Hub view exists for `(conversation_id, step_id)` and navigates it whenever `page.revision`,
    /// `page.draft`, `page.id`, or `theme.scheme` changes. Returns `None` while a draft has no HTML yet or in
    /// `zendia-gallery` where no Hub adapter is connected.
    pub fn ensure_view(
        &mut self,
        conversation_id: ConversationId,
        step_id: StepId,
        page: &AgentHtmlPage,
        theme: &ResolvedTheme,
    ) -> Option<u64> {
        if page.draft && page.html.trim().is_empty() {
            return None;
        }
        let adapter = self.adapter.peek().clone()?;
        let key = (conversation_id, step_id);
        let existing = self.views.peek().get(&key).cloned();
        if let Some(entry) = existing {
            if entry.revision != page.revision
                || entry.scheme != theme.scheme
                || entry.draft != page.draft
                || entry.page_id != page.id
            {
                let url = build_agent_html_data_url(page, theme);
                adapter.update_agent_ui_view_meta(entry.view_id, conversation_id.0, page.id.clone());
                adapter.navigate_auxiliary_view(entry.view_id, &url);
                let mut map = self.views.peek().clone();
                map.insert(
                    key,
                    AgentUiViewEntry {
                        view_id: entry.view_id,
                        revision: page.revision,
                        scheme: theme.scheme,
                        draft: page.draft,
                        page_id: page.id.clone(),
                    },
                );
                self.views.set(map);
            }
            return Some(entry.view_id);
        }
        let url = build_agent_html_data_url(page, theme);
        let view_id = adapter.create_agent_ui_view(&url, conversation_id.0, page.id.clone())?;
        let mut map = self.views.peek().clone();
        map.insert(
            key,
            AgentUiViewEntry {
                view_id,
                revision: page.revision,
                scheme: theme.scheme,
                draft: page.draft,
                page_id: page.id.clone(),
            },
        );
        self.views.set(map);
        Some(view_id)
    }

    /// Destroys any auxiliary Hub views whose owning conversation or `StepKind::HtmlPage` step was removed.
    pub fn prune_for_conversations(&mut self, conversations: &[Conversation]) -> Vec<u64> {
        let current = self.views.peek().clone();
        if current.is_empty() {
            return Vec::new();
        }
        let mut destroyed = Vec::new();
        let mut next = HashMap::with_capacity(current.len());
        let adapter_opt = self.adapter.peek().clone();
        for ((cid, sid), entry) in current {
            let alive = conversations.iter().any(|c| {
                c.id == cid
                    && c.steps
                        .iter()
                        .any(|s| s.id == sid && matches!(s.kind, StepKind::HtmlPage(_)))
            });
            if alive {
                next.insert((cid, sid), entry);
            } else {
                if let Some(ref adapter) = adapter_opt {
                    adapter.destroy_auxiliary_view(entry.view_id);
                }
                destroyed.push(entry.view_id);
            }
        }
        if !destroyed.is_empty() {
            self.views.set(next);
        }
        destroyed
    }

    /// Destroys every auxiliary Hub view tracked by this window (called when the OS window closes).
    pub fn destroy_all(&mut self) -> Vec<u64> {
        let current = self.views.peek().clone();
        if current.is_empty() {
            return Vec::new();
        }
        let adapter_opt = self.adapter.peek().clone();
        let mut destroyed = Vec::with_capacity(current.len());
        for (_, entry) in current {
            if let Some(ref adapter) = adapter_opt {
                adapter.destroy_auxiliary_view(entry.view_id);
            }
            destroyed.push(entry.view_id);
        }
        self.views.set(HashMap::new());
        destroyed
    }
}

/// Installs [`AgentUiViewRegistry`] into Freya context for the current window.
pub fn use_provide_agent_ui_views(adapter: Option<Arc<HubTabAdapter>>) -> AgentUiViewRegistry {
    let adapter_state = use_state(move || adapter);
    let views_state = use_state(AgentUiViewMap::new);
    let registry = AgentUiViewRegistry {
        adapter: adapter_state,
        views: views_state,
    };
    use_provide_context(move || registry);
    registry
}

/// Retrieves [`AgentUiViewRegistry`] if installed in the current Freya tree.
pub fn try_use_agent_ui_views() -> Option<AgentUiViewRegistry> {
    try_consume_context::<AgentUiViewRegistry>()
}

/// Card rendering an agent-published sandboxed HTML/CSS/JS `ui_show` page inside an auxiliary Hub `PageSurface`
/// (with a graceful fallback preview in `zendia-gallery`).
#[derive(Clone, PartialEq)]
pub struct AgentHtmlPageCard {
    pub conversation_id: ConversationId,
    pub step_id: StepId,
    pub page: AgentHtmlPage,
    key: DiffKey,
}

impl KeyExt for AgentHtmlPageCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl AgentHtmlPageCard {
    pub fn new(conversation_id: ConversationId, step_id: StepId, page: AgentHtmlPage) -> Self {
        Self {
            conversation_id,
            step_id,
            page,
            key: DiffKey::None,
        }
    }
}

impl Component for AgentHtmlPageCard {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let views = try_use_agent_ui_views();
        let view_id = views.and_then(|mut reg| reg.ensure_view(self.conversation_id, self.step_id, &self.page, &theme));

        let card_bg = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(18, 255, 255, 255),
            ResolvedScheme::Light => Color::from_argb(190, 255, 255, 255),
        };
        let border_col = theme.color(ThemeRole::BorderSubtle);
        let height_px = (self.page.height.clamp(48, 900)) as f32;
        let is_empty_draft = self.page.draft && self.page.html.trim().is_empty();
        let display_title = if self.page.title.trim().is_empty() {
            if self.page.draft {
                "Building…".to_string()
            } else {
                "View".to_string()
            }
        } else {
            self.page.title.clone()
        };

        let body_el: Element = if is_empty_draft {
            rect()
                .width(Size::fill())
                .height(Size::px(height_px.min(120.0)))
                .padding(Gaps::new(12.0, 12.0, 12.0, 12.0))
                .center()
                .child(
                    label()
                        .text("Building…")
                        .font_size(12.0)
                        .color(theme.color(ThemeRole::TextMuted)),
                )
                .into_element()
        } else if let Some(vid) = view_id {
            rect()
                .width(Size::fill())
                .height(Size::px(height_px))
                .overflow(Overflow::Clip)
                .child(PageSurface::for_view(vid).key(format!("agent-ui-view:{vid}")))
                .into_element()
        } else {
            rect()
                .width(Size::fill())
                .height(Size::px(height_px.min(220.0)))
                .padding(Gaps::new(12.0, 12.0, 12.0, 12.0))
                .center()
                .child(
                    label()
                        .text(format!("Interactive HTML view ({}×{}px)", "100%", self.page.height))
                        .font_size(12.0)
                        .color(theme.color(ThemeRole::TextMuted)),
                )
                .into_element()
        };

        rect()
            .width(Size::fill())
            .corner_radius(CornerRadius::new_all(12.0))
            .overflow(Overflow::Clip)
            .background(card_bg)
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(border_col),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(8.0, 10.0, 8.0, 10.0))
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .main_align(Alignment::SpaceBetween)
                    .spacing(8.0)
                    .child(
                        rect()
                            .width(Size::flex(1.0))
                            .overflow(Overflow::Clip)
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::center())
                            .spacing(6.0)
                            .child(Icon::new("sparkles").size(IconSize::Regular).role(ThemeRole::Accent))
                            .child(
                                rect().width(Size::flex(1.0)).overflow(Overflow::Clip).child(
                                    label()
                                        .width(Size::fill())
                                        .text(display_title)
                                        .font_size(12.5)
                                        .font_weight(FontWeight::SEMI_BOLD)
                                        .color(theme.color(ThemeRole::Text))
                                        .max_lines(1)
                                        .text_overflow(TextOverflow::Ellipsis),
                                ),
                            ),
                    )
                    .maybe_child(self.page.draft.then(|| {
                        label()
                            .text("building…")
                            .font_size(11.0)
                            .color(theme.color(ThemeRole::TextMuted))
                    })),
            )
            .child(rect().width(Size::fill()).height(Size::px(1.0)).background(border_col))
            .child(body_el)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_agent_html_data_url_separates_shell_csp_and_injects_zendia_bridge() {
        let theme = ResolvedTheme::default();
        let live_page = AgentHtmlPage {
            id: "chart-1".into(),
            title: "Chart".into(),
            height: 240,
            css: ".bar { color: red; }</style><script>evil()</script>".into(),
            html: "<button id='go'>Go</button>".into(),
            js: "document.getElementById('go').onclick = () => zendia.sendPrompt('hi');".into(),
            draft: false,
            revision: 1,
        };
        let url = build_agent_html_data_url(&live_page, &theme);
        let b64 = url
            .strip_prefix("data:text/html;charset=utf-8;base64,")
            .expect("data url prefix");
        let shell = String::from_utf8(base64::engine::general_purpose::STANDARD.decode(b64).unwrap()).unwrap();
        let shell_head = shell.split("<body>").next().unwrap_or("");
        assert!(shell_head.contains("frame-src about:; child-src about:"));
        assert!(shell_head.contains("img-src data: blob: https:"));
        assert!(shell_head.contains("script-src 'unsafe-inline'"));
        assert!(shell.contains("sandbox=\"allow-scripts\""));
        let unescaped = shell.replace("&quot;", "\"").replace("&amp;", "&");
        assert!(unescaped.contains("frame-src 'none'"));
        assert!(unescaped.contains("window, \"zendia\""));
        assert!(unescaped.contains("ResizeObserver"));
        assert!(unescaped.contains("<\\/style>"));

        let draft_page = AgentHtmlPage {
            draft: true,
            html: "<div>partial<script>nope()</script><span".into(),
            ..live_page
        };
        let draft_url = build_agent_html_data_url(&draft_page, &theme);
        let draft_b64 = draft_url.strip_prefix("data:text/html;charset=utf-8;base64,").unwrap();
        let draft_shell =
            String::from_utf8(base64::engine::general_purpose::STANDARD.decode(draft_b64).unwrap()).unwrap();
        let draft_head = draft_shell.split("<body>").next().unwrap_or("");
        assert!(draft_head.contains("frame-src about:; child-src about:"));
        assert!(draft_head.contains("img-src data: blob: https:"));
        assert!(!draft_head.contains("script-src"));
        assert!(draft_shell.contains("sandbox=\"\""));
        let draft_unescaped = draft_shell.replace("&quot;", "\"").replace("&amp;", "&");
        assert!(!draft_unescaped.contains("window, \"zendia\""));
        assert!(!draft_unescaped.contains("nope()"));
        assert!(draft_unescaped.contains("<div>partial"));
    }
}
