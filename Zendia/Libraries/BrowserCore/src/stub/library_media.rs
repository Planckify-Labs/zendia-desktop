/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Downloads and Media library command handling, plus real [`DownloadSource`] routing and event ingestion.

use super::{StubBackend, StubState};
use crate::commands::{Command, CommandError, CommandResult};
use crate::download_source::build_download_spec_with_mtime;
use crate::downloads::{self, current_unix_seconds};
use crate::downloads_store::default_user_downloads_dir;
use crate::events::{Event, ViewRequest};
use crate::library_media::{
    self, materialize_sample_media, media_folder_label, media_from_downloads, merge_media_items,
};
use crate::model::{
    ChecksumAlgorithm, Download, DownloadChecksum, DownloadError, DownloadErrorKind, DownloadId, DownloadKind,
    DownloadLogEntry, DownloadLogLevel, DownloadOwner, DownloadSegment, DownloadStatus, LibraryMediaId,
};
use std::path::Path;
use zendia_download_protocol::{DownloadLifecycleState, FilenameChoice};

/// Sample templates cycled when `debug.sample_download` is invoked.
const SAMPLE_DOWNLOAD_TEMPLATES: &[(&str, &str, u64, u64)] = &[
    (
        "zendia-release-notes.pdf",
        "https://releases.zendia.org/docs/zendia-release-notes.pdf",
        4_200_000,
        1_120_000,
    ),
    (
        "aurora-workspace.png",
        "https://media.zendia.org/wallpapers/aurora-workspace.png",
        2_800_000,
        960_000,
    ),
    (
        "zendia-toolkit-0.9.zip",
        "https://cdn.zendia.org/packages/zendia-toolkit-0.9.zip",
        5_600_000,
        1_400_000,
    ),
    (
        "walkthrough-clip.mp4",
        "https://clips.zendia.org/walkthrough-clip.mp4",
        6_400_000,
        1_600_000,
    ),
];

pub(super) fn infer_filename_from_url_str(url: &str) -> String {
    let without_query = url.split(['?', '#']).next().unwrap_or(url);
    let leaf = without_query
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("")
        .trim();
    if leaf.is_empty() || leaf.contains(':') {
        "download".to_string()
    } else {
        leaf.to_string()
    }
}

fn infer_kind_from_url(url: &str) -> DownloadKind {
    let lower = url.trim().to_ascii_lowercase();
    if lower.starts_with("ftp://") || lower.starts_with("ftps://") || lower.starts_with("ftpes://") {
        DownloadKind::Ftp
    } else if lower.starts_with("magnet:") || lower.ends_with(".torrent") {
        DownloadKind::Torrent
    } else {
        DownloadKind::Http
    }
}

impl StubBackend {
    /// Allocates the next monotonic [`DownloadId`].
    pub fn allocate_download_id(&self) -> DownloadId {
        let mut state = self.lock_state();
        let max_existing = state.model.downloads.iter().map(|d| d.id.0).max().unwrap_or(0);
        let id = state.next_download_id.max(max_existing + 1);
        state.next_download_id = id + 1;
        DownloadId(id)
    }

    /// Starts a simulated sample download that advances via [`Command::DownloadTick`].
    pub(super) fn start_sample_download(&self) -> CommandResult {
        let now = current_unix_seconds();
        let download = {
            let mut state = self.lock_state();
            let max_existing = state.model.downloads.iter().map(|d| d.id.0).max().unwrap_or(0);
            let raw_id = state.next_download_id.max(max_existing + 1);
            state.next_download_id = raw_id + 1;
            let id = DownloadId(raw_id);
            let idx = (id.0.saturating_sub(1) as usize) % SAMPLE_DOWNLOAD_TEMPLATES.len();
            let (base_name, url, total, speed) = SAMPLE_DOWNLOAD_TEMPLATES[idx];
            let filename = if state.model.downloads.iter().any(|d| d.filename == base_name) {
                match base_name.rsplit_once('.') {
                    Some((stem, ext)) => format!("{stem}-{}.{ext}", id.0),
                    None => format!("{base_name}-{}", id.0),
                }
            } else {
                base_name.to_string()
            };
            let target_path = if downloads::can_draw_thumbnail(&filename) {
                Some(library_media::sample_download_thumbnail_path())
            } else {
                Some(format!("/home/user/Downloads/{filename}"))
            };
            let download = Download {
                id,
                filename,
                url: url.to_string(),
                bytes_received: 0,
                total_bytes: Some(total),
                status: DownloadStatus::InProgress,
                target_path,
                speed_bytes_per_sec: Some(speed),
                updated_at_unix: now,
                added_at_unix: now,
                file_exists: true,
                open_when_done: false,
                simulated: true,
                ..Download::default()
            };
            state.model.downloads.push(download.clone());
            download
        };
        self.bus.publish(Event::DownloadStarted { download });
        Ok(())
    }

    /// Returns all currently active `DownloadOwner::Engine` downloads so `DownloadAdapter` can resume them if
    /// `zendia-download-server` crashes and restarts.
    pub fn active_engine_downloads(&self) -> Vec<Download> {
        self.lock_state()
            .model
            .downloads
            .iter()
            .filter(|d| {
                !d.simulated
                    && d.owner == DownloadOwner::Engine
                    && matches!(
                        d.status,
                        DownloadStatus::Queued
                            | DownloadStatus::Probing
                            | DownloadStatus::InProgress
                            | DownloadStatus::WaitingToRetry { .. }
                    )
            })
            .cloned()
            .collect()
    }

    /// Inserts a newly offered or backend-created `Engine` download into the model and emits `DownloadStarted`.
    pub fn insert_engine_download(&self, mut download: Download) -> Download {
        let now = current_unix_seconds();
        if download.id.0 == 0 {
            download.id = self.allocate_download_id();
        } else {
            let mut state = self.lock_state();
            if state.next_download_id <= download.id.0 {
                state.next_download_id = download.id.0 + 1;
            }
        }
        if download.added_at_unix == 0 {
            download.added_at_unix = now;
        }
        if download.updated_at_unix == 0 {
            download.updated_at_unix = now;
        }
        {
            let mut state = self.lock_state();
            state.model.downloads.push(download.clone());
        }
        self.bus.publish(Event::DownloadStarted {
            download: download.clone(),
        });
        download
    }

    /// Applies `ServerToCore::Probed` metadata to an active `Engine` download.
    #[allow(clippy::too_many_arguments)]
    pub fn feed_engine_probed(
        &self,
        id: DownloadId,
        final_url: String,
        filename: String,
        total_bytes: Option<u64>,
        accepts_ranges: bool,
        etag: Option<String>,
        last_modified: Option<String>,
        server_ip: Option<String>,
        is_endless: bool,
        host_connection_limit: Option<u32>,
    ) {
        let updated = {
            let mut state = self.lock_state();
            let Some(dl) = state.model.downloads.iter_mut().find(|d| d.id == id) else {
                return;
            };
            if !filename.is_empty() {
                dl.filename = filename.clone();
                if let Some(folder) = dl.target_folder.as_deref().filter(|s| !s.is_empty()) {
                    dl.target_path = Some(Path::new(folder).join(&filename).to_string_lossy().into_owned());
                }
            }
            if !final_url.is_empty() {
                if dl.origin_url.is_none() && final_url != dl.url {
                    dl.origin_url = Some(dl.url.clone());
                }
                dl.final_url = Some(final_url);
            }
            if total_bytes.is_some() {
                dl.total_bytes = total_bytes;
            }
            dl.accepts_ranges = Some(accepts_ranges);
            if etag.is_some() {
                dl.etag = etag;
            }
            if last_modified.is_some() {
                dl.last_modified = last_modified;
            }
            if server_ip.is_some() {
                dl.server_country = server_ip.as_deref().and_then(crate::downloads::geo::country_of);
                dl.server_ip = server_ip;
            }
            dl.is_endless = is_endless;
            if host_connection_limit.is_some() {
                dl.host_connection_limit = host_connection_limit;
            }
            dl.updated_at_unix = current_unix_seconds();
            dl.clone()
        };
        self.bus.publish(Event::DownloadUpdated { download: updated });
    }

    /// Applies throttled `ServerToCore::Progress` updates to an `Engine` download.
    #[allow(clippy::too_many_arguments)]
    pub fn feed_engine_progress(
        &self,
        id: DownloadId,
        bytes_received: u64,
        total_bytes: Option<u64>,
        speed_bytes_per_sec: Option<u64>,
        average_speed_bytes_per_sec: Option<u64>,
        eta_secs: Option<u64>,
        active_connections: u32,
        segments: Vec<DownloadSegment>,
        is_endless: bool,
        host_connection_limit: Option<u32>,
    ) {
        let now = current_unix_seconds();
        let updated = {
            let mut state = self.lock_state();
            let Some(dl) = state.model.downloads.iter_mut().find(|d| d.id == id) else {
                return;
            };
            // Ignore late in-flight progress packets if the user already paused or cancelled.
            if matches!(
                dl.status,
                DownloadStatus::Paused | DownloadStatus::Cancelled | DownloadStatus::Completed
            ) {
                return;
            }
            let prev_unix = dl.updated_at_unix;
            let delta = bytes_received.saturating_sub(dl.bytes_received);
            dl.status = DownloadStatus::InProgress;
            dl.bytes_received = bytes_received;
            if total_bytes.is_some() {
                dl.total_bytes = total_bytes;
            }
            dl.speed_bytes_per_sec = speed_bytes_per_sec;
            if average_speed_bytes_per_sec.is_some() {
                dl.average_speed_bytes_per_sec = average_speed_bytes_per_sec;
            }
            dl.eta_secs = eta_secs;
            dl.connections_active = active_connections;
            dl.segments = segments;
            dl.is_endless = is_endless;
            if host_connection_limit.is_some() {
                dl.host_connection_limit = host_connection_limit;
            }
            record_speed_sample(&mut dl.speed_history, prev_unix, now, speed_bytes_per_sec.unwrap_or(0));
            dl.updated_at_unix = now;
            (dl.clone(), delta)
        };
        let (updated, delta) = updated;
        self.note_transferred(id, delta);
        self.bus.publish(Event::DownloadUpdated { download: updated });
        self.update_taskbar();
    }

