/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Download Details Popover (`DownloadDetailsLayer`): live multi-connection Skia segment map, 60-second throughput
//! sparkline, active/requested connection & speed-limit chips, server resume/validator metadata, inline checksum
//! verifier (`MD5`, `SHA-1`, `SHA-256`, `SHA-512`, `CRC32`), expandable diagnostic/retry log, and contextual
//! `"Stop and keep"`, `"Start over"`, and `"Open Folder"` actions.

use crate::ui::chrome::menus::AnchorRect;
use crate::ui::core_view::use_core;
use crate::ui::kit::{
    GlassPanel, Icon, IconButton, IconSize, KitChip, Pill, PopupPresence, TextField, clamp_popup_origin,
    max_popup_height, use_last_some,
};
use crate::ui::liquid_glass::Corners;
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, ResolvedScheme, ThemeRole, use_theme};
use freya::animation::*;
use freya::engine::prelude::{
    Canvas, Color as SkColor, Paint, PaintCap, PaintStyle, PathBuilder, Point as SkPoint, Rect as SkRect,
};
use freya::prelude::*;
use std::collections::HashMap;
use std::time::Duration;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::{
    can_cancel, can_pause, can_resume, can_retry, can_start_over, can_stop_keep, current_unix_seconds, format_bytes,
    format_display_url, format_speed, format_time_left, format_transfer_bytes, has_file, needs_start_over,
};
use zendia_browser_core::events::ViewRequest;
use zendia_browser_core::model::{
    ChecksumAlgorithm, Download, DownloadId, DownloadLogEntry, DownloadLogLevel, DownloadSegment, DownloadStatus,
};
use zendia_module_api::ui::UiTone;

/// Width of the floating Download Details Popover.
pub const DETAILS_POPOVER_WIDTH: f32 = 432.0;

const CONNECTION_PRESETS: [u32; 4] = [1, 4, 8, 16];

const SPEED_LIMIT_PRESETS: [(Option<u64>, &str); 4] = [
    (None, "Unlimited"),
    (Some(500_000), "500 KB/s"),
    (Some(2_000_000), "2 MB/s"),
    (Some(10_000_000), "10 MB/s"),
];

const CHECKSUM_ALGORITHMS: [ChecksumAlgorithm; 5] = [
    ChecksumAlgorithm::Sha256,
    ChecksumAlgorithm::Sha512,
    ChecksumAlgorithm::Sha1,
    ChecksumAlgorithm::Md5,
    ChecksumAlgorithm::Crc32,
];

/// Window-scoped reactive state for the Download Details Popover.
#[derive(Clone, Copy, PartialEq)]
pub struct DownloadDetailsViewState {
    pub open_id: State<Option<DownloadId>>,
    pub open_seq: State<u64>,
    pub row_anchors: State<HashMap<DownloadId, AnchorRect>>,
}

impl DownloadDetailsViewState {
    /// Opens (or retargets) the popover on `download_id`.
    pub fn open(&self, download_id: DownloadId) {
        let mut open_id = self.open_id;
        let mut seq = self.open_seq;
        let next_seq = seq.peek().wrapping_add(1);
        seq.set(next_seq);
        open_id.set_if_modified(Some(download_id));
    }

    /// Toggles the popover for `download_id`.
    pub fn toggle(&self, download_id: DownloadId) {
        if *self.open_id.peek() == Some(download_id) {
            self.close();
        } else {
            self.open(download_id);
        }
    }

    /// Closes the popover if open.
    pub fn close(&self) {
        let mut open_id = self.open_id;
        open_id.set_if_modified(None);
    }

    /// Returns whether the popover is currently open.
    pub fn is_open(&self) -> bool {
        self.open_id.peek().is_some()
    }

    /// Records the screen-space [`AnchorRect`] of a `DownloadRow` so the popover anchors cleanly beside it.
    pub fn record_row_anchor(&self, download_id: DownloadId, anchor: AnchorRect) {
        let mut map = self.row_anchors;
        let needs_update = match map.peek().get(&download_id) {
            Some(prev) => {
                (prev.x - anchor.x).abs() > 1.0
                    || (prev.y - anchor.y).abs() > 1.0
                    || (prev.width - anchor.width).abs() > 1.0
                    || (prev.height - anchor.height).abs() > 1.0
            }
            None => true,
        };
        if needs_update {
            map.write().insert(download_id, anchor);
        }
    }

    /// Applies `ViewRequest::OpenDownloadDetails` and `ViewRequest::CloseDownloadDetails`.
    pub fn handle_view_request(&self, request: &ViewRequest) {
        match request {
            ViewRequest::OpenDownloadDetails { download_id } => self.open(*download_id),
            ViewRequest::CloseDownloadDetails => self.close(),
            _ => {}
        }
    }
}

/// Installs [`DownloadDetailsViewState`] in Freya context for the current window.
pub fn use_provide_download_details_state() -> DownloadDetailsViewState {
    let open_id = use_state(|| None::<DownloadId>);
    let open_seq = use_state(|| 0u64);
    let row_anchors = use_state(HashMap::<DownloadId, AnchorRect>::new);
    use_provide_context(|| DownloadDetailsViewState {
        open_id,
        open_seq,
        row_anchors,
    })
}

/// Reads [`DownloadDetailsViewState`] if installed in this window.
pub fn try_use_download_details_state() -> Option<DownloadDetailsViewState> {
    try_consume_context::<DownloadDetailsViewState>()
}

/// Computes the top-left origin for the Download Details Popover beside `anchor` (preferring the open space to the
/// right of the Library panel, flipping left when anchored on the right edge, and clamping inside `window_size`).
pub fn compute_details_popover_origin(
    anchor: Option<AnchorRect>,
    popup_size: (f32, f32),
    window_size: (f32, f32),
) -> (f32, f32) {
    let margin = 14.0;
    let gap = 14.0;
    if let Some(a) = anchor.filter(|r| r.width > 1.0 && r.height > 1.0) {
        let right_x = a.x + a.width + gap;
        let left_x = a.x - popup_size.0 - gap;
        let desired_x = if right_x + popup_size.0 + margin <= window_size.0 {
            right_x
        } else if left_x >= margin {
            left_x
        } else {
            right_x
        };
        let desired_y = (a.y - 16.0).max(margin);
        clamp_popup_origin((desired_x, desired_y), popup_size, window_size, margin)
    } else {
        // Fallback before first layout measurement: sit immediately to the right of the Library Downloads panel.
        let fallback_x = (window_size.0 * 0.56).clamp(380.0, (window_size.0 - popup_size.0 - margin).max(margin));
        clamp_popup_origin((fallback_x, 128.0), popup_size, window_size, margin)
    }
}

