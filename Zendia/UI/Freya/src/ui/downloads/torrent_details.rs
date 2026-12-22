// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! What the download details popover shows of a torrent, as control tiles: how far it is and what to do with it; what
//! goes each way, with a slider for each limit; and its files, the people it is shared with, its trackers and its
//! pieces, each behind a tile of its own. While it is open the core asks TorrentServer for what is live.

use crate::ui::core_view::{CoreView, use_core};
use crate::ui::downloads::details_card::{
    CARD_PADDING, CARD_RADIUS, SPEED_LIMITS, SegmentBar, danger_ink, fact, fill_paint, with_current,
};
use crate::ui::downloads::details_popover::DETAILS_POPOVER_WIDTH;
use crate::ui::downloads::icons::download_file_icon;
use crate::ui::downloads::sheet::{SheetHead, counted, drawer_tile, gap, tile_row};
use crate::ui::kit::reveal::Reveal;
use crate::ui::kit::{
    ControlTile, DiscTone, FillSlider, GlassPanel, Icon, IconButton, IconSize, PickRow, RoundAction, Tile, use_vivid,
};
use crate::ui::theme::{ResolvedTheme, ThemeRole, use_theme};
use freya::animation::*;
use freya::engine::prelude::Rect as SkRect;
use freya::prelude::*;
use std::time::Duration;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::torrents::{TorrentInfo, pieces_from_hex};
use zendia_browser_core::downloads::{can_retry, format_bytes, format_speed, format_time_left, has_file};
use zendia_browser_core::model::{Download, DownloadKind, DownloadStatus};
use zendia_download_protocol::torrent::{TorrentDetails, TorrentPeer, TorrentPhase, TorrentTracker};

/// Lets a host (the gallery) choose what the card opens on: `overview`, `files`, `peers`, `trackers` or `pieces`.
#[derive(Clone, Copy, PartialEq)]
pub struct TorrentDetailsTabHint(pub State<&'static str>);

/// What the sending slider rests on, below no limit at all.
const SEND_LIMITS: [u64; 7] = [50_000, 100_000, 250_000, 500_000, 1_000_000, 2_000_000, 5_000_000];

/// The width there is inside a drawer.
const DRAWER_WIDTH: f32 = DETAILS_POPOVER_WIDTH - 2.0 * CARD_PADDING - 24.0;
const LINE_HEIGHT: f32 = 42.0;
/// How many rows a drawer shows before they scroll.
const LINES: f32 = 5.5;

fn duration_text(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs} s"),
        60..3_600 => format!("{} min", secs / 60),
        _ => format!("{} h {} min", secs / 3_600, (secs % 3_600) / 60),
    }
}

/// Everything asked for is here.
fn has_all(dl: &Download) -> bool {
    dl.total_bytes
        .is_some_and(|total| total > 0 && dl.bytes_received >= total)
}

/// What the torrent is doing, in a few words, and the colour that says it.
fn state_words(dl: &Download, info: &TorrentInfo) -> (String, DiscTone) {
    let people = |count: u32| counted(count as usize, "person", "people");
    match (&dl.status, info.phase) {
        (DownloadStatus::Cancelled, _) => ("Canceled".to_string(), DiscTone::Off),
        (DownloadStatus::Failed { .. }, _) | (_, TorrentPhase::Error) => {
            ("Stopped by a problem".to_string(), DiscTone::Danger)
        }
        (_, TorrentPhase::Finished) => (
            info.stopped_reason
                .clone()
                .unwrap_or_else(|| "Finished, no longer shared".to_string()),
            DiscTone::On,
        ),
        (DownloadStatus::Paused, _) | (_, TorrentPhase::Paused) if has_all(dl) => {
            ("Finished, sharing is paused".to_string(), DiscTone::Busy)
        }
        (DownloadStatus::Paused, _) | (_, TorrentPhase::Paused) => ("Paused".to_string(), DiscTone::Busy),
        (_, TorrentPhase::FetchingMetadata) => ("Asking other people for its file list".to_string(), DiscTone::On),
        (_, TorrentPhase::Checking) => ("Checking what is already here".to_string(), DiscTone::On),
        (_, TorrentPhase::Downloading) if info.peers_connected == 0 => {
            ("Looking for people who have it".to_string(), DiscTone::On)
        }
        (_, TorrentPhase::Downloading) => (
            format!("Downloading from {}", people(info.peers_connected)),
            DiscTone::On,
        ),
        (_, TorrentPhase::Seeding) => (
            format!("Finished, shared for {}", duration_text(info.seeding_secs)),
            DiscTone::On,
        ),
    }
}

