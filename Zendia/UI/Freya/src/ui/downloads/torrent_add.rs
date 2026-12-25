// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The add torrent panel. While a magnet link's file list comes in from other people it says so; then its files are a
//! tree to pick from, where each can be renamed in place. Under it are the ways to start, and the folder.

use crate::ui::core_view::{CoreView, use_core};
use crate::ui::downloads::fields::{FieldRow, FolderField, WellField};
use crate::ui::downloads::icons::download_file_icon;
use crate::ui::downloads::sheet::{
    Ghosts, Notice, Sheet, SheetHead, counted, gap, sheet_foot, sheet_inside, tile_row, use_openings,
};
use crate::ui::kit::{CapsuleButton, ControlTile, DiscTone, Icon, IconButton, IconSize, PickRow, Tile, use_last_some};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use std::collections::HashMap;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::torrents::{
    FileTreeRow, TorrentAddPhase, TorrentAddState, TorrentOrigin, file_tree,
};
use zendia_browser_core::downloads::{current_unix_seconds, format_bytes};
use zendia_browser_core::model::DownloadKind;
use zendia_download_protocol::torrent::TorrentMeta;

const WIDTH: f32 = 540.0;
const FILE_ROW: f32 = 36.0;
/// How many rows are seen before the files scroll.
const FILE_ROWS: f32 = 7.5;
/// How far in each folder's files start.
const INDENT: f32 = 20.0;
/// Seconds without a file list after which adding the torrent anyway is suggested.
const LONG_WAIT: u64 = 10;

/// What is chosen until the torrent is added.
#[derive(Clone, Copy, PartialEq)]
struct Picks {
    /// Whether each file is wanted, by its index.
    wanted: State<Vec<bool>>,
    names: State<HashMap<usize, String>>,
    /// The file whose name is being typed.
    renaming: State<Option<usize>>,
    name_draft: State<String>,
    folder: State<String>,
    paused: State<bool>,
    in_order: State<bool>,
}

/// How many files are wanted, and their size.
fn wanted_of(meta: &TorrentMeta, wanted: &[bool]) -> (usize, u64) {
    meta.files
        .iter()
        .zip(wanted)
        .filter(|(_, wanted)| **wanted)
        .fold((0, 0), |(count, bytes), (file, _)| (count + 1, bytes + file.length))
}

/// The files to ask for; `None` stands for all of them.
fn chosen_files(wanted: &[bool]) -> Option<Vec<usize>> {
    if wanted.iter().all(|wanted| *wanted) {
        return None;
    }
    Some((0..wanted.len()).filter(|index| wanted[*index]).collect())
}

#[derive(Clone, PartialEq)]
pub struct TorrentAddLayer;

impl Component for TorrentAddLayer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let current = core
            .read_slices(crate::ui::core_view::SliceMask::DOWNLOADS)
            .torrent_add
            .clone();
        let is_open = current.is_some();
        let opening = use_openings(is_open);
        let shown = use_last_some(&current);

        let mut for_request = use_state(|| 0u64);
        let mut picks = Picks {
            wanted: use_state(Vec::<bool>::new),
            names: use_state(HashMap::<usize, String>::new),
            renaming: use_state(|| None::<usize>),
            name_draft: use_state(String::new),
            folder: use_state(String::new),
            paused: use_state(|| false),
            in_order: use_state(|| false),
        };

        let Some(dialog) = shown else {
            return rect().into_element();
        };
        if *for_request.peek() != dialog.request_id {
            for_request.set(dialog.request_id);
            picks.wanted.set(Vec::new());
            picks.names.set(HashMap::new());
            picks.renaming.set(None);
            picks.folder.set(dialog.folder.clone());
            picks.paused.set(false);
            picks.in_order.set(false);
        }
        if let TorrentAddPhase::Ready { meta } = &dialog.phase
            && picks.wanted.peek().len() != meta.files.len()
        {
            picks.wanted.set(vec![true; meta.files.len()]);
        }
        let close = EventHandler::new(move |()| {
            core.invoke_or_log(Command::DownloadTorrentDismiss);
        });
        Sheet {
            open: is_open,
            opening,
            name: "Add torrent",
            width: WIDTH,
            closes_beside: false,
            on_close: close.clone(),
        }
        .show(TorrentTiles {
            dialog,
            picks,
            room: Sheet::room(),
            on_close: close,
        })
    }
}

fn add(core: &CoreView, picks: Picks) {
    let mut names: Vec<(usize, String)> = picks
        .names
        .peek()
        .iter()
        .map(|(index, name)| (*index, name.clone()))
        .collect();
    names.sort();
    core.invoke_or_log(Command::DownloadTorrentConfirm {
        files: chosen_files(&picks.wanted.peek()),
        folder: Some(picks.folder.peek().trim().to_string()).filter(|folder| !folder.is_empty()),
        paused: *picks.paused.peek(),
        sequential: *picks.in_order.peek(),
        renames: names,
    });
}

#[derive(Clone, PartialEq)]
struct TorrentTiles {
    dialog: TorrentAddState,
    picks: Picks,
    room: f32,
    on_close: EventHandler<()>,
}

