// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Torrents and RSS in the core: the add dialog, torrent rows, what TorrentServer reports, the torrent settings, and
//! feeds with their rules. TorrentServer only runs the session; every decision is made here.

use super::StubBackend;
use crate::commands::{Command, CommandError, CommandResult};
use crate::download_prefs;
use crate::downloads::current_unix_seconds;
use crate::downloads::rss::{self, RssPick, RssRule, RssState};
use crate::downloads::torrents::{
    self, TorrentAddPhase, TorrentAddState, TorrentDetailsView, TorrentInfo, TorrentOrigin,
};
use crate::events::Event;
use crate::model::{
    Download, DownloadError, DownloadErrorKind, DownloadId, DownloadKind, DownloadLogEntry, DownloadLogLevel,
    DownloadOwner, DownloadStatus,
};
use std::path::PathBuf;
use zendia_download_protocol::torrent::{
    SeedLimitAction, TorrentCoreToServer, TorrentMeta, TorrentPhase, TorrentServerToCore, TorrentSource,
};

fn invalid(command: &str, message: impl Into<String>) -> CommandError {
    CommandError::InvalidArgument {
        command: command.to_string(),
        message: message.into(),
    }
}

impl StubBackend {
    /// Loads RSS feeds and rules at startup and remembers where to save them.
    pub fn apply_rss(&self, path: Option<PathBuf>, rss: RssState) {
        {
            let mut state = self.lock_state();
            state.rss_path = path;
            state.model.rss = rss.clone();
        }
        self.bus.publish(Event::RssChanged { rss });
    }

    fn send_torrent(&self, cmd: TorrentCoreToServer) -> CommandResult {
        match self.current_download_source() {
            Some(source) => source.send_torrent(cmd),
            None => Ok(()),
        }
    }

    fn commit_rss(&self, change: impl FnOnce(&mut RssState)) -> CommandResult {
        let (rss, path) = {
            let mut state = self.lock_state();
            change(&mut state.model.rss);
            (state.model.rss.clone(), state.rss_path.clone())
        };
        if let Some(path) = path {
            rss::save_rss(&path, &rss).map_err(|e| CommandError::Failed(format!("Could not save the feeds: {e}")))?;
        }
        self.bus.publish(Event::RssChanged { rss });
        Ok(())
    }

    fn update_torrent_row(&self, id: DownloadId, change: impl FnOnce(&mut Download)) -> Option<Download> {
        let updated = {
            let mut state = self.lock_state();
            let row = state.model.downloads.iter_mut().find(|d| d.id == id)?;
            let before = row.clone();
            change(row);
            if *row == before {
                return None;
            }
            row.updated_at_unix = current_unix_seconds();
            row.clone()
        };
        self.bus.publish(Event::DownloadUpdated {
            download: updated.clone(),
        });
        Some(updated)
    }

    /// The session settings for TorrentServer: the saved ones with the network adapter HTTP downloads use.
    pub fn torrent_settings(&self) -> zendia_download_protocol::torrent::TorrentSettings {
        let prefs = self.lock_state().model.download_prefs.clone();
        let mut settings = prefs.torrents.clone();
        if settings.bind_interface.is_none() {
            settings.bind_interface = prefs.network.bound_interface.clone();
        }
        settings
    }

    /// Where `.torrent` files Zendia keeps for its rows go: `<profile>/downloads/torrents/`.
    fn torrent_files_dir(&self) -> Option<PathBuf> {
        let prefs_path = self
            .lock_state()
            .download_prefs_path
            .clone()
            .or_else(download_prefs::download_prefs_profile_path)?;
        Some(prefs_path.parent()?.join("torrents"))
    }

    /// The Torrents folder (inside the main folder when downloads are sorted into folders).
    pub(super) fn default_folder(&self) -> String {
        self.sorted_folder("torrents")
    }

    fn open_torrent_dialog(&self, origin: TorrentOrigin) -> CommandResult {
        let request_id = {
            let mut state = self.lock_state();
            state.next_torrent_request_id += 1;
            state.next_torrent_request_id
        };
        let source = origin.to_source();
        let state = TorrentAddState {
            request_id,
            label: origin.label(),
            phase: match &source {
                Ok(_) => TorrentAddPhase::Loading,
                Err(message) => TorrentAddPhase::Failed {
                    message: message.clone(),
                },
            },
            origin,
            folder: self.default_folder(),
            opened_at_unix: current_unix_seconds(),
        };
        let previous = {
            let mut guard = self.lock_state();
            let previous = guard.model.torrent_add.take();
            guard.model.torrent_add = Some(state.clone());
            previous
        };
        if let Some(previous) = previous {
            let _ = self.send_torrent(TorrentCoreToServer::CancelInspect {
                request_id: previous.request_id,
            });
        }
        self.bus.publish(Event::TorrentAddChanged { state: Some(state) });
        if let Ok(source) = source {
            self.send_torrent(TorrentCoreToServer::Inspect { request_id, source })?;
        }
        Ok(())
    }

