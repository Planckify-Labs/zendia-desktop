/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The library's History section: search and filter bar, day/site grouped visit list, hover actions, and row context
//! menu (Zen's `ZenLibraryHistorySection`).

use crate::ui::chrome::menus::{OpenContextMenu, try_use_menu_state};
use crate::ui::chrome::sidebar::state::favicon_badge_colors;
use crate::ui::core_view::use_core;
use crate::ui::kit::list_nav::scroll_item_into_view;
use crate::ui::kit::{DEFAULT_OVERSCAN_PX, Icon, IconSize, build_prefix_tops, compute_variable_window};
use crate::ui::library::nav::{LibraryCursorRing, LibraryNavLayout, LibraryNavRow, use_library_nav};
use crate::ui::library::search::{LibraryFilterChip, LibraryFilterGroup, LibrarySearchBar};
use crate::ui::library::try_use_library_state;
use crate::ui::liquid_glass::Corners;
use crate::ui::theme::{ResolvedScheme, Rgba, ThemeRole, use_theme};
use freya::prelude::*;
use std::rc::Rc;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::scheduler::system_time_zone;
use zendia_browser_core::history::{
    HistoryQuery, HistorySort, HistorySource, HistoryWhenFilter, build_history_row_context_menu, current_unix_secs,
    favicon_for_url, filter_and_group_history, format_display_url, format_visit_timestamp,
};
use zendia_browser_core::library::LibrarySection;
use zendia_browser_core::model::HistoryEntry;

/// Width of this section's body next to the rail (Zen's `418px - 110px`).
pub const WIDTH: f32 = 308.0;

#[derive(Clone, PartialEq)]
pub struct HistorySection;

impl Component for HistorySection {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let library = try_use_library_state();

        let mut query = use_state(String::new);
        let mut when_filter = use_state(|| HistoryWhenFilter::All);
        let mut sort_mode = use_state(|| HistorySort::ByDate);
        let mut source_mode = use_state(|| HistorySource::History);
        let mut filters_open = use_state(|| false);
        let mut applied_query_override = use_state(|| None::<String>);
        let mut applied_filters_override = use_state(|| None::<bool>);
        let mut scroll_controller = use_scroll_controller(ScrollConfig::default);
        let mut viewport_height = use_state(|| 480.0f32);
        let mut last_scrolled_cursor = use_state(|| None::<String>);
        let mut accel_held = use_state(|| false);

        // Sync gallery fixture overrides without fighting live user typing.
        if let Some(lib) = library {
            let next_q = lib.history_query_override.read().clone();
            if *applied_query_override.peek() != next_q {
                applied_query_override.set(next_q.clone());
                if let Some(q) = next_q {
                    query.set_if_modified(q);
                }
            }
            let next_f = *lib.history_filters_open_override.read();
            if *applied_filters_override.peek() != next_f {
                applied_filters_override.set(next_f);
                if let Some(open) = next_f {
                    filters_open.set_if_modified(open);
                }
            }
        }

        let current_query = query.read().clone();
        let current_when = *when_filter.read();
        let current_sort = *sort_mode.read();
        let current_source = *source_mode.read();

        let (groups, has_any_history) = {
            let model = core.model().read();
            let source_entries: &[HistoryEntry] = match current_source {
                HistorySource::History => &model.history,
                HistorySource::ClosedTabs => &model.closed_tabs,
            };
            // Anchor "Today" to the newest entry when fixture timestamps are ahead of or behind the clock,
            // otherwise use the real clock.
            let now_unix = source_entries
                .iter()
                .map(|e| e.visited_at_unix)
                .max()
                .map(|latest| latest.max(current_unix_secs()))
                .unwrap_or_else(current_unix_secs);
            let history_query = HistoryQuery {
                query: current_query.clone(),
                when: current_when,
                sort: current_sort,
                source: current_source,
                now_unix,
            };
            (
                filter_and_group_history(source_entries, &history_query, &system_time_zone()),
                !model.history.is_empty(),
            )
        };

