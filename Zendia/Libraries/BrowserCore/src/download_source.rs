// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Adapter boundary (`DownloadSource` / `DownloadBackend`) between [`crate::stub::StubBackend`] and the UI process's
//! `DownloadAdapter` (which supervises `zendia-download-server` and bridges Ladybird's Hub seam).

use crate::commands::{CommandError, CommandResult};
use crate::model::{ChecksumAlgorithm, Download};
use std::path::{Path, PathBuf};
use zendia_download_protocol::{DownloadSpec, ExpectedChecksum, FilenameChoice};

/// Real backend hook attached to [`crate::stub::StubBackend`] in the browser process.
///
/// When no [`DownloadSource`] is attached (such as in `zendia-gallery` or isolated unit tests), `StubBackend` keeps
/// its simulated sample download behavior.
pub trait DownloadSource: Send + Sync {
    /// Returns the default folder where newly added downloads are stored when no explicit folder is given.
    fn default_download_dir(&self) -> PathBuf;

    /// Starts a new `DownloadOwner::Engine` transfer in `zendia-download-server`.
    fn start(&self, download: &Download, spec: DownloadSpec) -> CommandResult;

    /// Pauses an active `Engine` or `Page` download.
    fn pause(&self, download: &Download) -> CommandResult;

    /// Resumes a paused `Engine` or `Page` download.
    fn resume(&self, download: &Download, spec: DownloadSpec) -> CommandResult;

    /// Retries a failed or cancelled `Engine` download from scratch or from its partial resume state.
    fn retry(&self, download: &Download, spec: DownloadSpec) -> CommandResult;

    /// Cancels an active or paused `Engine` or `Page` download.
    fn cancel(&self, download: &Download) -> CommandResult;

    /// Notifies the backend that a download entry was removed from the list (`delete_file = false` keeps completed files).
    fn remove(&self, download: &Download, delete_file: bool) -> CommandResult;

    /// Stops an endless/unknown-length stream and keeps all bytes received so far as a completed file.
    fn stop_keep(&self, download: &Download) -> CommandResult {
        let _ = download;
        Ok(())
    }

    /// Lets the browser itself download `url` (Ladybird's `FileDownloader`), as if the page had started it.
    fn hand_to_browser(&self, tab_id: Option<crate::model::TabId>, url: &str) -> CommandResult {
        let _ = (tab_id, url);
        Ok(())
    }

    /// Sends a command to the torrent session (TorrentServer). Without one, torrents stay in the list and wait.
    fn send_torrent(&self, cmd: zendia_download_protocol::torrent::TorrentCoreToServer) -> CommandResult {
        let _ = cmd;
        Ok(())
    }

    /// Fetches an engine download once through Ladybird after a bot check refused the engine: the browser sends the
    /// page's cookies and its own User-Agent, and saves to the download's path when it has one.
    fn retry_in_browser(&self, download: &Download) -> CommandResult {
        self.hand_to_browser(download.origin_tab, &download.url)
    }

    /// Sends the network settings to `zendia-download-server`.
    fn apply_network_config(&self, config: zendia_download_protocol::NetworkConfigSpec) -> CommandResult {
        let _ = config;
        Ok(())
    }

    /// Asks `zendia-download-server` for the network adapters and learned host limits.
    fn refresh_network(&self) -> CommandResult {
        Ok(())
    }

    /// Runs a DNS or proxy test in `zendia-download-server`; the result arrives as a network status.
    fn test_network(&self, request_id: u64, kind: zendia_download_protocol::NetworkTestKind) -> CommandResult {
        let _ = (request_id, kind);
        Ok(())
    }

    /// Forgets a learned per-host connection limit (`None`: every host).
    fn clear_learned_host_limit(&self, host: Option<String>) -> CommandResult {
        let _ = host;
        Ok(())
    }

    /// Computes and verifies a digest on a completed download on `zendia-download-server`.
    fn verify(&self, download: &Download, algorithm: ChecksumAlgorithm, expected: Option<String>) -> CommandResult {
        let _ = (download, algorithm, expected);
        Ok(())
    }

    /// Updates per-download options (`max_connections`, `speed_limit`) on `zendia-download-server`.
    fn update_options(
        &self,
        download: &Download,
        max_connections: Option<u32>,
        speed_limit: Option<Option<u64>>,
    ) -> CommandResult {
        let _ = (download, max_connections, speed_limit);
        Ok(())
    }

    /// Updates global and per-download bandwidth limits on `zendia-download-server`.
    fn set_limits(&self, global_bytes_per_sec: Option<u64>, per_download: Vec<(u64, Option<u64>)>) -> CommandResult {
        let _ = (global_bytes_per_sec, per_download);
        Ok(())
    }