/// The tile whose drawer is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Drawer {
    Files,
    Peers,
    Trackers,
    Pieces,
}

fn drawer_named(name: Option<&str>) -> Option<Drawer> {
    match name? {
        "files" => Some(Drawer::Files),
        "peers" => Some(Drawer::Peers),
        "trackers" => Some(Drawer::Trackers),
        "pieces" => Some(Drawer::Pieces),
        _ => None,
    }
}

/// The torrent card. `on_close` closes the popover.
#[derive(Clone, PartialEq)]
pub struct TorrentDetailsCard {
    pub download: Download,
    pub max_height: f32,
    pub on_close: EventHandler<()>,
}

impl Component for TorrentDetailsCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let id = self.download.id;
        // Live details while the card is shown, and not after.
        use_hook({
            let core = core.clone();
            move || core.invoke_or_log(Command::DownloadTorrentWatch { download_id: Some(id) })
        });
        use_drop({
            let core = core.clone();
            move || {
                core.invoke_or_log(Command::DownloadTorrentWatch { download_id: None });
            }
        });
        let details = core
            .model()
            .read()
            .torrent_details
            .as_ref()
            .filter(|view| view.download_id == id.0)
            .map(|view| view.details.clone())
            .unwrap_or_default();
        let Some(info) = self.download.torrent.clone() else {
            return rect().into_element();
        };
        GlassPanel::new()
            .width(Size::px(DETAILS_POPOVER_WIDTH))
            .padding(Gaps::new_all(0.0))
            .spacing(0.0)
            .corner_radius(CARD_RADIUS)
            .child(
                ScrollView::new()
                    .width(Size::fill())
                    .height(Size::auto())
                    .max_height(Size::px(self.max_height))
                    .child(TorrentTiles {
                        download: self.download.clone(),
                        info,
                        details,
                        on_close: self.on_close.clone(),
                    }),
            )
            .into_element()
    }
}

/// The tiles, inside the card's glass (so their colours are the glass's ink).
#[derive(Clone, PartialEq)]
struct TorrentTiles {
    download: Download,
    info: TorrentInfo,
    details: TorrentDetails,
    on_close: EventHandler<()>,
}

impl Component for TorrentTiles {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let hint = try_consume_context::<TorrentDetailsTabHint>().map(|hint| *hint.0.read());
        let mut drawer = use_state(move || drawer_named(hint));
        let mut applied_hint = use_state(move || hint);
        if *applied_hint.peek() != hint {
            applied_hint.set(hint);
            drawer.set(drawer_named(hint));
        }
        let (dl, info, details) = (&self.download, &self.info, &self.details);

        let open = *drawer.read();
        // What each row's drawer shows while it closes.
        let mut last = use_state(|| (Drawer::Files, Drawer::Trackers));
        match open {
            Some(open @ (Drawer::Files | Drawer::Peers)) if last.peek().0 != open => {
                let below = last.peek().1;
                last.set((open, below));
            }
            Some(open @ (Drawer::Trackers | Drawer::Pieces)) if last.peek().1 != open => {
                let above = last.peek().0;
                last.set((above, open));
            }
            _ => {}
        }
        let (above, below) = *last.peek();
        let door = move |which: Drawer, icon: &'static str, title: &'static str, value: String| {
            ControlTile::new(icon, title, value)
                .opens(open == Some(which))
                .on_press(move |()| {
                    let next = (*drawer.peek() != Some(which)).then_some(which);
                    drawer.set(next);
                })
        };

        let wanted = info.files.iter().filter(|file| file.wanted).count();
        let files = if wanted == info.files.len() {
            counted(wanted, "file", "files")
        } else {
            format!("{wanted} of {} wanted", info.files.len())
        };
        let trackers = match info.trackers.len() {
            0 => "None".to_string(),
            count => counted(count, "tracker", "trackers"),
        };
        let piece_count = details.piece_count.max(info.piece_count);
        let have = pieces_from_hex(&details.pieces_hex, piece_count);
        let here = have.iter().filter(|here| **here).count();
        let pieces = if piece_count == 0 {
            "Not known yet".to_string()
        } else if details.piece_count == 0 {
            // Which are here comes a moment after the card opens.
            format!("{piece_count} in all")
        } else {
            format!("{here} of {piece_count}")
        };

