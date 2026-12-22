/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What the Download Details popover shows, as control tiles (`kit::tile`): what is being downloaded with its
//! progress and the few things to do with it; its speed, with sliders for its connections and its speed limit; and
//! the server, the file's checksum and what happened, each behind a tile of its own.

use crate::ui::core_view::{CoreView, use_core};
use crate::ui::downloads::details_popover::{DETAILS_POPOVER_WIDTH, try_use_download_details_state};
use crate::ui::downloads::icons::download_file_icon;
use crate::ui::kit::reveal::Reveal;
use crate::ui::kit::tile::{Plate, plate_color, plate_edge, well_color};
use crate::ui::kit::{
    CapsuleButton, ControlTile, DiscTone, FillSlider, Flag, GlassPanel, Icon, IconButton, IconDisc, IconSize,
    RoundAction, Segment, Segmented, TILE_GAP, TextField, Tile, Vivid, use_vivid,
};
use crate::ui::theme::{Rgba, ThemeRole, use_theme};
use freya::animation::*;
use freya::engine::prelude::{
    Canvas, ClipOp, Color as SkColor, Paint, PaintCap, PaintStyle, PathBuilder, Point as SkPoint, RRect, Rect as SkRect,
};
use freya::prelude::*;
use std::time::Duration;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::{
    can_cancel, can_pause, can_resume, can_retry, can_start_over, can_stop_keep, display_host, format_bytes,
    format_display_url, format_speed, format_time_left, has_file, needs_start_over,
};
use zendia_browser_core::model::{ChecksumAlgorithm, Download, DownloadLogLevel, DownloadSegment, DownloadStatus};

/// The card's corner radius, concentric with the tiles inside it.
pub(super) const CARD_RADIUS: f32 = 30.0;
pub(super) const CARD_PADDING: f32 = 12.0;

/// What the connections slider rests on.
const CONNECTIONS: [u32; 7] = [1, 2, 4, 6, 8, 12, 16];
/// What the speed limit slider rests on, below no limit at all.
pub(super) const SPEED_LIMITS: [u64; 7] = [
    250_000, 500_000, 1_000_000, 2_000_000, 5_000_000, 10_000_000, 25_000_000,
];

const CHECKSUMS: [(ChecksumAlgorithm, f32); 5] = [
    (ChecksumAlgorithm::Sha256, 76.0),
    (ChecksumAlgorithm::Sha512, 76.0),
    (ChecksumAlgorithm::Sha1, 64.0),
    (ChecksumAlgorithm::Md5, 56.0),
    (ChecksumAlgorithm::Crc32, 64.0),
];

/// `settings` with `current` among them: a value chosen elsewhere keeps its place on the slider.
pub(super) fn with_current<T: Ord + Copy>(settings: &[T], current: T) -> (Vec<T>, usize) {
    let mut all = settings.to_vec();
    let index = all.binary_search(&current).unwrap_or_else(|index| {
        all.insert(index, current);
        index
    });
    (all, index)
}

/// The algorithm whose checksums are as long as `hex`.
fn algorithm_for(hex: &str) -> Option<ChecksumAlgorithm> {
    let hex = hex.trim();
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match hex.len() {
        8 => Some(ChecksumAlgorithm::Crc32),
        32 => Some(ChecksumAlgorithm::Md5),
        40 => Some(ChecksumAlgorithm::Sha1),
        64 => Some(ChecksumAlgorithm::Sha256),
        128 => Some(ChecksumAlgorithm::Sha512),
        _ => None,
    }
}

fn is_cancelled(dl: &Download) -> bool {
    match &dl.status {
        DownloadStatus::Cancelled => true,
        // The helper reports a download it was told to drop as a failure with this reason.
        DownloadStatus::Failed { reason } => {
            reason.eq_ignore_ascii_case("cancelled") || reason.eq_ignore_ascii_case("canceled")
        }
        _ => false,
    }
}

/// What the download is doing, in a few words, and the colour that says it.
fn state_words(dl: &Download, now_unix: u64) -> (String, DiscTone) {
    if is_cancelled(dl) {
        return ("Canceled".to_string(), DiscTone::Off);
    }
    match &dl.status {
        DownloadStatus::Queued => ("Waiting its turn".to_string(), DiscTone::Busy),
        DownloadStatus::Probing => ("Connecting".to_string(), DiscTone::On),
        DownloadStatus::InProgress if dl.is_endless => ("Live".to_string(), DiscTone::On),
        DownloadStatus::InProgress => ("Downloading".to_string(), DiscTone::On),
        DownloadStatus::Paused => ("Paused".to_string(), DiscTone::Busy),
        DownloadStatus::Verifying => ("Checking the file".to_string(), DiscTone::On),
        DownloadStatus::WaitingToRetry { retry_at_unix, attempt } => (
            format!(
                "Trying again in {}s (attempt {attempt})",
                retry_at_unix.saturating_sub(now_unix)
            ),
            DiscTone::Busy,
        ),
        DownloadStatus::Completed => ("Finished".to_string(), DiscTone::On),
        DownloadStatus::Damaged { .. } => ("Damaged".to_string(), DiscTone::Danger),
        DownloadStatus::Failed { .. } => ("Failed".to_string(), DiscTone::Danger),
        DownloadStatus::Cancelled => ("Canceled".to_string(), DiscTone::Off),
    }
}

