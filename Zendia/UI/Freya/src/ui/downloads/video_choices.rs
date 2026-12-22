// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! What can be chosen about one video: picture or sound, how good, the subtitles, a part of it, a format of its own,
//! what to add to the file or leave out, and where it is saved.

use crate::ui::core_view::{CoreView, use_core};
use crate::ui::downloads::fields::{FieldRow, WellField};
use crate::ui::downloads::icons::video_pick_icon;
use crate::ui::downloads::video_panel::{Drafts, INNER_WIDTH, duration_text, folder_row, set_options};
use crate::ui::kit::reveal::Reveal;
use crate::ui::kit::{
    ControlTile, DiscTone, PickRow, PickTiles, Pickable, RangeSlider, Segment, Segmented, TILE_GAP, Tile,
};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::format_bytes;
use zendia_browser_core::downloads::video::VideoPanel;
use zendia_browser_core::translation::language_display_name;
use zendia_download_protocol::video::choices::Pick;
use zendia_download_protocol::video::info::{Format, VideoInfo};
use zendia_download_protocol::video::options::{VideoOptions, template};

/// The picks that are sound alone.
const SOUNDS: [&str; 4] = ["audio", "mp3", "m4a", "opus"];

pub(super) fn is_sound_pick(id: &str) -> bool {
    SOUNDS.contains(&id)
}

/// A time as someone types it: `90`, `1:30`, `1:02:03`.
fn seconds_of(text: &str) -> Option<f64> {
    let text = text.trim();
    if text.is_empty() || text.split(':').count() > 3 {
        return None;
    }
    text.split(':').try_fold(0.0, |total, part| {
        let value: f64 = part.trim().parse().ok()?;
        (value.is_finite() && value >= 0.0).then_some(total * 60.0 + value)
    })
}

/// The part of the video asked for, in seconds; `None` for all of it.
pub(super) fn chosen_part(p: &VideoPanel) -> Option<(f64, f64)> {
    let length = p.info.as_deref()?.duration?;
    let (from, to) = p
        .options
        .download
        .sections
        .first()?
        .strip_prefix('*')?
        .split_once('-')?;
    let from = seconds_of(from).unwrap_or(0.0);
    let to = if to.trim() == "inf" { length } else { seconds_of(to)? };
    Some((from.min(length), to.min(length)))
}

/// yt-dlp's words for a part, or none for the whole of it.
fn sections_for(from: Option<f64>, to: Option<f64>, length: Option<f64>) -> Vec<String> {
    let from = from.unwrap_or(0.0);
    let to = to.filter(|to| length.is_none_or(|length| *to < length - 0.5));
    if from <= 0.0 && to.is_none() {
        return Vec::new();
    }
    let end = to.map_or_else(|| "inf".to_string(), duration_text);
    vec![format!("*{}-{end}", duration_text(from))]
}

/// What a subtitle track is called: its language, told apart from another of the same language by its tag.
fn track_name(tag: &str, all: &[(String, bool)]) -> String {
    if tag == "live_chat" {
        return "Live chat".to_string();
    }
    let name = language_display_name(tag);
    let shared = all
        .iter()
        .any(|(other, _)| other != tag && other != "live_chat" && language_display_name(other) == name);
    if shared { format!("{name} ({tag})") } else { name }
}

/// A format in a few words: `1080p · MP4`, `135 kbps · WEBM`.
fn format_name(format: &Format) -> String {
    let quality = format
        .height
        .map(|height| format!("{height}p"))
        .or_else(|| format.abr.or(format.tbr).map(|rate| format!("{rate:.0} kbps")));
    let kind = format.ext.as_deref().map(str::to_uppercase);
    match (quality, kind) {
        (Some(quality), Some(kind)) => format!("{quality} · {kind}"),
        (Some(one), None) | (None, Some(one)) => one,
        (None, None) => format.format_id.clone(),
    }
}

/// The tile whose drawer is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Drawer {
    Subtitles,
    Trim,
    Format,
}

/// A row of tiles sharing its width.
pub(super) fn tile_row(tiles: impl IntoIterator<Item = Element>) -> Rect {
    rect()
        .width(Size::fill())
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .spacing(TILE_GAP)
        .children(tiles)
}