        let first = tile_row()
            .child(door(Drawer::Files, "file", "Files", files))
            .child(door(
                Drawer::Peers,
                "peers",
                "People",
                format!("{} connected", info.peers_connected),
            ));
        let second = tile_row()
            .child(door(Drawer::Trackers, "tracker", "Trackers", trackers))
            .child(door(Drawer::Pieces, "pieces", "Pieces", pieces));
        let upper: Element = match above {
            Drawer::Peers => PeersDrawer {
                peers: details.peers.clone(),
                known: info.peers_known,
            }
            .into_element(),
            _ => FilesDrawer {
                download: dl.clone(),
                info: info.clone(),
            }
            .into_element(),
        };
        let lower: Element = match below {
            Drawer::Pieces => PiecesDrawer {
                download: dl.clone(),
                info: info.clone(),
                have,
            }
            .into_element(),
            _ => TrackersDrawer {
                known: info.trackers.clone(),
                live: details.trackers.clone(),
                private: info.private,
            }
            .into_element(),
        };

        rect()
            .width(Size::fill())
            .padding(Gaps::new_all(CARD_PADDING))
            .child(HeroTile {
                download: dl.clone(),
                info: info.clone(),
                on_close: self.on_close.clone(),
            })
            .child(gap())
            .child(traffic(&core, dl, info))
            .child(gap())
            .child(first)
            .child(
                Reveal::new(matches!(open, Some(Drawer::Files | Drawer::Peers)))
                    .key("above")
                    .child(drawer_tile(upper)),
            )
            .child(gap())
            .child(second)
            .child(
                Reveal::new(matches!(open, Some(Drawer::Trackers | Drawer::Pieces)))
                    .key("below")
                    .child(drawer_tile(lower)),
            )
    }
}

/// What goes each way, beside a slider for each limit that still matters.
fn traffic(core: &CoreView, dl: &Download, info: &TorrentInfo) -> Rect {
    let download_id = dl.id;
    let (down, up, ratio) = (info.download_limit_bps, info.upload_limit_bps, info.ratio_limit_milli);
    let slider = |icon: &'static str, title: &'static str, steps: &[u64], receives: bool| {
        let current = if receives { down } else { up };
        let (limits, at) = match current {
            Some(current) => with_current(steps, u64::from(current)),
            None => (steps.to_vec(), steps.len()),
        };
        let mut settings: Vec<String> = limits.iter().map(|limit| format_speed(*limit)).collect();
        settings.push("No limit".to_string());
        let core = core.clone();
        FillSlider::new(icon, title, settings, at, move |index: usize| {
            let limit = limits.get(index).map(|limit| u32::try_from(*limit).unwrap_or(u32::MAX));
            let (download_bps, upload_bps) = if receives { (limit, up) } else { (down, limit) };
            core.invoke_or_log(Command::DownloadTorrentSetLimits {
                download_id,
                download_bps,
                upload_bps,
                ratio_limit_milli: ratio,
            });
        })
    };
    tile_row()
        .child(TrafficTile {
            receiving: (!has_all(dl)).then(|| dl.speed_bytes_per_sec.unwrap_or(0)),
            sending: info.upload_bps,
            sent: info.uploaded_bytes,
            ratio: info.ratio(),
        })
        .maybe_child((!has_all(dl)).then(|| slider("downloads", "Receive limit", &SPEED_LIMITS, true)))
        .child(slider("upload", "Send limit", &SEND_LIMITS, false))
}

#[derive(Clone, PartialEq)]
struct TrafficTile {
    /// Nothing more comes in once all of it is here.
    receiving: Option<u64>,
    sending: u64,
    sent: u64,
    ratio: f32,
}

