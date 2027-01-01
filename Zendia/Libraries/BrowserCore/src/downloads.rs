/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Library Downloads section logic: file classification, search and filter predicates, day grouping, human-readable
//! transfer formatting, and row context menus.

pub mod add;
pub mod archives;
pub mod batch;
pub mod categories;
pub mod debrid;
pub mod finish;
pub mod geo;
pub mod grabber;
pub mod grabber_requests;
pub mod queues;
pub mod rss;
pub mod scheduler;
pub mod torrents;
pub mod video;

use crate::history::day_index;
use crate::menus::ResolvedMenuItem;
use crate::model::{
    ChecksumAlgorithm, Download, DownloadChecksum, DownloadError, DownloadErrorKind, DownloadId, DownloadLogEntry,
    DownloadLogLevel, DownloadOwner, DownloadSegment, DownloadStatus,
};
use jiff::tz::TimeZone;
use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds in one day (`86_400`).
pub const SECS_PER_DAY: u64 = 86_400;

/// File-type filter groups offered by the Downloads filter panel, in Zen's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DownloadFileGroup {
    Images,
    Video,
    Audio,
    Documents,
    Archives,
    Apps,
}

impl DownloadFileGroup {
    pub const ALL: [DownloadFileGroup; 6] = [
        DownloadFileGroup::Images,
        DownloadFileGroup::Video,
        DownloadFileGroup::Audio,
        DownloadFileGroup::Documents,
        DownloadFileGroup::Archives,
        DownloadFileGroup::Apps,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Images => "images",
            Self::Video => "video",
            Self::Audio => "audio",
            Self::Documents => "documents",
            Self::Archives => "archives",
            Self::Apps => "apps",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Images => "Images",
            Self::Video => "Video",
            Self::Audio => "Audio",
            Self::Documents => "Documents",
            Self::Archives => "Archives",
            Self::Apps => "Apps",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|group| group.id() == id)
    }
}

/// Exclusive recency filter offered by the Downloads filter panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DownloadWhenFilter {
    Today,
    ThisWeek,
    ThisMonth,
}

impl DownloadWhenFilter {
    pub const ALL: [DownloadWhenFilter; 3] = [
        DownloadWhenFilter::Today,
        DownloadWhenFilter::ThisWeek,
        DownloadWhenFilter::ThisMonth,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Today => "today",
            Self::ThisWeek => "week",
            Self::ThisMonth => "month",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Today => "Today",
            Self::ThisWeek => "This Week",
            Self::ThisMonth => "This Month",
        }
    }

    pub fn days(self) -> u64 {
        match self {
            Self::Today => 1,
            Self::ThisWeek => 7,
            Self::ThisMonth => 30,
        }
    }
}

/// Active search query and filter chips for the Downloads section.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DownloadFilter {
    pub query: String,
    pub file_groups: Vec<DownloadFileGroup>,
    pub when: Option<DownloadWhenFilter>,
}

impl DownloadFilter {
    pub fn is_active(&self) -> bool {
        !self.query.trim().is_empty() || !self.file_groups.is_empty() || self.when.is_some()
    }

    pub fn active_filter_count(&self) -> usize {
        self.file_groups.len() + usize::from(self.when.is_some())
    }
}

/// Downloads belonging to a single calendar day, ordered newest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadDayGroup<'a> {
    pub label: String,
    /// The day in local time, as [`crate::history::day_index`] counts.
    pub day_index: i64,
    pub downloads: Vec<&'a Download>,
}

/// Returns the current Unix timestamp in seconds.
pub fn current_unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(1_764_100_000)
}

/// Extracts the lowercased extension of `file_name` (without the leading dot), or an empty string if none exists.
pub fn extension_of(file_name: &str) -> String {
    let leaf = file_name.rsplit(['/', '\\']).next().unwrap_or(file_name);
    match leaf.rfind('.') {
        Some(dot) if dot > 0 && dot + 1 < leaf.len() => leaf[dot + 1..].to_ascii_lowercase(),
        _ => String::new(),
    }
}

/// Classifies `file_name` into one of Zen's Downloads filter groups.
pub fn file_group_of(file_name: &str) -> Option<DownloadFileGroup> {
    match extension_of(file_name).as_str() {
        "jpg" | "jpeg" | "jpe" | "png" | "gif" | "webp" | "avif" | "bmp" | "ico" | "icns" | "svg" | "heic" | "heif"
        | "jxl" | "tif" | "tiff" | "cr2" | "cr3" | "nef" | "arw" | "dng" | "raf" | "orf" | "rw2" => {
            Some(DownloadFileGroup::Images)
        }
        "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi" | "wmv" | "flv" | "mpg" | "mpeg" | "mpe" | "3gp" | "3g2"
        | "ogv" | "mts" | "m2ts" => Some(DownloadFileGroup::Video),
        "mp3" | "wav" | "flac" | "aac" | "m4a" | "ogg" | "opus" | "wma" | "aiff" | "weba" => {
            Some(DownloadFileGroup::Audio)
        }
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "md" | "rtf" | "odt" | "ods" | "odp"
        | "csv" | "epub" | "pages" | "numbers" | "key" => Some(DownloadFileGroup::Documents),
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "tgz" | "zst" => Some(DownloadFileGroup::Archives),
        "dmg" | "pkg" | "exe" | "msi" | "app" | "deb" | "rpm" | "appimage" | "apk" | "jar" => {
            Some(DownloadFileGroup::Apps)
        }
        _ => None,
    }
}

/// Returns whether Skia/Freya can directly render a raster thumbnail for `file_name`.
pub fn can_draw_thumbnail(file_name: &str) -> bool {
    matches!(
        extension_of(file_name).as_str(),
        "jpg" | "jpeg" | "jpe" | "png" | "gif" | "webp" | "bmp" | "ico"
    )
}

/// Returns whether a download has a completed file present on disk.
pub fn has_file(download: &Download) -> bool {
    download.status == DownloadStatus::Completed && download.file_exists
}

/// Returns whether a download is still active or paused with partial data.
pub fn is_pending(download: &Download) -> bool {
    matches!(
        download.status,
        DownloadStatus::Queued
            | DownloadStatus::Probing
            | DownloadStatus::InProgress
            | DownloadStatus::Paused
            | DownloadStatus::Verifying
            | DownloadStatus::WaitingToRetry { .. }
    )
}

/// Returns whether a download is actively transferring, probing, or verifying.
pub fn is_active_transfer(download: &Download) -> bool {
    matches!(
        download.status,
        DownloadStatus::Probing
            | DownloadStatus::InProgress
            | DownloadStatus::Verifying
            | DownloadStatus::WaitingToRetry { .. }
    )
}

/// Returns whether a download can be paused.
///
/// Endless live streams expose `"Stop and keep"` (`can_stop_keep`) rather than `"Pause"`.
pub fn can_pause(download: &Download) -> bool {
    !download.is_endless
        && matches!(
            download.status,
            DownloadStatus::Queued
                | DownloadStatus::Probing
                | DownloadStatus::InProgress
                | DownloadStatus::WaitingToRetry { .. }
        )
}

/// Whether a finished torrent is being shared with others; pausing it stops that.
pub fn is_seeding(download: &Download) -> bool {
    has_all_in_phase(download, zendia_download_protocol::torrent::TorrentPhase::Seeding)
}

/// Whether a finished torrent's sharing is paused; resuming it goes on.
pub fn is_seeding_paused(download: &Download) -> bool {
    has_all_in_phase(download, zendia_download_protocol::torrent::TorrentPhase::Paused)
}

