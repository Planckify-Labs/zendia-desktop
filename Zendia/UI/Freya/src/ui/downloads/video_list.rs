// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! A playlist in the video panel: how good its videos should be, which of them to take, what to add, and where they
//! are saved.

use crate::ui::core_view::{CoreView, use_core};
use crate::ui::downloads::icons::video_pick_icon;
use crate::ui::downloads::video_choices::{extras, is_sound_pick};
use crate::ui::downloads::video_panel::{Drafts, INNER_WIDTH, duration_text, folder_row};
use crate::ui::kit::{CapsuleButton, PickRow, PickTiles, Pickable, Segment, Segmented, TILE_GAP, Tile};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::video::VideoPanel;
use zendia_download_protocol::video::info::{Entry, VideoInfo};

/// Where a playlist's videos go: "Saved in Music/Mix - Rumah Ke Rumah, numbered 001, 002, …".
fn playlist_destination(core: &CoreView, p: &VideoPanel, info: &VideoInfo) -> String {
    let sorted = core.model().read().download_prefs.general.sort_into_folders;
    let base = std::path::Path::new(&p.folder)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.folder.clone());
    if !sorted {
        return format!("Saved in {base}");
    }
    let name = zendia_browser_core::downloads::video::folder_name(info.title.as_deref().unwrap_or("Playlist"));
    if p.options.filesystem.output.is_some() {
        return format!("Saved in {base}/{name}");
    }
    let width = info.entries.len().to_string().len().max(2);
    format!("Saved in {base}/{name}, numbered {:0width$}, {:0width$}, …", 1, 2)
}

/// What a playlist's videos can be asked for: nothing is known of each of them, so a height is the most to take.
const PICTURES: [(&str, &str, &str); 5] = [
    ("best", "Best", "As offered"),
    ("2160p", "4K", "At most"),
    ("1080p", "1080p", "At most"),
    ("720p", "720p", "At most"),
    ("480p", "480p", "At most"),
];
const SOUNDS: [(&str, &str, &str); 4] = [
    ("audio", "Audio", "As offered"),
    ("mp3", "MP3", "Plays anywhere"),
    ("m4a", "M4A", "Small, plays widely"),
    ("opus", "Opus", "Smallest"),
];

const ROW: f32 = 40.0;
/// The most of the list seen at once: half a row shows that there is more.
const ROWS_SEEN: f32 = 6.5;

/// The choices for a playlist.
#[derive(Clone, PartialEq)]
pub(super) struct PlaylistChoices {
    pub panel: VideoPanel,
    pub drafts: Drafts,
    /// What stands beside the choice of picture or sound: one video, or its playlist.
    pub scope: Option<Element>,
}

impl Component for PlaylistChoices {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let p = &self.panel;
        let Some(info) = p.info.as_deref() else {
            return rect().into_element();
        };
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let sound = is_sound_pick(&p.pick);

        let kind_core = core.clone();
        let head = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .main_align(Alignment::SpaceBetween)
            .child(Segmented::new(
                vec![
                    Segment::new("Video", 86.0).icon("video"),
                    Segment::new("Sound", 86.0).icon("audio"),
                ],
                usize::from(sound),
                move |index: usize| {
                    if index != usize::from(sound) {
                        kind_core.invoke_or_log(Command::DownloadVideoPick {
                            pick: if index == 1 { "m4a" } else { "best" }.into(),
                        });
                    }
                },
            ))
            .children(self.scope.clone());

        let offered: &'static [(&str, &str, &str)] = if sound { &SOUNDS } else { &PICTURES };
        let pick_core = core.clone();
        let qualities = PickTiles::new(
            offered
                .iter()
                .map(|(id, name, detail)| Pickable {
                    icon: video_pick_icon(id).to_string(),
                    label: name.to_string(),
                    detail: detail.to_string(),
                })
                .collect(),
            offered.iter().position(|(id, ..)| *id == p.pick),
            INNER_WIDTH,
            move |index: usize| {
                pick_core.invoke_or_log(Command::DownloadVideoPick {
                    pick: offered[index].0.into(),
                });
            },
        );

        let count = info.entries.len();
        let all = p.ticked.len() == count;
        let tick_core = core.clone();
        let list_head = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .padding(Gaps::new(0.0, 0.0, 0.0, 8.0))
            .child(
                label()
                    .width(Size::flex(1.0))
                    .text(if all {
                        format!("All {count} chosen")
                    } else {
                        format!("{} of {count} chosen", p.ticked.len())
                    })
                    .font_size(13.0)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .color(text),
            )
            .child(
                CapsuleButton::new(if all { "Choose none" } else { "Choose all" }, move |()| {
                    tick_core.invoke_or_log(Command::DownloadVideoTickAll { on: !all });
                })
                .height(28.0),
            );

        let row_core = core.clone();
        // Room for the longest number.
        let number_width = 9.0 * count.to_string().len() as f32 + 2.0;
        let mut ticked = vec![false; count];
        for index in &p.ticked {
            if let Some(tick) = ticked.get_mut(*index) {
                *tick = true;
            }
        }
        let build = move |VirtualItem { index, .. }: VirtualItem, (entries, ticked): &(Vec<Entry>, Vec<bool>)| {
            let Some(entry) = entries.get(index) else {
                return rect().key(index).into_element();
            };
            let core = row_core.clone();
            let title = entry
                .title
                .clone()
                .or_else(|| entry.url.clone())
                .unwrap_or_else(|| format!("Video {}", index + 1));
            PickRow::new(title.clone(), ticked.get(index) == Some(&true), move |()| {
                core.invoke_or_log(Command::DownloadVideoToggleEntry { index: index as u64 });
            })
            .height(ROW)
            .key(index)
            .child(
                label()
                    .width(Size::px(number_width))
                    .text((index + 1).to_string())
                    .text_align(TextAlign::Right)
                    .font_size(12.0)
                    .color(muted),
            )
            .child(
                label()
                    .width(Size::flex(1.0))
                    .text(title)
                    .font_size(13.0)
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis)
                    .color(text),
            )
            .child(
                // Clear of the scrollbar.
                rect().padding(Gaps::new(0.0, 8.0, 0.0, 0.0)).child(
                    label()
                        .text(entry.duration.map(duration_text).unwrap_or_default())
                        .font_size(12.0)
                        .color(muted),
                ),
            )
            .into_element()
        };
        let list = Tile::new()
            .padding(Gaps::new(8.0, 8.0, 6.0, 8.0))
            .spacing(4.0)
            .child(list_head)
            .child(
                VirtualScrollView::new_with_data((info.entries.clone(), ticked), build)
                    .length(count)
                    .item_size(ROW)
                    .width(Size::fill())
                    .height(Size::px((count as f32 * ROW).clamp(ROW, ROWS_SEEN * ROW))),
            );

        rect()
            .width(Size::fill())
            .spacing(TILE_GAP)
            .child(head)
            .child(qualities)
            .child(list)
            .child(extras(&core, p, info))
            .child(
                Tile::new().child(folder_row(&core, p, self.drafts)).child(
                    label()
                        .width(Size::fill())
                        .text(playlist_destination(&core, p, info))
                        .font_size(12.0)
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis)
                        .color(muted),
                ),
            )
            .into_element()
    }
}