    /// Appends a `ServerToCore::Log` entry to a download's diagnostic/retry history.
    pub fn feed_engine_log(&self, id: DownloadId, entry: DownloadLogEntry) {
        let updated = {
            let mut state = self.lock_state();
            let Some(dl) = state.model.downloads.iter_mut().find(|d| d.id == id) else {
                return;
            };
            push_log_entry(&mut dl.log_entries, entry);
            dl.clone()
        };
        self.bus.publish(Event::DownloadUpdated { download: updated });
    }

    /// Applies `ServerToCore::StateChanged` to an `Engine` download.
    pub fn feed_engine_state_changed(&self, id: DownloadId, lifecycle: DownloadLifecycleState) {
        let updated = {
            let mut state = self.lock_state();
            let Some(dl) = state.model.downloads.iter_mut().find(|d| d.id == id) else {
                return;
            };
            dl.status = match lifecycle {
                DownloadLifecycleState::Queued => DownloadStatus::Queued,
                DownloadLifecycleState::Probing => DownloadStatus::Probing,
                DownloadLifecycleState::InProgress => DownloadStatus::InProgress,
                DownloadLifecycleState::Paused => {
                    dl.speed_bytes_per_sec = None;
                    dl.eta_secs = None;
                    dl.connections_active = 0;
                    DownloadStatus::Paused
                }
                DownloadLifecycleState::Verifying => {
                    dl.speed_bytes_per_sec = None;
                    DownloadStatus::Verifying
                }
                DownloadLifecycleState::WaitingToRetry { retry_at_unix, attempt } => {
                    dl.speed_bytes_per_sec = None;
                    dl.connections_active = 0;
                    DownloadStatus::WaitingToRetry { retry_at_unix, attempt }
                }
                DownloadLifecycleState::Completed => DownloadStatus::Completed,
                DownloadLifecycleState::Cancelled => {
                    dl.speed_bytes_per_sec = None;
                    dl.eta_secs = None;
                    dl.connections_active = 0;
                    dl.file_exists = false;
                    dl.open_when_done = false;
                    DownloadStatus::Cancelled
                }
                DownloadLifecycleState::Failed => DownloadStatus::Failed {
                    reason: "Download failed".to_string(),
                },
                DownloadLifecycleState::Damaged { reason } => DownloadStatus::Damaged { reason },
            };
            dl.updated_at_unix = current_unix_seconds();
            dl.clone()
        };
        self.bus.publish(Event::DownloadUpdated { download: updated });
    }

    /// Marks an `Engine` download completed, updates library media if enabled, and opens it if `open_when_done` was set.
    pub fn feed_engine_finished(
        &self,
        id: DownloadId,
        target_path: String,
        filename: String,
        total_bytes: u64,
        digest: Option<(ChecksumAlgorithm, String)>,
    ) {
        let now = current_unix_seconds();
        let (updated, open_path, refresh_media, last_delta) = {
            let mut state = self.lock_state();
            let media_enabled = state.model.library_media_enabled;
            let Some(dl) = state.model.downloads.iter_mut().find(|d| d.id == id) else {
                return;
            };
            if !filename.is_empty() {
                dl.filename = filename;
            }
            dl.target_path = Some(target_path.clone());
            // A fast transfer can finish before any progress report: its bytes still count toward the queue's quota.
            let last_delta = total_bytes.saturating_sub(dl.bytes_received);
            dl.bytes_received = total_bytes;
            dl.total_bytes = Some(total_bytes);
            dl.status = DownloadStatus::Completed;
            dl.speed_bytes_per_sec = None;
            dl.eta_secs = None;
            dl.connections_active = 0;
            dl.file_exists = Path::new(&target_path).is_file();
            dl.error_info = None;
            dl.cookie_header = None;
            dl.updated_at_unix = now;
            dl.finished_at_unix = Some(now);
            if let Some((algo, hex)) = digest {
                let expected_hex = dl.checksum.as_ref().and_then(|c| c.expected_hex.clone());
                dl.checksum = Some(DownloadChecksum {
                    algorithm: algo,
                    expected_hex,
                    computed_hex: Some(hex),
                    verified: Some(true),
                });
            }
            let open_path = dl.open_when_done.then_some(target_path);
            let refresh = media_enabled && library_media::media_kind_of(&dl.filename).is_some();
            (dl.clone(), open_path, refresh, last_delta)
        };

        self.note_transferred(id, last_delta);
        self.bus.publish(Event::DownloadUpdated { download: updated });
        if refresh_media {
            self.refresh_library_media();
        }
        if let Some(path) = open_path
            && let Some(source) = self.current_download_source()
        {
            let _ = self.open_downloaded_file(source.as_ref(), Path::new(&path));
        }
        self.after_finished(id);
        self.update_taskbar();
    }

    /// Marks an `Engine` download failed or damaged with structured error info.
    pub fn feed_engine_failed(&self, id: DownloadId, kind: DownloadErrorKind, message: String, retryable: bool) {
        if kind == DownloadErrorKind::BotCheck && self.retry_in_browser_after_bot_check(id, &message) {
            return;
        }
        let now = current_unix_seconds();
        let updated = {
            let mut state = self.lock_state();
            let Some(dl) = state.model.downloads.iter_mut().find(|d| d.id == id) else {
                return;
            };
            if matches!(kind, DownloadErrorKind::Damaged | DownloadErrorKind::ChecksumMismatch) {
                dl.status = DownloadStatus::Damaged {
                    reason: message.clone(),
                };
                if let Some(ref mut checksum) = dl.checksum {
                    checksum.verified = Some(false);
                }
                if let Some(path) = dl.target_path.as_deref() {
                    dl.file_exists = Path::new(path).is_file() || dl.file_exists;
                }
            } else {
                dl.status = DownloadStatus::Failed {
                    reason: message.clone(),
                };
            }
            dl.speed_bytes_per_sec = None;
            dl.eta_secs = None;
            dl.connections_active = 0;
            push_log_entry(
                &mut dl.log_entries,
                DownloadLogEntry {
                    timestamp_unix: now,
                    level: DownloadLogLevel::Error,
                    message: message.clone(),
                },
            );
            dl.error_info = Some(DownloadError {
                kind,
                message,
                retryable,
            });
            dl.updated_at_unix = now;
            dl.clone()
        };
        let name = updated.filename.clone();
        let failed = matches!(updated.status, DownloadStatus::Failed { .. });
        self.bus.publish(Event::DownloadUpdated { download: updated });
        if failed {
            self.download_toast(
                format!("{name} failed"),
                Some((
                    "Retry",
                    "download.retry",
                    vec![("download_id".to_string(), id.0.to_string())],
                )),
                true,
            );
        }
        self.run_queues(current_unix_seconds());
    }

    /// A site's bot check refused the engine: fetch the file once through Ladybird, which sends the page's cookies and
    /// runs as a real browser. The Hub reports the browser's download like any page download, and
    /// `feed_page_download_upsert` continues this row with it. Returns false when the download stays failed.
    fn retry_in_browser_after_bot_check(&self, id: DownloadId, message: &str) -> bool {
        let now = current_unix_seconds();
        let handed = {
            let mut state = self.lock_state();
            let prefs = state.model.download_prefs.clone();
            let Some(dl) = state.model.downloads.iter_mut().find(|d| d.id == id) else {
                return false;
            };
            if dl.owner != DownloadOwner::Engine
                || dl.browser_retry_tried
                || !matches!(dl.kind, DownloadKind::Http | DownloadKind::Page)
                || !crate::download_prefs::browser_retry_allowed(&prefs, &dl.url)
            {
                return false;
            }
            dl.browser_retry_tried = true;
            dl.status = DownloadStatus::Probing;
            dl.speed_bytes_per_sec = None;
            dl.eta_secs = None;
            dl.connections_active = 0;
            dl.error_info = None;
            push_log_entry(
                &mut dl.log_entries,
                DownloadLogEntry {
                    timestamp_unix: now,
                    level: DownloadLogLevel::Warning,
                    message: format!("{message}. Fetching it once through the browser with the page's cookies."),
                },
            );
            dl.updated_at_unix = now;
            let handed = dl.clone();
            state.browser_handoffs.retain(|(_, other)| *other != id);
            state.browser_handoffs.push((handed.url.clone(), id));
            handed
        };
        self.bus.publish(Event::DownloadUpdated {
            download: handed.clone(),
        });
        let Some(source) = self.current_download_source() else {
            self.lock_state().browser_handoffs.retain(|(_, other)| *other != id);
            return false;
        };
        if let Err(err) = source.retry_in_browser(&handed) {
            self.lock_state().browser_handoffs.retain(|(_, other)| *other != id);
            self.feed_engine_failed(
                id,
                DownloadErrorKind::BotCheck,
                format!("{message}; the browser could not take it over ({err})"),
                false,
            );
        }
        true
    }

