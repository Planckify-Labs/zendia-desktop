// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Supervision and IPC adapter for `zendia-download-server`, plus Hub download seam bridging.
//!
//! Spawns `zendia-download-server` over a `zendia-service` Unix socket pair, locks its Landlock sandbox to the
//! profile's download folders, forwards [`DownloadSource`] operations, bridges `ServerToCore` events into
//! [`StubBackend`], restarts with backoff if the server crashes (resuming active transfers from `.zdl.json`), and
//! mirrors page-owned `FileDownloader` transfers (`blob:`, `data:`, `POST`, declined offers) into the unified list.

use crate::hub::{self, startup};
use hub_protocol::ipc_types::hub_client::messages as client;
use hub_protocol::ipc_types::hub_server::messages as server;
use hub_protocol::{Hub_DownloadState, URL_URL, WebView_FileDownloader_DownloadStatus, WebView_IsPrivate};
use libipc_rust::wire::ByteString;
use serde_json::json;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::commands::{Command, CommandError, CommandResult};
use zendia_browser_core::download_prefs::{CaptureDecision, CaptureOffer};
use zendia_browser_core::download_source::{DownloadSource, build_download_spec_with_mtime};
use zendia_browser_core::downloads::current_unix_seconds;
use zendia_browser_core::downloads_store::default_user_downloads_dir;
use zendia_browser_core::model::{
    ChecksumAlgorithm, Download, DownloadErrorKind, DownloadId, DownloadKind, DownloadOwner, DownloadStatus, TabId,
};
use zendia_browser_core::stub::StubBackend;
use zendia_download_protocol::torrent::TorrentCoreToServer;
use zendia_download_protocol::{
    CoreToServer, DownloadSpec, FilenameChoice, NetworkConfigSpec, NetworkTestKind, PROTOCOL_VERSION, SERVICE_NAME,
    ServerToCore,
};
use zendia_service::{Frame, ServiceConnection, find_service_executable, spawn_service, verify_service_handshake};

const DOWNLOAD_BIN_NAME: &str = "zendia-download-server";

/// UI-thread notifications emitted by [`DownloadAdapter`].
#[derive(Debug)]
pub enum DownloadUiEvent {
    ServiceDisconnected { reason: String, uptime: Duration },
}

struct LiveDownloadService {
    conn: Option<Arc<ServiceConnection>>,
    child: Option<Child>,
    shutting_down: bool,
    generation: u64,
    started_at: Option<Instant>,
    allowed_dirs: BTreeSet<PathBuf>,
    /// A restart to admit a new folder is on its way: starts wait for it (the replay after it starts them).
    restart_pending: bool,
}

/// Taskbar progress as sent: the percent (none when unknown) and how many downloads run.
type TaskbarProgress = (Option<u32>, u32);

/// Supervises `zendia-download-server` and implements [`DownloadSource`] for [`StubBackend`].
pub struct DownloadAdapter {
    core: Arc<StubBackend>,
    torrents: Mutex<Option<Arc<crate::torrents::TorrentAdapter>>>,
    /// The last taskbar progress sent, to send at most twice a second.
    taskbar_last: Mutex<(Option<TaskbarProgress>, Instant)>,
    tx_ui: async_channel::Sender<DownloadUiEvent>,
    rx_ui: async_channel::Receiver<DownloadUiEvent>,
    live: Mutex<LiveDownloadService>,
    start_lock: Mutex<()>,
    me: Weak<Self>,
}

impl DownloadAdapter {
    pub fn new(core: Arc<StubBackend>) -> Arc<Self> {
        let (tx_ui, rx_ui) = async_channel::unbounded();
        let mut allowed_dirs = BTreeSet::new();
        allowed_dirs.insert(default_user_downloads_dir());
        Arc::new_cyclic(|me| Self {
            core,
            torrents: Mutex::new(None),
            taskbar_last: Mutex::new((None, Instant::now())),
            tx_ui,
            rx_ui,
            live: Mutex::new(LiveDownloadService {
                conn: None,
                child: None,
                shutting_down: false,
                generation: 0,
                started_at: None,
                allowed_dirs,
                restart_pending: false,
            }),
            start_lock: Mutex::new(()),
            me: me.clone(),
        })
    }

    pub fn receiver(&self) -> async_channel::Receiver<DownloadUiEvent> {
        self.rx_ui.clone()
    }