fn has_all_in_phase(download: &Download, phase: zendia_download_protocol::torrent::TorrentPhase) -> bool {
    download.status == DownloadStatus::Completed
        && download.torrent.as_ref().is_some_and(|torrent| torrent.phase == phase)
}

/// Returns whether an endless/live stream can be stopped while keeping all bytes received so far.
pub fn can_stop_keep(download: &Download) -> bool {
    download.is_endless && matches!(download.status, DownloadStatus::InProgress | DownloadStatus::Probing)
}

/// Returns whether a download can be resumed.
pub fn can_resume(download: &Download) -> bool {
    download.status == DownloadStatus::Paused
}

/// Returns whether a download can be retried.
pub fn can_retry(download: &Download) -> bool {
    let retryable_state = matches!(
        download.status,
        DownloadStatus::Failed { .. } | DownloadStatus::Damaged { .. } | DownloadStatus::Cancelled
    );
    retryable_state && (download.owner == DownloadOwner::Engine || download.simulated)
}

/// Returns whether a download can discard partial state and start over from byte 0.
pub fn can_start_over(download: &Download) -> bool {
    let eligible = matches!(
        download.status,
        DownloadStatus::Failed { .. }
            | DownloadStatus::Damaged { .. }
            | DownloadStatus::Paused
            | DownloadStatus::Cancelled
    );
    eligible && (download.owner == DownloadOwner::Engine || download.simulated)
}

/// Returns whether `"Start over"` is the primary recovery action (`Damaged` or `FileChanged`).
pub fn needs_start_over(download: &Download) -> bool {
    matches!(download.status, DownloadStatus::Damaged { .. })
        || download.error_info.as_ref().is_some_and(|err| {
            matches!(
                err.kind,
                DownloadErrorKind::FileChanged | DownloadErrorKind::Damaged | DownloadErrorKind::ChecksumMismatch
            )
        })
}

/// Returns whether a download can be cancelled.
pub fn can_cancel(download: &Download) -> bool {
    matches!(
        download.status,
        DownloadStatus::Queued
            | DownloadStatus::Probing
            | DownloadStatus::InProgress
            | DownloadStatus::Paused
            | DownloadStatus::WaitingToRetry { .. }
    )
}

/// Returns whether a download is finished (completed, failed, damaged, or cancelled) and eligible for Clear Finished.
pub fn is_finished(download: &Download) -> bool {
    matches!(
        download.status,
        DownloadStatus::Completed
            | DownloadStatus::Failed { .. }
            | DownloadStatus::Damaged { .. }
            | DownloadStatus::Cancelled
    )
}

/// Progress fraction in `0.0..=1.0`, or `None` when total size is unknown.
pub fn progress_fraction(download: &Download) -> Option<f32> {
    let total = download.total_bytes.filter(|total| *total > 0)?;
    Some((download.bytes_received as f64 / total as f64).clamp(0.0, 1.0) as f32)
}

/// Aggregate progress across all active downloads in `0.0..=1.0`, or `None` when no download is active.
pub fn aggregate_active_progress(downloads: &[Download]) -> Option<f32> {
    let mut active_count = 0usize;
    let mut received_total: u128 = 0;
    let mut size_total: u128 = 0;
    for dl in downloads {
        if !is_active_transfer(dl) {
            continue;
        }
        active_count += 1;
        if let Some(total) = dl.total_bytes.filter(|t| *t > 0) {
            received_total += u128::from(dl.bytes_received.min(total));
            size_total += u128::from(total);
        }
    }
    if active_count == 0 {
        return None;
    }
    if size_total > 0 {
        Some((received_total as f64 / size_total as f64).clamp(0.0, 1.0) as f32)
    } else {
        Some(0.25)
    }
}

/// Returns whether `download` matches `filter` at reference timestamp `now_unix`.
pub fn matches_filter(download: &Download, filter: &DownloadFilter, now_unix: u64) -> bool {
    if !filter.file_groups.is_empty() {
        let Some(group) = file_group_of(&download.filename) else {
            return false;
        };
        if !filter.file_groups.contains(&group) {
            return false;
        }
    }

    if let Some(when) = filter.when {
        let cutoff = now_unix.saturating_sub(when.days() * SECS_PER_DAY);
        if download.updated_at_unix < cutoff {
            return false;
        }
    }

    let query = filter.query.trim().to_ascii_lowercase();
    if !query.is_empty() {
        let name_match = download.filename.to_ascii_lowercase().contains(&query);
        let url_match = download.url.to_ascii_lowercase().contains(&query);
        if !name_match && !url_match {
            return false;
        }
    }

    true
}

/// Filters downloads, orders newest first, and groups them by calendar day in `tz` relative to `now_unix`.
pub fn group_downloads_by_day<'a>(
    downloads: &'a [Download],
    filter: &DownloadFilter,
    now_unix: u64,
    tz: &TimeZone,
) -> Vec<DownloadDayGroup<'a>> {
    let mut matching: Vec<&'a Download> = downloads
        .iter()
        .filter(|download| matches_filter(download, filter, now_unix))
        .collect();
    matching.sort_by(|a, b| {
        b.updated_at_unix
            .cmp(&a.updated_at_unix)
            .then_with(|| b.id.0.cmp(&a.id.0))
    });

    let today_index = day_index(now_unix, tz);
    let mut buckets: BTreeMap<i64, Vec<&'a Download>> = BTreeMap::new();
    for download in matching {
        let day = if download.updated_at_unix == 0 {
            today_index
        } else {
            day_index(download.updated_at_unix, tz)
        };
        buckets.entry(day).or_default().push(download);
    }

    buckets
        .into_iter()
        .rev()
        .map(|(day_index, items)| DownloadDayGroup {
            label: format_day_heading(day_index, today_index),
            day_index,
            downloads: items,
        })
        .collect()
}

/// Formats a day index as `"Today"`, `"Yesterday"`, or a calendar date such as `"Nov 23, 2026"`.
pub fn format_day_heading(day_index: i64, today_index: i64) -> String {
    if day_index >= today_index {
        return "Today".to_string();
    }
    if today_index - day_index == 1 {
        return "Yesterday".to_string();
    }
    let (year, month, day) = civil_from_days(day_index);
    let month_name = match month {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        _ => "Dec",
    };
    format!("{month_name} {day}, {year}")
}

/// Converts days since 1970-01-01 to `(year, month, day)` using Howard Hinnant's civil calendar algorithm.
pub fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (year, m as u32, d as u32)
}

/// Formats a byte count into value and unit (`(1.2, "MB")`).
pub fn split_byte_units(bytes: u64) -> (String, &'static str) {
    const KB: f64 = 1_000.0;
    const MB: f64 = 1_000_000.0;
    const GB: f64 = 1_000_000_000.0;

    if bytes < 1_000 {
        (bytes.to_string(), "B")
    } else if (bytes as f64) < MB {
        (format_compact_decimal(bytes as f64 / KB), "KB")
    } else if (bytes as f64) < GB {
        (format_compact_decimal(bytes as f64 / MB), "MB")
    } else {
        (format_compact_decimal(bytes as f64 / GB), "GB")
    }
}

fn format_compact_decimal(value: f64) -> String {
    if value >= 100.0 {
        format!("{value:.0}")
    } else {
        let s = format!("{value:.1}");
        s.strip_suffix(".0").unwrap_or(&s).to_string()
    }
}

/// Formats a byte count such as `"2.5 MB"` or `"640 KB"`.
pub fn format_bytes(bytes: u64) -> String {
    let (value, unit) = split_byte_units(bytes);
    format!("{value} {unit}")
}

