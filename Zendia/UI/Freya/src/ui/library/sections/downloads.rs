/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The library's Downloads section (Zen's `ZenLibraryDownloadsSection`): search bar, file-type and recency filters,
//! day-grouped rows (newest first) with circular progress ring, inline progress bar, image thumbnails, hover URL
//! reveal, action buttons, and row context menu.

use crate::ui::chrome::menus::{AnchorRect, OpenContextMenu, try_use_menu_state};
use crate::ui::core_view::use_core;
use crate::ui::downloads::icons::{category_icon, download_file_icon, file_group_icon};
use crate::ui::downloads::try_use_download_details_state;
use crate::ui::kit::list_nav::scroll_item_into_view;
use crate::ui::kit::{
    DEFAULT_OVERSCAN_PX, Flag, Icon, IconButton, IconSize, KitChip, build_prefix_tops, compute_variable_window,
};
use crate::ui::library::nav::{LibraryCursorRing, LibraryNavLayout, LibraryNavRow, use_library_nav};
use crate::ui::library::search::{LibraryFilterChip, LibraryFilterGroup, LibrarySearchBar};
use crate::ui::liquid_glass::Corners;
use crate::ui::theme::{ResolvedScheme, ThemeRole, motion, use_theme};
use freya::animation::*;
use freya::engine::prelude::{Canvas, Color as SkColor, Paint, PaintCap, PaintStyle, PathBuilder, Point as SkPoint};
use freya::prelude::*;
use std::collections::HashSet;
use std::f32::consts::PI;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::categories::{ListFilter, StatusFilter};
use zendia_browser_core::downloads::{
    self, DownloadFileGroup, DownloadFilter, DownloadWhenFilter, build_download_context_menu_with_queues, can_cancel,
    can_pause, can_resume, can_retry, can_start_over, can_stop_keep, current_unix_seconds, format_display_url,
    format_status_line, group_downloads_by_day, has_file, is_finished, is_pending, needs_start_over, progress_fraction,
};
use zendia_browser_core::library::LibrarySection;
use zendia_browser_core::model::{Download, DownloadId, DownloadStatus};

/// Rows chosen for a bulk action, the row a Shift-click extends from, and the visible order; window view state.
#[derive(Clone, Copy, PartialEq)]
pub struct DownloadSelection {
    pub selected: State<HashSet<DownloadId>>,
    pub anchor: State<Option<DownloadId>>,
    pub order: State<Vec<DownloadId>>,
    pub ctrl: State<bool>,
    pub shift: State<bool>,
}

/// Lets a host (the gallery) open the Queues view of the section.
#[derive(Clone, Copy, PartialEq)]
pub struct DownloadsQueuesHint(pub State<bool>);

/// Whether the section shows the link grabber; window view state, so that "open the grabber" can set it.
#[derive(Clone, Copy, PartialEq)]
pub struct GrabberOpen(pub State<bool>);

pub fn use_provide_grabber_open() -> GrabberOpen {
    let open = use_state(|| false);
    use_provide_context(|| GrabberOpen(open))
}

/// Lets a host (the gallery) preselect rows.
#[derive(Clone, Copy, PartialEq)]
pub struct DownloadsSelectionHint(pub State<Vec<DownloadId>>);

/// The queues of the model as (id, name), for menus.
fn queue_names(core: &crate::ui::core_view::CoreView) -> Vec<(String, String)> {
    core.model()
        .peek()
        .download_queues
        .queues
        .iter()
        .map(|q| (q.id.clone(), q.name.clone()))
        .collect()
}

/// Width of this section's body next to the rail (Zen's `418px - 110px`).
pub const WIDTH: f32 = 308.0;

const DOWNLOAD_TICK_MS: u64 = 250;

/// Optional view-local filter/search state for the Downloads section so gallery fixtures can showcase filtered views.
#[derive(Clone, Copy, PartialEq)]
pub struct DownloadsViewState {
    pub query: State<String>,
    pub filters_open: State<bool>,
    pub file_groups: State<Vec<DownloadFileGroup>>,
    pub when: State<Option<DownloadWhenFilter>>,
}

/// Provides optional external [`DownloadsViewState`] (used by the gallery to pin search/filter states).
pub fn use_provide_downloads_view_state(
    initial_query: impl Into<String>,
    initial_filters_open: bool,
    initial_groups: Vec<DownloadFileGroup>,
    initial_when: Option<DownloadWhenFilter>,
) -> DownloadsViewState {
    let initial_query = initial_query.into();
    let query = use_state(move || initial_query);
    let filters_open = use_state(move || initial_filters_open);
    let file_groups = use_state(move || initial_groups);
    let when = use_state(move || initial_when);
    use_provide_context(|| DownloadsViewState {
        query,
        filters_open,
        file_groups,
        when,
    })
}

#[derive(Clone, PartialEq)]
pub struct DownloadsSection;

impl Component for DownloadsSection {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let library = crate::ui::library::try_use_library_state();
        let provided = try_consume_context::<DownloadsViewState>();
        let local_query = use_state(String::new);
        let local_filters_open = use_state(|| false);
        let local_groups = use_state(Vec::<DownloadFileGroup>::new);
        let local_when = use_state(|| None::<DownloadWhenFilter>);

        let mut query = provided.map(|s| s.query).unwrap_or(local_query);
        let filters_open = provided.map(|s| s.filters_open).unwrap_or(local_filters_open);
        let mut selected_groups = provided.map(|s| s.file_groups).unwrap_or(local_groups);
        let mut selected_when = provided.map(|s| s.when).unwrap_or(local_when);
        let mut scroll_controller = use_scroll_controller(ScrollConfig::default);
        let mut viewport_height = use_state(|| 480.0f32);
        let mut last_scrolled_cursor = use_state(|| None::<String>);
        let mut prev_snapshot = use_state(|| None::<Vec<Download>>);
        let mut entering_ids = use_state(HashSet::<DownloadId>::new);
        let mut exiting_rows = use_state(Vec::<Download>::new);
        let mut retry_clock = use_state(current_unix_seconds);
        let mut statuses = use_state(Vec::<StatusFilter>::new);
        let mut categories = use_state(Vec::<String>::new);
        let mut queue_filter = use_state(Vec::<String>::new);
        let queues_hint = try_consume_context::<DownloadsQueuesHint>();
        let local_queues_open = use_state(|| false);
        let mut queues_open = queues_hint.map(|h| h.0).unwrap_or(local_queues_open);
        let local_grabber_open = use_state(|| false);
        let mut grabber_open = try_consume_context::<GrabberOpen>()
            .map(|g| g.0)
            .unwrap_or(local_grabber_open);
        let grabbed = core.model().read().grabber.packages.len();
        let selected = use_state(HashSet::<DownloadId>::new);
        let anchor = use_state(|| None::<DownloadId>);
        let mut order = use_state(Vec::<DownloadId>::new);
        let mut ctrl = use_state(|| false);
        let mut shift = use_state(|| false);
        let selection_hint = try_consume_context::<DownloadsSelectionHint>();
        let mut applied_hint = use_state(HashSet::<DownloadId>::new);
        if let Some(hint) = selection_hint {
            let wanted: HashSet<DownloadId> = hint.0.read().iter().copied().collect();
            if *applied_hint.peek() != wanted {
                applied_hint.set(wanted.clone());
                let mut sel = selected;
                sel.set(wanted);
            }
        }
        let selection = use_provide_context(|| DownloadSelection {
            selected,
            anchor,
            order,
            ctrl,
            shift,
        });
        let drag_ctx = crate::ui::dnd::try_use_drag_context();
        use_drop({
            let drag_ctx = drag_ctx.clone();
            move || {
                if let Some(ref dnd) = drag_ctx {
                    dnd.register_downloads_panel(None);
                }
            }
        });

