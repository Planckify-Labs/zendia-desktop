// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! One `librqbit` session and the torrents in it, keyed by the core's download ids.
//!
//! The session keeps its own small database in the state folder so that pieces already checked are known after a
//! restart (fast resume); the core still owns the list and adds every torrent again when it starts.

use crate::bencode;
use crate::names::{safe_component, safe_relative_path, stays_inside};
use crate::storage::RenamingStorageFactory;
use librqbit::api::Api;
use librqbit::dht::Id20;
use librqbit::limits::LimitsConfig;
use librqbit::storage::StorageFactoryExt;
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, DhtSessionConfig, ListenerMode, ListenerOptions, ManagedTorrent,
    Session, SessionOptions, SessionPersistenceConfig, TorrentStatsState,
};
use std::collections::{HashMap, HashSet};
use std::net::{Ipv6Addr, SocketAddr};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;
use zendia_download_protocol::torrent::{
    SeedLimitAction, TORRENT_PROTOCOL_VERSION, TorrentAddOptions, TorrentDetails, TorrentFileInfo, TorrentMeta,
    TorrentPeer, TorrentPhase, TorrentServerToCore, TorrentSettings, TorrentSource, TorrentStatus, TorrentTracker,
    TrackerPolicy,
};

type Emit = Arc<dyn Fn(TorrentServerToCore) + Send + Sync>;
type Handle = Arc<ManagedTorrent>;

/// What the server remembers of one torrent.
struct Entry {
    source: TorrentSource,
    options: TorrentAddOptions,
    handle: Option<Handle>,
    meta: Option<TorrentMeta>,
    /// Absolute paths of the files this torrent created (they did not exist before it was added).
    created_files: Vec<PathBuf>,
    completed_at: Option<Instant>,
    limit_reached: bool,
    last_status: Option<TorrentStatus>,
    /// A recheck or restart is re-adding it; status reports wait.
    busy: bool,
}

/// What the status loop reads of one torrent, taken out of the lock.
struct Polled {
    id: u64,
    handle: Handle,
    options: TorrentAddOptions,
    completed_at: Option<Instant>,
    limit_reached: bool,
    trackers: Vec<String>,
}

struct Inner {
    session: Option<Arc<Session>>,
    settings: TorrentSettings,
    entries: HashMap<u64, Entry>,
    inspects: HashMap<u64, tokio::task::AbortHandle>,
    watch: Option<u64>,
}