    /// Spawns (or respawns) `zendia-download-server`, verifies the handshake, and initializes its sandbox.
    pub fn start(self: &Arc<Self>) -> Result<(), String> {
        self.stop_child(false);

        let exe_path = find_service_executable(DOWNLOAD_BIN_NAME, Some("ZENDIA_DOWNLOAD_SERVER"))
            .map_err(|e| format!("unable to locate `{DOWNLOAD_BIN_NAME}`: {e}"))?;
        let spawned = spawn_service(&exe_path, &[], false)
            .map_err(|e| format!("failed to spawn `{}`: {e}", exe_path.display()))?;
        let mut child = spawned.child;
        let ui_stream = spawned.ui_stream;

        let download_dirs = self.collect_download_dirs();
        let generation = {
            let mut live = self.live.lock().unwrap_or_else(|e| e.into_inner());
            live.generation = live.generation.wrapping_add(1);
            for dir in &download_dirs {
                live.allowed_dirs.insert(dir.clone());
            }
            live.generation
        };

        let weak_self = Arc::downgrade(self);
        let conn = ServiceConnection::start(
            ui_stream,
            "zendia-download-ui",
            {
                let weak_self = weak_self.clone();
                move |frame| {
                    if let Some(adapter) = weak_self.upgrade() {
                        adapter.on_service_frame(frame);
                    }
                }
            },
            move || {
                if let Some(adapter) = weak_self.upgrade() {
                    adapter.on_service_disconnected(generation);
                }
            },
        )
        .map_err(|e| {
            let _ = child.kill();
            let _ = child.wait();
            format!("failed to attach DownloadServer socket: {e}")
        })?;

        if let Err(err) = verify_service_handshake(&conn, SERVICE_NAME, PROTOCOL_VERSION) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("DownloadServer handshake failed: {err}"));
        }

        let dir_strings: Vec<String> = download_dirs.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        let init_payload = json!({
            "op": "init",
            "dataDir": startup().data_directory.to_string_lossy(),
            "downloadDirs": dir_strings,
        });
        if let Err(err) = conn.request_sync(init_payload, Vec::new(), Duration::from_secs(10)) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("DownloadServer init failed: {err}"));
        }

        {
            let mut live = self.live.lock().unwrap_or_else(|e| e.into_inner());
            live.conn = Some(conn);
            live.child = Some(child);
            live.started_at = Some(Instant::now());
        }

        if let Some(global_limit) = self.core.model().settings.global_download_speed_limit {
            let _ = self.send_cmd(CoreToServer::SetLimits {
                global_bytes_per_sec: Some(global_limit),
                per_download: Vec::new(),
            });
        }
        let _ = self.send_cmd(CoreToServer::SetNetworkConfig {
            config: Box::new(self.core.download_network_config()),
        });
        let _ = self.send_cmd(CoreToServer::RefreshNetworkAdapters);

        Ok(())
    }

    /// Torrent rows go to this TorrentServer adapter.
    pub fn set_torrents(&self, torrents: Arc<crate::torrents::TorrentAdapter>) {
        *self.torrents.lock().unwrap_or_else(|e| e.into_inner()) = Some(torrents);
    }

    fn torrent_cmd(&self, cmd: TorrentCoreToServer) -> CommandResult {
        let torrents = self.torrents.lock().unwrap_or_else(|e| e.into_inner()).clone();
        match torrents {
            Some(torrents) => torrents.send(cmd),
            None => Err(CommandError::BackendUnavailable(
                "Torrents are not available".to_string(),
            )),
        }
    }

    /// Tells the Hub to offer eligible GET downloads to Zendia before `FileDownloader` adopts them.
    pub fn enable_hub_offers(&self) {
        hub::connection().post_or_log(server::ZendiaSetDownloadOffers { enabled: true });
    }

    /// Seeds any page-owned downloads already tracked by the Hub when the UI connected.
    pub fn seed_initial_hub_downloads(&self, downloads: &[Hub_DownloadState]) {
        for dl in downloads {
            self.mirror_hub_download(dl, false);
        }
    }

    /// Resumes all active `DownloadOwner::Engine` transfers after `zendia-download-server` restarts from a crash.
    pub fn resume_active_after_restart(&self) {
        self.live.lock().unwrap_or_else(|e| e.into_inner()).restart_pending = false;
        let default_dir = self.default_download_dir();
        let preserve_mtime = self.core.model().settings.downloads_preserve_server_mtime;
        for dl in self.core.active_engine_downloads() {
            let mut spec = build_download_spec_with_mtime(&dl, &default_dir, !dl.filename.is_empty(), preserve_mtime);
            self.enrich_spec(&dl, &mut spec);
            let _ = self.send_cmd(CoreToServer::Resume {
                id: dl.id.0,
                spec: Some(Box::new(spec)),
            });
        }
    }

    /// Cleanly stops `zendia-download-server` when the browser window exits, preserving `.zdl.part` + `.zdl.json` so
    /// downloads resume on next launch.
    pub fn shutdown(&self) {
        if let Some(torrents) = self.torrents.lock().unwrap_or_else(|e| e.into_inner()).take() {
            torrents.shutdown();
        }
        let conn = {
            let mut live = self.live.lock().unwrap_or_else(|e| e.into_inner());
            live.shutting_down = true;
            live.conn.take()
        };
        if let Some(conn) = conn {
            let _ = conn.send_event(json!({
                "op": "cmd",
                "cmd": CoreToServer::Shutdown,
            }));
        }
        let mut child_opt = self.live.lock().unwrap_or_else(|e| e.into_inner()).child.take();
        if let Some(ref mut child) = child_opt {
            // Give DownloadServer a brief window to flush `.zdl.json` on Shutdown before forcing termination.
            for _ in 0..10 {
                if let Ok(Some(_)) = child.try_wait() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Handles `HubMessage::ZendiaDownloadOffered` from `WebContentPage::did_start_download` or `view_download_url`.
    pub fn on_hub_download_offered(self: &Arc<Self>, msg: client::ZendiaDownloadOffered) {
        let url_str = msg.url.as_str().trim().to_string();
        let method = msg.method.as_str().unwrap_or("GET").to_ascii_uppercase();
        let lower = url_str.to_ascii_lowercase();
        let is_ftp = lower.starts_with("ftp://") || lower.starts_with("ftps://");
        let suggested_for_rules = String::from_utf8_lossy(&msg.suggested_filename.0).trim().to_string();
        let is_torrent = lower.starts_with("magnet:")
            || suggested_for_rules.to_ascii_lowercase().ends_with(".torrent")
            || msg
                .mime_type
                .as_ref()
                .and_then(|m| m.as_str().ok())
                .is_some_and(|m| m.eq_ignore_ascii_case("application/x-bittorrent"));
        if is_torrent && method == "GET" && (lower.starts_with("magnet:") || lower.starts_with("http")) {
            hub::connection().post_or_log(server::ZendiaAnswerDownloadOffer {
                offer_id: msg.offer_id,
                taken: true,
            });
            if let Err(err) = self.core.invoke(Command::DownloadTorrentOpen {
                source: url_str.clone(),
            }) {
                eprintln!("zendia: could not open the torrent {url_str}: {err}");
            }
            return;
        }
        let decision = self.core.decide_page_download_capture(CaptureOffer {
            url: url_str.clone(),
            method: method.clone(),
            filename: suggested_for_rules,
            mime_type: msg.mime_type.as_ref().and_then(|m| m.as_str().ok()).map(str::to_string),
            total_size: msg.total_size,
        });

        if decision != CaptureDecision::Take || self.ensure_running().is_err() {
            hub::connection().post_or_log(server::ZendiaAnswerDownloadOffer {
                offer_id: msg.offer_id,
                taken: false,
            });
            return;
        }

        hub::connection().post_or_log(server::ZendiaAnswerDownloadOffer {
            offer_id: msg.offer_id,
            taken: true,
        });

        let suggested_raw = String::from_utf8_lossy(&msg.suggested_filename.0).trim().to_string();
        let url_leaf = url_basename(&url_str);
        let has_distinct_suggested = !suggested_raw.is_empty() && suggested_raw != url_leaf;
        let initial_filename = if !suggested_raw.is_empty() {
            suggested_raw.clone()
        } else if !url_leaf.is_empty() {
            url_leaf
        } else {
            "download".to_string()
        };

        let target_dir = self.default_download_dir();
        let target_folder = target_dir.to_string_lossy().into_owned();
        let target_path = target_dir.join(&initial_filename).to_string_lossy().into_owned();
        let referrer = msg
            .referrer
            .as_ref()
            .and_then(|s| s.as_str().ok())
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let cookie_header = msg
            .cookie_header
            .as_str()
            .ok()
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let user_agent = msg
            .user_agent
            .as_str()
            .ok()
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                let ua = startup().user_agent.trim();
                (!ua.is_empty()).then(|| ua.to_string())
            });
        let is_private = msg.is_private == WebView_IsPrivate::Yes;
        let settings = self.core.model().settings;
        let default_conns = settings.downloads_default_connections.clamp(1, 128);
        let preserve_mtime = settings.downloads_preserve_server_mtime;
        let now = current_unix_seconds();

        let download = Download {
            id: DownloadId(0),
            filename: initial_filename,
            url: url_str.clone(),
            bytes_received: 0,
            total_bytes: msg.total_size,
            status: DownloadStatus::Probing,
            target_path: Some(target_path),
            target_folder: Some(target_folder.clone()),
            updated_at_unix: now,
            added_at_unix: now,
            file_exists: false,
            open_when_done: false,
            simulated: false,
            kind: if is_ftp { DownloadKind::Ftp } else { DownloadKind::Http },
            owner: DownloadOwner::Engine,
            connections_requested: default_conns,
            origin_tab: (msg.view_id > 0).then_some(TabId(msg.view_id)),
            referrer: referrer.clone(),
            cookie_header: cookie_header.clone(),
            user_agent: user_agent.clone(),
            is_private,
            ..Download::default()
        };

        let inserted = self.core.insert_engine_download(download);
        let filename_choice = if has_distinct_suggested {
            FilenameChoice::Explicit(suggested_raw)
        } else {
            FilenameChoice::Choose
        };
        let mut spec = DownloadSpec {
            url: url_str,
            method: "GET".to_string(),
            referrer,
            cookie_header,
            user_agent,
            extra_headers: Vec::new(),
            target_folder,
            filename: filename_choice,
            overwrite_existing: false,
            max_connections: default_conns,
            speed_limit_bytes_per_sec: None,
            checksum: None,
            kind: if is_ftp { DownloadKind::Ftp } else { DownloadKind::Http },
            is_private,
            preserve_server_mtime: preserve_mtime,
            restart_from_scratch: false,
            site_rules: None,
            proxy: None,
            network_adapter: None,
            debrid_token: None,
            debrid_service: None,
            origin_url: None,
            auth: None,
            ftp_passive: None,
            ignore_mtime_on_resume: false,
            browser_like: false,
            mark_origin: false,
        };

        self.enrich_spec(&inserted, &mut spec);
        if let Err(err) = self.send_cmd(CoreToServer::Start {
            id: inserted.id.0,
            spec: Box::new(spec),
        }) {
            self.core.feed_engine_failed(
                inserted.id,
                DownloadErrorKind::Other,
                format!("Failed to start download: {err}"),
                true,
            );
        }
    }

    /// Mirrors `HubMessage::DownloadAdded` or `HubMessage::DownloadUpdated` (`owner: Page`).
    pub fn mirror_hub_download(&self, dl: &Hub_DownloadState, play_start_animation: bool) {
        let url = dl.url.as_str().to_string();
        let dest = String::from_utf8_lossy(&dl.destination.0).into_owned();
        let filename = Path::new(&dest)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| url_basename(&url));
        let target_path = (!dest.is_empty()).then_some(dest);
        let error_msg = dl.error.as_ref().and_then(|e| e.as_str().ok()).map(str::to_string);
        let status = match dl.status {
            WebView_FileDownloader_DownloadStatus::InProgress => {
                if dl.is_waiting_to_retry {
                    DownloadStatus::WaitingToRetry {
                        retry_at_unix: current_unix_seconds() + 2,
                        attempt: 1,
                    }
                } else {
                    DownloadStatus::InProgress
                }
            }
            WebView_FileDownloader_DownloadStatus::Paused => DownloadStatus::Paused,
            WebView_FileDownloader_DownloadStatus::Completed => DownloadStatus::Completed,
            WebView_FileDownloader_DownloadStatus::Canceled => DownloadStatus::Cancelled,
            WebView_FileDownloader_DownloadStatus::Failed => DownloadStatus::Failed {
                reason: error_msg.unwrap_or_else(|| "Download failed".to_string()),
            },
        };
        let created_unix = dl.created_time.seconds_since_epoch().max(0) as u64;
        self.core.feed_page_download_upsert(
            dl.id,
            url,
            filename,
            target_path,
            dl.downloaded_size,
            dl.total_size,
            dl.bytes_per_second,
            status,
            dl.is_private == WebView_IsPrivate::Yes,
            created_unix,
            play_start_animation,
        );
    }

    /// Mirrors `HubMessage::DownloadRemoved` (`owner: Page`).
    pub fn on_hub_download_removed(&self, hub_id: u64) {
        self.core.feed_page_download_removed(hub_id);
    }

    /// Answers `HubMessage::AppAskUserForDownloadPath` for page-owned downloads (`blob:`, `data:`, `POST`).
    pub fn on_hub_ask_download_path(&self, msg: client::AppAskUserForDownloadPath) {
        let suggested = String::from_utf8_lossy(&msg.file.0).trim().to_string();
        let leaf = if suggested.is_empty() {
            "download".to_string()
        } else {
            Path::new(&suggested)
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or(suggested)
        };
        let dir = self.default_download_dir();
        let _ = std::fs::create_dir_all(&dir);
        let chosen = deduplicate_page_path(&dir, &leaf);
        hub::connection().post_or_log(server::AnswerDownloadPath {
            request_id: msg.request_id,
            path: Some(ByteString(chosen.to_string_lossy().as_bytes().to_vec())),
        });
    }

    fn collect_download_dirs(&self) -> Vec<PathBuf> {
        let mut set = BTreeSet::new();
        set.insert(default_user_downloads_dir());
        {
            let live = self.live.lock().unwrap_or_else(|e| e.into_inner());
            for dir in &live.allowed_dirs {
                set.insert(dir.clone());
            }
        }
        let model = self.core.model();
        for dl in &model.downloads {
            if let Some(folder) = dl.target_folder.as_deref().filter(|s| !s.is_empty()) {
                set.insert(PathBuf::from(folder));
            } else if let Some(parent) = dl
                .target_path
                .as_deref()
                .and_then(|p| Path::new(p).parent())
                .filter(|p| !p.as_os_str().is_empty())
            {
                set.insert(parent.to_path_buf());
            }
        }
        set.into_iter().collect()
    }

    fn ensure_running(&self) -> Result<(), String> {
        {
            let live = self.live.lock().unwrap_or_else(|e| e.into_inner());
            if live.conn.is_some() {
                return Ok(());
            }
            if live.shutting_down {
                return Err("DownloadServer is shutting down".to_string());
            }
        }
        let _guard = self.start_lock.lock().unwrap_or_else(|e| e.into_inner());
        {
            let live = self.live.lock().unwrap_or_else(|e| e.into_inner());
            if live.conn.is_some() {
                return Ok(());
            }
            if live.shutting_down {
                return Err("DownloadServer is shutting down".to_string());
            }
        }
        let arc = self
            .me
            .upgrade()
            .ok_or_else(|| "DownloadAdapter has been dropped".to_string())?;
        arc.start()
    }

    /// Lets the sandboxed server write to `folder`; returns whether that restarts the server (a folder it was not
    /// allowed before).
    fn ensure_folder_allowed(&self, folder: &str) -> bool {
        if folder.is_empty() {
            return false;
        }
        let target = PathBuf::from(folder);
        let (already_covered, restart_pending, running) = {
            let mut live = self.live.lock().unwrap_or_else(|e| e.into_inner());
            let running = live.conn.is_some();
            let covered = live.allowed_dirs.iter().any(|allowed| target.starts_with(allowed));
            let pending = live.restart_pending;
            if !covered {
                live.allowed_dirs.insert(target);
                if running {
                    live.restart_pending = true;
                }
            }
            (covered, pending, running)
        };
        if !running {
            return false;
        }
        if already_covered {
            // Admitted, but the server that will admit it may not be up yet.
            return restart_pending;
        }
        // Trigger a controlled restart so Landlock admits the user-chosen Save-As folder. A second new folder before
        // it happens rides on the same restart.
        if !restart_pending {
            let _ = self.tx_ui.send_blocking(DownloadUiEvent::ServiceDisconnected {
                reason: "Restarting DownloadServer".to_string(),
                uptime: Duration::from_secs(60),
            });
        }
        true
    }

    /// A video row starts (and resumes, and retries) as its yt-dlp job, with the site's cookies when Settings allow.
    fn start_video_job(&self, download: &Download) -> Option<CommandResult> {
        if download.debrid_torrent.is_some() {
            let job = match self.core.debrid_torrent_job(download)? {
                Ok(j) => j,
                Err(e) => return Some(Err(e)),
            };
            self.ensure_folder_allowed(&job.folder);
            return Some(self.send_cmd(CoreToServer::StartDebridTorrent {
                id: download.id.0,
                job: Box::new(job),
            }));
        }
        if download.kind == DownloadKind::Gallery {
            let json = download.video_job.as_deref()?;
            let mut job: zendia_download_protocol::video::job::GalleryJob = match serde_json::from_str(json) {
                Ok(j) => j,
                Err(e) => return Some(Err(CommandError::Failed(format!("the gallery job is unreadable: {e}")))),
            };
            if self.core.model().download_prefs.video.browser_cookies {
                job.cookies = site_cookies(&job.url, download.origin_tab.map(|t| t.0));
            }
            self.ensure_folder_allowed(&job.folder);
            return Some(self.send_cmd(CoreToServer::StartGallery {
                id: download.id.0,
                job: Box::new(job),
            }));
        }
        if download.kind != DownloadKind::Video {
            return None;
        }
        let json = download.video_job.as_deref()?;
        let mut job: zendia_download_protocol::video::job::VideoJob = match serde_json::from_str(json) {
            Ok(j) => j,
            Err(e) => return Some(Err(CommandError::Failed(format!("the video job is unreadable: {e}")))),
        };
        if self.core.model().download_prefs.video.browser_cookies {
            job.cookies = site_cookies(&job.url, download.origin_tab.map(|t| t.0));
        }
        self.ensure_folder_allowed(&job.folder);
        Some(self.send_cmd(CoreToServer::StartVideo {
            id: download.id.0,
            job: Box::new(job),
        }))
    }

    fn enrich_spec(&self, download: &Download, spec: &mut DownloadSpec) {
        if spec.user_agent.is_none() {
            let ua = startup().user_agent.trim();
            if !ua.is_empty() {
                spec.user_agent = Some(ua.to_string());
            }
        }
        if spec.cookie_header.is_none()
            && (spec.url.starts_with("http://") || spec.url.starts_with("https://"))
            && let Ok(resp) = hub::connection().send_sync(server::ZendiaCookiesForUrl {
                view_id: download.origin_tab.map(|t| t.0),
                url: URL_URL::from_serialization(&spec.url),
            })
            && let Ok(cookies) = resp.cookie_header.as_str()
            && !cookies.is_empty()
        {
            spec.cookie_header = Some(cookies.to_string());
        }
        self.core.prepare_download_spec(spec);
        // Through a debrid account that supports the link's host (unless this download comes directly).
        self.core.apply_debrid(Some(download), spec);
    }

    fn stop_child(&self, permanent: bool) {
        let mut live = self.live.lock().unwrap_or_else(|e| e.into_inner());
        if permanent {
            live.shutting_down = true;
        }
        live.conn = None;
        live.started_at = None;
        if let Some(mut child) = live.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn send_cmd(&self, cmd: CoreToServer) -> CommandResult {
        if matches!(
            cmd,
            CoreToServer::SetLimits { .. }
                | CoreToServer::SetNetworkConfig { .. }
                | CoreToServer::RefreshNetworkAdapters
                | CoreToServer::Shutdown
        ) && self.live.lock().unwrap_or_else(|e| e.into_inner()).conn.is_none()
        {
            return Ok(());
        }
        self.ensure_running().map_err(CommandError::Failed)?;
        let conn = self
            .live
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .conn
            .clone()
            .ok_or_else(|| CommandError::BackendUnavailable("DownloadServer is not running".to_string()))?;
        conn.send_event(json!({
            "op": "cmd",
            "cmd": cmd,
        }))
        .map_err(|e| CommandError::Failed(format!("DownloadServer send failed: {e}")))
    }

    fn on_service_disconnected(&self, generation: u64) {
        let disconnected = {
            let mut live = self.live.lock().unwrap_or_else(|e| e.into_inner());
            if live.shutting_down || live.generation != generation {
                None
            } else {
                let uptime = live.started_at.take().map(|t| t.elapsed()).unwrap_or_default();
                live.conn = None;
                if let Some(mut child) = live.child.take() {
                    let _ = child.try_wait();
                }
                Some(uptime)
            }
        };
        if let Some(uptime) = disconnected {
            let _ = self.tx_ui.send_blocking(DownloadUiEvent::ServiceDisconnected {
                reason: "DownloadServer process exited unexpectedly".to_string(),
                uptime,
            });
        }
    }

    fn on_service_frame(&self, frame: Frame) {
        let event_val = frame.json.get("event").cloned().unwrap_or_else(|| frame.json.clone());
        let Ok(event) = serde_json::from_value::<ServerToCore>(event_val) else {
            return;
        };

        match event {
            ServerToCore::NetworkStatus {
                adapters,
                bound_interface,
                bound_interface_up,
                reason,
                learned_hosts,
            } => {
                self.core.feed_download_network_status(
                    adapters,
                    bound_interface,
                    bound_interface_up,
                    reason,
                    learned_hosts,
                );
            }
            ServerToCore::NetworkTestResult {
                request_id,
                is_dns,
                ok,
                latency_ms,
                detail,
            } => {
                self.core
                    .feed_download_network_test(request_id, is_dns, ok, latency_ms, detail);
            }
            ServerToCore::Probed {
                id: Some(id),
                final_url,
                filename,
                total_bytes,
                accepts_ranges,
                etag,
                last_modified,
                server_ip,
                is_endless,
                host_connection_limit,
                ..
            } => {
                self.core.feed_engine_probed(
                    DownloadId(id),
                    final_url,
                    filename,
                    total_bytes,
                    accepts_ranges,
                    etag,
                    last_modified,
                    server_ip,
                    is_endless,
                    host_connection_limit,
                );
            }
            ServerToCore::Probed {
                id: None,
                request_id: Some(request_id),
                final_url,
                filename,
                total_bytes,
                accepts_ranges,
                mime_type,
                server_ip,
                ..
            } => {
                self.core.feed_add_probe(
                    request_id,
                    zendia_browser_core::downloads::add::ProbeInfo {
                        final_url,
                        filename,
                        total_bytes,
                        mime_type,
                        accepts_ranges,
                        server_ip,
                        server_country: None,
                    },
                );
            }
            ServerToCore::Probed { id: None, .. } => {}
            ServerToCore::ProbeFailed {
                request_id, message, ..
            } => {
                self.core.feed_add_probe_failed(request_id, message);
            }
            ServerToCore::ArchiveTested { id, damaged, .. } => self.core.feed_archive_tested(DownloadId(id), damaged),
            ServerToCore::ExtractProgress {
                id,
                done_bytes,
                total_bytes,
                current,
            } => self
                .core
                .feed_extract_progress(DownloadId(id), done_bytes, total_bytes, current),
            ServerToCore::Extracted { id, result } => self.core.feed_extracted(DownloadId(id), *result),
            ServerToCore::ArchiveFailed { id, kind, message } => {
                self.core.feed_archive_failed(DownloadId(id), kind, message)
            }
            ServerToCore::Repaired { id, bytes } => self.core.feed_repaired(DownloadId(id), bytes),
            ServerToCore::Expanded {
                request_id,
                title,
                files,
                truncated,
            } => self.core.feed_expanded(request_id, title, files, truncated),
            ServerToCore::ExpandFailed {
                request_id,
                kind,
                message,
            } => self.core.feed_expand_failed(request_id, kind, message),
            ServerToCore::LookedUp {
                request_id,
                filename,
                total_bytes,
                ..
            } => self.core.feed_looked_up(request_id, filename, total_bytes),
            ServerToCore::LookUpFailed {
                request_id, message, ..
            } => self.core.feed_look_up_failed(request_id, message),
            ServerToCore::RemoteZipListed {
                request_id,
                entries,
                total_bytes,
            } => self.core.feed_remote_zip_listed(request_id, entries, total_bytes),
            ServerToCore::ClickNLoadOffer { package } => self.core.feed_click_n_load_offer(*package),
            ServerToCore::ClickNLoadStatus { listening, error } => self.core.feed_click_n_load_status(listening, error),
            ServerToCore::Helpers { helpers } => self.core.feed_helpers(helpers),
            ServerToCore::DebridChecked {
                request_id,
                info,
                hosts,
                error,
            } => self.core.feed_debrid_checked(request_id, info, hosts, error),
            ServerToCore::DebridDeviceCode {
                request_id,
                user_code,
                verification_url,
                expires_in_secs,
            } => self
                .core
                .feed_debrid_device_code(request_id, user_code, verification_url, expires_in_secs),
            ServerToCore::DebridSigned { request_id, secret } => self.core.feed_debrid_signed(request_id, secret),
            ServerToCore::DebridSignInFailed { request_id, message } => {
                self.core.feed_debrid_sign_in_failed(request_id, message)
            }
            ServerToCore::DebridRemoteId { id, remote_id } => {
                self.core.feed_debrid_remote_id(DownloadId(id), remote_id)
            }
            ServerToCore::GalleryChecked {
                request_id,
                extractor,
                message,
            } => self.core.feed_gallery_checked(request_id, extractor, message),
            ServerToCore::HelperProgress { name, done, total } => self.core.feed_helper_progress(name, done, total),
            ServerToCore::HelperInstalled { name, version } => self.core.feed_helper_installed(name, version),
            ServerToCore::HelperFailed { name, message } => self.core.feed_helper_failed(name, message),
            ServerToCore::HelperUpdate { name, latest } => self.core.feed_helper_update(name, latest),
            ServerToCore::VideoResolved { request_id, info } => self.core.feed_video_resolved(request_id, *info),
            ServerToCore::VideoResolveFailed { request_id, message } => {
                self.core.feed_video_resolve_failed(request_id, message)
            }
            ServerToCore::VideoRoute { id, route } => self.core.feed_engine_log(
                DownloadId(id),
                zendia_browser_core::model::DownloadLogEntry {
                    timestamp_unix: zendia_browser_core::downloads::current_unix_seconds(),
                    level: zendia_browser_core::model::DownloadLogLevel::Info,
                    message: route,
                },
            ),
            ServerToCore::RepairFailed { id, message } => self.core.feed_repair_failed(DownloadId(id), message),
            ServerToCore::Progress {
                id,
                bytes_received,
                total_bytes,
                speed_bytes_per_sec,
                average_speed_bytes_per_sec,
                eta_secs,
                active_connections,
                segments,
                is_endless,
                host_connection_limit,
            } => {
                self.core.feed_engine_progress(
                    DownloadId(id),
                    bytes_received,
                    total_bytes,
                    speed_bytes_per_sec,
                    average_speed_bytes_per_sec,
                    eta_secs,
                    active_connections,
                    segments,
                    is_endless,
                    host_connection_limit,
                );
            }
            ServerToCore::StateChanged { id, state } => {
                self.core.feed_engine_state_changed(DownloadId(id), state);
            }
            ServerToCore::Log { id, entry } => {
                self.core.feed_engine_log(DownloadId(id), entry);
            }
            ServerToCore::Finished {
                id,
                target_path,
                filename,
                total_bytes,
                digest,
            } => {
                self.core
                    .feed_engine_finished(DownloadId(id), target_path, filename, total_bytes, digest);
            }
            ServerToCore::Failed {
                id,
                kind,
                message,
                retryable,
                ..
            } => {
                self.core.feed_engine_failed(DownloadId(id), kind, message, retryable);
            }
        }
    }
}

