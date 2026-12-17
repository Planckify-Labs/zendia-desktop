/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Native Task Manager secondary OS window (`ProcessManagerWindow` port) showing live browser processes grouped by
//! site, sortable by Name / CPU / Memory / PID / Can unload, searchable, with 1-second refresh and End Process.

use crate::ui::core_view::{use_core, use_provide_core_with_observer};
use crate::ui::devtools::{GlassActionButton, GlassActionTone};
use crate::ui::kit::Pressable;
use crate::ui::kit::{Icon, IconSize, TextField, use_provide_text_focus};
use crate::ui::liquid_glass::{WindowGlass, use_glass_tokens};
use crate::ui::theme::{ResolvedScheme, ThemeRole, use_provide_theme, use_theme};
use freya::prelude::*;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zendia_browser_core::BrowserCore;
use zendia_browser_core::commands::Command;
use zendia_browser_core::devtools::{
    CanUnloadStatus, DevToolsAction, ProcessSnapshot, ProcessType, TaskManagerRow, TaskManagerSortColumn,
    build_task_manager_table, format_memory_binary,
};

const WINDOW_WIDTH: f64 = 840.0;
const WINDOW_HEIGHT: f64 = 600.0;

/// Shared handle managing the secondary Task Manager OS window opened from the browser.
#[derive(Clone, Default)]
pub struct TaskManagerWindowHost {
    window_id: Arc<Mutex<Option<freya::winit::window::WindowId>>>,
}

impl TaskManagerWindowHost {
    pub fn open_os_window(&self, core: Arc<dyn BrowserCore>) {
        if let Some(win_id) = *self.window_id.lock().unwrap_or_else(|e| e.into_inner()) {
            Platform::get().focus_window(win_id);
            return;
        }
        let slot = Arc::clone(&self.window_id);
        let on_close_slot = Arc::clone(&self.window_id);
        spawn_global(async move {
            let app = TaskManagerOsWindowApp { core };
            let glass = crate::ui::chrome::window_glass_enabled();
            let config = crate::ui::identity::window_config(app)
                .with_transparency(glass)
                .with_background(if glass { Color::TRANSPARENT } else { Color::WHITE })
                .with_title("Task Manager — Zendia")
                .with_size(WINDOW_WIDTH, WINDOW_HEIGHT)
                .with_min_size(640.0, 400.0)
                .with_on_close(move |_, _| {
                    *on_close_slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    CloseDecision::Close
                });
            let launched = Platform::get().launch_window(config).await;
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(launched);
        });
    }

    pub fn close_os_window(&self) {
        if let Some(win_id) = self.window_id.lock().unwrap_or_else(|e| e.into_inner()).take() {
            Platform::get().close_window(win_id);
        }
    }
}

/// Installs [`TaskManagerWindowHost`] into Freya context for the main browser window.
pub fn use_provide_task_manager_host() -> TaskManagerWindowHost {
    let host = use_hook(TaskManagerWindowHost::default);
    use_provide_context({
        let host = host.clone();
        move || host
    })
}

struct TaskManagerOsWindowApp {
    core: Arc<dyn BrowserCore>,
}

impl App for TaskManagerOsWindowApp {
    fn render(&self) -> impl IntoElement {
        let core = use_provide_core_with_observer(Arc::clone(&self.core), |_| {});
        let _theme = use_provide_theme(&core);
        let _appearance = crate::ui::theme::use_browser_glass_appearance(&core);
        let _text_focus = use_provide_text_focus();

        // Live 1-second refresh polling Hub's `process_snapshots`.
        use_hook({
            let core = core.clone();
            move || {
                core.invoke_or_log(Command::DevTools(DevToolsAction::TaskManagerRefresh));
                spawn_in_window(async move {
                    loop {
                        timer(Duration::from_secs(1)).await;
                        core.invoke_or_log(Command::DevTools(DevToolsAction::TaskManagerRefresh));
                    }
                });
            }
        });

        TaskManagerView::new().in_os_window(true)
    }
}

/// Complete Task Manager UI surface usable both inside its own glass OS window and embedded in `zendia-gallery`.
#[derive(Clone, PartialEq)]
pub struct TaskManagerView {
    snapshots_override: Option<Vec<ProcessSnapshot>>,
    initial_filter: Option<String>,
    initial_expanded: Vec<String>,
    in_os_window: bool,
    key: DiffKey,
}

impl KeyExt for TaskManagerView {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Default for TaskManagerView {
    fn default() -> Self {
        Self::new()
    }
}

impl TaskManagerView {
    pub fn new() -> Self {
        Self {
            snapshots_override: None,
            initial_filter: None,
            initial_expanded: Vec::new(),
            in_os_window: false,
            key: DiffKey::None,
        }
    }

