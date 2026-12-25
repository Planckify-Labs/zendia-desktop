// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Managing downloads in the core: the add dialog (probe, batch, list, duplicates), properties, deleting to the
//! Trash, queues with their schedules, quotas and retries, finish actions, held notifications, the power action
//! after a queue, the clipboard offer, and import and export of address lists.

use super::StubBackend;
use super::library_media::infer_filename_from_url_str;
use crate::commands::{Command, CommandError, CommandResult};
use crate::download_prefs;
use crate::download_source::build_download_spec_with_mtime;
use crate::downloads::add::{
    AddDialogState, AddMode, AddPhase, DownloadProperties, HeldNotification, PendingPowerAction, ProbeInfo, StartWhen,
};
use crate::downloads::batch::{expand_batch, export_link_list, extract_links, is_batch_pattern, parse_link_list};
use crate::downloads::categories::{DuplicateOutcome, category_for, duplicate_outcome};
use crate::downloads::current_unix_seconds;
use crate::downloads::finish::{FinishStep, plan_finish};
use crate::downloads::queues::{self, LATER_QUEUE, MAIN_QUEUE, QueueState, queue_of};
use crate::downloads::scheduler::{POWER_WARNING_SECS, ScheduleStep, WhenDone, system_time_zone};
use crate::downloads_store::default_user_downloads_dir;
use crate::events::Event;
use crate::model::{Download, DownloadId, DownloadKind, DownloadLogEntry, DownloadLogLevel, DownloadStatus};
use std::path::{Path, PathBuf};

/// A toast's button: its label, the command it runs and the command's arguments.
type ToastAction<'a> = (&'a str, &'a str, Vec<(String, String)>);

fn invalid(command: &str, message: impl Into<String>) -> CommandError {
    CommandError::InvalidArgument {
        command: command.to_string(),
        message: message.into(),
    }
}

/// Moves a file to the user's Trash (freedesktop Trash spec, home trash). Errors when the file is on another
/// filesystem than the Trash, so nothing is deleted for good without being asked.
pub fn move_to_trash(path: &Path) -> std::io::Result<()> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .ok_or_else(|| std::io::Error::other("no home folder"))?;
    let trash = data.join("Trash");
    let files = trash.join("files");
    let info = trash.join("info");
    std::fs::create_dir_all(&files)?;
    std::fs::create_dir_all(&info)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| std::io::Error::other("not a file"))?;
    let mut candidate = name.clone();
    let mut n = 1;
    while files.join(&candidate).exists() || info.join(format!("{candidate}.trashinfo")).exists() {
        candidate = format!("{name}.{n}");
        n += 1;
    }
    let now = jiff::Zoned::now().strftime("%Y-%m-%dT%H:%M:%S").to_string();
    let absolute = std::path::absolute(path)?;
    let encoded: String = absolute
        .to_string_lossy()
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            other => format!("%{other:02X}"),
        })
        .collect();
    let info_path = info.join(format!("{candidate}.trashinfo"));
    std::fs::write(
        &info_path,
        format!("[Trash Info]\nPath={encoded}\nDeletionDate={now}\n"),
    )?;
    if let Err(e) = std::fs::rename(path, files.join(&candidate)) {
        let _ = std::fs::remove_file(&info_path);
        return Err(e);
    }
    Ok(())
}

impl StubBackend {
    /// Loads queues at startup and remembers where to save them.
    pub fn apply_queues(&self, path: Option<PathBuf>, queues: QueueState) {
        {
            let mut state = self.lock_state();
            state.queues_path = path;
            state.model.download_queues = queues.clone();
            state.scheduler_checked_at = current_unix_seconds();
        }
        self.bus.publish(Event::DownloadQueuesChanged { queues });
        if self.current_download_source().is_some() {
            self.run_queues(current_unix_seconds());
        }
    }

    fn commit_queues(&self, change: impl FnOnce(&mut QueueState)) {
        let (queues, path) = {
            let mut state = self.lock_state();
            change(&mut state.model.download_queues);
            (state.model.download_queues.clone(), state.queues_path.clone())
        };
        if let Some(path) = path {
            let _ = queues::save_queues(&path, &queues);
        }
        self.bus.publish(Event::DownloadQueuesChanged { queues });
    }

    fn publish_attention(&self) {
        let (held, pending_power, fullscreen, clipboard_offer) = {
            let state = self.lock_state();
            (
                state.model.held_notifications.clone(),
                state.model.pending_power.clone(),
                state.model.window_fullscreen,
                state.model.clipboard_offer.clone(),
            )
        };
        self.bus.publish(Event::DownloadAttentionChanged {
            held,
            pending_power,
            fullscreen,
            clipboard_offer,
        });
    }

    fn publish_add(&self) {
        let state = self.lock_state().model.download_add.clone();
        self.bus.publish(Event::DownloadAddChanged { state });
    }

    /// The view reports whether the library is open.
    pub fn set_library_open(&self, open: bool) {
        self.lock_state().library_open = open;
    }

    /// A toast about a download, unless the library (which shows it anyway) is open or toasts are off.
    pub(super) fn download_toast(&self, message: String, action: Option<ToastAction<'_>>, always: bool) {
        let (open, enabled) = {
            let state = self.lock_state();
            (state.library_open, state.model.download_prefs.general.toast_on_start)
        };
        if (open || !enabled) && !always {
            return;
        }
        let action = action.map(|(label, command, args)| crate::toasts::ToastAction {
            label: label.to_string(),
            command: command.to_string(),
            command_args: args,
        });
        self.show_toast(message, action, Some(5000));
    }

    /// Shows a notification, or keeps it until full screen ends.
    pub fn notify_or_hold(&self, title: &str, body: &str, download_id: Option<u64>) {
        let hold = {
            let state = self.lock_state();
            state.model.window_fullscreen && state.model.download_prefs.general.hold_notifications_in_fullscreen
        };
        if hold {
            self.lock_state().model.held_notifications.push(HeldNotification {
                title: title.to_string(),
                body: body.to_string(),
                download_id,
            });
            self.publish_attention();
        } else if let Some(source) = self.current_download_source() {
            let _ = source.notify(title, body);
        }
    }

    /// A window or page entered or left full screen. Leaving shows the notifications kept meanwhile.
    pub fn set_window_fullscreen(&self, fullscreen: bool) {
        let released = {
            let mut state = self.lock_state();
            if state.model.window_fullscreen == fullscreen {
                return;
            }
            state.model.window_fullscreen = fullscreen;
            if fullscreen {
                Vec::new()
            } else {
                std::mem::take(&mut state.model.held_notifications)
            }
        };
        if let Some(source) = self.current_download_source() {
            for n in &released {
                let _ = source.notify(&n.title, &n.body);
            }
        }
        if released.len() > 1 {
            self.download_toast(
                format!("{} notifications arrived while you were full screen", released.len()),
                Some((
                    "Show",
                    "library.open",
                    vec![("section".to_string(), "downloads".to_string())],
                )),
                true,
            );
        }
        self.publish_attention();
        if !fullscreen {
            self.flush_held_web_notifications_if_unheld();
        }
    }

    /// The clipboard changed; offers a copied link of a watched type.
    pub fn clipboard_changed(&self, text: &str) {
        let offer = {
            let state = self.lock_state();
            state.model.download_prefs.general.clipboard.wants(text)
        };
        let Some(link) = offer else {
            return;
        };
        if self.lock_state().model.downloads.iter().any(|d| d.url == link) {
            return;
        }
        self.lock_state().model.clipboard_offer = Some(link);
        self.publish_attention();
    }

    // ----- Adding -----

    /// Where a new download of a kind goes: `video` and `music` to their categories' folders, `galleries` and
    /// `torrents` to folders of their own, each inside the main folder when downloads are sorted into folders, else the
    /// main folder.
    pub(super) fn sorted_folder(&self, kind: &str) -> String {
        let main = self.default_dir();
        let general = self.lock_state().model.download_prefs.general.clone();
        let dir = match kind {
            "galleries" | "torrents" if general.sort_into_folders => main.join(if kind == "galleries" {
                crate::downloads::categories::GALLERIES_FOLDER
            } else {
                crate::downloads::categories::TORRENTS_FOLDER
            }),
            "galleries" | "torrents" => main,
            id => general
                .folder_categories()
                .into_iter()
                .find(|c| c.id == id)
                .and_then(|c| c.folder)
                .map(|f| crate::downloads::categories::category_dir(&f, &main))
                .unwrap_or(main),
        };
        dir.to_string_lossy().into_owned()
    }