impl DownloadSource for DownloadAdapter {
    fn default_download_dir(&self) -> PathBuf {
        default_user_downloads_dir()
    }

    fn apply_network_config(&self, config: NetworkConfigSpec) -> CommandResult {
        if self.ensure_running().is_err() {
            // Sent again when the server starts.
            return Ok(());
        }
        self.send_cmd(CoreToServer::SetNetworkConfig {
            config: Box::new(config),
        })
    }

    fn refresh_network(&self) -> CommandResult {
        self.send_cmd(CoreToServer::RefreshNetworkAdapters)
    }

    fn test_network(&self, request_id: u64, kind: NetworkTestKind) -> CommandResult {
        self.send_cmd(CoreToServer::TestNetwork { request_id, kind })
    }

    fn clear_learned_host_limit(&self, host: Option<String>) -> CommandResult {
        self.send_cmd(CoreToServer::ClearLearnedHostLimit { host })
    }

    fn hand_to_browser(&self, tab_id: Option<TabId>, url: &str) -> CommandResult {
        hub::connection().post_or_log(server::ZendiaStartPageDownload {
            view_id: tab_id.map(|t| t.0),
            url: URL_URL::from_serialization(url),
            destination: None,
        });
        Ok(())
    }

    fn probe(&self, request_id: u64, mut spec: DownloadSpec) -> CommandResult {
        // The add dialog shows the name and size the account's link will give.
        self.core.apply_debrid(None, &mut spec);
        self.send_cmd(CoreToServer::Probe {
            request_id,
            spec: Box::new(spec),
        })
    }