/// How much is here, and how far that is: `("612 MB of 1.2 GB", "51% · 4m 10s left")`.
fn progress_words(dl: &Download) -> (String, String) {
    let received = format_bytes(dl.bytes_received);
    let Some(total) = dl.total_bytes.filter(|total| *total > 0 && !dl.is_endless) else {
        let more = if dl.is_endless { "No set end" } else { "" };
        return (received, more.to_string());
    };
    if dl.status == DownloadStatus::Completed {
        return (format_bytes(total), String::new());
    }
    let percent = (dl.bytes_received as f64 / total as f64 * 100.0).clamp(0.0, 100.0);
    let mut far = format!("{percent:.0}%");
    if dl.status == DownloadStatus::InProgress
        && let Some(speed) = dl.speed_bytes_per_sec.filter(|speed| *speed > 0)
        && let Some(left) = format_time_left(dl.bytes_received, total, speed)
    {
        far = format!("{far} · {left} left");
    }
    (format!("{received} of {}", format_bytes(total)), far)
}

/// How long ago something was, in its largest unit.
fn format_age(now_unix: u64, then_unix: u64) -> String {
    let passed = now_unix.saturating_sub(then_unix);
    if then_unix == 0 || passed < 5 {
        return "Just now".to_string();
    }
    match passed {
        0..60 => format!("{passed}s ago"),
        60..3_600 => format!("{} min ago", passed / 60),
        3_600..86_400 => format!("{} h ago", passed / 3_600),
        86_400..172_800 => "1 day ago".to_string(),
        _ => format!("{} days ago", passed / 86_400),
    }
}

fn abbreviate_hex(hex: &str) -> String {
    let hex = hex.trim();
    if hex.len() <= 20 || !hex.is_ascii() {
        hex.to_string()
    } else {
        format!("{}…{}", &hex[..10], &hex[hex.len() - 8..])
    }
}

/// The tile whose drawer is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Drawer {
    Server,
    Check,
    Activity,
}

/// The details popover's card.
#[derive(Clone, PartialEq)]
pub struct DownloadDetailsCard {
    pub download: Download,
    pub now_unix: u64,
    pub max_height: f32,
}

impl Component for DownloadDetailsCard {
    fn render(&self) -> impl IntoElement {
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
                    .child(DetailsTiles {
                        download: self.download.clone(),
                        now_unix: self.now_unix,
                    }),
            )
    }
}

/// The tiles, inside the card's glass (so their colours are the glass's ink).
#[derive(Clone, PartialEq)]
struct DetailsTiles {
    download: Download,
    now_unix: u64,
}

impl Component for DetailsTiles {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let dl = &self.download;
        let download_id = dl.id;
        let mut drawer = use_state(|| None::<Drawer>);
        // What the drawer shows while it closes.
        let mut last_drawer = use_state(|| Drawer::Server);
        let mut shown_id = use_state(|| download_id);
        if *shown_id.peek() != download_id {
            shown_id.set(download_id);
            drawer.set(None);
        }

