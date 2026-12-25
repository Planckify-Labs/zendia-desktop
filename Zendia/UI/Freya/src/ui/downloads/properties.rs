// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The properties sheet of a download: name, folder, description, category, and what happens when it finishes. A
//! running download is moved and renamed once it finishes; the sheet says so.

use crate::ui::core_view::use_core;
use crate::ui::downloads::fields::{CategoryChoices, FieldRow, FolderField, WellField, category_face};
use crate::ui::downloads::icons::download_file_icon;
use crate::ui::downloads::sheet::{
    SHEET_PADDING, Sheet, SheetHead, drawer_tile, gap, sheet_foot, sheet_inside, tile_row, use_openings,
};
use crate::ui::kit::reveal::Reveal;
use crate::ui::kit::{CapsuleButton, ControlTile, DiscTone, Flag, IconButton, IconSize, TILE_GAP, Tile, use_last_some};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use std::path::Path;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::add::DownloadProperties;
use zendia_browser_core::downloads::finish::{FinishActions, split_command};
use zendia_browser_core::downloads::{display_host, format_bytes, geo::country_name};
use zendia_browser_core::model::{Download, DownloadId, DownloadStatus};

const WIDTH: f32 = 484.0;

/// Which download's properties are open; window view state.
#[derive(Clone, Copy, PartialEq)]
pub struct DownloadPropertiesState(pub State<Option<DownloadId>>);

pub fn use_provide_download_properties_state() -> DownloadPropertiesState {
    let open = use_state(|| None::<DownloadId>);
    use_provide_context(|| DownloadPropertiesState(open))
}

/// The folder a download goes to, or is in.
fn folder_of(download: &Download) -> String {
    download
        .target_folder
        .clone()
        .or_else(|| {
            download
                .target_path
                .as_deref()
                .and_then(|path| Path::new(path).parent())
                .map(|folder| folder.to_string_lossy().into_owned())
        })
        .unwrap_or_default()
}

/// What the sheet holds until it is saved.
#[derive(Clone, Copy, PartialEq)]
struct Drafts {
    name: State<String>,
    folder: State<String>,
    note: State<String>,
    category: State<String>,
    command: State<String>,
    finish: State<FinishActions>,
}

/// The tile whose drawer is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Drawer {
    Category,
    Source,
    Command,
}

#[derive(Clone, PartialEq)]
pub struct DownloadPropertiesLayer;

impl Component for DownloadPropertiesLayer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let state = try_consume_context::<DownloadPropertiesState>();
        let open_id = state.and_then(|s| *s.0.read());
        let (row, defaults) = match open_id {
            Some(id) => {
                let model = core.read_slices(crate::ui::core_view::SliceMask::DOWNLOADS);
                (
                    model.downloads.iter().find(|d| d.id == id).cloned(),
                    model.download_prefs.general.finish_defaults.clone(),
                )
            }
            None => (None, FinishActions::default()),
        };
        let is_open = row.is_some();
        let opening = use_openings(is_open);
        let shown = use_last_some(&row);

        let mut filled = use_state(|| (0u64, DownloadId(0)));
        let mut drafts = Drafts {
            name: use_state(String::new),
            folder: use_state(String::new),
            note: use_state(String::new),
            category: use_state(String::new),
            command: use_state(String::new),
            finish: use_state(FinishActions::default),
        };
        let mut drawer = use_state(|| None::<Drawer>);

        let Some(download) = shown else {
            return rect().into_element();
        };
        // Filled again each time it opens, so that nothing cancelled comes back.
        if *filled.peek() != (opening, download.id) {
            filled.set((opening, download.id));
            drafts.name.set(download.filename.clone());
            drafts.folder.set(folder_of(&download));
            drafts.note.set(download.description.clone());
            drafts.category.set(download.category.clone().unwrap_or_default());
            let finish = download.finish.clone().unwrap_or_default().over(&defaults);
            drafts
                .command
                .set(finish.command.clone().map(|words| words.join(" ")).unwrap_or_default());
            drafts.finish.set(finish);
            drawer.set(None);
        }
        let close = move || {
            if let Some(state) = state {
                let mut open = state.0;
                open.set(None);
            }
        };
        Sheet {
            open: is_open,
            opening,
            name: "Download properties",
            width: WIDTH,
            closes_beside: true,
            on_close: EventHandler::new(move |()| close()),
        }
        .show(PropertiesTiles {
            download,
            drafts,
            drawer,
            room: Sheet::room(),
            on_close: EventHandler::new(move |()| close()),
        })
    }
}