    fn archive(
        &self,
        id: DownloadId,
        job: zendia_download_protocol::archive::ArchiveJob,
        extract: bool,
    ) -> CommandResult {
        self.ensure_running().map_err(CommandError::Failed)?;
        if extract {
            self.ensure_folder_allowed(&job.dest);
            self.send_cmd(CoreToServer::ExtractArchive {
                id: id.0,
                job: Box::new(job),
            })
        } else {
            self.send_cmd(CoreToServer::TestArchive {
                id: id.0,
                job: Box::new(job),
            })
        }
    }

    fn expand(
        &self,
        request_id: u64,
        mut spec: DownloadSpec,
        limits: zendia_download_protocol::grabber::ExpandLimits,
    ) -> CommandResult {
        self.ensure_running().map_err(CommandError::Failed)?;
        self.enrich_spec(&Download::default(), &mut spec);
        self.send_cmd(CoreToServer::Expand {
            request_id,
            spec: Box::new(spec),
            limits,
        })
    }

    fn look_up(&self, request_id: u64, mut spec: DownloadSpec) -> CommandResult {
        self.ensure_running().map_err(CommandError::Failed)?;
        self.enrich_spec(&Download::default(), &mut spec);
        self.send_cmd(CoreToServer::LookUp {
            request_id,
            spec: Box::new(spec),
        })
    }