impl Component for TrafficTile {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let (text, muted) = (theme.color(ThemeRole::Text), theme.color(ThemeRole::TextMuted));
        let amount = |name: &'static str, words: String, size: f32| {
            let (big, unit) = words.split_once(' ').unwrap_or((words.as_str(), ""));
            rect()
                .child(
                    label()
                        .text(name)
                        .font_size(12.0)
                        .font_weight(FontWeight::MEDIUM)
                        .color(muted),
                )
                .child(
                    rect()
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::End)
                        .spacing(4.0)
                        .child(
                            label()
                                .text(big.to_string())
                                .font_size(size)
                                .font_weight(FontWeight::BOLD)
                                .color(text),
                        )
                        .child(
                            rect().padding(Gaps::new(0.0, 0.0, size * 0.14, 0.0)).child(
                                label()
                                    .text(unit.to_string())
                                    .font_size(12.0)
                                    .font_weight(FontWeight::SEMI_BOLD)
                                    .color(muted),
                            ),
                        ),
                )
        };
        let ratio = format!("{:.2}", self.ratio);
        let (first, second) = match self.receiving {
            Some(receiving) => (
                rect()
                    .spacing(3.0)
                    .child(amount("Receiving", format_speed(receiving), 22.0))
                    .child(amount("Sending", format_speed(self.sending), 22.0)),
                label()
                    .width(Size::fill())
                    .text(format!("{} sent · ratio {ratio}", format_bytes(self.sent)))
                    .font_size(11.0)
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis)
                    .color(muted)
                    .into_element(),
            ),
            None => (
                amount("Sending", format_speed(self.sending), 28.0),
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .child(amount("Sent so far", format_bytes(self.sent), 20.0).width(Size::flex(1.0)))
                    .child(amount("Ratio", ratio, 20.0).width(Size::flex(1.0)))
                    .into_element(),
            ),
        };
        Tile::new()
            .width(Size::flex(1.0))
            .height(Size::px(148.0))
            .padding(Gaps::new(11.0, 12.0, 11.0, 14.0))
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::fill())
                    .main_align(Alignment::SpaceBetween)
                    .child(first)
                    .child(second),
            )
    }
}

/// What is being downloaded, how far it is, and what to do with it.
#[derive(Clone, PartialEq)]
struct HeroTile {
    download: Download,
    info: TorrentInfo,
    on_close: EventHandler<()>,
}

impl Component for HeroTile {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let vivid = use_vivid();
        let (dl, info) = (&self.download, &self.info);
        let (state, tone) = state_words(dl, info);
        let paused = dl.status == DownloadStatus::Paused || info.phase == TorrentPhase::Paused;
        let whole = has_all(dl);
        let moving = !paused
            && !whole
            && matches!(
                info.phase,
                TorrentPhase::Downloading | TorrentPhase::Checking | TorrentPhase::FetchingMetadata
            )
            && matches!(dl.status, DownloadStatus::InProgress | DownloadStatus::Probing);
        let pulse = use_animation_with_dependencies(&moving, move |conf, moving| {
            if *moving {
                conf.on_creation(OnCreation::Run);
                conf.on_change(OnChange::Rerun);
                conf.on_finish(OnFinish::restart());
            } else {
                conf.on_creation(OnCreation::Finish);
                conf.on_change(OnChange::Finish);
            }
            AnimNum::new(0.0, 1.0).duration(Duration::from_millis(1400))
        });
        let phase = pulse.get().value().clamp(0.0, 1.0);