/// Chapters, cover art and SponsorBlock: what is added to the file, or left out of it.
pub(super) fn extras(core: &CoreView, p: &VideoPanel, info: &VideoInfo) -> Rect {
    let tile = |icon: &'static str, title: &'static str, on: bool, set: fn(&mut VideoOptions, bool)| {
        let (core, options) = (core.clone(), p.options.clone());
        ControlTile::switch(icon, title, on)
            .on_press(move |()| {
                let mut options = options.clone();
                set(&mut options, !on);
                set_options(&core, options, None);
            })
            .key(title)
    };
    // A playlist's own videos may have chapters; a video that has none has nothing to add.
    let no_chapters = !info.is_playlist() && info.chapters.is_empty();
    let mut chapters = tile("chapters", "Chapters", p.options.post.embed_chapters, |options, on| {
        options.post.embed_chapters = on
    });
    if no_chapters {
        chapters = chapters.tone(DiscTone::Off).value("None to add").disabled(true);
    }
    let mut sponsors = tile(
        "skip-sponsors",
        "Skip sponsors",
        !p.options.sponsorblock.remove.is_empty(),
        |options, on| {
            options.sponsorblock.remove = if on { vec!["sponsor".into()] } else { Vec::new() };
        },
    );
    // SponsorBlock knows YouTube's videos only.
    if info
        .extractor_key
        .as_deref()
        .is_some_and(|key| !key.to_ascii_lowercase().starts_with("youtube"))
    {
        sponsors = sponsors.tone(DiscTone::Off).value("YouTube only").disabled(true);
    }
    tile_row([
        chapters.into_element(),
        tile(
            "cover-art",
            "Cover art",
            p.options.post.embed_thumbnail,
            |options, on| options.post.embed_thumbnail = on,
        )
        .into_element(),
        sponsors.into_element(),
    ])
}

/// Where one kind (picture or sound) starts when it is switched to.
fn first_of<'a>(picks: &[&'a Pick], sound: bool) -> Option<&'a Pick> {
    let wanted = if sound { "m4a" } else { "1080p" };
    let mut kind = picks.iter().filter(|pick| is_sound_pick(&pick.id) == sound);
    kind.clone()
        .find(|pick| pick.id == wanted)
        .or_else(|| kind.next())
        .copied()
}

/// The choices for one video.
#[derive(Clone, PartialEq)]
pub(super) struct VideoChoices {
    pub panel: VideoPanel,
    pub drafts: Drafts,
    /// What stands beside the choice of picture or sound: this video, or its playlist.
    pub scope: Option<Element>,
}

impl Component for VideoChoices {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let mut drawer = use_state(|| None::<Drawer>);
        let mut last_drawer = use_state(|| Drawer::Subtitles);
        let p = &self.panel;
        let Some(info) = p.info.as_deref() else {
            return rect().into_element();
        };

        let picks: Vec<&Pick> = p.picks.iter().filter(|pick| pick.available).collect();
        let sound = p.is_sound();
        let both =
            picks.iter().any(|pick| is_sound_pick(&pick.id)) && picks.iter().any(|pick| !is_sound_pick(&pick.id));
        let kind = both.then(|| {
            let to = [first_of(&picks, false), first_of(&picks, true)].map(|pick| pick.map(|pick| pick.id.clone()));
            let core = core.clone();
            Segmented::new(
                vec![
                    Segment::new("Video", 86.0).icon("video"),
                    Segment::new("Sound", 86.0).icon("audio"),
                ],
                usize::from(sound),
                move |index: usize| {
                    if let Some(pick) = to[index].clone().filter(|_| index != usize::from(sound)) {
                        core.invoke_or_log(Command::DownloadVideoPick { pick });
                    }
                },
            )
            .into_element()
        });
        let head = (self.scope.is_some() || kind.is_some()).then(|| {
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .main_align(Alignment::SpaceBetween)
                .children(kind)
                .children(self.scope.clone())
        });