/// The torrent side of the server.
pub struct Torrents {
    runtime: Arc<Runtime>,
    http: reqwest::Client,
    state_dir: PathBuf,
    default_folder: PathBuf,
    emit: Emit,
    inner: Mutex<Inner>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn err_text(e: impl std::fmt::Display) -> String {
    format!("{e:#}")
}

impl Torrents {
    pub fn new(runtime: Arc<Runtime>, state_dir: PathBuf, default_folder: PathBuf, emit: Emit) -> Arc<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .user_agent(concat!("Zendia/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_default();
        let this = Arc::new(Self {
            runtime,
            http,
            state_dir,
            default_folder,
            emit,
            inner: Mutex::new(Inner {
                session: None,
                settings: TorrentSettings::default(),
                entries: HashMap::new(),
                inspects: HashMap::new(),
                watch: None,
            }),
        });
        Self::spawn_status_loop(&this);
        this
    }

    fn session(&self) -> Option<Arc<Session>> {
        lock(&self.inner).session.clone()
    }

    /// Applies settings. The first call starts the session; a change to the network part restarts it and adds every
    /// torrent again (fast resume keeps that quick). Limits change live.
    pub fn configure(self: &Arc<Self>, settings: TorrentSettings) {
        let (restart, session) = {
            let mut inner = lock(&self.inner);
            let restart = inner.session.is_none() || network_part(&inner.settings) != network_part(&settings);
            inner.settings = settings.clone();
            (restart, inner.session.clone())
        };
        if let Some(session) = &session {
            session
                .ratelimits
                .set_download_bps(settings.download_bps.and_then(NonZeroU32::new));
            session
                .ratelimits
                .set_upload_bps(settings.upload_bps.and_then(NonZeroU32::new));
        }
        if !restart {
            return;
        }
        let this = Arc::clone(self);
        self.runtime.spawn(async move {
            if let Some(old) = session {
                old.stop().await;
            }
            match this.start_session(&settings).await {
                Ok(session) => {
                    let listen_port = session.announce_port();
                    lock(&this.inner).session = Some(Arc::clone(&session));
                    (this.emit)(TorrentServerToCore::Ready {
                        version: TORRENT_PROTOCOL_VERSION,
                        listen_port,
                    });
                    (this.emit)(TorrentServerToCore::SessionInfo {
                        listen_port,
                        blocklist_ranges: session.blocklist.len() as u32,
                        dht_nodes: 0,
                    });
                    let ids: Vec<u64> = lock(&this.inner).entries.keys().copied().collect();
                    for id in ids {
                        this.readd(id).await;
                    }
                }
                Err(e) => {
                    (this.emit)(TorrentServerToCore::Log {
                        id: 0,
                        message: format!("The torrent session could not start: {e}"),
                    });
                }
            }
        });
    }

    async fn start_session(&self, settings: &TorrentSettings) -> Result<Arc<Session>, String> {
        let persistence_dir = self.state_dir.join("session");
        let _ = std::fs::create_dir_all(&persistence_dir);
        let listen_addr = SocketAddr::new(Ipv6Addr::UNSPECIFIED.into(), settings.listen_port.unwrap_or(0));
        let blocklist_url = settings.blocklist_url.clone().or_else(|| {
            settings.blocklist.as_ref().map(|text| {
                let path = self.state_dir.join("blocklist.txt");
                let _ = std::fs::write(&path, text);
                format!("file://{}", path.display())
            })
        });
        let mut trackers = HashSet::new();
        let public = match &settings.public_trackers_url {
            Some(url) => self.public_trackers(url).await,
            None => Vec::new(),
        };
        for url in settings.extra_trackers.iter().chain(public.iter()) {
            if tracker_allowed(settings.tracker_policy, url, &settings.extra_trackers)
                && let Ok(parsed) = url.parse()
            {
                trackers.insert(parsed);
            }
        }
        let options = SessionOptions {
            dht: settings.dht.then(|| DhtSessionConfig {
                port: None,
                ..DhtSessionConfig::default()
            }),
            bind_device_name: settings.bind_interface.clone(),
            fastresume: true,
            persistence: Some(SessionPersistenceConfig::Json {
                folder: Some(persistence_dir),
            }),
            listen: Some(ListenerOptions {
                mode: if settings.utp {
                    ListenerMode::TcpAndUtp
                } else {
                    ListenerMode::TcpOnly
                },
                listen_addr,
                enable_upnp_port_forwarding: settings.upnp,
                ..ListenerOptions::default()
            }),
            ratelimits: LimitsConfig {
                download_bps: settings.download_bps.and_then(NonZeroU32::new),
                upload_bps: settings.upload_bps.and_then(NonZeroU32::new),
            },
            blocklist_url,
            trackers,
            peer_limit: settings.peer_limit.map(|n| n as usize),
            disable_local_service_discovery: !settings.lsd,
            ..SessionOptions::default()
        };
        Session::new_with_opts(self.default_folder.clone(), options)
            .await
            .map_err(err_text)
    }

    /// Trackers from a public list: fetched now, or the copy from the last fetch when that fails.
    async fn public_trackers(&self, url: &str) -> Vec<String> {
        let cache = self.state_dir.join("public-trackers.txt");
        let fetched = async {
            let response = self.http.get(url).send().await.ok()?;
            if !response.status().is_success() {
                return None;
            }
            response.text().await.ok()
        }
        .await;
        let text = match fetched {
            Some(text) => {
                let _ = std::fs::write(&cache, &text);
                text
            }
            None => std::fs::read_to_string(&cache).unwrap_or_default(),
        };
        text.lines()
            .map(str::trim)
            .filter(|l| l.starts_with("http://") || l.starts_with("https://") || l.starts_with("udp://"))
            .map(str::to_string)
            .collect()
    }

    /// Fetches and parses a feed.
    pub fn fetch_feed(self: &Arc<Self>, feed_id: u64, url: String) {
        let this = Arc::clone(self);
        self.runtime.spawn(async move {
            let result = async {
                let response = this.http.get(&url).send().await.map_err(err_text)?;
                if !response.status().is_success() {
                    return Err(format!("The feed answered HTTP {}", response.status().as_u16()));
                }
                let bytes = response.bytes().await.map_err(err_text)?;
                if bytes.len() > 8 << 20 {
                    return Err("The feed is larger than 8 MB".to_string());
                }
                crate::feed::parse(&String::from_utf8_lossy(&bytes))
            }
            .await;
            (this.emit)(match result {
                Ok(feed) => TorrentServerToCore::FeedFetched {
                    feed_id,
                    title: feed.title,
                    items: feed.items,
                },
                Err(message) => TorrentServerToCore::FeedFailed { feed_id, message },
            });
        });
    }

    /// Reads a source's metadata without adding it.
    pub fn inspect(self: &Arc<Self>, request_id: u64, source: TorrentSource) {
        let this = Arc::clone(self);
        let task = self.runtime.spawn(async move {
            let result = async {
                let session = this.wait_for_session().await?;
                let source = this.with_tracker_policy(source);
                let response = session
                    .add_torrent(
                        add_source(&source),
                        Some(AddTorrentOptions {
                            list_only: true,
                            ..AddTorrentOptions::default()
                        }),
                    )
                    .await
                    .map_err(err_text)?;
                match response {
                    AddTorrentResponse::ListOnly(list) => {
                        let trackers = bencode::trackers(&list.torrent_bytes);
                        Ok(meta_from_info(&list.info_hash, &list.info, trackers))
                    }
                    AddTorrentResponse::AlreadyManaged(_, handle) => Ok(meta_of_handle(&handle, Vec::new())
                        .ok_or_else(|| "The torrent is already in the list".to_string())?),
                    AddTorrentResponse::Added(..) => Err("unexpected answer".to_string()),
                }
            }
            .await;
            lock(&this.inner).inspects.remove(&request_id);
            (this.emit)(match result {
                Ok(meta) => TorrentServerToCore::Metadata { request_id, meta },
                Err(message) => TorrentServerToCore::InspectFailed { request_id, message },
            });
        });
        lock(&self.inner).inspects.insert(request_id, task.abort_handle());
    }

    pub fn cancel_inspect(&self, request_id: u64) {
        if let Some(task) = lock(&self.inner).inspects.remove(&request_id) {
            task.abort();
        }
    }

    async fn wait_for_session(&self) -> Result<Arc<Session>, String> {
        for _ in 0..300 {
            if let Some(session) = self.session() {
                return Ok(session);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err("The torrent session is not running".to_string())
    }

    /// The source with its trackers filtered by the tracker policy and the extra trackers added.
    fn with_tracker_policy(&self, source: TorrentSource) -> TorrentSource {
        let settings = lock(&self.inner).settings.clone();
        match source {
            TorrentSource::Magnet { uri } => {
                let (base, trackers) = split_magnet_trackers(&uri);
                let mut keep: Vec<String> = trackers
                    .into_iter()
                    .filter(|t| tracker_allowed(settings.tracker_policy, t, &settings.extra_trackers))
                    .collect();
                for extra in &settings.extra_trackers {
                    if !keep.contains(extra) {
                        keep.push(extra.clone());
                    }
                }
                let mut uri = base;
                for tracker in keep {
                    uri.push_str("&tr=");
                    uri.push_str(&percent_encode(&tracker));
                }
                TorrentSource::Magnet { uri }
            }
            TorrentSource::Url { url } => TorrentSource::Url { url },
            TorrentSource::File { bytes } => {
                if settings.tracker_policy == TrackerPolicy::All {
                    return TorrentSource::File { bytes };
                }
                let keep: Vec<String> = bencode::trackers(&bytes)
                    .into_iter()
                    .filter(|t| tracker_allowed(settings.tracker_policy, t, &settings.extra_trackers))
                    .collect();
                let bytes = bencode::with_trackers(&bytes, &keep).unwrap_or(bytes);
                TorrentSource::File { bytes }
            }
        }
    }

    pub fn add(self: &Arc<Self>, id: u64, source: TorrentSource, options: TorrentAddOptions) {
        let source = self.with_tracker_policy(source);
        {
            let mut inner = lock(&self.inner);
            if inner.entries.contains_key(&id) {
                return;
            }
            inner.entries.insert(
                id,
                Entry {
                    source,
                    created_files: options.created_files.iter().map(PathBuf::from).collect(),
                    options,
                    handle: None,
                    meta: None,
                    completed_at: None,
                    limit_reached: false,
                    last_status: None,
                    busy: true,
                },
            );
        }
        let this = Arc::clone(self);
        self.runtime.spawn(async move {
            if this.wait_for_session().await.is_ok() {
                this.readd(id).await;
            }
        });
    }

    /// Adds entry `id` to the session (the first time, after a restart, or for a recheck).
    async fn readd(self: &Arc<Self>, id: u64) {
        let Some(session) = self.session() else {
            return;
        };
        let (source, options, known_created) = {
            let mut inner = lock(&self.inner);
            let Some(entry) = inner.entries.get_mut(&id) else {
                return;
            };
            entry.busy = true;
            (entry.source.clone(), entry.options.clone(), entry.created_files.clone())
        };
        let base = if options.folder.is_empty() {
            self.default_folder.clone()
        } else {
            PathBuf::from(&options.folder)
        };
        // A magnet's metadata can take a while; the row shows that meanwhile.
        if matches!(source, TorrentSource::Magnet { .. }) {
            self.report(
                id,
                TorrentStatus {
                    phase: TorrentPhase::FetchingMetadata,
                    ..TorrentStatus::default()
                },
            );
        }
        // Read the metadata first (a magnet is resolved here, once): a torrent of several files goes into a folder
        // named after it, as in other clients, and the add below then uses the `.torrent` bytes.
        let listed = session
            .add_torrent(
                add_source(&source),
                Some(AddTorrentOptions {
                    list_only: true,
                    ..AddTorrentOptions::default()
                }),
            )
            .await;
        let (source, folder, listed_meta) = match listed {
            Ok(AddTorrentResponse::ListOnly(list)) => {
                let listed_meta = meta_from_info(&list.info_hash, &list.info, Vec::new());
                let several = list.info.iter_file_details().nth(1).is_some();
                let name = list.info.name().map(|n| safe_component(&n)).unwrap_or_default();
                let folder = if several && !name.is_empty() {
                    base.join(name)
                } else {
                    base.clone()
                };
                // A `.torrent` fetched from a URL meets the tracker policy only now.
                let bytes = self.with_tracker_policy(TorrentSource::File {
                    bytes: list.torrent_bytes.to_vec(),
                });
                if let Some(entry) = lock(&self.inner).entries.get_mut(&id) {
                    entry.source = bytes.clone();
                }
                (bytes, folder, Some(listed_meta))
            }
            Ok(_) => (source, base.clone(), None),
            Err(e) => {
                if let Some(entry) = lock(&self.inner).entries.get_mut(&id) {
                    entry.busy = false;
                }
                (self.emit)(TorrentServerToCore::Failed {
                    id,
                    message: err_text(e),
                });
                return;
            }
        };
        let renames: HashMap<usize, PathBuf> = options
            .renames
            .iter()
            .filter_map(|(index, name)| safe_relative_path(name).map(|p| (*index, p)))
            .filter(|(_, p)| stays_inside(p))
            .collect();
        // Which files are new must be known before adding: adding creates them.
        let created = listed_meta
            .as_ref()
            .map(|m| files_created(&folder, m, &renames, &known_created))
            .unwrap_or(known_created);
        let add_options = AddTorrentOptions {
            paused: options.paused,
            only_files: options.only_files.clone(),
            overwrite: true,
            output_folder: Some(folder.to_string_lossy().into_owned()),
            ratelimits: LimitsConfig {
                download_bps: options.download_bps.and_then(NonZeroU32::new),
                upload_bps: options.upload_bps.and_then(NonZeroU32::new),
            },
            force_tracker_interval: lock(&self.inner)
                .settings
                .force_tracker_interval_secs
                .map(Duration::from_secs),
            storage_factory: (!renames.is_empty()).then(|| RenamingStorageFactory::new(renames.clone()).boxed()),
            ..AddTorrentOptions::default()
        };
        let response = session.add_torrent(add_source(&source), Some(add_options)).await;
        let handle = match response {
            Ok(AddTorrentResponse::Added(_, handle)) | Ok(AddTorrentResponse::AlreadyManaged(_, handle)) => handle,
            Ok(AddTorrentResponse::ListOnly(_)) => return,
            Err(e) => {
                if let Some(entry) = lock(&self.inner).entries.get_mut(&id) {
                    entry.busy = false;
                }
                (self.emit)(TorrentServerToCore::Failed {
                    id,
                    message: err_text(e),
                });
                return;
            }
        };
        let trackers = match &source {
            TorrentSource::File { bytes } => bencode::trackers(bytes),
            TorrentSource::Magnet { uri } => magnet_trackers(uri),
            TorrentSource::Url { .. } => Vec::new(),
        };
        let meta = meta_of_handle(&handle, trackers);
        {
            let mut inner = lock(&self.inner);
            if let Some(entry) = inner.entries.get_mut(&id) {
                entry.handle = Some(Arc::clone(&handle));
                entry.meta = meta.clone();
                entry.created_files = created.clone();
                entry.options.created_files = created.iter().map(|p| p.to_string_lossy().into_owned()).collect();
                entry.busy = false;
            }
        }
        if let Some(meta) = meta {
            (self.emit)(TorrentServerToCore::Added {
                id,
                meta,
                folder: folder.to_string_lossy().into_owned(),
                created_files: created.iter().map(|p| p.to_string_lossy().into_owned()).collect(),
            });
        }
    }

    fn handle_of(&self, id: u64) -> Option<(Arc<Session>, Handle)> {
        let inner = lock(&self.inner);
        Some((inner.session.clone()?, inner.entries.get(&id)?.handle.clone()?))
    }

    pub fn pause(self: &Arc<Self>, id: u64) {
        if let Some(entry) = lock(&self.inner).entries.get_mut(&id) {
            entry.options.paused = true;
        }
        let Some((session, handle)) = self.handle_of(id) else {
            return;
        };
        let this = Arc::clone(self);
        self.runtime.spawn(async move {
            if let Err(e) = session.pause(&handle).await {
                this.log(id, format!("Could not pause: {e:#}"));
            }
        });
    }

    pub fn resume(self: &Arc<Self>, id: u64) {
        if let Some(entry) = lock(&self.inner).entries.get_mut(&id) {
            entry.options.paused = false;
            entry.limit_reached = false;
        }
        let Some((session, handle)) = self.handle_of(id) else {
            return;
        };
        let this = Arc::clone(self);
        self.runtime.spawn(async move {
            if let Err(e) = session.unpause(&handle).await {
                this.log(id, format!("Could not resume: {e:#}"));
            }
        });
    }

    /// Checks every piece again: the torrent leaves the session (its fast-resume record with it) and comes back,
    /// which hashes the files on disk.
    pub fn recheck(self: &Arc<Self>, id: u64) {
        let Some((session, handle)) = self.handle_of(id) else {
            return;
        };
        if let Some(entry) = lock(&self.inner).entries.get_mut(&id) {
            entry.busy = true;
            entry.handle = None;
        }
        let this = Arc::clone(self);
        self.runtime.spawn(async move {
            let _ = session.delete(handle.id().into(), false).await;
            this.log(id, "Checking every piece again".to_string());
            this.report(
                id,
                TorrentStatus {
                    phase: TorrentPhase::Checking,
                    ..TorrentStatus::default()
                },
            );
            this.readd(id).await;
        });
    }

    /// Asks trackers for peers now, by restarting the torrent's announce loop (a pause and resume keeps its pieces).
    pub fn announce(self: &Arc<Self>, id: u64) {
        let Some((session, handle)) = self.handle_of(id) else {
            return;
        };
        if handle.is_paused() {
            return;
        }
        let this = Arc::clone(self);
        self.runtime.spawn(async move {
            let _ = session.pause(&handle).await;
            let _ = session.unpause(&handle).await;
            this.log(id, "Asked the trackers for peers".to_string());
        });
    }

    pub fn remove(self: &Arc<Self>, id: u64, delete_files: bool) {
        let entry = lock(&self.inner).entries.remove(&id);
        let Some(entry) = entry else {
            (self.emit)(TorrentServerToCore::Removed { id });
            return;
        };
        let session = self.session();
        let this = Arc::clone(self);
        self.runtime.spawn(async move {
            if let (Some(session), Some(handle)) = (session, entry.handle.as_ref()) {
                let _ = session.delete(handle.id().into(), false).await;
            }
            if delete_files {
                for path in &entry.created_files {
                    let _ = std::fs::remove_file(path);
                }
                // Folders the torrent made, deepest first, when they are empty now.
                let mut dirs: Vec<PathBuf> = entry
                    .created_files
                    .iter()
                    .flat_map(|p| p.ancestors().skip(1).map(Path::to_path_buf).collect::<Vec<_>>())
                    .filter(|d| d.starts_with(&entry.options.folder) && d.as_path() != Path::new(&entry.options.folder))
                    .collect();
                dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
                dirs.dedup();
                for dir in dirs {
                    let _ = std::fs::remove_dir(dir);
                }
            }
            (this.emit)(TorrentServerToCore::Removed { id });
        });
    }

    pub fn set_files(self: &Arc<Self>, id: u64, only_files: Vec<usize>) {
        if let Some(entry) = lock(&self.inner).entries.get_mut(&id) {
            entry.options.only_files = Some(only_files.clone());
        }
        let Some((session, handle)) = self.handle_of(id) else {
            return;
        };
        let this = Arc::clone(self);
        self.runtime.spawn(async move {
            let set: HashSet<usize> = only_files.into_iter().collect();
            if let Err(e) = session.update_only_files(&handle, &set).await {
                this.log(id, format!("Could not change the files: {e:#}"));
            }
        });
    }

    /// Per-torrent speed limits are fixed when a torrent joins the session, so a change adds it again, which hashes
    /// the files already on disk (nothing is fetched again). The ratio limit changes at once.
    pub fn set_limits(
        self: &Arc<Self>,
        id: u64,
        download_bps: Option<u32>,
        upload_bps: Option<u32>,
        ratio_limit: Option<f32>,
    ) {
        let speeds_changed = {
            let mut inner = lock(&self.inner);
            let Some(entry) = inner.entries.get_mut(&id) else {
                return;
            };
            entry.options.ratio_limit = ratio_limit;
            let changed = entry.options.download_bps != download_bps || entry.options.upload_bps != upload_bps;
            entry.options.download_bps = download_bps;
            entry.options.upload_bps = upload_bps;
            changed
        };
        if !speeds_changed {
            return;
        }
        let Some((session, handle)) = self.handle_of(id) else {
            return;
        };
        if let Some(entry) = lock(&self.inner).entries.get_mut(&id) {
            entry.options.paused = handle.is_paused();
            entry.busy = true;
        }
        let this = Arc::clone(self);
        self.runtime.spawn(async move {
            let _ = session.pause(&handle).await;
            let _ = session.delete(handle.id().into(), false).await;
            this.readd(id).await;
        });
    }

    pub fn watch(&self, id: Option<u64>) {
        lock(&self.inner).watch = id;
    }

    pub fn shutdown(&self) {
        let Some(session) = self.session() else {
            return;
        };
        // NB: Session::stop() always takes a second, for its torrents to say goodbye and save.
        if session.with_torrents(|torrents| torrents.next().is_none()) {
            session.cancellation_token().cancel();
        } else {
            self.runtime.block_on(session.stop());
        }
    }

    fn log(&self, id: u64, message: String) {
        (self.emit)(TorrentServerToCore::Log { id, message });
    }

    fn report(&self, id: u64, status: TorrentStatus) {
        let changed = {
            let mut inner = lock(&self.inner);
            match inner.entries.get_mut(&id) {
                Some(entry) if entry.last_status.as_ref() != Some(&status) => {
                    entry.last_status = Some(status.clone());
                    true
                }
                _ => false,
            }
        };
        if changed {
            (self.emit)(TorrentServerToCore::Status { id, status });
        }
    }

    fn spawn_status_loop(this: &Arc<Self>) {
        let weak = Arc::downgrade(this);
        this.runtime.spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_millis(1000));
            loop {
                tick.tick().await;
                let Some(this) = weak.upgrade() else {
                    return;
                };
                this.poll_once();
            }
        });
    }