        let total = dl.total_bytes.filter(|total| *total > 0);
        let bar = SegmentBar {
            segments: Vec::new(),
            received: dl.bytes_received,
            total,
            endless: false,
            whole,
            fill: match tone {
                DiscTone::Busy => vivid.busy,
                DiscTone::Danger => vivid.danger,
                DiscTone::Off => theme.rgba(ThemeRole::TextMuted),
                _ => vivid.on,
            },
            track: theme.rgba(ThemeRole::Text).with_alpha(0.14),
            moving,
        };
        let canvas = RenderCallback::new(move |ctx| {
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                bar.paint(canvas, ctx.size.width, ctx.size.height, phase);
            }
        });
        let (here, far) = match total {
            Some(total) if whole => (format_bytes(total), String::new()),
            Some(total) => {
                let percent = (dl.bytes_received as f64 / total as f64 * 100.0).clamp(0.0, 100.0);
                let left = dl
                    .speed_bytes_per_sec
                    .filter(|speed| moving && *speed > 0)
                    .and_then(|speed| format_time_left(dl.bytes_received, total, speed));
                (
                    format!("{} of {}", format_bytes(dl.bytes_received), format_bytes(total)),
                    match left {
                        Some(left) => format!("{percent:.0}% · {left} left"),
                        None => format!("{percent:.0}%"),
                    },
                )
            }
            None => ("Size not known yet".to_string(), String::new()),
        };
        let trouble = match &dl.status {
            DownloadStatus::Failed { reason } => Some(reason.clone()),
            _ => None,
        };

        Tile::new()
            .padding(Gaps::new(10.0, 10.0, 12.0, 10.0))
            .spacing(10.0)
            .child(SheetHead::new("torrent", dl.filename.clone(), state, self.on_close.clone()).tone(tone))
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(0.0, 4.0, 2.0, 4.0))
                    .spacing(6.0)
                    .child(
                        rect()
                            .width(Size::fill())
                            .height(Size::px(10.0))
                            .background(Fill::Callback(canvas)),
                    )
                    .child(
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .main_align(Alignment::SpaceBetween)
                            .child(
                                label()
                                    .text(here)
                                    .font_size(12.0)
                                    .font_weight(FontWeight::SEMI_BOLD)
                                    .color(theme.color(ThemeRole::Text)),
                            )
                            .child(
                                label()
                                    .text(far)
                                    .font_size(12.0)
                                    .color(theme.color(ThemeRole::TextMuted)),
                            ),
                    ),
            )
            .maybe_child(trouble.map(|reason| {
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .spacing(7.0)
                    .padding(Gaps::new(0.0, 4.0, 0.0, 4.0))
                    .child(
                        Icon::new("warning")
                            .size(IconSize::Regular)
                            .color(danger_ink(&theme, &vivid)),
                    )
                    .child(
                        label()
                            .width(Size::flex(1.0))
                            .text(reason)
                            .font_size(12.0)
                            .max_lines(3)
                            .text_overflow(TextOverflow::Ellipsis)
                            .color(theme.color(ThemeRole::Text)),
                    )
            }))
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::center())
                    .children(actions(dl, info, &core)),
            )
    }
}

/// What can be done now, with the one to reach for in the middle.
fn actions(dl: &Download, info: &TorrentInfo, core: &CoreView) -> Vec<Element> {
    let download_id = dl.id;
    let action = |icon: &'static str, label: &'static str, command: Command| {
        let core = core.clone();
        RoundAction::new(icon, label, move |()| {
            core.invoke_or_log(command.clone());
        })
        .key(label)
    };
    let paused = dl.status == DownloadStatus::Paused || info.phase == TorrentPhase::Paused;
    let check = action(
        "file-check",
        "Check pieces",
        Command::DownloadTorrentRecheck { download_id },
    )
    .plays();
    let folder = action(
        "folder",
        "Show in folder",
        Command::DownloadShowInFolder { download_id },
    );
    let ask = action(
        "tracker",
        "Ask trackers",
        Command::DownloadTorrentAnnounce { download_id },
    )
    .plays();
    let main = if can_retry(dl) {
        Some(action("retry", "Try again", Command::DownloadRetry { download_id }))
    } else if info.phase == TorrentPhase::Finished {
        // Its sharing limit stopped it, and would again.
        None
    } else if paused {
        Some(action("play", "Resume", Command::DownloadResume { download_id }))
    } else {
        Some(action("pause", "Pause", Command::DownloadPause { download_id }))
    };
    let mut all = vec![check.into_element()];
    match main {
        Some(main) => {
            all.push(main.primary(true).into_element());
            all.push(ask.into_element());
            if has_file(dl) {
                all.push(folder.into_element());
            }
        }
        None if has_file(dl) => all.push(folder.primary(true).into_element()),
        None => {}
    }
    all
}

/// A row of a drawer: a name over what is known of it, and something at its right.
fn line(theme: &ResolvedTheme, name: String, about: String, right: String, strong: bool) -> Rect {
    let muted = theme.color(ThemeRole::TextMuted);
    let words = |text: String, size: f32, colour: Color| {
        label()
            .width(Size::fill())
            .text(text)
            .font_size(size)
            .max_lines(1)
            .text_overflow(TextOverflow::Ellipsis)
            .color(colour)
    };
    rect()
        .width(Size::fill())
        .height(Size::px(LINE_HEIGHT))
        // Clear of the scrollbar.
        .padding(Gaps::new(0.0, 12.0, 0.0, 4.0))
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .cross_align(Alignment::center())
        .spacing(10.0)
        .child(
            rect()
                .width(Size::flex(1.0))
                .spacing(1.0)
                .child(words(
                    name,
                    13.0,
                    if strong { theme.color(ThemeRole::Text) } else { muted },
                ))
                .maybe_child((!about.is_empty()).then(|| words(about, 11.0, muted))),
        )
        .child(label().text(right).font_size(12.0).color(muted))
}