        let finished = matches!(dl.status, DownloadStatus::Completed | DownloadStatus::Damaged { .. });
        let mut speed_row = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .spacing(TILE_GAP)
            .child(SpeedTile {
                download: dl.clone(),
                finished,
            });
        if !finished {
            let (counts, at) = with_current(&CONNECTIONS, dl.connections_requested.max(1));
            let slider_core = core.clone();
            let choices = counts.clone();
            speed_row = speed_row.child(
                FillSlider::new(
                    "connections",
                    "Connections",
                    counts.iter().map(u32::to_string).collect(),
                    at,
                    move |index: usize| {
                        slider_core.invoke_or_log(Command::DownloadSetConnections {
                            download_id,
                            connections: choices[index],
                        });
                    },
                )
                // One stream is all such a server gives.
                .disabled(dl.is_endless || dl.accepts_ranges == Some(false)),
            );
            let (mut limits, mut at) =
                with_current(&SPEED_LIMITS, dl.speed_limit_bytes_per_sec.unwrap_or(SPEED_LIMITS[0]));
            if dl.speed_limit_bytes_per_sec.is_none() {
                limits = SPEED_LIMITS.to_vec();
                at = limits.len();
            }
            let mut settings: Vec<String> = limits.iter().map(|limit| format_speed(*limit)).collect();
            settings.push("No limit".to_string());
            let slider_core = core.clone();
            speed_row = speed_row.child(FillSlider::new(
                "speed-limit",
                "Speed limit",
                settings,
                at,
                move |index: usize| {
                    slider_core.invoke_or_log(Command::DownloadSetSpeedLimit {
                        download_id,
                        bytes_per_sec: limits.get(index).copied(),
                    });
                },
            ));
        }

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
        let host = display_host(dl.final_url.as_deref().unwrap_or(&dl.url));
        let (check, check_tone) = match dl
            .checksum
            .as_ref()
            .map(|sum| (sum.verified, sum.computed_hex.is_some()))
        {
            Some((Some(true), _)) => ("Matches", DiscTone::On),
            Some((Some(false), _)) => ("Doesn't match", DiscTone::Danger),
            Some((None, true)) => ("Worked out", DiscTone::Off),
            _ if dl.status == DownloadStatus::Verifying => ("Checking", DiscTone::Off),
            _ => ("Not checked", DiscTone::Off),
        };
        let latest = dl.log_entries.last();
        let activity = match latest {
            Some(entry) => format_age(self.now_unix, entry.timestamp_unix),
            None => "Nothing yet".to_string(),
        };
        let doors = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .spacing(TILE_GAP)
            .child(
                ControlTile::new("globe", "Server", host)
                    .stacked()
                    .opens(open == Some(Drawer::Server))
                    .on_press(move |()| toggle(Drawer::Server)),
            )
            .child(
                ControlTile::new("file-check", "File check", check)
                    .stacked()
                    .tone(check_tone)
                    .opens(open == Some(Drawer::Check))
                    .on_press(move |()| toggle(Drawer::Check)),
            )
            .child(
                ControlTile::new("activity-log", "Activity", activity)
                    .stacked()
                    .opens(open == Some(Drawer::Activity))
                    .on_press(move |()| toggle(Drawer::Activity)),
            );
        let inside: Element = match open.unwrap_or(*last_drawer.peek()) {
            Drawer::Server => ServerDrawer { download: dl.clone() }.into_element(),
            Drawer::Check => CheckDrawer {
                download: dl.clone(),
                key: DiffKey::from(&("check", download_id.0)),
            }
            .into_element(),
            Drawer::Activity => ActivityDrawer {
                download: dl.clone(),
                now_unix: self.now_unix,
            }
            .into_element(),
        };

        rect()
            .width(Size::fill())
            .padding(Gaps::new_all(CARD_PADDING))
            .child(HeroTile {
                download: dl.clone(),
                now_unix: self.now_unix,
            })
            .child(rect().height(Size::px(TILE_GAP)))
            .child(speed_row)
            .child(rect().height(Size::px(TILE_GAP)))
            .child(doors)
            .child(
                Reveal::new(open.is_some()).child(
                    rect()
                        .width(Size::fill())
                        .padding(Gaps::new(TILE_GAP, 0.0, 0.0, 0.0))
                        .child(Tile::new().spacing(9.0).child(inside)),
                ),
            )
    }
}

/// What is being downloaded, how far it is, and what to do with it.
#[derive(Clone, PartialEq)]
struct HeroTile {
    download: Download,
    now_unix: u64,
}

impl Component for HeroTile {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let vivid = use_vivid();
        let details = try_use_download_details_state();
        let dl = &self.download;
        let moving = matches!(
            dl.status,
            DownloadStatus::InProgress | DownloadStatus::Probing | DownloadStatus::Verifying
        );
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

        let (state, tone) = state_words(dl, self.now_unix);
        let trouble = match &dl.status {
            DownloadStatus::Damaged { reason } | DownloadStatus::Failed { reason } if !is_cancelled(dl) => {
                Some(reason.clone())
            }
            _ => None,
        };
        let (icon, _) = download_file_icon(&dl.filename, dl.kind);
        let close_core = core.clone();
        let header = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(12.0)
            .child(IconDisc::new(icon).size(46.0).icon_size(IconSize::Large).tone(tone))
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .spacing(2.0)
                    .child(
                        label()
                            .width(Size::fill())
                            .text(dl.filename.clone())
                            .font_size(15.0)
                            .font_weight(FontWeight::BOLD)
                            .max_lines(2)
                            .text_overflow(TextOverflow::Ellipsis)
                            .color(theme.color(ThemeRole::Text)),
                    )
                    .child(
                        label()
                            .width(Size::fill())
                            .text(state)
                            .font_size(12.0)
                            .font_weight(FontWeight::MEDIUM)
                            .max_lines(1)
                            .color(theme.color(ThemeRole::TextMuted)),
                    ),
            )
            .child(
                IconButton::new("close", "Close details")
                    .size(28.0)
                    .icon_size(IconSize::Regular)
                    .on_press(move |_| {
                        if let Some(details) = details {
                            details.close();
                        }
                        close_core.invoke_or_log(Command::DownloadCloseDetails);
                    }),
            );

        let bar = SegmentBar {
            segments: dl.segments.clone(),
            received: dl.bytes_received,
            total: dl.total_bytes.filter(|total| *total > 0 && !dl.is_endless),
            endless: dl.is_endless,
            whole: dl.status == DownloadStatus::Completed,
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
        let (here, far) = progress_words(dl);
        let progress = rect()
            .width(Size::fill())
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
            );

        Tile::new()
            .padding(Gaps::new(14.0, 14.0, 12.0, 14.0))
            .spacing(12.0)
            .child(header)
            .child(progress)
            .maybe_child(trouble.map(|reason| {
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .spacing(7.0)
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
                    .children(actions(dl, &core)),
            )
    }
}