/// Formats a transfer rate such as `"3.2 MB/s"`.
pub fn format_speed(bytes_per_sec: u64) -> String {
    let (value, unit) = split_byte_units(bytes_per_sec);
    format!("{value} {unit}/s")
}

/// Formats remaining transfer time such as `"1m 14s"` or `"28s"`.
pub fn format_time_left(bytes_received: u64, total_bytes: u64, speed_bps: u64) -> Option<String> {
    if speed_bps == 0 || bytes_received >= total_bytes {
        return None;
    }
    let remaining_secs = (total_bytes - bytes_received).div_ceil(speed_bps);
    if remaining_secs < 60 {
        Some(format!("{remaining_secs}s"))
    } else if remaining_secs < 3_600 {
        let mins = remaining_secs / 60;
        let secs = remaining_secs % 60;
        if secs > 0 {
            Some(format!("{mins}m {secs}s"))
        } else {
            Some(format!("{mins}m"))
        }
    } else {
        let hours = remaining_secs / 3_600;
        let mins = (remaining_secs % 3_600) / 60;
        if mins > 0 {
            Some(format!("{hours}h {mins}m"))
        } else {
            Some(format!("{hours}h"))
        }
    }
}

/// Formats the progress segment (`"156/420 MB"` or `"640 KB/2.4 MB"`).
pub fn format_transfer_bytes(bytes_received: u64, total_bytes: Option<u64>) -> String {
    let (cur_val, cur_unit) = split_byte_units(bytes_received);
    match total_bytes.filter(|t| *t > 0) {
        Some(total) => {
            let (tot_val, tot_unit) = split_byte_units(total);
            if cur_unit == tot_unit {
                format!("{cur_val}/{tot_val} {tot_unit}")
            } else {
                format!("{cur_val} {cur_unit}/{tot_val} {tot_unit}")
            }
        }
        None => format!("{cur_val} {cur_unit}"),
    }
}

/// Strips the scheme, optional `www.` prefix, and trailing slash for hover URL display.
pub fn format_display_url(url: &str) -> String {
    let stripped = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    let stripped = stripped.strip_prefix("www.").unwrap_or(stripped);
    stripped.trim_end_matches('/').to_string()
}

/// Extracts the bare host name from a download URL.
pub fn display_host(url: &str) -> String {
    let cleaned = format_display_url(url);
    cleaned.split('/').next().unwrap_or("").to_string()
}

/// A torrent row's subtitle: how much is here, the transfer speed while downloading, and its seeding state.
fn torrent_status_line(download: &Download, info: &torrents::TorrentInfo) -> String {
    use zendia_download_protocol::torrent::TorrentPhase;
    if download.status == DownloadStatus::Cancelled {
        return "Canceled".to_string();
    }
    let mut parts = Vec::new();
    match info.phase {
        TorrentPhase::Downloading => {
            parts.push(format_transfer_bytes(download.bytes_received, download.total_bytes));
            if let Some(speed) = download.speed_bytes_per_sec.filter(|s| *s > 0) {
                parts.push(format_speed(speed));
                if let Some(total) = download.total_bytes
                    && let Some(eta) = format_time_left(download.bytes_received, total, speed)
                {
                    parts.push(eta);
                }
            }
        }
        TorrentPhase::FetchingMetadata | TorrentPhase::Checking | TorrentPhase::Error => {}
        _ => {
            if let Some(total) = download.total_bytes.filter(|t| *t > 0) {
                parts.push(format_bytes(total));
            }
        }
    }
    if let DownloadStatus::Failed { reason } = &download.status {
        parts.push(reason.clone());
    } else if let Some(state) = torrents::row_status_text(download) {
        parts.push(state);
    }
    parts.join(" · ")
}

/// Formats the status subtitle under a download's filename, matching Zen's Downloads section.
pub fn format_status_line(download: &Download, now_unix: u64, tz: &TimeZone) -> String {
    if let Some(info) = download.torrent.as_ref() {
        return torrent_status_line(download, info);
    }
    if download.status == DownloadStatus::Completed
        && let Some(archive) = download.archive.as_ref()
    {
        return archive.summary();
    }
    match &download.status {
        DownloadStatus::Queued => "Queued".to_string(),
        DownloadStatus::Probing => {
            if download.open_when_done {
                "Opens when finished".to_string()
            } else {
                "Starting…".to_string()
            }
        }
        DownloadStatus::InProgress => {
            if download.open_when_done {
                return "Opens when finished".to_string();
            }
            if download.is_endless {
                let mut parts = vec![format_transfer_bytes(download.bytes_received, None)];
                if let Some(speed) = download.speed_bytes_per_sec.filter(|s| *s > 0) {
                    parts.push(format_speed(speed));
                }
                parts.push("Live stream".to_string());
                return parts.join(" · ");
            }
            let mut parts = vec![format_transfer_bytes(download.bytes_received, download.total_bytes)];
            if let Some(speed) = download.speed_bytes_per_sec.filter(|s| *s > 0) {
                parts.push(format_speed(speed));
                if let Some(total) = download.total_bytes
                    && let Some(eta) = format_time_left(download.bytes_received, total, speed)
                {
                    parts.push(eta);
                }
            }
            if download.owner == DownloadOwner::Page {
                parts.push("Saved by page".to_string());
            }
            parts.join(" · ")
        }
        DownloadStatus::Verifying => "Verifying checksum…".to_string(),
        DownloadStatus::WaitingToRetry { retry_at_unix, attempt } => {
            let secs = retry_at_unix.saturating_sub(now_unix);
            if secs > 0 {
                format!("Retrying in {secs}s · attempt {attempt}")
            } else {
                format!("Retrying · attempt {attempt}")
            }
        }
        DownloadStatus::Paused => {
            let progress = format_transfer_bytes(download.bytes_received, download.total_bytes);
            format!("Paused · {progress}")
        }
        DownloadStatus::Completed => {
            if !download.file_exists {
                return "File moved or missing".to_string();
            }
            let mut parts = Vec::new();
            let size = download.total_bytes.unwrap_or(download.bytes_received);
            if size > 0 {
                parts.push(format_bytes(size));
            }
            if download.owner == DownloadOwner::Page {
                parts.push("Saved by page".to_string());
            } else {
                let host = display_host(&download.url);
                if !host.is_empty() {
                    parts.push(host);
                }
            }
            if download.updated_at_unix > 0 {
                parts.push(format_day_heading(
                    day_index(download.updated_at_unix, tz),
                    day_index(now_unix, tz),
                ));
            }
            if parts.is_empty() {
                "Completed".to_string()
            } else {
                parts.join(" · ")
            }
        }
        DownloadStatus::Failed { reason } => {
            if reason.trim().is_empty() {
                "Failed".to_string()
            } else {
                format!("Failed · {}", reason.trim())
            }
        }
        DownloadStatus::Damaged { reason } => {
            if reason.trim().is_empty() {
                "Damaged".to_string()
            } else {
                format!("Damaged · {}", reason.trim())
            }
        }
        DownloadStatus::Cancelled => "Canceled".to_string(),
    }
}

/// Builds the context menu entries for a download row.
pub fn build_download_context_menu(download: &Download) -> Vec<ResolvedMenuItem> {
    build_download_context_menu_with_queues(download, &[])
}