        let showing_closed = current_source == HistorySource::ClosedTabs;
        if let Some(lib) = library {
            let mut flag = lib.history_showing_closed;
            flag.set_if_modified(showing_closed);
        }
        let filter_groups = vec![
            LibraryFilterGroup::new(
                "when",
                "When was it visited?",
                HistoryWhenFilter::OPTIONS
                    .into_iter()
                    .map(|opt| LibraryFilterChip::new(opt.id(), opt.label(), current_when == opt))
                    .collect(),
            ),
            LibraryFilterGroup::new(
                "sort",
                "Sort by",
                HistorySort::ALL
                    .into_iter()
                    .map(|opt| {
                        LibraryFilterChip::new(opt.id(), opt.label(), current_sort == opt)
                            .disabled(showing_closed && opt == HistorySort::MostVisited)
                    })
                    .collect(),
            ),
            LibraryFilterGroup::new(
                "source",
                "What to look through",
                HistorySource::ALL
                    .into_iter()
                    .map(|opt| LibraryFilterChip::new(opt.id(), opt.label(), current_source == opt))
                    .collect(),
            ),
        ];

        let mut nav_rows = Vec::new();
        let mut row_offsets: Vec<(String, f32, f32)> = Vec::new();
        let mut flat_rows: Vec<HistoryFlatRow> = Vec::new();
        let mut flat_heights: Vec<f32> = Vec::new();
        let mut y_cursor = 0.0f32;
        const ROW_HEIGHT: f32 = 54.0;
        const ROW_STRIDE: f32 = ROW_HEIGHT + 2.0;
        const GROUP_HEADER_HEIGHT: f32 = 31.0;
        for group in &groups {
            if !group.title.is_empty() {
                flat_rows.push(HistoryFlatRow::Header {
                    key: group.key.clone(),
                    title: group.title.clone(),
                });
                flat_heights.push(GROUP_HEADER_HEIGHT);
                y_cursor += GROUP_HEADER_HEIGHT;
            }
            for entry in &group.entries {
                let key = format!("history:{}", entry.id.0);
                row_offsets.push((key.clone(), y_cursor, ROW_HEIGHT));
                flat_rows.push(HistoryFlatRow::Entry(entry.clone()));
                flat_heights.push(ROW_STRIDE);
                y_cursor += ROW_STRIDE;
                nav_rows.push(LibraryNavRow::new(
                    key,
                    Some(Command::HistoryOpen {
                        entry_id: Some(entry.id),
                        url: None,
                        new_tab: true,
                        in_background: false,
                    }),
                ));
            }
        }
        let prefix_tops = Rc::new(build_prefix_tops(flat_heights));
        let flat_rows = Rc::new(flat_rows);
        let content_height = y_cursor + 12.0;
        let active_nav_rows = if *filters_open.read() {
            LibrarySearchBar::filter_nav_rows(&filter_groups)
        } else {
            nav_rows
        };
        let cursor_key = use_library_nav(LibrarySection::History, LibraryNavLayout::List, active_nav_rows);

        if !*filters_open.read() && *last_scrolled_cursor.peek() != cursor_key {
            last_scrolled_cursor.set(cursor_key.clone());
            if let Some(target_key) = cursor_key.as_deref()
                && let Some(&(_, item_top, item_h)) = row_offsets.iter().find(|(k, _, _)| k == target_key)
            {
                let vh = *viewport_height.peek();
                scroll_item_into_view(&mut scroll_controller, item_top, item_h, vh, content_height);
            }
        }