/// Root overlay mounting the Download Details Popover at [`POPUP_OVERLAY_LEVEL`].
#[derive(Clone, PartialEq)]
pub struct DownloadDetailsLayer;

impl Component for DownloadDetailsLayer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let details_state = try_use_download_details_state();
        let mut measured_height = use_state(|| 500.0f32);
        let mut now_tick = use_state(current_unix_seconds);

        // Live 1-second clock while open so `WaitingToRetry` countdowns tick smoothly in real time.
        use_hook({
            move || {
                spawn_in_window(async move {
                    loop {
                        timer(Duration::from_secs(1)).await;
                        if let Some(ds) = details_state
                            && ds.is_open()
                        {
                            now_tick.set(current_unix_seconds());
                        }
                    }
                });
            }
        });

        let open_id = details_state.and_then(|s| *s.open_id.read());
        let open_seq = details_state.map(|s| *s.open_seq.read()).unwrap_or(0);
        let current_download =
            open_id.and_then(|id| core.model().read().downloads.iter().find(|d| d.id == id).cloned());
        let cached_download = use_last_some(&current_download);

        let Some(download) = cached_download else {
            return rect().into_element();
        };

        let is_open = current_download.is_some();
        let anchor = details_state.and_then(|s| s.row_anchors.read().get(&download.id).copied());
        let win_size = *Platform::get().current_window().root_size.read();
        let win_tuple = (win_size.width.max(640.0), win_size.height.max(480.0));
        let max_h = max_popup_height(win_tuple.1, 18.0, 620.0);
        let effective_h = measured_height.read().min(max_h);
        let origin = compute_details_popover_origin(anchor, (DETAILS_POPOVER_WIDTH, effective_h), win_tuple);

        let backdrop_core = core.clone();
        let esc_core = core.clone();
        let now_unix = *now_tick.read();

        PopupPresence::anchored(is_open, origin)
            .open_seq(open_seq)
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
            .on_backdrop_mouse_down(move |_| {
                if let Some(ds) = details_state {
                    ds.close();
                }
                backdrop_core.invoke_or_log(Command::DownloadCloseDetails);
            })
            .on_escape(move |_| {
                if let Some(ds) = details_state {
                    ds.close();
                }
                esc_core.invoke_or_log(Command::DownloadCloseDetails);
            })
            .child(
                rect()
                    .on_sized(move |e: Event<SizedEventData>| {
                        let h = e.area.height();
                        if h > 40.0 && (*measured_height.peek() - h).abs() > 2.0 {
                            measured_height.set(h);
                        }
                    })
                    .child(if download.kind == zendia_browser_core::model::DownloadKind::Torrent {
                        let close_core = core.clone();
                        super::torrent_details::TorrentDetailsCard {
                            download,
                            on_close: EventHandler::new(move |_| {
                                if let Some(ds) = details_state {
                                    ds.close();
                                }
                                close_core.invoke_or_log(Command::DownloadCloseDetails);
                            }),
                        }
                        .into_element()
                    } else {
                        DownloadDetailsCard {
                            download,
                            now_unix,
                            max_height: max_h,
                        }
                        .into_element()
                    }),
            )
            .into_element()
    }
}

#[derive(Clone, PartialEq)]
struct DownloadDetailsCard {
    download: Download,
    now_unix: u64,
    max_height: f32,
}