    pub fn with_snapshots(mut self, snapshots: Vec<ProcessSnapshot>) -> Self {
        self.snapshots_override = Some(snapshots);
        self
    }

    pub fn initial_filter(mut self, filter: impl Into<String>) -> Self {
        self.initial_filter = Some(filter.into());
        self
    }

    pub fn initial_expanded(mut self, keys: Vec<String>) -> Self {
        self.initial_expanded = keys;
        self
    }

    pub fn in_os_window(mut self, in_window: bool) -> Self {
        self.in_os_window = in_window;
        self
    }
}

fn process_icon(process_type: ProcessType) -> &'static str {
    match process_type {
        ProcessType::WebContent => "globe",
        _ => "system-process",
    }
}

impl Component for TaskManagerView {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let filter_query = use_state(|| self.initial_filter.clone().unwrap_or_default());
        let mut sort_col = use_state(|| TaskManagerSortColumn::Memory);
        let mut sort_desc = use_state(|| true);
        let mut expanded_sites = use_state(|| {
            let mut set = BTreeSet::new();
            for k in &self.initial_expanded {
                set.insert(k.clone());
            }
            set
        });
        let mut selected_pid = use_state(|| None::<(i32, bool)>);

        let snapshots = if let Some(snaps) = &self.snapshots_override {
            snaps.clone()
        } else {
            core.model().read().process_snapshots.clone()
        };

        let query_str = filter_query.read().clone();
        let cur_col = *sort_col.read();
        let cur_desc = *sort_desc.read();
        let expanded = expanded_sites.read().clone();
        let table = build_task_manager_table(&snapshots, &query_str, cur_col, cur_desc, &expanded);

        let selected = *selected_pid.read();
        let can_end_selected = selected.is_some_and(|(_, can_term)| can_term);
        let selected_pid_val = selected.map(|(pid, _)| pid);