/// The sheet inside its glass (so its colours are the glass's ink).
#[derive(Clone, PartialEq)]
struct PropertiesTiles {
    download: Download,
    drafts: Drafts,
    drawer: State<Option<Drawer>>,
    /// The most height there is.
    room: f32,
    on_close: EventHandler<()>,
}

impl PropertiesTiles {
    fn head(&self) -> SheetHead {
        let download = &self.download;
        let (icon, _) = download_file_icon(&self.drafts.name.read(), download.kind);
        let size = download
            .total_bytes
            .map(format_bytes)
            .unwrap_or_else(|| "Unknown size".to_string());
        let state = match (&download.status, &download.pending_move) {
            (_, Some(_)) => "Moves when it finishes",
            (DownloadStatus::Completed, _) => "Finished",
            _ => "Not finished",
        };
        SheetHead::new(
            icon,
            download.filename.clone(),
            format!("{size} · {state}"),
            self.on_close.clone(),
        )
    }

    /// What happens when it finishes: a tile each, two to a row.
    fn finish_tiles(&self) -> Element {
        let actions = self.drafts.finish.read().clone();
        let tile = |icon: &'static str, title: &'static str, on: bool, set: fn(&mut FinishActions, bool)| {
            let mut finish = self.drafts.finish;
            ControlTile::switch(icon, title, on)
                .on_press(move |()| {
                    let mut next = finish.peek().clone();
                    set(&mut next, !on);
                    finish.set(next);
                })
                .key(title)
        };
        let row = |left: ControlTile, right: ControlTile| tile_row().child(left).child(right);
        rect()
            .width(Size::fill())
            .spacing(TILE_GAP)
            .child(row(
                tile(
                    "notifications",
                    "Notification",
                    actions.notify == Some(true),
                    |actions, on| actions.notify = Some(on),
                ),
                tile("sound", "Sound", actions.sound == Some(true), |actions, on| {
                    actions.sound = Some(on)
                }),
            ))
            .child(row(
                tile(
                    "open-file",
                    "Open the file",
                    actions.open == Some(true),
                    |actions, on| actions.open = Some(on),
                ),
                tile(
                    "folder",
                    "Show in folder",
                    actions.open_folder == Some(true),
                    |actions, on| actions.open_folder = Some(on),
                ),
            ))
            .into_element()
    }
}

impl Component for PropertiesTiles {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let download = &self.download;
        let drafts = self.drafts;
        let categories = core.model().read().download_prefs.general.categories.clone();
        let mut drawer = self.drawer;
        let open = *drawer.read();
        let mut toggle = move |which: Drawer| {
            let next = (*drawer.peek() != Some(which)).then_some(which);
            drawer.set(next);
        };
        // What the upper drawer shows while it closes.
        let mut last_upper = use_state(|| Drawer::Category);
        if let Some(open @ (Drawer::Category | Drawer::Source)) = open
            && *last_upper.peek() != open
        {
            last_upper.set(open);
        }

        let chosen = drafts.category.read().clone();
        let (category_name, category_glyph) = category_face(&categories, &chosen);

        let fields = Tile::new()
            .spacing(7.0)
            .child(FieldRow::new("Name", WellField::new(drafts.name, "File name")))
            .child(FieldRow::new(
                "Folder",
                FolderField::new(drafts.folder, "Choose where the download goes"),
            ))
            .child(FieldRow::new(
                "Note",
                WellField::new(drafts.note, "Anything to remember"),
            ));

        let doors = tile_row()
            .child(
                ControlTile::new(category_glyph, "Category", category_name)
                    .opens(open == Some(Drawer::Category))
                    .on_press(move |()| toggle(Drawer::Category)),
            )
            .child(
                ControlTile::new("globe", "Comes from", display_host(&download.url))
                    .opens(open == Some(Drawer::Source))
                    .on_press(move |()| toggle(Drawer::Source)),
            );
        let upper: Element = if *last_upper.read() == Drawer::Category {
            let mut category = drafts.category;
            CategoryChoices::new(chosen, WIDTH - 2.0 * SHEET_PADDING - 24.0, move |to: String| {
                category.set(to)
            })
            .into_element()
        } else {
            SourceFacts {
                download: download.clone(),
            }
            .into_element()
        };

