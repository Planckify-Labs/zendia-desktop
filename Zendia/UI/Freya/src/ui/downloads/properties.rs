// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The properties sheet of a download: name, folder, description, category, and what happens when it finishes. A
//! running download is moved and renamed once it finishes; the sheet says so.

use crate::ui::core_view::use_core;
use crate::ui::kit::{Flag, GlassPanel, IconButton, IconSize, Pill, PopupPresence, TextField, use_last_some};
use crate::ui::settings::controls::{SettingsButton, SettingsDropdownRow, SettingsToggleRow};
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, ThemeRole, use_theme};
use freya::prelude::*;
use std::path::Path;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::add::DownloadProperties;
use zendia_browser_core::downloads::finish::{FinishActions, split_command};
use zendia_browser_core::downloads::{format_bytes, geo::country_name};
use zendia_browser_core::model::{DownloadId, DownloadStatus};
use zendia_module_api::ui::UiTone;

/// Which download's properties are open; window view state.
#[derive(Clone, Copy, PartialEq)]
pub struct DownloadPropertiesState(pub State<Option<DownloadId>>);

pub fn use_provide_download_properties_state() -> DownloadPropertiesState {
    let open = use_state(|| None::<DownloadId>);
    use_provide_context(|| DownloadPropertiesState(open))
}

