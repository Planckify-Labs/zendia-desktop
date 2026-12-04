// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The Queues view of the Downloads section: every queue with its state, what it holds, and an editor for how many
//! run at once, its schedule (start, stop, days, once, wake the computer), its data quota, retries, and what happens
//! when it is done. The core runs the queues; this view only edits drafts.

use crate::ui::core_view::use_core;
use crate::ui::kit::{IconButton, KitChip, Pill, StaggeredRow, TextField};
use crate::ui::settings::controls::{SettingsButton, SettingsToggleRow};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::current_unix_seconds;
use zendia_browser_core::downloads::queues::{MAIN_QUEUE, Queue, Quota, queue_of};
use zendia_browser_core::downloads::scheduler::{ClockTime, WhenDone, format_local, system_time_zone};
use zendia_browser_core::model::DownloadStatus;
use zendia_module_api::ui::UiTone;

const DAYS: [&str; 7] = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];

fn small_field(
    theme: &crate::ui::theme::ResolvedTheme,
    draft: State<String>,
    placeholder: &str,
    width: f32,
) -> Element {
    rect()
        .width(Size::px(width))
        .height(Size::px(28.0))
        .padding(Gaps::new(0.0, 8.0, 0.0, 8.0))
        .corner_radius(CornerRadius::new_all(7.0))
        .background(theme.color(ThemeRole::Hover))
        .main_align(Alignment::center())
        .font_size(12.0)
        .child(
            TextField::new(draft)
                .placeholder(placeholder.to_string())
                .width(Size::fill())
                .background(Color::TRANSPARENT)
                .focus_background(Color::TRANSPARENT)
                .color(theme.color(ThemeRole::Text))
                .placeholder_color(theme.color(ThemeRole::TextMuted)),
        )
        .into_element()
}

fn row(theme: &crate::ui::theme::ResolvedTheme, name: &str, child: Element) -> Element {
    rect()
        .width(Size::fill())
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .cross_align(Alignment::center())
        .spacing(8.0)
        .child(
            label()
                .width(Size::flex(1.0))
                .text(name.to_string())
                .font_size(12.0)
                .color(theme.color(ThemeRole::Text)),
        )
        .child(child)
        .into_element()
}

/// A compact choice for a narrow panel: the value is a chip that moves to the next choice when pressed.
fn cycle_row(
    theme: &crate::ui::theme::ResolvedTheme,
    name: &str,
    options: Vec<(String, String)>,
    current: String,
    mut on_pick: impl FnMut(String) + 'static,
) -> Element {
    let at = options.iter().position(|(v, _)| *v == current).unwrap_or(0);
    let shown = options.get(at).map(|(_, l)| l.clone()).unwrap_or_default();
    let next = options
        .get((at + 1) % options.len().max(1))
        .map(|(v, _)| v.clone())
        .unwrap_or_default();
    row(
        theme,
        name,
        KitChip::new(format!("{shown} ›"))
            .on_press(move |_| on_pick(next.clone()))
            .into_element(),
    )
}

#[derive(Clone, PartialEq)]
pub struct QueuesPanel;

