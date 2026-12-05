// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Details of a torrent row, inside the download details popover: Overview, Files, Peers, Trackers and Pieces. While
//! it is open the core asks TorrentServer for live peers, trackers and pieces; the pieces map fills as they arrive.

use crate::ui::core_view::use_core;
use crate::ui::kit::{GlassPanel, IconButton, IconSize, KitCheckbox, KitChip, Pill, StaggeredRow};
use crate::ui::settings::controls::SettingsButton;
use crate::ui::theme::{ResolvedScheme, ThemeRole, motion, use_theme};
use freya::animation::*;
use freya::engine::prelude::{Paint, PaintStyle, Rect as SkRect};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::torrents::{pieces_from_hex, row_status_text};
use zendia_browser_core::downloads::{format_bytes, format_speed, format_time_left};
use zendia_browser_core::model::{Download, DownloadStatus};
use zendia_download_protocol::torrent::TorrentPhase;
use zendia_module_api::ui::UiTone;

/// Lets a host (the gallery) choose the tab the card opens on: `overview`, `files`, `peers`, `trackers` or `pieces`.
#[derive(Clone, Copy, PartialEq)]
pub struct TorrentDetailsTabHint(pub State<&'static str>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Overview,
    Files,
    Peers,
    Trackers,
    Pieces,
}

const TABS: [(Tab, &str); 5] = [
    (Tab::Overview, "Overview"),
    (Tab::Files, "Files"),
    (Tab::Peers, "Peers"),
    (Tab::Trackers, "Trackers"),
    (Tab::Pieces, "Pieces"),
];

fn phase_badge(phase: TorrentPhase) -> (&'static str, UiTone) {
    match phase {
        TorrentPhase::FetchingMetadata => ("Getting files", UiTone::Accent),
        TorrentPhase::Checking => ("Checking", UiTone::Accent),
        TorrentPhase::Downloading => ("Downloading", UiTone::Accent),
        TorrentPhase::Seeding => ("Seeding", UiTone::Success),
        TorrentPhase::Paused => ("Paused", UiTone::Warning),
        TorrentPhase::Finished => ("Finished", UiTone::Neutral),
        TorrentPhase::Error => ("Error", UiTone::Danger),
    }
}

fn duration_text(secs: u64) -> String {
    match secs {
        0..=59 => format!("{secs} s"),
        60..=3599 => format!("{} min", secs / 60),
        _ => format!("{} h {} min", secs / 3600, (secs % 3600) / 60),
    }
}

/// The torrent card. `on_close` closes the popover.
#[derive(Clone, PartialEq)]
pub struct TorrentDetailsCard {
    pub download: Download,
    pub on_close: EventHandler<()>,
}