        let shown: Vec<&Pick> = picks
            .iter()
            .filter(|pick| is_sound_pick(&pick.id) == sound || !both)
            .copied()
            .collect();
        let ids: Vec<String> = shown.iter().map(|pick| pick.id.clone()).collect();
        let pick_core = core.clone();
        let qualities = PickTiles::new(
            shown
                .iter()
                .map(|pick| Pickable {
                    icon: video_pick_icon(&pick.id).to_string(),
                    label: pick.label.clone(),
                    detail: pick.estimate.map(format_bytes).unwrap_or_else(|| {
                        if pick.id == "best" {
                            "As offered"
                        } else {
                            "Size unknown"
                        }
                        .to_string()
                    }),
                })
                .collect(),
            p.format
                .is_none()
                .then(|| shown.iter().position(|pick| pick.id == p.pick))
                .flatten(),
            INNER_WIDTH,
            move |index: usize| {
                pick_core.invoke_or_log(Command::DownloadVideoPick {
                    pick: ids[index].clone(),
                });
            },
        );

        let open = *drawer.read();
        if let Some(open) = open
            && *last_drawer.peek() != open
        {
            last_drawer.set(open);
        }
        let mut toggle = move |which: Drawer| {
            let next = (*drawer.peek() != Some(which)).then_some(which);
            drawer.set(next);
        };
        let on_if = |on: bool| if on { DiscTone::On } else { DiscTone::Off };
        let tracks = info.subtitle_languages();
        let wanted = &p.options.subtitles.langs;
        let subtitles = match (tracks.is_empty(), wanted.as_slice()) {
            (true, _) => "None offered".to_string(),
            (_, []) => "Off".to_string(),
            (_, [one]) => track_name(one, &tracks),
            (_, several) => format!("{} languages", several.len()),
        };
        let part = chosen_part(p);
        let trimmed = !p.options.download.sections.is_empty();
        let trim = match part {
            Some((from, to)) => format!("{} to {}", duration_text(from), duration_text(to)),
            None if trimmed => "A part of it".to_string(),
            None if sound => "All of it".to_string(),
            None => "Whole video".to_string(),
        };
        let format = p
            .format
            .as_ref()
            .and_then(|id| info.formats.iter().find(|format| &format.format_id == id))
            .map_or_else(|| "Chosen for you".to_string(), format_name);
        let doors = tile_row([
            ControlTile::new("captions", "Subtitles", subtitles)
                .tone(on_if(!wanted.is_empty() && !tracks.is_empty()))
                .disabled(tracks.is_empty())
                .opens(open == Some(Drawer::Subtitles))
                .on_press(move |()| toggle(Drawer::Subtitles))
                .into_element(),
            ControlTile::new("trim", "Trim", trim)
                .tone(on_if(trimmed))
                .disabled(info.is_live())
                .opens(open == Some(Drawer::Trim))
                .on_press(move |()| toggle(Drawer::Trim))
                .into_element(),
            ControlTile::new("sliders", "Format", format)
                .tone(on_if(p.format.is_some()))
                .disabled(info.formats.is_empty())
                .opens(open == Some(Drawer::Format))
                .on_press(move |()| toggle(Drawer::Format))
                .into_element(),
        ]);
        let inside: Element = match open.unwrap_or(*last_drawer.peek()) {
            Drawer::Subtitles => SubtitleDrawer { panel: p.clone() }.into_element(),
            Drawer::Trim => TrimDrawer { panel: p.clone() }.into_element(),
            Drawer::Format => FormatDrawer { panel: p.clone() }.into_element(),
        };