        // Advance any simulated sample downloads while this section is mounted, and refresh `retry_clock` once per
        // second whenever a row is in `WaitingToRetry` so countdowns tick smoothly in real time.
        use_hook({
            let core = core.clone();
            move || {
                // NB: Ends with the section: it writes the section's state, which is gone once it unmounts.
                spawn(async move {
                    let mut ticks = 0u64;
                    loop {
                        timer(Duration::from_millis(DOWNLOAD_TICK_MS)).await;
                        ticks = ticks.wrapping_add(1);
                        let (has_simulated_active, has_waiting_retry) = {
                            let model = core.model().peek();
                            let sim = model
                                .downloads
                                .iter()
                                .any(|d| d.simulated && d.status == DownloadStatus::InProgress);
                            let waiting = model
                                .downloads
                                .iter()
                                .any(|d| matches!(d.status, DownloadStatus::WaitingToRetry { .. }));
                            (sim, waiting)
                        };
                        if has_simulated_active {
                            core.invoke_or_log(Command::DownloadTick);
                        }
                        if has_waiting_retry && ticks.is_multiple_of(4) {
                            retry_clock.set(current_unix_seconds());
                        }
                    }
                });
            }
        });

        let downloads = core.model().read().downloads.clone();
        {
            let prev_opt = prev_snapshot.peek().clone();
            match prev_opt {
                None => {
                    prev_snapshot.set(Some(downloads.clone()));
                }
                Some(prev) => {
                    let prev_ids: HashSet<DownloadId> = prev.iter().map(|d| d.id).collect();
                    let cur_ids: HashSet<DownloadId> = downloads.iter().map(|d| d.id).collect();
                    if prev_ids != cur_ids {
                        for dl in &downloads {
                            if !prev_ids.contains(&dl.id) {
                                entering_ids.write().insert(dl.id);
                                exiting_rows.write().retain(|e| e.id != dl.id);
                            }
                        }
                        for old in prev {
                            if !cur_ids.contains(&old.id) {
                                let removed_id = old.id;
                                entering_ids.write().remove(&removed_id);
                                if !exiting_rows.peek().iter().any(|e| e.id == removed_id) {
                                    exiting_rows.write().push(old);
                                    spawn(async move {
                                        timer(Duration::from_millis(190)).await;
                                        exiting_rows.write().retain(|e| e.id != removed_id);
                                    });
                                }
                            }
                        }
                        prev_snapshot.set(Some(downloads.clone()));
                    }
                }
            }
        }

        let exiting_snapshot = exiting_rows.read().clone();
        let entering_snapshot = entering_ids.read().clone();
        let exiting_ids: HashSet<DownloadId> = exiting_snapshot.iter().map(|d| d.id).collect();
        let mut combined_downloads = downloads.clone();
        for ex in &exiting_snapshot {
            if !combined_downloads.iter().any(|d| d.id == ex.id) {
                combined_downloads.push(ex.clone());
            }
        }

        let _ = *retry_clock.read();
        let now_unix = current_unix_seconds();
        let filter = DownloadFilter {
            query: query.read().clone(),
            file_groups: selected_groups.read().clone(),
            when: *selected_when.read(),
        };
        let (cat_defs, queue_defs) = {
            let model = core.model().read();
            (
                model.download_prefs.general.categories.clone(),
                model
                    .download_queues
                    .queues
                    .iter()
                    .map(|q| (q.id.clone(), q.name.clone()))
                    .collect::<Vec<_>>(),
            )
        };
        let list_filter = ListFilter {
            statuses: statuses.read().clone(),
            categories: categories.read().clone(),
            queues: queue_filter.read().clone(),
            ..ListFilter::default()
        };
        let filtered: Vec<Download> = combined_downloads
            .iter()
            .filter(|d| !list_filter.is_active() || list_filter.matches(d, &cat_defs))
            .cloned()
            .collect();
        let day_groups = group_downloads_by_day(&filtered, &filter, now_unix);
        {
            let visible: Vec<DownloadId> = day_groups
                .iter()
                .flat_map(|g| g.downloads.iter().map(|d| d.id))
                .collect();
            if *order.peek() != visible {
                order.set(visible);
            }
        }

        let current_groups = selected_groups.read().clone();
        let current_when = *selected_when.read();
        let active_filter_count = filter.active_filter_count()
            + list_filter.statuses.len()
            + list_filter.categories.len()
            + list_filter.queues.len();
        let current_statuses = statuses.read().clone();
        let current_categories = categories.read().clone();
        let current_queues = queue_filter.read().clone();
        let has_finished = downloads.iter().any(is_finished);

        let filter_groups = vec![
            LibraryFilterGroup::new(
                "type",
                "File type",
                DownloadFileGroup::ALL
                    .into_iter()
                    .map(|g| {
                        LibraryFilterChip::new(g.id(), g.label(), current_groups.contains(&g)).icon(file_group_icon(g))
                    })
                    .collect(),
            ),
            LibraryFilterGroup::new(
                "status",
                "Status",
                StatusFilter::ALL
                    .into_iter()
                    .map(|st| {
                        LibraryFilterChip::new(
                            format!("{st:?}").to_ascii_lowercase(),
                            st.label(),
                            current_statuses.contains(&st),
                        )
                    })
                    .collect(),
            ),
            LibraryFilterGroup::new(
                "category",
                "Category",
                cat_defs
                    .iter()
                    .map(|c| {
                        LibraryFilterChip::new(c.id.clone(), c.name.clone(), current_categories.contains(&c.id))
                            .icon(category_icon(&c.id))
                    })
                    .collect(),
            ),
            LibraryFilterGroup::new(
                "queue",
                "Queue",
                queue_defs
                    .iter()
                    .map(|(id, name)| LibraryFilterChip::new(id.clone(), name.clone(), current_queues.contains(id)))
                    .collect(),
            ),
            LibraryFilterGroup::new(
                "when",
                "When was it downloaded?",
                DownloadWhenFilter::ALL
                    .into_iter()
                    .map(|w| LibraryFilterChip::new(w.id(), w.label(), current_when == Some(w)))
                    .collect(),
            ),
        ];

