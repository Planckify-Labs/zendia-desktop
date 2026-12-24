// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Supervision and IPC adapter for `zendia-torrent-server`.
//!
//! Spawns the server over a `zendia-service` socket pair with the profile's download folders, sends it the core's
//! torrent commands, feeds its events back into [`StubBackend`], adds every torrent row again when its session starts,
//! fetches due RSS feeds once a minute, and restarts it (with backoff) when it exits or a torrent needs a folder its
//! sandbox does not allow yet.

use crate::hub::startup;
use serde_json::json;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::commands::{CommandError, CommandResult};
use zendia_browser_core::downloads_store::default_user_downloads_dir;
use zendia_browser_core::model::DownloadKind;
use zendia_browser_core::stub::StubBackend;
use zendia_download_protocol::TORRENT_SERVICE_NAME;
use zendia_download_protocol::torrent::{TORRENT_PROTOCOL_VERSION, TorrentCoreToServer, TorrentServerToCore};
use zendia_service::{Frame, ServiceConnection, find_service_executable, spawn_service, verify_service_handshake};

const TORRENT_BIN_NAME: &str = "zendia-torrent-server";

struct Live {
    conn: Option<Arc<ServiceConnection>>,
    child: Option<Child>,
    generation: u64,
    shutting_down: bool,
    started_at: Option<Instant>,
    allowed_dirs: BTreeSet<PathBuf>,
    restarts: u32,
}