impl Component for TorrentTiles {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let dialog = &self.dialog;
        let mut picks = self.picks;
        let from = match &dialog.origin {
            TorrentOrigin::Magnet { .. } => "Magnet link",
            TorrentOrigin::Url { .. } => "Torrent file from the web",
            TorrentOrigin::File { .. } => "Torrent file",
        };
        let loading = dialog.phase == TorrentAddPhase::Loading;
        let title = match &dialog.phase {
            TorrentAddPhase::Ready { meta } if !meta.name.is_empty() => meta.name.clone(),
            _ => dialog.label.clone(),
        };
        let facts = match &dialog.phase {
            TorrentAddPhase::Loading if matches!(dialog.origin, TorrentOrigin::Magnet { .. }) => {
                "Asking other people for its file list".to_string()
            }
            TorrentAddPhase::Loading => "Reading the torrent".to_string(),
            TorrentAddPhase::Ready { meta } => format!("{from} · {}", format_bytes(meta.total_bytes)),
            TorrentAddPhase::Failed { .. } => from.to_string(),
        };
        let head = SheetHead::new(
            if loading { "find-peers" } else { "torrent" },
            title,
            facts,
            self.on_close.clone(),
        )
        .active(loading);

        let files: Element = match &dialog.phase {
            TorrentAddPhase::Loading => Ghosts(&[(1, 38.0), (1, 38.0), (1, 38.0)]).into_element(),
            TorrentAddPhase::Ready { meta } => Files {
                meta: meta.clone(),
                picks,
            }
            .into_element(),
            TorrentAddPhase::Failed { message } => Notice {
                icon: "warning",
                tone: DiscTone::Danger,
                title: "This torrent can't be read".to_string(),
                words: message.clone(),
            }
            .into_element(),
        };
        let failed = matches!(dialog.phase, TorrentAddPhase::Failed { .. });
        let (paused, in_order) = (*picks.paused.read(), *picks.in_order.read());
        let choices = (!failed).then(|| {
            rect()
                .width(Size::fill())
                .child(gap())
                .child(
                    tile_row()
                        .child(
                            ControlTile::switch("pause", "Start paused", paused)
                                .on_press(move |()| picks.paused.set(!paused)),
                        )
                        .child(
                            ControlTile::switch("in-order", "In order", in_order)
                                .value(if in_order {
                                    "Videos play while they arrive"
                                } else {
                                    "Off"
                                })
                                .on_press(move |()| picks.in_order.set(!in_order)),
                        ),
                )
                .child(gap())
                .child(Tile::new().child(FieldRow::new(
                    "Folder",
                    FolderField::new(picks.folder, "Choose where the torrent goes"),
                )))
        });

        let (count, bytes) = match &dialog.phase {
            TorrentAddPhase::Ready { meta } => wanted_of(meta, &picks.wanted.read()),
            _ => (0, 0),
        };
        let note = if loading && current_unix_seconds().saturating_sub(dialog.opened_at_unix) >= LONG_WAIT {
            "Few people have it right now. You can add it and choose files later."
        } else {
            ""
        };
        let on_close = self.on_close.clone();
        let mut buttons = vec![
            CapsuleButton::new(if failed { "Close" } else { "Cancel" }, move |()| on_close.call(())).into_element(),
        ];
        if !failed {
            let words = match (loading, paused) {
                (true, _) => "Add without choosing",
                (false, true) => "Add",
                (false, false) => "Download",
            };
            buttons.push(
                CapsuleButton::new(words, move |()| add(&core, picks))
                    .icon(if loading || paused { "add" } else { "downloads" })
                    .detail((count > 0).then(|| format_bytes(bytes)))
                    .primary(true)
                    .disabled(!loading && count == 0)
                    .into_element(),
            );
        }
        // A new node per answer: swapped in place, the panel kept the old one's height.
        let answer_key = (
            dialog.request_id,
            match &dialog.phase {
                TorrentAddPhase::Loading => 0u8,
                TorrentAddPhase::Ready { .. } => 1,
                TorrentAddPhase::Failed { .. } => 2,
            },
        );
        sheet_inside(
            self.room,
            rect()
                .child(head)
                .child(gap())
                .child(rect().width(Size::fill()).key(answer_key).child(files))
                .maybe_child(choices),
            sheet_foot(&theme, note, buttons),
        )
    }
}

/// The torrent's files as a tree to pick from.
#[derive(Clone, PartialEq)]
struct Files {
    meta: TorrentMeta,
    picks: Picks,
}