        let mut nav_rows = Vec::new();
        let mut row_offsets: Vec<(String, f32, f32)> = Vec::new();
        let mut flat_rows: Vec<DownloadFlatRow> = Vec::new();
        let mut flat_heights: Vec<f32> = Vec::new();
        let mut y_cursor = 0.0f32;
        const ROW_HEIGHT: f32 = 56.0;
        const ROW_STRIDE: f32 = ROW_HEIGHT + 2.0;
        const GROUP_HEADER_HEIGHT: f32 = 32.0;
        for group in &day_groups {
            flat_rows.push(DownloadFlatRow::Header {
                day_index: group.day_index,
                label: group.label.clone(),
            });
            flat_heights.push(GROUP_HEADER_HEIGHT);
            y_cursor += GROUP_HEADER_HEIGHT;
            for download in &group.downloads {
                flat_rows.push(DownloadFlatRow::Item(Box::new((*download).clone())));
                flat_heights.push(ROW_STRIDE);
                if exiting_ids.contains(&download.id) {
                    y_cursor += ROW_STRIDE;
                    continue;
                }
                let key = format!("download:{}", download.id.0);
                row_offsets.push((key.clone(), y_cursor, ROW_HEIGHT));
                y_cursor += ROW_STRIDE;
                let activate = if is_pending(download) && download.status != DownloadStatus::Paused {
                    Some(Command::DownloadToggleOpenWhenDone {
                        download_id: download.id,
                    })
                } else if download.status == DownloadStatus::Paused {
                    Some(Command::DownloadResume {
                        download_id: download.id,
                    })
                } else if can_retry(download) {
                    Some(Command::DownloadRetry {
                        download_id: download.id,
                    })
                } else {
                    Some(Command::DownloadOpen {
                        download_id: download.id,
                    })
                };
                nav_rows.push(LibraryNavRow::new(key, activate));
            }
            y_cursor += 10.0;
        }
        let content_height = y_cursor + 12.0;

        let active_nav_rows = if *filters_open.read() {
            LibrarySearchBar::filter_nav_rows(&filter_groups)
        } else {
            nav_rows
        };
        let focused_key = use_library_nav(LibrarySection::Downloads, LibraryNavLayout::List, active_nav_rows);

        if !*filters_open.read() && *last_scrolled_cursor.peek() != focused_key {
            last_scrolled_cursor.set(focused_key.clone());
            if let Some(target_key) = focused_key.as_deref()
                && let Some(&(_, item_top, item_h)) = row_offsets.iter().find(|(k, _, _)| k == target_key)
            {
                let vh = *viewport_height.peek();
                scroll_item_into_view(&mut scroll_controller, item_top, item_h, vh, content_height);
            }
        }

        let top_bar = LibrarySearchBar::new("Search Downloads…", query)
            .filter_title("Filter Downloads…")
            .filter_groups(filter_groups)
            .filters_open(filters_open)
            .auto_focus(!*filters_open.read())
            .active_filter_count(active_filter_count)
            .on_toggle_filter(move |(group_id, option_id): (String, String)| match group_id.as_str() {
                "type" => {
                    if let Some(group) = DownloadFileGroup::from_id(&option_id) {
                        let mut list = selected_groups.write();
                        if let Some(pos) = list.iter().position(|g| *g == group) {
                            list.remove(pos);
                        } else {
                            list.push(group);
                        }
                    }
                }
                "status" => {
                    if let Some(st) = StatusFilter::ALL
                        .into_iter()
                        .find(|st| format!("{st:?}").to_ascii_lowercase() == option_id)
                    {
                        let mut list = statuses.write();
                        if let Some(pos) = list.iter().position(|x| *x == st) {
                            list.remove(pos);
                        } else {
                            list.push(st);
                        }
                    }
                }
                "category" => {
                    let mut list = categories.write();
                    if let Some(pos) = list.iter().position(|x| *x == option_id) {
                        list.remove(pos);
                    } else {
                        list.push(option_id);
                    }
                }
                "queue" => {
                    let mut list = queue_filter.write();
                    if let Some(pos) = list.iter().position(|x| *x == option_id) {
                        list.remove(pos);
                    } else {
                        list.push(option_id);
                    }
                }
                "when" => {
                    let chosen = DownloadWhenFilter::ALL.into_iter().find(|w| w.id() == option_id);
                    if let Some(when_opt) = chosen {
                        let next = if *selected_when.peek() == Some(when_opt) {
                            None
                        } else {
                            Some(when_opt)
                        };
                        selected_when.set(next);
                    }
                }
                _ => {}
            });

        let clear_core = core.clone();
        let sub_bar = (has_finished || active_filter_count > 0).then(|| {
            rect()
                .width(Size::fill())
                .padding(Gaps::new(0.0, 14.0, 4.0, 14.0))
                .direction(Direction::Horizontal)
                .main_align(Alignment::SpaceBetween)
                .cross_align(Alignment::center())
                .child(if active_filter_count > 0 {
                    label()
                        .text(format!(
                            "{} matching",
                            day_groups.iter().map(|g| g.downloads.len()).sum::<usize>()
                        ))
                        .font_size(11.5)
                        .color(theme.color(ThemeRole::TextMuted))
                        .into_element()
                } else {
                    rect().into_element()
                })
                .maybe_child(has_finished.then(|| {
                    crate::ui::kit::PressWrap::new(Corners::Fixed(6.0))
                        .width(Size::auto())
                        // Lifts into glass while pressed, sized to the row (LiquidGlassEverywhere.md).
                        .child(
                            rect()
                                .padding(Gaps::new(3.0, 8.0, 3.0, 8.0))
                                .corner_radius(CornerRadius::new_all(6.0))
                                .cursor(CursorIcon::Pointer)
                                .on_press(move |_| {
                                    clear_core.invoke_or_log(Command::DownloadClearFinished);
                                })
                                .child(
                                    label()
                                        .text("Clear finished")
                                        .font_size(11.5)
                                        .font_weight(FontWeight::MEDIUM)
                                        .color(theme.color(ThemeRole::TextMuted)),
                                ),
                        )
                }))
        });