    /// Adds a torrent row and sends it to the session. Returns its id.
    #[allow(clippy::too_many_arguments)]
    fn add_torrent_row(
        &self,
        origin: TorrentOrigin,
        meta: Option<&TorrentMeta>,
        label: &str,
        folder: String,
        files: Option<Vec<usize>>,
        paused: bool,
        sequential: bool,
        renames: Vec<(usize, String)>,
        category: Option<String>,
    ) -> Result<DownloadId, CommandError> {
        let source = origin.to_source().map_err(CommandError::Failed)?;
        // Keep a copy of a `.torrent` file, so the row survives the original being moved or deleted.
        let origin = match (&origin, &source, self.torrent_files_dir(), meta) {
            (TorrentOrigin::File { .. }, TorrentSource::File { bytes }, Some(dir), Some(meta)) => {
                let path = dir.join(format!("{}.torrent", meta.info_hash));
                if std::fs::create_dir_all(&dir).is_ok() && std::fs::write(&path, bytes).is_ok() {
                    TorrentOrigin::File {
                        path: path.to_string_lossy().into_owned(),
                    }
                } else {
                    origin.clone()
                }
            }
            _ => origin.clone(),
        };
        let mut info = TorrentInfo {
            origin: Some(origin.clone()),
            sequential,
            renames,
            name: label.to_string(),
            ..TorrentInfo::default()
        };
        if let Some(meta) = meta {
            info.apply_meta(meta);
            if let Some(selected) = &files {
                for (index, row) in info.files.iter_mut().enumerate() {
                    row.wanted = selected.contains(&index);
                }
            }
        }
        let options = info.add_options(&folder, paused);
        let id = self.allocate_download_id();
        let now = current_unix_seconds();
        let url = match &origin {
            TorrentOrigin::Magnet { uri } => uri.clone(),
            TorrentOrigin::Url { url } => url.clone(),
            TorrentOrigin::File { path } => format!("file://{path}"),
        };
        let wanted: u64 = info.files.iter().filter(|f| f.wanted).map(|f| f.length).sum();
        let download = Download {
            id,
            filename: if info.name.is_empty() {
                label.to_string()
            } else {
                info.name.clone()
            },
            url,
            total_bytes: (wanted > 0).then_some(wanted),
            status: if paused {
                DownloadStatus::Paused
            } else {
                DownloadStatus::Probing
            },
            kind: DownloadKind::Torrent,
            owner: DownloadOwner::Engine,
            target_folder: Some(folder),
            category,
            added_at_unix: now,
            updated_at_unix: now,
            torrent: Some(info),
            ..Download::default()
        };
        self.lock_state().model.downloads.push(download.clone());
        self.bus.publish(Event::DownloadStarted { download });
        self.send_torrent(TorrentCoreToServer::Add {
            id: id.0,
            source,
            options,
        })?;
        Ok(id)
    }

    fn take_rss_pick(&self, pick: RssPick) {
        let Some(origin) = pick.item.torrent.as_deref().and_then(TorrentOrigin::parse) else {
            return;
        };
        let folder = pick.folder.clone().unwrap_or_else(|| self.default_folder());
        let _ = self.add_torrent_row(
            origin,
            None,
            &pick.item.title,
            folder,
            None,
            pick.paused,
            false,
            Vec::new(),
            pick.category.clone(),
        );
    }

    /// Feeds that are due for a fetch now; the adapter calls this about once a minute and fetches them.
    pub fn fetch_due_feeds(&self) {
        let due = self.lock_state().model.rss.due_feeds(current_unix_seconds());
        for (feed_id, url) in due {
            let _ = self.send_torrent(TorrentCoreToServer::FetchFeed { feed_id, url });
        }
    }

    /// Adds every torrent row to a session that just started (paused ones paused).
    pub fn resume_torrents_after_start(&self) {
        let rows: Vec<Download> = self
            .lock_state()
            .model
            .downloads
            .iter()
            .filter(|d| d.kind == DownloadKind::Torrent && d.torrent.is_some())
            .cloned()
            .collect();
        for row in rows {
            let Some(info) = row.torrent.as_ref() else {
                continue;
            };
            let Some(source) = info.origin.as_ref().and_then(|o| o.to_source().ok()) else {
                continue;
            };
            let paused = matches!(row.status, DownloadStatus::Paused | DownloadStatus::Cancelled)
                || info.phase == TorrentPhase::Finished
                || crate::downloads::is_seeding_paused(&row);
            let folder = row.target_folder.clone().unwrap_or_else(|| self.default_folder());
            let _ = self.send_torrent(TorrentCoreToServer::Add {
                id: row.id.0,
                source,
                options: info.add_options(&folder, paused),
            });
        }
    }