impl Component for TorrentDetailsCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let hint = try_consume_context::<TorrentDetailsTabHint>().map(|h| *h.0.read());
        let tab_for = |name: Option<&str>| match name {
            Some("files") => Tab::Files,
            Some("peers") => Tab::Peers,
            Some("trackers") => Tab::Trackers,
            Some("pieces") => Tab::Pieces,
            _ => Tab::Overview,
        };
        let mut tab = use_state(move || tab_for(hint));
        let mut applied_hint = use_state(move || hint);
        if *applied_hint.peek() != hint {
            applied_hint.set(hint);
            tab.set(tab_for(hint));
        }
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
        let current = *tab.read();
        let enter = use_animation_with_dependencies(&current, |conf, _| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            AnimNum::new(0.0, 1.0)
                .duration(motion::FLOAT_CONTENT_IN)
                .function(motion::ease_out_fn())
        });
        let t = enter.get().value();
        let details = core
            .model()
            .read()
            .torrent_details
            .clone()
            .filter(|d| d.download_id == id.0)
            .map(|d| d.details)
            .unwrap_or_default();

        let dl = &self.download;
        let Some(info) = dl.torrent.clone() else {
            return rect().into_element();
        };
        let is_dark = theme.scheme == ResolvedScheme::Dark;
        let section_bg = if is_dark {
            Color::from_argb(26, 255, 255, 255)
        } else {
            Color::from_argb(14, 0, 0, 0)
        };
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let (badge, tone) = phase_badge(info.phase);
        let on_close = self.on_close.clone();

        let header = rect()
            .width(Size::fill())
            .padding(Gaps::new(13.0, 14.0, 10.0, 16.0))
            .spacing(4.0)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .child(
                        rect().width(Size::flex(1.0)).overflow(Overflow::Clip).child(
                            label()
                                .text(dl.filename.clone())
                                .font_size(13.5)
                                .font_weight(FontWeight::BOLD)
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis)
                                .color(text),
                        ),
                    )
                    .child(Pill::new(badge).tone(tone))
                    .child(
                        IconButton::new("close", "Close details")
                            .size(26.0)
                            .icon_size(IconSize::Regular)
                            .on_press(move |_| on_close.call(())),
                    ),
            )
            .child(
                label()
                    .text(row_status_text(dl).unwrap_or_default())
                    .font_size(11.5)
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis)
                    .color(muted),
            );

        let chips = rect()
            .width(Size::fill())
            .padding(Gaps::new(0.0, 14.0, 4.0, 14.0))
            .direction(Direction::Horizontal)
            .spacing(6.0)
            .children(
                TABS.into_iter()
                    .map(|(candidate, name)| {
                        let count = match candidate {
                            Tab::Files => Some(info.files.len()),
                            Tab::Peers => Some(details.peers.iter().filter(|p| p.state == "live").count()),
                            Tab::Trackers => Some(info.trackers.len()),
                            _ => None,
                        };
                        KitChip::new(match count {
                            Some(n) => format!("{name} {n}"),
                            None => name.to_string(),
                        })
                        .selected(candidate == current)
                        .on_press(move |_| tab.set(candidate))
                        .key(format!("tor-tab-{name}"))
                        .into_element()
                    })
                    .collect::<Vec<_>>(),
            );

        let stat = |k: &str, v: String| -> Element {
            rect()
                .width(Size::percent(50.0))
                .padding(Gaps::new(3.0, 0.0, 3.0, 0.0))
                .spacing(1.0)
                .child(label().text(k.to_string()).font_size(10.5).color(muted))
                .child(
                    label()
                        .text(v)
                        .font_size(12.5)
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis)
                        .color(text),
                )
                .into_element()
        };

        let body: Element = match current {
            Tab::Overview => {
                let total = dl.total_bytes.unwrap_or(0);
                let fraction = if total == 0 {
                    0.0
                } else {
                    dl.bytes_received as f32 / total as f32
                };
                let accent = theme.color(ThemeRole::Accent);
                let (c_pause, c_resume, c_check, c_announce) = (core.clone(), core.clone(), core.clone(), core.clone());
                let paused = matches!(info.phase, TorrentPhase::Paused | TorrentPhase::Finished)
                    || dl.status == DownloadStatus::Paused;
                rect()
                    .width(Size::fill())
                    .spacing(10.0)
                    .child(
                        rect()
                            .width(Size::fill())
                            .height(Size::px(8.0))
                            .corner_radius(CornerRadius::new_all(4.0))
                            .background(section_bg)
                            .overflow(Overflow::Clip)
                            .child(
                                rect()
                                    .width(Size::percent((fraction * 100.0).clamp(0.0, 100.0)))
                                    .height(Size::fill())
                                    .background(accent),
                            ),
                    )
                    .child(
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .content(Content::wrap())
                            .child(stat(
                                "Downloaded",
                                format!("{} of {}", format_bytes(dl.bytes_received), format_bytes(total)),
                            ))
                            .child(stat("Uploaded", format_bytes(info.uploaded_bytes)))
                            .child(stat("Ratio", format!("{:.2}", info.ratio())))
                            .child(stat(
                                "Peers",
                                format!("{} connected · {} known", info.peers_connected, info.peers_known),
                            ))
                            .child(stat(
                                "Speed",
                                format!(
                                    "↓ {} · ↑ {}",
                                    format_speed(dl.speed_bytes_per_sec.unwrap_or(0)),
                                    format_speed(info.upload_bps)
                                ),
                            ))
                            .child(stat(
                                if info.phase == TorrentPhase::Seeding {
                                    "Seeding for"
                                } else {
                                    "Time left"
                                },
                                if info.phase == TorrentPhase::Seeding {
                                    duration_text(info.seeding_secs)
                                } else {
                                    format_time_left(dl.bytes_received, total, dl.speed_bytes_per_sec.unwrap_or(0))
                                        .unwrap_or_else(|| "—".to_string())
                                },
                            ))
                            .child(stat(
                                "Pieces",
                                format!("{} × {}", info.piece_count, format_bytes(info.piece_length)),
                            ))
                            .child(stat(
                                "Info hash",
                                if info.info_hash.len() > 16 {
                                    format!("{}…", &info.info_hash[..16])
                                } else {
                                    info.info_hash.clone()
                                },
                            ))
                            .child(stat(
                                "Folder",
                                dl.target_path.clone().or(dl.target_folder.clone()).unwrap_or_default(),
                            )),
                    )
                    .child(
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .spacing(6.0)
                            .child(if paused {
                                SettingsButton::new("Resume", move |_| {
                                    c_resume.invoke_or_log(Command::DownloadResume { download_id: id });
                                })
                                .primary(true)
                            } else {
                                SettingsButton::new("Pause", move |_| {
                                    c_pause.invoke_or_log(Command::DownloadPause { download_id: id });
                                })
                            })
                            .child(SettingsButton::new("Check pieces", move |_| {
                                c_check.invoke_or_log(Command::DownloadTorrentRecheck { download_id: id });
                            }))
                            .child(SettingsButton::new("Ask trackers", move |_| {
                                c_announce.invoke_or_log(Command::DownloadTorrentAnnounce { download_id: id });
                            })),
                    )
                    .maybe_child(
                        info.stopped_reason
                            .clone()
                            .map(|r| label().text(r).font_size(11.5).color(muted)),
                    )
                    .into_element()
            }
            Tab::Files => {
                let wanted: Vec<usize> = info
                    .files
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| f.wanted)
                    .map(|(i, _)| i)
                    .collect();
                let rows: Vec<Element> = info
                    .files
                    .iter()
                    .enumerate()
                    .take(300)
                    .map(|(i, f)| {
                        let core_set = core.clone();
                        let wanted = wanted.clone();
                        let fraction = if f.length == 0 {
                            1.0
                        } else {
                            f.have as f32 / f.length as f32
                        };
                        StaggeredRow::new(i.min(10))
                            .animate_on_mount(true)
                            .key(format!("tor-file-{i}"))
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .padding(Gaps::new(4.0, 2.0, 4.0, 2.0))
                                    .direction(Direction::Horizontal)
                                    .content(Content::Flex)
                                    .cross_align(Alignment::center())
                                    .spacing(8.0)
                                    .child(KitCheckbox::new(f.wanted).on_toggle(move |next: bool| {
                                        let mut list = wanted.clone();
                                        if next {
                                            list.push(i);
                                            list.sort_unstable();
                                        } else {
                                            list.retain(|x| *x != i);
                                        }
                                        core_set.invoke_or_log(Command::DownloadTorrentSetFiles {
                                            download_id: id,
                                            files: list,
                                        });
                                    }))
                                    .child(
                                        label()
                                            .width(Size::flex(1.0))
                                            .text(f.path.clone())
                                            .font_size(12.0)
                                            .max_lines(1)
                                            .text_overflow(TextOverflow::Ellipsis)
                                            .color(if f.wanted { text } else { muted }),
                                    )
                                    .child(
                                        label()
                                            .text(format!("{:.0}% of {}", fraction * 100.0, format_bytes(f.length)))
                                            .font_size(11.0)
                                            .color(muted),
                                    ),
                            )
                            .into_element()
                    })
                    .collect();
                ScrollView::new()
                    .width(Size::fill())
                    .max_height(Size::px(300.0))
                    .child(rect().width(Size::fill()).children(rows))
                    .into_element()
            }
            Tab::Peers => {
                if details.peers.is_empty() {
                    label().text("No peers yet").font_size(12.0).color(muted).into_element()
                } else {
                    let rows: Vec<Element> = details
                        .peers
                        .iter()
                        .take(60)
                        .enumerate()
                        .map(|(i, p)| {
                            StaggeredRow::new(i.min(10))
                                .animate_on_mount(true)
                                .key(format!("tor-peer-{}", p.address))
                                .child(
                                    rect()
                                        .width(Size::fill())
                                        .padding(Gaps::new(3.0, 2.0, 3.0, 2.0))
                                        .direction(Direction::Horizontal)
                                        .content(Content::Flex)
                                        .cross_align(Alignment::center())
                                        .spacing(8.0)
                                        .child(
                                            label()
                                                .width(Size::flex(1.0))
                                                .text(p.address.clone())
                                                .font_size(12.0)
                                                .max_lines(1)
                                                .color(if p.state == "live" { text } else { muted }),
                                        )
                                        .child(
                                            label()
                                                .width(Size::px(110.0))
                                                .text(p.client.clone().unwrap_or_else(|| p.state.clone()))
                                                .font_size(11.0)
                                                .max_lines(1)
                                                .text_overflow(TextOverflow::Ellipsis)
                                                .color(muted),
                                        )
                                        .child(
                                            label()
                                                .width(Size::px(24.0))
                                                .text(p.flags.clone())
                                                .font_size(11.0)
                                                .color(muted),
                                        )
                                        .child(
                                            label()
                                                .text(format!(
                                                    "↓ {} ↑ {}",
                                                    format_bytes(p.downloaded_bytes),
                                                    format_bytes(p.uploaded_bytes)
                                                ))
                                                .font_size(11.0)
                                                .color(muted),
                                        ),
                                )
                                .into_element()
                        })
                        .collect();
                    ScrollView::new()
                        .width(Size::fill())
                        .max_height(Size::px(300.0))
                        .child(rect().width(Size::fill()).children(rows))
                        .into_element()
                }
            }
            Tab::Trackers => {
                let statuses: Vec<(String, String)> = if details.trackers.is_empty() {
                    info.trackers.iter().map(|t| (t.clone(), String::new())).collect()
                } else {
                    details
                        .trackers
                        .iter()
                        .map(|t| (t.url.clone(), t.status.clone()))
                        .collect()
                };
                if statuses.is_empty() {
                    label()
                        .text(if info.private {
                            "This private torrent lists no trackers"
                        } else {
                            "No trackers; peers come from the DHT and other peers"
                        })
                        .font_size(12.0)
                        .color(muted)
                        .into_element()
                } else {
                    rect()
                        .width(Size::fill())
                        .spacing(4.0)
                        .children(
                            statuses
                                .into_iter()
                                .map(|(url, status)| {
                                    rect()
                                        .width(Size::fill())
                                        .direction(Direction::Horizontal)
                                        .content(Content::Flex)
                                        .cross_align(Alignment::center())
                                        .spacing(8.0)
                                        .child(
                                            label()
                                                .width(Size::flex(1.0))
                                                .text(url)
                                                .font_size(12.0)
                                                .max_lines(1)
                                                .text_overflow(TextOverflow::Ellipsis)
                                                .color(text),
                                        )
                                        .maybe_child((!status.is_empty()).then(|| {
                                            Pill::new(status.clone()).tone(if status == "Used" {
                                                UiTone::Success
                                            } else {
                                                UiTone::Neutral
                                            })
                                        }))
                                        .into_element()
                                })
                                .collect::<Vec<_>>(),
                        )
                        .into_element()
                }
            }
            Tab::Pieces => {
                let count = details.piece_count.max(info.piece_count);
                let have = pieces_from_hex(&details.pieces_hex, count);
                let have_count = have.iter().filter(|h| **h).count();
                let accent = theme.rgba(ThemeRole::Accent);
                let empty = if is_dark {
                    (255u8, 255u8, 255u8, 28u8)
                } else {
                    (0, 0, 0, 22)
                };
                let map = RenderCallback::new(move |ctx| {
                    if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                        let width = ctx.size.width.max(1.0);
                        let cell = if have.len() > 2000 { 4.0 } else { 7.0 };
                        // Same step as the height below: a cell and a one-pixel gap.
                        let per_row = ((width + 1.0) / (cell + 1.0)).floor().max(1.0) as usize;
                        let mut paint = Paint::default();
                        paint.set_anti_alias(true);
                        paint.set_style(PaintStyle::Fill);
                        for (i, present) in have.iter().enumerate() {
                            let x = (i % per_row) as f32 * (cell + 1.0);
                            let y = (i / per_row) as f32 * (cell + 1.0);
                            if *present {
                                paint.set_argb(255, accent.r, accent.g, accent.b);
                            } else {
                                paint.set_argb(empty.3, empty.0, empty.1, empty.2);
                            }
                            canvas.draw_rect(SkRect::from_xywh(x, y, cell, cell), &paint);
                        }
                    }
                });
                // The card's inner width: the popover less the body's and the section's padding.
                let inner = super::details_popover::DETAILS_POPOVER_WIDTH - 28.0 - 22.0;
                let step = if count > 2000 { 5.0 } else { 8.0 };
                let per_row = ((inner + 1.0) / step).floor().max(1.0);
                let rows_needed = (count as f32 / per_row).ceil().max(1.0);
                let cell = step;
                rect()
                    .width(Size::fill())
                    .spacing(6.0)
                    .child(
                        label()
                            .text(format!("{have_count} of {count} pieces"))
                            .font_size(11.5)
                            .color(muted),
                    )
                    .child(
                        rect()
                            .width(Size::fill())
                            .height(Size::px((rows_needed * cell).min(240.0)))
                            .overflow(Overflow::Clip)
                            .background(Fill::Callback(map)),
                    )
                    .into_element()
            }
        };

        GlassPanel::new()
            .width(Size::px(super::details_popover::DETAILS_POPOVER_WIDTH))
            .padding(Gaps::new_all(0.0))
            .spacing(0.0)
            .corner_radius(16.0)
            .child(header)
            .child(chips)
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(6.0, 14.0, 14.0, 14.0))
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(10.0, 11.0, 10.0, 11.0))
                            .corner_radius(CornerRadius::new_all(10.0))
                            .background(section_bg)
                            .opacity(t)
                            .offset_y(motion::CONTENT_IN_Y * (1.0 - t))
                            .child(body),
                    ),
            )
            .into_element()
    }
}