        let list_body: Element = if combined_downloads.is_empty() {
            rect()
                .width(Size::fill())
                .height(Size::flex(1.0))
                .main_align(Alignment::center())
                .cross_align(Alignment::center())
                .spacing(10.0)
                .padding(Gaps::new_all(24.0))
                .child(
                    Icon::new("downloads")
                        .size(IconSize::Display(32))
                        .duotone(true)
                        .role(ThemeRole::TextMuted),
                )
                .child(
                    label()
                        .text("No downloads found")
                        .font_size(13.5)
                        .color(theme.color(ThemeRole::TextMuted)),
                )
                .into_element()
        } else if day_groups.is_empty() {
            rect()
                .width(Size::fill())
                .height(Size::flex(1.0))
                .main_align(Alignment::center())
                .cross_align(Alignment::center())
                .spacing(10.0)
                .padding(Gaps::new_all(24.0))
                .child(Icon::new("search").size(IconSize::Large).role(ThemeRole::TextMuted))
                .child(
                    label()
                        .text("No matching downloads")
                        .font_size(13.5)
                        .color(theme.color(ThemeRole::TextMuted)),
                )
                .child(KitChip::new("Reset search & filters").on_press(move |_| {
                    query.set(String::new());
                    selected_groups.set(Vec::new());
                    selected_when.set(None);
                    statuses.set(Vec::new());
                    categories.set(Vec::new());
                    queue_filter.set(Vec::new());
                }))
                .into_element()
        } else {
            let prefix_tops = Rc::new(build_prefix_tops(flat_heights));
            let rows = Rc::new(flat_rows);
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
                        lib.nav.set_visible_rows((h / 58.0).floor() as usize);
                    }
                })
                .child(
                    ScrollView::new_controlled(scroll_controller)
                        .width(Size::fill())
                        .height(Size::fill())
                        .child(DownloadsVirtualList {
                            rows,
                            prefix_tops,
                            scroll: scroll_controller,
                            viewport_height: *viewport_height.read(),
                            now_unix,
                            focused_key,
                            entering_ids: Rc::new(entering_snapshot),
                            exiting_ids: Rc::new(exiting_ids),
                        }),
                )
                .into_element()
        };

        let add_core = core.clone();
        let view_switch = rect()
            .width(Size::fill())
            .padding(Gaps::new(0.0, 12.0, 6.0, 12.0))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(6.0)
            .child(
                KitChip::new("Downloads")
                    .selected(!*queues_open.read() && !*grabber_open.read())
                    .on_press(move |_| {
                        queues_open.set(false);
                        grabber_open.set(false);
                    }),
            )
            .child(
                KitChip::new("Queues")
                    .selected(*queues_open.read() && !*grabber_open.read())
                    .on_press(move |_| {
                        queues_open.set(true);
                        grabber_open.set(false);
                    }),
            )
            .child(
                KitChip::new(if grabbed > 0 {
                    format!("Grabber · {grabbed}")
                } else {
                    "Grabber".to_string()
                })
                .selected(*grabber_open.read())
                .on_press(move |_| grabber_open.set(true)),
            )
            .child(rect().width(Size::flex(1.0)))
            .child(IconButton::new("plus", "Add a download").size(26.0).on_press(move |_| {
                add_core.invoke_or_log(Command::DownloadAddDialogOpen {
                    input: None,
                    mode: None,
                });
            }));

        let bulk = BulkBar { selection }.into_element();
        // Links and `.torrent` files dropped on the panel are added.
        let drop_core = core.clone();
        let on_drop = move |e: Event<FileEventData>| {
            let mut links = Vec::new();
            for path in &e.file_paths {
                let text = path.to_string_lossy().into_owned();
                let lower = text.to_ascii_lowercase();
                if lower.ends_with(".torrent") || lower.starts_with("magnet:") {
                    drop_core.invoke_or_log(Command::DownloadTorrentOpen { source: text });
                } else if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("ftp") {
                    links.push(text);
                }
            }
            if !links.is_empty() {
                let mode = (links.len() > 1).then(|| "list".to_string());
                drop_core.invoke_or_log(Command::DownloadAddDialogOpen {
                    input: Some(links.join("\n")),
                    mode,
                });
            }
        };
        let showing_grabber = *grabber_open.read();
        let showing_queues = *queues_open.read() && !showing_grabber;
        rect()
            .width(Size::fill())
            .height(Size::fill())
            .content(Content::Flex)
            .on_sized({
                let drag_ctx = drag_ctx.clone();
                move |e: Event<SizedEventData>| {
                    if let Some(ref dnd) = drag_ctx {
                        dnd.register_downloads_panel(Some(crate::ui::dnd::RectBounds::from_area(e.area)));
                    }
                }
            })
            .on_global_key_down(move |e: Event<KeyboardEventData>| {
                // The modifier's own key press does not carry the modifier yet, so the key itself counts too.
                let is = |k: NamedKey| e.key == Key::Named(k);
                ctrl.set_if_modified(
                    e.modifiers.intersects(Modifiers::CONTROL | Modifiers::META)
                        || is(NamedKey::Control)
                        || is(NamedKey::Meta),
                );
                shift.set_if_modified(e.modifiers.contains(Modifiers::SHIFT) || is(NamedKey::Shift));
                if e.key == Key::Named(NamedKey::Escape) && !selection.selected.peek().is_empty() {
                    let mut sel = selection.selected;
                    sel.set(HashSet::new());
                }
            })
            .on_global_key_up(move |e: Event<KeyboardEventData>| {
                let is = |k: NamedKey| e.key == Key::Named(k);
                ctrl.set_if_modified(
                    !(is(NamedKey::Control) || is(NamedKey::Meta))
                        && e.modifiers.intersects(Modifiers::CONTROL | Modifiers::META),
                );
                shift.set_if_modified(!is(NamedKey::Shift) && e.modifiers.contains(Modifiers::SHIFT));
            })
            .on_file_drop(on_drop)
            .child(top_bar)
            .child(view_switch)
            .maybe_child((!showing_queues && !showing_grabber).then_some(sub_bar).flatten())
            .child(if showing_grabber {
                super::grabber::GrabberPanel.into_element()
            } else if showing_queues {
                super::queues::QueuesPanel.into_element()
            } else {
                list_body
            })
            .child(bulk)
    }
}

/// The bar that slides up while rows are selected: pause, resume, move to a queue, remove, delete files.
#[derive(Clone, PartialEq)]
struct BulkBar {
    selection: DownloadSelection,
}