    fn list_remote_zip(&self, request_id: u64, mut spec: DownloadSpec) -> CommandResult {
        self.ensure_running().map_err(CommandError::Failed)?;
        self.enrich_spec(&Download::default(), &mut spec);
        self.send_cmd(CoreToServer::ListRemoteZip {
            request_id,
            spec: Box::new(spec),
        })
    }

    fn fetch_remote_zip(
        &self,
        download: &Download,
        mut spec: DownloadSpec,
        indexes: Vec<usize>,
        dest: String,
        passwords: Vec<String>,
    ) -> CommandResult {
        self.ensure_running().map_err(CommandError::Failed)?;
        self.ensure_folder_allowed(&dest);
        self.enrich_spec(download, &mut spec);
        self.send_cmd(CoreToServer::FetchRemoteZip {
            id: download.id.0,
            spec: Box::new(spec),
            indexes,
            dest,
            passwords,
        })
    }

    fn resolve_video(
        &self,
        request_id: u64,
        url: &str,
        options: zendia_download_protocol::video::options::VideoOptions,
        with_cookies: bool,
    ) -> CommandResult {
        self.ensure_running().map_err(CommandError::Failed)?;
        let cookies = if with_cookies {
            site_cookies(url, None)
        } else {
            Vec::new()
        };
        self.send_cmd(CoreToServer::ResolveVideo {
            request_id,
            url: url.to_string(),
            cookies,
            options: Box::new(options),
            flat: true,
        })
    }