    /// Reports every torrent's status, takes seeding-limit actions, and sends details for the watched one.
    pub fn poll_once(self: &Arc<Self>) {
        let (snapshot, settings, watch, session) = {
            let inner = lock(&self.inner);
            let snapshot: Vec<Polled> = inner
                .entries
                .iter()
                .filter(|(_, e)| !e.busy)
                .filter_map(|(id, e)| {
                    Some(Polled {
                        id: *id,
                        handle: e.handle.clone()?,
                        options: e.options.clone(),
                        completed_at: e.completed_at,
                        limit_reached: e.limit_reached,
                        trackers: e.meta.as_ref().map(|m| m.trackers.clone()).unwrap_or_default(),
                    })
                })
                .collect();
            (snapshot, inner.settings.clone(), inner.watch, inner.session.clone())
        };
        for Polled {
            id,
            handle,
            options,
            completed_at,
            limit_reached,
            trackers,
        } in snapshot
        {
            let stats = handle.stats();
            let live = stats.live.as_ref();
            let download_bps = live.map(|l| mib_to_bytes(l.download_speed.mbps)).unwrap_or(0);
            let upload_bps = live.map(|l| mib_to_bytes(l.upload_speed.mbps)).unwrap_or(0);
            let (peers_connected, peers_known) = live
                .and_then(|l| serde_json::to_value(&l.snapshot.peer_stats).ok())
                .map(|v| {
                    let n = |k: &str| v.get(k).and_then(|x| x.as_u64()).unwrap_or(0) as u32;
                    (n("live"), n("seen"))
                })
                .unwrap_or((0, 0));
            let uploaded = options.uploaded_before + stats.uploaded_bytes;
            let ratio = if stats.total_bytes == 0 {
                0.0
            } else {
                uploaded as f32 / stats.total_bytes as f32
            };
            let finished_now = stats.finished && matches!(stats.state, TorrentStatsState::Live);
            let mut completed_at = completed_at;
            if finished_now && completed_at.is_none() {
                completed_at = Some(Instant::now());
                if let Some(entry) = lock(&self.inner).entries.get_mut(&id) {
                    entry.completed_at = completed_at;
                }
                (self.emit)(TorrentServerToCore::Completed { id });
            }
            let seeding_secs = options.seeded_secs_before + completed_at.map(|t| t.elapsed().as_secs()).unwrap_or(0);
            let phase = if limit_reached {
                TorrentPhase::Finished
            } else {
                match stats.state {
                    TorrentStatsState::Initializing { .. } => TorrentPhase::Checking,
                    TorrentStatsState::Live if stats.finished => TorrentPhase::Seeding,
                    TorrentStatsState::Live => TorrentPhase::Downloading,
                    TorrentStatsState::Paused => TorrentPhase::Paused,
                    TorrentStatsState::Error => TorrentPhase::Error,
                }
            };
            let eta_secs = live
                .and_then(|l| serde_json::to_value(&l.time_remaining).ok())
                .and_then(|v| v.get("duration").and_then(|d| d.get("secs")).and_then(|s| s.as_u64()));
            self.report(
                id,
                TorrentStatus {
                    phase,
                    have_bytes: stats.progress_bytes,
                    wanted_bytes: stats.total_bytes,
                    total_bytes: handle
                        .with_metadata(|m| m.info.lengths().total_length())
                        .unwrap_or(stats.total_bytes),
                    uploaded_bytes: uploaded,
                    download_bps,
                    upload_bps,
                    peers_connected,
                    peers_known,
                    ratio,
                    eta_secs,
                    file_progress: stats.file_progress.clone(),
                    seeding_secs,
                    error: stats.error.clone(),
                },
            );

            if finished_now && !limit_reached {
                let ratio_limit = options.ratio_limit.or(settings.ratio_limit);
                let reason = if ratio_limit.is_some_and(|limit| ratio >= limit) {
                    Some(format!(
                        "Reached the seeding ratio {:.2}",
                        ratio_limit.unwrap_or_default()
                    ))
                } else if settings.seed_time_limit_secs.is_some_and(|limit| seeding_secs >= limit) {
                    Some("Seeded for the time set in Settings".to_string())
                } else {
                    None
                };
                if let (Some(reason), Some(session)) = (reason, session.clone()) {
                    self.limit_reached(id, &session, &handle, settings.limit_action, reason);
                }
            }

            if watch == Some(id) {
                let details = details_of(session.as_ref(), &handle, &trackers, &settings);
                (self.emit)(TorrentServerToCore::Details { id, details });
            }
        }
    }