    /// Mirrors an upstream `FileDownloader` (`owner: Page`) download addition or update into the unified list.
    #[allow(clippy::too_many_arguments)]
    pub fn feed_page_download_upsert(
        &self,
        hub_id: u64,
        url: String,
        filename: String,
        target_path: Option<String>,
        bytes_received: u64,
        total_bytes: Option<u64>,
        speed_bytes_per_sec: Option<u64>,
        status: DownloadStatus,
        is_private: bool,
        created_at_unix: u64,
        play_start_animation: bool,
    ) {
        let now = current_unix_seconds();
        let (dl, is_new) = {
            let mut state = self.lock_state();
            let known = state
                .model
                .downloads
                .iter()
                .any(|d| d.owner == DownloadOwner::Page && d.hub_download_id == Some(hub_id));
            if !known
                && let Some(pos) = state
                    .browser_handoffs
                    .iter()
                    .position(|(handed_url, _)| *handed_url == url)
            {
                let (_, handed_id) = state.browser_handoffs.remove(pos);
                if let Some(handed) = state.model.downloads.iter_mut().find(|d| d.id == handed_id) {
                    handed.owner = DownloadOwner::Page;
                    handed.hub_download_id = Some(hub_id);
                    push_log_entry(
                        &mut handed.log_entries,
                        DownloadLogEntry {
                            timestamp_unix: now,
                            level: DownloadLogLevel::Info,
                            message: "The browser took over the download".to_string(),
                        },
                    );
                }
            }
            if let Some(existing) = state
                .model
                .downloads
                .iter_mut()
                .find(|d| d.owner == DownloadOwner::Page && d.hub_download_id == Some(hub_id))
            {
                if !filename.is_empty() {
                    existing.filename = filename;
                }
                if target_path.is_some() {
                    existing.target_path = target_path;
                }
                existing.bytes_received = bytes_received;
                existing.total_bytes = total_bytes;
                existing.speed_bytes_per_sec = speed_bytes_per_sec;
                existing.file_exists = match &status {
                    DownloadStatus::Completed => existing
                        .target_path
                        .as_deref()
                        .map(|p| Path::new(p).is_file())
                        .unwrap_or(true),
                    DownloadStatus::Cancelled | DownloadStatus::Failed { .. } => false,
                    _ => true,
                };
                if status == DownloadStatus::Completed && existing.finished_at_unix.is_none() {
                    existing.finished_at_unix = Some(now);
                }
                existing.status = status;
                existing.updated_at_unix = now;
                (existing.clone(), false)
            } else {
                let max_existing = state.model.downloads.iter().map(|d| d.id.0).max().unwrap_or(0);
                let raw_id = state.next_download_id.max(max_existing + 1);
                state.next_download_id = raw_id + 1;
                let file_exists = match &status {
                    DownloadStatus::Completed => target_path.as_deref().map(|p| Path::new(p).is_file()).unwrap_or(true),
                    DownloadStatus::Cancelled | DownloadStatus::Failed { .. } => false,
                    _ => true,
                };
                let added = if created_at_unix > 0 { created_at_unix } else { now };
                let created = Download {
                    id: DownloadId(raw_id),
                    filename: if filename.is_empty() {
                        infer_filename_from_url_str(&url)
                    } else {
                        filename
                    },
                    url,
                    bytes_received,
                    total_bytes,
                    status,
                    target_path,
                    speed_bytes_per_sec,
                    updated_at_unix: now,
                    added_at_unix: added,
                    file_exists,
                    open_when_done: false,
                    simulated: false,
                    kind: DownloadKind::Page,
                    owner: DownloadOwner::Page,
                    hub_download_id: Some(hub_id),
                    is_private,
                    ..Download::default()
                };
                state.model.downloads.push(created.clone());
                (created, true)
            }
        };

        if is_new && play_start_animation {
            self.bus.publish(Event::DownloadStarted { download: dl });
        } else {
            self.bus.publish(Event::DownloadUpdated { download: dl });
        }
    }

    /// Removes a mirrored `FileDownloader` (`owner: Page`) row when Hub emits `download_removed`.
    pub fn feed_page_download_removed(&self, hub_id: u64) {
        let removed_id = {
            let mut state = self.lock_state();
            let pos = state
                .model
                .downloads
                .iter()
                .position(|d| d.owner == DownloadOwner::Page && d.hub_download_id == Some(hub_id));
            pos.map(|idx| state.model.downloads.remove(idx).id)
        };
        if let Some(download_id) = removed_id {
            self.bus.publish(Event::DownloadRemoved { download_id });
        }
    }