    /// Prompts the user for a destination path ("Save Link As…" / "Save Image As…").
    /// Shows a desktop notification.
    fn notify(&self, title: &str, body: &str) -> CommandResult {
        let _ = (title, body);
        Ok(())
    }

    /// Plays the "download finished" sound.
    fn play_sound(&self) -> CommandResult {
        Ok(())
    }

    /// Runs a program with arguments (no shell), detached.
    fn run_program(&self, program: &str, args: &[String]) -> CommandResult {
        let _ = (program, args);
        Ok(())
    }

    /// Quits Zendia, or asks the system to sleep, hibernate or shut down.
    fn power_action(&self, action: crate::downloads::scheduler::WhenDone) -> CommandResult {
        let _ = action;
        Ok(())
    }

    /// Asks the system to wake the computer at `at_unix` (for a scheduled queue). Returns what was done, or what
    /// the person needs to set up.
    fn schedule_wake(&self, queue_id: &str, at_unix: Option<u64>) -> Result<String, String> {
        let _ = (queue_id, at_unix);
        Err("Waking the computer is not available here".to_string())
    }

    /// Shows overall progress on the taskbar or dock (`None` hides it) and how many downloads run.
    fn taskbar_progress(&self, progress: Option<f32>, running: u32) {
        let _ = (progress, running);
    }

    /// Asks the server about an address for the add dialog; the answer comes as `Probed` or `ProbeFailed`.
    fn probe(&self, request_id: u64, spec: DownloadSpec) -> CommandResult {
        let _ = (request_id, spec);
        Ok(())
    }

    /// Tests a finished archive (`extract` false) or extracts it into `job.dest`; answers come as `ArchiveTested`,
    /// `ExtractProgress`, `Extracted` or `ArchiveFailed`.
    fn archive(
        &self,
        id: crate::model::DownloadId,
        job: zendia_download_protocol::archive::ArchiveJob,
        extract: bool,
    ) -> CommandResult {
        let _ = (id, job, extract);
        Err(CommandError::Failed(
            "Archives are handled by the download server".into(),
        ))
    }

    /// Stops a test, extraction or repair.
    fn cancel_archive(&self, id: crate::model::DownloadId) -> CommandResult {
        let _ = id;
        Ok(())
    }

    /// Downloads `ranges` of a finished file again; answers come as `Repaired` or `RepairFailed`.
    fn repair_ranges(
        &self,
        download: &Download,
        spec: DownloadSpec,
        ranges: Vec<(u64, u64)>,
        validator: Option<String>,
    ) -> CommandResult {
        let _ = (download, spec, ranges, validator);
        Err(CommandError::Failed(
            "Repairs are handled by the download server".into(),
        ))
    }

    /// Lists the files a folder or site address stands for; the answer is `Expanded` or `ExpandFailed`.
    fn expand(
        &self,
        request_id: u64,
        spec: DownloadSpec,
        limits: zendia_download_protocol::grabber::ExpandLimits,
    ) -> CommandResult {
        let _ = (request_id, spec, limits);
        Ok(())
    }

    /// Looks a link up; the answer is `LookedUp` or `LookUpFailed`.
    fn look_up(&self, request_id: u64, spec: DownloadSpec) -> CommandResult {
        let _ = (request_id, spec);
        Ok(())
    }

    /// Lists a ZIP on a server; the answer is `RemoteZipListed` or `ExpandFailed`.
    fn list_remote_zip(&self, request_id: u64, spec: DownloadSpec) -> CommandResult {
        let _ = (request_id, spec);
        Ok(())
    }

    /// Fetches and extracts some entries of a ZIP on a server for `download`.
    fn fetch_remote_zip(
        &self,
        download: &Download,
        spec: DownloadSpec,
        indexes: Vec<usize>,
        dest: String,
        passwords: Vec<String>,
    ) -> CommandResult {
        let _ = (download, spec, indexes, dest, passwords);
        Err(CommandError::Failed(
            "ZIPs on servers are read by the download server".into(),
        ))
    }

    /// Resolves a video or playlist with yt-dlp; the answer is `VideoResolved` or `VideoResolveFailed`.
    fn resolve_video(
        &self,
        request_id: u64,
        url: &str,
        options: zendia_download_protocol::video::options::VideoOptions,
        with_cookies: bool,
    ) -> CommandResult {
        let _ = (request_id, url, options, with_cookies);
        Err(CommandError::Failed(
            "Videos are resolved by the download server".into(),
        ))
    }

    /// Checks a debrid account; the answer is `DebridChecked`.
    fn debrid_check(&self, request_id: u64, service: &str, secret: &str) -> CommandResult {
        let _ = (request_id, service, secret);
        Err(CommandError::Failed(
            "Accounts are checked by the download server".into(),
        ))
    }