    fn limit_reached(
        self: &Arc<Self>,
        id: u64,
        session: &Arc<Session>,
        handle: &Handle,
        action: SeedLimitAction,
        reason: String,
    ) {
        if let Some(entry) = lock(&self.inner).entries.get_mut(&id) {
            entry.limit_reached = true;
            entry.options.paused = true;
        }
        (self.emit)(TorrentServerToCore::LimitReached { id, action, reason });
        let session = Arc::clone(session);
        let handle = Arc::clone(handle);
        let this = Arc::clone(self);
        self.runtime.spawn(async move {
            match action {
                SeedLimitAction::Stop => {
                    let _ = session.pause(&handle).await;
                }
                SeedLimitAction::Remove => {
                    this.remove(id, false);
                }
            }
        });
    }
}

/// The settings whose change needs a new session: everything but the limits, which change live.
fn network_part(s: &TorrentSettings) -> TorrentSettings {
    TorrentSettings {
        download_bps: None,
        upload_bps: None,
        ratio_limit: None,
        seed_time_limit_secs: None,
        limit_action: SeedLimitAction::Stop,
        ..s.clone()
    }
}

fn mib_to_bytes(mib_per_sec: f64) -> u64 {
    (mib_per_sec * 1024.0 * 1024.0).max(0.0) as u64
}

fn add_source(source: &TorrentSource) -> AddTorrent<'static> {
    match source {
        TorrentSource::Magnet { uri } => AddTorrent::from_url(uri.clone()),
        TorrentSource::File { bytes } => AddTorrent::from_bytes(bytes.clone()),
        TorrentSource::Url { url } => AddTorrent::from_url(url.clone()),
    }
}