    /// Handles Downloads and Media commands.
    pub(super) fn handle_library_media_command(&self, command: Command) -> CommandResult {
        let name = command.name().to_string();
        match command {
            Command::DownloadPromptUrl => {
                self.request_view(ViewRequest::DownloadUrlPromptOpen);
                Ok(())
            }
            Command::DownloadAdd {
                url,
                folder,
                filename,
                start,
            } => self.start_or_queue_download(url, folder, filename, start, None, None, None, None, false, false),
            Command::DownloadAddFromPage {
                tab_id,
                url,
                referrer,
                suggested_filename,
                cookie_header,
                user_agent,
                is_private,
                save_as,
            } => {
                let resolved_referrer = referrer.or_else(|| {
                    tab_id.and_then(|tid| {
                        self.lock_state()
                            .model
                            .tabs
                            .iter()
                            .find(|t| t.id == tid)
                            .map(|t| t.url.clone())
                            .filter(|u| !u.is_empty() && u != "about:blank")
                    })
                });
                self.start_or_queue_download(
                    url,
                    None,
                    suggested_filename,
                    true,
                    tab_id,
                    resolved_referrer,
                    cookie_header,
                    user_agent,
                    is_private,
                    save_as,
                )
            }
            Command::DownloadOpen { download_id } => {
                let download = self.find_download(&name, download_id)?;
                if downloads::is_pending(&download) && download.status != DownloadStatus::Paused {
                    return self.handle_library_media_command(Command::DownloadToggleOpenWhenDone { download_id });
                }
                if !downloads::has_file(&download) {
                    return Err(CommandError::InvalidArgument {
                        command: name,
                        message: format!("download `{}` has no completed file to open", download.filename),
                    });
                }
                if let Some(source) = self.current_download_source()
                    && !download.simulated
                    && let Some(path) = download.target_path.as_deref()
                {
                    return self.open_downloaded_file(source.as_ref(), Path::new(path));
                }
                self.show_toast(format!("Opening {}", download.filename), None, None);
                Ok(())
            }
            Command::DownloadShowInFolder { download_id } => {
                let download = self.find_download(&name, download_id)?;
                if !downloads::has_file(&download) {
                    return Err(CommandError::InvalidArgument {
                        command: name,
                        message: format!("download `{}` has no completed file on disk", download.filename),
                    });
                }
                if let Some(source) = self.current_download_source()
                    && !download.simulated
                    && let Some(path) = download.target_path.as_deref()
                {
                    source.reveal_in_folder(Path::new(path))?;
                    return Ok(());
                }
                self.show_toast(format!("Showing {} in folder", download.filename), None, None);
                Ok(())
            }
            Command::DownloadPause { download_id } => {
                let (updated, real_dl) = {
                    let mut state = self.lock_state();
                    let download = state
                        .model
                        .downloads
                        .iter_mut()
                        .find(|d| d.id == download_id)
                        .ok_or_else(|| not_found(&name, "download"))?;
                    if !downloads::can_pause(download) && !downloads::is_seeding(download) {
                        return Ok(());
                    }
                    download.status = DownloadStatus::Paused;
                    download.speed_bytes_per_sec = None;
                    download.eta_secs = None;
                    download.connections_active = 0;
                    let real = (!download.simulated).then(|| download.clone());
                    (download.clone(), real)
                };
                self.bus.publish(Event::DownloadUpdated { download: updated });
                if let (Some(dl), Some(source)) = (real_dl, self.current_download_source()) {
                    source.pause(&dl)?;
                }
                Ok(())
            }
            Command::DownloadResume { download_id } => {
                let (updated_dl, real_dl, preserve_mtime) = {
                    let mut state = self.lock_state();
                    let preserve_mtime = state.model.settings.downloads_preserve_server_mtime;
                    let download = state
                        .model
                        .downloads
                        .iter_mut()
                        .find(|d| d.id == download_id)
                        .ok_or_else(|| not_found(&name, "download"))?;
                    if !downloads::can_resume(download) && !downloads::is_seeding_paused(download) {
                        return Ok(());
                    }
                    download.status = DownloadStatus::InProgress;
                    if download.simulated {
                        download.speed_bytes_per_sec = Some(1_280_000);
                    }
                    download.updated_at_unix = current_unix_seconds();
                    let real = (!download.simulated).then(|| download.clone());
                    (download.clone(), real, preserve_mtime)
                };
                self.bus.publish(Event::DownloadUpdated { download: updated_dl });
                if let (Some(dl), Some(source)) = (real_dl, self.current_download_source()) {
                    let spec = build_download_spec_with_mtime(
                        &dl,
                        &source.default_download_dir(),
                        !dl.filename.is_empty(),
                        preserve_mtime,
                    );
                    source.resume(&dl, spec)?;
                }
                Ok(())
            }
            Command::DownloadRetry { download_id } => {
                let source = self.current_download_source();
                let (updated, real_dl, preserve_mtime) = {
                    let mut state = self.lock_state();
                    let preserve_mtime = state.model.settings.downloads_preserve_server_mtime;
                    let download = state
                        .model
                        .downloads
                        .iter_mut()
                        .find(|d| d.id == download_id)
                        .ok_or_else(|| not_found(&name, "download"))?;
                    if !downloads::can_retry(download) {
                        return Ok(());
                    }
                    download.error_info = None;
                    download.updated_at_unix = current_unix_seconds();
                    if source.is_some() && !download.simulated && download.owner == DownloadOwner::Engine {
                        download.status = DownloadStatus::Probing;
                        download.speed_bytes_per_sec = None;
                        (download.clone(), Some(download.clone()), preserve_mtime)
                    } else {
                        download.bytes_received = 0;
                        download.status = DownloadStatus::InProgress;
                        download.speed_bytes_per_sec = Some(1_450_000);
                        download.file_exists = true;
                        download.simulated = true;
                        (download.clone(), None, preserve_mtime)
                    }
                };
                self.bus.publish(Event::DownloadUpdated { download: updated });
                if let (Some(dl), Some(source)) = (real_dl, source) {
                    let spec =
                        build_download_spec_with_mtime(&dl, &source.default_download_dir(), false, preserve_mtime);
                    source.retry(&dl, spec)?;
                }
                Ok(())
            }
            Command::DownloadCancel { download_id } => {
                let (updated, real_dl) = {
                    let mut state = self.lock_state();
                    let download = state
                        .model
                        .downloads
                        .iter_mut()
                        .find(|d| d.id == download_id)
                        .ok_or_else(|| not_found(&name, "download"))?;
                    if !downloads::can_cancel(download) {
                        return Ok(());
                    }
                    download.status = DownloadStatus::Cancelled;
                    download.speed_bytes_per_sec = None;
                    download.eta_secs = None;
                    download.connections_active = 0;
                    download.open_when_done = false;
                    download.file_exists = false;
                    let real = (!download.simulated).then(|| download.clone());
                    (download.clone(), real)
                };
                self.bus.publish(Event::DownloadUpdated { download: updated });
                if let (Some(dl), Some(source)) = (real_dl, self.current_download_source()) {
                    source.cancel(&dl)?;
                }
                Ok(())
            }
            Command::DownloadRemove { download_id } => {
                let removed_dl = {
                    let mut state = self.lock_state();
                    let pos = state
                        .model
                        .downloads
                        .iter()
                        .position(|d| d.id == download_id)
                        .ok_or_else(|| not_found(&name, "download"))?;
                    state.model.downloads.remove(pos)
                };
                self.bus.publish(Event::DownloadRemoved { download_id });
                if !removed_dl.simulated
                    && let Some(source) = self.current_download_source()
                {
                    let _ = source.remove(&removed_dl, false);
                }
                Ok(())
            }
            Command::DownloadClearFinished => {
                let removed_items = {
                    let mut state = self.lock_state();
                    let mut removed = Vec::new();
                    state.model.downloads.retain(|d| {
                        if downloads::is_finished(d) {
                            removed.push(d.clone());
                            false
                        } else {
                            true
                        }
                    });
                    removed
                };
                if !removed_items.is_empty() {
                    self.bus.publish(Event::DownloadsClearedFinished);
                    if let Some(source) = self.current_download_source() {
                        for item in removed_items.into_iter().filter(|d| !d.simulated) {
                            let _ = source.remove(&item, false);
                        }
                    }
                }
                Ok(())
            }
            Command::DownloadCopyLink { download_id } => {
                let download = self.find_download(&name, download_id)?;
                self.bus.publish(Event::ClipboardCopyRequested { text: download.url });
                self.show_toast("Copied download link".to_string(), None, None);
                Ok(())
            }
            Command::DownloadToggleOpenWhenDone { download_id } => {
                let updated = {
                    let mut state = self.lock_state();
                    let download = state
                        .model
                        .downloads
                        .iter_mut()
                        .find(|d| d.id == download_id)
                        .ok_or_else(|| not_found(&name, "download"))?;
                    if !downloads::is_pending(download) {
                        return Ok(());
                    }
                    download.open_when_done = !download.open_when_done;
                    download.clone()
                };
                self.bus.publish(Event::DownloadUpdated { download: updated });
                Ok(())
            }
            Command::DownloadStopKeep { download_id } => {
                let now = current_unix_seconds();
                let (updated_opt, real_dl, refresh_media) = {
                    let mut state = self.lock_state();
                    let media_enabled = state.model.library_media_enabled;
                    let download = state
                        .model
                        .downloads
                        .iter_mut()
                        .find(|d| d.id == download_id)
                        .ok_or_else(|| not_found(&name, "download"))?;
                    if !downloads::can_stop_keep(download) {
                        return Ok(());
                    }
                    if download.simulated {
                        download.status = DownloadStatus::Completed;
                        download.total_bytes = Some(download.bytes_received);
                        download.speed_bytes_per_sec = None;
                        download.eta_secs = None;
                        download.connections_active = 0;
                        download.file_exists = true;
                        download.updated_at_unix = now;
                        download.finished_at_unix = Some(now);
                        push_log_entry(
                            &mut download.log_entries,
                            DownloadLogEntry {
                                timestamp_unix: now,
                                level: DownloadLogLevel::Info,
                                message: format!(
                                    "Stopped live stream and kept {}",
                                    downloads::format_bytes(download.bytes_received)
                                ),
                            },
                        );
                        let refresh = media_enabled && library_media::media_kind_of(&download.filename).is_some();
                        (Some(download.clone()), None, refresh)
                    } else {
                        push_log_entry(
                            &mut download.log_entries,
                            DownloadLogEntry {
                                timestamp_unix: now,
                                level: DownloadLogLevel::Info,
                                message: "Stopping live stream and saving captured bytes…".to_string(),
                            },
                        );
                        (Some(download.clone()), Some(download.clone()), false)
                    }
                };
                if let Some(updated) = updated_opt {
                    self.bus.publish(Event::DownloadUpdated { download: updated });
                }
                if refresh_media {
                    self.refresh_library_media();
                }
                if let (Some(dl), Some(source)) = (real_dl, self.current_download_source()) {
                    source.stop_keep(&dl)?;
                }
                Ok(())
            }
            Command::DownloadVerify {
                download_id,
                algorithm,
                expected,
            } => {
                let now = current_unix_seconds();
                let clean_expected = expected
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty());
                let (updated, real_dl) = {
                    let mut state = self.lock_state();
                    let download = state
                        .model
                        .downloads
                        .iter_mut()
                        .find(|d| d.id == download_id)
                        .ok_or_else(|| not_found(&name, "download"))?;
                    if download.simulated {
                        let simulated_digest = download
                            .checksum
                            .as_ref()
                            .and_then(|c| c.computed_hex.clone())
                            .unwrap_or_else(|| simulated_hex_digest(algorithm, download.id.0));
                        let verified = match &clean_expected {
                            Some(exp) => exp == &simulated_digest,
                            None => true,
                        };
                        download.checksum = Some(DownloadChecksum {
                            algorithm,
                            expected_hex: clean_expected.clone(),
                            computed_hex: Some(simulated_digest.clone()),
                            verified: Some(verified),
                        });
                        if verified {
                            if matches!(download.status, DownloadStatus::Damaged { .. }) {
                                download.status = DownloadStatus::Completed;
                                download.error_info = None;
                            }
                            push_log_entry(
                                &mut download.log_entries,
                                DownloadLogEntry {
                                    timestamp_unix: now,
                                    level: DownloadLogLevel::Info,
                                    message: format!("{} verified ({simulated_digest})", algorithm.display_name()),
                                },
                            );
                        } else {
                            let reason = format!("{} checksum mismatch", algorithm.display_name());
                            download.status = DownloadStatus::Damaged { reason: reason.clone() };
                            download.error_info = Some(DownloadError {
                                kind: DownloadErrorKind::Damaged,
                                message: reason.clone(),
                                retryable: true,
                            });
                            push_log_entry(
                                &mut download.log_entries,
                                DownloadLogEntry {
                                    timestamp_unix: now,
                                    level: DownloadLogLevel::Error,
                                    message: format!("{reason} (computed {simulated_digest})"),
                                },
                            );
                        }
                        download.updated_at_unix = now;
                        (download.clone(), None)
                    } else {
                        download.checksum = Some(DownloadChecksum {
                            algorithm,
                            expected_hex: clean_expected.clone(),
                            computed_hex: None,
                            verified: None,
                        });
                        if download.status == DownloadStatus::Completed
                            || matches!(download.status, DownloadStatus::Damaged { .. })
                        {
                            download.status = DownloadStatus::Verifying;
                        }
                        download.updated_at_unix = now;
                        (download.clone(), Some(download.clone()))
                    }
                };
                self.bus.publish(Event::DownloadUpdated { download: updated });
                if let (Some(dl), Some(source)) = (real_dl, self.current_download_source()) {
                    source.verify(&dl, algorithm, clean_expected)?;
                }
                Ok(())
            }
            Command::DownloadSetConnections {
                download_id,
                connections,
            } => {
                let clamped = connections.clamp(1, 128);
                let now = current_unix_seconds();
                let (updated, real_dl) = {
                    let mut state = self.lock_state();
                    let download = state
                        .model
                        .downloads
                        .iter_mut()
                        .find(|d| d.id == download_id)
                        .ok_or_else(|| not_found(&name, "download"))?;
                    download.connections_requested = clamped;
                    if download.simulated && download.status == DownloadStatus::InProgress && !download.is_endless {
                        let cap = download.host_connection_limit.unwrap_or(clamped);
                        download.connections_active = clamped.min(cap).max(1);
                    }
                    push_log_entry(
                        &mut download.log_entries,
                        DownloadLogEntry {
                            timestamp_unix: now,
                            level: DownloadLogLevel::Info,
                            message: format!(
                                "Set requested connections to {clamped}{}",
                                download
                                    .host_connection_limit
                                    .filter(|&cap| cap < clamped)
                                    .map(|cap| format!(" (host cap {cap})"))
                                    .unwrap_or_default()
                            ),
                        },
                    );
                    download.updated_at_unix = now;
                    let real =
                        (!download.simulated && download.owner == DownloadOwner::Engine).then(|| download.clone());
                    (download.clone(), real)
                };
                self.bus.publish(Event::DownloadUpdated { download: updated });
                if let (Some(dl), Some(source)) = (real_dl, self.current_download_source()) {
                    source.update_options(&dl, Some(clamped), None)?;
                }
                Ok(())
            }
            Command::DownloadSetSpeedLimit {
                download_id,
                bytes_per_sec,
            } => {
                let normalized = bytes_per_sec.filter(|&b| b > 0);
                let now = current_unix_seconds();
                let (updated, real_dl) = {
                    let mut state = self.lock_state();
                    let download = state
                        .model
                        .downloads
                        .iter_mut()
                        .find(|d| d.id == download_id)
                        .ok_or_else(|| not_found(&name, "download"))?;
                    download.speed_limit_bytes_per_sec = normalized;
                    if download.simulated
                        && download.status == DownloadStatus::InProgress
                        && let Some(limit) = normalized
                        && let Some(cur) = download.speed_bytes_per_sec
                    {
                        download.speed_bytes_per_sec = Some(cur.min(limit));
                    }
                    let msg = match normalized {
                        Some(bps) => format!("Speed limit set to {}", downloads::format_speed(bps)),
                        None => "Speed limit removed (unlimited)".to_string(),
                    };
                    push_log_entry(
                        &mut download.log_entries,
                        DownloadLogEntry {
                            timestamp_unix: now,
                            level: DownloadLogLevel::Info,
                            message: msg,
                        },
                    );
                    download.updated_at_unix = now;
                    let real =
                        (!download.simulated && download.owner == DownloadOwner::Engine).then(|| download.clone());
                    (download.clone(), real)
                };
                self.bus.publish(Event::DownloadUpdated { download: updated });
                if let (Some(dl), Some(source)) = (real_dl, self.current_download_source()) {
                    source.update_options(&dl, None, Some(normalized))?;
                }
                Ok(())
            }
            Command::DownloadSetGlobalSpeedLimit { bytes_per_sec } => {
                let normalized = bytes_per_sec.filter(|&b| b > 0);
                let settings = {
                    let mut state = self.lock_state();
                    state.model.settings.global_download_speed_limit = normalized;
                    state.model.settings.clone()
                };
                self.bus.publish(Event::BrowserSettingsChanged { settings });
                if let Some(source) = self.current_download_source() {
                    source.set_limits(normalized, Vec::new())?;
                }
                Ok(())
            }
            Command::DownloadStartOver { download_id } => {
                let source = self.current_download_source();
                let now = current_unix_seconds();
                let (updated, real_dl, preserve_mtime) = {
                    let mut state = self.lock_state();
                    let preserve_mtime = state.model.settings.downloads_preserve_server_mtime;
                    let download = state
                        .model
                        .downloads
                        .iter_mut()
                        .find(|d| d.id == download_id)
                        .ok_or_else(|| not_found(&name, "download"))?;
                    if !downloads::can_start_over(download) {
                        return Ok(());
                    }
                    download.bytes_received = 0;
                    download.segments.clear();
                    download.speed_history.clear();
                    download.error_info = None;
                    download.finished_at_unix = None;
                    download.updated_at_unix = now;
                    if let Some(ref mut checksum) = download.checksum {
                        checksum.computed_hex = None;
                        checksum.verified = None;
                    }
                    push_log_entry(
                        &mut download.log_entries,
                        DownloadLogEntry {
                            timestamp_unix: now,
                            level: DownloadLogLevel::Info,
                            message: "Discarding partial state and starting over from byte 0".to_string(),
                        },
                    );
                    if source.is_some() && !download.simulated && download.owner == DownloadOwner::Engine {
                        download.status = DownloadStatus::Probing;
                        download.speed_bytes_per_sec = None;
                        download.connections_active = 0;
                        (download.clone(), Some(download.clone()), preserve_mtime)
                    } else {
                        download.status = DownloadStatus::InProgress;
                        download.speed_bytes_per_sec = Some(2_400_000);
                        download.connections_active = download.connections_requested.clamp(1, 8);
                        download.file_exists = false;
                        download.simulated = true;
                        (download.clone(), None, preserve_mtime)
                    }
                };
                self.bus.publish(Event::DownloadUpdated { download: updated });
                if let (Some(dl), Some(source)) = (real_dl, source) {
                    let mut spec =
                        build_download_spec_with_mtime(&dl, &source.default_download_dir(), false, preserve_mtime);
                    spec.restart_from_scratch = true;
                    source.retry(&dl, spec)?;
                }
                Ok(())
            }
            Command::DownloadOpenDetails { download_id } => {
                let _ = self.find_download(&name, download_id)?;
                self.request_view(ViewRequest::OpenDownloadDetails { download_id });
                Ok(())
            }
            Command::DownloadCloseDetails => {
                self.request_view(ViewRequest::CloseDownloadDetails);
                Ok(())
            }
            Command::DownloadTick => {
                let (updates, completed_media, media_enabled) = {
                    let mut state = self.lock_state();
                    let mut updates = Vec::new();
                    let mut completed_media = false;
                    let now = current_unix_seconds();
                    for download in &mut state.model.downloads {
                        if !download.simulated || download.status != DownloadStatus::InProgress {
                            continue;
                        }
                        let raw_speed = download.speed_bytes_per_sec.unwrap_or(1_200_000);
                        let speed = match download.speed_limit_bytes_per_sec {
                            Some(limit) if limit > 0 => raw_speed.min(limit),
                            _ => raw_speed,
                        };
                        download.speed_bytes_per_sec = Some(speed);
                        record_speed_sample(&mut download.speed_history, download.updated_at_unix, now, speed);
                        download.updated_at_unix = now;
                        // Each tick represents ~250 ms of transfer.
                        let step = (speed / 4).max(8_000);
                        if download.is_endless {
                            download.bytes_received = download.bytes_received.saturating_add(step);
                            updates.push(download.clone());
                            continue;
                        }
                        let total = download.total_bytes.unwrap_or(4_000_000);
                        if !download.segments.is_empty() {
                            let active_count = download
                                .segments
                                .iter()
                                .filter(|s| s.active && s.end.is_some_and(|end| s.start + s.received < end))
                                .count()
                                .max(1) as u64;
                            let per_seg = (step / active_count).max(4_096);
                            for seg in &mut download.segments {
                                if seg.active
                                    && let Some(end) = seg.end
                                    && seg.start + seg.received < end
                                {
                                    let rem = end - (seg.start + seg.received);
                                    seg.received += per_seg.min(rem);
                                    if seg.start + seg.received >= end {
                                        seg.active = false;
                                        seg.worker_id = None;
                                    }
                                }
                            }
                            download.bytes_received =
                                download.segments.iter().map(|s| s.received).sum::<u64>().min(total);
                            download.connections_active = download.segments.iter().filter(|s| s.active).count() as u32;
                        } else {
                            download.bytes_received = (download.bytes_received + step).min(total);
                        }
                        if download.bytes_received >= total {
                            download.status = DownloadStatus::Completed;
                            download.speed_bytes_per_sec = None;
                            download.connections_active = 0;
                            download.file_exists = true;
                            download.finished_at_unix = Some(now);
                            if library_media::media_kind_of(&download.filename).is_some() {
                                completed_media = true;
                            }
                        }
                        updates.push(download.clone());
                    }
                    (updates, completed_media, state.model.library_media_enabled)
                };
                for download in updates {
                    let open_now = download.status == DownloadStatus::Completed && download.open_when_done;
                    let filename = download.filename.clone();
                    self.bus.publish(Event::DownloadUpdated { download });
                    if open_now {
                        self.show_toast(format!("Opening {filename}"), None, None);
                    }
                }
                if completed_media && media_enabled {
                    self.refresh_library_media();
                }
                Ok(())
            }
            Command::LibraryMediaSetEnabled { enabled } => {
                let (changed, settings) = {
                    let mut state = self.lock_state();
                    let changed = state.model.settings.library_media_enabled != enabled;
                    state.model.library_media_enabled = enabled;
                    state.model.settings.library_media_enabled = enabled;
                    if !enabled {
                        state.model.library_media.clear();
                        state.model.library_media_folders.clear();
                    }
                    (changed, state.model.settings.clone())
                };
                if changed {
                    self.bus.publish(Event::BrowserSettingsChanged { settings });
                }
                if enabled {
                    self.refresh_library_media();
                } else {
                    self.request_view(ViewRequest::LibraryMediaPreviewClose);
                    self.bus.publish(Event::LibraryMediaChanged {
                        enabled: false,
                        items: Vec::new(),
                        folders: Vec::new(),
                    });
                }
                Ok(())
            }
            Command::LibraryMediaRefresh => {
                self.refresh_library_media();
                Ok(())
            }
            Command::LibraryMediaPreviewOpen { media_id } => {
                let _ = self.find_media(&name, media_id)?;
                self.request_view(ViewRequest::LibraryMediaPreviewOpen { media_id });
                Ok(())
            }
            Command::LibraryMediaPreviewClose => {
                self.request_view(ViewRequest::LibraryMediaPreviewClose);
                Ok(())
            }
            Command::LibraryMediaPreviewStep { delta } => {
                self.request_view(ViewRequest::LibraryMediaPreviewStep { delta });
                Ok(())
            }
            Command::LibraryMediaOpen { media_id } => {
                let item = self.find_media(&name, media_id)?;
                if let Some(source) = self.current_download_source() {
                    return source.open_file(&self.media_file(&item)?);
                }
                let opener = library_media::default_opener_name(item.kind);
                self.show_toast(format!("Opening {} in {opener}", item.name), None, None);
                Ok(())
            }
            Command::LibraryMediaShowInFolder { media_id } => {
                let item = self.find_media(&name, media_id)?;
                if let Some(source) = self.current_download_source() {
                    return source.reveal_in_folder(&self.media_file(&item)?);
                }
                self.show_toast(format!("Showing {} in {}", item.name, item.folder), None, None);
                Ok(())
            }
            Command::LibraryMediaCopy { media_id } => {
                let item = self.find_media(&name, media_id)?;
                let path = self.media_file(&item)?;
                self.bus
                    .publish(Event::ClipboardFilesCopyRequested { paths: vec![path] });
                self.show_toast(format!("Copied {}", item.name), None, None);
                Ok(())
            }
            other => Err(CommandError::UnknownCommand(other.name().to_string())),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn start_or_queue_download(
        &self,
        url: String,
        mut folder: Option<String>,
        mut explicit_filename: Option<String>,
        start: bool,
        origin_tab: Option<crate::model::TabId>,
        referrer: Option<String>,
        cookie_header: Option<String>,
        user_agent: Option<String>,
        is_private: bool,
        save_as: bool,
    ) -> CommandResult {
        let trimmed = url.trim();
        if trimmed.is_empty() {
            return Err(CommandError::InvalidArgument {
                command: "download.add".to_string(),
                message: "URL cannot be empty".to_string(),
            });
        }
        // Torrents go through the torrent dialog, which reads the file list first.
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("magnet:?") || lower.split(['?', '#']).next().is_some_and(|p| p.ends_with(".torrent")) {
            return self.handle_torrent_command(Command::DownloadTorrentOpen {
                source: trimmed.to_string(),
            });
        }
        let normalized_url = if !trimmed.contains("://")
            && !trimmed.starts_with("magnet:")
            && !trimmed.starts_with("blob:")
            && !trimmed.starts_with("data:")
        {
            format!("https://{trimmed}")
        } else {
            trimmed.to_string()
        };

        if !save_as {
            explicit_filename = explicit_filename.and_then(|raw| {
                let last_segment = raw.rsplit(['/', '\\']).next().unwrap_or(&raw);
                let cleaned: String = last_segment
                    .chars()
                    .map(|c| if c.is_control() || c == ':' { '_' } else { c })
                    .collect();
                let trimmed = cleaned.trim().trim_end_matches(['.', ' ']);
                (!trimmed.is_empty() && trimmed != "." && trimmed != "..").then(|| trimmed.to_string())
            });
        }

        let mut overwrite_existing = false;
        let inferred_name = explicit_filename
            .clone()
            .unwrap_or_else(|| infer_filename_from_url_str(&normalized_url));

        if save_as && let Some(source) = self.current_download_source() {
            let Some(chosen_path) = source.prompt_save_as_path(&inferred_name) else {
                // User cancelled Save As dialog.
                return Ok(());
            };
            if let Some(parent) = chosen_path.parent() {
                folder = Some(parent.to_string_lossy().into_owned());
            }
            if let Some(file_name) = chosen_path.file_name() {
                explicit_filename = Some(file_name.to_string_lossy().into_owned());
                overwrite_existing = true;
            }
        }

        let source = self.current_download_source();
        let default_dir = source
            .as_ref()
            .map(|s| s.default_download_dir())
            .unwrap_or_else(default_user_downloads_dir);
        // Without a chosen folder, the file's category decides (Settings -> Downloads -> Categories).
        let resolved_folder = folder.unwrap_or_else(|| {
            let categories = self.lock_state().model.download_prefs.general.folder_categories();
            let guess = explicit_filename
                .clone()
                .unwrap_or_else(|| infer_filename_from_url_str(&normalized_url));
            crate::downloads::categories::save_folder(&categories, &default_dir, &guess)
                .to_string_lossy()
                .into_owned()
        });
        let display_name = explicit_filename
            .clone()
            .unwrap_or_else(|| infer_filename_from_url_str(&normalized_url));
        let target_path = Path::new(&resolved_folder)
            .join(&display_name)
            .to_string_lossy()
            .into_owned();
        let now = current_unix_seconds();

        let (default_conns, preserve_mtime) = {
            let state = self.lock_state();
            (
                state.model.settings.downloads_default_connections.clamp(1, 128),
                state.model.settings.downloads_preserve_server_mtime,
            )
        };

        if let Some(source) = source {
            let id = self.allocate_download_id();
            let status = if start {
                DownloadStatus::Probing
            } else {
                DownloadStatus::Paused
            };
            let download = Download {
                id,
                filename: display_name,
                url: normalized_url.clone(),
                bytes_received: 0,
                total_bytes: None,
                status,
                target_path: Some(target_path),
                target_folder: Some(resolved_folder.clone()),
                speed_bytes_per_sec: None,
                updated_at_unix: now,
                added_at_unix: now,
                file_exists: false,
                open_when_done: false,
                simulated: false,
                kind: infer_kind_from_url(&normalized_url),
                owner: DownloadOwner::Engine,
                connections_requested: default_conns,
                origin_tab,
                referrer,
                cookie_header,
                user_agent,
                is_private,
                ..Download::default()
            };
            {
                let mut state = self.lock_state();
                state.model.downloads.push(download.clone());
            }
            self.bus.publish(Event::DownloadStarted {
                download: download.clone(),
            });

            if start {
                let mut spec = build_download_spec_with_mtime(
                    &download,
                    &default_dir,
                    explicit_filename.is_some(),
                    preserve_mtime,
                );
                if let Some(explicit) = explicit_filename {
                    spec.filename = FilenameChoice::Explicit(explicit);
                }
                spec.overwrite_existing = overwrite_existing;
                source.start(&download, spec)?;
            }
            Ok(())
        } else {
            // Standalone stub / gallery mode: create a simulated download so gallery buttons and tests work offline.
            let id = self.allocate_download_id();
            let status = if start {
                DownloadStatus::InProgress
            } else {
                DownloadStatus::Paused
            };
            let download = Download {
                id,
                filename: display_name,
                url: normalized_url.clone(),
                bytes_received: 0,
                total_bytes: Some(4_800_000),
                status,
                target_path: Some(target_path),
                target_folder: Some(resolved_folder),
                speed_bytes_per_sec: start.then_some(1_200_000),
                updated_at_unix: now,
                added_at_unix: now,
                file_exists: true,
                open_when_done: false,
                simulated: true,
                kind: infer_kind_from_url(&normalized_url),
                owner: DownloadOwner::Engine,
                connections_requested: default_conns,
                connections_active: if start { default_conns.min(8) } else { 0 },
                origin_tab,
                referrer,
                is_private,
                ..Download::default()
            };
            {
                let mut state = self.lock_state();
                state.model.downloads.push(download.clone());
            }
            self.bus.publish(Event::DownloadStarted { download });
            Ok(())
        }
    }

    /// Brings the Media section up to date. What was downloaded is there at once; what is in the user's folders follows
    /// when they have been looked through (`feed_library_media`). Without a download server, as in the gallery and in
    /// tests, samples stand in for the user's files.
    fn refresh_library_media(&self) {
        if !self.lock_state().model.library_media_enabled {
            return;
        }
        if self.current_download_source().is_none() {
            let (samples, folders) = materialize_sample_media(current_unix_seconds());
            self.set_library_media(samples, folders);
            return;
        }
        let (known, setting) = {
            let state = self.lock_state();
            (
                state.model.library_media.clone(),
                state.model.settings.library_media_folders.clone(),
            )
        };
        let folders = library_media::media_folders_from_setting(&setting);
        self.set_library_media(known, folders.iter().map(|folder| media_folder_label(folder)).collect());
        self.bus.publish(Event::LibraryMediaScanRequested { folders });
    }

    /// The media files found in the user's folders, in answer to `Event::LibraryMediaScanRequested`.
    pub fn feed_library_media(&self, scanned: Vec<library_media::LibraryMediaItem>) {
        let folders = {
            let state = self.lock_state();
            if !state.model.library_media_enabled {
                return;
            }
            state.model.library_media_folders.clone()
        };
        self.set_library_media(scanned, folders);
    }

    fn set_library_media(&self, found: Vec<library_media::LibraryMediaItem>, folders: Vec<String>) {
        let items = {
            let mut state = self.lock_state();
            let items = merge_media_items(found, media_from_downloads(&state.model.downloads));
            state.model.library_media = items.clone();
            state.model.library_media_folders = folders.clone();
            items
        };
        self.bus.publish(Event::LibraryMediaChanged {
            enabled: true,
            items,
            folders,
        });
    }

    /// Where `item` is on disk. A file that was moved or deleted since it was found is said so.
    fn media_file(&self, item: &library_media::LibraryMediaItem) -> Result<std::path::PathBuf, CommandError> {
        let path = Path::new(&item.path);
        if path.is_file() {
            return Ok(path.to_path_buf());
        }
        self.show_toast(format!("{} is no longer in {}", item.name, item.folder), None, None);
        self.refresh_library_media();
        Err(not_found("library.media", "file"))
    }

    /// Opens a finished download: an extension package with the install prompt, anything else with the app the system
    /// has for it. A `.zip` is an archive like any other.
    fn open_downloaded_file(&self, source: &dyn crate::download_source::DownloadSource, path: &Path) -> CommandResult {
        let is_extension_package = path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("crx") || ext.eq_ignore_ascii_case("xpi"));
        match self.current_extension_source().filter(|_| is_extension_package) {
            Some(extensions) => extensions.offer_package(path),
            None => source.open_file(path),
        }
    }