        let command_words = drafts.command.read().trim().to_string();
        let command_tile = ControlTile::new(
            "command-line",
            "Run a command",
            if command_words.is_empty() {
                "Off".to_string()
            } else {
                command_words.clone()
            },
        )
        .tone(if command_words.is_empty() {
            DiscTone::Off
        } else {
            DiscTone::On
        })
        .width(Size::fill())
        .opens(open == Some(Drawer::Command))
        .on_press(move |()| toggle(Drawer::Command));

        let save_core = core.clone();
        let original = download.clone();
        let on_close = self.on_close.clone();
        let save = move |()| {
            let changed = |draft: &str, old: &str| (draft.trim() != old).then(|| draft.trim().to_string());
            let mut actions = drafts.finish.peek().clone();
            let command = split_command(&drafts.command.peek());
            actions.command = (!command.is_empty()).then_some(command);
            let properties = DownloadProperties {
                filename: changed(&drafts.name.peek(), &original.filename),
                folder: changed(&drafts.folder.peek(), &folder_of(&original)),
                description: Some(drafts.note.peek().trim().to_string()),
                category: Some(drafts.category.peek().clone()),
                finish: Some(actions),
            };
            if save_core.invoke_or_log(Command::DownloadPropertiesSave {
                download_id: original.id,
                properties: Box::new(properties),
            }) {
                on_close.call(());
            }
        };
        let running = download.status != DownloadStatus::Completed && download.bytes_received > 0;
        let on_cancel = self.on_close.clone();
        let foot = sheet_foot(
            &theme,
            if running {
                "A new name or folder applies once it finishes."
            } else {
                ""
            },
            vec![
                CapsuleButton::new("Cancel", move |()| on_cancel.call(())).into_element(),
                CapsuleButton::new("Save", save)
                    .icon("check")
                    .primary(true)
                    .into_element(),
            ],
        );
        sheet_inside(
            self.room,
            rect()
                .child(self.head())
                .child(gap())
                .child(fields)
                .child(gap())
                .child(doors)
                .child(Reveal::new(matches!(open, Some(Drawer::Category | Drawer::Source))).child(drawer_tile(upper)))
                .child(
                    rect().padding(Gaps::new(14.0, 0.0, 7.0, 6.0)).child(
                        label()
                            .text("When it finishes")
                            .font_size(13.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(theme.color(ThemeRole::Text)),
                    ),
                )
                .child(self.finish_tiles())
                .child(gap())
                .child(command_tile)
                .child(
                    Reveal::new(open == Some(Drawer::Command))
                        .key("command")
                        .child(drawer_tile(
                            rect()
                                .width(Size::fill())
                                .spacing(7.0)
                                .child(
                                    WellField::new(drafts.command, "Program and what to pass it").width(Size::fill()),
                                )
                                .child(
                                    label()
                                        .text("{file} stands for the finished file.")
                                        .font_size(12.0)
                                        .color(theme.color(ThemeRole::TextMuted)),
                                ),
                        )),
                ),
            foot,
        )
    }
}

/// The address and the server behind it.
#[derive(Clone, PartialEq)]
struct SourceFacts {
    download: Download,
}

impl Component for SourceFacts {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let download_id = self.download.id;
        let server = self.download.server_ip.clone().map(|ip| {
            let country = self.download.server_country.clone();
            let words = match &country {
                Some(code) => format!("{ip} · {}", country_name(code)),
                None => ip,
            };
            rect()
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(7.0)
                .maybe_child(country.map(|country| Flag { country, height: 11.0 }))
                .child(
                    label()
                        .text(words)
                        .font_size(12.0)
                        .color(theme.color(ThemeRole::TextMuted)),
                )
        });
        rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(8.0)
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .spacing(5.0)
                    .child(
                        label()
                            .width(Size::fill())
                            .text(self.download.url.clone())
                            .font_size(12.0)
                            .max_lines(3)
                            .text_overflow(TextOverflow::Ellipsis)
                            .color(theme.color(ThemeRole::Text)),
                    )
                    .maybe_child(server),
            )
            .child(
                IconButton::new("copy", "Copy the address")
                    .size(28.0)
                    .icon_size(IconSize::Regular)
                    .on_press(move |_| {
                        core.invoke_or_log(Command::DownloadCopyLink { download_id });
                    }),
            )
    }
}