/// The row menu with a "Move to Queue" submenu listing `queues` (id and name).
pub fn build_download_context_menu_with_queues(
    download: &Download,
    queues: &[(String, String)],
) -> Vec<ResolvedMenuItem> {
    let id = download.id.0.to_string();
    let mut items = Vec::new();

    let action_item = |item_id: &str, label: String, cmd: &str, icon: &str, enabled: bool, with_id: bool| {
        let mut item = ResolvedMenuItem::action(item_id, label, cmd).with_enabled(enabled);
        item.icon = Some(icon.to_string());
        if with_id {
            item = item.with_arg("download_id", id.clone());
        }
        item
    };

    if can_stop_keep(download) {
        items.push(action_item(
            "download.ctx.stop_keep",
            "Stop and Keep".to_string(),
            "download.stop_keep",
            "stop",
            true,
            true,
        ));
    }
    if can_pause(download) {
        items.push(action_item(
            "download.ctx.pause",
            "Pause".to_string(),
            "download.pause",
            "pause",
            true,
            true,
        ));
    }
    if can_resume(download) {
        items.push(action_item(
            "download.ctx.resume",
            "Resume".to_string(),
            "download.resume",
            "play",
            true,
            true,
        ));
    }
    if needs_start_over(download) && can_start_over(download) {
        items.push(action_item(
            "download.ctx.start_over",
            "Start Over".to_string(),
            "download.start_over",
            "reset",
            true,
            true,
        ));
    } else if can_retry(download) {
        items.push(action_item(
            "download.ctx.retry",
            "Retry Download".to_string(),
            "download.retry",
            "retry",
            true,
            true,
        ));
    }
    if can_cancel(download) {
        items.push(action_item(
            "download.ctx.cancel",
            "Cancel Download".to_string(),
            "download.cancel",
            "close",
            true,
            true,
        ));
    }

    let file_available = has_file(download);
    items.push(action_item(
        "download.ctx.open",
        format!("Open {}", download.filename),
        "download.open",
        "open-app",
        file_available,
        true,
    ));
    items.push(action_item(
        "download.ctx.show",
        "Show in Folder".to_string(),
        "download.show_in_folder",
        "folder",
        file_available,
        true,
    ));
    if file_available && archives::is_archive(&download.filename) {
        use archives::ArchivePhase;
        let phase = download.archive.as_ref().map(|a| &a.phase);
        let busy = download.archive.as_ref().is_some_and(|a| a.busy());
        if busy {
            items.push(action_item(
                "download.ctx.archive_cancel",
                "Stop Working on the Archive".to_string(),
                "download.archive.cancel",
                "close",
                true,
                true,
            ));
        } else {
            items.push(action_item(
                "download.ctx.extract",
                "Extract".to_string(),
                "download.archive.extract",
                "extract",
                true,
                true,
            ));
            items.push(action_item(
                "download.ctx.archive_test",
                "Test Archive".to_string(),
                "download.archive.test",
                "check",
                true,
                true,
            ));
        }
        if matches!(phase, Some(ArchivePhase::Damaged { entries }) if !entries.is_empty()) {
            items.push(action_item(
                "download.ctx.archive_repair",
                "Fetch Damaged Parts Again".to_string(),
                "download.archive.repair",
                "tool",
                matches!(download.kind, crate::model::DownloadKind::Http),
                true,
            ));
        }
        if matches!(phase, Some(ArchivePhase::NeedPassword { .. })) {
            items.push(action_item(
                "download.ctx.archive_password",
                "Enter Archive Password…".to_string(),
                "download.archive.ask_password",
                "key",
                true,
                true,
            ));
        }
    }
    items.push(action_item(
        "download.ctx.details",
        "Download Details…".to_string(),
        "download.open_details",
        "info",
        true,
        true,
    ));
    items.push(action_item(
        "download.ctx.properties",
        "Properties…".to_string(),
        "download.properties.open",
        "sliders",
        true,
        true,
    ));
    if !queues.is_empty() && !is_finished(download) {
        let current = download
            .queue_id
            .clone()
            .unwrap_or_else(|| queues::MAIN_QUEUE.to_string());
        let mut submenu = ResolvedMenuItem::action("download.ctx.queue", "Move to Queue", "")
            .with_kind(zendia_module_api::contributions::MenuEntryKind::Submenu);
        submenu.icon = Some("queue".to_string());
        submenu.children = queues
            .iter()
            .map(|(qid, qname)| {
                ResolvedMenuItem::action(
                    format!("download.ctx.queue.{qid}"),
                    qname.clone(),
                    "download.queue.assign",
                )
                .with_arg("download_ids", format!("[{}]", download.id.0))
                .with_arg("queue_id", qid.clone())
                .with_enabled(*qid != current)
            })
            .collect();
        items.push(submenu);
    }
    if is_finished(download)
        || matches!(
            download.status,
            DownloadStatus::Failed { .. } | DownloadStatus::Cancelled
        )
    {
        items.push(action_item(
            "download.ctx.redownload",
            "Download Again".to_string(),
            "download.redownload",
            "downloads",
            true,
            true,
        ));
    }
    items.push(ResolvedMenuItem::separator("download.ctx.sep.1"));
    items.push(action_item(
        "download.ctx.copy_link",
        "Copy Download Link".to_string(),
        "download.copy_link",
        "link",
        true,
        true,
    ));
    items.push(ResolvedMenuItem::separator("download.ctx.sep.2"));
    items.push(action_item(
        "download.ctx.remove",
        "Remove from List".to_string(),
        "download.remove",
        "remove",
        true,
        true,
    ));
    items.push(
        action_item(
            "download.ctx.trash",
            "Delete File…".to_string(),
            "download.delete",
            "delete",
            file_available,
            true,
        )
        .with_arg("with_file", "true"),
    );
    items.push(action_item(
        "download.ctx.clear_finished",
        "Clear Finished Downloads".to_string(),
        "download.clear_finished",
        "remove",
        true,
        false,
    ));

    items
}

/// Builds the menu of queues to move `downloads` to, from the bar shown while several are selected.
pub fn build_queue_picker_menu(downloads: &[DownloadId], queues: &[(String, String)]) -> Vec<ResolvedMenuItem> {
    let ids: Vec<String> = downloads.iter().map(|id| id.0.to_string()).collect();
    let ids = format!("[{}]", ids.join(","));
    queues
        .iter()
        .map(|(id, name)| {
            ResolvedMenuItem::action(format!("bulk.queue.{id}"), name, "download.queue.assign")
                .with_arg("download_ids", ids.clone())
                .with_arg("queue_id", id)
                .with_icon("queue")
        })
        .collect()
}

/// Builds the context menu opened by right-clicking the Downloads tab in the library rail.
pub fn build_downloads_tab_context_menu() -> Vec<ResolvedMenuItem> {
    let mut clear_all = ResolvedMenuItem::action(
        "library.downloads.clear_all",
        "Clear Finished Downloads",
        "download.clear_finished",
    );
    clear_all.icon = Some("delete".to_string());
    vec![clear_all]
}