    fn debrid_check(&self, request_id: u64, service: &str, secret: &str) -> CommandResult {
        self.ensure_running().map_err(CommandError::Failed)?;
        self.send_cmd(CoreToServer::DebridCheck {
            request_id,
            service: service.to_string(),
            secret: secret.to_string(),
        })
    }

    fn debrid_device_start(&self, request_id: u64, service: &str) -> CommandResult {
        self.ensure_running().map_err(CommandError::Failed)?;
        self.send_cmd(CoreToServer::DebridDeviceStart {
            request_id,
            service: service.to_string(),
        })
    }

    fn debrid_device_cancel(&self, request_id: u64) -> CommandResult {
        self.send_cmd(CoreToServer::DebridDeviceCancel { request_id })
    }

    fn debrid_password(&self, request_id: u64, service: &str, login: &str, password: &str) -> CommandResult {
        self.ensure_running().map_err(CommandError::Failed)?;
        self.send_cmd(CoreToServer::DebridPasswordSignIn {
            request_id,
            service: service.to_string(),
            login: login.to_string(),
            password: password.to_string(),
        })
    }

    fn check_gallery(&self, request_id: u64, url: &str) -> CommandResult {
        self.ensure_running().map_err(CommandError::Failed)?;
        self.send_cmd(CoreToServer::CheckGallery {
            request_id,
            url: url.to_string(),
        })
    }