        let chosen = p.picks.iter().find(|pick| pick.id == p.pick);
        let ext = p
            .options
            .format
            .merge_output_format
            .clone()
            .filter(|_| p.format.is_none() && chosen.is_none_or(|pick| pick.extract_audio.is_none()))
            .or_else(|| {
                p.format
                    .as_ref()
                    .and_then(|id| info.formats.iter().find(|format| &format.format_id == id))
                    .map(|format| format.ext.clone().unwrap_or_else(|| "mp4".into()))
            })
            .or_else(|| chosen.and_then(|pick| pick.ext.clone()))
            .unwrap_or_else(|| "mp4".into());
        let name = template::preview(
            p.options.filesystem.output.as_deref().unwrap_or(template::CLEAN_NAME),
            info,
            &ext,
            None,
        );
        let save = Tile::new()
            .child(folder_row(&core, p, self.drafts))
            .child(FieldRow::new(
                "Name",
                label()
                    .width(Size::flex(1.0))
                    .text(name)
                    .font_size(13.0)
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis)
                    .color(theme.color(ThemeRole::Text)),
            ));

        // The drawer takes its own gap with it, so nothing is left between the rows when it is shut.
        rect()
            .width(Size::fill())
            .children(head.map(|head| {
                rect()
                    .key("head")
                    .width(Size::fill())
                    .padding(Gaps::new(0.0, 0.0, TILE_GAP, 0.0))
                    .child(head)
                    .into_element()
            }))
            .child(
                rect()
                    .key("choices")
                    .width(Size::fill())
                    .spacing(TILE_GAP)
                    .child(qualities)
                    .child(doors),
            )
            .child(
                Reveal::new(open.is_some())
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(TILE_GAP, 0.0, 0.0, 0.0))
                            .child(Tile::new().child(inside)),
                    )
                    .key("drawer"),
            )
            .child(
                rect()
                    .key("rest")
                    .width(Size::fill())
                    .padding(Gaps::new(TILE_GAP, 0.0, 0.0, 0.0))
                    .spacing(TILE_GAP)
                    .child(extras(&core, p, info))
                    .child(save),
            )
            .into_element()
    }
}

/// The languages there are, three to a row: people's own first, then the ones a machine wrote.
#[derive(Clone, PartialEq)]
struct SubtitleDrawer {
    panel: VideoPanel,
}

const TRACKS_ACROSS: usize = 3;
const TRACK_HEIGHT: f32 = 36.0;

impl Component for SubtitleDrawer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let p = &self.panel;
        let tracks = p.info.as_deref().map(VideoInfo::subtitle_languages).unwrap_or_default();
        let rows = tracks.len().div_ceil(TRACKS_ACROSS);
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let options = p.options.clone();
        let build = move |VirtualItem { index, .. }: VirtualItem,
                          (tracks, options): &(Vec<(String, bool)>, VideoOptions)| {
            let from = index * TRACKS_ACROSS;
            let row = &tracks[from.min(tracks.len())..(from + TRACKS_ACROSS).min(tracks.len())];
            let cells = (0..TRACKS_ACROSS).map(|column| {
                let Some((tag, automatic)) = row.get(column) else {
                    return rect().key(column).width(Size::flex(1.0)).into_element();
                };
                let on = options.subtitles.langs.contains(tag);
                let name = track_name(tag, tracks);
                let (core, options, tag) = (core.clone(), options.clone(), tag.clone());
                PickRow::new(name.clone(), on, move |()| {
                    let mut options = options.clone();
                    if on {
                        options.subtitles.langs.retain(|other| *other != tag);
                    } else {
                        options.subtitles.langs.push(tag.clone());
                    }
                    options.subtitles.write = !options.subtitles.langs.is_empty();
                    options.subtitles.embed = options.subtitles.write;
                    set_options(&core, options, None);
                })
                .height(TRACK_HEIGHT)
                .width(Size::flex(1.0))
                .key(column)
                .child(
                    label()
                        .width(Size::flex(1.0))
                        .text(name)
                        .font_size(13.0)
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis)
                        .color(text),
                )
                .maybe_child(automatic.then(|| label().text("Auto").font_size(11.0).color(muted)))
                .into_element()
            });
            tile_row(cells)
                .key(index)
                .height(Size::px(TRACK_HEIGHT))
                // Clear of the scrollbar.
                .padding(Gaps::new(0.0, 8.0, 0.0, 0.0))
                .into_element()
        };
        VirtualScrollView::new_with_data((tracks, options), build)
            .length(rows)
            .item_size(TRACK_HEIGHT)
            .width(Size::fill())
            .height(Size::px(
                (rows as f32 * TRACK_HEIGHT).clamp(TRACK_HEIGHT, 5.5 * TRACK_HEIGHT),
            ))
    }
}