/// Something said under a drawer's rows, in line with their names.
fn under_rows(words: impl IntoElement) -> Rect {
    rect()
        .width(Size::fill())
        .padding(Gaps::new(2.0, 8.0, 0.0, 4.0))
        .child(words)
}

/// What a drawer says when it has nothing to list.
fn nothing(theme: &ResolvedTheme, words: &'static str) -> Element {
    label()
        .width(Size::fill())
        .text(words)
        .font_size(12.0)
        .color(theme.color(ThemeRole::TextMuted))
        .into_element()
}

fn list_height(count: usize) -> Size {
    Size::px((count as f32 * LINE_HEIGHT).clamp(LINE_HEIGHT, LINES * LINE_HEIGHT))
}

/// The torrent's files, ticked when they are wanted.
#[derive(Clone, PartialEq)]
struct FilesDrawer {
    download: Download,
    info: TorrentInfo,
}

impl Component for FilesDrawer {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let core = use_core();
        let download_id = self.download.id;
        let files = self.info.files.clone();
        if files.is_empty() {
            return nothing(&theme, "The file list isn't here yet.");
        }
        let count = files.len();
        let wanted: Vec<usize> = (0..count).filter(|index| files[*index].wanted).collect();
        let last_one = wanted.len() == 1 && count > 1;
        let folder = self
            .download
            .target_path
            .clone()
            .or_else(|| self.download.target_folder.clone());
        let (text, muted) = (theme.color(ThemeRole::Text), theme.color(ThemeRole::TextMuted));
        rect()
            .width(Size::fill())
            .spacing(6.0)
            .child(
                VirtualScrollView::new_with_data(
                    files,
                    move |VirtualItem { index, .. }: VirtualItem,
                          files: &Vec<zendia_browser_core::downloads::torrents::TorrentFileRow>| {
                        let Some(file) = files.get(index) else {
                            return rect().into_element();
                        };
                        let (inside, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
                        let percent = if file.length == 0 {
                            100.0
                        } else {
                            (file.have as f64 / file.length as f64 * 100.0).min(100.0)
                        };
                        let size = format_bytes(file.length);
                        let about = match (file.wanted, percent >= 100.0) {
                            (_, true) => format!("{size} · here"),
                            (true, false) => format!("{percent:.0}% of {size}"),
                            (false, false) => format!("{size} · left out"),
                        };
                        let (core, mut wanted, is_wanted) = (core.clone(), wanted.clone(), file.wanted);
                        let ink = if is_wanted { text } else { muted };
                        rect()
                            .key(index)
                            .width(Size::fill())
                            .height(Size::px(LINE_HEIGHT))
                            .padding(Gaps::new(0.0, 10.0, 0.0, 0.0))
                            .child(
                                PickRow::new(name.to_string(), is_wanted, move |()| {
                                    if is_wanted {
                                        wanted.retain(|other| *other != index);
                                    } else {
                                        wanted.push(index);
                                        wanted.sort_unstable();
                                    }
                                    // A torrent of nothing isn't one.
                                    if !wanted.is_empty() {
                                        core.invoke_or_log(Command::DownloadTorrentSetFiles {
                                            download_id,
                                            files: wanted.clone(),
                                        });
                                    }
                                })
                                .height(LINE_HEIGHT - 2.0)
                                .child(
                                    Icon::new(download_file_icon(name, DownloadKind::Http).0)
                                        .size(IconSize::Regular)
                                        .color(ink),
                                )
                                .child(
                                    rect()
                                        .width(Size::flex(1.0))
                                        .spacing(1.0)
                                        .child(
                                            label()
                                                .width(Size::fill())
                                                .text(name.to_string())
                                                .font_size(13.0)
                                                .max_lines(1)
                                                .text_overflow(TextOverflow::Ellipsis)
                                                .color(ink),
                                        )
                                        .maybe_child((!inside.is_empty()).then(|| {
                                            label()
                                                .width(Size::fill())
                                                .text(inside.to_string())
                                                .font_size(11.0)
                                                .max_lines(1)
                                                .text_overflow(TextOverflow::Ellipsis)
                                                .color(muted)
                                        })),
                                )
                                .child(label().text(about).font_size(12.0).color(muted)),
                            )
                            .into_element()
                    },
                )
                .length(count)
                .item_size(LINE_HEIGHT)
                .width(Size::fill())
                .height(list_height(count)),
            )
            .maybe_child(last_one.then(|| under_rows(nothing(&theme, "At least one file stays ticked."))))
            .maybe_child(folder.map(|folder| under_rows(fact(&theme, "Folder", folder))))
            .into_element()
    }
}