/// Danger as an icon's colour on glass: the vivid fill on the dark side, deepened enough to read on the light one.
pub(super) fn danger_ink(theme: &crate::ui::theme::ResolvedTheme, vivid: &Vivid) -> Color {
    if theme.scheme.is_dark() {
        vivid.danger.to_color()
    } else {
        vivid.danger.mix(Rgba::rgb(90, 0, 10), 0.35).to_color()
    }
}

/// What can be done now, with the one to reach for in the middle.
fn actions(dl: &Download, core: &CoreView) -> Vec<Element> {
    let download_id = dl.id;
    let action = |icon: &'static str, label: &'static str, command: Command, primary: bool| {
        let core = core.clone();
        RoundAction::new(icon, label, move |()| {
            core.invoke_or_log(command.clone());
        })
        .primary(primary)
        .key(label)
        .into_element()
    };
    let mut main = None;
    let mut others = Vec::new();
    let mut offer = |icon, label, command| {
        if main.is_none() {
            main = Some(action(icon, label, command, true));
        } else {
            others.push(action(icon, label, command, false));
        }
    };
    if has_file(dl) {
        offer("open-file", "Open", Command::DownloadOpen { download_id });
    }
    if can_stop_keep(dl) {
        offer("stop", "Stop and keep", Command::DownloadStopKeep { download_id });
    }
    if can_pause(dl) {
        offer("pause", "Pause", Command::DownloadPause { download_id });
    }
    if can_resume(dl) {
        offer("play", "Resume", Command::DownloadResume { download_id });
    }
    if can_retry(dl) && !needs_start_over(dl) {
        offer("retry", "Try again", Command::DownloadRetry { download_id });
    }
    if can_start_over(dl) {
        offer("reload", "Start over", Command::DownloadStartOver { download_id });
    }
    if can_cancel(dl) {
        offer("close", "Cancel", Command::DownloadCancel { download_id });
    }
    if has_file(dl) || (matches!(dl.status, DownloadStatus::Damaged { .. }) && dl.file_exists) {
        offer(
            "folder",
            "Show in folder",
            Command::DownloadShowInFolder { download_id },
        );
    }
    let mut all = others;
    if let Some(main) = main {
        all.insert(all.len() / 2, main);
    }
    all
}

/// The download's speed over its last minute.
#[derive(Clone, PartialEq)]
struct SpeedTile {
    download: Download,
    finished: bool,
}

impl Component for SpeedTile {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let vivid = use_vivid();
        let dl = &self.download;
        let now = dl.speed_bytes_per_sec.filter(|speed| *speed > 0);
        let average = dl.average_speed_bytes_per_sec.filter(|speed| *speed > 0);
        let peak = dl.speed_history.iter().copied().max().filter(|speed| *speed > 0);
        let running = dl.status == DownloadStatus::InProgress;
        let (title, speed) = if running {
            ("Speed", Some(now.unwrap_or(0)))
        } else {
            ("Average speed", average)
        };
        let mut more = Vec::new();
        if running && let Some(average) = average {
            more.push(format!("Average {}", format_speed(average)));
        }
        if let Some(peak) = peak {
            more.push(format!("Peak {}", format_speed(peak)));
        }
        let (big, unit) = match speed {
            Some(speed) => {
                let words = format_speed(speed);
                match words.split_once(' ') {
                    Some((big, unit)) => (big.to_string(), unit.to_string()),
                    None => (words, String::new()),
                }
            }
            None => ("—".to_string(), String::new()),
        };