/// Builds a mixed-state download list spanning multiple days for the gallery fixtures.
pub fn sample_mixed_downloads(now_unix: u64, sample_image_path: Option<String>) -> Vec<Download> {
    let today = now_unix;
    let yesterday = now_unix.saturating_sub(SECS_PER_DAY + 3_600);
    let four_days_ago = now_unix.saturating_sub(4 * SECS_PER_DAY + 1_800);

    vec![
        Download {
            id: DownloadId(101),
            filename: "zendia-linux-x86_64.tar.gz".to_string(),
            url: "https://releases.zendia.org/nightly/zendia-linux-x86_64.tar.gz".to_string(),
            bytes_received: 54_800_000,
            total_bytes: Some(88_400_000),
            status: DownloadStatus::InProgress,
            target_path: Some("/home/user/Downloads/zendia-linux-x86_64.tar.gz".to_string()),
            speed_bytes_per_sec: Some(4_200_000),
            updated_at_unix: today,
            file_exists: true,
            open_when_done: false,
            simulated: false,
            ..Download::default()
        },
        Download {
            id: DownloadId(102),
            filename: "design-assets-v3.zip".to_string(),
            url: "https://cdn.zendia.org/kits/design-assets-v3.zip".to_string(),
            bytes_received: 18_400_000,
            total_bytes: Some(48_000_000),
            status: DownloadStatus::Paused,
            target_path: Some("/home/user/Downloads/design-assets-v3.zip".to_string()),
            speed_bytes_per_sec: None,
            updated_at_unix: today.saturating_sub(300),
            file_exists: true,
            open_when_done: false,
            simulated: false,
            ..Download::default()
        },
        Download {
            id: DownloadId(103),
            filename: "aurora-workspace.png".to_string(),
            url: "https://media.zendia.org/wallpapers/aurora-workspace.png".to_string(),
            bytes_received: 1_840_000,
            total_bytes: Some(1_840_000),
            status: DownloadStatus::Completed,
            target_path: sample_image_path,
            speed_bytes_per_sec: None,
            updated_at_unix: today.saturating_sub(1_200),
            file_exists: true,
            open_when_done: false,
            simulated: false,
            ..Download::default()
        },
        Download {
            id: DownloadId(104),
            filename: "ladybird-architecture.pdf".to_string(),
            url: "https://ladybird.org/docs/architecture.pdf".to_string(),
            bytes_received: 2_450_000,
            total_bytes: Some(2_450_000),
            status: DownloadStatus::Completed,
            target_path: Some("/home/user/Downloads/ladybird-architecture.pdf".to_string()),
            speed_bytes_per_sec: None,
            updated_at_unix: today.saturating_sub(5_400),
            file_exists: true,
            open_when_done: false,
            simulated: false,
            ..Download::default()
        },
        Download {
            id: DownloadId(105),
            filename: "nightly-build-2026.appimage".to_string(),
            url: "https://builds.zendia.org/nightly-build-2026.appimage".to_string(),
            bytes_received: 12_100_000,
            total_bytes: Some(96_000_000),
            status: DownloadStatus::Failed {
                reason: "Network error".to_string(),
            },
            target_path: Some("/home/user/Downloads/nightly-build-2026.appimage".to_string()),
            speed_bytes_per_sec: None,
            updated_at_unix: yesterday,
            file_exists: false,
            open_when_done: false,
            simulated: false,
            ..Download::default()
        },
        Download {
            id: DownloadId(106),
            filename: "raw-capture-04.mp4".to_string(),
            url: "https://clips.zendia.org/raw-capture-04.mp4".to_string(),
            bytes_received: 6_200_000,
            total_bytes: Some(64_000_000),
            status: DownloadStatus::Cancelled,
            target_path: Some("/home/user/Downloads/raw-capture-04.mp4".to_string()),
            speed_bytes_per_sec: None,
            updated_at_unix: yesterday.saturating_sub(1_800),
            file_exists: false,
            open_when_done: false,
            simulated: false,
            ..Download::default()
        },
        Download {
            id: DownloadId(107),
            filename: "release-checklist.md".to_string(),
            url: "https://docs.zendia.org/release-checklist.md".to_string(),
            bytes_received: 18_400,
            total_bytes: Some(18_400),
            status: DownloadStatus::Completed,
            target_path: Some("/home/user/Downloads/release-checklist.md".to_string()),
            speed_bytes_per_sec: None,
            updated_at_unix: four_days_ago,
            file_exists: false,
            open_when_done: false,
            simulated: false,
            ..Download::default()
        },
    ]
}

/// Builds the D1 gallery fixture (`details-active-segments`) showcasing an 8-connection segmented transfer
/// with dynamic tail splitting, 60-second throughput sparkline, and server validator metadata.
pub fn sample_d1_active_segments_downloads(now_unix: u64) -> Vec<Download> {
    let total = 4_820_000_000u64;
    let slice = total / 8;
    let segments = vec![
        DownloadSegment {
            index: 0,
            start: 0,
            end: Some(slice),
            received: slice,
            active: false,
            worker_id: None,
        },
        DownloadSegment {
            index: 1,
            start: slice,
            end: Some(slice * 2),
            received: (slice as f64 * 0.84) as u64,
            active: true,
            worker_id: Some(1),
        },
        DownloadSegment {
            index: 2,
            start: slice * 2,
            end: Some(slice * 3),
            received: slice,
            active: false,
            worker_id: None,
        },
        DownloadSegment {
            index: 3,
            start: slice * 3,
            end: Some(slice * 4),
            received: (slice as f64 * 0.62) as u64,
            active: true,
            worker_id: Some(3),
        },
        DownloadSegment {
            index: 4,
            start: slice * 4,
            end: Some(slice * 4 + slice / 2),
            received: (slice as f64 * 0.44) as u64,
            active: true,
            worker_id: Some(4),
        },
        DownloadSegment {
            index: 5,
            start: slice * 4 + slice / 2,
            end: Some(slice * 5),
            received: (slice as f64 * 0.31) as u64,
            active: true,
            worker_id: Some(0),
        },
        DownloadSegment {
            index: 6,
            start: slice * 5,
            end: Some(slice * 6),
            received: (slice as f64 * 0.71) as u64,
            active: true,
            worker_id: Some(5),
        },
        DownloadSegment {
            index: 7,
            start: slice * 6,
            end: Some(slice * 6 + slice / 2),
            received: (slice as f64 * 0.46) as u64,
            active: true,
            worker_id: Some(6),
        },
        DownloadSegment {
            index: 8,
            start: slice * 6 + slice / 2,
            end: Some(slice * 7),
            received: (slice as f64 * 0.28) as u64,
            active: true,
            worker_id: Some(2),
        },
        DownloadSegment {
            index: 9,
            start: slice * 7,
            end: Some(total),
            received: (slice as f64 * 0.58) as u64,
            active: true,
            worker_id: Some(7),
        },
    ];
    let bytes_received: u64 = segments.iter().map(|s| s.received).sum();
    let speed_history: Vec<u64> = (0..60u64)
        .map(|i| {
            let ramp = (i as f64 / 12.0).min(1.0);
            let phase_a = ((i % 16) as i64 - 8).abs() - 4;
            let phase_b = ((i % 10) as i64 - 5).abs() - 2;
            let wave = phase_a * 1_450_000 + phase_b * 920_000;
            let base = (66_000_000.0 * (0.35 + 0.65 * ramp)) as i64;
            (base + wave).max(8_000_000) as u64
        })
        .collect();

    vec![
        Download {
            id: DownloadId(201),
            filename: "ubuntu-26.04-desktop-amd64.iso".to_string(),
            url: "https://releases.ubuntu.com/26.04/ubuntu-26.04-desktop-amd64.iso".to_string(),
            final_url: Some(
                "https://mirror.hetzner.com/ubuntu-releases/26.04/ubuntu-26.04-desktop-amd64.iso".to_string(),
            ),
            origin_url: Some("https://releases.ubuntu.com/26.04/ubuntu-26.04-desktop-amd64.iso".to_string()),
            bytes_received,
            total_bytes: Some(total),
            status: DownloadStatus::InProgress,
            target_path: Some("/home/user/Downloads/ubuntu-26.04-desktop-amd64.iso".to_string()),
            target_folder: Some("/home/user/Downloads".to_string()),
            speed_bytes_per_sec: Some(68_400_000),
            average_speed_bytes_per_sec: Some(61_200_000),
            speed_history,
            speed_limit_bytes_per_sec: None,
            updated_at_unix: now_unix,
            added_at_unix: now_unix.saturating_sub(48),
            file_exists: false,
            open_when_done: false,
            simulated: true,
            accepts_ranges: Some(true),
            etag: Some("\"6628f400-11f4a5000\"".to_string()),
            last_modified: Some("Thu, 26 Nov 2026 09:15:00 GMT".to_string()),
            connections_requested: 8,
            connections_active: 8,
            segments,
            eta_secs: Some((total - bytes_received) / 68_400_000),
            server_ip: Some("185.125.190.40".to_string()),
            log_entries: vec![
                DownloadLogEntry {
                    timestamp_unix: now_unix.saturating_sub(48),
                    level: DownloadLogLevel::Info,
                    message: "Probed 4.8 GB via mirror.hetzner.com (206 Partial Content, ETag present)".to_string(),
                },
                DownloadLogEntry {
                    timestamp_unix: now_unix.saturating_sub(47),
                    level: DownloadLogLevel::Info,
                    message: "Opened 8 persistent HTTP/1.1 keep-alive connections".to_string(),
                },
                DownloadLogEntry {
                    timestamp_unix: now_unix.saturating_sub(19),
                    level: DownloadLogLevel::Info,
                    message: "Worker #0 finished segment 0; split segment 4 tail at 2.7 GB".to_string(),
                },
                DownloadLogEntry {
                    timestamp_unix: now_unix.saturating_sub(8),
                    level: DownloadLogLevel::Info,
                    message: "Worker #2 finished segment 2; split segment 7 tail at 3.9 GB".to_string(),
                },
            ],
            ..Download::default()
        },
        Download {
            id: DownloadId(200),
            filename: "SHA256SUMS.gpg".to_string(),
            url: "https://releases.ubuntu.com/26.04/SHA256SUMS.gpg".to_string(),
            bytes_received: 833,
            total_bytes: Some(833),
            status: DownloadStatus::Completed,
            target_path: Some("/home/user/Downloads/SHA256SUMS.gpg".to_string()),
            updated_at_unix: now_unix.saturating_sub(120),
            added_at_unix: now_unix.saturating_sub(121),
            file_exists: true,
            simulated: true,
            ..Download::default()
        },
    ]
}