    /// Applies an event from TorrentServer.
    pub fn feed_torrent_event(&self, event: TorrentServerToCore) {
        match event {
            TorrentServerToCore::Ready { listen_port, .. } => {
                let session = {
                    let mut state = self.lock_state();
                    state.model.torrent_session.running = true;
                    state.model.torrent_session.listen_port = listen_port;
                    state.model.torrent_session.last_error = None;
                    state.model.torrent_session.clone()
                };
                self.bus.publish(Event::TorrentSessionChanged { session });
            }
            TorrentServerToCore::SessionInfo {
                listen_port,
                blocklist_ranges,
                ..
            } => {
                let session = {
                    let mut state = self.lock_state();
                    state.model.torrent_session.listen_port = listen_port;
                    state.model.torrent_session.blocklist_ranges = blocklist_ranges;
                    state.model.torrent_session.clone()
                };
                self.bus.publish(Event::TorrentSessionChanged { session });
            }
            TorrentServerToCore::Metadata { request_id, meta } => self.update_dialog(request_id, |state| {
                state.phase = TorrentAddPhase::Ready { meta };
            }),
            TorrentServerToCore::InspectFailed { request_id, message } => self.update_dialog(request_id, |state| {
                state.phase = TorrentAddPhase::Failed { message };
            }),
            TorrentServerToCore::Added {
                id,
                meta,
                folder,
                created_files,
            } => {
                self.update_torrent_row(DownloadId(id), |row| {
                    if let Some(info) = row.torrent.as_mut() {
                        info.apply_meta(&meta);
                        info.created_files = created_files.clone();
                    }
                    if !meta.name.is_empty() {
                        row.filename = meta.name.clone();
                    }
                    row.target_path = Some(folder.clone());
                });
            }
            TorrentServerToCore::Status { id, status } => {
                // A report that crossed the cancel on the way does not bring a cancelled row back.
                self.update_torrent_row(DownloadId(id), |row| {
                    if row.status != DownloadStatus::Cancelled {
                        torrents::apply_status(row, &status);
                    }
                });
            }
            TorrentServerToCore::Details { id, details } => {
                let view = {
                    let mut state = self.lock_state();
                    match state.model.torrent_details.as_mut() {
                        Some(view) if view.download_id == id && view.details != details => {
                            view.details = details;
                            Some(view.clone())
                        }
                        _ => None,
                    }
                };
                if let Some(view) = view {
                    self.bus.publish(Event::TorrentDetailsChanged { details: Some(view) });
                }
            }
            TorrentServerToCore::Completed { id } => {
                self.update_torrent_row(DownloadId(id), |row| {
                    row.finished_at_unix.get_or_insert(current_unix_seconds());
                    row.log_entries.push(DownloadLogEntry {
                        timestamp_unix: current_unix_seconds(),
                        level: DownloadLogLevel::Info,
                        message: "Every selected file is complete; seeding".to_string(),
                    });
                });
            }
            TorrentServerToCore::LimitReached { id, action, reason } => {
                self.update_torrent_row(DownloadId(id), |row| {
                    if let Some(info) = row.torrent.as_mut() {
                        info.stopped_reason = Some(reason.clone());
                        info.phase = TorrentPhase::Finished;
                    }
                    row.log_entries.push(DownloadLogEntry {
                        timestamp_unix: current_unix_seconds(),
                        level: DownloadLogLevel::Info,
                        message: reason.clone(),
                    });
                });
                if action == SeedLimitAction::Remove {
                    let removed = {
                        let mut state = self.lock_state();
                        let before = state.model.downloads.len();
                        state.model.downloads.retain(|d| d.id.0 != id);
                        before != state.model.downloads.len()
                    };
                    if removed {
                        self.bus.publish(Event::DownloadRemoved {
                            download_id: DownloadId(id),
                        });
                    }
                }
            }
            TorrentServerToCore::Failed { id, message } => {
                self.update_torrent_row(DownloadId(id), |row| {
                    row.status = DownloadStatus::Failed {
                        reason: message.clone(),
                    };
                    row.error_info = Some(DownloadError {
                        kind: DownloadErrorKind::Other,
                        message: message.clone(),
                        retryable: true,
                    });
                });
            }
            TorrentServerToCore::Removed { .. } => {}
            TorrentServerToCore::Log { id: 0, message } => {
                let session = {
                    let mut state = self.lock_state();
                    state.model.torrent_session.last_error = Some(message);
                    state.model.torrent_session.clone()
                };
                self.bus.publish(Event::TorrentSessionChanged { session });
            }
            TorrentServerToCore::Log { id, message } => {
                self.update_torrent_row(DownloadId(id), |row| {
                    row.log_entries.push(DownloadLogEntry {
                        timestamp_unix: current_unix_seconds(),
                        level: DownloadLogLevel::Info,
                        message,
                    });
                });
            }
            TorrentServerToCore::FeedFetched { feed_id, title, items } => {
                let mut picks = Vec::new();
                let _ =
                    self.commit_rss(|rss| picks = rss.take_new_items(feed_id, &title, items, current_unix_seconds()));
                for pick in picks {
                    self.take_rss_pick(pick);
                }
            }
            TorrentServerToCore::FeedFailed { feed_id, message } => {
                let _ = self.commit_rss(|rss| rss.feed_failed(feed_id, message, current_unix_seconds()));
            }
        }
    }