        let samples = dl.speed_history.clone();
        let limit = dl.speed_limit_bytes_per_sec.filter(|_| !self.finished);
        let line = if theme.scheme.is_dark() {
            vivid.on
        } else {
            vivid.on.mix(vivid.on_deep, 0.55)
        };
        let guide = theme.rgba(ThemeRole::Text).with_alpha(0.5);
        let canvas = RenderCallback::new(move |ctx| {
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                paint_speed(canvas, ctx.size.width, ctx.size.height, &samples, limit, line, guide);
            }
        });
        rect()
            .width(Size::flex(1.0))
            .height(Size::px(if self.finished { 116.0 } else { 148.0 }))
            .corner_radius(CornerRadius::new_all(20.0))
            .background(plate_color(&theme, Plate::Rest))
            .border(plate_edge(&theme))
            .overflow(Overflow::Clip)
            .child(
                rect()
                    .position(Position::new_absolute().left(0.0).bottom(0.0))
                    .interactive(false)
                    .width(Size::percent(100.0))
                    .height(Size::px(if self.finished { 50.0 } else { 70.0 }))
                    .background(Fill::Callback(canvas)),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(11.0, 13.0, 0.0, 14.0))
                    .child(
                        label()
                            .text(title)
                            .font_size(12.0)
                            .font_weight(FontWeight::MEDIUM)
                            .color(theme.color(ThemeRole::TextMuted)),
                    )
                    .child(
                        rect()
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::End)
                            .spacing(4.0)
                            .child(
                                label()
                                    .text(big)
                                    .font_size(26.0)
                                    .font_weight(FontWeight::BOLD)
                                    .color(theme.color(ThemeRole::Text)),
                            )
                            .child(
                                rect().padding(Gaps::new(0.0, 0.0, 4.0, 0.0)).child(
                                    label()
                                        .text(unit)
                                        .font_size(13.0)
                                        .font_weight(FontWeight::SEMI_BOLD)
                                        .color(theme.color(ThemeRole::TextMuted)),
                                ),
                            ),
                    )
                    .child(
                        label()
                            .text(more.join(" · "))
                            .font_size(11.0)
                            .max_lines(1)
                            .color(theme.color(ThemeRole::TextMuted)),
                    ),
            )
    }
}

/// A fact in a drawer: its name, and what it is.
pub(super) fn fact(theme: &crate::ui::theme::ResolvedTheme, name: &'static str, value: impl Into<String>) -> Rect {
    rect()
        .key(name)
        .width(Size::fill())
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .cross_align(Alignment::center())
        .spacing(8.0)
        .child(
            label()
                .width(Size::px(88.0))
                .text(name)
                .font_size(12.0)
                .color(theme.color(ThemeRole::TextMuted)),
        )
        .child(
            label()
                .width(Size::flex(1.0))
                .text(value.into())
                .font_size(12.0)
                .max_lines(1)
                .text_overflow(TextOverflow::Ellipsis)
                .color(theme.color(ThemeRole::Text)),
        )
}

/// Where the file comes from, and what that server can do.
#[derive(Clone, PartialEq)]
struct ServerDrawer {
    download: Download,
}

impl Component for ServerDrawer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let dl = &self.download;
        let download_id = dl.id;
        let resuming = if dl.is_endless {
            "A live stream: it can't be picked up again"
        } else {
            match dl.accepts_ranges {
                Some(true) => "Picks up where it stopped",
                Some(false) => "Starts over if it stops",
                None => "Not known yet",
            }
        };
        let connections = match dl.host_connection_limit {
            Some(most) if most < dl.connections_requested => {
                format!("{} in use; this server allows {most}", dl.connections_active)
            }
            _ => format!("{} in use", dl.connections_active),
        };
        let address = fact(
            &theme,
            "Address",
            format_display_url(dl.final_url.as_deref().unwrap_or(&dl.url)),
        )
        .child(
            IconButton::new("copy", "Copy the address")
                .size(24.0)
                .icon_size(IconSize::Small)
                .on_press(move |_| {
                    core.invoke_or_log(Command::DownloadCopyLink { download_id });
                }),
        );
        let ip = dl.server_ip.as_ref().map(|ip| {
            let place = dl.server_country.as_ref().map(|country| {
                Flag {
                    country: country.clone(),
                    height: 11.0,
                }
                .into_element()
            });
            fact(&theme, "IP address", ip.clone()).maybe_child(place)
        });
        rect()
            .width(Size::fill())
            .spacing(9.0)
            .child(address)
            .maybe_child(ip)
            .child(fact(&theme, "Resuming", resuming))
            .maybe_child(
                (!dl.is_endless && dl.accepts_ranges != Some(false)).then(|| fact(&theme, "Connections", connections)),
            )
            .maybe_child(
                dl.last_modified
                    .as_ref()
                    .map(|date| fact(&theme, "Changed", date.clone())),
            )
            .maybe_child(
                dl.etag
                    .as_ref()
                    .map(|etag| fact(&theme, "Version", etag.trim_matches('"'))),
            )
    }
}

/// Compares the file with the checksum its site gives.
#[derive(Clone, PartialEq)]
struct CheckDrawer {
    download: Download,
    key: DiffKey,
}