    pub(super) fn lock_state(&self) -> std::sync::MutexGuard<'_, StubState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn find_download(&self, command: &str, download_id: DownloadId) -> Result<Download, CommandError> {
        self.lock_state()
            .model
            .downloads
            .iter()
            .find(|d| d.id == download_id)
            .cloned()
            .ok_or_else(|| not_found(command, "download"))
    }

    fn find_media(
        &self,
        command: &str,
        media_id: LibraryMediaId,
    ) -> Result<library_media::LibraryMediaItem, CommandError> {
        self.lock_state()
            .model
            .library_media
            .iter()
            .find(|m| m.id == media_id)
            .cloned()
            .ok_or_else(|| not_found(command, "media item"))
    }
}

fn not_found(command: &str, what: &str) -> CommandError {
    CommandError::InvalidArgument {
        command: command.to_string(),
        message: format!("{what} not found"),
    }
}

const MAX_SPEED_HISTORY_SAMPLES: usize = 60;
const MAX_DOWNLOAD_LOG_ENTRIES: usize = 100;

fn record_speed_sample(history: &mut Vec<u64>, prev_unix: u64, now_unix: u64, speed_bps: u64) {
    if history.is_empty() {
        history.push(speed_bps);
        return;
    }
    if now_unix <= prev_unix {
        if let Some(last) = history.last_mut() {
            *last = speed_bps;
        }
        return;
    }
    let gap = now_unix.saturating_sub(prev_unix).min(6);
    for _ in 1..gap {
        history.push(0);
    }
    history.push(speed_bps);
    if history.len() > MAX_SPEED_HISTORY_SAMPLES {
        let excess = history.len() - MAX_SPEED_HISTORY_SAMPLES;
        history.drain(0..excess);
    }
}