/// What a peer's flags say: how it is reached, and who called whom.
fn flag_words(flags: &str) -> Vec<&'static str> {
    flags
        .chars()
        .filter_map(|flag| match flag {
            'u' => Some("uTP"),
            't' => Some("TCP"),
            'i' => Some("came to you"),
            'o' => Some("found by you"),
            _ => None,
        })
        .collect()
}

/// The people it is shared with right now.
#[derive(Clone, PartialEq)]
struct PeersDrawer {
    peers: Vec<TorrentPeer>,
    known: u32,
}

impl Component for PeersDrawer {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        if self.peers.is_empty() {
            return nothing(&theme, "Nobody is connected yet.");
        }
        let count = self.peers.len();
        rect()
            .width(Size::fill())
            .spacing(6.0)
            .child(
                VirtualScrollView::new_with_data(self.peers.clone(), {
                    let theme = theme.clone();
                    move |VirtualItem { index, .. }: VirtualItem, peers: &Vec<TorrentPeer>| {
                        let Some(peer) = peers.get(index) else {
                            return rect().into_element();
                        };
                        let live = peer.state == "live";
                        let mut about = vec![match (&peer.client, live) {
                            (Some(client), true) => client.clone(),
                            (None, true) => "Connected".to_string(),
                            (_, false) => peer.state.clone(),
                        }];
                        about.extend(flag_words(&peer.flags).into_iter().map(str::to_string));
                        let moved = format!(
                            "↓ {}   ↑ {}",
                            format_bytes(peer.downloaded_bytes),
                            format_bytes(peer.uploaded_bytes)
                        );
                        line(&theme, peer.address.clone(), about.join(" · "), moved, live)
                            .key(peer.address.clone())
                            .into_element()
                    }
                })
                .length(count)
                .item_size(LINE_HEIGHT)
                .width(Size::fill())
                .height(list_height(count)),
            )
            .maybe_child(
                (self.known as usize > count)
                    .then(|| under_rows(fact(&theme, "Known", format!("{} people in all", self.known)))),
            )
            .into_element()
    }
}

/// The servers asked for people who have it.
#[derive(Clone, PartialEq)]
struct TrackersDrawer {
    known: Vec<String>,
    live: Vec<TorrentTracker>,
    private: bool,
}

impl Component for TrackersDrawer {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let rows: Vec<(String, String)> = if self.live.is_empty() {
            self.known.iter().map(|url| (url.clone(), String::new())).collect()
        } else {
            self.live
                .iter()
                .map(|tracker| (tracker.url.clone(), tracker.status.clone()))
                .collect()
        };
        if rows.is_empty() {
            return nothing(
                &theme,
                if self.private {
                    "This private torrent lists no trackers."
                } else {
                    "None. People are found through the network itself."
                },
            );
        }
        let count = rows.len();
        VirtualScrollView::new_with_data(rows, {
            let theme = theme.clone();
            move |VirtualItem { index, .. }: VirtualItem, rows: &Vec<(String, String)>| {
                let (url, status) = rows.get(index).cloned().unwrap_or_default();
                // One that isn't asked is set back; one nothing is known of yet is not.
                let strong = !status.starts_with("Skipped");
                let about = if status == "Used" { "In use".to_string() } else { status };
                line(&theme, url, about, String::new(), strong)
                    .key(index)
                    .into_element()
            }
        })
        .length(count)
        .item_size(LINE_HEIGHT)
        .width(Size::fill())
        .height(list_height(count))
        .into_element()
    }
}

/// How the pieces are drawn in `width`, no taller than `height`: a square's step, and how many pieces each stands for.
fn piece_grid(count: usize, width: f32, height: f32) -> (f32, usize) {
    let fits = |step: f32| ((width + 1.0) / step).floor() as usize * ((height + 1.0) / step).floor() as usize;
    let steps = [10.0, 8.0, 6.0, 5.0];
    for step in steps {
        if fits(step) >= count {
            return (step, 1);
        }
    }
    let least = steps[steps.len() - 1];
    (least, count.div_ceil(fits(least).max(1)))
}