    pub(super) fn default_dir(&self) -> PathBuf {
        self.current_download_source()
            .map(|s| s.default_download_dir())
            .unwrap_or_else(default_user_downloads_dir)
    }

    fn queue_for(start: &StartWhen) -> String {
        match start {
            StartWhen::Now => MAIN_QUEUE.to_string(),
            StartWhen::Later => LATER_QUEUE.to_string(),
            StartWhen::Queue { id } => id.clone(),
        }
    }

    /// Adds one download into a queue (it starts when its queue lets it). Returns its id.
    #[allow(clippy::too_many_arguments)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn add_managed(
        &self,
        url: &str,
        filename: Option<String>,
        folder: Option<String>,
        category: Option<String>,
        description: Option<String>,
        start: &StartWhen,
        numbered: bool,
    ) -> Result<DownloadId, CommandError> {
        self.add_managed_with(url, filename, folder, category, description, start, numbered, |_| {})
    }

    /// Like [`Self::add_managed`]; `setup` finishes the row (checksum, cookie) before any queue can start it.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn add_managed_with(
        &self,
        url: &str,
        filename: Option<String>,
        folder: Option<String>,
        category: Option<String>,
        description: Option<String>,
        start: &StartWhen,
        numbered: bool,
        setup: impl FnOnce(&mut Download),
    ) -> Result<DownloadId, CommandError> {
        let before = self
            .lock_state()
            .model
            .downloads
            .iter()
            .map(|d| d.id.0)
            .max()
            .unwrap_or(0);
        // A category chosen in the dialog decides the folder when no folder was picked.
        let folder = folder.or_else(|| {
            let cat_id = category.as_deref()?;
            let state = self.lock_state();
            let cat = state
                .model
                .download_prefs
                .general
                .folder_categories()
                .into_iter()
                .find(|c| c.id == cat_id)?;
            drop(state);
            cat.folder.as_ref()?;
            let name = filename.clone().unwrap_or_else(|| infer_filename_from_url_str(url));
            let dir = self.default_dir();
            let mut cats = vec![cat.clone()];
            cats[0].extensions = vec![crate::downloads::categories::category_extension(&name)];
            Some(
                crate::downloads::categories::save_folder(&cats, &dir, &name)
                    .to_string_lossy()
                    .into_owned(),
            )
        });
        self.start_or_queue_download(
            url.to_string(),
            folder,
            filename,
            false,
            None,
            None,
            None,
            None,
            false,
            false,
        )?;
        let queue_id = Self::queue_for(start);
        let row = {
            let mut state = self.lock_state();
            let categories = state.model.download_prefs.general.folder_categories();
            let Some(row) = state
                .model
                .downloads
                .iter_mut()
                .filter(|d| d.id.0 > before)
                .max_by_key(|d| d.id.0)
            else {
                // A torrent address opened the torrent dialog instead.
                return Ok(DownloadId(0));
            };
            row.status = DownloadStatus::Queued;
            row.queue_id = (queue_id != MAIN_QUEUE).then(|| queue_id.clone());
            row.category = category.or_else(|| category_for(&categories, &row.filename).map(|c| c.id.clone()));
            row.description = description.unwrap_or_default();
            setup(row);
            if numbered {
                row.log_entries.push(DownloadLogEntry {
                    timestamp_unix: current_unix_seconds(),
                    level: DownloadLogLevel::Info,
                    message: "Added again; the file gets a numbered name".to_string(),
                });
            }
            row.clone()
        };
        self.bus.publish(Event::DownloadUpdated { download: row.clone() });
        // A batch looks at the queues once, when it is all in.
        if !self.lock_state().adding_batch {
            self.run_queues(current_unix_seconds());
        }
        Ok(row.id)
    }

    fn open_add_dialog(&self, input: Option<String>, mode: Option<AddMode>) {
        let request_id = {
            let mut state = self.lock_state();
            state.next_add_request_id += 1;
            state.next_add_request_id
        };
        let input = input.unwrap_or_default();
        let mode = mode.unwrap_or(if is_batch_pattern(&input) {
            AddMode::Batch
        } else if extract_links(&input).len() > 1 {
            AddMode::List
        } else {
            AddMode::Single
        });
        self.lock_state().model.download_add = Some(AddDialogState {
            request_id,
            mode,
            input: input.clone(),
            phase: AddPhase::Editing,
            folder: self.default_dir().to_string_lossy().into_owned(),
            category: None,
            expanded: Vec::new(),
            problem: None,
        });
        self.publish_add();
        if !input.trim().is_empty() {
            let _ = self.probe_add_input(input);
        }
    }

    fn update_add(&self, change: impl FnOnce(&mut AddDialogState)) {
        {
            let mut state = self.lock_state();
            let Some(dialog) = state.model.download_add.as_mut() else {
                return;
            };
            change(dialog);
        }
        self.publish_add();
    }

    fn probe_add_input(&self, input: String) -> CommandResult {
        let Some(dialog) = self.lock_state().model.download_add.clone() else {
            return Ok(());
        };
        let categories = self.lock_state().model.download_prefs.general.folder_categories();
        let default_dir = self.default_dir();
        match dialog.mode {
            AddMode::Batch => {
                let result = expand_batch(input.trim());
                self.update_add(|d| {
                    d.input = input.clone();
                    match result {
                        Ok(list) => {
                            d.problem = list.is_empty().then(|| "The pattern makes no addresses".to_string());
                            d.expanded = list;
                        }
                        Err(e) => {
                            d.expanded.clear();
                            d.problem = Some(e.to_string());
                        }
                    }
                });
                Ok(())
            }
            AddMode::List => {
                let list = parse_link_list(&input);
                self.update_add(|d| {
                    d.input = input.clone();
                    d.problem = list.is_empty().then(|| "No addresses found in the text".to_string());
                    d.expanded = list;
                });
                Ok(())
            }
            AddMode::Single => {
                let url = input.trim().to_string();
                if url.is_empty() {
                    return Ok(());
                }
                let lower = url.to_ascii_lowercase();
                if lower.starts_with("magnet:?")
                    || lower.split(['?', '#']).next().is_some_and(|p| p.ends_with(".torrent"))
                {
                    self.lock_state().model.download_add = None;
                    self.publish_add();
                    return self.handle_torrent_command(Command::DownloadTorrentOpen { source: url });
                }
                let url = if url.contains("://") {
                    url
                } else {
                    format!("https://{url}")
                };
                let policy = self.lock_state().model.download_prefs.general.duplicate_policy;
                let duplicate = duplicate_outcome(&self.lock_state().model.downloads, &url, policy);
                let guess = infer_filename_from_url_str(&url);
                let category = category_for(&categories, &guess).map(|c| c.id.clone());
                let folder = crate::downloads::categories::save_folder(&categories, &default_dir, &guess);
                self.update_add(|d| {
                    d.input = url.clone();
                    d.category = category;
                    d.folder = folder.to_string_lossy().into_owned();
                    d.phase = AddPhase::Probing;
                });
                if let DuplicateOutcome::Ask { existing } = duplicate {
                    let (name, finished) = self
                        .lock_state()
                        .model
                        .downloads
                        .iter()
                        .find(|d| d.id == existing)
                        .map(|d| (d.filename.clone(), d.status == DownloadStatus::Completed))
                        .unwrap_or_default();
                    self.update_add(|d| {
                        d.phase = AddPhase::Duplicate {
                            existing,
                            existing_name: name,
                            finished,
                        }
                    });
                    return Ok(());
                }
                let probe_row = Download {
                    url: url.clone(),
                    filename: guess,
                    ..Download::default()
                };
                let mut spec = build_download_spec_with_mtime(&probe_row, &default_dir, false, false);
                self.prepare_download_spec(&mut spec);
                match self.current_download_source() {
                    Some(source) => source.probe(dialog.request_id, spec),
                    // The gallery and tests have no server: show the info step from the address alone.
                    None => {
                        self.feed_add_probe(
                            dialog.request_id,
                            ProbeInfo {
                                final_url: url.clone(),
                                filename: infer_filename_from_url_str(&url),
                                ..ProbeInfo::default()
                            },
                        );
                        Ok(())
                    }
                }
            }
        }
    }

    /// The server answered the add dialog's probe.
    pub fn feed_add_probe(&self, request_id: u64, mut probe: ProbeInfo) {
        let categories = self.lock_state().model.download_prefs.general.folder_categories();
        let default_dir = self.default_dir();
        if probe.server_country.is_none() {
            probe.server_country = probe.server_ip.as_deref().and_then(crate::downloads::geo::country_of);
        }
        // A web page rather than a file: yt-dlp (with its extractors for thousands of sites, and its generic one for
        // pages with embedded media) gets the first look. If it finds no video, this dialog comes back as it was.
        let is_page = probe
            .mime_type
            .as_deref()
            .is_some_and(|m| m.starts_with("text/html") || m.starts_with("application/xhtml"));
        let waiting = self.lock_state().model.download_add.clone().filter(|d| {
            d.request_id == request_id && matches!(d.phase, AddPhase::Probing) && d.mode == AddMode::Single
        });
        if is_page && let Some(dialog) = waiting {
            let url = dialog.input.trim().to_string();
            let mut back = dialog;
            back.phase = AddPhase::Probing;
            self.lock_state().model.download_add = None;
            self.publish_add();
            let _ = self.open_video_panel(&url);
            let mut state = self.lock_state();
            if let Some(panel) = &state.model.video_panel {
                let id = panel.request_id;
                state.video_fallback = Some((id, Box::new(back), Box::new(probe)));
            }
            return;
        }
        self.show_add_probe(request_id, probe, &categories, &default_dir);
    }

    /// Puts the probe's answer in the add dialog: name, size, and the category's folder.
    pub(super) fn show_add_probe(
        &self,
        request_id: u64,
        probe: ProbeInfo,
        categories: &[crate::downloads::categories::Category],
        default_dir: &std::path::Path,
    ) {
        self.update_add(|d| {
            if d.request_id != request_id || !matches!(d.phase, AddPhase::Probing) {
                return;
            }
            let cat = category_for(categories, &probe.filename).map(|c| c.id.clone());
            d.folder = crate::downloads::categories::save_folder(categories, default_dir, &probe.filename)
                .to_string_lossy()
                .into_owned();
            d.category = cat;
            d.phase = AddPhase::Info { probe };
        });
    }

    /// The add dialog's probe failed; the download can still be added.
    pub fn feed_add_probe_failed(&self, request_id: u64, message: String) {
        self.update_add(|d| {
            if d.request_id == request_id && matches!(d.phase, AddPhase::Probing) {
                d.phase = AddPhase::ProbeFailed { message };
            }
        });
    }

    fn confirm_add(
        &self,
        name: &str,
        filename: Option<String>,
        folder: Option<String>,
        category: Option<String>,
        description: Option<String>,
        start: StartWhen,
    ) -> CommandResult {
        let dialog = self
            .lock_state()
            .model
            .download_add
            .clone()
            .ok_or_else(|| invalid(name, "The add dialog is not open"))?;
        let folder = folder.or(Some(dialog.folder.clone()));
        match dialog.mode {
            AddMode::Single => {
                let url = match &dialog.phase {
                    AddPhase::Info { probe } if !probe.final_url.is_empty() => dialog.input.clone(),
                    AddPhase::Editing | AddPhase::Probing | AddPhase::Info { .. } | AddPhase::ProbeFailed { .. } => {
                        dialog.input.clone()
                    }
                    AddPhase::Duplicate { .. } => return Err(invalid(name, "Answer the duplicate question first")),
                };
                if url.trim().is_empty() {
                    return Err(invalid(name, "Type an address first"));
                }
                let filename = filename.or_else(|| match &dialog.phase {
                    AddPhase::Info { probe } if !probe.filename.is_empty() => Some(probe.filename.clone()),
                    _ => None,
                });
                self.add_managed(
                    &url,
                    filename,
                    folder,
                    category.or(dialog.category),
                    description,
                    &start,
                    false,
                )?;
            }
            AddMode::Batch | AddMode::List => {
                if dialog.expanded.is_empty() {
                    return Err(invalid(
                        name,
                        dialog.problem.unwrap_or_else(|| "Nothing to add".to_string()),
                    ));
                }
                for url in &dialog.expanded {
                    self.add_managed(
                        url,
                        None,
                        folder.clone(),
                        category.clone(),
                        description.clone(),
                        &start,
                        false,
                    )?;
                }
            }
        }
        self.lock_state().model.download_add = None;
        self.publish_add();
        Ok(())
    }

    // ----- Queues -----

    /// Starts what the queues let start, retries what they retry, and handles queues that are done.
    pub fn run_queues(&self, now: u64) {
        let (to_start, to_retry, done) = {
            let mut state = self.lock_state();
            let rows = state.model.downloads.clone();
            let queues = state.model.download_queues.clone();
            let mut start = Vec::new();
            let mut retry = Vec::new();
            let mut done = Vec::new();
            for q in &queues.queues {
                start.extend(queues.to_start(&q.id, &rows, now));
                retry.extend(queues.to_retry(&q.id, &rows));
                if queues.is_done(&q.id, &rows) && !state.model.download_queues.done_fired.contains(&q.id) {
                    done.push((q.id.clone(), q.name.clone(), q.when_done));
                }
            }
            for id in &retry {
                state.model.download_queues.note_retry(*id);
            }
            for (id, _, _) in &done {
                state.model.download_queues.done_fired.push(id.clone());
                // A queue other than the main one stops once it is done.
                if id != MAIN_QUEUE
                    && let Some(q) = state.model.download_queues.queue_mut(id)
                {
                    q.running = false;
                }
            }
            (start, retry, done)
        };
        for id in to_start {
            self.start_queued(id);
        }
        for id in to_retry {
            let _ = crate::BrowserCore::invoke(self, Command::DownloadRetry { download_id: id });
        }
        let changed = !done.is_empty();
        for (_, queue_name, action) in done {
            self.queue_done(&queue_name, action, now);
        }
        if changed {
            self.commit_queues(|_| {});
        }
    }

    fn start_queued(&self, id: DownloadId) {
        let source = self.current_download_source();
        let (row, preserve) = {
            let mut state = self.lock_state();
            let preserve = state.model.settings.downloads_preserve_server_mtime;
            let Some(row) = state.model.downloads.iter_mut().find(|d| d.id == id) else {
                return;
            };
            if row.status != DownloadStatus::Queued {
                return;
            }
            if source.is_none() || row.simulated {
                row.status = DownloadStatus::InProgress;
                row.simulated = true;
                row.speed_bytes_per_sec = Some(1_200_000);
                row.total_bytes.get_or_insert(4_800_000);
            } else {
                row.status = DownloadStatus::Probing;
            }
            row.updated_at_unix = current_unix_seconds();
            (row.clone(), preserve)
        };
        self.bus.publish(Event::DownloadUpdated { download: row.clone() });
        self.download_toast(
            format!("Downloading {}", row.filename),
            Some((
                "Show",
                "library.open",
                vec![("section".to_string(), "downloads".to_string())],
            )),
            false,
        );
        if let Some(source) = source
            && !row.simulated
        {
            let default_dir = source.default_download_dir();
            let spec = build_download_spec_with_mtime(&row, &default_dir, !row.filename.is_empty(), preserve);
            if let Err(e) = source.start(&row, spec) {
                self.feed_engine_failed(id, crate::model::DownloadErrorKind::Other, e.to_string(), true);
            }
        }
    }

    fn queue_done(&self, queue_name: &str, action: WhenDone, now: u64) {
        match action {
            WhenDone::Nothing => {}
            WhenDone::Notify => self.notify_or_hold("Queue finished", queue_name, None),
            WhenDone::Sound => {
                if let Some(source) = self.current_download_source() {
                    let _ = source.play_sound();
                }
            }
            WhenDone::QuitZendia | WhenDone::Sleep | WhenDone::Hibernate | WhenDone::ShutDown => {
                self.lock_state().model.pending_power = Some(PendingPowerAction {
                    action,
                    queue_name: queue_name.to_string(),
                    at_unix: now + POWER_WARNING_SECS,
                });
                self.publish_attention();
            }
        }
    }

    /// The scheduler: the UI calls this about every 20 seconds. Fires schedules, holds queues over their quota,
    /// runs queues, and carries out a power action whose warning ran out.
    pub fn tick_downloads(&self, now: u64) {
        let tz = system_time_zone();
        let (since, steps) = {
            let state = self.lock_state();
            let since = if state.scheduler_checked_at == 0 {
                now
            } else {
                state.scheduler_checked_at
            };
            let steps: Vec<(String, ScheduleStep)> = state
                .model
                .download_queues
                .queues
                .iter()
                .map(|q| (q.id.clone(), q.schedule.due(since, now, &tz)))
                .filter(|(_, s)| *s != ScheduleStep::None)
                .collect();
            (since, steps)
        };
        let _ = since;
        self.lock_state().scheduler_checked_at = now;
        for (queue_id, step) in &steps {
            match step {
                ScheduleStep::Start { at } => {
                    self.commit_queues(|qs| {
                        qs.done_fired.retain(|d| d != queue_id);
                        if let Some(q) = qs.queue_mut(queue_id) {
                            q.running = true;
                            q.schedule.last_start_fired = Some(*at);
                        }
                    });
                }
                ScheduleStep::Stop { at } => {
                    self.commit_queues(|qs| {
                        if let Some(q) = qs.queue_mut(queue_id) {
                            q.running = false;
                            q.schedule.last_stop_fired = Some(*at);
                        }
                    });
                    self.hold_queue(queue_id, "The queue's schedule stopped it");
                }
                ScheduleStep::None => {}
            }
        }
        // Queues over their quota wait; their running downloads go back to waiting.
        let over: Vec<String> = {
            let state = self.lock_state();
            state
                .model
                .download_queues
                .queues
                .iter()
                .filter(|q| q.quota.is_some() && state.model.download_queues.quota_resumes_at(&q.id, now).is_some())
                .map(|q| q.id.clone())
                .collect()
        };
        for queue_id in over {
            self.hold_queue(
                &queue_id,
                "The queue reached its data quota; it goes on when the quota allows",
            );
        }
        self.run_queues(now);
        let due_power = {
            let mut state = self.lock_state();
            match &state.model.pending_power {
                Some(p) if p.at_unix <= now => state.model.pending_power.take(),
                _ => None,
            }
        };
        if let Some(power) = due_power {
            self.publish_attention();
            if let Some(source) = self.current_download_source() {
                let _ = source.power_action(power.action);
            }
        }
        self.update_taskbar();
    }

    /// Puts a queue's running downloads back to waiting (paused in the engine).
    fn hold_queue(&self, queue_id: &str, reason: &str) {
        let held: Vec<Download> = {
            let mut state = self.lock_state();
            let mut held = Vec::new();
            for row in state.model.downloads.iter_mut().filter(|d| queue_of(d) == queue_id) {
                if matches!(row.status, DownloadStatus::InProgress | DownloadStatus::Probing) {
                    row.status = DownloadStatus::Queued;
                    row.speed_bytes_per_sec = None;
                    row.log_entries.push(DownloadLogEntry {
                        timestamp_unix: current_unix_seconds(),
                        level: DownloadLogLevel::Info,
                        message: reason.to_string(),
                    });
                    held.push(row.clone());
                }
            }
            held
        };
        let source = self.current_download_source();
        for row in held {
            if let Some(source) = &source
                && !row.simulated
            {
                let _ = source.pause(&row);
            }
            self.bus.publish(Event::DownloadUpdated { download: row });
        }
    }

    /// Records bytes a download transferred, for its queue's quota.
    pub(super) fn note_transferred(&self, id: DownloadId, delta: u64) {
        if delta == 0 {
            return;
        }
        let mut state = self.lock_state();
        let Some(queue) = state
            .model
            .downloads
            .iter()
            .find(|d| d.id == id)
            .map(|d| queue_of(d).to_string())
        else {
            return;
        };
        if state
            .model
            .download_queues
            .queue(&queue)
            .is_some_and(|q| q.quota.is_some())
        {
            state
                .model
                .download_queues
                .record_transfer(&queue, delta, current_unix_seconds());
        }
    }

    pub(super) fn update_taskbar(&self) {
        let (enabled, progress, running) = {
            let state = self.lock_state();
            let running = state
                .model
                .downloads
                .iter()
                .filter(|d| crate::downloads::is_active_transfer(d))
                .count() as u32;
            (
                state.model.download_prefs.general.taskbar_progress,
                crate::downloads::aggregate_active_progress(&state.model.downloads),
                running,
            )
        };
        if let Some(source) = self.current_download_source() {
            source.taskbar_progress(if enabled { progress } else { None }, if enabled { running } else { 0 });
        }
    }

    // ----- Finishing -----

    /// After a download finished: applies a move asked for while it ran, then its finish actions.
    pub(super) fn after_finished(&self, id: DownloadId) {
        let (row, defaults) = {
            let state = self.lock_state();
            let Some(row) = state.model.downloads.iter().find(|d| d.id == id).cloned() else {
                return;
            };
            (row, state.model.download_prefs.general.finish_defaults.clone())
        };
        // Keep the quota's usage across restarts.
        let has_quota = self
            .lock_state()
            .model
            .download_queues
            .queue(queue_of(&row))
            .is_some_and(|q| q.quota.is_some());
        if has_quota {
            self.commit_queues(|_| {});
        }
        let mut path = row.target_path.clone().unwrap_or_default();
        if let Some(target) = row.pending_move.clone() {
            match move_file(Path::new(&path), Path::new(&target)) {
                Ok(()) => {
                    path = target.clone();
                    self.set_row_path(id, &target, None);
                }
                Err(e) => self.log_row(id, DownloadLogLevel::Error, format!("Could not move the file: {e}")),
            }
        }
        if row.kind == DownloadKind::Torrent {
            return;
        }
        self.download_toast(
            format!("{} finished", row.filename),
            Some((
                "Open",
                "download.open",
                vec![("download_id".to_string(), id.0.to_string())],
            )),
            false,
        );
        let actions = row.finish.clone().unwrap_or_default().over(&defaults);
        let source = self.current_download_source();
        let mut extract = false;
        for step in plan_finish(&actions, &path, &row.url) {
            match step {
                FinishStep::Notify { title, body } => self.notify_or_hold(&title, &body, Some(id.0)),
                FinishStep::Sound => {
                    if let Some(s) = &source {
                        let _ = s.play_sound();
                    }
                }
                FinishStep::Open { path } => {
                    if !row.open_when_done
                        && let Some(s) = &source
                    {
                        let _ = s.open_file(Path::new(&path));
                    }
                }
                FinishStep::OpenFolder { path } => {
                    if let Some(s) = &source {
                        let _ = s.reveal_in_folder(Path::new(&path));
                    }
                }
                FinishStep::Extract { .. } => extract = true,
                FinishStep::AddToMedia => {}
                FinishStep::Run { program, args } => {
                    if let Some(s) = &source
                        && let Err(e) = s.run_program(&program, &args)
                    {
                        self.log_row(id, DownloadLogLevel::Error, format!("The finish command failed: {e}"));
                    }
                }
            }
        }
        self.archive_after_finish(id, extract);
        self.run_queues(current_unix_seconds());
    }

    fn set_row_path(&self, id: DownloadId, path: &str, filename: Option<&str>) {
        let row = {
            let mut state = self.lock_state();
            let Some(row) = state.model.downloads.iter_mut().find(|d| d.id == id) else {
                return;
            };
            row.target_path = Some(path.to_string());
            row.target_folder = Path::new(path).parent().map(|p| p.to_string_lossy().into_owned());
            row.filename = filename
                .map(str::to_string)
                .or_else(|| Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_else(|| row.filename.clone());
            row.pending_move = None;
            row.clone()
        };
        self.bus.publish(Event::DownloadUpdated { download: row });
    }

    pub(super) fn log_row(&self, id: DownloadId, level: DownloadLogLevel, message: String) {
        let row = {
            let mut state = self.lock_state();
            let Some(row) = state.model.downloads.iter_mut().find(|d| d.id == id) else {
                return;
            };
            row.log_entries.push(DownloadLogEntry {
                timestamp_unix: current_unix_seconds(),
                level,
                message,
            });
            row.clone()
        };
        self.bus.publish(Event::DownloadUpdated { download: row });
    }

    fn save_properties(&self, name: &str, id: DownloadId, props: DownloadProperties) -> CommandResult {
        let row = self
            .lock_state()
            .model
            .downloads
            .iter()
            .find(|d| d.id == id)
            .cloned()
            .ok_or_else(|| CommandError::TargetNotFound {
                command: name.to_string(),
                target: format!("download {}", id.0),
            })?;
        if let Some(f) = &props.filename
            && (f.trim().is_empty() || f.contains('/') || f == "." || f == "..")
        {
            return Err(invalid(name, "A file name cannot be empty or contain /"));
        }
        let new_name = props.filename.clone().unwrap_or_else(|| row.filename.clone());
        let new_folder = props
            .folder
            .clone()
            .or_else(|| row.target_folder.clone())
            .or_else(|| {
                row.target_path
                    .as_deref()
                    .and_then(|p| Path::new(p).parent())
                    .map(|p| p.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| self.default_dir().to_string_lossy().into_owned());
        let new_path = Path::new(&new_folder).join(&new_name).to_string_lossy().into_owned();
        let moving = row.target_path.as_deref() != Some(new_path.as_str())
            && (props.filename.is_some() || props.folder.is_some());
        {
            let mut state = self.lock_state();
            if let Some(r) = state.model.downloads.iter_mut().find(|d| d.id == id) {
                if let Some(d) = props.description {
                    r.description = d;
                }
                if let Some(c) = props.category {
                    r.category = Some(c).filter(|c| !c.is_empty());
                }
                if props.finish.is_some() {
                    r.finish = props.finish;
                }
            }
        }
        if moving {
            match row.status {
                // A finished file moves now.
                DownloadStatus::Completed if row.file_exists => {
                    let from = row.target_path.clone().unwrap_or_default();
                    move_file(Path::new(&from), Path::new(&new_path))
                        .map_err(|e| CommandError::Failed(format!("Could not move the file: {e}")))?;
                    self.set_row_path(id, &new_path, Some(&new_name));
                }
                // Not started yet: the new name and folder are simply used.
                DownloadStatus::Queued | DownloadStatus::Paused if row.bytes_received == 0 => {
                    self.set_row_path(id, &new_path, Some(&new_name));
                }
                // Running or partly there: moved once finished.
                _ => {
                    let mut state = self.lock_state();
                    if let Some(r) = state.model.downloads.iter_mut().find(|d| d.id == id) {
                        r.pending_move = Some(new_path.clone());
                    }
                }
            }
        }
        let row = self.lock_state().model.downloads.iter().find(|d| d.id == id).cloned();
        if let Some(row) = row {
            self.bus.publish(Event::DownloadUpdated { download: row });
        }
        Ok(())
    }

    fn delete_rows(&self, ids: Vec<DownloadId>, with_files: bool) -> CommandResult {
        let mut failures = Vec::new();
        for id in ids {
            let row = self.lock_state().model.downloads.iter().find(|d| d.id == id).cloned();
            let Some(row) = row else {
                continue;
            };
            if with_files
                && row.kind != DownloadKind::Torrent
                && let Some(path) = row.target_path.as_deref().filter(|p| Path::new(p).is_file())
                && let Err(e) = move_to_trash(Path::new(path))
            {
                failures.push(format!("{}: {e}", row.filename));
                continue;
            }
            if row.kind == DownloadKind::Torrent && with_files {
                if let Some(source) = self.current_download_source() {
                    let _ = source.remove(&row, true);
                }
                self.lock_state().model.downloads.retain(|d| d.id != id);
                self.bus.publish(Event::DownloadRemoved { download_id: id });
                continue;
            }
            crate::BrowserCore::invoke(self, Command::DownloadRemove { download_id: id })?;
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(CommandError::Failed(format!(
                "Could not move to the Trash (left in the list): {}",
                failures.join("; ")
            )))
        }
    }

    pub(super) fn handle_managing_command(&self, command: Command) -> CommandResult {
        let name = command.name().to_string();
        match command {
            Command::DownloadAddDialogOpen { input, mode } => {
                let mode = mode.as_deref().map(|m| match m {
                    "batch" => AddMode::Batch,
                    "list" => AddMode::List,
                    _ => AddMode::Single,
                });
                self.open_add_dialog(input, mode);
                Ok(())
            }
            Command::DownloadAddDialogProbe { input } => {
                if self.lock_state().model.download_add.is_none() {
                    self.open_add_dialog(None, None);
                }
                self.probe_add_input(input)
            }
            Command::DownloadAddDialogConfirm {
                filename,
                folder,
                category,
                description,
                start,
            } => self.confirm_add(&name, filename, folder, category, description, start),
            Command::DownloadAddDialogDuplicate { choice } => {
                let dialog = self.lock_state().model.download_add.clone();
                let Some(AddDialogState {
                    phase: AddPhase::Duplicate { existing, finished, .. },
                    request_id,
                    input,
                    ..
                }) = dialog
                else {
                    return Err(invalid(&name, "There is no duplicate question"));
                };
                match choice.as_str() {
                    "number" => {
                        self.update_add(|d| d.phase = AddPhase::Probing);
                        // Ask the server as for a new address; the file gets a numbered name when added.
                        let default_dir = self.default_dir();
                        let row = Download {
                            url: input.clone(),
                            filename: infer_filename_from_url_str(&input),
                            ..Download::default()
                        };
                        let spec = build_download_spec_with_mtime(&row, &default_dir, false, false);
                        match self.current_download_source() {
                            Some(source) => source.probe(request_id, spec),
                            None => {
                                self.feed_add_probe(
                                    request_id,
                                    ProbeInfo {
                                        final_url: input.clone(),
                                        filename: row.filename,
                                        ..ProbeInfo::default()
                                    },
                                );
                                Ok(())
                            }
                        }
                    }
                    "resume" | "open" => {
                        self.lock_state().model.download_add = None;
                        self.publish_add();
                        if finished || choice == "open" {
                            crate::BrowserCore::invoke(self, Command::DownloadOpen { download_id: existing })
                        } else {
                            crate::BrowserCore::invoke(self, Command::DownloadResume { download_id: existing })
                        }
                    }
                    _ => {
                        self.lock_state().model.download_add = None;
                        self.publish_add();
                        Ok(())
                    }
                }
            }
            Command::DownloadAddDialogClose => {
                self.lock_state().model.download_add = None;
                self.publish_add();
                Ok(())
            }
            Command::DownloadAddBatch { pattern, folder, start } => {
                let list = expand_batch(pattern.trim()).map_err(|e| invalid(&name, e.to_string()))?;
                for url in list {
                    self.add_managed(&url, None, folder.clone(), None, None, &start, false)?;
                }
                Ok(())
            }
            Command::DownloadAddList { text, folder, start } => {
                let list = parse_link_list(&text);
                if list.is_empty() {
                    return Err(invalid(&name, "No addresses found in the text"));
                }
                for url in list {
                    self.add_managed(&url, None, folder.clone(), None, None, &start, false)?;
                }
                Ok(())
            }
            Command::DownloadImportList { path } => {
                let text = std::fs::read_to_string(&path).map_err(|e| CommandError::Failed(format!("{path}: {e}")))?;
                self.open_add_dialog(Some(text.clone()), Some(AddMode::List));
                self.probe_add_input(text)
            }
            Command::DownloadExportList { path } => {
                let list: Vec<String> = self
                    .lock_state()
                    .model
                    .downloads
                    .iter()
                    .map(|d| d.url.clone())
                    .collect();
                std::fs::write(&path, export_link_list(&list)).map_err(|e| CommandError::Failed(format!("{path}: {e}")))
            }
            Command::DownloadPropertiesOpen { download_id } => {
                if !self.lock_state().model.downloads.iter().any(|d| d.id == download_id) {
                    return Err(invalid(&name, "No such download"));
                }
                self.request_view(crate::events::ViewRequest::OpenDownloadProperties { download_id });
                Ok(())
            }
            Command::DownloadPropertiesSave {
                download_id,
                properties,
            } => self.save_properties(&name, download_id, *properties),
            Command::DownloadDelete { download_id, with_file } => self.delete_rows(vec![download_id], with_file),
            Command::DownloadDeleteCompleted { with_files } => {
                let ids: Vec<DownloadId> = self
                    .lock_state()
                    .model
                    .downloads
                    .iter()
                    .filter(|d| d.status == DownloadStatus::Completed)
                    .map(|d| d.id)
                    .collect();
                self.delete_rows(ids, with_files)
            }
            Command::DownloadRedownload { download_id } => {
                let row = self
                    .lock_state()
                    .model
                    .downloads
                    .iter()
                    .find(|d| d.id == download_id)
                    .cloned()
                    .ok_or_else(|| invalid(&name, "No such download"))?;
                self.add_managed(
                    &row.url,
                    None,
                    row.target_folder.clone(),
                    row.category.clone(),
                    None,
                    &StartWhen::Now,
                    true,
                )?;
                Ok(())
            }
            Command::DownloadQueueSave { queue } => {
                let mut queue = *queue;
                if queue.name.trim().is_empty() {
                    return Err(invalid(&name, "A queue needs a name"));
                }
                if let Some(quota) = queue.quota
                    && (quota.bytes == 0 || quota.hours == 0)
                {
                    queue.quota = None;
                }
                let wake = (queue.schedule.enabled && queue.schedule.wake).then(|| queue.clone());
                self.commit_queues(|qs| {
                    if queue.id.is_empty() {
                        queue.id = qs.allocate_id();
                        qs.queues.push(queue.clone());
                    } else if let Some(existing) = qs.queue_mut(&queue.id) {
                        // The fired marks belong to the scheduler, not to the form.
                        let fired = (existing.schedule.last_start_fired, existing.schedule.last_stop_fired);
                        *existing = queue.clone();
                        existing.schedule.last_start_fired = fired.0;
                        existing.schedule.last_stop_fired = fired.1;
                    }
                });
                if let Some(q) = wake
                    && let Some(source) = self.current_download_source()
                {
                    let next = q.schedule.next_start(current_unix_seconds(), &system_time_zone());
                    if let Err(advice) = source.schedule_wake(&q.id, next) {
                        self.notify_or_hold("Waking the computer is not set up", &advice, None);
                    }
                }
                self.run_queues(current_unix_seconds());
                Ok(())
            }
            Command::DownloadQueueRemove { id } => {
                if id == MAIN_QUEUE || id == LATER_QUEUE {
                    return Err(invalid(&name, "The main and Download later queues stay"));
                }
                let moved: Vec<Download> = {
                    let mut state = self.lock_state();
                    state
                        .model
                        .downloads
                        .iter_mut()
                        .filter(|d| d.queue_id.as_deref() == Some(id.as_str()))
                        .map(|d| {
                            d.queue_id = None;
                            d.clone()
                        })
                        .collect()
                };
                for row in moved {
                    self.bus.publish(Event::DownloadUpdated { download: row });
                }
                self.commit_queues(|qs| qs.queues.retain(|q| q.id != id));
                Ok(())
            }
            Command::DownloadQueueStart { id } => {
                self.commit_queues(|qs| {
                    qs.done_fired.retain(|d| *d != id);
                    if let Some(q) = qs.queue_mut(&id) {
                        q.running = true;
                    }
                });
                // Paused members of a started queue wait for their turn.
                let woken: Vec<Download> = {
                    let mut state = self.lock_state();
                    state
                        .model
                        .downloads
                        .iter_mut()
                        .filter(|d| queue_of(d) == id && d.status == DownloadStatus::Paused)
                        .map(|d| {
                            d.status = DownloadStatus::Queued;
                            d.clone()
                        })
                        .collect()
                };
                for row in woken {
                    self.bus.publish(Event::DownloadUpdated { download: row });
                }
                self.run_queues(current_unix_seconds());
                Ok(())
            }
            Command::DownloadQueueStop { id } => {
                self.commit_queues(|qs| {
                    if let Some(q) = qs.queue_mut(&id) {
                        q.running = false;
                    }
                });
                self.hold_queue(&id, "The queue was stopped");
                Ok(())
            }
            Command::DownloadQueueMoveItem { download_id, delta } => {
                let rows = self.lock_state().model.downloads.clone();
                let queue = rows
                    .iter()
                    .find(|d| d.id == download_id)
                    .map(|d| queue_of(d).to_string())
                    .ok_or_else(|| invalid(&name, "No such download"))?;
                self.commit_queues(|qs| qs.move_in_order(&queue, &rows, download_id, delta.signum()));
                Ok(())
            }
            Command::DownloadQueueAssign { download_ids, queue_id } => {
                if self.lock_state().model.download_queues.queue(&queue_id).is_none() {
                    return Err(invalid(&name, "No such queue"));
                }
                let moved: Vec<Download> = {
                    let mut state = self.lock_state();
                    state
                        .model
                        .downloads
                        .iter_mut()
                        .filter(|d| download_ids.contains(&d.id.0))
                        .map(|d| {
                            d.queue_id = (queue_id != MAIN_QUEUE).then(|| queue_id.clone());
                            // Waiting rows wait in the new queue; running ones go on.
                            if d.status == DownloadStatus::Paused && d.bytes_received == 0 {
                                d.status = DownloadStatus::Queued;
                            }
                            d.clone()
                        })
                        .collect()
                };
                for row in moved {
                    self.bus.publish(Event::DownloadUpdated { download: row });
                }
                self.run_queues(current_unix_seconds());
                Ok(())
            }
            Command::DownloadPowerCancel => {
                self.lock_state().model.pending_power = None;
                self.publish_attention();
                Ok(())
            }
            Command::DownloadPrefsSetGeneral { general } => {
                let mut general = *general;
                general.categories.retain(|c| !c.name.trim().is_empty());
                for c in &mut general.categories {
                    c.extensions = c
                        .extensions
                        .iter()
                        .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
                        .filter(|e| !e.is_empty())
                        .collect();
                }
                if !general.categories.iter().any(|c| c.id == "other") {
                    general.categories.extend(
                        crate::downloads::categories::built_in_categories()
                            .into_iter()
                            .filter(|c| c.id == "other"),
                    );
                }
                let (prefs, path) = {
                    let mut state = self.lock_state();
                    state.model.download_prefs.general = general;
                    (state.model.download_prefs.clone(), state.download_prefs_path.clone())
                };
                if let Some(path) = path {
                    download_prefs::save_download_prefs(&path, &prefs)
                        .map_err(|e| CommandError::Failed(format!("Could not save the download settings: {e}")))?;
                }
                self.bus.publish(Event::DownloadPrefsChanged { prefs });
                Ok(())
            }
            Command::DownloadClipboardAnswer { take } => {
                let offer = self.lock_state().model.clipboard_offer.take();
                self.publish_attention();
                if take && let Some(link) = offer {
                    self.open_add_dialog(Some(link), None);
                }
                Ok(())
            }
            command @ (Command::DownloadArchiveTest { .. }
            | Command::DownloadArchiveExtract { .. }
            | Command::DownloadArchiveCancel { .. }
            | Command::DownloadArchiveRepair { .. }
            | Command::DownloadArchiveDismiss { .. }
            | Command::DownloadArchiveAskPassword { .. }
            | Command::DownloadGrabberAdd { .. }
            | Command::DownloadGrabberCollect { .. }
            | Command::DownloadGrabberToggle { .. }
            | Command::DownloadGrabberExpandPackage { .. }
            | Command::DownloadGrabberRename { .. }
            | Command::DownloadGrabberRemove { .. }
            | Command::DownloadGrabberClear
            | Command::DownloadGrabberLookUp
            | Command::DownloadGrabberStart { .. }
            | Command::DownloadGrabberZipOpen { .. }
            | Command::DownloadGrabberZipToggle { .. }
            | Command::DownloadGrabberZipFetch
            | Command::DownloadGrabberZipClose
            | Command::DownloadClickNLoadAnswer { .. }
            | Command::DownloadPrefsSetClickNLoad { .. }
            | Command::DownloadGrabberSetFilters { .. }
            | Command::DownloadPrefsSetOutside { .. }
            | Command::DownloadAria2NewSecret
            | Command::DownloadAccountsChoose { .. }
            | Command::DownloadAccountsSignIn { .. }
            | Command::DownloadAccountsAddToken { .. }
            | Command::DownloadAccountsSignInPassword { .. }
            | Command::DownloadAccountsCancelSignIn
            | Command::DownloadAccountsRemove { .. }
            | Command::DownloadAccountsMove { .. }
            | Command::DownloadAccountsRefresh
            | Command::DownloadPrefsSetAccounts { .. }
            | Command::DownloadSetDirect { .. }
            | Command::DownloadVideoButton
            | Command::DownloadVideoGalleryLimit { .. }
            | Command::DownloadVideoButtonHide
            | Command::DownloadVideoButtonPick { .. }
            | Command::DownloadVideoOpen { .. }
            | Command::DownloadVideoOpenMedia { .. }
            | Command::DownloadVideoPick { .. }
            | Command::DownloadVideoFormat { .. }
            | Command::DownloadVideoToggleEntry { .. }
            | Command::DownloadVideoTickAll { .. }
            | Command::DownloadVideoWholePlaylist { .. }
            | Command::DownloadVideoStart { .. }
            | Command::DownloadVideoClose
            | Command::DownloadHelpersRefresh
            | Command::DownloadHelpersInstall { .. }
            | Command::DownloadHelpersRollBack { .. }
            | Command::DownloadHelpersCheckUpdates
            | Command::DownloadHelpersSetOwn { .. }
            | Command::DownloadVideoSetOptions { .. }
            | Command::DownloadPrefsSetVideo { .. }
            | Command::DownloadArchivePassword { .. }
            | Command::DownloadArchiveAddPassword { .. }
            | Command::DownloadArchiveForgetPasswords
            | Command::DownloadPrefsSetArchives { .. }) => self.handle_archive_command(command),
            other => Err(CommandError::UnknownCommand(other.name().to_string())),
        }
    }
}

/// Moves a file, across filesystems too (copy then remove), never over an existing file.
pub fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if to.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("{} exists", to.display()),
        ));
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(e) if e.raw_os_error() == Some(18) => {
            std::fs::copy(from, to)?;
            std::fs::remove_file(from)
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::super::with_slashes;
    use super::*;
    use crate::BrowserCore;
    use crate::download_source::DownloadSource;
    use crate::downloads::queues::{Queue, Quota};
    use crate::downloads::scheduler::{ClockTime, Schedule};
    use std::sync::{Arc, Mutex};
    use zendia_download_protocol::DownloadSpec;

    #[derive(Default)]
    struct Recorder {
        started: Mutex<Vec<DownloadId>>,
        paused: Mutex<Vec<DownloadId>>,
        probes: Mutex<Vec<(u64, String)>>,
        notes: Mutex<Vec<String>>,
        power: Mutex<Vec<WhenDone>>,
        runs: Mutex<Vec<(String, Vec<String>)>>,
    }

    impl DownloadSource for Recorder {
        fn default_download_dir(&self) -> PathBuf {
            PathBuf::from("/tmp/zd3")
        }
        fn start(&self, d: &Download, _: DownloadSpec) -> CommandResult {
            self.started.lock().unwrap().push(d.id);
            Ok(())
        }
        fn pause(&self, d: &Download) -> CommandResult {
            self.paused.lock().unwrap().push(d.id);
            Ok(())
        }
        fn resume(&self, _: &Download, _: DownloadSpec) -> CommandResult {
            Ok(())
        }
        fn retry(&self, d: &Download, _: DownloadSpec) -> CommandResult {
            self.started.lock().unwrap().push(d.id);
            Ok(())
        }
        fn cancel(&self, _: &Download) -> CommandResult {
            Ok(())
        }
        fn remove(&self, _: &Download, _: bool) -> CommandResult {
            Ok(())
        }
        fn probe(&self, request_id: u64, spec: DownloadSpec) -> CommandResult {
            self.probes.lock().unwrap().push((request_id, spec.url));
            Ok(())
        }
        fn notify(&self, title: &str, body: &str) -> CommandResult {
            self.notes.lock().unwrap().push(format!("{title}: {body}"));
            Ok(())
        }
        fn power_action(&self, action: WhenDone) -> CommandResult {
            self.power.lock().unwrap().push(action);
            Ok(())
        }
        fn run_program(&self, program: &str, args: &[String]) -> CommandResult {
            self.runs.lock().unwrap().push((program.to_string(), args.to_vec()));
            Ok(())
        }
    }

    fn core() -> (StubBackend, Arc<Recorder>) {
        let core = StubBackend::new();
        let rec = Arc::new(Recorder::default());
        core.attach_download_source(rec.clone() as Arc<dyn DownloadSource>);
        (core, rec)
    }

    fn run(core: &StubBackend, name: &str, args: &[(&str, &str)]) -> CommandResult {
        let args: Vec<(String, String)> = args.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        core.invoke(Command::from_name_and_args(name, &args)?)
    }

    #[test]
    fn the_add_dialog_probes_then_adds_into_the_category_folder() {
        let (core, rec) = core();
        run(
            &core,
            "download.add_dialog.open",
            &[("input", "https://x.example/song.flac")],
        )
        .unwrap();
        let dialog = core.model().download_add.unwrap();
        assert_eq!(dialog.phase, AddPhase::Probing);
        assert_eq!(dialog.category.as_deref(), Some("music"));
        assert_eq!(rec.probes.lock().unwrap()[0].1, "https://x.example/song.flac");
        core.feed_add_probe(
            dialog.request_id,
            ProbeInfo {
                final_url: "https://cdn.example/song.flac".into(),
                filename: "Song.flac".into(),
                total_bytes: Some(30_000_000),
                server_ip: Some("1.0.0.7".into()),
                ..ProbeInfo::default()
            },
        );
        let AddPhase::Info { probe } = core.model().download_add.unwrap().phase else {
            panic!("info step expected");
        };
        assert_eq!(probe.server_country.as_deref(), Some("AU"));
        run(&core, "download.add_dialog.confirm", &[("description", "for the trip")]).unwrap();
        let model = core.model();
        assert!(model.download_add.is_none());
        let row = model.downloads.last().unwrap();
        assert_eq!(row.filename, "Song.flac");
        assert_eq!(row.category.as_deref(), Some("music"));
        assert_eq!(row.description, "for the trip");
        assert_eq!(row.status, DownloadStatus::Probing, "the main queue starts it at once");
        assert_eq!(*rec.started.lock().unwrap(), vec![row.id]);
    }

    #[test]
    fn batches_lists_and_duplicates() {
        let (core, rec) = core();
        run(
            &core,
            "download.add_batch",
            &[("pattern", "https://x.example/p[1-3].jpg"), ("start", "later")],
        )
        .unwrap();
        let model = core.model();
        let later: Vec<&Download> = model
            .downloads
            .iter()
            .filter(|d| d.queue_id.as_deref() == Some(LATER_QUEUE))
            .collect();
        assert_eq!(later.len(), 3);
        assert!(
            later.iter().all(|d| d.status == DownloadStatus::Queued),
            "later does not start"
        );
        assert!(rec.started.lock().unwrap().is_empty());

        // The same address again: the dialog asks.
        run(
            &core,
            "download.add_dialog.open",
            &[("input", "https://x.example/p2.jpg")],
        )
        .unwrap();
        assert!(matches!(
            core.model().download_add.unwrap().phase,
            AddPhase::Duplicate { .. }
        ));
        run(&core, "download.add_dialog.duplicate", &[("choice", "number")]).unwrap();
        assert!(matches!(core.model().download_add.unwrap().phase, AddPhase::Probing));
        run(&core, "download.add_dialog.close", &[]).unwrap();

        run(
            &core,
            "download.add_dialog.open",
            &[
                ("input", "see https://a.example/1.zip and https://a.example/2.zip"),
                ("mode", "list"),
            ],
        )
        .unwrap();
        assert_eq!(core.model().download_add.unwrap().expanded.len(), 2);
        run(&core, "download.add_dialog.confirm", &[]).unwrap();
        assert_eq!(
            core.model()
                .downloads
                .iter()
                .filter(|d| d.url.starts_with("https://a.example"))
                .count(),
            2
        );
    }

    #[test]
    fn a_queue_runs_one_at_a_time_and_its_schedule_starts_it() {
        let (core, rec) = core();
        let tz = system_time_zone();
        // A schedule at a whole minute two minutes ahead, in local time; the ticks are placed around it.
        let now = current_unix_seconds();
        let boundary = (now / 60 + 2) * 60;
        let start_at = jiff::Timestamp::from_second(boundary as i64)
            .unwrap()
            .to_zoned(tz.clone());
        let queue = Queue {
            id: String::new(),
            name: "Night".into(),
            max_active: 1,
            schedule: Schedule {
                enabled: true,
                start: Some(ClockTime::new(start_at.hour() as u8, start_at.minute() as u8)),
                ..Schedule::default()
            },
            when_done: WhenDone::ShutDown,
            ..Queue::new("", "Night", false, 1)
        };
        run(
            &core,
            "download.queue.save",
            &[("queue", &serde_json::to_string(&queue).unwrap())],
        )
        .unwrap();
        let qid = core.model().download_queues.queues.last().unwrap().id.clone();
        let start = format!("queue:{qid}");
        run(
            &core,
            "download.add_batch",
            &[("pattern", "https://n.example/f[1-2].bin"), ("start", &start)],
        )
        .unwrap();
        assert!(rec.started.lock().unwrap().is_empty(), "stopped until its time");

        core.tick_downloads(boundary - 30);
        assert!(rec.started.lock().unwrap().is_empty());
        let fire = boundary + 5;
        core.tick_downloads(fire);
        assert_eq!(rec.started.lock().unwrap().len(), 1, "one at a time");
        let first = rec.started.lock().unwrap()[0];
        core.feed_engine_finished(first, "/tmp/zd3/f1.bin".into(), "f1.bin".into(), 10, None);
        assert_eq!(rec.started.lock().unwrap().len(), 2, "the next one follows");
        let second = rec.started.lock().unwrap()[1];
        core.feed_engine_finished(second, "/tmp/zd3/f2.bin".into(), "f2.bin".into(), 10, None);
        // Done: a shut down counts down and can be cancelled.
        let power = core.model().pending_power.unwrap();
        assert_eq!(power.action, WhenDone::ShutDown);
        run(&core, "download.power.cancel", &[]).unwrap();
        core.tick_downloads(power.at_unix + 1);
        assert!(rec.power.lock().unwrap().is_empty(), "cancelled");
        assert!(
            !core.model().download_queues.queue(&qid).unwrap().running,
            "a done queue stops"
        );
    }

    #[test]
    fn a_quota_holds_the_queue() {
        let (core, rec) = core();
        let mut main = core.model().download_queues.queue(MAIN_QUEUE).unwrap().clone();
        main.quota = Some(Quota { bytes: 1_000, hours: 1 });
        run(
            &core,
            "download.queue.save",
            &[("queue", &serde_json::to_string(&main).unwrap())],
        )
        .unwrap();
        run(
            &core,
            "download.add_batch",
            &[("pattern", "https://q.example/[1-2].bin")],
        )
        .unwrap();
        let first = rec.started.lock().unwrap()[0];
        core.feed_engine_progress(
            first,
            1_500,
            Some(5_000),
            Some(100),
            None,
            None,
            1,
            Vec::new(),
            false,
            None,
        );
        core.tick_downloads(current_unix_seconds());
        let row = core.model().downloads.into_iter().find(|d| d.id == first).unwrap();
        assert_eq!(row.status, DownloadStatus::Queued, "held by the quota");
        assert!(rec.paused.lock().unwrap().contains(&first));
    }

    #[test]
    fn a_fast_finish_with_no_progress_still_counts_for_the_quota() {
        let (core, rec) = core();
        let mut main = core.model().download_queues.queue(MAIN_QUEUE).unwrap().clone();
        main.quota = Some(Quota { bytes: 1_000, hours: 1 });
        main.max_active = 1;
        run(
            &core,
            "download.queue.save",
            &[("queue", &serde_json::to_string(&main).unwrap())],
        )
        .unwrap();
        run(
            &core,
            "download.add_batch",
            &[("pattern", "https://q.example/[1-3].bin")],
        )
        .unwrap();
        assert_eq!(rec.started.lock().unwrap().len(), 1, "one at a time");
        let first = rec.started.lock().unwrap()[0];
        core.feed_engine_finished(first, "/nonexistent/1.bin".into(), "1.bin".into(), 1_500, None);
        core.tick_downloads(current_unix_seconds());
        assert_eq!(
            rec.started.lock().unwrap().len(),
            1,
            "the finished file used up the quota"
        );
    }

    #[test]
    fn notifications_wait_for_full_screen_and_finish_commands_run() {
        let (core, rec) = core();
        let general = crate::downloads::add::GeneralPrefs {
            finish_defaults: crate::downloads::finish::FinishActions {
                notify: Some(true),
                command: Some(vec!["/usr/bin/true".into(), "{file}".into()]),
                ..crate::downloads::finish::FinishActions::default()
            },
            ..Default::default()
        };
        run(
            &core,
            "download.prefs.set_general",
            &[("general", &serde_json::to_string(&general).unwrap())],
        )
        .unwrap();
        run(
            &core,
            "download.add_batch",
            &[("pattern", "https://f.example/[1-1].bin")],
        )
        .unwrap();
        let id = rec.started.lock().unwrap()[0];
        core.set_window_fullscreen(true);
        core.feed_engine_finished(id, "/tmp/zd3/1.bin".into(), "1.bin".into(), 10, None);
        assert!(rec.notes.lock().unwrap().is_empty());
        assert_eq!(core.model().held_notifications.len(), 1);
        assert_eq!(
            rec.runs.lock().unwrap()[0],
            ("/usr/bin/true".to_string(), vec!["/tmp/zd3/1.bin".to_string()])
        );
        core.set_window_fullscreen(false);
        assert_eq!(*rec.notes.lock().unwrap(), vec!["Download finished: 1.bin".to_string()]);
        assert!(core.model().held_notifications.is_empty());
    }

    #[test]
    fn properties_rename_now_or_after_finishing() {
        let (core, rec) = core();
        run(
            &core,
            "download.add_batch",
            &[("pattern", "https://r.example/[1-2].bin"), ("start", "later")],
        )
        .unwrap();
        let ids: Vec<DownloadId> = core.model().downloads.iter().map(|d| d.id).collect();
        let props = r#"{"filename":"renamed.bin","folder":"/tmp/zd3/new"}"#;
        run(
            &core,
            "download.properties.save",
            &[("download_id", &ids[0].0.to_string()), ("properties", props)],
        )
        .unwrap();
        let row = core.model().downloads.into_iter().find(|d| d.id == ids[0]).unwrap();
        assert_eq!(
            row.target_path.as_deref().map(with_slashes).as_deref(),
            Some("/tmp/zd3/new/renamed.bin"),
            "not started: at once"
        );
        assert!(
            run(
                &core,
                "download.properties.save",
                &[
                    ("download_id", &ids[0].0.to_string()),
                    ("properties", r#"{"filename":"a/b"}"#)
                ]
            )
            .is_err()
        );
        // A running one is moved once it finishes.
        run(&core, "download.queue.start", &[("id", LATER_QUEUE)]).unwrap();
        let running = rec.started.lock().unwrap()[0];
        let dir = std::env::temp_dir().join(format!("zd3-move-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let from = dir.join("part.bin");
        std::fs::write(&from, b"x").unwrap();
        let to = dir.join("moved").join("final.bin");
        let props = format!(
            r#"{{"filename":"final.bin","folder":"{}"}}"#,
            with_slashes(&dir.join("moved").to_string_lossy())
        );
        core.feed_engine_progress(running, 1, Some(2), None, None, None, 1, Vec::new(), false, None);
        run(
            &core,
            "download.properties.save",
            &[("download_id", &running.0.to_string()), ("properties", &props)],
        )
        .unwrap();
        assert!(from.exists());
        core.feed_engine_finished(running, from.to_string_lossy().into_owned(), "part.bin".into(), 1, None);
        assert!(to.exists() && !from.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_trash_keeps_a_note_of_where_files_came_from() {
        let dir = std::env::temp_dir().join(format!("zd3-trash-{}", std::process::id()));
        let file = dir.join("old report.pdf");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&file, b"pdf").unwrap();
        // The test uses its own data folder for the Trash.
        // SAFETY: no other test reads XDG_DATA_HOME.
        unsafe { std::env::set_var("XDG_DATA_HOME", dir.join("data")) };
        move_to_trash(&file).unwrap();
        assert!(!file.exists());
        let trashed = dir.join("data/Trash/files/old report.pdf");
        assert!(trashed.exists());
        let info = std::fs::read_to_string(dir.join("data/Trash/info/old report.pdf.trashinfo")).unwrap();
        assert!(info.contains("Path=") && info.contains("old%20report.pdf") && info.contains("DeletionDate="));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