fn push_log_entry(entries: &mut Vec<DownloadLogEntry>, entry: DownloadLogEntry) {
    entries.push(entry);
    if entries.len() > MAX_DOWNLOAD_LOG_ENTRIES {
        let excess = entries.len() - MAX_DOWNLOAD_LOG_ENTRIES;
        entries.drain(0..excess);
    }
}

fn simulated_hex_digest(algorithm: ChecksumAlgorithm, id: u64) -> String {
    let hex_len = match algorithm {
        ChecksumAlgorithm::Crc32 => 8,
        ChecksumAlgorithm::Md5 => 32,
        ChecksumAlgorithm::Sha1 => 40,
        ChecksumAlgorithm::Sha256 => 64,
        ChecksumAlgorithm::Sha512 => 128,
    };
    let seed = format!("{id:016x}a5c39e17b4028fd6");
    seed.chars().cycle().take(hex_len).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BrowserCore;
    use crate::download_source::DownloadSource;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use zendia_download_protocol::DownloadSpec;

    struct RecordingDownloadSource {
        dir: PathBuf,
        started: Mutex<Vec<(DownloadId, DownloadSpec)>>,
        paused: Mutex<Vec<DownloadId>>,
        resumed: Mutex<Vec<DownloadId>>,
        cancelled: Mutex<Vec<DownloadId>>,
        in_browser: Mutex<Vec<(DownloadId, String)>>,
    }

    impl RecordingDownloadSource {
        fn new(dir: &str) -> Self {
            Self {
                dir: PathBuf::from(dir),
                started: Mutex::new(Vec::new()),
                paused: Mutex::new(Vec::new()),
                resumed: Mutex::new(Vec::new()),
                cancelled: Mutex::new(Vec::new()),
                in_browser: Mutex::new(Vec::new()),
            }
        }
    }

    impl DownloadSource for RecordingDownloadSource {
        fn retry_in_browser(&self, download: &Download) -> CommandResult {
            self.in_browser
                .lock()
                .unwrap()
                .push((download.id, download.url.clone()));
            Ok(())
        }

        fn default_download_dir(&self) -> PathBuf {
            self.dir.clone()
        }

        fn start(&self, download: &Download, spec: DownloadSpec) -> CommandResult {
            self.started.lock().unwrap().push((download.id, spec));
            Ok(())
        }

        fn pause(&self, download: &Download) -> CommandResult {
            self.paused.lock().unwrap().push(download.id);
            Ok(())
        }

        fn resume(&self, download: &Download, _spec: DownloadSpec) -> CommandResult {
            self.resumed.lock().unwrap().push(download.id);
            Ok(())
        }

        fn retry(&self, download: &Download, spec: DownloadSpec) -> CommandResult {
            self.started.lock().unwrap().push((download.id, spec));
            Ok(())
        }

        fn cancel(&self, download: &Download) -> CommandResult {
            self.cancelled.lock().unwrap().push(download.id);
            Ok(())
        }

        fn remove(&self, _download: &Download, _delete_file: bool) -> CommandResult {
            Ok(())
        }
    }

    #[test]
    fn download_add_and_add_from_page_parse_and_route_to_download_source() {
        let parsed = Command::from_name_and_args(
            "download.add",
            &[
                ("url".to_string(), "https://example.org/pkg.tar.zst".to_string()),
                ("filename".to_string(), "custom.tar.zst".to_string()),
                ("start".to_string(), "true".to_string()),
            ],
        )
        .unwrap();
        assert_eq!(
            parsed,
            Command::DownloadAdd {
                url: "https://example.org/pkg.tar.zst".to_string(),
                folder: None,
                filename: Some("custom.tar.zst".to_string()),
                start: true,
            }
        );

        let from_page = Command::from_name_and_args(
            "download.add_from_page",
            &[
                ("tab_id".to_string(), "1".to_string()),
                ("url".to_string(), "https://example.org/doc.pdf".to_string()),
                ("referrer".to_string(), "https://example.org/index.html".to_string()),
            ],
        )
        .unwrap();
        assert!(matches!(
            from_page,
            Command::DownloadAddFromPage { tab_id: Some(_), .. }
        ));

        let core = StubBackend::new();
        let source = Arc::new(RecordingDownloadSource::new("/tmp/zdl-source-test"));
        core.attach_download_source(Arc::clone(&source) as Arc<dyn DownloadSource>);
        assert!(
            core.model().downloads.is_empty(),
            "attaching real backend clears gallery samples"
        );

        core.invoke(parsed).unwrap();
        let started = source.started.lock().unwrap().clone();
        assert_eq!(started.len(), 1);
        let dl_id = started[0].0;
        assert_eq!(
            started[0].1.filename,
            FilenameChoice::Explicit("custom.tar.zst".to_string())
        );

        core.feed_engine_probed(
            dl_id,
            "https://cdn.example.org/pkg.tar.zst".to_string(),
            "custom.tar.zst".to_string(),
            Some(10_000),
            true,
            Some("\"etag-1\"".to_string()),
            Some("Wed, 25 Nov 2026 12:00:00 GMT".to_string()),
            Some("93.184.216.34".to_string()),
            false,
            Some(4),
        );
        core.feed_engine_progress(
            dl_id,
            5_000,
            Some(10_000),
            Some(2_500),
            Some(2_400),
            Some(2),
            4,
            Vec::new(),
            false,
            Some(4),
        );
        core.invoke(Command::DownloadPause { download_id: dl_id }).unwrap();
        assert_eq!(source.paused.lock().unwrap().as_slice(), &[dl_id]);
        core.invoke(Command::DownloadResume { download_id: dl_id }).unwrap();
        assert_eq!(source.resumed.lock().unwrap().as_slice(), &[dl_id]);
        core.invoke(Command::DownloadCancel { download_id: dl_id }).unwrap();
        assert_eq!(source.cancelled.lock().unwrap().as_slice(), &[dl_id]);

        // Start over restarts from scratch (`restart_from_scratch = true`).
        core.invoke(Command::DownloadStartOver { download_id: dl_id }).unwrap();
        let restarted = source.started.lock().unwrap().last().unwrap().clone();
        assert_eq!(restarted.0, dl_id);
        assert!(restarted.1.restart_from_scratch);

        // D1 commands parse from string args and update model + emit ViewRequests.
        let sub = core.subscribe();
        let open_details = Command::from_name_and_args(
            "download.open_details",
            &[("download_id".to_string(), dl_id.0.to_string())],
        )
        .unwrap();
        core.invoke(open_details).unwrap();
        let set_conns = Command::from_name_and_args(
            "download.set_connections",
            &[
                ("download_id".to_string(), dl_id.0.to_string()),
                ("connections".to_string(), "16".to_string()),
            ],
        )
        .unwrap();
        core.invoke(set_conns).unwrap();
        let set_limit = Command::from_name_and_args(
            "download.set_speed_limit",
            &[
                ("download_id".to_string(), dl_id.0.to_string()),
                ("bytes_per_sec".to_string(), "2000000".to_string()),
            ],
        )
        .unwrap();
        core.invoke(set_limit).unwrap();
        let set_global = Command::from_name_and_args(
            "download.set_global_speed_limit",
            &[("bytes_per_sec".to_string(), "5000000".to_string())],
        )
        .unwrap();
        core.invoke(set_global).unwrap();
        core.invoke(Command::DownloadCloseDetails).unwrap();

        let dl_state = core.model().downloads.into_iter().find(|d| d.id == dl_id).unwrap();
        assert_eq!(dl_state.connections_requested, 16);
        assert_eq!(dl_state.speed_limit_bytes_per_sec, Some(2_000_000));
        assert_eq!(core.model().settings.global_download_speed_limit, Some(5_000_000));

        let mut saw_open_details = false;
        let mut saw_close_details = false;
        while let Ok(ev) = sub.try_recv() {
            match ev {
                Event::ViewRequested {
                    request: ViewRequest::OpenDownloadDetails { download_id },
                    ..
                } if download_id == dl_id => saw_open_details = true,
                Event::ViewRequested {
                    request: ViewRequest::CloseDownloadDetails,
                    ..
                } => saw_close_details = true,
                _ => {}
            }
        }
        assert!(saw_open_details && saw_close_details);
    }

    #[test]
    fn download_lifecycle_pause_resume_tick_cancel_retry_and_clear() {
        let core = StubBackend::new();
        core.invoke(Command::DebugSampleDownload).unwrap();
        let started = core.model().downloads.last().unwrap().clone();
        assert_eq!(started.status, DownloadStatus::InProgress);
        assert!(started.simulated);

        // Tick advances progress.
        core.invoke(Command::DownloadTick).unwrap();
        let after_tick = core
            .model()
            .downloads
            .iter()
            .find(|d| d.id == started.id)
            .unwrap()
            .clone();
        assert!(after_tick.bytes_received > 0);
        assert_eq!(after_tick.status, DownloadStatus::InProgress);

        // Pause halts progress.
        core.invoke(Command::DownloadPause {
            download_id: started.id,
        })
        .unwrap();
        let paused_bytes = core
            .model()
            .downloads
            .iter()
            .find(|d| d.id == started.id)
            .unwrap()
            .bytes_received;
        core.invoke(Command::DownloadTick).unwrap();
        assert_eq!(
            core.model()
                .downloads
                .iter()
                .find(|d| d.id == started.id)
                .unwrap()
                .bytes_received,
            paused_bytes
        );

        // Resume and tick to completion.
        core.invoke(Command::DownloadResume {
            download_id: started.id,
        })
        .unwrap();
        for _ in 0..32 {
            core.invoke(Command::DownloadTick).unwrap();
        }
        let done = core
            .model()
            .downloads
            .iter()
            .find(|d| d.id == started.id)
            .unwrap()
            .clone();
        assert_eq!(done.status, DownloadStatus::Completed);
        assert_eq!(Some(done.bytes_received), done.total_bytes);

        // Open and show in folder succeed on completed download.
        core.invoke(Command::DownloadOpen {
            download_id: started.id,
        })
        .unwrap();
        core.invoke(Command::DownloadShowInFolder {
            download_id: started.id,
        })
        .unwrap();

        // Cancel and retry another download.
        core.invoke(Command::DebugSampleDownload).unwrap();
        let second = core.model().downloads.last().unwrap().id;
        core.invoke(Command::DownloadCancel { download_id: second }).unwrap();
        assert_eq!(
            core.model().downloads.iter().find(|d| d.id == second).unwrap().status,
            DownloadStatus::Cancelled
        );
        core.invoke(Command::DownloadRetry { download_id: second }).unwrap();
        assert_eq!(
            core.model().downloads.iter().find(|d| d.id == second).unwrap().status,
            DownloadStatus::InProgress
        );

        // Clear finished removes completed items but preserves in-progress ones.
        core.invoke(Command::DownloadClearFinished).unwrap();
        assert!(!core.model().downloads.iter().any(|d| d.id == started.id));
        assert!(core.model().downloads.iter().any(|d| d.id == second));

        // Remove drops one download.
        core.invoke(Command::DownloadRemove { download_id: second }).unwrap();
        assert!(!core.model().downloads.iter().any(|d| d.id == second));
    }

    #[test]
    fn library_media_opt_in_and_preview_commands() {
        let core = StubBackend::new();
        let sub = core.subscribe();
        assert!(!core.model().library_media_enabled);
        assert!(core.model().library_media.is_empty());

        core.invoke(Command::LibraryMediaSetEnabled { enabled: true }).unwrap();
        let model = core.model();
        assert!(model.library_media_enabled);
        assert!(!model.library_media.is_empty());
        let first_id = model.library_media[0].id;

        core.invoke(Command::LibraryMediaPreviewOpen { media_id: first_id })
            .unwrap();
        core.invoke(Command::LibraryMediaPreviewStep { delta: 1 }).unwrap();
        core.invoke(Command::LibraryMediaCopy { media_id: first_id }).unwrap();
        assert!(core.model().settings.library_media_enabled);
        core.invoke(Command::LibraryMediaOpen { media_id: first_id }).unwrap();
        core.invoke(Command::LibraryMediaShowInFolder { media_id: first_id })
            .unwrap();
        core.invoke(Command::LibraryMediaPreviewClose).unwrap();

        let mut saw_open = false;
        let mut saw_step = false;
        let mut saw_close = false;
        let mut saw_copy = false;
        while let Ok(event) = sub.try_recv() {
            match event {
                Event::ViewRequested {
                    request: ViewRequest::LibraryMediaPreviewOpen { media_id },
                    ..
                } if media_id == first_id => saw_open = true,
                Event::ViewRequested {
                    request: ViewRequest::LibraryMediaPreviewStep { delta: 1 },
                    ..
                } => saw_step = true,
                Event::ViewRequested {
                    request: ViewRequest::LibraryMediaPreviewClose,
                    ..
                } => saw_close = true,
                Event::ClipboardFilesCopyRequested { .. } => saw_copy = true,
                _ => {}
            }
        }
        assert!(saw_open && saw_step && saw_close && saw_copy);
    }

    #[test]
    fn apply_event_keeps_view_model_in_sync_for_downloads_and_media() {
        let core = StubBackend::new();
        let sub = core.subscribe();
        let mut view_model = core.model();

        core.invoke(Command::DebugSampleDownload).unwrap();
        let dl_id = core.model().downloads.last().unwrap().id;
        core.invoke(Command::DownloadTick).unwrap();
        core.invoke(Command::DownloadPause { download_id: dl_id }).unwrap();
        core.invoke(Command::LibraryMediaSetEnabled { enabled: true }).unwrap();

        while let Ok(event) = sub.try_recv() {
            view_model.apply_event(&event);
        }

        let core_model = core.model();
        assert_eq!(view_model.downloads, core_model.downloads);
        assert_eq!(view_model.library_media_enabled, core_model.library_media_enabled);
        assert_eq!(view_model.library_media, core_model.library_media);
        assert_eq!(view_model.library_media_folders, core_model.library_media_folders);
    }

    #[test]
    fn a_bot_check_hands_the_download_to_the_browser_once_and_keeps_its_row() {
        let core = StubBackend::new();
        let source = Arc::new(RecordingDownloadSource::new("/tmp/zdl-bot-check-test"));
        core.attach_download_source(Arc::clone(&source) as Arc<dyn DownloadSource>);
        let url = "https://guarded.example.org/file.iso";
        core.invoke(Command::DownloadAdd {
            url: url.to_string(),
            folder: None,
            filename: None,
            start: true,
        })
        .unwrap();
        let id = source.started.lock().unwrap()[0].0;

        core.feed_engine_failed(
            id,
            DownloadErrorKind::BotCheck,
            "The site's bot check refused the download engine (HTTP 403)".to_string(),
            false,
        );
        assert_eq!(*source.in_browser.lock().unwrap(), vec![(id, url.to_string())]);
        let row = core.model().downloads.into_iter().find(|d| d.id == id).unwrap();
        assert_eq!(row.status, DownloadStatus::Probing);
        assert!(row.browser_retry_tried && row.error_info.is_none());

        // The Hub reports the browser's download of the same URL: it continues the row instead of adding one.
        core.feed_page_download_upsert(
            41,
            url.to_string(),
            "file.iso".to_string(),
            Some("/tmp/zdl-bot-check-test/file.iso".to_string()),
            1024,
            Some(4096),
            Some(512),
            DownloadStatus::InProgress,
            false,
            0,
            true,
        );
        let rows = core.model().downloads;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, id);
        assert_eq!(rows[0].owner, DownloadOwner::Page);
        assert_eq!(rows[0].hub_download_id, Some(41));
        assert_eq!(rows[0].bytes_received, 1024);

        // A second refusal of the same download is not handed over again.
        core.feed_engine_failed(id, DownloadErrorKind::BotCheck, "refused".to_string(), false);
        assert_eq!(source.in_browser.lock().unwrap().len(), 1);
        assert!(matches!(
            core.model().downloads[0].status,
            DownloadStatus::Failed { .. }
        ));
    }

    #[test]
    fn a_bot_check_stays_failed_when_browser_retry_is_off() {
        let core = StubBackend::new();
        let source = Arc::new(RecordingDownloadSource::new("/tmp/zdl-bot-check-off"));
        core.attach_download_source(Arc::clone(&source) as Arc<dyn DownloadSource>);
        core.invoke(
            Command::from_name_and_args(
                "download.prefs.set_network",
                &[("network".to_string(), r#"{"browser_retry":false}"#.to_string())],
            )
            .unwrap(),
        )
        .unwrap();
        core.invoke(Command::DownloadAdd {
            url: "https://guarded.example.org/a.zip".to_string(),
            folder: None,
            filename: None,
            start: true,
        })
        .unwrap();
        let id = source.started.lock().unwrap()[0].0;
        core.feed_engine_failed(id, DownloadErrorKind::BotCheck, "refused".to_string(), false);
        assert!(source.in_browser.lock().unwrap().is_empty());
        let row = core.model().downloads.into_iter().find(|d| d.id == id).unwrap();
        assert_eq!(row.error_info.unwrap().kind, DownloadErrorKind::BotCheck);
    }
}