impl Component for BulkBar {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let ids: Vec<DownloadId> = self.selection.selected.read().iter().copied().collect();
        let count = ids.len();
        let slide = use_animation_with_dependencies(&(count > 0), |conf, open| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            if *open {
                AnimNum::new(0.0, 1.0)
                    .duration(Duration::from_millis(220))
                    .function(motion::ease_out_fn())
            } else {
                AnimNum::new(1.0, 0.0)
                    .duration(Duration::from_millis(160))
                    .function(motion::ease_out_fn())
            }
        });
        let t = slide.get().value().clamp(0.0, 1.0);
        let mut last_count = use_state(|| 0usize);
        if count > 0 && *last_count.peek() != count {
            last_count.set(count);
        }
        if t <= 0.001 {
            return rect().into_element();
        }
        let shown = (*last_count.read()).max(1);
        let each = |core: &crate::ui::core_view::CoreView, ids: &[DownloadId], make: fn(DownloadId) -> Command| {
            for id in ids {
                core.invoke_or_log(make(*id));
            }
        };
        let (c1, c2, c3, c4) = (core.clone(), core.clone(), core.clone(), core.clone());
        let (i1, i2, i3, i4) = (ids.clone(), ids.clone(), ids.clone(), ids.clone());
        let mut sel = self.selection.selected;
        let mut sel2 = sel;
        let mut sel3 = sel;
        let queues = queue_names(&core);
        // A button that opens a menu of the queues to move the selection to.
        let menu_state = try_use_menu_state();
        let assign_ids: Vec<u64> = ids.iter().map(|d| d.0).collect();
        let queue_picker = rect()
            .on_mouse_down(move |e: Event<MouseEventData>| {
                e.stop_propagation();
                let Some(ms) = menu_state else {
                    return;
                };
                let list = format!(
                    "[{}]",
                    assign_ids.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",")
                );
                let items = queues
                    .iter()
                    .map(|(qid, qname)| {
                        zendia_browser_core::menus::ResolvedMenuItem::action(
                            format!("bulk.queue.{qid}"),
                            qname.clone(),
                            "download.queue.assign",
                        )
                        .with_arg("download_ids", list.clone())
                        .with_arg("queue_id", qid.clone())
                    })
                    .collect();
                ms.open_context_menu(OpenContextMenu {
                    position: (e.global_location.x as f32, e.global_location.y as f32),
                    items,
                    tab_id: None,
                    open_submenu: None,
                });
            })
            .child(IconButton::new("arrow-right", "Move to queue").size(26.0));
        rect()
            .width(Size::fill())
            .height(Size::px(58.0 * t))
            .overflow(Overflow::Clip)
            .child(
                rect()
                    .width(Size::fill())
                    .offset_y(20.0 * (1.0 - t))
                    .opacity(t)
                    .padding(Gaps::new(8.0, 10.0, 10.0, 10.0))
                    .spacing(6.0)
                    .background(theme.color(ThemeRole::SurfaceRaised))
                    .corner_radius(CornerRadius::new_all(14.0))
                    .child(
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::center())
                            .spacing(4.0)
                            .child(
                                label()
                                    .width(Size::flex(1.0))
                                    .text(format!("{shown} selected"))
                                    .font_size(12.0)
                                    .font_weight(FontWeight::SEMI_BOLD)
                                    .color(theme.color(ThemeRole::Text)),
                            )
                            .child(IconButton::new("pause", "Pause").size(26.0).on_press(move |_| {
                                each(&c1, &i1, |download_id| Command::DownloadPause { download_id })
                            }))
                            .child(IconButton::new("play", "Resume").size(26.0).on_press(move |_| {
                                each(&c2, &i2, |download_id| Command::DownloadResume { download_id })
                            }))
                            .child(queue_picker)
                            .child(
                                IconButton::new("trash", "Remove from list")
                                    .size(26.0)
                                    .on_press(move |_| {
                                        each(&c3, &i3, |download_id| Command::DownloadRemove { download_id });
                                        sel.set(HashSet::new());
                                    }),
                            )
                            .child(IconButton::new("delete", "Delete files").size(26.0).on_press(move |_| {
                                for download_id in &i4 {
                                    c4.invoke_or_log(Command::DownloadDelete {
                                        download_id: *download_id,
                                        with_file: true,
                                    });
                                }
                                sel2.set(HashSet::new());
                            }))
                            .child(
                                IconButton::new("close", "Clear selection")
                                    .size(26.0)
                                    .on_press(move |_| {
                                        sel3.set(HashSet::new());
                                    }),
                            ),
                    ),
            )
            .into_element()
    }
}

#[derive(Clone, PartialEq)]
enum DownloadFlatRow {
    Header { day_index: u64, label: String },
    Item(Box<Download>),
}

#[derive(Clone, PartialEq)]
struct DownloadsVirtualList {
    rows: Rc<Vec<DownloadFlatRow>>,
    prefix_tops: Rc<Vec<f32>>,
    scroll: ScrollController,
    viewport_height: f32,
    now_unix: u64,
    focused_key: Option<String>,
    entering_ids: Rc<HashSet<DownloadId>>,
    exiting_ids: Rc<HashSet<DownloadId>>,
}

impl Component for DownloadsVirtualList {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let (_, scroll_y): (i32, i32) = self.scroll.into();
        let win = compute_variable_window(&self.prefix_tops, scroll_y, self.viewport_height, DEFAULT_OVERSCAN_PX);

        let mut slice = rect().width(Size::fill());
        for idx in win.range {
            match &self.rows[idx] {
                DownloadFlatRow::Header { day_index, label: text } => {
                    slice = slice.child(
                        rect()
                            .key(format!("dl-hdr:{day_index}"))
                            .width(Size::fill())
                            .height(Size::px(32.0))
                            .padding(Gaps::new(10.0, 10.0, 4.0, 10.0))
                            .child(
                                label()
                                    .text(text.clone())
                                    .font_size(11.5)
                                    .font_weight(FontWeight::BOLD)
                                    .color(theme.color(ThemeRole::TextMuted)),
                            ),
                    );
                }
                DownloadFlatRow::Item(download) => {
                    let row_key = format!("download:{}", download.id.0);
                    let focused = self.focused_key.as_deref() == Some(row_key.as_str());
                    let animate_enter = self.entering_ids.contains(&download.id);
                    let exiting = self.exiting_ids.contains(&download.id);
                    slice = slice.child(
                        rect()
                            .key(format!("dl-slot:{}", download.id.0))
                            .width(Size::fill())
                            .height(Size::px(58.0))
                            .padding(Gaps::new(0.0, 0.0, 2.0, 0.0))
                            .child(DownloadRow {
                                download: (**download).clone(),
                                now_unix: self.now_unix,
                                focused,
                                animate_enter,
                                exiting,
                                key: DiffKey::from(&download.id.0),
                            }),
                    );
                }
            }
        }