impl Component for CheckDrawer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let vivid = use_vivid();
        let dl = &self.download;
        let download_id = dl.id;
        let mut algorithm = use_state(|| {
            dl.checksum
                .as_ref()
                .map_or(ChecksumAlgorithm::Sha256, |sum| sum.algorithm)
        });
        let expected = use_state(|| {
            dl.checksum
                .as_ref()
                .and_then(|sum| sum.expected_hex.clone())
                .unwrap_or_default()
        });
        let ready = dl.simulated
            || dl.file_exists
            || matches!(dl.status, DownloadStatus::Completed | DownloadStatus::Damaged { .. });
        let chosen = *algorithm.read();
        let selected = CHECKSUMS
            .iter()
            .position(|(candidate, _)| *candidate == chosen)
            .unwrap_or(0);

        let verify = {
            let core = core.clone();
            move |typed: String| {
                if ready {
                    core.invoke_or_log(Command::DownloadVerify {
                        download_id,
                        algorithm: *algorithm.peek(),
                        expected: (!typed.trim().is_empty()).then_some(typed),
                    });
                }
            }
        };
        let submit = verify.clone();
        let result = dl.checksum.as_ref().and_then(|sum| {
            let computed = sum.computed_hex.as_deref()?;
            let (icon, colour, words) = match sum.verified {
                Some(true) => (
                    "check",
                    if theme.scheme.is_dark() {
                        vivid.on
                    } else {
                        vivid.on_deep
                    }
                    .to_color(),
                    "The file is exactly what the site offers.".to_string(),
                ),
                Some(false) => (
                    "warning",
                    danger_ink(&theme, &vivid),
                    "This isn't the file the checksum was made from.".to_string(),
                ),
                None => (
                    "info",
                    theme.color(ThemeRole::TextMuted),
                    format!("The file's {} checksum:", sum.algorithm.display_name()),
                ),
            };
            let mut lines = vec![("This file", abbreviate_hex(computed))];
            if let Some(expected) = sum.expected_hex.as_deref().filter(|_| sum.verified == Some(false)) {
                lines.push(("The site's", abbreviate_hex(expected)));
            }
            Some(
                rect()
                    .width(Size::fill())
                    .spacing(6.0)
                    .child(
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(7.0)
                            .child(Icon::new(icon).size(IconSize::Regular).color(colour))
                            .child(
                                label()
                                    .text(words)
                                    .font_size(12.0)
                                    .font_weight(FontWeight::MEDIUM)
                                    .color(theme.color(ThemeRole::Text)),
                            ),
                    )
                    .children(
                        lines
                            .into_iter()
                            .map(|(name, value)| fact(&theme, name, value).into_element()),
                    ),
            )
        });
        rect()
            .width(Size::fill())
            .spacing(10.0)
            .maybe_child(result)
            .child(Segmented::new(
                CHECKSUMS
                    .iter()
                    .map(|(algorithm, width)| Segment::new(algorithm.display_name(), *width))
                    .collect(),
                selected,
                move |index: usize| algorithm.set(CHECKSUMS[index].0),
            ))
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .child(
                        rect().width(Size::flex(1.0)).child(
                            TextField::new(expected)
                                .placeholder("Paste the site's checksum")
                                .padding(Gaps::new(8.0, 12.0, 8.0, 12.0))
                                .corner_radius(CornerRadius::new_all(17.0))
                                .background(well_color(&theme))
                                .focus_background(well_color(&theme))
                                .focus_border(theme.color(ThemeRole::FocusRing), 1.5)
                                .on_change(move |typed: String| {
                                    // Its length says which kind it is.
                                    if let Some(kind) = algorithm_for(&typed) {
                                        algorithm.set_if_modified(kind);
                                    }
                                })
                                .on_submit(submit),
                        ),
                    )
                    .child(
                        CapsuleButton::new("Check", move |()| verify(expected.peek().clone()))
                            .icon("file-check")
                            .disabled(!ready),
                    ),
            )
            .maybe_child((!ready).then(|| {
                label()
                    .text("You can check the file once it is here.")
                    .font_size(12.0)
                    .color(theme.color(ThemeRole::TextMuted))
            }))
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone()
    }
}

/// The most events the activity drawer lists; it says how many came before.
const EVENTS: usize = 12;

/// What happened, newest first.
#[derive(Clone, PartialEq)]
struct ActivityDrawer {
    download: Download,
    now_unix: u64,
}