    /// Starts a sign-in by code; answers `DebridDeviceCode`, then `DebridSigned` or `DebridSignInFailed`.
    fn debrid_device_start(&self, request_id: u64, service: &str) -> CommandResult {
        let _ = (request_id, service);
        Err(CommandError::Failed(
            "Accounts are signed in by the download server".into(),
        ))
    }

    fn debrid_device_cancel(&self, request_id: u64) -> CommandResult {
        let _ = request_id;
        Ok(())
    }

    /// Signs in with a user name and password (Mega-Debrid).
    fn debrid_password(&self, request_id: u64, service: &str, login: &str, password: &str) -> CommandResult {
        let _ = (request_id, service, login, password);
        Err(CommandError::Failed(
            "Accounts are signed in by the download server".into(),
        ))
    }

    /// Asks gallery-dl whether it reads `url` as a gallery; the answer is `GalleryChecked`.
    fn check_gallery(&self, request_id: u64, url: &str) -> CommandResult {
        let _ = (request_id, url);
        Err(CommandError::Failed(
            "Galleries are checked by the download server".into(),
        ))
    }

    /// Asks for the helper programs' state (with the person's own copies).
    fn helpers_status(&self, own: Vec<(String, String)>) -> CommandResult {
        let _ = own;
        Ok(())
    }

    /// Installs a helper (the pinned version, or `version` for a signed yt-dlp release).
    fn install_helper(&self, name: &str, version: Option<String>) -> CommandResult {
        let _ = (name, version);
        Err(CommandError::Failed(
            "Helpers are installed by the download server".into(),
        ))
    }

    fn roll_back_helper(&self, name: &str) -> CommandResult {
        let _ = name;
        Ok(())
    }

    fn check_helper_updates(&self) -> CommandResult {
        Ok(())
    }

    /// Turns the Click'n'Load listener on or off.
    fn set_click_n_load(&self, enabled: bool) -> CommandResult {
        let _ = enabled;
        Ok(())
    }

    fn prompt_save_as_path(&self, _suggested_filename: &str) -> Option<PathBuf> {
        None
    }

    /// Opens a completed file on disk with the OS default handler.
    fn open_file(&self, path: &Path) -> CommandResult {
        open::that_detached(path).map_err(|e| CommandError::Failed(format!("failed to open `{}`: {e}", path.display())))
    }

    /// Reveals a completed file's parent directory in the system file manager.
    fn reveal_in_folder(&self, path: &Path) -> CommandResult {
        let dir = path.parent().unwrap_or(path);
        open::that_detached(dir)
            .map_err(|e| CommandError::Failed(format!("failed to open folder `{}`: {e}", dir.display())))
    }
}

/// Builds a [`DownloadSpec`] for `zendia-download-server` from a [`Download`] model record.
pub fn build_download_spec(download: &Download, default_dir: &Path, explicit_name: bool) -> DownloadSpec {
    build_download_spec_with_mtime(download, default_dir, explicit_name, true)
}

/// Builds a [`DownloadSpec`] with explicit `preserve_server_mtime` preference from [`crate::settings::BrowserSettings`].
pub fn build_download_spec_with_mtime(
    download: &Download,
    default_dir: &Path,
    explicit_name: bool,
    preserve_server_mtime: bool,
) -> DownloadSpec {
    let folder = download
        .target_folder
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            download
                .target_path
                .as_deref()
                .and_then(|p| Path::new(p).parent().map(Path::to_path_buf))
                .filter(|p| !p.as_os_str().is_empty())
        })
        .unwrap_or_else(|| default_dir.to_path_buf());

    let filename = if explicit_name && !download.filename.is_empty() {
        FilenameChoice::Explicit(download.filename.clone())
    } else {
        FilenameChoice::Choose
    };

    let checksum = download.checksum.as_ref().and_then(|c| {
        c.expected_hex.as_ref().map(|hex| ExpectedChecksum {
            algorithm: c.algorithm,
            hex: hex.clone(),
        })
    });

    DownloadSpec {
        url: download.url.clone(),
        method: "GET".to_string(),
        referrer: download.referrer.clone(),
        cookie_header: download.cookie_header.clone(),
        user_agent: download.user_agent.clone(),
        extra_headers: Vec::new(),
        target_folder: folder.to_string_lossy().into_owned(),
        filename,
        overwrite_existing: false,
        max_connections: download.connections_requested.max(1),
        speed_limit_bytes_per_sec: download.speed_limit_bytes_per_sec,
        checksum,
        kind: download.kind,
        is_private: download.is_private,
        preserve_server_mtime,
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
    }
}