/// The part to keep: on the timeline, or typed.
#[derive(Clone, PartialEq)]
struct TrimDrawer {
    panel: VideoPanel,
}

impl Component for TrimDrawer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let p = &self.panel;
        let info = p.info.as_deref();
        let length = info.and_then(|info| info.duration).filter(|length| *length > 1.0);
        let now = chosen_part(p);
        let mut range = use_state(|| now.unwrap_or((0.0, length.unwrap_or(0.0))));
        let mut from = use_state(|| now.map(|(from, _)| duration_text(from)).unwrap_or_default());
        let mut to = use_state(|| now.map(|(_, to)| duration_text(to)).unwrap_or_default());

        let mut show = move |next: (f64, f64)| {
            range.set(next);
            from.set(if next.0 > 0.0 {
                duration_text(next.0)
            } else {
                String::new()
            });
            let whole = length.is_none_or(|length| next.1 >= length - 0.5);
            to.set(if whole { String::new() } else { duration_text(next.1) });
        };
        let options = p.options.clone();
        let take = move |start: Option<f64>, end: Option<f64>| {
            let sections = sections_for(start, end, length);
            if options.download.sections != sections {
                let mut options = options.clone();
                options.download.sections = sections;
                set_options(&core, options, None);
            }
        };
        let typed = {
            let take = take.clone();
            move |_: String| {
                let start = seconds_of(&from.peek());
                let mut end = seconds_of(&to.peek()).filter(|end| *end > start.unwrap_or(0.0));
                if let Some(length) = length {
                    let start = start.unwrap_or(0.0).min(length - 1.0);
                    end = end.map(|end| end.min(length));
                    show((start, end.unwrap_or(length)));
                    take(Some(start), end);
                } else {
                    take(start, end);
                }
            }
        };
        let slider = length.map(|length| {
            let take = take.clone();
            let marks = info
                .map(|info| info.chapters.iter().map(|chapter| chapter.start_time).collect())
                .unwrap_or_default();
            RangeSlider::new(*range.read(), length, move |next: (f64, f64)| show(next))
                .marks(marks)
                .on_done(move |(from, to): (f64, f64)| take(Some(from), Some(to)))
        });
        let chapter = info.and_then(|info| {
            let start = range.read().0;
            info.chapters
                .iter()
                .rev()
                .find(|chapter| chapter.start_time <= start + 0.5)
                .and_then(|chapter| chapter.title.clone())
        });
        let kept = length.map(|_| {
            let (from, to) = *range.read();
            format!("Keeps {}", duration_text(to - from))
        });
        rect().width(Size::fill()).spacing(10.0).maybe_child(slider).child(
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .spacing(8.0)
                .child(
                    WellField::new(from, "0:00")
                        .width(Size::px(84.0))
                        .align(TextAlign::Center)
                        .on_done(typed.clone()),
                )
                .child(
                    label()
                        .width(Size::flex(1.0))
                        .text(
                            [kept, chapter.map(|title| format!("from \u{201c}{title}\u{201d}"))]
                                .into_iter()
                                .flatten()
                                .collect::<Vec<_>>()
                                .join(", "),
                        )
                        .text_align(TextAlign::Center)
                        .font_size(12.0)
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis)
                        .color(theme.color(ThemeRole::TextMuted)),
                )
                .child(
                    WellField::new(to, length.map(duration_text).unwrap_or_else(|| "End".into()))
                        .width(Size::px(84.0))
                        .align(TextAlign::Center)
                        .on_done(typed),
                ),
        )
    }
}

/// Every format the site has, best first, above them the one Zendia would choose.
#[derive(Clone, PartialEq)]
struct FormatDrawer {
    panel: VideoPanel,
}

const FORMAT_HEIGHT: f32 = 36.0;