    fn helpers_status(&self, own: Vec<(String, String)>) -> CommandResult {
        self.ensure_running().map_err(CommandError::Failed)?;
        self.send_cmd(CoreToServer::HelpersStatus { own })
    }

    fn install_helper(&self, name: &str, version: Option<String>) -> CommandResult {
        self.ensure_running().map_err(CommandError::Failed)?;
        self.send_cmd(CoreToServer::InstallHelper {
            name: name.to_string(),
            version,
        })
    }

    fn roll_back_helper(&self, name: &str) -> CommandResult {
        self.send_cmd(CoreToServer::RollBackHelper { name: name.to_string() })
    }

    fn check_helper_updates(&self) -> CommandResult {
        self.send_cmd(CoreToServer::CheckHelperUpdates)
    }

    fn set_click_n_load(&self, enabled: bool) -> CommandResult {
        self.ensure_running().map_err(CommandError::Failed)?;
        self.send_cmd(CoreToServer::SetClickNLoad { enabled })
    }

    fn cancel_archive(&self, id: DownloadId) -> CommandResult {
        self.send_cmd(CoreToServer::CancelArchive { id: id.0 })
    }

    fn repair_ranges(
        &self,
        download: &Download,
        mut spec: DownloadSpec,
        ranges: Vec<(u64, u64)>,
        validator: Option<String>,
    ) -> CommandResult {
        self.ensure_running().map_err(CommandError::Failed)?;
        self.enrich_spec(download, &mut spec);
        let path = download
            .target_path
            .clone()
            .ok_or_else(|| CommandError::Failed("The file is not on disk".into()))?;
        self.send_cmd(CoreToServer::RepairRanges {
            id: download.id.0,
            spec: Box::new(spec),
            path,
            ranges,
            validator,
        })
    }

    fn notify(&self, title: &str, body: &str) -> CommandResult {
        zendia_browser_core::desktop::notify(title, body).map_err(CommandError::Failed)
    }

    fn play_sound(&self) -> CommandResult {
        zendia_browser_core::desktop::play_finished_sound().map_err(CommandError::Failed)
    }

    fn run_program(&self, program: &str, args: &[String]) -> CommandResult {
        zendia_browser_core::desktop::run_program(program, args).map_err(CommandError::Failed)
    }

    fn power_action(&self, action: zendia_browser_core::downloads::scheduler::WhenDone) -> CommandResult {
        use zendia_browser_core::downloads::scheduler::WhenDone;
        match action {
            WhenDone::QuitZendia => self.core.invoke(Command::AppQuit),
            other => zendia_browser_core::desktop::power_action(other).map_err(CommandError::Failed),
        }
    }

    fn schedule_wake(&self, queue_id: &str, at_unix: Option<u64>) -> Result<String, String> {
        zendia_browser_core::desktop::schedule_wake(queue_id, at_unix)
    }

    fn taskbar_progress(&self, progress: Option<f32>, running: u32) {
        // At most twice a second, and only when something changed.
        let mut last = self.taskbar_last.lock().unwrap_or_else(|e| e.into_inner());
        let key = (progress.map(|p| (p * 200.0) as u32), running);
        if last.0 == Some(key) && last.1.elapsed() < Duration::from_secs(10) {
            return;
        }
        if last.1.elapsed() < Duration::from_millis(500) && last.0.is_some_and(|k| k.1 == running) {
            return;
        }
        *last = (Some(key), Instant::now());
        drop(last);
        zendia_browser_core::desktop::taskbar_progress(progress, running);
    }

    fn send_torrent(&self, cmd: TorrentCoreToServer) -> CommandResult {
        self.torrent_cmd(cmd)
    }

    fn retry_in_browser(&self, download: &Download) -> CommandResult {
        hub::connection().post_or_log(server::ZendiaStartPageDownload {
            view_id: download.origin_tab.map(|t| t.0),
            url: URL_URL::from_serialization(&download.url),
            destination: download.target_path.as_ref().map(|p| ByteString(p.as_bytes().to_vec())),
        });
        Ok(())
    }

    fn start(&self, download: &Download, mut spec: DownloadSpec) -> CommandResult {
        if let Some(result) = self.start_video_job(download) {
            return result;
        }
        self.enrich_spec(download, &mut spec);
        if self.ensure_folder_allowed(&spec.target_folder) {
            // NB: The server restarts to admit the folder and `resume_active_after_restart` starts this job then.
            //     Starting it on the server that is going away left a dead `.zdl.part` and a "name (1)" copy.
            return Ok(());
        }
        self.send_cmd(CoreToServer::Start {
            id: download.id.0,
            spec: Box::new(spec),
        })
    }

    fn pause(&self, download: &Download) -> CommandResult {
        if download.kind == DownloadKind::Torrent {
            return self.torrent_cmd(TorrentCoreToServer::Pause { id: download.id.0 });
        }
        if download.owner == DownloadOwner::Page {
            if let Some(hub_id) = download.hub_download_id {
                hub::connection().post_or_log(server::PauseDownload { id: hub_id });
            }
            return Ok(());
        }
        self.send_cmd(CoreToServer::Pause { id: download.id.0 })
    }