/// Builds the D1 gallery fixture (`details-waiting-retry`) showcasing `WaitingToRetry` live countdown,
/// learned per-host connection cap (`2 / 8`), and retry/backoff activity log.
pub fn sample_d1_waiting_retry_downloads(now_unix: u64) -> Vec<Download> {
    let total = 4_920_000_000u64;
    let half = total / 2;
    let segments = vec![
        DownloadSegment {
            index: 0,
            start: 0,
            end: Some(half),
            received: 920_000_000,
            active: false,
            worker_id: None,
        },
        DownloadSegment {
            index: 1,
            start: half,
            end: Some(total),
            received: 720_000_000,
            active: false,
            worker_id: None,
        },
    ];
    let mut speed_history: Vec<u64> = (0..52).map(|i| 28_000_000 + ((i % 5) * 1_400_000)).collect();
    speed_history.extend([14_200_000, 4_100_000, 0, 0, 0, 0, 0, 0]);

    vec![Download {
        id: DownloadId(202),
        filename: "weights-llama4-8b-q4_k_m.gguf".to_string(),
        url: "https://models.zendia.org/llm/weights-llama4-8b-q4_k_m.gguf".to_string(),
        final_url: Some("https://lfs-cdn.zendia.org/objects/9f/weights-llama4-8b-q4_k_m.gguf".to_string()),
        bytes_received: 1_640_000_000,
        total_bytes: Some(total),
        status: DownloadStatus::WaitingToRetry {
            retry_at_unix: now_unix + 7,
            attempt: 3,
        },
        target_path: Some("/home/user/Downloads/weights-llama4-8b-q4_k_m.gguf".to_string()),
        target_folder: Some("/home/user/Downloads".to_string()),
        speed_bytes_per_sec: None,
        average_speed_bytes_per_sec: Some(26_400_000),
        speed_history,
        updated_at_unix: now_unix,
        added_at_unix: now_unix.saturating_sub(74),
        file_exists: false,
        simulated: true,
        accepts_ranges: Some(true),
        etag: Some("\"sha256-9fa17b2c44d0\"".to_string()),
        last_modified: Some("Wed, 25 Nov 2026 18:40:00 GMT".to_string()),
        connections_requested: 8,
        connections_active: 0,
        host_connection_limit: Some(2),
        segments,
        server_ip: Some("104.18.32.114".to_string()),
        log_entries: vec![
            DownloadLogEntry {
                timestamp_unix: now_unix.saturating_sub(70),
                level: DownloadLogLevel::Warning,
                message: "HTTP 429 on extra worker — lowered learned host limit for lfs-cdn.zendia.org to 2"
                    .to_string(),
            },
            DownloadLogEntry {
                timestamp_unix: now_unix.saturating_sub(24),
                level: DownloadLogLevel::Warning,
                message: "Worker #1 stalled after 10s — reconnecting with 64 B overlap check".to_string(),
            },
            DownloadLogEntry {
                timestamp_unix: now_unix.saturating_sub(3),
                level: DownloadLogLevel::Warning,
                message: "HTTP 503 Service Unavailable (Retry-After: 10s) — retrying attempt 3".to_string(),
            },
        ],
        ..Download::default()
    }]
}

/// Builds the D1 gallery fixture (`details-damaged`) showcasing `DownloadStatus::Damaged` after a SHA-256 mismatch
/// where the completed file is preserved for inspection and `"Start over"` is offered.
pub fn sample_d1_damaged_downloads(now_unix: u64) -> Vec<Download> {
    let total = 2_180_000_000u64;
    let segments = vec![DownloadSegment {
        index: 0,
        start: 0,
        end: Some(total),
        received: total,
        active: false,
        worker_id: None,
    }];
    let speed_history: Vec<u64> = (0..60).map(|i| 44_000_000 + ((i % 7) * 1_800_000)).collect();

    vec![Download {
        id: DownloadId(203),
        filename: "fedora-workstation-44-x86_64.iso".to_string(),
        url: "https://mirror.zendia.org/fedora/44/fedora-workstation-44-x86_64.iso".to_string(),
        bytes_received: total,
        total_bytes: Some(total),
        status: DownloadStatus::Damaged {
            reason: "SHA-256 checksum mismatch".to_string(),
        },
        target_path: Some("/home/user/Downloads/fedora-workstation-44-x86_64.iso".to_string()),
        target_folder: Some("/home/user/Downloads".to_string()),
        average_speed_bytes_per_sec: Some(46_500_000),
        speed_history,
        updated_at_unix: now_unix,
        added_at_unix: now_unix.saturating_sub(52),
        finished_at_unix: Some(now_unix.saturating_sub(4)),
        file_exists: true,
        simulated: true,
        accepts_ranges: Some(true),
        etag: Some("\"81f09900-81ef5900\"".to_string()),
        connections_requested: 8,
        connections_active: 0,
        segments,
        server_ip: Some("152.19.134.142".to_string()),
        error_info: Some(DownloadError {
            kind: DownloadErrorKind::Damaged,
            message: "SHA-256 mismatch — file kept on disk for inspection".to_string(),
            retryable: true,
        }),
        checksum: Some(DownloadChecksum {
            algorithm: ChecksumAlgorithm::Sha256,
            expected_hex: Some("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".to_string()),
            computed_hex: Some("9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08".to_string()),
            verified: Some(false),
        }),
        log_entries: vec![
            DownloadLogEntry {
                timestamp_unix: now_unix.saturating_sub(50),
                level: DownloadLogLevel::Info,
                message: "Transferred 2.2 GB across 8 connections".to_string(),
            },
            DownloadLogEntry {
                timestamp_unix: now_unix.saturating_sub(6),
                level: DownloadLogLevel::Info,
                message: "Verifying SHA-256 digest against expected checksum…".to_string(),
            },
            DownloadLogEntry {
                timestamp_unix: now_unix.saturating_sub(4),
                level: DownloadLogLevel::Error,
                message: "Damaged: computed 9f86d081… != expected e3b0c442… (file kept on disk)".to_string(),
            },
        ],
        ..Download::default()
    }]
}