    /// The session stopped (TorrentServer exited).
    pub fn torrent_session_stopped(&self, reason: String) {
        let session = {
            let mut state = self.lock_state();
            state.model.torrent_session.running = false;
            state.model.torrent_session.last_error = Some(reason);
            state.model.torrent_session.clone()
        };
        self.bus.publish(Event::TorrentSessionChanged { session });
    }

    fn update_dialog(&self, request_id: u64, change: impl FnOnce(&mut TorrentAddState)) {
        let state = {
            let mut guard = self.lock_state();
            match guard.model.torrent_add.as_mut() {
                Some(state) if state.request_id == request_id => {
                    change(state);
                    Some(state.clone())
                }
                _ => None,
            }
        };
        if let Some(state) = state {
            self.bus.publish(Event::TorrentAddChanged { state: Some(state) });
        }
    }

    fn torrent_row(&self, command: &str, id: DownloadId) -> Result<Download, CommandError> {
        self.lock_state()
            .model
            .downloads
            .iter()
            .find(|d| d.id == id && d.kind == DownloadKind::Torrent)
            .cloned()
            .ok_or_else(|| CommandError::TargetNotFound {
                command: command.to_string(),
                target: format!("torrent {}", id.0),
            })
    }

    pub(super) fn handle_torrent_command(&self, command: Command) -> CommandResult {
        let name = command.name().to_string();
        match command {
            Command::DownloadTorrentOpen { source } => {
                let origin = TorrentOrigin::parse(&source)
                    .ok_or_else(|| invalid(&name, "Not a magnet link, .torrent URL or .torrent file"))?;
                // To a debrid account when Settings say so: a magnet goes at once (no peers asked for its files); a
                // .torrent file goes once the dialog has read it, as its magnet.
                if let TorrentOrigin::Magnet { uri } = &origin
                    && self.send_torrent_to_debrid(uri, None, false)?
                {
                    return Ok(());
                }
                self.open_torrent_dialog(origin)
            }
            Command::DownloadTorrentConfirm {
                files,
                folder,
                paused,
                sequential,
                renames,
            } => {
                let dialog = self
                    .lock_state()
                    .model
                    .torrent_add
                    .clone()
                    .ok_or_else(|| invalid(&name, "The torrent dialog is not open"))?;
                let meta = match &dialog.phase {
                    TorrentAddPhase::Ready { meta } => Some(meta.clone()),
                    TorrentAddPhase::Loading => None,
                    TorrentAddPhase::Failed { message } => return Err(CommandError::Failed(message.clone())),
                };
                if let (Some(meta), Some(files)) = (&meta, &files) {
                    if files.is_empty() {
                        return Err(invalid(&name, "Choose at least one file"));
                    }
                    if files.iter().any(|i| *i >= meta.files.len()) {
                        return Err(invalid(&name, "A chosen file is not in the torrent"));
                    }
                }
                if let Some(meta) = &meta {
                    let magnet =
                        zendia_download_protocol::debrid::magnet_of(&meta.info_hash, &meta.name, &meta.trackers);
                    if self.send_torrent_to_debrid(&magnet, Some(meta.name.clone()), paused)? {
                        self.lock_state().model.torrent_add = None;
                        self.bus.publish(Event::TorrentAddChanged { state: None });
                        return Ok(());
                    }
                }
                let folder = folder.unwrap_or(dialog.folder.clone());
                self.add_torrent_row(
                    dialog.origin.clone(),
                    meta.as_ref(),
                    &dialog.label,
                    folder,
                    files,
                    paused,
                    sequential,
                    renames,
                    None,
                )?;
                self.lock_state().model.torrent_add = None;
                self.bus.publish(Event::TorrentAddChanged { state: None });
                Ok(())
            }
            Command::DownloadTorrentDismiss => {
                let previous = self.lock_state().model.torrent_add.take();
                if let Some(previous) = previous {
                    let _ = self.send_torrent(TorrentCoreToServer::CancelInspect {
                        request_id: previous.request_id,
                    });
                    self.bus.publish(Event::TorrentAddChanged { state: None });
                }
                Ok(())
            }
            Command::DownloadTorrentSetFiles { download_id, files } => {
                let row = self.torrent_row(&name, download_id)?;
                let count = row.torrent.as_ref().map(|t| t.files.len()).unwrap_or(0);
                if files.is_empty() || files.iter().any(|i| *i >= count) {
                    return Err(invalid(&name, "Choose at least one file of this torrent"));
                }
                self.update_torrent_row(download_id, |row| {
                    if let Some(info) = row.torrent.as_mut() {
                        for (index, file) in info.files.iter_mut().enumerate() {
                            file.wanted = files.contains(&index);
                        }
                        let wanted: u64 = info.files.iter().filter(|f| f.wanted).map(|f| f.length).sum();
                        row.total_bytes = Some(wanted);
                    }
                });
                self.send_torrent(TorrentCoreToServer::SetFiles {
                    id: download_id.0,
                    only_files: files,
                })
            }
            Command::DownloadTorrentSetLimits {
                download_id,
                download_bps,
                upload_bps,
                ratio_limit_milli,
            } => {
                self.torrent_row(&name, download_id)?;
                self.update_torrent_row(download_id, |row| {
                    if let Some(info) = row.torrent.as_mut() {
                        info.download_limit_bps = download_bps;
                        info.upload_limit_bps = upload_bps;
                        info.ratio_limit_milli = ratio_limit_milli;
                    }
                });
                self.send_torrent(TorrentCoreToServer::SetLimits {
                    id: download_id.0,
                    download_bps,
                    upload_bps,
                    ratio_limit: ratio_limit_milli.map(|r| r as f32 / 1000.0),
                })
            }
            Command::DownloadTorrentRecheck { download_id } => {
                self.torrent_row(&name, download_id)?;
                self.send_torrent(TorrentCoreToServer::Recheck { id: download_id.0 })
            }
            Command::DownloadTorrentAnnounce { download_id } => {
                self.torrent_row(&name, download_id)?;
                self.send_torrent(TorrentCoreToServer::Announce { id: download_id.0 })
            }
            Command::DownloadTorrentWatch { download_id } => {
                if let Some(id) = download_id {
                    self.torrent_row(&name, id)?;
                }
                // Watching the torrent already shown keeps its last details until fresh ones arrive.
                let view = {
                    let mut state = self.lock_state();
                    let kept = state.model.torrent_details.take();
                    let view = download_id.map(|id| {
                        kept.filter(|v| v.download_id == id.0).unwrap_or(TorrentDetailsView {
                            download_id: id.0,
                            ..TorrentDetailsView::default()
                        })
                    });
                    state.model.torrent_details = view.clone();
                    view
                };
                self.bus.publish(Event::TorrentDetailsChanged { details: view });
                self.send_torrent(TorrentCoreToServer::WatchDetails {
                    id: download_id.map(|d| d.0),
                })
            }
            Command::DownloadPrefsSetTorrents { settings } => {
                let mut settings = *settings;
                settings.ratio_limit = settings.ratio_limit.filter(|r| *r > 0.0);
                settings.peer_limit = settings.peer_limit.map(|p| p.clamp(5, 2000));
                settings.extra_trackers.retain(|t| !t.trim().is_empty());
                self.commit_torrent_prefs(|t| *t = settings)
            }
            Command::DownloadTorrentRefreshLists => self.commit_torrent_prefs(|t| t.refresh_generation += 1),
            Command::DownloadRssFeedSave { feed } => {
                let mut feed = *feed;
                if !(feed.url.starts_with("http://") || feed.url.starts_with("https://")) {
                    return Err(invalid(&name, "A feed address starts with http:// or https://"));
                }
                feed.interval_mins = feed.interval_mins.clamp(5, 24 * 60);
                let mut fetch = None;
                self.commit_rss(|rss| {
                    if feed.id == 0 {
                        feed.id = rss.allocate_id();
                        fetch = Some((feed.id, feed.url.clone()));
                        rss.feeds.push(feed);
                    } else if let Some(existing) = rss.feeds.iter_mut().find(|f| f.id == feed.id) {
                        if existing.url != feed.url {
                            fetch = Some((feed.id, feed.url.clone()));
                            existing.items.clear();
                        }
                        existing.url = feed.url;
                        existing.title = feed.title;
                        existing.enabled = feed.enabled;
                        existing.interval_mins = feed.interval_mins;
                    }
                })?;
                if let Some((feed_id, url)) = fetch {
                    self.send_torrent(TorrentCoreToServer::FetchFeed { feed_id, url })?;
                }
                Ok(())
            }
            Command::DownloadRssFeedRemove { id } => self.commit_rss(|rss| {
                rss.feeds.retain(|f| f.id != id);
                for rule in &mut rss.rules {
                    rule.feed_ids.retain(|f| *f != id);
                }
            }),
            Command::DownloadRssFeedRefresh { id } => {
                let feeds: Vec<(u64, String)> = self
                    .lock_state()
                    .model
                    .rss
                    .feeds
                    .iter()
                    .filter(|f| id.is_none_or(|id| f.id == id))
                    .map(|f| (f.id, f.url.clone()))
                    .collect();
                for (feed_id, url) in feeds {
                    self.send_torrent(TorrentCoreToServer::FetchFeed { feed_id, url })?;
                }
                Ok(())
            }
            Command::DownloadRssRuleSave { rule } => {
                let mut rule: RssRule = *rule;
                if rule.name.trim().is_empty() {
                    return Err(invalid(&name, "A rule needs a name"));
                }
                if !rule.episode_filter.trim().is_empty() && rss::EpisodeFilter::parse(&rule.episode_filter).is_none() {
                    return Err(invalid(
                        &name,
                        "The episode filter reads like S01E01-S01E10, S02, or S03E05- (comma-separated)",
                    ));
                }
                self.commit_rss(|rss| {
                    if rule.id == 0 {
                        rule.id = rss.allocate_id();
                        rss.rules.push(rule);
                    } else if let Some(existing) = rss.rules.iter_mut().find(|r| r.id == rule.id) {
                        *existing = rule;
                    }
                })
            }
            Command::DownloadRssRuleRemove { id } => self.commit_rss(|rss| {
                rss.rules.retain(|r| r.id != id);
                rss.history.retain(|h| h.rule_id != id);
            }),
            Command::DownloadRssTake { feed_id, item_id } => {
                let item = self
                    .lock_state()
                    .model
                    .rss
                    .feeds
                    .iter()
                    .find(|f| f.id == feed_id)
                    .and_then(|f| f.items.iter().find(|i| i.id == item_id).cloned())
                    .ok_or_else(|| invalid(&name, "That feed item is gone"))?;
                let origin = item
                    .torrent
                    .as_deref()
                    .and_then(TorrentOrigin::parse)
                    .ok_or_else(|| invalid(&name, "That item has no torrent"))?;
                self.open_torrent_dialog(origin)
            }
            other => Err(CommandError::UnknownCommand(other.name().to_string())),
        }
    }