        rect()
            .width(Size::fill())
            .padding(Gaps::new(0.0, 8.0, 12.0, 8.0))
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

#[derive(Clone, PartialEq)]
struct DownloadRow {
    download: Download,
    now_unix: u64,
    focused: bool,
    animate_enter: bool,
    exiting: bool,
    key: DiffKey,
}

impl KeyExt for DownloadRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for DownloadRow {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let menu_state = try_use_menu_state();
        let details_state = try_use_download_details_state();
        let drag_ctx = crate::ui::dnd::try_use_drag_context();
        let page_ctx = try_consume_context::<crate::ui::page::surface_store::PageSurfaceContext>();
        let mut hovered = use_state(|| false);
        let mut row_area = use_state(|| (0.0f32, 0.0f32, 0.0f32, 0.0f32));
        let mut drag_origin = use_state(|| None::<(f32, f32)>);
        let mut did_drag = use_state(|| false);

        let target_fraction = progress_fraction(&self.download).unwrap_or(0.25);
        let target_bytes = self.download.bytes_received as f32;
        let mut prev_fraction = use_state(|| target_fraction);
        let mut prev_bytes = use_state(|| target_bytes);

        let fraction_anim = use_animation_with_dependencies(&target_fraction, move |conf, target| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let from = *prev_fraction.peek();
            prev_fraction.set(*target);
            let start = if *target < from { *target } else { from };
            AnimNum::new(start, *target)
                .duration(Duration::from_millis(240))
                .ease(Ease::Out)
                .function(motion::ease_out_fn())
        });
        let bytes_anim = use_animation_with_dependencies(&target_bytes, move |conf, target| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let from = *prev_bytes.peek();
            prev_bytes.set(*target);
            let start = if *target < from { *target } else { from };
            AnimNum::new(start, *target)
                .duration(Duration::from_millis(240))
                .ease(Ease::Out)
                .function(motion::ease_out_fn())
        });
        let presence_anim = use_animation_with_dependencies(&self.exiting, {
            let animate_enter = self.animate_enter;
            move |conf, is_exiting| {
                if *is_exiting {
                    conf.on_creation(OnCreation::Run);
                    conf.on_change(OnChange::Rerun);
                    AnimNum::new(1.0, 0.0)
                        .duration(Duration::from_millis(180))
                        .ease(Ease::Out)
                        .function(motion::ease_out_fn())
                } else {
                    conf.on_creation(if animate_enter {
                        OnCreation::Run
                    } else {
                        OnCreation::Finish
                    });
                    conf.on_change(OnChange::Finish);
                    AnimNum::new(0.0, 1.0)
                        .duration(Duration::from_millis(200))
                        .ease(Ease::Out)
                        .function(motion::ease_out_fn())
                }
            }
        });

        let eased_fraction = fraction_anim.get().value().clamp(0.0, 1.0);
        let eased_bytes = bytes_anim.get().value().max(0.0).round() as u64;
        let presence_t = presence_anim.get().value().clamp(0.0, 1.0);

        let is_hovered = *hovered.read() && !self.exiting;
        let download = &self.download;
        let download_id = download.id;
        let pending = is_pending(download);
        let missing = download.status == DownloadStatus::Completed && !download.file_exists;

        let status_line = if is_hovered && !pending {
            format_display_url(&download.url)
        } else if pending && download.status == DownloadStatus::InProgress {
            let mut eased_dl = download.clone();
            eased_dl.bytes_received = eased_bytes.min(download.total_bytes.unwrap_or(u64::MAX));
            format_status_line(&eased_dl, self.now_unix)
        } else {
            format_status_line(download, self.now_unix)
        };
        // Through a debrid account: the row says which ("via Real-Debrid").
        let via = zendia_browser_core::downloads::debrid::via(&core.model().read().download_prefs.accounts, download);
        let status_line = match via {
            Some(v) if !is_hovered => format!("{status_line} · via {v}"),
            _ => status_line,
        };

        let status_color = match &download.status {
            DownloadStatus::Failed { .. } | DownloadStatus::Damaged { .. } => theme.color(ThemeRole::Danger),
            _ if download.open_when_done && pending && download.status != DownloadStatus::Paused => {
                theme.color(ThemeRole::Accent)
            }
            _ => theme.color(ThemeRole::TextMuted),
        };

        let icon_box = build_download_icon_box(download, eased_fraction, &theme);

        let press_core = core.clone();
        let press_status = download.status.clone();
        let exiting = self.exiting;
        let selection = try_consume_context::<DownloadSelection>();
        let is_selected = selection.is_some_and(|s| s.selected.read().contains(&download_id));
        let on_row_press = move |_| {
            if *did_drag.peek() {
                did_drag.set(false);
                return;
            }
            if exiting {
                return;
            }
            // Ctrl-click toggles a row in the selection, Shift-click selects from the last one; a plain click with a
            // selection only clears it.
            if let Some(s) = selection {
                let (ctrl, shift) = (*s.ctrl.peek(), *s.shift.peek());
                let mut sel = s.selected;
                let mut anchor = s.anchor;
                if ctrl {
                    let mut set = sel.peek().clone();
                    if !set.remove(&download_id) {
                        set.insert(download_id);
                    }
                    sel.set(set);
                    anchor.set(Some(download_id));
                    return;
                }
                if shift {
                    let order = s.order.peek().clone();
                    let from = anchor
                        .peek()
                        .and_then(|a| order.iter().position(|x| *x == a))
                        .unwrap_or(0);
                    if let Some(to) = order.iter().position(|x| *x == download_id) {
                        let (a, b) = (from.min(to), from.max(to));
                        sel.set(order[a..=b].iter().copied().collect());
                    }
                    return;
                }
                if !sel.peek().is_empty() {
                    sel.set(HashSet::new());
                    return;
                }
            }
            let cmd = match press_status {
                DownloadStatus::Queued
                | DownloadStatus::Probing
                | DownloadStatus::InProgress
                | DownloadStatus::Verifying
                | DownloadStatus::WaitingToRetry { .. } => Command::DownloadToggleOpenWhenDone { download_id },
                DownloadStatus::Paused => Command::DownloadResume { download_id },
                DownloadStatus::Failed { .. } | DownloadStatus::Damaged { .. } | DownloadStatus::Cancelled => {
                    Command::DownloadRetry { download_id }
                }
                DownloadStatus::Completed => Command::DownloadOpen { download_id },
            };
            press_core.invoke_or_log(cmd);
        };

        let ctx_download = download.clone();
        let ctx_core = core.clone();
        let on_mouse_down = move |e: Event<MouseEventData>| {
            if e.button == Some(MouseButton::Right) {
                e.stop_propagation();
                if let Some(ms) = menu_state {
                    ms.open_context_menu(OpenContextMenu {
                        position: (e.global_location.x as f32, e.global_location.y as f32),
                        items: {
                            let mut items =
                                build_download_context_menu_with_queues(&ctx_download, &queue_names(&ctx_core));
                            items.extend(zendia_browser_core::downloads::debrid::menu_item(
                                &ctx_core.model().read().download_prefs.accounts,
                                &ctx_download,
                            ));
                            items
                        },
                        tab_id: None,
                        open_submenu: None,
                    });
                }
            }
        };

        let is_details_open = details_state
            .and_then(|ds| *ds.open_id.read())
            .is_some_and(|id| id == download_id);
        // Action buttons appear on hover, keyboard focus, or when the row's Details popover is open.
        let show_controls = is_hovered || self.focused || is_details_open;
        let actions = show_controls.then(|| build_row_actions(download, &core, menu_state, row_area));

        let row_bg = if is_selected {
            theme.color(ThemeRole::Selection)
        } else if is_hovered || is_details_open {
            theme.color(ThemeRole::Hover)
        } else {
            Color::TRANSPARENT
        };

        let target_path_str = download.target_path.as_deref().unwrap_or("");
        let can_drag_file =
            download.status == DownloadStatus::Completed && download.file_exists && !target_path_str.is_empty();
        let drag_path = std::path::PathBuf::from(target_path_str);
        let drag_url = download.url.clone();
        let drag_filename = download.filename.clone();
        let drag_core = core.clone();

        let content = crate::ui::kit::PressWrap::new(Corners::Fixed(16.0))
            .width(Size::fill())
            // Lifts into glass while pressed, sized to the row (LiquidGlassEverywhere.md).
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(9.0, 10.0, 9.0, 10.0))
                    .corner_radius(CornerRadius::new_all(16.0))
                    .background(row_bg)
                    .maybe(missing, |r| r.opacity(0.6))
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(10.0)
                    .cursor(CursorIcon::Pointer)
                    .on_sized(move |e: Event<SizedEventData>| {
                        let next = (e.area.min_x(), e.area.min_y(), e.area.width(), e.area.height());
                        if *row_area.peek() != next {
                            row_area.set(next);
                        }
                        if let Some(ds) = details_state {
                            ds.record_row_anchor(
                                download_id,
                                AnchorRect {
                                    x: next.0,
                                    y: next.1,
                                    width: next.2,
                                    height: next.3,
                                },
                            );
                        }
                    })
                    .on_pointer_over(move |_| hovered.set(true))
                    .on_pointer_out(move |_| hovered.set(false))
                    .on_pointer_down(move |e: Event<PointerEventData>| {
                        if e.button() == Some(MouseButton::Left) && can_drag_file && !exiting {
                            did_drag.set(false);
                            drag_origin.set(Some((e.global_location().x as f32, e.global_location().y as f32)));
                        }
                    })
                    .on_global_pointer_move({
                        let drag_ctx = drag_ctx.clone();
                        let drag_page = page_ctx.clone();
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
                                        zendia_browser_core::dnd::DragPayload::Download {
                                            download_id,
                                            path: drag_path.clone(),
                                            url: drag_url.clone(),
                                            filename: drag_filename.clone(),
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
                    .on_mouse_down(on_mouse_down)
                    .on_press(on_row_press)
                    .child(icon_box)
                    .child(
                        rect()
                            .width(Size::flex(1.0))
                            .spacing(3.0)
                            .overflow(Overflow::Clip)
                            .child(
                                label()
                                    .text(download.filename.clone())
                                    .font_size(13.5)
                                    .font_weight(FontWeight::MEDIUM)
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis)
                                    .color(theme.color(ThemeRole::Text)),
                            )
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .direction(Direction::Horizontal)
                                    .content(Content::Flex)
                                    .cross_align(Alignment::center())
                                    .spacing(5.0)
                                    .maybe_child(download.server_country.clone().filter(|_| !is_hovered).map(|c| {
                                        Flag {
                                            country: c,
                                            height: 9.0,
                                        }
                                    }))
                                    .child(
                                        label()
                                            .width(Size::flex(1.0))
                                            .text(status_line)
                                            .font_size(11.5)
                                            .max_lines(1)
                                            .text_overflow(TextOverflow::Ellipsis)
                                            .color(status_color),
                                    ),
                            ),
                    )
                    .maybe_child(actions),
            );

        let ringed = LibraryCursorRing::new(self.focused && !self.exiting, content)
            .corner_radius(16.0)
            .row_key(format!("download:{}", download_id.0));

        if presence_t < 0.999 {
            rect()
                .width(Size::fill())
                .height(Size::px(56.0 * presence_t))
                .overflow(Overflow::Clip)
                .opacity(presence_t)
                .offset_y(-8.0 * (1.0 - presence_t))
                .child(ringed)
                .into_element()
        } else {
            ringed.into_element()
        }
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

