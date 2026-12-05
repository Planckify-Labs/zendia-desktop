// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The torrent add dialog: while a magnet's file list comes in from peers it says so; then it shows the files as a
//! tree with sizes and ticks, lets a file be renamed in place, and adds the torrent to a folder, paused or in order if
//! asked. The dialog rises on the shared popup spring; its loading, ready and failed states cross-fade.

use crate::ui::core_view::use_core;
use crate::ui::kit::{
    GlassPanel, IconButton, IconSize, KitCheckbox, KitChip, Pill, PopupPresence, Spinner, StaggeredRow, TextField,
    use_last_some,
};
use crate::ui::settings::controls::{SettingsButton, SettingsToggleRow};
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, ThemeRole, motion, use_theme};
use freya::animation::*;
use freya::prelude::*;
use std::collections::HashMap;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::torrents::{TorrentAddPhase, TorrentOrigin, file_tree};
use zendia_browser_core::downloads::{current_unix_seconds, format_bytes};

/// Files drawn at most; a torrent with more shows a note and keeps the rest as chosen.
const MAX_ROWS: usize = 400;

#[derive(Clone, PartialEq)]
pub struct TorrentAddLayer;

impl Component for TorrentAddLayer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let current = core.model().read().torrent_add.clone();
        let is_open = current.is_some();
        let shown = use_last_some(&current);

        // View state: the ticks, new names and the options being chosen. Reset for every new dialog.
        let mut for_request = use_state(|| 0u64);
        let mut chosen = use_state(Vec::<bool>::new);
        let mut renames = use_state(HashMap::<usize, String>::new);
        let mut renaming = use_state(|| None::<usize>);
        let rename_draft = use_state(String::new);
        let mut folder = use_state(String::new);
        let mut paused = use_state(|| false);
        let mut sequential = use_state(|| false);
        let phase_key = shown.as_ref().map(|s| match &s.phase {
            TorrentAddPhase::Loading => 0u8,
            TorrentAddPhase::Ready { .. } => 1,
            TorrentAddPhase::Failed { .. } => 2,
        });
        let fade = use_animation_with_dependencies(&phase_key, |conf, _| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            AnimNum::new(0.0, 1.0)
                .duration(motion::FLOAT_CONTENT_IN)
                .function(motion::ease_out_fn())
        });

        let Some(dialog) = shown else {
            return rect().into_element();
        };
        if *for_request.peek() != dialog.request_id {
            for_request.set(dialog.request_id);
            chosen.set(Vec::new());
            renames.set(HashMap::new());
            renaming.set(None);
            folder.set(dialog.folder.clone());
            paused.set(false);
            sequential.set(false);
        }
        if let TorrentAddPhase::Ready { meta } = &dialog.phase
            && chosen.peek().len() != meta.files.len()
        {
            chosen.set(vec![true; meta.files.len()]);
        }
        let t = fade.get().value();

        let muted = theme.color(ThemeRole::TextMuted);
        let text = theme.color(ThemeRole::Text);
        let close_core = core.clone();
        let esc_core = core.clone();
        let add_core = core.clone();

        let title = match &dialog.phase {
            TorrentAddPhase::Ready { meta } if !meta.name.is_empty() => meta.name.clone(),
            _ => dialog.label.clone(),
        };
        let header = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(10.0)
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .spacing(3.0)
                    .child(
                        label()
                            .text(title)
                            .font_size(15.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .color(text),
                    )
                    .child(
                        label()
                            .text(match &dialog.origin {
                                TorrentOrigin::Magnet { .. } => "Magnet link",
                                TorrentOrigin::Url { .. } => "Torrent file from the web",
                                TorrentOrigin::File { .. } => "Torrent file",
                            })
                            .font_size(11.5)
                            .color(muted),
                    ),
            )
            .child(
                IconButton::new("close", "Close")
                    .size(26.0)
                    .icon_size(IconSize::Regular)
                    .on_press(move |_| {
                        close_core.invoke_or_log(Command::DownloadTorrentDismiss);
                    }),
            );

        let body: Element = match &dialog.phase {
            TorrentAddPhase::Loading => {
                let waited = current_unix_seconds().saturating_sub(dialog.opened_at_unix);
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(28.0, 0.0, 28.0, 0.0))
                    .cross_align(Alignment::center())
                    .spacing(12.0)
                    .child(Spinner::new(26.0, theme.color(ThemeRole::Accent)))
                    .child(
                        label()
                            .text(if matches!(dialog.origin, TorrentOrigin::Magnet { .. }) {
                                "Getting the file list from peers"
                            } else {
                                "Reading the torrent"
                            })
                            .font_size(13.0)
                            .color(text),
                    )
                    .child(
                        label()
                            .text(if waited >= 10 {
                                "This can take a minute for a magnet link with few peers. You can add it now and \
                                 choose files later."
                                    .to_string()
                            } else {
                                String::new()
                            })
                            .font_size(11.5)
                            .text_align(TextAlign::Center)
                            .color(muted),
                    )
                    .into_element()
            }
            TorrentAddPhase::Failed { message } => rect()
                .width(Size::fill())
                .padding(Gaps::new(20.0, 0.0, 20.0, 0.0))
                .spacing(8.0)
                .child(Pill::new("Could not read the torrent").tone(zendia_module_api::ui::UiTone::Danger))
                .child(label().text(message.clone()).font_size(12.5).color(text))
                .into_element(),
            TorrentAddPhase::Ready { meta } => {
                let picks = chosen.read().clone();
                let names = renames.read().clone();
                let rows = file_tree(
                    &meta
                        .files
                        .iter()
                        .map(|f| (f.path.clone(), f.length))
                        .collect::<Vec<_>>(),
                );
                let truncated = rows.len() > MAX_ROWS;
                let selected_bytes: u64 = meta
                    .files
                    .iter()
                    .zip(picks.iter())
                    .filter(|(_, c)| **c)
                    .map(|(f, _)| f.length)
                    .sum();
                let selected_count = picks.iter().filter(|c| **c).count();
                let tree: Vec<Element> = rows
                    .into_iter()
                    .take(MAX_ROWS)
                    .enumerate()
                    .map(|(i, row)| {
                        let covers = row.covers.clone();
                        let all = covers.iter().all(|c| picks.get(*c).copied().unwrap_or(false));
                        let is_file = row.file_index;
                        let name = is_file
                            .and_then(|f| names.get(&f).cloned())
                            .unwrap_or_else(|| row.name.clone());
                        let editing_this = is_file.is_some() && *renaming.read() == is_file;
                        let mut rename_draft = rename_draft;
                        let name_cell: Element = if editing_this {
                            let index = is_file.unwrap_or_default();
                            rect()
                                .width(Size::flex(1.0))
                                .height(Size::px(26.0))
                                .padding(Gaps::new(0.0, 6.0, 0.0, 6.0))
                                .corner_radius(CornerRadius::new_all(6.0))
                                .background(theme.color(ThemeRole::SurfaceRaised))
                                .main_align(Alignment::center())
                                .font_size(12.5)
                                .child(
                                    TextField::new(rename_draft)
                                        .auto_focus(true)
                                        .select_all_on_open(true)
                                        .width(Size::fill())
                                        .background(Color::TRANSPARENT)
                                        .focus_background(Color::TRANSPARENT)
                                        .color(text)
                                        .on_submit(move |value: String| {
                                            let value = value.trim().to_string();
                                            if !value.is_empty() {
                                                renames.write().insert(index, value);
                                            }
                                            renaming.set(None);
                                        })
                                        .on_blur(move |_| renaming.set(None)),
                                )
                                .into_element()
                        } else {
                            label()
                                .width(Size::flex(1.0))
                                .text(name.clone())
                                .font_size(12.5)
                                .font_weight(if is_file.is_some() {
                                    FontWeight::NORMAL
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis)
                                .color(if all { text } else { muted })
                                .into_element()
                        };
                        StaggeredRow::new(i.min(12))
                            .animate_on_mount(true)
                            .key(format!("tadd-{}-{i}", dialog.request_id))
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .height(Size::px(30.0))
                                    .padding(Gaps::new(0.0, 6.0, 0.0, 6.0 + row.depth as f32 * 16.0))
                                    .direction(Direction::Horizontal)
                                    .content(Content::Flex)
                                    .cross_align(Alignment::center())
                                    .spacing(8.0)
                                    .child(KitCheckbox::new(all).on_toggle(move |next: bool| {
                                        let mut list = chosen.write();
                                        for c in &covers {
                                            if let Some(slot) = list.get_mut(*c) {
                                                *slot = next;
                                            }
                                        }
                                    }))
                                    .child(name_cell)
                                    .maybe_child(is_file.filter(|_| !editing_this).map(|index| {
                                        let current = name.clone();
                                        KitChip::new("Rename").on_press(move |_| {
                                            rename_draft.set(current.clone());
                                            renaming.set(Some(index));
                                        })
                                    }))
                                    .child(label().text(format_bytes(row.size)).font_size(11.5).color(muted)),
                            )
                            .into_element()
                    })
                    .collect();
                rect()
                    .width(Size::fill())
                    .spacing(8.0)
                    .child(
                        label()
                            .text(format!(
                                "{} of {} files · {} of {}",
                                selected_count,
                                meta.files.len(),
                                format_bytes(selected_bytes),
                                format_bytes(meta.total_bytes)
                            ))
                            .font_size(11.5)
                            .color(muted),
                    )
                    .child(
                        rect()
                            .width(Size::fill())
                            .max_height(Size::px(300.0))
                            .corner_radius(CornerRadius::new_all(10.0))
                            .background(theme.color(ThemeRole::Hover))
                            .overflow(Overflow::Clip)
                            .child(
                                ScrollView::new()
                                    .width(Size::fill())
                                    .max_height(Size::px(300.0))
                                    .child(rect().width(Size::fill()).padding(Gaps::new_all(4.0)).children(tree)),
                            ),
                    )
                    .maybe_child(truncated.then(|| {
                        label()
                            .text(format!(
                                "Showing the first {MAX_ROWS} entries; the rest are added as chosen."
                            ))
                            .font_size(11.0)
                            .color(muted)
                    }))
                    .into_element()
            }
        };

        let ready = matches!(dialog.phase, TorrentAddPhase::Ready { .. });
        let failed = matches!(dialog.phase, TorrentAddPhase::Failed { .. });
        let nothing_chosen = ready && !chosen.read().iter().any(|c| *c);
        let options = rect()
            .width(Size::fill())
            .spacing(2.0)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(10.0)
                    .child(label().text("Save to").font_size(12.5).color(text))
                    .child(
                        rect()
                            .width(Size::flex(1.0))
                            .height(Size::px(30.0))
                            .padding(Gaps::new(0.0, 8.0, 0.0, 8.0))
                            .corner_radius(CornerRadius::new_all(7.0))
                            .background(theme.color(ThemeRole::Hover))
                            .main_align(Alignment::center())
                            .font_size(12.5)
                            .child(
                                TextField::new(folder)
                                    .width(Size::fill())
                                    .background(Color::TRANSPARENT)
                                    .focus_background(Color::TRANSPARENT)
                                    .color(text),
                            ),
                    ),
            )
            .child(
                SettingsToggleRow::new("Start paused", *paused.read(), move |v: bool| paused.set(v)).key("tadd-paused"),
            )
            .child(
                SettingsToggleRow::new("Download in order", *sequential.read(), move |v: bool| {
                    sequential.set(v)
                })
                .description("Files by name, each from its start, so a video can play while it arrives.")
                .key("tadd-seq"),
            );

        let file_count = match &dialog.phase {
            TorrentAddPhase::Ready { meta } => meta.files.len(),
            _ => 0,
        };
        let add = move |_| {
            let picks = chosen.peek().clone();
            let files = (picks.len() == file_count && file_count > 0 && picks.iter().any(|c| !*c)).then(|| {
                picks
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| **c)
                    .map(|(i, _)| i)
                    .collect::<Vec<_>>()
            });
            let mut names: Vec<(usize, String)> = renames.peek().iter().map(|(i, n)| (*i, n.clone())).collect();
            names.sort();
            add_core.invoke_or_log(Command::DownloadTorrentConfirm {
                files,
                folder: Some(folder.peek().trim().to_string()).filter(|f| !f.is_empty()),
                paused: *paused.peek(),
                sequential: *sequential.peek(),
                renames: names,
            });
        };
        let dismiss_core = core.clone();
        let buttons = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .main_align(Alignment::End)
            .spacing(8.0)
            .child(SettingsButton::new(
                if failed { "Close" } else { "Cancel" },
                move |_| {
                    dismiss_core.invoke_or_log(Command::DownloadTorrentDismiss);
                },
            ))
            .maybe_child((!failed).then(|| {
                SettingsButton::new(if ready { "Add" } else { "Add without choosing" }, add)
                    .primary(true)
                    .disabled(nothing_chosen)
            }));

        let card = GlassPanel::new()
            .width(Size::px(560.0))
            .padding(Gaps::new_all(20.0))
            .spacing(14.0)
            .child(header)
            .child(
                rect()
                    .width(Size::fill())
                    .opacity(t)
                    .offset_y(motion::CONTENT_IN_Y * (1.0 - t))
                    .child(body),
            )
            .maybe_child((!failed).then_some(options))
            .child(buttons);

        PopupPresence::centered(is_open)
            .open_seq(dialog.request_id)
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
            .backdrop_color(Color::from_argb(90, 0, 0, 0))
            .on_backdrop_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
            .on_escape(move |_| {
                esc_core.invoke_or_log(Command::DownloadTorrentDismiss);
            })
            .child(
                rect()
                    .a11y_role(AccessibilityRole::Dialog)
                    .a11y_alt("Add torrent")
                    .max_width(Size::percent(92.0))
                    .child(card),
            )
            .into_element()
    }
}