impl Component for DownloadDetailsCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let details_state = try_use_download_details_state();

        let mut tracked_id = use_state(|| self.download.id);
        let mut selected_algo = use_state(|| {
            self.download
                .checksum
                .as_ref()
                .map(|c| c.algorithm)
                .unwrap_or(ChecksumAlgorithm::Sha256)
        });
        let expected_input = use_state(|| {
            self.download
                .checksum
                .as_ref()
                .and_then(|c| c.expected_hex.clone())
                .unwrap_or_default()
        });
        let mut log_expanded = use_state(|| false);

        // Pulse animation for active worker write-heads on the segment bar.
        let is_transferring = matches!(
            self.download.status,
            DownloadStatus::InProgress | DownloadStatus::Probing | DownloadStatus::Verifying
        );
        let pulse_anim = use_animation_with_dependencies(&is_transferring, move |conf, active| {
            if *active {
                conf.on_creation(OnCreation::Run);
                conf.on_change(OnChange::Rerun);
                conf.on_finish(OnFinish::restart());
            } else {
                conf.on_creation(OnCreation::Finish);
                conf.on_change(OnChange::Finish);
            }
            AnimNum::new(0.0, 1.0)
                .duration(Duration::from_millis(1200))
                .ease(Ease::InOut)
        });
        let pulse_phase = pulse_anim.get().value().clamp(0.0, 1.0);

        if *tracked_id.peek() != self.download.id {
            tracked_id.set(self.download.id);
            let next_algo = self
                .download
                .checksum
                .as_ref()
                .map(|c| c.algorithm)
                .unwrap_or(ChecksumAlgorithm::Sha256);
            selected_algo.set(next_algo);
            let next_expected = self
                .download
                .checksum
                .as_ref()
                .and_then(|c| c.expected_hex.clone())
                .unwrap_or_default();
            let mut input_state = expected_input;
            input_state.set(next_expected);
        }

        let dl = &self.download;
        let download_id = dl.id;
        let is_dark = theme.scheme == ResolvedScheme::Dark;
        let section_bg = if is_dark {
            Color::from_argb(26, 255, 255, 255)
        } else {
            Color::from_argb(14, 0, 0, 0)
        };
        let subtle_border = theme.color(ThemeRole::BorderSubtle);

        // --- Header ---
        let (badge_text, badge_tone) = status_badge(dl, self.now_unix);
        let close_core = core.clone();
        let subtitle = header_progress_subtitle(dl, self.now_unix);

        let header = rect()
            .width(Size::fill())
            .padding(Gaps::new(13.0, 14.0, 10.0, 16.0))
            .spacing(4.0)
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(subtle_border),
            )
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
                                .color(theme.color(ThemeRole::Text)),
                        ),
                    )
                    .child(Pill::new(badge_text).tone(badge_tone))
                    .child(
                        IconButton::new("close", "Close details")
                            .size(26.0)
                            .icon_size(IconSize::Regular)
                            .on_press(move |_| {
                                if let Some(ds) = details_state {
                                    ds.close();
                                }
                                close_core.invoke_or_log(Command::DownloadCloseDetails);
                            }),
                    ),
            )
            .child(
                label()
                    .text(subtitle)
                    .font_size(11.5)
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis)
                    .color(match &dl.status {
                        DownloadStatus::Damaged { .. } | DownloadStatus::Failed { .. } => {
                            theme.color(ThemeRole::Danger)
                        }
                        _ => theme.color(ThemeRole::TextMuted),
                    }),
            );

        // --- 1. Live Segmented Progress Map ---
        let seg_count = dl.segments.len().max(1);
        let seg_summary = if dl.is_endless {
            "Live continuous stream · single connection".to_string()
        } else if dl.accepts_ranges == Some(false) {
            "Single stream (server does not support byte ranges)".to_string()
        } else {
            format!(
                "{seg_count} segment{} · {} / {} connections{}",
                if seg_count == 1 { "" } else { "s" },
                dl.connections_active,
                dl.connections_requested,
                dl.host_connection_limit
                    .filter(|&cap| cap < dl.connections_requested)
                    .map(|cap| format!(" (host cap {cap})"))
                    .unwrap_or_default()
            )
        };

        let seg_segments = dl.segments.clone();
        let seg_total = dl.total_bytes;
        let seg_received = dl.bytes_received;
        let seg_endless = dl.is_endless;
        let seg_damaged = matches!(dl.status, DownloadStatus::Damaged { .. });
        let accent_rgba = theme.rgba(ThemeRole::Accent);
        let danger_rgba = theme.rgba(ThemeRole::Danger);
        let seg_canvas = RenderCallback::new(move |ctx| {
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                paint_segment_map(
                    canvas,
                    ctx.size.width,
                    ctx.size.height,
                    &seg_segments,
                    seg_received,
                    seg_total,
                    seg_endless,
                    seg_damaged,
                    pulse_phase,
                    is_dark,
                    (accent_rgba.r, accent_rgba.g, accent_rgba.b),
                    (danger_rgba.r, danger_rgba.g, danger_rgba.b),
                );
            }
        });

        let segment_section = rect()
            .width(Size::fill())
            .padding(Gaps::new(9.0, 11.0, 9.0, 11.0))
            .corner_radius(CornerRadius::new_all(10.0))
            .background(section_bg)
            .spacing(6.0)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::SpaceBetween)
                    .cross_align(Alignment::center())
                    .child(
                        label()
                            .text("Segment Map")
                            .font_size(11.0)
                            .font_weight(FontWeight::BOLD)
                            .color(theme.color(ThemeRole::Text)),
                    )
                    .child(
                        label()
                            .text(seg_summary)
                            .font_size(10.5)
                            .color(theme.color(ThemeRole::TextMuted)),
                    ),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::px(20.0))
                    .corner_radius(CornerRadius::new_all(5.0))
                    .overflow(Overflow::Clip)
                    .background(Fill::Callback(seg_canvas)),
            );

        // --- 2. Throughput & 60s Sparkline ---
        let cur_speed_str = dl
            .speed_bytes_per_sec
            .filter(|&s| s > 0)
            .map(format_speed)
            .unwrap_or_else(|| "0 B/s".to_string());
        let avg_speed_str = dl
            .average_speed_bytes_per_sec
            .filter(|&s| s > 0)
            .map(format_speed)
            .unwrap_or_else(|| "—".to_string());
        let peak_bps = dl
            .speed_history
            .iter()
            .copied()
            .max()
            .or(dl.speed_bytes_per_sec)
            .unwrap_or(0);
        let peak_str = if peak_bps > 0 {
            format!("Peak {}", format_speed(peak_bps))
        } else {
            "60s window".to_string()
        };

        let spark_samples = dl.speed_history.clone();
        let spark_limit = dl.speed_limit_bytes_per_sec;
        let spark_canvas = RenderCallback::new(move |ctx| {
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                paint_speed_sparkline(
                    canvas,
                    ctx.size.width,
                    ctx.size.height,
                    &spark_samples,
                    spark_limit,
                    is_dark,
                    (accent_rgba.r, accent_rgba.g, accent_rgba.b),
                );
            }
        });

        let speed_section = rect()
            .width(Size::fill())
            .padding(Gaps::new(9.0, 11.0, 9.0, 11.0))
            .corner_radius(CornerRadius::new_all(10.0))
            .background(section_bg)
            .spacing(6.0)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::SpaceBetween)
                    .cross_align(Alignment::center())
                    .child(
                        rect()
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(10.0)
                            .child(
                                label()
                                    .text(format!("Now {cur_speed_str}"))
                                    .font_size(11.5)
                                    .font_weight(FontWeight::BOLD)
                                    .color(theme.color(ThemeRole::Text)),
                            )
                            .child(
                                label()
                                    .text(format!("Avg {avg_speed_str}"))
                                    .font_size(11.0)
                                    .color(theme.color(ThemeRole::TextMuted)),
                            ),
                    )
                    .child(
                        label()
                            .text(peak_str)
                            .font_size(10.5)
                            .color(theme.color(ThemeRole::TextMuted)),
                    ),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::px(42.0))
                    .corner_radius(CornerRadius::new_all(6.0))
                    .overflow(Overflow::Clip)
                    .background(Fill::Callback(spark_canvas)),
            );

        // --- 3. Connections & Bandwidth Limits ---
        let can_tune_conns = !dl.is_endless && dl.accepts_ranges != Some(false);
        let conn_chips: Vec<Element> = CONNECTION_PRESETS
            .into_iter()
            .map(|count| {
                let selected = dl.connections_requested == count;
                let chip_core = core.clone();
                KitChip::new(format!("{count}×"))
                    .key(count)
                    .selected(selected)
                    .disabled(!can_tune_conns)
                    .on_press(move |_| {
                        chip_core.invoke_or_log(Command::DownloadSetConnections {
                            download_id,
                            connections: count,
                        });
                    })
                    .into_element()
            })
            .collect();

        let limit_chips: Vec<Element> = SPEED_LIMIT_PRESETS
            .into_iter()
            .map(|(bps, text)| {
                let selected = dl.speed_limit_bytes_per_sec == bps;
                let chip_core = core.clone();
                KitChip::new(text)
                    .key(text)
                    .selected(selected)
                    .on_press(move |_| {
                        chip_core.invoke_or_log(Command::DownloadSetSpeedLimit {
                            download_id,
                            bytes_per_sec: bps,
                        });
                    })
                    .into_element()
            })
            .collect();

        let controls_section = rect()
            .width(Size::fill())
            .padding(Gaps::new(8.0, 11.0, 8.0, 11.0))
            .corner_radius(CornerRadius::new_all(10.0))
            .background(section_bg)
            .spacing(6.0)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::SpaceBetween)
                    .cross_align(Alignment::center())
                    .child(
                        label()
                            .text("Connections")
                            .font_size(11.0)
                            .font_weight(FontWeight::MEDIUM)
                            .color(theme.color(ThemeRole::TextMuted)),
                    )
                    .child(
                        rect()
                            .direction(Direction::Horizontal)
                            .spacing(4.0)
                            .children(conn_chips),
                    ),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::SpaceBetween)
                    .cross_align(Alignment::center())
                    .child(
                        label()
                            .text("Speed Cap")
                            .font_size(11.0)
                            .font_weight(FontWeight::MEDIUM)
                            .color(theme.color(ThemeRole::TextMuted)),
                    )
                    .child(
                        rect()
                            .direction(Direction::Horizontal)
                            .spacing(4.0)
                            .children(limit_chips),
                    ),
            );

        // --- 4. Server & Validators ---
        let resolved_url = dl.final_url.as_deref().unwrap_or(&dl.url);
        let display_source = format_display_url(resolved_url);
        let copy_url_core = core.clone();
        let (resume_badge_label, resume_badge_tone) = if dl.is_endless {
            ("Live stream", UiTone::Accent)
        } else {
            match dl.accepts_ranges {
                Some(true) => ("Resumable · 206", UiTone::Success),
                Some(false) => ("Single stream", UiTone::Warning),
                None => ("Pending probe", UiTone::Neutral),
            }
        };
        let ip_label = dl
            .server_ip
            .as_deref()
            .map(|ip| format!("IP {ip}"))
            .unwrap_or_else(|| "IP —".to_string());
        let validator_line = match (&dl.etag, &dl.last_modified) {
            (Some(etag), Some(lm)) => format!("ETag {etag} · {lm}"),
            (Some(etag), None) => format!("ETag {etag}"),
            (None, Some(lm)) => format!("Last-Modified {lm}"),
            (None, None) => "Validators: none advertised".to_string(),
        };

        let server_section = rect()
            .width(Size::fill())
            .padding(Gaps::new(8.0, 11.0, 8.0, 11.0))
            .corner_radius(CornerRadius::new_all(10.0))
            .background(section_bg)
            .spacing(4.0)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(6.0)
                    .child(Icon::new("globe").size(IconSize::Regular).role(ThemeRole::TextMuted))
                    .child(
                        rect().width(Size::flex(1.0)).overflow(Overflow::Clip).child(
                            label()
                                .text(display_source)
                                .font_size(11.0)
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis)
                                .color(theme.color(ThemeRole::Text)),
                        ),
                    )
                    .child(
                        IconButton::new("copy", "Copy download URL")
                            .size(22.0)
                            .icon_size(IconSize::Small)
                            .on_press(move |_| {
                                copy_url_core.invoke_or_log(Command::DownloadCopyLink { download_id });
                            }),
                    ),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::SpaceBetween)
                    .cross_align(Alignment::center())
                    .child(
                        label()
                            .text(ip_label)
                            .font_size(10.5)
                            .color(theme.color(ThemeRole::TextMuted)),
                    )
                    .child(Pill::new(resume_badge_label).tone(resume_badge_tone)),
            )
            .child(
                label()
                    .text(validator_line)
                    .font_size(10.5)
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis)
                    .color(theme.color(ThemeRole::TextMuted)),
            );

        // --- 5. Checksum Verification ---
        let active_algo = *selected_algo.read();
        let algo_chips: Vec<Element> = CHECKSUM_ALGORITHMS
            .into_iter()
            .map(|algo| {
                let is_sel = active_algo == algo;
                KitChip::new(algo.display_name())
                    .key(algo.as_str())
                    .selected(is_sel)
                    .on_press(move |_| selected_algo.set(algo))
                    .into_element()
            })
            .collect();

        let checksum_banner = dl.checksum.as_ref().and_then(|cs| {
            let computed = cs.computed_hex.as_deref()?;
            let short_comp = abbreviate_hex(computed);
            match cs.verified {
                Some(true) => Some(
                    rect()
                        .width(Size::fill())
                        .padding(Gaps::new(5.0, 8.0, 5.0, 8.0))
                        .corner_radius(CornerRadius::new_all(6.0))
                        .background(Color::from_argb(32, 46, 204, 113))
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(6.0)
                        .child(Icon::new("check").size(IconSize::Regular).role(ThemeRole::Success))
                        .child(
                            label()
                                .text(format!("{} verified · {short_comp}", cs.algorithm.display_name()))
                                .font_size(10.5)
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis)
                                .color(theme.color(ThemeRole::Text)),
                        )
                        .into_element(),
                ),
                Some(false) => {
                    let exp_short = cs
                        .expected_hex
                        .as_deref()
                        .map(abbreviate_hex)
                        .unwrap_or_else(|| "expected".to_string());
                    Some(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(5.0, 8.0, 5.0, 8.0))
                            .corner_radius(CornerRadius::new_all(6.0))
                            .background(Color::from_argb(38, 235, 87, 87))
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(6.0)
                            .child(Icon::new("warning").size(IconSize::Regular).role(ThemeRole::Danger))
                            .child(
                                label()
                                    .text(format!("Mismatch: got {short_comp}, expected {exp_short}"))
                                    .font_size(10.5)
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis)
                                    .color(theme.color(ThemeRole::Danger)),
                            )
                            .into_element(),
                    )
                }
                None => None,
            }
        });

        let can_run_verify = dl.simulated
            || dl.file_exists
            || matches!(dl.status, DownloadStatus::Completed | DownloadStatus::Damaged { .. });
        let verify_submit_core = core.clone();
        let verify_btn_core = core.clone();
        let input_bg = if is_dark {
            Color::from_argb(38, 0, 0, 0)
        } else {
            Color::from_argb(180, 255, 255, 255)
        };

        let checksum_section = rect()
            .width(Size::fill())
            .padding(Gaps::new(8.0, 11.0, 8.0, 11.0))
            .corner_radius(CornerRadius::new_all(10.0))
            .background(section_bg)
            .spacing(6.0)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::SpaceBetween)
                    .cross_align(Alignment::center())
                    .child(
                        label()
                            .text("Checksum")
                            .font_size(11.0)
                            .font_weight(FontWeight::BOLD)
                            .color(theme.color(ThemeRole::Text)),
                    )
                    .child(
                        rect()
                            .direction(Direction::Horizontal)
                            .spacing(3.0)
                            .children(algo_chips),
                    ),
            )
            .maybe_child(checksum_banner)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(6.0)
                    .child(
                        rect().width(Size::flex(1.0)).child(
                            TextField::new(expected_input)
                                .placeholder("Expected hex digest (optional)…")
                                .padding(Gaps::new(5.0, 8.0, 5.0, 8.0))
                                .corner_radius(CornerRadius::new_all(7.0))
                                .background(input_bg)
                                .focus_background(input_bg)
                                .border(subtle_border, 1.0)
                                .focus_border(theme.color(ThemeRole::Accent), 1.5)
                                .on_submit(move |val: String| {
                                    if can_run_verify {
                                        verify_submit_core.invoke_or_log(Command::DownloadVerify {
                                            download_id,
                                            algorithm: active_algo,
                                            expected: (!val.trim().is_empty()).then_some(val),
                                        });
                                    }
                                }),
                        ),
                    )
                    .child(
                        KitChip::new("Verify")
                            .icon("check")
                            .disabled(!can_run_verify)
                            .on_press(move |_| {
                                let raw = expected_input.peek().clone();
                                verify_btn_core.invoke_or_log(Command::DownloadVerify {
                                    download_id,
                                    algorithm: active_algo,
                                    expected: (!raw.trim().is_empty()).then_some(raw),
                                });
                            }),
                    ),
            );

        // --- 6. Expandable Diagnostic & Retry Log ---
        let is_log_expanded = *log_expanded.read();
        let total_logs = dl.log_entries.len();
        let visible_count = if is_log_expanded { 8 } else { 3 };
        let shown_logs: Vec<DownloadLogEntry> = dl
            .log_entries
            .iter()
            .rev()
            .take(visible_count)
            .cloned()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();

        let log_rows: Vec<Element> = if shown_logs.is_empty() {
            vec![
                label()
                    .text("No events recorded yet")
                    .font_size(10.5)
                    .color(theme.color(ThemeRole::TextMuted))
                    .into_element(),
            ]
        } else {
            shown_logs
                .into_iter()
                .enumerate()
                .map(|(idx, entry)| {
                    let dot_color = match entry.level {
                        DownloadLogLevel::Info => theme.color(ThemeRole::Accent),
                        DownloadLogLevel::Warning => Color::from_rgb(242, 169, 59),
                        DownloadLogLevel::Error => theme.color(ThemeRole::Danger),
                    };
                    let rel = format_relative_age(self.now_unix, entry.timestamp_unix);
                    rect()
                        .key(idx)
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(6.0)
                        .child(
                            rect()
                                .width(Size::px(5.0))
                                .height(Size::px(5.0))
                                .corner_radius(CornerRadius::new_all(3.0))
                                .background(dot_color),
                        )
                        .child(
                            rect().width(Size::flex(1.0)).overflow(Overflow::Clip).child(
                                label()
                                    .text(entry.message)
                                    .font_size(10.5)
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis)
                                    .color(theme.color(ThemeRole::TextMuted)),
                            ),
                        )
                        .child(
                            label()
                                .text(rel)
                                .font_size(10.0)
                                .color(theme.color(ThemeRole::TextMuted)),
                        )
                        .into_element()
                })
                .collect()
        };

        let log_section = rect()
            .width(Size::fill())
            .padding(Gaps::new(8.0, 11.0, 8.0, 11.0))
            .corner_radius(CornerRadius::new_all(10.0))
            .background(section_bg)
            .spacing(4.0)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::SpaceBetween)
                    .cross_align(Alignment::center())
                    .child(
                        label()
                            .text(format!("Activity Log ({total_logs})"))
                            .font_size(11.0)
                            .font_weight(FontWeight::BOLD)
                            .color(theme.color(ThemeRole::Text)),
                    )
                    .maybe_child((total_logs > 3).then(|| {
                        crate::ui::kit::PressWrap::new(Corners::Fixed(0.0))
                            .width(Size::auto())
                            // Lifts into glass while pressed, sized to the row (LiquidGlassEverywhere.md).
                            .child(
                                rect()
                                    .cursor(CursorIcon::Pointer)
                                    .on_press(move |_| {
                                        let next = !*log_expanded.peek();
                                        log_expanded.set(next);
                                    })
                                    .child(
                                        label()
                                            .text(if is_log_expanded { "Show less" } else { "Expand" })
                                            .font_size(10.5)
                                            .color(theme.color(ThemeRole::Accent)),
                                    ),
                            )
                    })),
            )
            .children(log_rows);

        // --- 7. Contextual Action Footer ---
        let mut footer_buttons: Vec<Element> = Vec::new();

        if can_stop_keep(dl) {
            let sk_core = core.clone();
            footer_buttons.push(
                KitChip::new("Stop and keep")
                    .icon("check")
                    .selected(true)
                    .on_press(move |_| {
                        sk_core.invoke_or_log(Command::DownloadStopKeep { download_id });
                    })
                    .into_element(),
            );
        }
        if can_pause(dl) {
            let pause_core = core.clone();
            footer_buttons.push(
                KitChip::new("Pause")
                    .icon("pause")
                    .on_press(move |_| {
                        pause_core.invoke_or_log(Command::DownloadPause { download_id });
                    })
                    .into_element(),
            );
        }
        if can_resume(dl) {
            let resume_core = core.clone();
            footer_buttons.push(
                KitChip::new("Resume")
                    .icon("play")
                    .selected(true)
                    .on_press(move |_| {
                        resume_core.invoke_or_log(Command::DownloadResume { download_id });
                    })
                    .into_element(),
            );
        }
        if can_retry(dl) && !needs_start_over(dl) {
            let retry_core = core.clone();
            footer_buttons.push(
                KitChip::new("Retry")
                    .icon("reload")
                    .selected(true)
                    .on_press(move |_| {
                        retry_core.invoke_or_log(Command::DownloadRetry { download_id });
                    })
                    .into_element(),
            );
        }
        if can_start_over(dl) {
            let so_core = core.clone();
            let highlight = needs_start_over(dl);
            footer_buttons.push(
                KitChip::new("Start over")
                    .icon("reload")
                    .selected(highlight)
                    .on_press(move |_| {
                        so_core.invoke_or_log(Command::DownloadStartOver { download_id });
                    })
                    .into_element(),
            );
        }
        if can_cancel(dl) {
            let cancel_core = core.clone();
            footer_buttons.push(
                KitChip::new("Cancel")
                    .icon("close")
                    .on_press(move |_| {
                        cancel_core.invoke_or_log(Command::DownloadCancel { download_id });
                    })
                    .into_element(),
            );
        }
        if has_file(dl) || (matches!(dl.status, DownloadStatus::Damaged { .. }) && dl.file_exists) {
            let folder_core = core.clone();
            footer_buttons.push(
                KitChip::new("Open Folder")
                    .icon("folder")
                    .on_press(move |_| {
                        folder_core.invoke_or_log(Command::DownloadShowInFolder { download_id });
                    })
                    .into_element(),
            );
        }

        let footer = rect()
            .width(Size::fill())
            .padding(Gaps::new(10.0, 14.0, 12.0, 14.0))
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(subtle_border),
            )
            .direction(Direction::Horizontal)
            .content(Content::wrap())
            .spacing(6.0)
            .children(footer_buttons);

        let _ = self.max_height;

        GlassPanel::new()
            .width(Size::px(DETAILS_POPOVER_WIDTH))
            .padding(Gaps::new_all(0.0))
            .spacing(0.0)
            .corner_radius(16.0)
            .child(header)
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(9.0, 14.0, 9.0, 14.0))
                    .spacing(7.0)
                    .child(segment_section)
                    .child(speed_section)
                    .child(controls_section)
                    .child(server_section)
                    .child(checksum_section)
                    .child(log_section),
            )
            .child(footer)
            .into_element()
    }
}