        let glass_appearance = crate::ui::liquid_glass::use_glass_appearance();
        let pane_alpha = if self.in_os_window && crate::ui::chrome::window_glass_enabled() {
            (crate::ui::liquid_glass::window_pane_alpha(&glass_appearance) * 255.0).round() as u8
        } else {
            238
        };
        let bg = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(pane_alpha, 22, 24, 30),
            ResolvedScheme::Light => Color::from_argb(pane_alpha, 246, 247, 250),
        };
        let header_bg = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(20, 255, 255, 255),
            ResolvedScheme::Light => Color::from_argb(14, 0, 0, 0),
        };
        let divider = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(26, 255, 255, 255),
            ResolvedScheme::Light => Color::from_argb(22, 0, 0, 0),
        };
        let field_bg = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(24, 255, 255, 255),
            ResolvedScheme::Light => Color::from_argb(14, 0, 0, 0),
        };
        let row_sel_bg = theme.rgba(ThemeRole::Accent).with_alpha(0.20).to_color();
        let row_alt_bg = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(10, 255, 255, 255),
            ResolvedScheme::Light => Color::from_argb(8, 0, 0, 0),
        };

        let col_header = |title: &'static str, col: TaskManagerSortColumn, width: Size, align_end: bool| -> Element {
            let active = cur_col == col;
            let label_text = if active {
                format!("{title} {}", if cur_desc { "▾" } else { "▴" })
            } else {
                title.to_string()
            };
            Pressable::new(6.0)
                .child(
                    rect()
                        .width(width)
                        .height(Size::px(28.0))
                        .direction(Direction::Horizontal)
                        .main_align(if align_end { Alignment::End } else { Alignment::Start })
                        .cross_align(Alignment::center())
                        .cursor(CursorIcon::Pointer)
                        .on_press(move |_| {
                            if *sort_col.peek() == col {
                                let next = !*sort_desc.peek();
                                sort_desc.set(next);
                            } else {
                                sort_col.set(col);
                                sort_desc.set(matches!(
                                    col,
                                    TaskManagerSortColumn::Cpu | TaskManagerSortColumn::Memory
                                ));
                            }
                        })
                        .child(
                            label()
                                .text(label_text)
                                .font_size(11.5)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .color(if active {
                                    theme.color(ThemeRole::Text)
                                } else {
                                    theme.color(ThemeRole::TextMuted)
                                })
                                .max_lines(1),
                        ),
                )
                .into_element()
        };

        let rows: Vec<Element> = table
            .rows
            .iter()
            .enumerate()
            .map(|(idx, row)| match row {
                TaskManagerRow::SectionHeader { title, muted } => rect()
                    .key(("sec", idx))
                    .width(Size::fill())
                    .height(Size::px(26.0))
                    .padding(Gaps::new(4.0, 14.0, 0.0, 14.0))
                    .cross_align(Alignment::center())
                    .direction(Direction::Horizontal)
                    .child(
                        label()
                            .text(title.to_uppercase())
                            .font_size(10.5)
                            .font_weight(FontWeight::BOLD)
                            .color(if *muted {
                                theme.color(ThemeRole::TextMuted)
                            } else {
                                theme.color(ThemeRole::Accent)
                            })
                            .max_lines(1),
                    )
                    .into_element(),
                TaskManagerRow::SiteGroup {
                    site_key,
                    label: site_label,
                    note,
                    expanded: is_exp,
                    cpu_percent,
                    memory_usage_bytes,
                    can_unload,
                    ..
                } => {
                    let toggle_key = site_key.clone();
                    let title_text = if note.is_empty() {
                        site_label.clone()
                    } else {
                        format!("{site_label}  ·  {note}")
                    };
                    Pressable::new(6.0)
                        .width(Size::fill())
                        .key(("site", idx))
                        .child(
                            rect()
                                .width(Size::fill())
                                .height(Size::px(32.0))
                                .padding(Gaps::new(0.0, 14.0, 0.0, 14.0))
                                .direction(Direction::Horizontal)
                                .content(Content::Flex)
                                .cross_align(Alignment::center())
                                .spacing(8.0)
                                .background(if idx % 2 == 1 { row_alt_bg } else { Color::TRANSPARENT })
                                .cursor(CursorIcon::Pointer)
                                .on_press(move |_| {
                                    let mut set = expanded_sites.write();
                                    if !set.remove(&toggle_key) {
                                        set.insert(toggle_key.clone());
                                    }
                                })
                                .child(
                                    rect()
                                        .width(Size::flex(1.0))
                                        .direction(Direction::Horizontal)
                                        .cross_align(Alignment::center())
                                        .spacing(6.0)
                                        .child(
                                            Icon::new(if *is_exp { "chevron-down" } else { "chevron-right" })
                                                .size(IconSize::Small)
                                                .role(ThemeRole::TextMuted),
                                        )
                                        .child(Icon::new("globe").size(IconSize::Small).role(ThemeRole::Accent))
                                        .child(
                                            label()
                                                .text(title_text)
                                                .width(Size::flex(1.0))
                                                .font_size(12.5)
                                                .font_weight(FontWeight::SEMI_BOLD)
                                                .color(theme.color(ThemeRole::Text))
                                                .max_lines(1)
                                                .text_overflow(TextOverflow::Ellipsis),
                                        ),
                                )
                                .child(
                                    label()
                                        .text(format!("{cpu_percent:.1}%"))
                                        .width(Size::px(76.0))
                                        .text_align(TextAlign::End)
                                        .font_size(12.0)
                                        .font_family("monospace")
                                        .color(theme.color(ThemeRole::Text))
                                        .max_lines(1),
                                )
                                .child(
                                    label()
                                        .text(format_memory_binary(*memory_usage_bytes))
                                        .width(Size::px(96.0))
                                        .text_align(TextAlign::End)
                                        .font_size(12.0)
                                        .font_family("monospace")
                                        .color(theme.color(ThemeRole::Text))
                                        .max_lines(1),
                                )
                                .child(
                                    label()
                                        .text("—")
                                        .width(Size::px(74.0))
                                        .text_align(TextAlign::End)
                                        .font_size(12.0)
                                        .color(theme.color(ThemeRole::TextMuted))
                                        .max_lines(1),
                                )
                                .child(
                                    label()
                                        .text(can_unload.label())
                                        .width(Size::px(82.0))
                                        .text_align(TextAlign::End)
                                        .font_size(11.5)
                                        .color(theme.color(ThemeRole::TextMuted))
                                        .max_lines(1),
                                ),
                        )
                        .into_element()
                }
                TaskManagerRow::Process {
                    pid,
                    process_type,
                    label: proc_label,
                    indent,
                    muted,
                    cpu_percent,
                    memory_usage_bytes,
                    can_unload,
                    can_terminate,
                    ..
                } => {
                    let is_selected = selected_pid_val == Some(*pid);
                    let pid_val = *pid;
                    let can_term = *can_terminate;
                    let pad_left = 14.0 + f32::from(*indent) * 18.0;
                    let row_bg = if is_selected {
                        row_sel_bg
                    } else if idx % 2 == 1 {
                        row_alt_bg
                    } else {
                        Color::TRANSPARENT
                    };
                    let text_role = if *muted { ThemeRole::TextMuted } else { ThemeRole::Text };
                    Pressable::new(6.0)
                        .width(Size::fill())
                        .key(("proc", idx))
                        .child(
                            rect()
                                .width(Size::fill())
                                .height(Size::px(30.0))
                                .padding(Gaps::new(0.0, 14.0, 0.0, pad_left))
                                .direction(Direction::Horizontal)
                                .content(Content::Flex)
                                .cross_align(Alignment::center())
                                .spacing(8.0)
                                .background(row_bg)
                                .cursor(CursorIcon::Pointer)
                                .on_press(move |_| {
                                    selected_pid.set(Some((pid_val, can_term)));
                                })
                                .child(
                                    rect()
                                        .width(Size::flex(1.0))
                                        .direction(Direction::Horizontal)
                                        .cross_align(Alignment::center())
                                        .spacing(7.0)
                                        .child(
                                            Icon::new(process_icon(*process_type))
                                                .size(IconSize::Small)
                                                .role(ThemeRole::TextMuted),
                                        )
                                        .child(
                                            label()
                                                .text(proc_label.clone())
                                                .width(Size::flex(1.0))
                                                .font_size(12.5)
                                                .color(theme.color(text_role))
                                                .max_lines(1)
                                                .text_overflow(TextOverflow::Ellipsis),
                                        ),
                                )
                                .child(
                                    label()
                                        .text(format!("{cpu_percent:.1}%"))
                                        .width(Size::px(76.0))
                                        .text_align(TextAlign::End)
                                        .font_size(12.0)
                                        .font_family("monospace")
                                        .color(theme.color(text_role))
                                        .max_lines(1),
                                )
                                .child(
                                    label()
                                        .text(format_memory_binary(*memory_usage_bytes))
                                        .width(Size::px(96.0))
                                        .text_align(TextAlign::End)
                                        .font_size(12.0)
                                        .font_family("monospace")
                                        .color(theme.color(text_role))
                                        .max_lines(1),
                                )
                                .child(
                                    label()
                                        .text(pid.to_string())
                                        .width(Size::px(74.0))
                                        .text_align(TextAlign::End)
                                        .font_size(12.0)
                                        .font_family("monospace")
                                        .color(theme.color(ThemeRole::TextMuted))
                                        .max_lines(1),
                                )
                                .child(
                                    label()
                                        .text(can_unload.label())
                                        .width(Size::px(82.0))
                                        .text_align(TextAlign::End)
                                        .font_size(11.5)
                                        .color(match can_unload {
                                            CanUnloadStatus::Yes => theme.color(ThemeRole::Success),
                                            CanUnloadStatus::No => theme.color(ThemeRole::TextMuted),
                                            _ => theme.color(ThemeRole::TextMuted),
                                        })
                                        .max_lines(1),
                                ),
                        )
                        .into_element()
                }
                TaskManagerRow::Tab {
                    title,
                    url,
                    indent,
                    can_unload,
                    ..
                } => {
                    let pad_left = 14.0 + f32::from(*indent) * 18.0;
                    let display = if title.is_empty() { url.clone() } else { title.clone() };
                    rect()
                        .key(("tab", idx))
                        .width(Size::fill())
                        .height(Size::px(26.0))
                        .padding(Gaps::new(0.0, 14.0, 0.0, pad_left))
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(8.0)
                        .child(
                            label()
                                .text(format!("Tab · {display}"))
                                .width(Size::flex(1.0))
                                .font_size(11.5)
                                .color(theme.color(ThemeRole::TextMuted))
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis),
                        )
                        .child(
                            label()
                                .text(can_unload.label())
                                .width(Size::px(82.0))
                                .text_align(TextAlign::End)
                                .font_size(11.0)
                                .color(theme.color(ThemeRole::TextMuted))
                                .max_lines(1),
                        )
                        .into_element()
                }
                TaskManagerRow::Frame {
                    label: frame_label,
                    is_sandboxed,
                    indent,
                    ..
                } => {
                    let pad_left = 14.0 + f32::from(*indent) * 18.0;
                    let suffix = if *is_sandboxed { " (sandboxed)" } else { "" };
                    rect()
                        .key(("frame", idx))
                        .width(Size::fill())
                        .height(Size::px(24.0))
                        .padding(Gaps::new(0.0, 14.0, 0.0, pad_left))
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .child(
                            label()
                                .text(format!("Subframe · {frame_label}{suffix}"))
                                .width(Size::flex(1.0))
                                .font_size(11.0)
                                .color(theme.color(ThemeRole::TextMuted))
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis),
                        )
                        .into_element()
                }
            })
            .collect();

        let end_core = core.clone();
        let copy_core = core.clone();

        let content = rect()
            .width(Size::fill())
            .height(Size::fill())
            .background(bg)
            .content(Content::Flex)
            // Toolbar header
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(12.0, 16.0, 12.0, 16.0))
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(10.0)
                    .child(
                        Icon::new("task-manager")
                            .size(IconSize::Regular)
                            .role(ThemeRole::Accent),
                    )
                    .child(
                        label()
                            .text("Task Manager")
                            .font_size(15.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(theme.color(ThemeRole::Text))
                            .max_lines(1),
                    )
                    .child(rect().width(Size::flex(1.0)))
                    .child(
                        rect()
                            .width(Size::px(250.0))
                            .height(Size::px(30.0))
                            .padding(Gaps::new(0.0, 8.0, 0.0, 8.0))
                            .overflow(Overflow::Clip)
                            .corner_radius(CornerRadius::new_all(8.0))
                            .background(field_bg)
                            .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(divider))
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::center())
                            .spacing(6.0)
                            .child(Icon::new("search").size(IconSize::Small).role(ThemeRole::TextMuted))
                            .child(
                                TextField::new(filter_query)
                                    .placeholder("Filter processes, site, PID…")
                                    .width(Size::flex(1.0)),
                            ),
                    )
                    .child(
                        GlassActionButton::new("Copy PID")
                            .tone(GlassActionTone::Secondary)
                            .compact(true)
                            .enabled(selected_pid_val.is_some())
                            .on_press(move |_| {
                                if let Some(pid) = selected_pid_val {
                                    copy_core.invoke_or_log(Command::PageCopyLink { url: pid.to_string() });
                                }
                            }),
                    )
                    .child(
                        GlassActionButton::new("End Process")
                            .tone(GlassActionTone::Danger)
                            .compact(true)
                            .enabled(can_end_selected)
                            .on_press(move |_| {
                                if let Some(pid) = selected_pid_val {
                                    end_core.invoke_or_log(Command::DevTools(DevToolsAction::TaskManagerTerminate {
                                        pid: i64::from(pid),
                                    }));
                                    selected_pid.set(None);
                                }
                            }),
                    ),
            )
            // Table column header
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(0.0, 14.0, 0.0, 14.0))
                    .background(header_bg)
                    .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(divider))
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .spacing(8.0)
                    .child(col_header("Name", TaskManagerSortColumn::Name, Size::flex(1.0), false))
                    .child(col_header("CPU", TaskManagerSortColumn::Cpu, Size::px(76.0), true))
                    .child(col_header(
                        "Memory",
                        TaskManagerSortColumn::Memory,
                        Size::px(96.0),
                        true,
                    ))
                    .child(col_header("PID", TaskManagerSortColumn::Pid, Size::px(74.0), true))
                    .child(col_header(
                        "Can unload",
                        TaskManagerSortColumn::CanUnload,
                        Size::px(82.0),
                        true,
                    )),
            )
            // Scrollable rows
            .child(
                ScrollView::new()
                    .width(Size::fill())
                    .height(Size::flex(1.0))
                    .child(rect().width(Size::fill()).children(rows)),
            )
            // Summary footer
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::px(34.0))
                    .padding(Gaps::new(0.0, 16.0, 0.0, 16.0))
                    .background(header_bg)
                    .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(divider))
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(16.0)
                    .child(
                        label()
                            .text(format!(
                                "{} processes · {} sites",
                                table.process_count, table.site_count
                            ))
                            .font_size(11.5)
                            .color(theme.color(ThemeRole::TextMuted))
                            .max_lines(1),
                    )
                    .child(rect().width(Size::flex(1.0)))
                    .child(
                        label()
                            .text(format!("Total CPU: {:.1}%", table.total_cpu_percent))
                            .font_size(11.5)
                            .font_family("monospace")
                            .color(theme.color(ThemeRole::Text))
                            .max_lines(1),
                    )
                    .child(
                        label()
                            .text(format!(
                                "Total Memory: {}",
                                format_memory_binary(table.total_memory_bytes)
                            ))
                            .font_size(11.5)
                            .font_family("monospace")
                            .color(theme.color(ThemeRole::Text))
                            .max_lines(1),
                    ),
            );

        let glass_tokens = use_glass_tokens();
        content
            .maybe_child(self.in_os_window.then(|| WindowGlass::new(glass_tokens)))
            .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