const MAP_HEIGHT: f32 = 130.0;

/// Which pieces are here, as a map that fills.
#[derive(Clone, PartialEq)]
struct PiecesDrawer {
    download: Download,
    info: TorrentInfo,
    have: Vec<bool>,
}

impl Component for PiecesDrawer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let vivid = use_vivid();
        let info = &self.info;
        if self.have.is_empty() {
            return nothing(&theme, "Known once its file list is here.");
        }
        let download_id = self.download.id;
        let (step, each) = piece_grid(self.have.len(), DRAWER_WIDTH, MAP_HEIGHT);
        let per_row = (((DRAWER_WIDTH + 1.0) / step).floor() as usize).max(1);
        let shares: Vec<f32> = self
            .have
            .chunks(each)
            .map(|pieces| pieces.iter().filter(|here| **here).count() as f32 / pieces.len() as f32)
            .collect();
        let rows = shares.len().div_ceil(per_row);
        let (on, off) = (vivid.on, theme.rgba(ThemeRole::Text).with_alpha(0.12));
        let map = RenderCallback::new(move |ctx| {
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                let side = step - 1.5;
                for (index, share) in shares.iter().enumerate() {
                    let square = SkRect::from_xywh(
                        (index % per_row) as f32 * step,
                        (index / per_row) as f32 * step,
                        side,
                        side,
                    );
                    canvas.draw_round_rect(square, side * 0.25, side * 0.25, &fill_paint(off));
                    if *share > 0.0 {
                        let ink = fill_paint(on.with_alpha(share.max(0.25)));
                        canvas.draw_round_rect(square, side * 0.25, side * 0.25, &ink);
                    }
                }
            }
        });
        let magnet = self.download.url.starts_with("magnet:");
        let hash = fact(&theme, "Info hash", info.info_hash.clone()).maybe_child(magnet.then(|| {
            IconButton::new("copy", "Copy the magnet link")
                .size(24.0)
                .icon_size(IconSize::Small)
                .on_press(move |_| {
                    core.invoke_or_log(Command::DownloadCopyLink { download_id });
                })
        }));
        rect()
            .width(Size::fill())
            .spacing(9.0)
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::px(rows as f32 * step - 1.5))
                    .background(Fill::Callback(map)),
            )
            .child(fact(&theme, "Piece size", format_bytes(info.piece_length)))
            .maybe_child((each > 1).then(|| fact(&theme, "Each square", format!("{each} pieces"))))
            .maybe_child((!info.info_hash.is_empty()).then_some(hash))
            .into_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_map_of_pieces_keeps_its_height() {
        for count in [1, 12, 600, 2_000, 9_000, 60_000] {
            let (step, each) = piece_grid(count, DRAWER_WIDTH, MAP_HEIGHT);
            let per_row = ((DRAWER_WIDTH + 1.0) / step).floor() as usize;
            let rows = count.div_ceil(each).div_ceil(per_row);
            assert!(rows as f32 * step <= MAP_HEIGHT + 1.0, "{count} pieces");
        }
        assert_eq!(piece_grid(12, DRAWER_WIDTH, MAP_HEIGHT), (10.0, 1));
    }

    #[test]
    fn a_torrent_says_what_it_is_doing() {
        let info = |phase| TorrentInfo {
            phase,
            peers_connected: 1,
            seeding_secs: 7_260,
            ..TorrentInfo::default()
        };
        let row = |status, have| Download {
            status,
            bytes_received: have,
            total_bytes: Some(100),
            ..Download::default()
        };
        let words = |status, have, phase| state_words(&row(status, have), &info(phase)).0;
        let (running, done, paused) = (
            DownloadStatus::InProgress,
            DownloadStatus::Completed,
            DownloadStatus::Paused,
        );
        assert_eq!(
            words(running, 10, TorrentPhase::Downloading),
            "Downloading from 1 person"
        );
        assert_eq!(
            words(done.clone(), 100, TorrentPhase::Seeding),
            "Finished, shared for 2 h 1 min"
        );
        assert_eq!(words(done, 100, TorrentPhase::Paused), "Finished, sharing is paused");
        // Paused a moment ago; its last report still says it is shared.
        assert_eq!(
            words(paused.clone(), 100, TorrentPhase::Seeding),
            "Finished, sharing is paused"
        );
        assert_eq!(words(paused, 10, TorrentPhase::Downloading), "Paused");
    }
}