impl Component for FormatDrawer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let p = &self.panel;
        let info = p.info.as_deref();
        let formats: Vec<Format> = info
            .map(|info| info.formats.iter().rev().cloned().collect())
            .unwrap_or_default();
        let length = info.and_then(|info| info.duration);
        let rows = formats.len() + 1;
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let build = move |VirtualItem { index, .. }: VirtualItem, (formats, chosen): &(Vec<Format>, Option<String>)| {
            let core = core.clone();
            let cell = |words: String, width: Size, colour: Color| {
                label()
                    .width(width)
                    .text(words)
                    .font_size(12.0)
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis)
                    .color(colour)
            };
            let Some(format) = index.checked_sub(1).and_then(|index| formats.get(index)) else {
                return PickRow::new("Chosen for you", chosen.is_none(), move |()| {
                    core.invoke_or_log(Command::DownloadVideoFormat { format: None });
                })
                .height(FORMAT_HEIGHT)
                .key("chosen-for-you")
                .child(cell("Chosen for you".into(), Size::px(150.0), text).font_weight(FontWeight::SEMI_BOLD))
                .child(cell(
                    "The best picture and sound for the quality above".into(),
                    Size::flex(1.0),
                    muted,
                ))
                .into_element();
            };
            let id = format.format_id.clone();
            let kind = match (format.has_video(), format.has_audio()) {
                (true, true) => "Picture and sound",
                (true, false) => "Picture only",
                (false, true) => "Sound only",
                _ => "Other",
            };
            let codec = format
                .vcodec
                .clone()
                .filter(|codec| codec != "none")
                .or(format.acodec.clone())
                .unwrap_or_default();
            PickRow::new(format_name(format), chosen.as_deref() == Some(id.as_str()), {
                let id = id.clone();
                move |()| {
                    core.invoke_or_log(Command::DownloadVideoFormat {
                        format: Some(id.clone()),
                    });
                }
            })
            .height(FORMAT_HEIGHT)
            .key(id.clone())
            .child(cell(format_name(format), Size::px(150.0), text).font_weight(FontWeight::SEMI_BOLD))
            .child(cell(kind.into(), Size::px(120.0), muted))
            .child(cell(codec, Size::flex(1.0), muted))
            .child(cell(id, Size::px(56.0), muted))
            .child(
                cell(
                    format.estimated_size(length).map(format_bytes).unwrap_or_default(),
                    Size::px(64.0),
                    text,
                )
                .text_align(TextAlign::Right),
            )
            .into_element()
        };
        VirtualScrollView::new_with_data((formats, p.format.clone()), build)
            .length(rows)
            .item_size(FORMAT_HEIGHT)
            .width(Size::fill())
            .height(Size::px((rows as f32 * FORMAT_HEIGHT).min(5.5 * FORMAT_HEIGHT)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_read_as_they_are_typed() {
        assert_eq!(seconds_of("90"), Some(90.0));
        assert_eq!(seconds_of(" 1:30 "), Some(90.0));
        assert_eq!(seconds_of("1:02:03"), Some(3_723.0));
        assert_eq!(seconds_of(""), None);
        assert_eq!(seconds_of("1:2:3:4"), None);
        assert_eq!(seconds_of("soon"), None);
        assert_eq!(seconds_of("-4"), None);
    }

    #[test]
    fn a_part_is_asked_for_only_when_it_is_one() {
        assert!(sections_for(None, None, Some(600.0)).is_empty());
        assert!(sections_for(Some(0.0), Some(600.0), Some(600.0)).is_empty());
        assert_eq!(sections_for(Some(90.0), Some(600.0), Some(600.0)), ["*1:30-inf"]);
        assert_eq!(sections_for(None, Some(165.0), Some(600.0)), ["*0:00-2:45"]);
        assert_eq!(sections_for(Some(90.0), Some(165.0), None), ["*1:30-2:45"]);
    }

    #[test]
    fn a_track_is_told_apart_from_another_of_its_language() {
        let all = [
            ("en-US".to_string(), false),
            ("en".to_string(), true),
            ("ja".to_string(), false),
        ];
        assert_eq!(track_name("ja", &all), "Japanese");
        assert_eq!(track_name("live_chat", &all), "Live chat");
        assert_ne!(track_name("en-US", &all), track_name("en", &all));
    }
}