pub fn tracker_allowed(policy: TrackerPolicy, url: &str, listed: &[String]) -> bool {
    match policy {
        TrackerPolicy::All => true,
        TrackerPolicy::HttpsOnly => url.to_ascii_lowercase().starts_with("https://"),
        TrackerPolicy::OnlyListed => listed.iter().any(|l| l == url),
    }
}

/// A magnet link without its `tr=` parameters, and those trackers decoded.
fn split_magnet_trackers(uri: &str) -> (String, Vec<String>) {
    let Some(query) = uri.strip_prefix("magnet:?") else {
        return (uri.to_string(), Vec::new());
    };
    let mut kept = Vec::new();
    let mut trackers = Vec::new();
    for part in query.split('&') {
        match part.split_once('=') {
            Some(("tr", value)) => trackers.push(percent_decode(value)),
            _ => kept.push(part),
        }
    }
    (format!("magnet:?{}", kept.join("&")), trackers)
}

fn magnet_trackers(uri: &str) -> Vec<String> {
    split_magnet_trackers(uri).1
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(byte) = u8::from_str_radix(&value[i + 1..i + 3], 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn percent_encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            other => format!("%{other:02X}"),
        })
        .collect()
}

fn meta_from_info(
    info_hash: &Id20,
    info: &librqbit::ValidatedTorrentMetaV1Info<librqbit::ByteBufOwned>,
    trackers: Vec<String>,
) -> TorrentMeta {
    let files: Vec<TorrentFileInfo> = info
        .iter_file_details()
        .map(|f| {
            let path = f.filename.to_vec().join("/");
            TorrentFileInfo {
                path: safe_relative_path(&path)
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "file".to_string()),
                length: f.len,
            }
        })
        .collect();
    let lengths = info.lengths();
    TorrentMeta {
        info_hash: info_hash.as_string(),
        name: info.name().map(|n| n.into_owned()).unwrap_or_default(),
        files,
        piece_length: u64::from(lengths.default_piece_length()),
        piece_count: lengths.total_pieces(),
        total_bytes: lengths.total_length(),
        trackers,
        comment: None,
        private: info.info().private,
    }
}