fn build_row_actions(
    download: &Download,
    core: &crate::ui::core_view::CoreView,
    menu_state: Option<crate::ui::chrome::menus::MenuViewState>,
    row_area: State<(f32, f32, f32, f32)>,
) -> Element {
    let download_id: DownloadId = download.id;
    let mut actions = rect()
        .direction(Direction::Horizontal)
        .cross_align(Alignment::center())
        .spacing(2.0);

    if can_stop_keep(download) {
        let stop_core = core.clone();
        actions = actions.child(
            IconButton::new("check", "Stop and keep")
                .size(26.0)
                .icon_size(IconSize::Regular)
                .role(ThemeRole::Accent)
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    stop_core.invoke_or_log(Command::DownloadStopKeep { download_id });
                }),
        );
    }

    if can_pause(download) {
        let pause_core = core.clone();
        actions = actions.child(
            IconButton::new("pause", "Pause download")
                .size(26.0)
                .icon_size(IconSize::Regular)
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    pause_core.invoke_or_log(Command::DownloadPause { download_id });
                }),
        );
    }

    if can_resume(download) {
        let resume_core = core.clone();
        actions = actions.child(
            IconButton::new("play", "Resume download")
                .size(26.0)
                .icon_size(IconSize::Regular)
                .role(ThemeRole::Accent)
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    resume_core.invoke_or_log(Command::DownloadResume { download_id });
                }),
        );
    }

    if can_cancel(download) {
        let cancel_core = core.clone();
        actions = actions.child(
            IconButton::new("close", "Cancel download")
                .size(26.0)
                .icon_size(IconSize::Regular)
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    cancel_core.invoke_or_log(Command::DownloadCancel { download_id });
                }),
        );
    }

    if needs_start_over(download) && can_start_over(download) {
        let start_over_core = core.clone();
        actions = actions.child(
            IconButton::new("reload", "Start over")
                .size(26.0)
                .icon_size(IconSize::Regular)
                .role(ThemeRole::Danger)
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    start_over_core.invoke_or_log(Command::DownloadStartOver { download_id });
                }),
        );
    } else if can_retry(download) {
        let retry_core = core.clone();
        actions = actions.child(
            IconButton::new("reload", "Retry download")
                .size(26.0)
                .icon_size(IconSize::Regular)
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    retry_core.invoke_or_log(Command::DownloadRetry { download_id });
                }),
        );
    }

    if has_file(download) {
        let show_core = core.clone();
        actions = actions.child(
            IconButton::new("folder", "Show in folder")
                .size(26.0)
                .icon_size(IconSize::Regular)
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    show_core.invoke_or_log(Command::DownloadShowInFolder { download_id });
                }),
        );
    }

    let details_core = core.clone();
    actions = actions.child(
        IconButton::new("info", "Download details")
            .size(26.0)
            .icon_size(IconSize::Regular)
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                details_core.invoke_or_log(Command::DownloadOpenDetails { download_id });
            }),
    );

    let menu_download = download.clone();
    let menu_queues = queue_names(core);
    let menu_debrid =
        zendia_browser_core::downloads::debrid::menu_item(&core.model().read().download_prefs.accounts, download);
    actions = actions.child(
        IconButton::new("menu", "More options")
            .size(26.0)
            .icon_size(IconSize::Regular)
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                if let Some(ms) = menu_state {
                    let (x, y, w, h) = *row_area.peek();
                    ms.open_context_menu(OpenContextMenu {
                        position: (x + w - 24.0, y + h),
                        items: {
                            let mut items = build_download_context_menu_with_queues(&menu_download, &menu_queues);
                            items.extend(menu_debrid.clone());
                            items
                        },
                        tab_id: None,
                        open_submenu: None,
                    });
                }
            }),
    );

    actions.into_element()
}