impl Component for ActivityDrawer {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let vivid = use_vivid();
        let muted = theme.color(ThemeRole::TextMuted);
        let entries = &self.download.log_entries;
        if entries.is_empty() {
            return label()
                .text("Nothing has happened yet.")
                .font_size(12.0)
                .color(muted)
                .into_element();
        }
        let shown = entries.len().min(EVENTS);
        let line = theme.rgba(ThemeRole::Text).with_alpha(0.18).to_color();
        let rows = entries.iter().rev().take(shown).enumerate().map(|(index, entry)| {
            let dot = match entry.level {
                DownloadLogLevel::Info => theme.rgba(ThemeRole::Text).with_alpha(0.55).to_color(),
                DownloadLogLevel::Warning => vivid.busy.to_color(),
                DownloadLogLevel::Error => vivid.danger.to_color(),
            };
            rect()
                .key(index)
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .spacing(10.0)
                .maybe_child((index + 1 < shown).then(|| {
                    // The line on to the event before it.
                    rect()
                        .position(Position::new_absolute().left(3.5).top(10.0))
                        .width(Size::px(1.0))
                        .height(Size::percent(100.0))
                        .background(line)
                }))
                .child(
                    rect().padding(Gaps::new(4.0, 0.0, 0.0, 0.0)).child(
                        rect()
                            .width(Size::px(8.0))
                            .height(Size::px(8.0))
                            .corner_radius(CornerRadius::new_all(4.0))
                            .background(dot),
                    ),
                )
                .child(
                    rect()
                        .width(Size::flex(1.0))
                        .padding(Gaps::new(0.0, 0.0, 10.0, 0.0))
                        .child(
                            label()
                                .width(Size::fill())
                                .text(entry.message.clone())
                                .font_size(12.0)
                                .max_lines(3)
                                .text_overflow(TextOverflow::Ellipsis)
                                .color(theme.color(ThemeRole::Text)),
                        ),
                )
                .child(
                    label()
                        .text(format_age(self.now_unix, entry.timestamp_unix))
                        .font_size(11.0)
                        .color(muted),
                )
                .into_element()
        });
        rect()
            .width(Size::fill())
            .padding(Gaps::new(2.0, 0.0, 0.0, 0.0))
            .children(rows)
            .maybe_child((entries.len() > shown).then(|| {
                label()
                    .text(format!("{} earlier", entries.len() - shown))
                    .font_size(11.0)
                    .color(muted)
            }))
            .into_element()
    }
}

/// The progress bar: what is here of each part of the file.
pub(super) struct SegmentBar {
    pub(super) segments: Vec<DownloadSegment>,
    pub(super) received: u64,
    pub(super) total: Option<u64>,
    pub(super) endless: bool,
    /// All of it is here, whatever the parts say.
    pub(super) whole: bool,
    pub(super) fill: Rgba,
    pub(super) track: Rgba,
    pub(super) moving: bool,
}

fn sk(colour: Rgba) -> SkColor {
    SkColor::from_argb(colour.a, colour.r, colour.g, colour.b)
}

pub(super) fn fill_paint(colour: Rgba) -> Paint {
    let mut paint = Paint::default();
    paint.set_anti_alias(true);
    paint.set_style(PaintStyle::Fill);
    paint.set_color(sk(colour));
    paint
}

impl SegmentBar {
    pub(super) fn paint(&self, canvas: &Canvas, width: f32, height: f32, phase: f32) {
        if width <= 1.0 || height <= 1.0 {
            return;
        }
        let radius = height / 2.0;
        let shape = RRect::new_rect_xy(SkRect::from_xywh(0.0, 0.0, width, height), radius, radius);
        let count = canvas.save();
        canvas.clip_rrect(shape, ClipOp::Intersect, true);
        canvas.draw_rect(SkRect::from_xywh(0.0, 0.0, width, height), &fill_paint(self.track));
        let full = fill_paint(self.fill);
        // Rises and falls once a cycle.
        let breath = 1.0 - (2.0 * phase - 1.0).abs();
        match self.total {
            _ if self.whole => {
                canvas.draw_rect(SkRect::from_xywh(0.0, 0.0, width, height), &full);
            }
            None if self.endless || self.moving => {
                // Nobody knows how much there is: a wave of light runs along it.
                canvas.draw_rect(
                    SkRect::from_xywh(0.0, 0.0, width, height),
                    &fill_paint(self.fill.with_alpha(0.45)),
                );
                if self.moving {
                    let long = width * 0.32;
                    let x = -long + (width + long) * phase;
                    canvas.draw_round_rect(SkRect::from_xywh(x, 0.0, long, height), radius, radius, &full);
                }
            }
            None => {}
            Some(total) => {
                let at = |byte: u64| (byte.min(total) as f64 / total as f64) as f32 * width;
                let mut parts: Vec<(f32, f32, f32, bool)> = self
                    .segments
                    .iter()
                    .filter(|part| part.start < part.end.unwrap_or(total).min(total))
                    .map(|part| {
                        let end = part.end.unwrap_or(total).min(total);
                        let here = part.start.saturating_add(part.received).min(end);
                        (at(part.start), at(here), at(end), part.active && here < end)
                    })
                    .collect();
                if parts.is_empty() {
                    parts.push((0.0, at(self.received), width, self.moving));
                }
                for (from, here, end, active) in parts {
                    // Parts stand a hair apart.
                    let end = if end < width - 0.5 { end - 1.5 } else { end };
                    if active {
                        canvas.draw_rect(
                            SkRect::from_ltrb(from, 0.0, end, height),
                            &fill_paint(self.fill.with_alpha(0.14 + 0.12 * breath)),
                        );
                    }
                    let here = here.min(end);
                    if here > from {
                        canvas.draw_rect(SkRect::from_ltrb(from, 0.0, here.max(from + 1.0), height), &full);
                    }
                }
            }
        }
        canvas.restore_to_count(count);
    }
}