/// Builds the D1 gallery fixture (`details-endless`) showcasing an unknown-length live audio stream
/// with `"Stop and keep"` in place of `"Pause"`.
pub fn sample_d1_endless_downloads(now_unix: u64) -> Vec<Download> {
    let speed_history: Vec<u64> = (0..60).map(|i| 31_600 + ((i % 4) * 420)).collect();

    vec![Download {
        id: DownloadId(204),
        filename: "somafm-groovesalad-256k.mp3".to_string(),
        url: "https://ice4.somafm.com/groovesalad-256-mp3".to_string(),
        bytes_received: 18_420_000,
        total_bytes: None,
        status: DownloadStatus::InProgress,
        target_path: Some("/home/user/Downloads/somafm-groovesalad-256k.mp3".to_string()),
        target_folder: Some("/home/user/Downloads".to_string()),
        speed_bytes_per_sec: Some(32_000),
        average_speed_bytes_per_sec: Some(32_000),
        speed_history,
        updated_at_unix: now_unix,
        added_at_unix: now_unix.saturating_sub(575),
        file_exists: false,
        simulated: true,
        is_endless: true,
        accepts_ranges: Some(false),
        connections_requested: 1,
        connections_active: 1,
        server_ip: Some("173.239.76.148".to_string()),
        log_entries: vec![
            DownloadLogEntry {
                timestamp_unix: now_unix.saturating_sub(575),
                level: DownloadLogLevel::Info,
                message: "Live audio/mpeg stream detected (no Content-Length; single stream)".to_string(),
            },
            DownloadLogEntry {
                timestamp_unix: now_unix.saturating_sub(12),
                level: DownloadLogLevel::Info,
                message: "Streaming continuously — choose \"Stop and keep\" to save captured audio".to_string(),
            },
        ],
        ..Download::default()
    }]
}

/// Builds the D1 gallery fixture (`details-paused`) showcasing a paused multi-segment download with preserved
/// segment progress, `ETag`/`If-Range` validators, and `Resume` / `Start Over` controls.
pub fn sample_d1_paused_downloads(now_unix: u64) -> Vec<Download> {
    let total = 3_200_000_000u64;
    let quarter = total / 4;
    let segments = vec![
        DownloadSegment {
            index: 0,
            start: 0,
            end: Some(quarter),
            received: quarter,
            active: false,
            worker_id: None,
        },
        DownloadSegment {
            index: 1,
            start: quarter,
            end: Some(quarter * 2),
            received: 510_000_000,
            active: false,
            worker_id: None,
        },
        DownloadSegment {
            index: 2,
            start: quarter * 2,
            end: Some(quarter * 3),
            received: 640_000_000,
            active: false,
            worker_id: None,
        },
        DownloadSegment {
            index: 3,
            start: quarter * 3,
            end: Some(total),
            received: 290_000_000,
            active: false,
            worker_id: None,
        },
    ];
    let bytes_received: u64 = segments.iter().map(|s| s.received).sum();
    let mut speed_history: Vec<u64> = (0..48).map(|i| 38_000_000 + ((i % 6) * 1_900_000)).collect();
    speed_history.extend(std::iter::repeat_n(0, 12));

    vec![Download {
        id: DownloadId(205),
        filename: "blender-4.5.0-linux-x64.tar.xz".to_string(),
        url: "https://download.blender.org/release/Blender4.5/blender-4.5.0-linux-x64.tar.xz".to_string(),
        final_url: Some(
            "https://mirror.clarkson.edu/blender/release/Blender4.5/blender-4.5.0-linux-x64.tar.xz".to_string(),
        ),
        bytes_received,
        total_bytes: Some(total),
        status: DownloadStatus::Paused,
        target_path: Some("/home/user/Downloads/blender-4.5.0-linux-x64.tar.xz".to_string()),
        target_folder: Some("/home/user/Downloads".to_string()),
        average_speed_bytes_per_sec: Some(41_200_000),
        speed_history,
        speed_limit_bytes_per_sec: Some(10_000_000),
        updated_at_unix: now_unix.saturating_sub(15),
        added_at_unix: now_unix.saturating_sub(80),
        file_exists: false,
        simulated: true,
        accepts_ranges: Some(true),
        etag: Some("\"67a12bc0-bebc2000\"".to_string()),
        last_modified: Some("Tue, 24 Nov 2026 14:20:00 GMT".to_string()),
        connections_requested: 4,
        connections_active: 0,
        segments,
        server_ip: Some("128.153.145.19".to_string()),
        log_entries: vec![
            DownloadLogEntry {
                timestamp_unix: now_unix.saturating_sub(78),
                level: DownloadLogLevel::Info,
                message: "Started 4-connection ranged transfer (ETag & Last-Modified recorded)".to_string(),
            },
            DownloadLogEntry {
                timestamp_unix: now_unix.saturating_sub(15),
                level: DownloadLogLevel::Info,
                message: "Paused at 2.2 GB — saved atomic .zdl.json sidecar for 64 B overlap resume".to_string(),
            },
        ],
        ..Download::default()
    }]
}