impl Component for QueuesPanel {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let (queues, downloads) = {
            let model = core.model().read();
            (model.download_queues.clone(), model.downloads.clone())
        };
        let mut editing = use_state(|| None::<String>);
        let mut draft = use_state(|| None::<Queue>);
        let start_text = use_state(String::new);
        let stop_text = use_state(String::new);
        let quota_mb = use_state(String::new);
        let name_text = use_state(String::new);
        let tz = system_time_zone();
        let now = current_unix_seconds();
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);

        let mut open_editor = {
            let (mut start_text, mut stop_text, mut quota_mb, mut name_text) =
                (start_text, stop_text, quota_mb, name_text);
            move |q: Queue| {
                start_text.set(q.schedule.start.map(|t| t.label()).unwrap_or_default());
                stop_text.set(q.schedule.stop.map(|t| t.label()).unwrap_or_default());
                quota_mb.set(q.quota.map(|x| (x.bytes / 1_000_000).to_string()).unwrap_or_default());
                name_text.set(q.name.clone());
                editing.set(Some(q.id.clone()));
                draft.set(Some(q));
            }
        };

        let cards: Vec<Element> = queues
            .queues
            .iter()
            .enumerate()
            .map(|(i, q)| {
                let members: Vec<_> = downloads.iter().filter(|d| queue_of(d) == q.id).collect();
                let waiting = members.iter().filter(|d| d.status == DownloadStatus::Queued).count();
                let running = members
                    .iter()
                    .filter(|d| matches!(d.status, DownloadStatus::InProgress | DownloadStatus::Probing))
                    .count();
                let over_quota = queues.quota_resumes_at(&q.id, now);
                let next = q.schedule.next_start(now, &tz);
                let state = if over_quota.is_some() {
                    Pill::new("Quota reached").tone(UiTone::Warning)
                } else if q.running {
                    Pill::new("Running").tone(UiTone::Success)
                } else {
                    Pill::new("Stopped")
                };
                let mut facts = vec![format!("{running} running · {waiting} waiting")];
                if q.max_active > 0 {
                    facts.push(format!("{} at once", q.max_active));
                }
                if let Some(t) = next {
                    facts.push(format!("starts {}", format_local(t, &tz)));
                }
                if let Some(t) = over_quota {
                    facts.push(format!("goes on {}", format_local(t, &tz)));
                }
                if q.when_done != WhenDone::Nothing {
                    facts.push(format!("then: {}", q.when_done.label().to_lowercase()));
                }
                let (c_toggle, id) = (core.clone(), q.id.clone());
                let running_now = q.running;
                let edit_q = q.clone();
                StaggeredRow::new(i)
                    .animate_on_mount(true)
                    .key(format!("queue-{}", q.id))
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(9.0, 10.0, 9.0, 10.0))
                            .corner_radius(CornerRadius::new_all(12.0))
                            .background(theme.color(ThemeRole::Hover))
                            .spacing(4.0)
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .direction(Direction::Horizontal)
                                    .content(Content::Flex)
                                    .cross_align(Alignment::center())
                                    .spacing(6.0)
                                    .child(
                                        label()
                                            .width(Size::flex(1.0))
                                            .text(q.name.clone())
                                            .font_size(13.0)
                                            .font_weight(FontWeight::SEMI_BOLD)
                                            .max_lines(1)
                                            .text_overflow(TextOverflow::Ellipsis)
                                            .color(text),
                                    )
                                    .child(state)
                                    .child(
                                        IconButton::new(
                                            if running_now { "media-pause" } else { "media-play" },
                                            if running_now { "Stop queue" } else { "Start queue" },
                                        )
                                        .size(26.0)
                                        .on_press(move |_| {
                                            c_toggle.invoke_or_log(if running_now {
                                                Command::DownloadQueueStop { id: id.clone() }
                                            } else {
                                                Command::DownloadQueueStart { id: id.clone() }
                                            });
                                        }),
                                    )
                                    .child(
                                        IconButton::new("settings", "Edit queue")
                                            .size(26.0)
                                            .on_press(move |_| open_editor(edit_q.clone())),
                                    ),
                            )
                            .child(
                                label()
                                    .text(facts.join(" · "))
                                    .font_size(11.0)
                                    .max_lines(2)
                                    .text_overflow(TextOverflow::Ellipsis)
                                    .color(muted),
                            ),
                    )
                    .into_element()
            })
            .collect();

        // The editor for the queue being edited (or a new one).
        let editor: Option<Element> = draft.read().clone().map(|q| {
            let mut set = move |change: Box<dyn FnOnce(&mut Queue)>| {
                let current = draft.peek().clone();
                if let Some(mut d) = current {
                    change(&mut d);
                    draft.set(Some(d));
                }
            };
            let days: Vec<Element> = DAYS
                .iter()
                .enumerate()
                .map(|(i, d)| {
                    let on = q.schedule.days.contains(&(i as u8));
                    KitChip::new(*d)
                        .selected(on)
                        .on_press(move |_| {
                            set(Box::new(move |q: &mut Queue| {
                                if let Some(pos) = q.schedule.days.iter().position(|x| *x == i as u8) {
                                    q.schedule.days.remove(pos);
                                } else {
                                    q.schedule.days.push(i as u8);
                                    q.schedule.days.sort_unstable();
                                }
                            }))
                        })
                        .into_element()
                })
                .collect();
            let save_core = core.clone();
            let remove_core = core.clone();
            let is_built_in = q.is_built_in();
            let qid = q.id.clone();
            let save = move |_| {
                let Some(mut d) = draft.peek().clone() else {
                    return;
                };
                d.name = name_text.peek().trim().to_string();
                d.schedule.start = ClockTime::parse(&start_text.peek());
                d.schedule.stop = ClockTime::parse(&stop_text.peek());
                d.quota = quota_mb
                    .peek()
                    .trim()
                    .parse::<u64>()
                    .ok()
                    .filter(|m| *m > 0)
                    .map(|mb| Quota {
                        bytes: mb * 1_000_000,
                        hours: d.quota.map(|x| x.hours).unwrap_or(24),
                    });
                if save_core.invoke_or_log(Command::DownloadQueueSave { queue: Box::new(d) }) {
                    editing.set(None);
                    draft.set(None);
                }
            };
            let when_options: Vec<(String, String)> = WhenDone::ALL
                .iter()
                .map(|w| (w.id().to_string(), w.label().to_string()))
                .collect();
            rect()
                .width(Size::fill())
                .padding(Gaps::new_all(10.0))
                .corner_radius(CornerRadius::new_all(12.0))
                .background(theme.color(ThemeRole::SurfaceRaised))
                .spacing(6.0)
                .child(row(&theme, "Name", small_field(&theme, name_text, "Queue name", 150.0)))
                .child(cycle_row(
                    &theme,
                    "At once",
                    (0..=8u32)
                        .map(|n| {
                            (
                                n.to_string(),
                                if n == 0 { "No limit".to_string() } else { n.to_string() },
                            )
                        })
                        .collect(),
                    q.max_active.to_string(),
                    move |v: String| set(Box::new(move |q: &mut Queue| q.max_active = v.parse().unwrap_or(0))),
                ))
                .child(
                    SettingsToggleRow::new("On a schedule", q.schedule.enabled, move |v: bool| {
                        set(Box::new(move |q: &mut Queue| q.schedule.enabled = v))
                    })
                    .key("queue-sched"),
                )
                .child(row(&theme, "Start at", small_field(&theme, start_text, "23:00", 70.0)))
                .child(row(&theme, "Stop at", small_field(&theme, stop_text, "07:00", 70.0)))
                .child(rect().direction(Direction::Horizontal).spacing(3.0).children(days))
                .child(
                    SettingsToggleRow::new("Wake the computer for it", q.schedule.wake, move |v: bool| {
                        set(Box::new(move |q: &mut Queue| q.schedule.wake = v))
                    })
                    .key("queue-wake"),
                )
                .child(row(
                    &theme,
                    "Quota (MB)",
                    small_field(&theme, quota_mb, "No limit", 90.0),
                ))
                .child(cycle_row(
                    &theme,
                    "Quota every",
                    [1u32, 6, 12, 24, 168]
                        .iter()
                        .map(|h| {
                            (
                                h.to_string(),
                                if *h == 168 {
                                    "week".to_string()
                                } else {
                                    format!("{h} h")
                                },
                            )
                        })
                        .collect(),
                    q.quota.map(|x| x.hours).unwrap_or(24).to_string(),
                    move |v: String| {
                        set(Box::new(move |q: &mut Queue| {
                            let hours = v.parse().unwrap_or(24);
                            q.quota = Some(Quota {
                                bytes: q.quota.map(|x| x.bytes).unwrap_or(0),
                                hours,
                            });
                        }))
                    },
                ))
                .child(cycle_row(
                    &theme,
                    "Retry failed",
                    (0..=5u32).map(|n| (n.to_string(), format!("{n} times"))).collect(),
                    q.retry_failed.to_string(),
                    move |v: String| set(Box::new(move |q: &mut Queue| q.retry_failed = v.parse().unwrap_or(0))),
                ))
                .child(cycle_row(
                    &theme,
                    "When done",
                    when_options,
                    q.when_done.id().to_string(),
                    move |v: String| set(Box::new(move |q: &mut Queue| q.when_done = WhenDone::from_id(&v))),
                ))
                .child(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .main_align(Alignment::End)
                        .spacing(6.0)
                        .maybe_child((!is_built_in && !qid.is_empty()).then(|| {
                            SettingsButton::new("Remove", move |_| {
                                if remove_core.invoke_or_log(Command::DownloadQueueRemove { id: qid.clone() }) {
                                    editing.set(None);
                                    draft.set(None);
                                }
                            })
                            .danger(true)
                        }))
                        .child(SettingsButton::new("Cancel", move |_| {
                            editing.set(None);
                            draft.set(None);
                        }))
                        .child(SettingsButton::new("Save", save).primary(true)),
                )
                .into_element()
        });
        let _ = editing.read();

        ScrollView::new()
            .width(Size::fill())
            .height(Size::flex(1.0))
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(4.0, 10.0, 12.0, 10.0))
                    .spacing(6.0)
                    .children(cards)
                    .maybe_child(editor)
                    .child(
                        rect()
                            .width(Size::fill())
                            .main_align(Alignment::End)
                            .direction(Direction::Horizontal)
                            .child(KitChip::new("New queue").icon("plus").on_press(move |_| {
                                let mut q = Queue::new("", "New queue", false, 2);
                                q.schedule.start = Some(ClockTime::new(1, 0));
                                open_editor(q);
                            })),
                    )
                    .child(
                        label()
                            .text(if queues.queue(MAIN_QUEUE).is_some_and(|q| q.max_active == 0) {
                                "New downloads go to the main queue and start at once."
                            } else {
                                "New downloads go to the main queue and wait for a free place."
                            })
                            .font_size(11.0)
                            .color(muted),
                    ),
            )
            .into_element()
    }
}