        let force_search_ring = library.is_some_and(|lib| *lib.force_search_focus_ring.read());
        let search_bar = LibrarySearchBar::new("Search History…", query)
            .filter_title("Filter History…")
            .filter_groups(filter_groups)
            .filters_open(filters_open)
            .auto_focus(!*filters_open.read())
            .force_focused_ring(force_search_ring)
            .on_toggle_filter(move |(group_id, option_id): (String, String)| match group_id.as_str() {
                "when" => {
                    let chosen = match option_id.as_str() {
                        "today" => HistoryWhenFilter::Today,
                        "week" => HistoryWhenFilter::ThisWeek,
                        "month" => HistoryWhenFilter::ThisMonth,
                        _ => HistoryWhenFilter::All,
                    };
                    let next = when_filter.peek().toggle(chosen);
                    when_filter.set(next);
                }
                "sort" => {
                    let chosen = match option_id.as_str() {
                        "site" => HistorySort::BySite,
                        "mostvisited" => HistorySort::MostVisited,
                        "lastvisited" => HistorySort::LastVisited,
                        _ => HistorySort::ByDate,
                    };
                    sort_mode.set_if_modified(chosen);
                }
                "source" => {
                    let chosen = match option_id.as_str() {
                        "closed" => HistorySource::ClosedTabs,
                        _ => HistorySource::History,
                    };
                    source_mode.set_if_modified(chosen);
                    if chosen == HistorySource::ClosedTabs && *sort_mode.peek() == HistorySort::MostVisited {
                        sort_mode.set(HistorySort::ByDate);
                    }
                }
                _ => {}
            });

        let has_active_search_or_filter = !current_query.trim().is_empty() || current_when != HistoryWhenFilter::All;
        let list_body: Element = if groups.is_empty() {
            let empty_text = if showing_closed {
                "No closed tabs"
            } else if has_active_search_or_filter && has_any_history {
                "No matching history found"
            } else {
                "No history found"
            };
            rect()
                .width(Size::fill())
                .padding(Gaps::new(28.0, 12.0, 28.0, 12.0))
                .cross_align(Alignment::center())
                .spacing(10.0)
                .child(
                    label()
                        .text(empty_text)
                        .font_size(13.5)
                        .color(theme.color(ThemeRole::Text))
                        .opacity(0.6),
                )
                .maybe_child((has_active_search_or_filter && has_any_history).then(|| {
                    let chip_bg = match theme.scheme {
                        ResolvedScheme::Dark => Rgba::from_rgb_alpha(255, 255, 255, 0.09).to_color(),
                        ResolvedScheme::Light => Rgba::from_rgb_alpha(0, 0, 0, 0.07).to_color(),
                    };
                    crate::ui::kit::PressWrap::new(Corners::Fixed(10.0))
                        .width(Size::auto())
                        // Lifts into glass while pressed, sized to the row (LiquidGlassEverywhere.md).
                        .child(
                            rect()
                                .a11y_role(AccessibilityRole::Button)
                                .a11y_alt("Clear search and filters")
                                .padding(Gaps::new(6.0, 12.0, 6.0, 12.0))
                                .corner_radius(CornerRadius::new_all(10.0))
                                .background(chip_bg)
                                .cursor(CursorIcon::Pointer)
                                .on_press(move |_| {
                                    query.set(String::new());
                                    when_filter.set(HistoryWhenFilter::All);
                                })
                                .child(
                                    label()
                                        .text("Clear filters")
                                        .font_size(12.5)
                                        .font_weight(FontWeight::MEDIUM)
                                        .color(theme.color(ThemeRole::Text)),
                                ),
                        )
                }))
                .into_element()
        } else {
            HistoryVirtualList {
                rows: flat_rows,
                prefix_tops,
                scroll: scroll_controller,
                viewport_height: *viewport_height.read(),
                cursor_key,
                accel_held,
            }
            .into_element()
        };

        rect()
            .width(Size::fill())
            .height(Size::fill())
            .content(Content::Flex)
            .on_global_key_down(move |e: Event<KeyboardEventData>| {
                if e.modifiers.intersects(Modifiers::CONTROL | Modifiers::META) {
                    accel_held.set_if_modified(true);
                }
            })
            .on_global_key_up(move |e: Event<KeyboardEventData>| {
                if !e.modifiers.intersects(Modifiers::CONTROL | Modifiers::META) {
                    accel_held.set_if_modified(false);
                }
            })
            .child(search_bar)
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::flex(1.0))
                    .on_sized(move |e: Event<SizedEventData>| {
                        let h = e.area.height();
                        if (*viewport_height.peek() - h).abs() > 1.0 {
                            viewport_height.set(h);
                        }
                        if let Some(lib) = library
                            && h > 1.0
                        {
                            lib.nav.set_visible_rows((h / 56.0).floor() as usize);
                        }
                    })
                    .child(
                        ScrollView::new_controlled(scroll_controller)
                            .width(Size::fill())
                            .height(Size::fill())
                            .child(list_body),
                    ),
            )
    }
}