/// Draws the last minute's speeds as a line over a soft fill, newest at the right edge.
fn paint_speed(canvas: &Canvas, width: f32, height: f32, samples: &[u64], limit: Option<u64>, line: Rgba, guide: Rgba) {
    const SECONDS: usize = 60;
    if width <= 2.0 || height <= 2.0 || samples.is_empty() {
        return;
    }
    let count = samples.len().min(SECONDS);
    let samples = &samples[samples.len() - count..];
    let most = samples
        .iter()
        .copied()
        .max()
        .unwrap_or(0)
        .max(limit.unwrap_or(0))
        .max(1) as f32
        * 1.1;
    let step = width / (SECONDS - 1) as f32;
    // Clear of the words above it.
    let top = 10.0;
    let place = |index: usize, speed: u64| {
        SkPoint::new(
            (SECONDS - count + index) as f32 * step,
            top + (height - top) * (1.0 - (speed as f32 / most).clamp(0.0, 1.0)),
        )
    };
    let points: Vec<SkPoint> = samples.iter().enumerate().map(|(i, speed)| place(i, *speed)).collect();
    let mut curve = PathBuilder::new();
    let mut area = PathBuilder::new();
    curve.move_to(points[0]);
    area.move_to(SkPoint::new(points[0].x, height));
    area.line_to(points[0]);
    for pair in points.windows(2) {
        // Through the middles, bending at the samples: a line without corners.
        let middle = SkPoint::new((pair[0].x + pair[1].x) / 2.0, (pair[0].y + pair[1].y) / 2.0);
        curve.quad_to(pair[0], middle);
        area.quad_to(pair[0], middle);
    }
    let last = *points.last().unwrap_or(&points[0]);
    curve.line_to(last);
    area.line_to(last);
    area.line_to(SkPoint::new(last.x, height));
    area.close();
    canvas.draw_path(&area.detach(), &fill_paint(line.with_alpha(0.22)));
    let mut stroke = fill_paint(line);
    stroke.set_style(PaintStyle::Stroke);
    stroke.set_stroke_width(2.0);
    stroke.set_stroke_cap(PaintCap::Round);
    canvas.draw_path(&curve.detach(), &stroke);

    if let Some(limit) = limit {
        let y = top + (height - top) * (1.0 - limit as f32 / most);
        let paint = fill_paint(guide);
        let mut x = 14.0;
        while x < width - 14.0 {
            canvas.draw_rect(SkRect::from_xywh(x, y, 5.0, 1.0), &paint);
            x += 9.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_from_elsewhere_keeps_its_place_on_the_slider() {
        assert_eq!(with_current(&CONNECTIONS, 8), (CONNECTIONS.to_vec(), 4));
        assert_eq!(with_current(&CONNECTIONS, 5), (vec![1, 2, 4, 5, 6, 8, 12, 16], 3));
        assert_eq!(with_current(&CONNECTIONS, 32).1, 7);
    }

    #[test]
    fn a_checksum_says_what_kind_it_is() {
        assert_eq!(algorithm_for(&"a".repeat(64)), Some(ChecksumAlgorithm::Sha256));
        assert_eq!(algorithm_for(" cbf43926 "), Some(ChecksumAlgorithm::Crc32));
        assert_eq!(algorithm_for(&"g".repeat(64)), None);
        assert_eq!(algorithm_for("abc"), None);
    }

    #[test]
    fn ages_read_in_their_largest_unit() {
        let now = 10_000_000;
        assert_eq!(format_age(now, now), "Just now");
        assert_eq!(format_age(now, now - 42), "42s ago");
        assert_eq!(format_age(now, now - 600), "10 min ago");
        assert_eq!(format_age(now, now - 7_300), "2 h ago");
        assert_eq!(format_age(now, now - 100_000), "1 day ago");
        assert_eq!(format_age(now, now - 102 * 3_600), "4 days ago");
        assert_eq!(format_age(now, 0), "Just now");
    }
}