/// Builds the D1 gallery fixture (`details-verified`) showcasing a completed download with a verified SHA-256 digest.
pub fn sample_d1_verified_downloads(now_unix: u64) -> Vec<Download> {
    let total = 1_420_000_000u64;
    let segments = vec![DownloadSegment {
        index: 0,
        start: 0,
        end: Some(total),
        received: total,
        active: false,
        worker_id: None,
    }];
    let speed_history: Vec<u64> = (0..60).map(|i| 52_000_000 + ((i % 5) * 2_200_000)).collect();
    let digest = "3a7bd3e2360a3d29eea436fcfb7e44c735d117c42d1c1835420b6b9942dd4f1b".to_string();

    vec![Download {
        id: DownloadId(206),
        filename: "rust-1.91.0-x86_64-unknown-linux-gnu.tar.xz".to_string(),
        url: "https://static.rust-lang.org/dist/rust-1.91.0-x86_64-unknown-linux-gnu.tar.xz".to_string(),
        bytes_received: total,
        total_bytes: Some(total),
        status: DownloadStatus::Completed,
        target_path: Some("/home/user/Downloads/rust-1.91.0-x86_64-unknown-linux-gnu.tar.xz".to_string()),
        target_folder: Some("/home/user/Downloads".to_string()),
        average_speed_bytes_per_sec: Some(56_400_000),
        speed_history,
        updated_at_unix: now_unix.saturating_sub(5),
        added_at_unix: now_unix.saturating_sub(31),
        finished_at_unix: Some(now_unix.saturating_sub(5)),
        file_exists: true,
        simulated: true,
        accepts_ranges: Some(true),
        etag: Some("\"54a36e00-191\"".to_string()),
        last_modified: Some("Thu, 26 Nov 2026 08:00:00 GMT".to_string()),
        connections_requested: 8,
        connections_active: 0,
        segments,
        server_ip: Some("18.239.94.82".to_string()),
        checksum: Some(DownloadChecksum {
            algorithm: ChecksumAlgorithm::Sha256,
            expected_hex: Some(digest.clone()),
            computed_hex: Some(digest),
            verified: Some(true),
        }),
        log_entries: vec![
            DownloadLogEntry {
                timestamp_unix: now_unix.saturating_sub(30),
                level: DownloadLogLevel::Info,
                message: "Transferred 1.4 GB across 8 HTTP/1.1 keep-alive workers".to_string(),
            },
            DownloadLogEntry {
                timestamp_unix: now_unix.saturating_sub(6),
                level: DownloadLogLevel::Info,
                message: "Applied server Last-Modified timestamp and renamed .zdl.part atomically".to_string(),
            },
            DownloadLogEntry {
                timestamp_unix: now_unix.saturating_sub(5),
                level: DownloadLogLevel::Info,
                message: "SHA-256 verified against expected digest (3a7bd3e2…dd4f1b)".to_string(),
            },
        ],
        ..Download::default()
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_now() -> u64 {
        // 2026-11-26 12:00:00 UTC
        1_795_694_400
    }

    #[test]
    fn classifies_file_groups_and_thumbnails() {
        assert_eq!(file_group_of("photo.PNG"), Some(DownloadFileGroup::Images));
        assert_eq!(file_group_of("clip.mkv"), Some(DownloadFileGroup::Video));
        assert_eq!(file_group_of("track.ogg"), Some(DownloadFileGroup::Audio));
        assert_eq!(file_group_of("spec.pdf"), Some(DownloadFileGroup::Documents));
        assert_eq!(file_group_of("archive.tar.gz"), Some(DownloadFileGroup::Archives));
        assert_eq!(file_group_of("installer.AppImage"), Some(DownloadFileGroup::Apps));
        assert_eq!(file_group_of("README"), None);

        assert!(can_draw_thumbnail("hero.png"));
        assert!(can_draw_thumbnail("photo.JPEG"));
        assert!(!can_draw_thumbnail("vector.svg"));
        assert!(!can_draw_thumbnail("raw.dng"));
    }

    #[test]
    fn groups_newest_first_by_day_and_filters_by_query_type_and_when() {
        let now = sample_now();
        let list = sample_mixed_downloads(now, None);
        let groups = group_downloads_by_day(&list, &DownloadFilter::default(), now, &TimeZone::UTC);
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[0].label, "Today");
        assert_eq!(groups[0].downloads.len(), 4);
        assert_eq!(groups[0].downloads[0].id, DownloadId(101));
        assert_eq!(groups[1].label, "Yesterday");
        assert_eq!(groups[1].downloads.len(), 2);
        assert_eq!(groups[2].downloads.len(), 1);

        let archive_filter = DownloadFilter {
            query: String::new(),
            file_groups: vec![DownloadFileGroup::Archives],
            when: None,
        };
        let archives = group_downloads_by_day(&list, &archive_filter, now, &TimeZone::UTC);
        assert_eq!(archives.len(), 1);
        assert_eq!(archives[0].downloads.len(), 2);

        let url_search = DownloadFilter {
            query: "ladybird.org".to_string(),
            file_groups: Vec::new(),
            when: None,
        };
        let found = group_downloads_by_day(&list, &url_search, now, &TimeZone::UTC);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].downloads[0].filename, "ladybird-architecture.pdf");

        let today_only = DownloadFilter {
            query: String::new(),
            file_groups: Vec::new(),
            when: Some(DownloadWhenFilter::Today),
        };
        let recent = group_downloads_by_day(&list, &today_only, now, &TimeZone::UTC);
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].label, "Today");
    }

    #[test]
    fn days_are_those_of_the_time_zone() {
        let berlin = TimeZone::get("Europe/Berlin").unwrap();
        // 2027-01-01 10:00 in Berlin, and a download that finished there at 00:30, when it was still December 31 in UTC.
        let now = 1_798_794_000;
        let mut download = sample_mixed_downloads(now, None).swap_remove(3);
        download.updated_at_unix = 1_798_759_800;
        assert!(format_status_line(&download, now, &berlin).ends_with("· Today"));
        assert!(format_status_line(&download, now, &TimeZone::UTC).ends_with("· Yesterday"));

        let list = [download];
        let label = |tz: &TimeZone| {
            group_downloads_by_day(&list, &DownloadFilter::default(), now, tz)[0]
                .label
                .clone()
        };
        assert_eq!(label(&berlin), "Today");
        assert_eq!(label(&TimeZone::UTC), "Yesterday");
    }

    #[test]
    fn formats_status_lines_and_transfer_units() {
        let now = sample_now();
        let list = sample_mixed_downloads(now, None);

        let in_progress = format_status_line(&list[0], now, &TimeZone::UTC);
        assert!(in_progress.contains("54.8/88.4 MB"));
        assert!(in_progress.contains("4.2 MB/s"));
        assert!(in_progress.contains("8s"));

        let paused = format_status_line(&list[1], now, &TimeZone::UTC);
        assert_eq!(paused, "Paused · 18.4/48 MB");

        let completed = format_status_line(&list[3], now, &TimeZone::UTC);
        assert_eq!(completed, "2.5 MB · ladybird.org · Today");

        let failed = format_status_line(&list[4], now, &TimeZone::UTC);
        assert_eq!(failed, "Failed · Network error");

        let cancelled = format_status_line(&list[5], now, &TimeZone::UTC);
        assert_eq!(cancelled, "Canceled");

        let missing = format_status_line(&list[6], now, &TimeZone::UTC);
        assert_eq!(missing, "File moved or missing");
    }

    #[test]
    fn context_menu_adapts_to_download_state() {
        let tab_menu = build_downloads_tab_context_menu();
        assert_eq!(tab_menu.len(), 1);
        assert_eq!(tab_menu[0].command, "download.clear_finished");

        let now = sample_now();
        let list = sample_mixed_downloads(now, None);
        let agg = aggregate_active_progress(&list).expect("sample has an active download");
        assert!(agg > 0.5 && agg < 0.7);
        assert_eq!(aggregate_active_progress(&list[1..]), None);

        let active_menu = build_download_context_menu(&list[0]);
        assert!(active_menu.iter().any(|i| i.command == "download.pause"));
        assert!(active_menu.iter().any(|i| i.command == "download.cancel"));
        assert!(!active_menu.iter().any(|i| i.command == "download.resume"));
        assert!(
            !active_menu
                .iter()
                .find(|i| i.command == "download.open")
                .unwrap()
                .enabled
        );

        let paused_menu = build_download_context_menu(&list[1]);
        assert!(paused_menu.iter().any(|i| i.command == "download.resume"));
        assert!(!paused_menu.iter().any(|i| i.command == "download.pause"));

        let done_menu = build_download_context_menu(&list[3]);
        assert!(done_menu.iter().find(|i| i.command == "download.open").unwrap().enabled);
        assert!(
            done_menu
                .iter()
                .find(|i| i.command == "download.show_in_folder")
                .unwrap()
                .enabled
        );

        let failed_menu = build_download_context_menu(&list[4]);
        assert!(failed_menu.iter().any(|i| i.command == "download.retry"));
    }
}