fn status_badge(dl: &Download, now_unix: u64) -> (String, UiTone) {
    match &dl.status {
        DownloadStatus::Queued => ("Queued".to_string(), UiTone::Neutral),
        DownloadStatus::Probing => ("Probing".to_string(), UiTone::Accent),
        DownloadStatus::InProgress => {
            if dl.is_endless {
                ("Live Stream".to_string(), UiTone::Accent)
            } else {
                ("Active".to_string(), UiTone::Accent)
            }
        }
        DownloadStatus::Paused => ("Paused".to_string(), UiTone::Warning),
        DownloadStatus::Verifying => ("Verifying".to_string(), UiTone::Accent),
        DownloadStatus::WaitingToRetry { retry_at_unix, .. } => {
            let secs = retry_at_unix.saturating_sub(now_unix);
            (format!("Retry in {secs}s"), UiTone::Warning)
        }
        DownloadStatus::Completed => {
            if dl.checksum.as_ref().and_then(|c| c.verified) == Some(true) {
                ("Verified".to_string(), UiTone::Success)
            } else {
                ("Completed".to_string(), UiTone::Success)
            }
        }
        DownloadStatus::Damaged { .. } => ("Damaged".to_string(), UiTone::Danger),
        DownloadStatus::Failed { .. } => ("Failed".to_string(), UiTone::Danger),
        DownloadStatus::Cancelled => ("Canceled".to_string(), UiTone::Neutral),
    }
}