    fn commit_torrent_prefs(
        &self,
        change: impl FnOnce(&mut zendia_download_protocol::torrent::TorrentSettings),
    ) -> CommandResult {
        let (prefs, path) = {
            let mut state = self.lock_state();
            change(&mut state.model.download_prefs.torrents);
            (state.model.download_prefs.clone(), state.download_prefs_path.clone())
        };
        if let Some(path) = path {
            download_prefs::save_download_prefs(&path, &prefs)
                .map_err(|e| CommandError::Failed(format!("Could not save the torrent settings: {e}")))?;
        }
        self.bus.publish(Event::DownloadPrefsChanged { prefs });
        self.send_torrent(TorrentCoreToServer::Configure {
            settings: self.torrent_settings(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BrowserCore;
    use crate::download_source::DownloadSource;
    use std::sync::{Arc, Mutex};
    use zendia_download_protocol::DownloadSpec;
    use zendia_download_protocol::torrent::{FeedItem, TorrentFileInfo, TorrentStatus};

    #[derive(Default)]
    struct Recorder {
        sent: Mutex<Vec<TorrentCoreToServer>>,
    }

    impl DownloadSource for Recorder {
        fn default_download_dir(&self) -> PathBuf {
            PathBuf::from("/tmp/zt-core")
        }
        fn start(&self, _: &Download, _: DownloadSpec) -> CommandResult {
            Ok(())
        }
        fn pause(&self, _: &Download) -> CommandResult {
            Ok(())
        }
        fn resume(&self, _: &Download, _: DownloadSpec) -> CommandResult {
            Ok(())
        }
        fn retry(&self, _: &Download, _: DownloadSpec) -> CommandResult {
            Ok(())
        }
        fn cancel(&self, _: &Download) -> CommandResult {
            Ok(())
        }
        fn remove(&self, _: &Download, _: bool) -> CommandResult {
            Ok(())
        }
        fn send_torrent(&self, cmd: TorrentCoreToServer) -> CommandResult {
            self.sent.lock().unwrap().push(cmd);
            Ok(())
        }
    }

    fn core() -> (StubBackend, Arc<Recorder>) {
        let core = StubBackend::new();
        let recorder = Arc::new(Recorder::default());
        core.attach_download_source(recorder.clone() as Arc<dyn DownloadSource>);
        (core, recorder)
    }

    fn run(core: &StubBackend, name: &str, args: &[(&str, &str)]) -> CommandResult {
        let args: Vec<(String, String)> = args.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        core.invoke(Command::from_name_and_args(name, &args)?)
    }

    fn meta() -> TorrentMeta {
        TorrentMeta {
            info_hash: "c9e15763f722f23e98a29decdfae341b98d53056".into(),
            name: "Show".into(),
            files: vec![
                TorrentFileInfo {
                    path: "Show/e01.mkv".into(),
                    length: 100,
                },
                TorrentFileInfo {
                    path: "Show/e02.mkv".into(),
                    length: 200,
                },
            ],
            piece_length: 16384,
            piece_count: 1,
            total_bytes: 300,
            ..TorrentMeta::default()
        }
    }

    #[test]
    fn a_magnet_opens_the_dialog_and_confirming_adds_a_row_with_the_chosen_files() {
        let (core, recorder) = core();
        let magnet = "magnet:?xt=urn:btih:c9e15763f722f23e98a29decdfae341b98d53056&dn=Show";
        run(&core, "download.torrent.open", &[("source", magnet)]).unwrap();
        let dialog = core.model().torrent_add.unwrap();
        assert_eq!(dialog.phase, TorrentAddPhase::Loading);
        assert_eq!(dialog.label, "Show");
        assert!(matches!(
            recorder.sent.lock().unwrap()[0],
            TorrentCoreToServer::Inspect { .. }
        ));

        core.feed_torrent_event(TorrentServerToCore::Metadata {
            request_id: dialog.request_id,
            meta: meta(),
        });
        assert!(matches!(
            core.model().torrent_add.unwrap().phase,
            TorrentAddPhase::Ready { .. }
        ));
        assert!(run(&core, "download.torrent.confirm", &[("files", "[]")]).is_err());
        run(
            &core,
            "download.torrent.confirm",
            &[("files", "[1]"), ("sequential", "true"), ("folder", "/tmp/tv")],
        )
        .unwrap();
        let model = core.model();
        assert!(model.torrent_add.is_none());
        let row = model
            .downloads
            .iter()
            .find(|d| d.kind == DownloadKind::Torrent)
            .unwrap();
        assert_eq!(row.filename, "Show");
        assert_eq!(row.total_bytes, Some(200));
        let info = row.torrent.as_ref().unwrap();
        assert!(!info.files[0].wanted && info.files[1].wanted);
        let sent = recorder.sent.lock().unwrap().clone();
        let TorrentCoreToServer::Add { id, options, .. } = sent.last().unwrap() else {
            panic!("expected an Add, got {sent:?}");
        };
        assert_eq!(*id, row.id.0);
        assert_eq!(options.only_files, Some(vec![1]));
        assert!(options.sequential);
        assert_eq!(options.folder, "/tmp/tv");

        // Status from the server moves the row; seeding counts as complete.
        core.feed_torrent_event(TorrentServerToCore::Status {
            id: row.id.0,
            status: TorrentStatus {
                phase: TorrentPhase::Seeding,
                have_bytes: 200,
                wanted_bytes: 200,
                ratio: 0.25,
                file_progress: vec![0, 200],
                ..TorrentStatus::default()
            },
        });
        let row = core.model().downloads.into_iter().find(|d| d.id == row.id).unwrap();
        assert_eq!(row.status, DownloadStatus::Completed);
        assert_eq!(row.torrent.as_ref().unwrap().ratio_milli, 250);

        // Pausing it stops the sharing; it can be picked up again.
        let status = || {
            core.model()
                .downloads
                .into_iter()
                .find(|d| d.id == row.id)
                .unwrap()
                .status
        };
        core.invoke(Command::DownloadPause { download_id: row.id }).unwrap();
        assert_eq!(status(), DownloadStatus::Paused);
        core.feed_torrent_event(TorrentServerToCore::Status {
            id: row.id.0,
            status: TorrentStatus {
                phase: TorrentPhase::Paused,
                have_bytes: 200,
                wanted_bytes: 200,
                ..TorrentStatus::default()
            },
        });
        assert_eq!(status(), DownloadStatus::Completed, "all of it is here");
        core.resume_torrents_after_start();
        assert!(
            matches!(recorder.sent.lock().unwrap().last(), Some(TorrentCoreToServer::Add { options, .. }) if options.paused),
            "it stays paused in the next session"
        );
        core.invoke(Command::DownloadResume { download_id: row.id }).unwrap();
        assert_eq!(status(), DownloadStatus::InProgress);
    }

    #[test]
    fn a_ratio_limit_with_remove_takes_the_row_away() {
        let (core, _recorder) = core();
        run(&core, "download.torrent.open", &[("source", "magnet:?xt=urn:btih:abc")]).unwrap();
        run(&core, "download.torrent.confirm", &[]).unwrap();
        let id = core
            .model()
            .downloads
            .iter()
            .find(|d| d.kind == DownloadKind::Torrent)
            .unwrap()
            .id;
        core.feed_torrent_event(TorrentServerToCore::LimitReached {
            id: id.0,
            action: SeedLimitAction::Stop,
            reason: "Reached the seeding ratio 2.00".into(),
        });
        let row = core.model().downloads.into_iter().find(|d| d.id == id).unwrap();
        assert_eq!(
            row.torrent.unwrap().stopped_reason.as_deref(),
            Some("Reached the seeding ratio 2.00")
        );
        core.feed_torrent_event(TorrentServerToCore::LimitReached {
            id: id.0,
            action: SeedLimitAction::Remove,
            reason: "Seeded for the time set in Settings".into(),
        });
        assert!(core.model().downloads.iter().all(|d| d.id != id));
    }

    #[test]
    fn rss_rules_add_matching_items_and_bad_rules_are_refused() {
        let (core, recorder) = core();
        run(
            &core,
            "download.rss.feed.save",
            &[("feed", r#"{"id":0,"url":"https://f.example/rss"}"#)],
        )
        .unwrap();
        let feed_id = core.model().rss.feeds[0].id;
        assert!(matches!(
            recorder.sent.lock().unwrap().last().unwrap(),
            TorrentCoreToServer::FetchFeed { .. }
        ));
        assert!(
            run(
                &core,
                "download.rss.rule.save",
                &[("rule", r#"{"id":0,"name":"x","episode_filter":"nonsense"}"#)]
            )
            .is_err()
        );
        run(
            &core,
            "download.rss.rule.save",
            &[(
                "rule",
                r#"{"id":0,"name":"Show","must_contain":"show","episode_filter":"S01","folder":"/tmp/tv"}"#,
            )],
        )
        .unwrap();
        core.feed_torrent_event(TorrentServerToCore::FeedFetched {
            feed_id,
            title: "Feed".into(),
            items: vec![
                FeedItem {
                    id: "2".into(),
                    title: "Show S01E02".into(),
                    torrent: Some("magnet:?xt=urn:btih:bbb".into()),
                    ..FeedItem::default()
                },
                FeedItem {
                    id: "1".into(),
                    title: "Show S02E01".into(),
                    torrent: Some("magnet:?xt=urn:btih:aaa".into()),
                    ..FeedItem::default()
                },
            ],
        });
        let model = core.model();
        let rows: Vec<&Download> = model
            .downloads
            .iter()
            .filter(|d| d.kind == DownloadKind::Torrent)
            .collect();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].filename, "Show S01E02");
        assert_eq!(rows[0].target_folder.as_deref(), Some("/tmp/tv"));
        assert_eq!(model.rss.feeds[0].items.len(), 2);
        assert_eq!(model.rss.history.len(), 1);
    }

    #[test]
    fn torrent_settings_take_the_download_adapter_and_are_clamped() {
        let (core, recorder) = core();
        run(
            &core,
            "download.prefs.set_torrents",
            &[(
                "settings",
                r#"{"peer_limit":1,"ratio_limit":0.0,"extra_trackers":["","udp://t:1"]}"#,
            )],
        )
        .unwrap();
        let settings = core.model().download_prefs.torrents;
        assert_eq!(settings.peer_limit, Some(5));
        assert_eq!(settings.ratio_limit, None);
        assert_eq!(settings.extra_trackers, vec!["udp://t:1".to_string()]);
        assert!(matches!(
            recorder.sent.lock().unwrap().last().unwrap(),
            TorrentCoreToServer::Configure { .. }
        ));
        run(&core, "download.torrent.refresh_lists", &[]).unwrap();
        assert_eq!(core.model().download_prefs.torrents.refresh_generation, 1);
    }
}