/// Supervises `zendia-torrent-server`.
pub struct TorrentAdapter {
    core: Arc<StubBackend>,
    live: Mutex<Live>,
    start_lock: Mutex<()>,
    feed_timer_started: AtomicBool,
    me: Weak<Self>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl TorrentAdapter {
    pub fn new(core: Arc<StubBackend>) -> Arc<Self> {
        let mut allowed_dirs = BTreeSet::new();
        allowed_dirs.insert(default_user_downloads_dir());
        Arc::new_cyclic(|me| Self {
            core,
            live: Mutex::new(Live {
                conn: None,
                child: None,
                generation: 0,
                shutting_down: false,
                started_at: None,
                allowed_dirs,
                restarts: 0,
            }),
            start_lock: Mutex::new(()),
            feed_timer_started: AtomicBool::new(false),
            me: me.clone(),
        })
    }

    /// Starts `zendia-torrent-server` on demand if not already running.
    pub fn ensure_started(&self) -> Result<(), String> {
        {
            let live = lock(&self.live);
            if live.conn.is_some() {
                return Ok(());
            }
            if live.shutting_down {
                return Err("TorrentServer is shutting down".to_string());
            }
        }
        let _guard = lock(&self.start_lock);
        {
            let live = lock(&self.live);
            if live.conn.is_some() {
                return Ok(());
            }
            if live.shutting_down {
                return Err("TorrentServer is shutting down".to_string());
            }
        }
        let arc = self
            .me
            .upgrade()
            .ok_or_else(|| "TorrentAdapter has been dropped".to_string())?;
        arc.start()
    }

    /// Spawns (or respawns) the server and configures its session; torrents are added again once it is ready.
    pub fn start(self: &Arc<Self>) -> Result<(), String> {
        self.stop_child(false);
        let exe_path = find_service_executable(TORRENT_BIN_NAME, Some("ZENDIA_TORRENT_SERVER"))
            .map_err(|e| format!("unable to locate `{TORRENT_BIN_NAME}`: {e}"))?;
        let spawned = spawn_service(&exe_path, &[], false)
            .map_err(|e| format!("failed to spawn `{}`: {e}", exe_path.display()))?;
        let mut child = spawned.child;
        let dirs = self.collect_dirs();
        let generation = {
            let mut live = lock(&self.live);
            live.generation = live.generation.wrapping_add(1);
            live.allowed_dirs.extend(dirs.iter().cloned());
            live.generation
        };
        let weak = Arc::downgrade(self);
        let conn = ServiceConnection::start(
            spawned.ui_stream,
            "zendia-torrent-ui",
            {
                let weak = weak.clone();
                move |frame| {
                    if let Some(adapter) = weak.upgrade() {
                        adapter.on_frame(frame);
                    }
                }
            },
            move || {
                if let Some(adapter) = weak.upgrade() {
                    adapter.on_disconnected(generation);
                }
            },
        )
        .map_err(|e| {
            let _ = child.kill();
            let _ = child.wait();
            format!("failed to attach TorrentServer socket: {e}")
        })?;
        if let Err(err) = verify_service_handshake(&conn, TORRENT_SERVICE_NAME, TORRENT_PROTOCOL_VERSION) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("TorrentServer handshake failed: {err}"));
        }
        let dir_strings: Vec<String> = dirs.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        let init = json!({
            "op": "init",
            "dataDir": startup().data_directory.to_string_lossy(),
            "downloadDirs": dir_strings,
        });
        if let Err(err) = conn.request_sync(init, Vec::new(), Duration::from_secs(10)) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("TorrentServer init failed: {err}"));
        }
        {
            let mut live = lock(&self.live);
            live.conn = Some(conn);
            live.child = Some(child);
            live.started_at = Some(Instant::now());
        }
        if !self.feed_timer_started.swap(true, Ordering::SeqCst) {
            Self::spawn_feed_timer(Arc::downgrade(self));
        }
        self.send_raw(TorrentCoreToServer::Configure {
            settings: self.core.torrent_settings(),
        })
        .map_err(|e| e.to_string())
    }

    /// Stops the server when the window closes; the session saves what it has.
    pub fn shutdown(&self) {
        let was_running = lock(&self.live).conn.is_some();
        if was_running {
            let _ = self.send_raw(TorrentCoreToServer::Shutdown);
        }
        let mut live = lock(&self.live);
        live.shutting_down = true;
        live.conn = None;
        if let Some(mut child) = live.child.take() {
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Sends a command, lazily starting `TorrentServer` on first real use and widening the sandbox when an added
    /// torrent's folder is not allowed yet.
    pub fn send(self: &Arc<Self>, cmd: TorrentCoreToServer) -> CommandResult {
        if matches!(
            cmd,
            TorrentCoreToServer::Configure { .. } | TorrentCoreToServer::Shutdown
        ) && lock(&self.live).conn.is_none()
        {
            return Ok(());
        }
        if let TorrentCoreToServer::Add { options, .. } = &cmd
            && !options.folder.is_empty()
        {
            let folder = PathBuf::from(&options.folder);
            let (covered, running) = {
                let mut live = lock(&self.live);
                let covered = live.allowed_dirs.iter().any(|d| folder.starts_with(d));
                if !covered {
                    let _ = std::fs::create_dir_all(&folder);
                    live.allowed_dirs.insert(folder);
                }
                (covered, live.conn.is_some())
            };
            if !covered && running {
                // A restart admits the folder; the restarted session adds every torrent row, this one included.
                return self.start().map_err(CommandError::Failed);
            }
        }
        self.ensure_started().map_err(CommandError::Failed)?;
        self.send_raw(cmd)
    }

    fn send_raw(&self, cmd: TorrentCoreToServer) -> CommandResult {
        let conn = lock(&self.live)
            .conn
            .clone()
            .ok_or_else(|| CommandError::BackendUnavailable("TorrentServer is not running".to_string()))?;
        conn.send_event(json!({ "op": "cmd", "cmd": cmd }))
            .map_err(|e| CommandError::Failed(format!("TorrentServer send failed: {e}")))
    }

    fn collect_dirs(&self) -> Vec<PathBuf> {
        let mut set = BTreeSet::new();
        set.insert(default_user_downloads_dir());
        set.extend(lock(&self.live).allowed_dirs.iter().cloned());
        let model = self.core.model();
        for row in model.downloads.iter().filter(|d| d.kind == DownloadKind::Torrent) {
            if let Some(folder) = row.target_folder.as_deref().filter(|f| !f.is_empty()) {
                set.insert(PathBuf::from(folder));
            }
        }
        for rule in &model.rss.rules {
            if let Some(folder) = rule.folder.as_deref().filter(|f| !f.is_empty()) {
                set.insert(PathBuf::from(folder));
            }
        }
        set.into_iter().collect()
    }

    fn stop_child(&self, permanent: bool) {
        let mut live = lock(&self.live);
        live.shutting_down |= permanent;
        live.conn = None;
        live.started_at = None;
        if let Some(mut child) = live.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn on_frame(&self, frame: Frame) {
        let value = frame.json.get("event").cloned().unwrap_or_else(|| frame.json.clone());
        let Ok(event) = serde_json::from_value::<TorrentServerToCore>(value) else {
            return;
        };
        let ready = matches!(event, TorrentServerToCore::Ready { .. });
        self.core.feed_torrent_event(event);
        if ready {
            lock(&self.live).restarts = 0;
            self.core.resume_torrents_after_start();
            self.core.fetch_due_feeds();
        }
    }

    fn on_disconnected(self: &Arc<Self>, generation: u64) {
        let (restart, delay) = {
            let mut live = lock(&self.live);
            if live.shutting_down || live.generation != generation {
                return;
            }
            live.conn = None;
            if let Some(mut child) = live.child.take() {
                let _ = child.try_wait();
            }
            live.restarts += 1;
            (live.restarts <= 5, Duration::from_secs(1 << live.restarts.min(5)))
        };
        self.core
            .torrent_session_stopped("The torrent service stopped unexpectedly".to_string());
        if restart {
            let weak = Arc::downgrade(self);
            std::thread::spawn(move || {
                std::thread::sleep(delay);
                if let Some(adapter) = weak.upgrade()
                    && let Err(err) = adapter.start()
                {
                    eprintln!("zendia: TorrentServer failed to restart: {err}");
                }
            });
        }
    }

    fn spawn_feed_timer(weak: Weak<Self>) {
        std::thread::Builder::new()
            .name("zendia-rss-timer".to_string())
            .spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_secs(60));
                    let Some(adapter) = weak.upgrade() else {
                        return;
                    };
                    if lock(&adapter.live).conn.is_some() {
                        adapter.core.fetch_due_feeds();
                    }
                }
            })
            .ok();
    }
}