#[derive(Clone, PartialEq)]
enum HistoryFlatRow {
    Header { key: String, title: String },
    Entry(HistoryEntry),
}

#[derive(Clone, PartialEq)]
struct HistoryVirtualList {
    rows: Rc<Vec<HistoryFlatRow>>,
    prefix_tops: Rc<Vec<f32>>,
    scroll: ScrollController,
    viewport_height: f32,
    cursor_key: Option<String>,
    accel_held: State<bool>,
}

impl Component for HistoryVirtualList {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let (_, scroll_y): (i32, i32) = self.scroll.into();
        let win = compute_variable_window(&self.prefix_tops, scroll_y, self.viewport_height, DEFAULT_OVERSCAN_PX);

        let mut slice = rect().width(Size::fill());
        for idx in win.range {
            match &self.rows[idx] {
                HistoryFlatRow::Header { key, title } => {
                    slice = slice.child(
                        rect()
                            .key(format!("hdr:{key}"))
                            .width(Size::fill())
                            .height(Size::px(31.0))
                            .padding(Gaps::new(10.0, 8.0, 5.0, 8.0))
                            .child(
                                label()
                                    .text(title.clone())
                                    .font_size(12.0)
                                    .font_weight(FontWeight::BOLD)
                                    .color(theme.color(ThemeRole::Text))
                                    .opacity(0.6),
                            ),
                    );
                }
                HistoryFlatRow::Entry(entry) => {
                    let row_key = format!("history:{}", entry.id.0);
                    let focused = self.cursor_key.as_deref() == Some(row_key.as_str());
                    slice = slice.child(
                        rect()
                            .key(row_key.clone())
                            .width(Size::fill())
                            .height(Size::px(56.0))
                            .padding(Gaps::new(0.0, 0.0, 2.0, 0.0))
                            .child(HistoryRow {
                                entry: entry.clone(),
                                focused,
                                accel_held: self.accel_held,
                                key: DiffKey::from(&row_key),
                            }),
                    );
                }
            }
        }

        rect()
            .width(Size::fill())
            .padding(Gaps::new(0.0, 10.0, 12.0, 10.0))
            .maybe_child((win.top_spacer > 0.0).then(|| rect().width(Size::fill()).height(Size::px(win.top_spacer))))
            .child(slice)
            .maybe_child(
                (win.bottom_spacer > 0.0).then(|| rect().width(Size::fill()).height(Size::px(win.bottom_spacer))),
            )
    }
}

#[derive(Clone, PartialEq)]
struct HistoryRow {
    entry: HistoryEntry,
    focused: bool,
    accel_held: State<bool>,
    key: DiffKey,
}

impl Component for HistoryRow {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let menu_state = try_use_menu_state();
        let library = try_use_library_state();
        let drag_ctx = crate::ui::dnd::try_use_drag_context();
        let page_ctx = try_consume_context::<crate::ui::page::surface_store::PageSurfaceContext>();
        let mut hovered = use_state(|| false);
        let mut drag_origin = use_state(|| None::<(f32, f32)>);
        let mut did_drag = use_state(|| false);

        let is_hovered = *hovered.read();
        let hover_bg = if is_hovered && !self.focused {
            match theme.scheme {
                ResolvedScheme::Dark => Rgba::from_rgb_alpha(255, 255, 255, 0.09).to_color(),
                ResolvedScheme::Light => Rgba::from_rgb_alpha(0, 0, 0, 0.07).to_color(),
            }
        } else {
            Color::TRANSPARENT
        };