fn header_progress_subtitle(dl: &Download, now_unix: u64) -> String {
    match &dl.status {
        DownloadStatus::WaitingToRetry { retry_at_unix, attempt } => {
            let secs = retry_at_unix.saturating_sub(now_unix);
            let prog = format_transfer_bytes(dl.bytes_received, dl.total_bytes);
            format!("{prog} · Retrying in {secs}s (attempt {attempt})")
        }
        DownloadStatus::Damaged { reason } => {
            let size = format_bytes(dl.total_bytes.unwrap_or(dl.bytes_received));
            format!("{size} · {reason}")
        }
        DownloadStatus::Failed { reason } => {
            let prog = format_transfer_bytes(dl.bytes_received, dl.total_bytes);
            format!("{prog} · {reason}")
        }
        _ if dl.is_endless => {
            let mut parts = vec![format_bytes(dl.bytes_received)];
            if let Some(speed) = dl.speed_bytes_per_sec.filter(|&s| s > 0) {
                parts.push(format_speed(speed));
            }
            parts.push("Unknown length".to_string());
            parts.join(" · ")
        }
        _ => {
            let mut parts = vec![format_transfer_bytes(dl.bytes_received, dl.total_bytes)];
            if let Some(total) = dl.total_bytes.filter(|&t| t > 0) {
                let pct = ((dl.bytes_received as f64 / total as f64) * 100.0).clamp(0.0, 100.0);
                parts.push(format!("{pct:.0}%"));
                if dl.status == DownloadStatus::InProgress
                    && let Some(speed) = dl.speed_bytes_per_sec.filter(|&s| s > 0)
                    && let Some(eta) = format_time_left(dl.bytes_received, total, speed)
                {
                    parts.push(format!("{eta} left"));
                }
            }
            parts.join(" · ")
        }
    }
}