fn build_download_icon_box(
    download: &Download,
    eased_fraction: f32,
    theme: &crate::ui::theme::ResolvedTheme,
) -> Element {
    if is_pending(download) {
        let fraction = eased_fraction;
        let paused = download.status == DownloadStatus::Paused;
        let accent = theme.rgba(ThemeRole::Accent);
        let arc_color = if paused {
            accent.with_alpha(0.5).to_color()
        } else {
            accent.to_color()
        };
        let track_color = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(36, 255, 255, 255),
            ResolvedScheme::Light => Color::from_argb(30, 0, 0, 0),
        };
        let sk_arc = SkColor::from_argb(arc_color.a(), arc_color.r(), arc_color.g(), arc_color.b());
        let sk_track = SkColor::from_argb(track_color.a(), track_color.r(), track_color.g(), track_color.b());

        let ring = RenderCallback::new(move |ctx| {
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                paint_progress_ring(canvas, ctx.size.width, ctx.size.height, fraction, sk_track, sk_arc);
            }
        });

        let inner_icon = if paused { "pause" } else { "arrow-down" };
        return rect()
            .width(Size::px(34.0))
            .height(Size::px(34.0))
            .center()
            .background(Fill::Callback(ring))
            .child(Icon::new(inner_icon).size(IconSize::Regular).role(ThemeRole::Accent))
            .into_element();
    }

    if has_file(download)
        && downloads::can_draw_thumbnail(&download.filename)
        && let Some(path) = download.target_path.as_deref()
        && PathBuf::from(path).is_file()
    {
        return rect()
            .width(Size::px(34.0))
            .height(Size::px(34.0))
            .corner_radius(CornerRadius::new_all(6.0))
            .overflow(Overflow::Clip)
            .child(
                ImageViewer::new(PathBuf::from(path))
                    .width(Size::px(34.0))
                    .height(Size::px(34.0))
                    .aspect_ratio(AspectRatio::Max)
                    .image_cover(ImageCover::Center),
            )
            .into_element();
    }

    let (icon_name, role) = match &download.status {
        DownloadStatus::Failed { .. } | DownloadStatus::Damaged { .. } => ("warning", ThemeRole::Danger),
        DownloadStatus::Cancelled => ("close", ThemeRole::TextMuted),
        _ => download_file_icon(&download.filename, download.kind),
    };

    let tile_bg = match theme.scheme {
        ResolvedScheme::Dark => Color::from_argb(24, 255, 255, 255),
        ResolvedScheme::Light => Color::from_argb(18, 0, 0, 0),
    };

    rect()
        .width(Size::px(34.0))
        .height(Size::px(34.0))
        .corner_radius(CornerRadius::new_all(8.0))
        .background(tile_bg)
        .center()
        .child(Icon::new(icon_name).size(IconSize::Large).duotone(true).role(role))
        .into_element()
}

fn ring_sin(mut x: f32) -> f32 {
    x = (x + PI).rem_euclid(2.0 * PI) - PI;
    let b = 4.0 / PI;
    let c = -4.0 / (PI * PI);
    let y = b * x + c * x * x.abs();
    0.225 * (y * y.abs() - y) + y
}

fn ring_cos(x: f32) -> f32 {
    ring_sin(x + PI * 0.5)
}

fn paint_progress_ring(canvas: &Canvas, width: f32, height: f32, fraction: f32, track: SkColor, arc: SkColor) {
    let cx = width * 0.5;
    let cy = height * 0.5;
    let radius = (width.min(height) * 0.5) - 2.5;

    let mut track_paint = Paint::default();
    track_paint.set_anti_alias(true);
    track_paint.set_style(PaintStyle::Stroke);
    track_paint.set_stroke_width(2.6);
    track_paint.set_color(track);
    canvas.draw_circle(SkPoint::new(cx, cy), radius, &track_paint);

    let sweep = (fraction.clamp(0.05, 1.0)) * 2.0 * PI;
    let start = -PI * 0.5;
    let steps = 32usize;
    let mut pb = PathBuilder::new();
    for step in 0..=steps {
        let ang = start + sweep * (step as f32 / steps as f32);
        let pt = SkPoint::new(cx + radius * ring_cos(ang), cy + radius * ring_sin(ang));
        if step == 0 {
            pb.move_to(pt);
        } else {
            pb.line_to(pt);
        }
    }

    let mut arc_paint = Paint::default();
    arc_paint.set_anti_alias(true);
    arc_paint.set_style(PaintStyle::Stroke);
    arc_paint.set_stroke_cap(PaintCap::Round);
    arc_paint.set_stroke_width(2.8);
    arc_paint.set_color(arc);
    canvas.draw_path(&pb.detach(), &arc_paint);
}