        let icon_name = favicon_for_url(&self.entry.url);
        let (badge_bg, badge_fg) = favicon_badge_colors(Some(icon_name), &theme);
        let favicon_svg: Element = crate::ui::kit::favicon_glyph(icon_name, IconSize::Small, badge_fg);
        let favicon_tile = rect()
            .width(Size::px(18.0))
            .height(Size::px(18.0))
            .corner_radius(CornerRadius::new_all(4.5))
            .background(badge_bg)
            .main_align(Alignment::center())
            .cross_align(Alignment::center())
            .child(favicon_svg);

        let title = if self.entry.title.trim().is_empty() {
            self.entry.url.clone()
        } else {
            self.entry.title.clone()
        };
        let subtitle = if is_hovered {
            format_visit_timestamp(self.entry.visited_at_unix, &system_time_zone())
        } else {
            format_display_url(&self.entry.url)
        };

        let entry_id = self.entry.id;
        let entry_for_menu = self.entry.clone();
        let row_key = format!("history:{}", entry_id.0);
        let click_core = core.clone();
        let mid_core = core.clone();
        let del_core = core.clone();
        let reopen_core = core.clone();

        let actions = is_hovered.then(|| {
            let btn_bg = match theme.scheme {
                ResolvedScheme::Dark => Rgba::from_rgb_alpha(255, 255, 255, 0.10).to_color(),
                ResolvedScheme::Light => Rgba::from_rgb_alpha(0, 0, 0, 0.08).to_color(),
            };
            rect()
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(4.0)
                .child(
                    crate::ui::kit::PressWrap::new(Corners::Fixed(8.0))
                        .height(Size::px(28.0))
                        .width(Size::px(28.0))
                        // Lifts into glass while pressed, sized to the control (LiquidGlassEverywhere.md).
                        .child(
                            rect()
                                .a11y_role(AccessibilityRole::Button)
                                .a11y_alt("Remove from history")
                                .width(Size::fill())
                                .height(Size::fill())
                                .corner_radius(CornerRadius::new_all(8.0))
                                .background(btn_bg)
                                .main_align(Alignment::center())
                                .cross_align(Alignment::center())
                                .cursor(CursorIcon::Pointer)
                                .on_press(move |e: Event<PressEventData>| {
                                    e.stop_propagation();
                                    del_core.invoke_or_log(Command::HistoryDelete { entry_id });
                                })
                                .child(Icon::new("delete").size(IconSize::Regular).role(ThemeRole::Text)),
                        ),
                )
                .child(
                    crate::ui::kit::PressWrap::new(Corners::Fixed(8.0))
                        .height(Size::px(28.0))
                        .width(Size::px(28.0))
                        // Lifts into glass while pressed, sized to the control (LiquidGlassEverywhere.md).
                        .child(
                            rect()
                                .a11y_role(AccessibilityRole::Button)
                                .a11y_alt("Reopen page")
                                .width(Size::fill())
                                .height(Size::fill())
                                .corner_radius(CornerRadius::new_all(8.0))
                                .background(btn_bg)
                                .main_align(Alignment::center())
                                .cross_align(Alignment::center())
                                .cursor(CursorIcon::Pointer)
                                .on_press(move |e: Event<PressEventData>| {
                                    e.stop_propagation();
                                    reopen_core.invoke_or_log(Command::HistoryOpen {
                                        entry_id: Some(entry_id),
                                        url: None,
                                        new_tab: true,
                                        in_background: false,
                                    });
                                })
                                .child(Icon::new("new-tab").size(IconSize::Regular).role(ThemeRole::Text)),
                        ),
                )
        });