fn text_box(theme: &crate::ui::theme::ResolvedTheme, draft: State<String>, placeholder: &str) -> Element {
    rect()
        .width(Size::flex(1.0))
        .height(Size::px(32.0))
        .padding(Gaps::new(0.0, 10.0, 0.0, 10.0))
        .corner_radius(CornerRadius::new_all(8.0))
        .background(theme.color(ThemeRole::Hover))
        .main_align(Alignment::center())
        .font_size(12.5)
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

fn labelled(theme: &crate::ui::theme::ResolvedTheme, name: &str, child: Element) -> Element {
    rect()
        .width(Size::fill())
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .cross_align(Alignment::center())
        .spacing(10.0)
        .child(
            label()
                .width(Size::px(92.0))
                .text(name.to_string())
                .font_size(12.0)
                .color(theme.color(ThemeRole::TextMuted)),
        )
        .child(child)
        .into_element()
}

#[derive(Clone, PartialEq)]
pub struct DownloadPropertiesLayer;

impl Component for DownloadPropertiesLayer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let state = try_consume_context::<DownloadPropertiesState>();
        let open_id = state.and_then(|s| *s.0.read());
        let (row, categories, defaults) = {
            let model = core.model().read();
            (
                open_id.and_then(|id| model.downloads.iter().find(|d| d.id == id).cloned()),
                model.download_prefs.general.categories.clone(),
                model.download_prefs.general.finish_defaults.clone(),
            )
        };
        let is_open = row.is_some();
        let shown = use_last_some(&row);

        let mut for_id = use_state(|| None::<DownloadId>);
        let mut name = use_state(String::new);
        let mut folder = use_state(String::new);
        let mut description = use_state(String::new);
        let mut category = use_state(String::new);
        let mut command = use_state(String::new);
        let mut finish = use_state(FinishActions::default);

        let Some(d) = shown else {
            return rect().into_element();
        };
        if *for_id.peek() != Some(d.id) {
            for_id.set(Some(d.id));
            name.set(d.filename.clone());
            folder.set(
                d.target_folder
                    .clone()
                    .or_else(|| {
                        d.target_path
                            .as_deref()
                            .and_then(|p| Path::new(p).parent())
                            .map(|p| p.to_string_lossy().into_owned())
                    })
                    .unwrap_or_default(),
            );
            description.set(d.description.clone());
            category.set(d.category.clone().unwrap_or_default());
            let merged = d.finish.clone().unwrap_or_default().over(&defaults);
            command.set(merged.command.clone().map(|c| c.join(" ")).unwrap_or_default());
            finish.set(merged);
        }
        let close = move || {
            if let Some(s) = state {
                let mut open = s.0;
                open.set(None);
            }
        };
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let running = !matches!(d.status, DownloadStatus::Completed) && d.bytes_received > 0;

        let toggle = |title: &'static str, value: bool, set: fn(&mut FinishActions, bool)| {
            let mut finish = finish;
            SettingsToggleRow::new(title, value, move |v: bool| {
                let mut f = finish.peek().clone();
                set(&mut f, v);
                finish.set(f);
            })
            .key(format!("prop-{title}"))
            .into_element()
        };
        let f = finish.read().clone();
        let mut cat_options = vec![(String::new(), "By file type".to_string())];
        cat_options.extend(categories.iter().map(|c| (c.id.clone(), c.name.clone())));

        let save_core = core.clone();
        let original = d.clone();
        let save = move |_| {
            let changed = |draft: &str, old: &str| (draft.trim() != old).then(|| draft.trim().to_string());
            let old_folder = original
                .target_folder
                .clone()
                .or_else(|| {
                    original
                        .target_path
                        .as_deref()
                        .and_then(|p| Path::new(p).parent())
                        .map(|p| p.to_string_lossy().into_owned())
                })
                .unwrap_or_default();
            let mut actions = finish.peek().clone();
            let cmd = split_command(&command.peek());
            actions.command = (!cmd.is_empty()).then_some(cmd);
            let props = DownloadProperties {
                filename: changed(&name.peek(), &original.filename),
                folder: changed(&folder.peek(), &old_folder),
                description: Some(description.peek().trim().to_string()),
                category: Some(category.peek().clone()),
                finish: Some(actions),
            };
            if save_core.invoke_or_log(Command::DownloadPropertiesSave {
                download_id: original.id,
                properties: Box::new(props),
            }) {
                close();
            }
        };

        let card = GlassPanel::new()
            .width(Size::px(520.0))
            .padding(Gaps::new_all(20.0))
            .spacing(10.0)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .child(
                        label()
                            .width(Size::flex(1.0))
                            .text("Properties")
                            .font_size(15.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(text),
                    )
                    .maybe_child(
                        d.pending_move
                            .as_ref()
                            .map(|_| Pill::new("Moves when finished").tone(UiTone::Accent)),
                    )
                    .child(
                        IconButton::new("close", "Close")
                            .size(26.0)
                            .icon_size(IconSize::Regular)
                            .on_press(move |_| close()),
                    ),
            )
            .child(labelled(&theme, "Name", text_box(&theme, name, "file name")))
            .child(labelled(&theme, "Folder", text_box(&theme, folder, "folder")))
            .child(labelled(
                &theme,
                "Description",
                text_box(&theme, description, "optional"),
            ))
            .child(
                SettingsDropdownRow::new("Category", category.read().clone(), cat_options, move |v: String| {
                    category.set(v)
                })
                .key("prop-cat"),
            )
            .child(labelled(
                &theme,
                "Address",
                label()
                    .width(Size::flex(1.0))
                    .text(d.url.clone())
                    .font_size(11.5)
                    .max_lines(2)
                    .text_overflow(TextOverflow::Ellipsis)
                    .color(muted)
                    .into_element(),
            ))
            .child(labelled(
                &theme,
                "Size",
                label()
                    .text(d.total_bytes.map(format_bytes).unwrap_or_else(|| "Unknown".to_string()))
                    .font_size(12.0)
                    .color(text)
                    .into_element(),
            ))
            .maybe_child(d.server_ip.clone().map(|ip| {
                labelled(
                    &theme,
                    "Server",
                    rect()
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(6.0)
                        .maybe_child(d.server_country.clone().map(|c| Flag {
                            country: c,
                            height: 11.0,
                        }))
                        .child(
                            label()
                                .text(match &d.server_country {
                                    Some(c) => format!("{ip} · {}", country_name(c)),
                                    None => ip,
                                })
                                .font_size(12.0)
                                .color(text),
                        )
                        .into_element(),
                )
            }))
            .child(
                label()
                    .text("When it finishes")
                    .font_size(12.5)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .color(text),
            )
            .child(toggle("Show a notification", f.notify == Some(true), |f, v| {
                f.notify = Some(v)
            }))
            .child(toggle("Play a sound", f.sound == Some(true), |f, v| f.sound = Some(v)))
            .child(toggle("Open the file", f.open == Some(true), |f, v| f.open = Some(v)))
            .child(toggle("Show it in its folder", f.open_folder == Some(true), |f, v| {
                f.open_folder = Some(v)
            }))
            .child(labelled(
                &theme,
                "Run",
                text_box(&theme, command, "program and arguments; {file} is the file"),
            ))
            .maybe_child(running.then(|| {
                label()
                    .text("It is downloading: a new name or folder is applied once it finishes.")
                    .font_size(11.5)
                    .color(muted)
            }))
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::End)
                    .spacing(8.0)
                    .child(SettingsButton::new("Cancel", move |_| close()))
                    .child(SettingsButton::new("Save", save).primary(true)),
            );

        PopupPresence::centered(is_open)
            .open_seq(d.id.0)
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
            .backdrop_color(Color::from_argb(70, 0, 0, 0))
            .on_backdrop_mouse_down(move |_| close())
            .on_escape(move |_| close())
            .child(
                rect()
                    .a11y_role(AccessibilityRole::Dialog)
                    .a11y_alt("Download properties")
                    .max_width(Size::percent(92.0))
                    .child(card),
            )
            .into_element()
    }
}
