// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The add download dialog: an address, a batch pattern, or text full of links. A single address is checked with the
//! server first; its answer (name, size, type, server and its country) rises into place under the address. The core
//! owns the dialog; this view keeps only what is being typed.

use crate::ui::core_view::use_core;
use crate::ui::kit::{
    Flag, GlassPanel, IconButton, IconSize, KitChip, Pill, PopupPresence, Spinner, StaggeredRow, TextField,
    use_last_some,
};
use crate::ui::settings::controls::{SettingsButton, SettingsDropdownRow};
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, ThemeRole, motion, use_theme};
use freya::animation::*;
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::add::{AddMode, AddPhase, StartWhen};
use zendia_browser_core::downloads::format_bytes;
use zendia_browser_core::downloads::geo::country_name;
use zendia_browser_core::downloads::queues::{LATER_QUEUE, MAIN_QUEUE};
use zendia_module_api::ui::UiTone;

const MODES: [(AddMode, &str, &str); 3] = [
    (AddMode::Single, "single", "Address"),
    (AddMode::Batch, "batch", "Batch"),
    (AddMode::List, "list", "Links"),
];

fn field(theme: &crate::ui::theme::ResolvedTheme, draft: State<String>, placeholder: &str, multiline: bool) -> Element {
    field_with(theme, draft, placeholder, multiline, None)
}

/// A field; with `submit`, it takes focus when shown and Enter runs `submit`.
fn field_with(
    theme: &crate::ui::theme::ResolvedTheme,
    draft: State<String>,
    placeholder: &str,
    multiline: bool,
    submit: Option<EventHandler<String>>,
) -> Element {
    let mut text_field = TextField::new(draft)
        .placeholder(placeholder.to_string())
        .multiline(multiline)
        .width(Size::fill())
        .background(Color::TRANSPARENT)
        .focus_background(Color::TRANSPARENT)
        .color(theme.color(ThemeRole::Text))
        .placeholder_color(theme.color(ThemeRole::TextMuted));
    if let Some(submit) = submit {
        text_field = text_field.auto_focus(true);
        if !multiline {
            text_field = text_field.on_submit(submit);
        }
    }
    rect()
        .width(Size::fill())
        .height(Size::px(if multiline { 110.0 } else { 34.0 }))
        .padding(Gaps::new(if multiline { 8.0 } else { 0.0 }, 10.0, 0.0, 10.0))
        .corner_radius(CornerRadius::new_all(8.0))
        .background(theme.color(ThemeRole::Hover))
        .main_align(if multiline {
            Alignment::Start
        } else {
            Alignment::center()
        })
        .font_size(13.0)
        .child(text_field)
        .into_element()
}

fn info_row(theme: &crate::ui::theme::ResolvedTheme, key: &str, value: Element) -> Element {
    rect()
        .width(Size::fill())
        .direction(Direction::Horizontal)
        .cross_align(Alignment::center())
        .spacing(10.0)
        .child(
            label()
                .width(Size::px(86.0))
                .text(key.to_string())
                .font_size(11.5)
                .color(theme.color(ThemeRole::TextMuted)),
        )
        .child(value)
        .into_element()
}

#[derive(Clone, PartialEq)]
pub struct AddDownloadLayer;