        let accel_held = self.accel_held;
        let drag_core = core.clone();
        let drag_url = self.entry.url.clone();
        let drag_title = title.clone();
        let row = crate::ui::kit::PressWrap::new(Corners::Fixed(16.0))
            .width(Size::fill())
            // Lifts into glass while pressed, sized to the row (LiquidGlassEverywhere.md).
            .child(
                rect()
                    .a11y_role(AccessibilityRole::ListItem)
                    .a11y_alt(title.clone())
                    .width(Size::fill())
                    .padding(Gaps::new(9.0, 12.0, 9.0, 12.0))
                    .corner_radius(CornerRadius::new_all(16.0))
                    .background(hover_bg)
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(12.0)
                    .cursor(CursorIcon::Pointer)
                    .on_pointer_over(move |_| hovered.set_if_modified(true))
                    .on_pointer_out(move |_| hovered.set_if_modified(false))
                    .on_pointer_down(move |e: Event<PointerEventData>| {
                        if e.button() == Some(MouseButton::Left) && !drag_url.trim().is_empty() {
                            did_drag.set(false);
                            drag_origin.set(Some((e.global_location().x as f32, e.global_location().y as f32)));
                        }
                    })
                    .on_global_pointer_move({
                        let drag_ctx = drag_ctx.clone();
                        let drag_page = page_ctx.clone();
                        let drag_url = self.entry.url.clone();
                        move |e: Event<PointerEventData>| {
                            let Some((ox, oy)) = *drag_origin.peek() else {
                                return;
                            };
                            let px = e.global_location().x as f32;
                            let py = e.global_location().y as f32;
                            let dist = ((px - ox).powi(2) + (py - oy).powi(2)).sqrt();
                            if dist >= crate::ui::dnd::ITEM_DRAG_THRESHOLD_PX {
                                drag_origin.set(None);
                                did_drag.set(true);
                                if let Some(ref dnd) = drag_ctx {
                                    let wid = drag_core.window_id();
                                    dnd.start_internal_drag(
                                        wid,
                                        zendia_browser_core::dnd::DragPayload::HistoryEntry {
                                            entry_id,
                                            url: drag_url.clone(),
                                            title: drag_title.clone(),
                                        },
                                        px,
                                        py,
                                        &drag_core,
                                        drag_page.as_ref(),
                                    );
                                }
                            }
                        }
                    })
                    .on_global_pointer_up(move |_: Event<PointerEventData>| {
                        if drag_origin.peek().is_some() {
                            drag_origin.set(None);
                        }
                    })
                    .on_mouse_down(move |e: Event<MouseEventData>| {
                        if e.button == Some(MouseButton::Right) {
                            e.stop_propagation();
                            if let Some(lib) = library {
                                let mut cursor = lib.nav.cursor;
                                cursor.set_if_modified(Some(row_key.clone()));
                            }
                            if let Some(ms) = menu_state {
                                ms.open_context_menu(OpenContextMenu {
                                    position: (e.global_location.x as f32, e.global_location.y as f32),
                                    items: build_history_row_context_menu(&entry_for_menu),
                                    tab_id: None,
                                    open_submenu: None,
                                });
                            }
                        } else if e.button == Some(MouseButton::Middle) {
                            e.stop_propagation();
                            mid_core.invoke_or_log(Command::HistoryOpen {
                                entry_id: Some(entry_id),
                                url: None,
                                new_tab: true,
                                in_background: true,
                            });
                        }
                    })
                    .on_press(move |_| {
                        if *did_drag.peek() {
                            did_drag.set(false);
                            return;
                        }
                        let in_background = *accel_held.peek();
                        click_core.invoke_or_log(Command::HistoryOpen {
                            entry_id: Some(entry_id),
                            url: None,
                            new_tab: true,
                            in_background,
                        });
                    })
                    .child(favicon_tile)
                    .child(
                        rect()
                            .width(Size::flex(1.0))
                            .overflow(Overflow::Clip)
                            .spacing(2.0)
                            .child(
                                label()
                                    .text(title)
                                    .font_size(13.5)
                                    .font_weight(FontWeight::MEDIUM)
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis)
                                    .color(theme.color(ThemeRole::Text)),
                            )
                            .child(
                                label()
                                    .text(subtitle)
                                    .font_size(11.5)
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis)
                                    .color(theme.color(ThemeRole::Text))
                                    .opacity(0.6),
                            ),
                    )
                    .maybe_child(actions),
            );

        LibraryCursorRing::new(self.focused, row)
            .corner_radius(16.0)
            .row_key(format!("history:{}", entry_id.0))
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