fn abbreviate_hex(hex: &str) -> String {
    let trimmed = hex.trim();
    if trimmed.len() <= 16 {
        trimmed.to_string()
    } else {
        format!("{}…{}", &trimmed[..8], &trimmed[trimmed.len() - 6..])
    }
}

fn format_relative_age(now_unix: u64, ts_unix: u64) -> String {
    if ts_unix == 0 || now_unix <= ts_unix {
        return "now".to_string();
    }
    let delta = now_unix - ts_unix;
    if delta < 60 {
        format!("{delta}s ago")
    } else if delta < 3600 {
        format!("{}m ago", delta / 60)
    } else {
        format!("{}h ago", delta / 3600)
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_segment_map(
    canvas: &Canvas,
    width: f32,
    height: f32,
    segments: &[DownloadSegment],
    bytes_received: u64,
    total_bytes: Option<u64>,
    is_endless: bool,
    is_damaged: bool,
    pulse_phase: f32,
    is_dark: bool,
    accent_rgb: (u8, u8, u8),
    danger_rgb: (u8, u8, u8),
) {
    if width <= 1.0 || height <= 1.0 {
        return;
    }

    let track_bg = if is_dark {
        SkColor::from_argb(64, 255, 255, 255)
    } else {
        SkColor::from_argb(34, 0, 0, 0)
    };
    let mut bg_paint = Paint::default();
    bg_paint.set_anti_alias(true);
    bg_paint.set_style(PaintStyle::Fill);
    bg_paint.set_color(track_bg);
    canvas.draw_rect(SkRect::from_xywh(0.0, 0.0, width, height), &bg_paint);

    let base_rgb = if is_damaged { danger_rgb } else { accent_rgb };

    // Endless / unknown-size stream: render animated streaming stripes across the bar.
    let Some(total) = total_bytes.filter(|&t| t > 0 && !is_endless) else {
        let mut fill_paint = Paint::default();
        fill_paint.set_anti_alias(true);
        fill_paint.set_style(PaintStyle::Fill);
        fill_paint.set_color(SkColor::from_argb(120, base_rgb.0, base_rgb.1, base_rgb.2));
        canvas.draw_rect(SkRect::from_xywh(0.0, 0.0, width, height), &fill_paint);

        let stripe_w = 34.0f32;
        let stride = 60.0f32;
        let shift = pulse_phase * stride;
        let mut stripe_paint = Paint::default();
        stripe_paint.set_anti_alias(true);
        stripe_paint.set_style(PaintStyle::Fill);
        stripe_paint.set_color(SkColor::from_argb(215, base_rgb.0, base_rgb.1, base_rgb.2));
        let mut x = -stride + shift;
        while x < width + stride {
            canvas.draw_rect(SkRect::from_xywh(x, 0.0, stripe_w, height), &stripe_paint);
            x += stride;
        }
        return;
    };

    if segments.is_empty() {
        let frac = (bytes_received as f64 / total as f64).clamp(0.0, 1.0) as f32;
        let mut fill_paint = Paint::default();
        fill_paint.set_anti_alias(true);
        fill_paint.set_style(PaintStyle::Fill);
        fill_paint.set_color(SkColor::from_argb(225, base_rgb.0, base_rgb.1, base_rgb.2));
        canvas.draw_rect(SkRect::from_xywh(0.0, 0.0, width * frac, height), &fill_paint);
        return;
    }

    let tri = 1.0 - (2.0 * pulse_phase - 1.0).abs();
    let pulse_alpha = (185.0 + 70.0 * tri) as u8;
    let divider_color = if is_dark {
        SkColor::from_argb(170, 18, 20, 26)
    } else {
        SkColor::from_argb(190, 255, 255, 255)
    };
    let mut divider_paint = Paint::default();
    divider_paint.set_anti_alias(true);
    divider_paint.set_style(PaintStyle::Fill);
    divider_paint.set_color(divider_color);

    for (idx, seg) in segments.iter().enumerate() {
        let seg_end = seg.end.unwrap_or(total).min(total);
        if seg.start >= seg_end {
            continue;
        }
        let x0 = ((seg.start as f64 / total as f64) * width as f64) as f32;
        let x1 = ((seg_end as f64 / total as f64) * width as f64) as f32;
        let filled_end = seg.start.saturating_add(seg.received).min(seg_end);
        let xf = ((filled_end as f64 / total as f64) * width as f64) as f32;

        // Subtle worker-claimed background tint for active segments' remaining region.
        if seg.active && xf < x1 {
            let tint = worker_tint_rgb(base_rgb, seg.worker_id.unwrap_or(idx as u32));
            let mut claim_paint = Paint::default();
            claim_paint.set_anti_alias(true);
            claim_paint.set_style(PaintStyle::Fill);
            claim_paint.set_color(SkColor::from_argb(45, tint.0, tint.1, tint.2));
            canvas.draw_rect(SkRect::from_xywh(xf, 0.0, (x1 - xf).max(1.0), height), &claim_paint);
        }

        // Filled portion of segment `[start, start + received)`.
        if xf > x0 {
            let rgb = if seg.active && !is_damaged {
                worker_tint_rgb(base_rgb, seg.worker_id.unwrap_or(idx as u32))
            } else {
                base_rgb
            };
            let mut fill_paint = Paint::default();
            fill_paint.set_anti_alias(true);
            fill_paint.set_style(PaintStyle::Fill);
            fill_paint.set_color(SkColor::from_argb(232, rgb.0, rgb.1, rgb.2));
            canvas.draw_rect(SkRect::from_xywh(x0, 0.0, (xf - x0).max(1.2), height), &fill_paint);
        }

        // Glowing active worker write-head cursor at `xf`.
        if seg.active && filled_end < seg_end {
            let mut head_paint = Paint::default();
            head_paint.set_anti_alias(true);
            head_paint.set_style(PaintStyle::Fill);
            head_paint.set_color(SkColor::from_argb(pulse_alpha, 255, 255, 255));
            let head_x = (xf - 1.2).clamp(x0, (x1 - 2.4).max(x0));
            canvas.draw_rect(SkRect::from_xywh(head_x, 0.0, 2.4, height), &head_paint);
        }

        // Segment split boundary marker.
        if idx > 0 && x0 > 1.0 && x0 < width - 1.0 {
            canvas.draw_rect(SkRect::from_xywh(x0 - 0.75, 0.0, 1.5, height), &divider_paint);
        }
    }
}

fn worker_tint_rgb(base: (u8, u8, u8), worker_id: u32) -> (u8, u8, u8) {
    // Subtle per-worker luminance/hue offset around the theme accent so adjacent workers are visually distinct.
    let shift: i16 = match worker_id % 4 {
        0 => 0,
        1 => 18,
        2 => -14,
        _ => 28,
    };
    (
        (i16::from(base.0) + shift).clamp(24, 248) as u8,
        (i16::from(base.1) + shift / 2).clamp(24, 248) as u8,
        (i16::from(base.2) - shift / 2).clamp(24, 248) as u8,
    )
}

fn paint_speed_sparkline(
    canvas: &Canvas,
    width: f32,
    height: f32,
    samples: &[u64],
    speed_limit: Option<u64>,
    is_dark: bool,
    accent_rgb: (u8, u8, u8),
) {
    if width <= 2.0 || height <= 2.0 {
        return;
    }

    let bg = if is_dark {
        SkColor::from_argb(38, 0, 0, 0)
    } else {
        SkColor::from_argb(18, 0, 0, 0)
    };
    let mut bg_paint = Paint::default();
    bg_paint.set_style(PaintStyle::Fill);
    bg_paint.set_color(bg);
    canvas.draw_rect(SkRect::from_xywh(0.0, 0.0, width, height), &bg_paint);

    // Subtle mid-height guide line.
    let mut grid_paint = Paint::default();
    grid_paint.set_style(PaintStyle::Stroke);
    grid_paint.set_stroke_width(1.0);
    grid_paint.set_color(if is_dark {
        SkColor::from_argb(26, 255, 255, 255)
    } else {
        SkColor::from_argb(22, 0, 0, 0)
    });
    canvas.draw_line(
        SkPoint::new(0.0, height * 0.5),
        SkPoint::new(width, height * 0.5),
        &grid_paint,
    );

    if samples.is_empty() {
        return;
    }

    let max_sample = samples.iter().copied().chain(speed_limit).max().unwrap_or(1).max(1) as f64 * 1.12;
    let pad_top = 4.0f32;
    let pad_bottom = 3.0f32;
    let plot_h = (height - pad_top - pad_bottom).max(4.0);

    // Right-align onto a 60-slot 1-second timeline.
    let slots = 60usize;
    let count = samples.len().min(slots);
    let start_slot = slots - count;
    let step_x = width / (slots.saturating_sub(1).max(1) as f32);

    let point_for = |idx: usize, val: u64| -> SkPoint {
        let slot = start_slot + idx;
        let x = slot as f32 * step_x;
        let norm = (val as f64 / max_sample).clamp(0.0, 1.0) as f32;
        let y = pad_top + plot_h * (1.0 - norm);
        SkPoint::new(x, y)
    };

    let mut line_pb = PathBuilder::new();
    let mut area_pb = PathBuilder::new();
    let first_pt = point_for(0, samples[samples.len() - count]);
    line_pb.move_to(first_pt);
    area_pb.move_to(SkPoint::new(first_pt.x, height));
    area_pb.line_to(first_pt);

    let mut last_pt = first_pt;
    for i in 1..count {
        let pt = point_for(i, samples[samples.len() - count + i]);
        line_pb.line_to(pt);
        area_pb.line_to(pt);
        last_pt = pt;
    }
    if count == 1 {
        let right_pt = SkPoint::new(width, first_pt.y);
        line_pb.line_to(right_pt);
        area_pb.line_to(right_pt);
        last_pt = right_pt;
    }
    area_pb.line_to(SkPoint::new(last_pt.x, height));
    area_pb.close();

    let mut area_paint = Paint::default();
    area_paint.set_anti_alias(true);
    area_paint.set_style(PaintStyle::Fill);
    area_paint.set_color(SkColor::from_argb(58, accent_rgb.0, accent_rgb.1, accent_rgb.2));
    canvas.draw_path(&area_pb.detach(), &area_paint);

    let mut stroke_paint = Paint::default();
    stroke_paint.set_anti_alias(true);
    stroke_paint.set_style(PaintStyle::Stroke);
    stroke_paint.set_stroke_width(1.8);
    stroke_paint.set_stroke_cap(PaintCap::Round);
    stroke_paint.set_color(SkColor::from_argb(235, accent_rgb.0, accent_rgb.1, accent_rgb.2));
    canvas.draw_path(&line_pb.detach(), &stroke_paint);

    if let Some(limit) = speed_limit.filter(|&l| l > 0) {
        let norm = (limit as f64 / max_sample).clamp(0.0, 1.0) as f32;
        let ly = pad_top + plot_h * (1.0 - norm);
        let mut cap_paint = Paint::default();
        cap_paint.set_anti_alias(true);
        cap_paint.set_style(PaintStyle::Stroke);
        cap_paint.set_stroke_width(1.1);
        cap_paint.set_color(SkColor::from_argb(165, 242, 169, 59));
        canvas.draw_line(SkPoint::new(0.0, ly), SkPoint::new(width, ly), &cap_paint);
    }
}