impl Component for Files {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let meta = &self.meta;
        let picks = self.picks;
        let rows = use_memo({
            let files: Vec<(String, u64)> = meta.files.iter().map(|file| (file.path.clone(), file.length)).collect();
            move || file_tree(&files)
        });
        let rows = rows.read().clone();
        let all = meta.files.len();
        let (count, bytes) = wanted_of(meta, &picks.wanted.read());
        let every = count == all;
        let mut wanted = picks.wanted;
        let head = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(8.0)
            .padding(Gaps::new(0.0, 0.0, 0.0, 8.0))
            .child(
                label()
                    .width(Size::flex(1.0))
                    .text(if every {
                        counted(all, "file", "files")
                    } else {
                        format!("{count} of {} · {}", counted(all, "file", "files"), format_bytes(bytes))
                    })
                    .font_size(13.0)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .color(theme.color(ThemeRole::Text)),
            )
            .maybe_child((all > 1).then(|| {
                CapsuleButton::new(if every { "Choose none" } else { "Choose all" }, move |()| {
                    wanted.set(vec![!every; all]);
                })
                .height(26.0)
            }));
        let count = rows.len();
        Tile::new()
            .padding(Gaps::new(9.0, 8.0, 8.0, 8.0))
            .spacing(6.0)
            .child(head)
            .child(
                VirtualScrollView::new_with_data(
                    rows,
                    move |VirtualItem { index, .. }: VirtualItem, rows: &Vec<FileTreeRow>| match rows.get(index) {
                        Some(row) => FileLine {
                            row: row.clone(),
                            picks,
                            key: DiffKey::from(&index),
                        }
                        .into_element(),
                        None => rect().into_element(),
                    },
                )
                .length(count)
                .item_size(FILE_ROW)
                .width(Size::fill())
                .height(Size::px(
                    (count as f32 * FILE_ROW).clamp(FILE_ROW, FILE_ROWS * FILE_ROW),
                )),
            )
    }
}

/// A file or a folder, ticked when it is wanted.
#[derive(Clone, PartialEq)]
struct FileLine {
    row: FileTreeRow,
    picks: Picks,
    key: DiffKey,
}

impl Component for FileLine {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let mut picks = self.picks;
        let row = &self.row;
        let index = row.file_index;
        let name = index
            .and_then(|index| picks.names.read().get(&index).cloned())
            .unwrap_or_else(|| row.name.clone());
        let indent = row.depth as f32 * INDENT;
        if index.is_some() && *picks.renaming.read() == index {
            let index = index.unwrap_or_default();
            let own = row.name.clone();
            return rect()
                .width(Size::fill())
                .height(Size::px(FILE_ROW))
                .padding(Gaps::new(0.0, 14.0, 0.0, 34.0 + indent))
                .main_align(Alignment::center())
                .child(
                    WellField::new(picks.name_draft, own.clone())
                        .width(Size::fill())
                        .selected()
                        .on_done(move |typed: String| {
                            if *picks.renaming.peek() != Some(index) {
                                return;
                            }
                            let typed = typed.trim().to_string();
                            if typed.is_empty() || typed == own {
                                picks.names.write().remove(&index);
                            } else {
                                picks.names.write().insert(index, typed);
                            }
                            picks.renaming.set(None);
                        }),
                )
                .into_element();
        }

        let (all, some) = {
            let wanted = picks.wanted.read();
            let of = |index: &usize| wanted.get(*index).copied().unwrap_or(false);
            (row.covers.iter().all(of), row.covers.iter().any(of))
        };
        let covers = row.covers.clone();
        let icon = match index {
            Some(_) => download_file_icon(&name, DownloadKind::Http).0,
            None => "folder",
        };
        let ink = theme.color(if some { ThemeRole::Text } else { ThemeRole::TextMuted });
        let line = PickRow::new(name.clone(), all, move |()| {
            let mut wanted = picks.wanted.write();
            for index in &covers {
                if let Some(slot) = wanted.get_mut(*index) {
                    *slot = !all;
                }
            }
        })
        .partly(some && !all)
        .indent(indent)
        .height(FILE_ROW - 2.0)
        .width(Size::flex(1.0))
        .child(Icon::new(icon).size(IconSize::Regular).color(ink))
        .child(
            label()
                .width(Size::flex(1.0))
                .text(name.clone())
                .font_size(13.0)
                .font_weight(if index.is_some() {
                    FontWeight::NORMAL
                } else {
                    FontWeight::SEMI_BOLD
                })
                .max_lines(1)
                .text_overflow(TextOverflow::Ellipsis)
                .color(ink),
        )
        .child(
            label()
                .text(format_bytes(row.size))
                .font_size(12.0)
                .color(theme.color(ThemeRole::TextMuted)),
        );
        rect()
            .width(Size::fill())
            .height(Size::px(FILE_ROW))
            // Clear of the scrollbar.
            .padding(Gaps::new(0.0, 12.0, 0.0, 0.0))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(2.0)
            .child(line)
            .child(rect().width(Size::px(28.0)).maybe_child(index.map(|index| {
                IconButton::new("edit", format!("Rename {name}"))
                    .size(28.0)
                    .icon_size(IconSize::Small)
                    .on_press(move |_| {
                        picks.name_draft.set(name.clone());
                        picks.renaming.set(Some(index));
                    })
            })))
            .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_file_is_asked_for_by_not_naming_any() {
        assert_eq!(chosen_files(&[true, true]), None);
        assert_eq!(chosen_files(&[false, true, true]), Some(vec![1, 2]));
        // Added before its file list was here.
        assert_eq!(chosen_files(&[]), None);
    }
}