impl Component for AddDownloadLayer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let (current, queues, categories) = {
            let model = core.model().read();
            (
                model.download_add.clone(),
                model
                    .download_queues
                    .queues
                    .iter()
                    .map(|q| (q.id.clone(), q.name.clone()))
                    .collect::<Vec<_>>(),
                model.download_prefs.general.categories.clone(),
            )
        };
        let is_open = current.is_some();
        let shown = use_last_some(&current);

        let mut for_request = use_state(|| 0u64);
        let mut input = use_state(String::new);
        let mut filename = use_state(String::new);
        let mut folder = use_state(String::new);
        let mut description = use_state(String::new);
        let mut category = use_state(String::new);
        let mut start = use_state(|| MAIN_QUEUE.to_string());
        let phase_key = shown.as_ref().map(|d| match &d.phase {
            AddPhase::Editing => 0u8,
            AddPhase::Probing => 1,
            AddPhase::Info { .. } => 2,
            AddPhase::ProbeFailed { .. } => 3,
            AddPhase::Duplicate { .. } => 4,
        });
        // The info step rises into place and fades in whenever the phase changes.
        let rise = use_animation_with_dependencies(&phase_key, |conf, _| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            AnimNum::new(0.0, 1.0)
                .duration(motion::FLOAT_CONTENT_IN)
                .function(motion::ease_out_fn())
        });
        let mut synced_phase = use_state(|| None::<u8>);

        let Some(dialog) = shown else {
            return rect().into_element();
        };
        if *for_request.peek() != dialog.request_id {
            for_request.set(dialog.request_id);
            input.set(dialog.input.clone());
            description.set(String::new());
            start.set(MAIN_QUEUE.to_string());
            synced_phase.set(None);
        }
        if *synced_phase.peek() != phase_key {
            synced_phase.set(phase_key);
            folder.set(dialog.folder.clone());
            category.set(dialog.category.clone().unwrap_or_default());
            if let AddPhase::Info { probe } = &dialog.phase {
                filename.set(probe.filename.clone());
            }
        }
        let t = rise.get().value();
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);

        let (close_core, esc_core) = (core.clone(), core.clone());
        let header = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .child(
                label()
                    .width(Size::flex(1.0))
                    .text("Add Download")
                    .font_size(15.0)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .color(text),
            )
            .child(
                IconButton::new("close", "Close")
                    .size(26.0)
                    .icon_size(IconSize::Regular)
                    .on_press(move |_| {
                        close_core.invoke_or_log(Command::DownloadAddDialogClose);
                    }),
            );

        let mode = dialog.mode;
        let tabs = rect().direction(Direction::Horizontal).spacing(6.0).children(
            MODES
                .iter()
                .map(|(m, id, name)| {
                    let core = core.clone();
                    let id = id.to_string();
                    let key = format!("add-mode-{id}");
                    KitChip::new(*name)
                        .selected(*m == mode)
                        .on_press(move |_| {
                            core.invoke_or_log(Command::DownloadAddDialogOpen {
                                input: Some(input.peek().clone()),
                                mode: Some(id.clone()),
                            });
                        })
                        .key(key)
                        .into_element()
                })
                .collect::<Vec<_>>(),
        );

        let check_core = core.clone();
        let check = move |_| {
            check_core.invoke_or_log(Command::DownloadAddDialogProbe {
                input: input.peek().clone(),
            });
        };
        let submit_core = core.clone();
        let submit = EventHandler::new(move |text: String| {
            submit_core.invoke_or_log(Command::DownloadAddDialogProbe { input: text });
        });
        let input_row = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(if mode == AddMode::List {
                Alignment::Start
            } else {
                Alignment::center()
            })
            .spacing(8.0)
            .child(rect().width(Size::flex(1.0)).child(field_with(
                &theme,
                input,
                match mode {
                    AddMode::Single => "https://example.org/file.zip",
                    AddMode::Batch => "https://example.org/photos/img[001-120].jpg",
                    AddMode::List => "Paste text with links, or a list exported from another download manager",
                },
                mode == AddMode::List,
                Some(submit),
            )))
            .child(SettingsButton::new(
                match mode {
                    AddMode::Single => "Check",
                    AddMode::Batch => "Preview",
                    AddMode::List => "Find links",
                },
                check,
            ));

        // What the address, pattern or list gives.
        let body: Option<Element> = match (&dialog.phase, mode) {
            (_, AddMode::Batch | AddMode::List) => {
                let count = dialog.expanded.len();
                (count > 0 || dialog.problem.is_some()).then(|| {
                    let mut lines: Vec<Element> = dialog
                        .expanded
                        .iter()
                        .take(6)
                        .enumerate()
                        .map(|(i, url)| {
                            StaggeredRow::new(i)
                                .animate_on_mount(true)
                                .key(format!("add-prev-{}-{i}", dialog.request_id))
                                .child(
                                    label()
                                        .text(url.clone())
                                        .font_size(11.5)
                                        .max_lines(1)
                                        .text_overflow(TextOverflow::Ellipsis)
                                        .color(text),
                                )
                                .into_element()
                        })
                        .collect();
                    if count > 6 {
                        lines.push(
                            label()
                                .text(format!("… and {} more", count - 6))
                                .font_size(11.5)
                                .color(muted)
                                .into_element(),
                        );
                    }
                    rect()
                        .width(Size::fill())
                        .spacing(4.0)
                        .child(match &dialog.problem {
                            Some(p) => Pill::new(p.clone()).tone(UiTone::Danger).into_element(),
                            None => Pill::new(format!("{count} addresses"))
                                .tone(UiTone::Accent)
                                .into_element(),
                        })
                        .children(lines)
                        .into_element()
                })
            }
            (AddPhase::Probing, _) => Some(
                rect()
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .child(Spinner::new(16.0, theme.color(ThemeRole::Accent)))
                    .child(label().text("Asking the server…").font_size(12.5).color(muted))
                    .into_element(),
            ),
            (
                AddPhase::Duplicate {
                    existing,
                    existing_name,
                    finished,
                },
                _,
            ) => {
                let (c1, c2, c3) = (core.clone(), core.clone(), core.clone());
                let _ = existing;
                Some(
                    rect()
                        .width(Size::fill())
                        .spacing(8.0)
                        .child(
                            label()
                                .text(format!(
                                    "This address is already in the list as “{existing_name}”{}.",
                                    if *finished { ", finished" } else { "" }
                                ))
                                .font_size(12.5)
                                .color(text),
                        )
                        .child(
                            rect()
                                .direction(Direction::Horizontal)
                                .spacing(6.0)
                                .child(SettingsButton::new("Download again", move |_| {
                                    c1.invoke_or_log(Command::DownloadAddDialogDuplicate {
                                        choice: "number".into(),
                                    });
                                }))
                                .child(SettingsButton::new(
                                    if *finished { "Open it" } else { "Resume it" },
                                    move |_| {
                                        c2.invoke_or_log(Command::DownloadAddDialogDuplicate {
                                            choice: "resume".into(),
                                        });
                                    },
                                ))
                                .child(SettingsButton::new("Cancel", move |_| {
                                    c3.invoke_or_log(Command::DownloadAddDialogDuplicate {
                                        choice: "cancel".into(),
                                    });
                                })),
                        )
                        .into_element(),
                )
            }
            (AddPhase::Info { .. } | AddPhase::ProbeFailed { .. }, AddMode::Single) => {
                let probe = match &dialog.phase {
                    AddPhase::Info { probe } => Some(probe.clone()),
                    _ => None,
                };
                let server: Element = match probe.as_ref().and_then(|p| p.server_ip.clone()) {
                    Some(ip) => rect()
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(6.0)
                        .maybe_child(probe.as_ref().and_then(|p| p.server_country.clone()).map(|c| Flag {
                            country: c,
                            height: 11.0,
                        }))
                        .child(
                            label()
                                .text(match probe.as_ref().and_then(|p| p.server_country.clone()) {
                                    Some(c) => format!("{ip} · {}", country_name(&c)),
                                    None => ip,
                                })
                                .font_size(12.0)
                                .color(text),
                        )
                        .into_element(),
                    None => label().text("—").font_size(12.0).color(muted).into_element(),
                };
                let mut cat_options = vec![(String::new(), "By file type".to_string())];
                cat_options.extend(categories.iter().map(|c| (c.id.clone(), c.name.clone())));
                Some(
                    rect()
                        .width(Size::fill())
                        .spacing(7.0)
                        .maybe_child(match &dialog.phase {
                            AddPhase::ProbeFailed { message } => Some(
                                rect()
                                    .spacing(3.0)
                                    .child(Pill::new("The server did not answer the check").tone(UiTone::Warning))
                                    .child(label().text(message.clone()).font_size(11.5).color(muted))
                                    .child(
                                        label()
                                            .text("You can still add it; the download tries again.")
                                            .font_size(11.5)
                                            .color(muted),
                                    ),
                            ),
                            _ => None,
                        })
                        .child(info_row(
                            &theme,
                            "Name",
                            rect()
                                .width(Size::flex(1.0))
                                .child(field(&theme, filename, "file name", false))
                                .into_element(),
                        ))
                        .maybe_child(probe.as_ref().map(|p| {
                            info_row(
                                &theme,
                                "Size",
                                label()
                                    .text(match p.total_bytes {
                                        Some(b) => format!(
                                            "{}{}",
                                            format_bytes(b),
                                            if p.accepts_ranges {
                                                " · can resume"
                                            } else {
                                                " · cannot resume"
                                            }
                                        ),
                                        None => "Unknown".to_string(),
                                    })
                                    .font_size(12.0)
                                    .color(text)
                                    .into_element(),
                            )
                        }))
                        .maybe_child(probe.as_ref().and_then(|p| p.mime_type.clone()).map(|m| {
                            info_row(
                                &theme,
                                "Type",
                                label().text(m).font_size(12.0).color(text).into_element(),
                            )
                        }))
                        .child(info_row(&theme, "Server", server))
                        .child(
                            SettingsDropdownRow::new(
                                "Category",
                                category.read().clone(),
                                cat_options,
                                move |v: String| category.set(v),
                            )
                            .key("add-category"),
                        )
                        .child(info_row(
                            &theme,
                            "Folder",
                            rect()
                                .width(Size::flex(1.0))
                                .child(field(&theme, folder, "folder", false))
                                .into_element(),
                        ))
                        .child(info_row(
                            &theme,
                            "Description",
                            rect()
                                .width(Size::flex(1.0))
                                .child(field(&theme, description, "optional", false))
                                .into_element(),
                        ))
                        .into_element(),
                )
            }
            _ => None,
        };

        let mut start_options = vec![
            (MAIN_QUEUE.to_string(), "Start now".to_string()),
            (LATER_QUEUE.to_string(), "Download later".to_string()),
        ];
        start_options.extend(
            queues
                .iter()
                .filter(|(id, _)| id != MAIN_QUEUE && id != LATER_QUEUE)
                .map(|(id, name)| (id.clone(), format!("Into {name}"))),
        );
        let can_add = match (&dialog.phase, mode) {
            (_, AddMode::Batch | AddMode::List) => !dialog.expanded.is_empty(),
            (AddPhase::Duplicate { .. } | AddPhase::Probing, _) => false,
            _ => !input.read().trim().is_empty(),
        };
        let add_core = core.clone();
        let add = move |_| {
            let s = start.peek().clone();
            let when = match s.as_str() {
                MAIN_QUEUE => StartWhen::Now,
                LATER_QUEUE => StartWhen::Later,
                other => StartWhen::Queue { id: other.to_string() },
            };
            let nonempty = |v: String| Some(v.trim().to_string()).filter(|v| !v.is_empty());
            add_core.invoke_or_log(Command::DownloadAddDialogConfirm {
                filename: nonempty(filename.peek().clone()),
                folder: nonempty(folder.peek().clone()),
                category: nonempty(category.peek().clone()),
                description: nonempty(description.peek().clone()),
                start: when,
            });
        };
        let footer = rect()
            .width(Size::fill())
            .spacing(6.0)
            .child(
                SettingsDropdownRow::new("When", start.read().clone(), start_options, move |v: String| {
                    start.set(v)
                })
                .key("add-start"),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::End)
                    .spacing(8.0)
                    .child(SettingsButton::new("Cancel", {
                        let core = core.clone();
                        move |_| {
                            core.invoke_or_log(Command::DownloadAddDialogClose);
                        }
                    }))
                    .child(
                        SettingsButton::new(
                            match mode {
                                AddMode::Single => "Add".to_string(),
                                _ => format!("Add {}", dialog.expanded.len().max(1)),
                            },
                            add,
                        )
                        .primary(true)
                        .disabled(!can_add),
                    ),
            );

        let card = GlassPanel::new()
            .width(Size::px(580.0))
            .padding(Gaps::new_all(20.0))
            .spacing(14.0)
            .child(header)
            .child(tabs)
            .child(input_row)
            .maybe_child(body.map(|b| {
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new_all(12.0))
                    .corner_radius(CornerRadius::new_all(10.0))
                    .background(theme.color(ThemeRole::Hover))
                    .opacity(t)
                    .offset_y(14.0 * (1.0 - t))
                    // A new node per step: swapping the content in place left the card at the old step's height.
                    .key(phase_key.unwrap_or_default())
                    .child(b)
            }))
            .child(footer);

        PopupPresence::centered(is_open)
            .open_seq(dialog.request_id)
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
            .backdrop_color(Color::from_argb(90, 0, 0, 0))
            .on_backdrop_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
            .on_escape(move |_| {
                esc_core.invoke_or_log(Command::DownloadAddDialogClose);
            })
            .child(
                rect()
                    .a11y_role(AccessibilityRole::Dialog)
                    .a11y_alt("Add download")
                    .max_width(Size::percent(92.0))
                    .child(card),
            )
            .into_element()
    }
}