fn meta_of_handle(handle: &Handle, trackers: Vec<String>) -> Option<TorrentMeta> {
    let hash = handle.info_hash();
    handle
        .with_metadata(|m| meta_from_info(&hash, &m.info, trackers.clone()))
        .ok()
}

/// Paths of the torrent's files that do not exist yet (or that an earlier run of this torrent created).
fn files_created(
    folder: &Path,
    meta: &TorrentMeta,
    renames: &HashMap<usize, PathBuf>,
    known: &[PathBuf],
) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = known.to_vec();
    for (index, file) in meta.files.iter().enumerate() {
        let relative = renames
            .get(&index)
            .cloned()
            .unwrap_or_else(|| PathBuf::from(&file.path));
        let path = folder.join(relative);
        if !out.contains(&path) && !path.exists() {
            out.push(path);
        }
    }
    out
}

fn details_of(
    session: Option<&Arc<Session>>,
    handle: &Handle,
    trackers: &[String],
    settings: &TorrentSettings,
) -> TorrentDetails {
    let mut details = TorrentDetails::default();
    if let Some(live) = handle.live() {
        // The filter type is not exported; it is read from JSON like the HTTP API does.
        let filter = serde_json::from_value(serde_json::json!({ "state": "all" })).unwrap_or_default();
        if let Ok(snapshot) = serde_json::to_value(live.per_peer_stats_snapshot(filter))
            && let Some(peers) = snapshot.get("peers").and_then(|p| p.as_object())
        {
            for (address, stats) in peers {
                let counters = stats.get("counters");
                let n = |k: &str| counters.and_then(|c| c.get(k)).and_then(|v| v.as_u64()).unwrap_or(0);
                let kind = stats.get("conn_kind").and_then(|v| v.as_str()).unwrap_or_default();
                let mut flags = String::new();
                if kind.eq_ignore_ascii_case("utp") {
                    flags.push('u');
                } else if !kind.is_empty() {
                    flags.push('t');
                }
                flags.push(if n("incoming_connections") > 0 { 'i' } else { 'o' });
                details.peers.push(TorrentPeer {
                    address: address.clone(),
                    client: stats.get("client_name").and_then(|v| v.as_str()).map(str::to_string),
                    flags,
                    state: stats
                        .get("state")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string(),
                    downloaded_bytes: n("fetched_bytes"),
                    uploaded_bytes: n("uploaded_bytes"),
                    download_bps: 0,
                    upload_bps: 0,
                });
            }
        }
        details.peers.sort_by(|a, b| {
            (b.state == "live")
                .cmp(&(a.state == "live"))
                .then(b.downloaded_bytes.cmp(&a.downloaded_bytes))
        });
        details.peers.truncate(200);
    }
    for url in trackers {
        details.trackers.push(TorrentTracker {
            url: url.clone(),
            status: if tracker_allowed(settings.tracker_policy, url, &settings.extra_trackers) {
                "Used".to_string()
            } else {
                "Skipped (tracker policy)".to_string()
            },
        });
    }
    if let Some(session) = session {
        let api = Api::new(Arc::clone(session), None);
        if let Ok((bits, count)) = api.api_dump_haves(handle.id().into()) {
            details.piece_count = count;
            details.pieces_hex = bits.as_raw_slice().iter().map(|b| format!("{b:02x}")).collect();
        }
    }
    details
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magnet_trackers_follow_the_policy() {
        let uri = "magnet:?xt=urn:btih:abc&dn=x&tr=udp%3A%2F%2Fa%3A1&tr=https%3A%2F%2Fb%2Fannounce";
        let (base, trackers) = split_magnet_trackers(uri);
        assert_eq!(base, "magnet:?xt=urn:btih:abc&dn=x");
        assert_eq!(trackers, vec!["udp://a:1", "https://b/announce"]);
        assert!(!tracker_allowed(TrackerPolicy::HttpsOnly, &trackers[0], &[]));
        assert!(tracker_allowed(TrackerPolicy::HttpsOnly, &trackers[1], &[]));
        assert!(!tracker_allowed(TrackerPolicy::OnlyListed, &trackers[1], &[]));
        assert_eq!(
            percent_decode(&percent_encode("https://b/a?x=1&y")),
            "https://b/a?x=1&y"
        );
    }
}