    fn resume(&self, download: &Download, mut spec: DownloadSpec) -> CommandResult {
        if download.kind == DownloadKind::Torrent {
            return self.torrent_cmd(TorrentCoreToServer::Resume { id: download.id.0 });
        }
        if let Some(result) = self.start_video_job(download) {
            return result;
        }
        if download.owner == DownloadOwner::Page {
            if let Some(hub_id) = download.hub_download_id {
                hub::connection().post_or_log(server::ResumeDownload { id: hub_id });
            }
            return Ok(());
        }
        self.enrich_spec(download, &mut spec);
        self.ensure_folder_allowed(&spec.target_folder);
        self.send_cmd(CoreToServer::Resume {
            id: download.id.0,
            spec: Some(Box::new(spec)),
        })
    }

    fn retry(&self, download: &Download, mut spec: DownloadSpec) -> CommandResult {
        if download.kind == DownloadKind::Torrent {
            return self.torrent_cmd(TorrentCoreToServer::Resume { id: download.id.0 });
        }
        if let Some(result) = self.start_video_job(download) {
            return result;
        }
        if download.owner == DownloadOwner::Page {
            hub::connection().post_or_log(server::ZendiaStartPageDownload {
                view_id: download.origin_tab.map(|t| t.0),
                url: URL_URL::from_serialization(&download.url),
                destination: download.target_path.as_ref().map(|p| ByteString(p.as_bytes().to_vec())),
            });
            return Ok(());
        }
        self.enrich_spec(download, &mut spec);
        self.ensure_folder_allowed(&spec.target_folder);
        self.send_cmd(CoreToServer::Start {
            id: download.id.0,
            spec: Box::new(spec),
        })
    }

    fn cancel(&self, download: &Download) -> CommandResult {
        if download.kind == DownloadKind::Torrent {
            return self.torrent_cmd(TorrentCoreToServer::Remove {
                id: download.id.0,
                delete_files: true,
            });
        }
        if download.owner == DownloadOwner::Page {
            if let Some(hub_id) = download.hub_download_id {
                hub::connection().post_or_log(server::CancelDownload { id: hub_id });
            }
            return Ok(());
        }
        self.send_cmd(CoreToServer::Cancel { id: download.id.0 })
    }

    fn remove(&self, download: &Download, delete_file: bool) -> CommandResult {
        if download.kind == DownloadKind::Torrent {
            return self.torrent_cmd(TorrentCoreToServer::Remove {
                id: download.id.0,
                delete_files: delete_file,
            });
        }
        if download.owner == DownloadOwner::Page {
            hub::connection().post_or_log(server::PruneInactiveDownloads {
                is_private: if download.is_private {
                    WebView_IsPrivate::Yes
                } else {
                    WebView_IsPrivate::No
                },
            });
            return Ok(());
        }
        let _ = self.send_cmd(CoreToServer::Remove {
            id: download.id.0,
            delete_file,
        });
        Ok(())
    }

    fn stop_keep(&self, download: &Download) -> CommandResult {
        if download.owner == DownloadOwner::Page {
            return Ok(());
        }
        self.send_cmd(CoreToServer::StopKeep { id: download.id.0 })
    }

    fn verify(&self, download: &Download, algorithm: ChecksumAlgorithm, expected: Option<String>) -> CommandResult {
        if download.owner == DownloadOwner::Page {
            return Ok(());
        }
        self.send_cmd(CoreToServer::Verify {
            id: download.id.0,
            algorithm,
            expected,
        })
    }

    fn update_options(
        &self,
        download: &Download,
        max_connections: Option<u32>,
        speed_limit: Option<Option<u64>>,
    ) -> CommandResult {
        if download.owner == DownloadOwner::Page {
            return Ok(());
        }
        self.send_cmd(CoreToServer::UpdateOptions {
            id: download.id.0,
            max_connections,
            speed_limit,
            headers: None,
        })
    }

    fn set_limits(&self, global_bytes_per_sec: Option<u64>, per_download: Vec<(u64, Option<u64>)>) -> CommandResult {
        self.send_cmd(CoreToServer::SetLimits {
            global_bytes_per_sec,
            per_download,
        })
    }

    fn prompt_save_as_path(&self, suggested_filename: &str) -> Option<PathBuf> {
        let dir = self.default_download_dir();
        let _ = std::fs::create_dir_all(&dir);
        rfd::FileDialog::new()
            .set_directory(&dir)
            .set_file_name(suggested_filename)
            .save_file()
    }
}

fn url_basename(url: &str) -> String {
    let without_query = url.split(['?', '#']).next().unwrap_or(url);
    without_query
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty() && !s.contains(':'))
        .unwrap_or("")
        .to_string()
}

fn deduplicate_page_path(dir: &Path, filename: &str) -> PathBuf {
    let initial = dir.join(filename);
    if !initial.exists() {
        return initial;
    }
    let (stem, ext) = match filename.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (filename, String::new()),
    };
    for idx in 1..10_000u32 {
        let candidate = dir.join(format!("{stem} ({idx}){ext}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    initial
}

/// The browser's cookies for `url`'s site, as yt-dlp's cookie file wants them (from the D0 seam).
fn site_cookies(url: &str, view_id: Option<u64>) -> Vec<zendia_download_protocol::video::job::CookieSpec> {
    let Ok(parsed) = url::Url::parse(url) else {
        return Vec::new();
    };
    let Some(host) = parsed.host_str().map(str::to_string) else {
        return Vec::new();
    };
    let Ok(resp) = hub::connection().send_sync(server::ZendiaCookiesForUrl {
        view_id,
        url: URL_URL::from_serialization(url),
    }) else {
        return Vec::new();
    };
    let Ok(header) = resp.cookie_header.as_str() else {
        return Vec::new();
    };
    // The seam gives a Cookie header; each pair becomes a session cookie for the site and its subdomains.
    let site = host.trim_start_matches("www.").to_string();
    header
        .split(';')
        .filter_map(|pair| pair.trim().split_once('='))
        .filter(|(k, _)| !k.is_empty())
        .map(|(k, v)| zendia_download_protocol::video::job::CookieSpec {
            domain: site.clone(),
            path: "/".into(),
            secure: parsed.scheme() == "https",
            expires: 0,
            name: k.to_string(),
            value: v.to_string(),
            include_subdomains: true,
        })
        .collect()
}
