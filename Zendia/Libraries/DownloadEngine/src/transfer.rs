// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! High-level HTTP(S) download orchestration: probe, disk preflight, multi-connection segmented transfers,
//! single-stream & endless (`Stop and keep`) transfers, `If-Range` resume, `Retry-After` backoff, `Last-Modified`
//! mtime preservation, and checksum verification.

use crate::auth::{DigestSession, basic_authorization};
use crate::connect::{Connector, TokioRustlsConnector};
use crate::error::EngineError;
use crate::fault::{
    CookieJar, classify_response, compute_retry_backoff, detect_unexpected_html_page, parse_http_date_unix,
};
use crate::ftp::{self, FtpOptions, is_ftp_url};
use crate::hosts::HostLimits;
use crate::http1::{PrefetchedBodyReader, ResponseHead, now_unix_secs, open_with_cookies_and_waiting_pages};
use crate::limiter::{RateLimiter, acquire_hierarchical};
use crate::naming::{choose_unique_filename, derive_base_filename};
use crate::planner::DEFAULT_MIN_SPLIT_SIZE;
use crate::preflight::{DiskSpaceProvider, OsDiskSpaceProvider, check_disk_preflight};
use crate::resume::{
    RESUME_STATE_VERSION, ResumeState, load_resume_state_sync, part_file_path, resume_file_path, save_resume_state_sync,
};
use crate::verify::{StreamingHasher, check_digest_match, parse_opportunistic_server_checksum};
pub use crate::verify::{compute_file_checksum, verify_completed_file};
use crate::workers::{SegmentedRunResult, effective_spec_connections, run_segmented_download};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use std::time::{Duration, Instant};
use tokio::fs::{self, OpenOptions};
use tokio::io::AsyncWriteExt;
use tokio::sync::Notify;
use url::Url;
use zendia_download_protocol::{
    ChecksumAlgorithm, DownloadErrorKind, DownloadLifecycleState, DownloadLogEntry, DownloadLogLevel, DownloadSpec,
    ExpectedChecksum, FilenameChoice, SegmentSnapshot, ServerToCore,
};

const CTRL_RUNNING: u8 = 0;
const CTRL_PAUSED: u8 = 1;
const CTRL_CANCELLED: u8 = 2;
const CTRL_STOP_KEEP: u8 = 3;

const RESUME_CHECKPOINT_BYTES: u64 = 512 * 1024;

/// Cooperative control handle shared between `DownloadServer` and an active transfer task.
pub struct TransferControl {
    state: AtomicU8,
    max_connections_override: AtomicU32,
    notify: Notify,
}

impl Default for TransferControl {
    fn default() -> Self {
        Self::new()
    }
}

impl TransferControl {
    pub fn new() -> Self {
        Self {
            state: AtomicU8::new(CTRL_RUNNING),
            max_connections_override: AtomicU32::new(0),
            notify: Notify::new(),
        }
    }

    pub fn request_pause(&self) {
        self.state.store(CTRL_PAUSED, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub fn request_cancel(&self) {
        self.state.store(CTRL_CANCELLED, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub fn request_stop_keep(&self) {
        self.state.store(CTRL_STOP_KEEP, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub fn set_max_connections(&self, max_connections: u32) {
        self.max_connections_override
            .store(max_connections.clamp(1, 128), Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub fn requested_connections_override(&self) -> Option<u32> {
        let v = self.max_connections_override.load(Ordering::SeqCst);
        (v > 0).then_some(v)
    }

    pub fn is_paused(&self) -> bool {
        self.state.load(Ordering::SeqCst) == CTRL_PAUSED
    }

    pub fn is_cancelled(&self) -> bool {
        self.state.load(Ordering::SeqCst) == CTRL_CANCELLED
    }

    pub fn is_stop_keep(&self) -> bool {
        self.state.load(Ordering::SeqCst) == CTRL_STOP_KEEP
    }

    pub(crate) async fn notified(&self) {
        self.notify.notified().await;
    }

    /// Sleeps for `duration`, returning `true` if still `CTRL_RUNNING` or `false` if paused/cancelled/stopped.
    pub(crate) async fn sleep_interruptible(&self, duration: Duration) -> bool {
        if self.state.load(Ordering::SeqCst) != CTRL_RUNNING {
            return false;
        }
        tokio::select! {
            _ = tokio::time::sleep(duration) => self.state.load(Ordering::SeqCst) == CTRL_RUNNING,
            _ = self.notify.notified() => self.state.load(Ordering::SeqCst) == CTRL_RUNNING,
        }
    }
}

/// Configuration for running an engine probe or download.
#[derive(Clone)]
pub struct EngineOptions {
    pub connector: Arc<dyn Connector>,
    pub global_limiter: Option<Arc<RateLimiter>>,
    pub download_limiter: Option<Arc<RateLimiter>>,
    pub host_limits: Arc<HostLimits>,
    pub disk_space: Arc<dyn DiskSpaceProvider>,
    /// Maximum automatic retry attempts for transient `503`/`429` or mid-stream network drops.
    pub max_auto_retries: u32,
    /// Minimum interval between emitted [`ServerToCore::Progress`] events.
    pub progress_interval: Duration,
    /// Interval between atomic `.zdl.json` checkpoints during active transfer.
    pub resume_save_interval: Duration,
    /// Per-worker network read stall timeout (`0` bytes received).
    pub stall_timeout: Duration,
    /// Rolling pure-network measurement window for slow-worker replacement.
    pub slow_worker_window: Duration,
    /// Minimum remaining byte size on each side when splitting an in-progress segment.
    pub min_split_size: u64,
    /// Base delay for exponential retry backoff when no `Retry-After` header is supplied.
    pub base_retry_backoff: Duration,
    /// Maximum cap on automatic retry backoff.
    pub max_retry_backoff: Duration,
    /// Passive or active mode and the site login for FTP addresses.
    pub ftp: FtpOptions,
}

impl Default for EngineOptions {
    fn default() -> Self {
        Self {
            connector: Arc::new(TokioRustlsConnector::default()),
            global_limiter: None,
            download_limiter: None,
            host_limits: Arc::new(HostLimits::default()),
            disk_space: Arc::new(OsDiskSpaceProvider),
            max_auto_retries: 4,
            progress_interval: Duration::from_millis(250),
            resume_save_interval: Duration::from_secs(2),
            stall_timeout: Duration::from_secs(10),
            slow_worker_window: Duration::from_secs(2),
            min_split_size: DEFAULT_MIN_SPLIT_SIZE,
            base_retry_backoff: Duration::from_secs(1),
            max_retry_backoff: Duration::from_secs(30),
            ftp: FtpOptions::default(),
        }
    }
}

/// Terminal outcome of [`run_download`] when no fatal error occurred.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransferOutcome {
    Completed {
        target_path: PathBuf,
        filename: String,
        total_bytes: u64,
        digest: Option<(ChecksumAlgorithm, String)>,
    },
    Paused {
        filename: String,
        bytes_received: u64,
        total_bytes: Option<u64>,
    },
    Cancelled,
}

/// Probes `spec` (using a ranged `GET bytes=0-0` following redirects and waiting pages) without writing files to disk.
pub async fn probe_download(
    request_id: u64,
    spec: &DownloadSpec,
    options: &EngineOptions,
) -> Result<ServerToCore, EngineError> {
    // Through a debrid account: the name and size of the file the person will get; the direct link stays here.
    if let Some((service, secret)) = debrid_of(spec) {
        let unlocked = crate::unlock::unlock(service, &secret, &spec.url, options, &|_| {}).await?;
        let mut s = without_debrid(spec, &unlocked);
        if let Some(name) = unlocked.filename.clone() {
            s.filename = FilenameChoice::Explicit(name);
        }
        let answer = Box::pin(probe_direct(request_id, &s, options)).await?;
        return Ok(hide_direct_link(answer, &spec.url));
    }
    if let Some((page, kind)) = crate::sites::page_kind(&spec.url) {
        let direct = crate::sites::resolve_page(spec, options, &page, &kind).await?;
        let mut s = spec.clone();
        s.url = direct.to_string();
        s.referrer.get_or_insert_with(|| page.to_string());
        return Box::pin(probe_direct(request_id, &s, options)).await;
    }
    probe_direct(request_id, spec, options).await
}

async fn probe_direct(
    request_id: u64,
    spec: &DownloadSpec,
    options: &EngineOptions,
) -> Result<ServerToCore, EngineError> {
    let url = Url::parse(&spec.url).map_err(|e| EngineError::protocol(format!("invalid URL `{}`: {e}", spec.url)))?;
    let mut jar = CookieJar::new();
    if let Some(c) = spec.cookie_header.as_deref() {
        jar.seed_cookie_header(&url, c);
    }
    let mut headers = build_spec_headers(spec);
    headers.push(("Range".to_string(), "bytes=0-0".to_string()));

    let (mut final_url, mut head, mut reader, mut remote_ip) =
        open_initial(options, "GET", &url, &headers, &mut jar).await?;
    if answer_digest_challenge(spec, &head, "GET", &final_url, &mut headers).is_some() {
        (final_url, head, reader, remote_ip) =
            open_with_cookies_and_waiting_pages(options.connector.as_ref(), "GET", &url, &headers, &mut jar).await?;
    }

    if head.status >= 400 && head.status != 416 {
        return Err(classify_response(head.status, &head.headers, head.retry_after_secs));
    }

    let sniff = reader.peek_initial(1024).await?;
    let explicit_name = match &spec.filename {
        FilenameChoice::Explicit(s) if !s.trim().is_empty() => Some(s.as_str()),
        _ => None,
    };
    if let Some(html_err) = detect_unexpected_html_page(
        &final_url,
        explicit_name,
        head.content_disposition.as_deref(),
        head.mime_type.as_deref(),
        false,
        sniff,
    ) {
        return Err(html_err);
    }

    let total_bytes = if head.status == 206 {
        head.content_range.and_then(|cr| cr.total).or(head.content_length)
    } else {
        head.content_length
    };
    let accepts_ranges = (head.status == 206 || head.accepts_ranges) && !head.accepts_ranges_none;
    let is_endless = total_bytes.is_none() && !accepts_ranges;

    let target_dir = Path::new(&spec.target_folder);
    let base_name = derive_base_filename(
        &spec.filename,
        head.content_disposition.as_deref(),
        &final_url,
        head.mime_type.as_deref(),
    );
    let filename = choose_unique_filename(target_dir, &base_name, spec.overwrite_existing);
    let host_cap = final_url.host_str().and_then(|h| options.host_limits.learned_limit(h));

    Ok(ServerToCore::Probed {
        id: None,
        request_id: Some(request_id),
        final_url: final_url.to_string(),
        filename,
        total_bytes,
        accepts_ranges,
        etag: head.etag,
        last_modified: head.last_modified,
        mime_type: head.mime_type,
        server_ip: remote_ip.map(|ip| ip.to_string()),
        is_endless,
        host_connection_limit: host_cap,
    })
}

/// Runs an HTTP(S) download (multi-connection segmented when range-capable with known length, single-stream or endless
/// otherwise), maintaining `<name>.zdl.json` + `<name>.zdl.part` and atomically renaming to `<name>` on finish.
pub async fn run_download(
    id: u64,
    spec: &DownloadSpec,
    existing_filename: Option<&str>,
    control: Arc<TransferControl>,
    options: &EngineOptions,
    mut on_event: impl FnMut(ServerToCore) + Send,
) -> Result<TransferOutcome, EngineError> {
    if let Some((service, secret)) = debrid_of(spec) {
        // Through a debrid account: unlock, download the direct link (never shown: it goes no further than here),
        // and unlock again once when it expires.
        let mut refreshed = false;
        loop {
            let log = std::sync::Mutex::new(Vec::<String>::new());
            let unlocked = crate::unlock::unlock(service, &secret, &spec.url, options, &|m| {
                log.lock().unwrap_or_else(|e| e.into_inner()).push(m)
            })
            .await?;
            for m in log.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
                on_event(ServerToCore::Log {
                    id,
                    entry: zendia_download_protocol::DownloadLogEntry {
                        timestamp_unix: now_unix_secs(),
                        level: zendia_download_protocol::DownloadLogLevel::Info,
                        message: m,
                    },
                });
            }
            let mut s = without_debrid(spec, &unlocked);
            if matches!(s.filename, FilenameChoice::Choose)
                && let Some(name) = unlocked.filename.clone()
            {
                s.filename = FilenameChoice::Explicit(name);
            }
            let page = spec.url.clone();
            let result = run_download_direct(id, &s, existing_filename, Arc::clone(&control), options, |ev| {
                on_event(hide_direct_link(ev, &page))
            })
            .await;
            match result {
                Err(e)
                    if !refreshed
                        && matches!(
                            e.kind,
                            DownloadErrorKind::ExpiredLink
                                | DownloadErrorKind::LinkExpired
                                | DownloadErrorKind::Forbidden
                        ) =>
                {
                    refreshed = true;
                }
                other => return other,
            }
        }
    }
    let Some((page, kind)) = crate::sites::page_kind(&spec.url) else {
        return run_download_direct(id, spec, existing_filename, control, options, on_event).await;
    };
    // A page in front of the file: find the file's address, and find it again once if that address expires.
    let mut refreshed = false;
    loop {
        let direct = crate::sites::resolve_page(spec, options, &page, &kind).await?;
        let mut s = spec.clone();
        s.url = direct.to_string();
        s.referrer.get_or_insert_with(|| page.to_string());
        match run_download_direct(id, &s, existing_filename, Arc::clone(&control), options, &mut on_event).await {
            Err(e)
                if !refreshed
                    && matches!(
                        e.kind,
                        DownloadErrorKind::ExpiredLink | DownloadErrorKind::LinkExpired | DownloadErrorKind::Forbidden
                    ) =>
            {
                refreshed = true;
            }
            other => return other,
        }
    }
}

/// The debrid account a spec goes through, when it names one.
fn debrid_of(spec: &DownloadSpec) -> Option<(crate::unlock::Service, String)> {
    let service = crate::unlock::Service::from_id(spec.debrid_service.as_deref()?)?;
    let secret = spec.debrid_token.clone().filter(|t| !t.is_empty())?;
    Some((service, secret))
}

/// The spec for an unlocked link: its address, the person's link as the file's origin, and no account secret.
fn without_debrid(spec: &DownloadSpec, unlocked: &crate::unlock::Unlocked) -> DownloadSpec {
    let mut s = spec.clone();
    s.url = unlocked.url.clone();
    s.origin_url = Some(spec.url.clone());
    s.debrid_token = None;
    s.debrid_service = None;
    // The host's cookies and referrer are for the host, not the service's servers.
    s.cookie_header = None;
    s.referrer = None;
    s
}

/// The person's link in place of the direct one in what goes to the core (the services forbid sharing it).
fn hide_direct_link(mut event: ServerToCore, link: &str) -> ServerToCore {
    if let ServerToCore::Probed { final_url, .. } = &mut event {
        *final_url = link.to_string();
    }
    event
}

async fn run_download_direct(
    id: u64,
    spec: &DownloadSpec,
    existing_filename: Option<&str>,
    control: Arc<TransferControl>,
    options: &EngineOptions,
    mut on_event: impl FnMut(ServerToCore) + Send,
) -> Result<TransferOutcome, EngineError> {
    let initial_url =
        Url::parse(&spec.url).map_err(|e| EngineError::protocol(format!("invalid URL `{}`: {e}", spec.url)))?;
    let target_dir = PathBuf::from(&spec.target_folder);
    fs::create_dir_all(&target_dir)
        .await
        .map_err(|e| EngineError::io("creating target directory", &e))?;

    if spec.restart_from_scratch {
        if let Some(name) = existing_filename.filter(|s| !s.is_empty()) {
            cleanup_sidecars(&target_dir, name).await;
        }
        if let FilenameChoice::Explicit(name) = &spec.filename
            && !name.is_empty()
        {
            cleanup_sidecars(&target_dir, name).await;
        }
    }

    let mut resume_state = if spec.restart_from_scratch {
        None
    } else {
        load_existing_resume(&target_dir, existing_filename, spec).await
    };

    let mut base_headers = build_spec_headers(spec);
    let mut digest: Option<DigestSession> = None;
    let mut cookie_jar = CookieJar::new();
    if let Some(prev) = &resume_state
        && !prev.cookies.is_empty()
    {
        cookie_jar = CookieJar::from_stored(prev.cookies.clone());
    }
    if let Some(c) = spec.cookie_header.as_deref() {
        cookie_jar.seed_cookie_header(&initial_url, c);
    }

    // Fast path: when resuming an existing ranged download with known `total_bytes`, skip sending an extra probe GET
    // and jump straight into the multi-segment coordinator (which validates `206` + `If-Range` + 64-byte overlap!).
    if let Some(prev) = resume_state.clone()
        && prev.accepts_ranges
        && let Some(total_bytes) = prev.total_bytes
        && total_bytes > 0
    {
        let final_url = Url::parse(&prev.final_url).unwrap_or_else(|_| initial_url.clone());
        let remaining = total_bytes.saturating_sub(prev.bytes_received);
        check_disk_preflight(options.disk_space.as_ref(), &target_dir, remaining, Some(total_bytes))?;

        let host_cap = final_url.host_str().and_then(|h| options.host_limits.learned_limit(h));
        on_event(ServerToCore::Probed {
            id: Some(id),
            request_id: None,
            final_url: final_url.to_string(),
            filename: prev.filename.clone(),
            total_bytes: Some(total_bytes),
            accepts_ranges: true,
            etag: prev.etag.clone(),
            last_modified: prev.last_modified.clone(),
            mime_type: prev.mime_type.clone(),
            server_ip: prev.server_ip.clone(),
            is_endless: false,
            host_connection_limit: host_cap,
        });
        on_event(ServerToCore::StateChanged {
            id,
            state: DownloadLifecycleState::InProgress,
        });
        emit_log(
            &mut on_event,
            id,
            DownloadLogLevel::Info,
            format!(
                "Resuming `{}` from {} / {} bytes",
                prev.filename, prev.bytes_received, total_bytes
            ),
        );

        let part_path = part_file_path(&target_dir, &prev.filename);
        let resume_path = resume_file_path(&target_dir, &prev.filename);
        let seg_res = run_segmented_download(
            id,
            spec,
            &initial_url,
            &final_url,
            &prev.filename,
            total_bytes,
            &part_path,
            &resume_path,
            &target_dir,
            None,
            prev.etag.clone(),
            prev.last_modified.clone(),
            prev.mime_type.clone(),
            prev.server_ip.clone(),
            cookie_jar,
            Some(&prev),
            base_headers,
            None,
            &control,
            options,
            &mut on_event,
        )
        .await?;

        return finalize_segmented_outcome(
            id,
            spec,
            &target_dir,
            &prev.filename,
            &part_path,
            &resume_path,
            None,
            seg_res,
            &mut on_event,
        )
        .await;
    }

    // Fresh download (or restarting a non-resumable single-stream download from byte 0).
    let mut attempt: u32 = 0;
    loop {
        if control.is_cancelled() {
            if let Some(st) = &resume_state {
                cleanup_sidecars(&target_dir, &st.filename).await;
            }
            on_event(ServerToCore::StateChanged {
                id,
                state: DownloadLifecycleState::Cancelled,
            });
            return Ok(TransferOutcome::Cancelled);
        }
        if control.is_paused() {
            let (filename, bytes_received, total_bytes) = paused_summary(&resume_state);
            on_event(ServerToCore::StateChanged {
                id,
                state: DownloadLifecycleState::Paused,
            });
            return Ok(TransferOutcome::Paused {
                filename,
                bytes_received,
                total_bytes,
            });
        }

        if attempt == 0 {
            on_event(ServerToCore::StateChanged {
                id,
                state: DownloadLifecycleState::Probing,
            });
        }

        let method = if spec.method.trim().is_empty() {
            "GET"
        } else {
            spec.method.trim()
        };
        let mut probe_headers = base_headers.clone();
        probe_headers.push(("Range".to_string(), "bytes=0-".to_string()));

        let open_res = tokio::time::timeout(
            options.stall_timeout,
            open_initial(options, method, &initial_url, &probe_headers, &mut cookie_jar),
        )
        .await;

        let (mut final_url, mut head, mut reader, mut remote_ip) = match open_res {
            Ok(Ok(tuple)) => tuple,
            Ok(Err(err)) => {
                if err.retryable && attempt < options.max_auto_retries {
                    attempt += 1;
                    let backoff = compute_retry_backoff(
                        attempt,
                        err.retry_after_secs,
                        options.base_retry_backoff,
                        options.max_retry_backoff,
                    );
                    emit_log(
                        &mut on_event,
                        id,
                        DownloadLogLevel::Warning,
                        format!(
                            "Probe failed ({}); retrying in {:.1}s",
                            err.message,
                            backoff.as_secs_f64()
                        ),
                    );
                    if !wait_before_retry(id, attempt, backoff, &control, &mut on_event).await {
                        continue;
                    }
                    continue;
                }
                return Err(err);
            }
            Err(_) => {
                let err = EngineError::timeout("connection timed out while probing server");
                if attempt < options.max_auto_retries {
                    attempt += 1;
                    let backoff =
                        compute_retry_backoff(attempt, None, options.base_retry_backoff, options.max_retry_backoff);
                    let _ = wait_before_retry(id, attempt, backoff, &control, &mut on_event).await;
                    continue;
                }
                return Err(err);
            }
        };

        if digest.is_none()
            && let Some(session) = answer_digest_challenge(spec, &head, method, &final_url, &mut base_headers)
        {
            digest = Some(session);
            continue;
        }

        // Fallback if a server rejects `Range: bytes=0-` with 400 or 416 on a fresh download (e.g. 0-byte file or strict non-range server).
        if matches!(head.status, 400 | 416) {
            let (f_url, f_head, f_reader, f_ip) =
                open_initial(options, method, &initial_url, &base_headers, &mut cookie_jar).await?;
            final_url = f_url;
            head = f_head;
            reader = f_reader;
            remote_ip = f_ip;
        }

        if matches!(head.status, 503 | 429 | 500 | 502 | 504) {
            let err = classify_response(head.status, &head.headers, head.retry_after_secs);
            if err.retryable && attempt < options.max_auto_retries {
                attempt += 1;
                let backoff = compute_retry_backoff(
                    attempt,
                    err.retry_after_secs,
                    options.base_retry_backoff,
                    options.max_retry_backoff,
                );
                emit_log(
                    &mut on_event,
                    id,
                    DownloadLogLevel::Warning,
                    format!(
                        "Server answered HTTP {}; retrying in {:.1}s",
                        head.status,
                        backoff.as_secs_f64()
                    ),
                );
                let _ = wait_before_retry(id, attempt, backoff, &control, &mut on_event).await;
                continue;
            }
            return Err(err);
        }

        if head.status >= 400 {
            return Err(classify_response(head.status, &head.headers, head.retry_after_secs));
        }

        // Validate `206` Content-Range if server returned partial content.
        let total_bytes: Option<u64>;
        let accepts_ranges: bool;
        if head.status == 206 {
            let Some(cr) = head.content_range else {
                return Err(EngineError::range_rejected(format!(
                    "HTTP 206 Partial Content carries invalid or missing Content-Range: {:?}",
                    head.raw_content_range
                )));
            };
            if cr.start != 0 {
                return Err(EngineError::range_rejected(format!(
                    "server returned Content-Range starting at {} instead of 0",
                    cr.start
                )));
            }
            total_bytes = cr.total.or(head.content_length);
            accepts_ranges = !head.accepts_ranges_none;
        } else {
            total_bytes = head.content_length;
            accepts_ranges = head.accepts_ranges && !head.accepts_ranges_none;
        }

        // Sniff for unexpected HTML error/login pages when HTML Content-Type is returned.
        if head
            .mime_type
            .as_deref()
            .is_some_and(|m| m == "text/html" || m == "application/xhtml+xml")
        {
            let sniff = reader.peek_initial(1024).await?;
            let explicit_name = match &spec.filename {
                FilenameChoice::Explicit(s) if !s.trim().is_empty() => Some(s.as_str()),
                _ => None,
            };
            if let Some(html_err) = detect_unexpected_html_page(
                &final_url,
                explicit_name,
                head.content_disposition.as_deref(),
                head.mime_type.as_deref(),
                false,
                sniff,
            ) {
                return Err(html_err);
            }
        }

        if let Some(total) = total_bytes {
            check_disk_preflight(options.disk_space.as_ref(), &target_dir, total, Some(total))?;
        } else {
            check_disk_preflight(options.disk_space.as_ref(), &target_dir, 4096, None)?;
        }

        let filename = if let Some(prev) = resume_state.as_ref() {
            prev.filename.clone()
        } else {
            let base = derive_base_filename(
                &spec.filename,
                head.content_disposition.as_deref(),
                &final_url,
                head.mime_type.as_deref(),
            );
            choose_unique_filename(&target_dir, &base, spec.overwrite_existing)
        };

        let is_endless = total_bytes.is_none() && !accepts_ranges;
        let host_cap = final_url.host_str().and_then(|h| options.host_limits.learned_limit(h));
        let opportunistic_checksum = parse_opportunistic_server_checksum(head.status, &head.headers);

        on_event(ServerToCore::Probed {
            id: Some(id),
            request_id: None,
            final_url: final_url.to_string(),
            filename: filename.clone(),
            total_bytes,
            accepts_ranges,
            etag: head.etag.clone(),
            last_modified: head.last_modified.clone(),
            mime_type: head.mime_type.clone(),
            server_ip: remote_ip.map(|ip| ip.to_string()),
            is_endless,
            host_connection_limit: host_cap,
        });
        on_event(ServerToCore::StateChanged {
            id,
            state: DownloadLifecycleState::InProgress,
        });

        let part_path = part_file_path(&target_dir, &filename);
        let resume_path = resume_file_path(&target_dir, &filename);

        if accepts_ranges
            && let Some(total) = total_bytes
            && total > 0
        {
            let requested_conns = control
                .requested_connections_override()
                .unwrap_or_else(|| effective_spec_connections(spec));
            emit_log(
                &mut on_event,
                id,
                DownloadLogLevel::Info,
                format!(
                    "Probed `{filename}` ({total} bytes, byte ranges supported, up to {requested_conns} connections)"
                ),
            );

            let seg_res = run_segmented_download(
                id,
                spec,
                &initial_url,
                &final_url,
                &filename,
                total,
                &part_path,
                &resume_path,
                &target_dir,
                Some(reader),
                head.etag.clone(),
                head.last_modified.clone(),
                head.mime_type.clone(),
                remote_ip.map(|ip| ip.to_string()),
                cookie_jar.clone(),
                None,
                base_headers.clone(),
                digest.clone(),
                &control,
                options,
                &mut on_event,
            )
            .await?;

            return finalize_segmented_outcome(
                id,
                spec,
                &target_dir,
                &filename,
                &part_path,
                &resume_path,
                opportunistic_checksum,
                seg_res,
                &mut on_event,
            )
            .await;
        }

        // Single-stream (unknown length, 0 bytes, or `Accept-Ranges: none`) and Endless live streams.
        emit_log(
            &mut on_event,
            id,
            DownloadLogLevel::Info,
            if is_endless {
                format!("Streaming endless source into `{filename}` (use Stop and keep to finish)")
            } else {
                format!("Downloading `{filename}` over a single sequential stream")
            },
        );

        let single_res = stream_single_connection_to_disk(
            id,
            spec,
            &target_dir,
            &filename,
            &part_path,
            &resume_path,
            &final_url,
            &head,
            reader,
            remote_ip,
            is_endless,
            opportunistic_checksum,
            &cookie_jar,
            &mut resume_state,
            &control,
            options,
            &mut on_event,
        )
        .await;

        match single_res {
            Ok(outcome) => return Ok(outcome),
            Err(err) if err.retryable && attempt < options.max_auto_retries && !is_endless => {
                attempt += 1;
                let backoff = compute_retry_backoff(
                    attempt,
                    err.retry_after_secs,
                    options.base_retry_backoff,
                    options.max_retry_backoff,
                );
                emit_log(
                    &mut on_event,
                    id,
                    DownloadLogLevel::Warning,
                    format!(
                        "Single-stream transfer interrupted ({}); restarting in {:.1}s",
                        err.message,
                        backoff.as_secs_f64()
                    ),
                );
                let _ = wait_before_retry(id, attempt, backoff, &control, &mut on_event).await;
                continue;
            }
            Err(err) => return Err(err),
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn finalize_segmented_outcome(
    id: u64,
    spec: &DownloadSpec,
    target_dir: &Path,
    filename: &str,
    part_path: &Path,
    resume_path: &Path,
    opportunistic_checksum: Option<ExpectedChecksum>,
    seg_res: SegmentedRunResult,
    on_event: &mut (impl FnMut(ServerToCore) + Send),
) -> Result<TransferOutcome, EngineError> {
    match seg_res {
        SegmentedRunResult::Cancelled => {
            cleanup_sidecars(target_dir, filename).await;
            on_event(ServerToCore::StateChanged {
                id,
                state: DownloadLifecycleState::Cancelled,
            });
            Ok(TransferOutcome::Cancelled)
        }
        SegmentedRunResult::Paused {
            bytes_received,
            total_bytes,
        } => {
            on_event(ServerToCore::StateChanged {
                id,
                state: DownloadLifecycleState::Paused,
            });
            Ok(TransferOutcome::Paused {
                filename: filename.to_string(),
                bytes_received,
                total_bytes: Some(total_bytes),
            })
        }
        SegmentedRunResult::Completed {
            total_bytes,
            last_modified,
            reused_connections,
        } => {
            if reused_connections > 0 {
                emit_log(
                    on_event,
                    id,
                    DownloadLogLevel::Info,
                    format!("Reused persistent HTTP/1.1 connections across {reused_connections} additional segments"),
                );
            }

            let effective_checksum = spec.checksum.clone().or(opportunistic_checksum);
            let digest = if let Some(expected) = &effective_checksum {
                on_event(ServerToCore::StateChanged {
                    id,
                    state: DownloadLifecycleState::Verifying,
                });
                let computed = compute_file_checksum(part_path, expected.algorithm).await?;
                if let Err(mismatch) = check_digest_match(expected, &computed) {
                    emit_log(on_event, id, DownloadLogLevel::Error, mismatch.message.clone());
                    on_event(ServerToCore::StateChanged {
                        id,
                        state: DownloadLifecycleState::Damaged {
                            reason: mismatch.message.clone(),
                        },
                    });
                    return Err(mismatch);
                }
                emit_log(
                    on_event,
                    id,
                    DownloadLogLevel::Info,
                    format!("Verified {} digest ({computed})", expected.algorithm.display_name()),
                );
                Some((expected.algorithm, computed))
            } else {
                None
            };

            if spec.preserve_server_mtime
                && let Some(lm) = last_modified.as_deref()
            {
                apply_server_mtime(part_path, lm);
            }

            let final_path = target_dir.join(filename);
            if spec.mark_origin {
                mark_origin(part_path, spec);
            }
            fs::rename(part_path, &final_path)
                .await
                .map_err(|e| EngineError::io("renaming .zdl.part to final path", &e))?;
            let _ = fs::remove_file(resume_path).await;

            on_event(ServerToCore::Finished {
                id,
                target_path: final_path.to_string_lossy().into_owned(),
                filename: filename.to_string(),
                total_bytes,
                digest: digest.clone(),
            });

            Ok(TransferOutcome::Completed {
                target_path: final_path,
                filename: filename.to_string(),
                total_bytes,
                digest,
            })
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn stream_single_connection_to_disk(
    id: u64,
    spec: &DownloadSpec,
    target_dir: &Path,
    filename: &str,
    part_path: &Path,
    resume_path: &Path,
    final_url: &Url,
    head: &ResponseHead,
    mut reader: PrefetchedBodyReader,
    remote_ip: Option<std::net::IpAddr>,
    is_endless: bool,
    opportunistic_checksum: Option<ExpectedChecksum>,
    cookie_jar: &CookieJar,
    resume_state: &mut Option<ResumeState>,
    control: &Arc<TransferControl>,
    options: &EngineOptions,
    on_event: &mut (impl FnMut(ServerToCore) + Send),
) -> Result<TransferOutcome, EngineError> {
    let total_bytes = head.content_length;
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .read(true)
        .truncate(true)
        .open(part_path)
        .await
        .map_err(|e| EngineError::io("opening .zdl.part file", &e))?;

    let mut state = ResumeState {
        version: RESUME_STATE_VERSION,
        url: spec.url.clone(),
        final_url: final_url.to_string(),
        filename: filename.to_string(),
        total_bytes,
        bytes_received: 0,
        accepts_ranges: false,
        is_endless,
        etag: head.etag.clone(),
        last_modified: head.last_modified.clone(),
        mime_type: head.mime_type.clone(),
        server_ip: remote_ip.map(|ip| ip.to_string()),
        segments: vec![SegmentSnapshot {
            index: 0,
            start: 0,
            end: total_bytes.and_then(|t| t.checked_sub(1)),
            received: 0,
            active: true,
            worker_id: Some(0),
        }],
        present_ranges: Vec::new(),
        cookies: if spec.is_private {
            Vec::new()
        } else {
            cookie_jar.cookies().to_vec()
        },
        updated_at_unix: now_unix_secs(),
    };
    save_resume_state_sync(resume_path, &state)?;
    *resume_state = Some(state.clone());

    let effective_checksum = spec.checksum.clone().or(opportunistic_checksum);
    let mut stream_hasher = effective_checksum.as_ref().map(|c| StreamingHasher::new(c.algorithm));

    let mut buf = vec![0u8; 32 * 1024];
    let started_instant = Instant::now();
    let mut last_progress_emit = Instant::now()
        .checked_sub(options.progress_interval)
        .unwrap_or_else(Instant::now);
    let mut last_checkpoint_bytes = 0u64;
    let mut last_checkpoint_instant = Instant::now();
    let mut last_disk_check = Instant::now();
    let mut stopped_and_kept = false;

    loop {
        if control.is_cancelled() {
            drop(file);
            cleanup_sidecars(target_dir, filename).await;
            on_event(ServerToCore::StateChanged {
                id,
                state: DownloadLifecycleState::Cancelled,
            });
            return Ok(TransferOutcome::Cancelled);
        }
        if control.is_paused() {
            file.flush()
                .await
                .map_err(|e| EngineError::io("flushing .zdl.part", &e))?;
            let _ = file.sync_data().await;
            state.segments[0].active = false;
            state.segments[0].worker_id = None;
            state.updated_at_unix = now_unix_secs();
            save_resume_state_sync(resume_path, &state)?;
            *resume_state = Some(state.clone());
            on_event(ServerToCore::StateChanged {
                id,
                state: DownloadLifecycleState::Paused,
            });
            return Ok(TransferOutcome::Paused {
                filename: filename.to_string(),
                bytes_received: state.bytes_received,
                total_bytes: state.total_bytes,
            });
        }
        if control.is_stop_keep() {
            stopped_and_kept = true;
            break;
        }

        let read_res = tokio::select! {
            r = tokio::time::timeout(options.stall_timeout, reader.read_chunk(&mut buf)) => {
                match r {
                    Ok(inner) => inner,
                    Err(_) => Err(EngineError::timeout("single-stream connection stalled")),
                }
            }
            _ = control.notified() => continue,
        };

        let n = match read_res {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) => {
                let _ = file.flush().await;
                state.segments[0].active = false;
                state.segments[0].worker_id = None;
                state.updated_at_unix = now_unix_secs();
                let _ = save_resume_state_sync(resume_path, &state);
                *resume_state = Some(state);
                return Err(err);
            }
        };

        let _ = acquire_hierarchical(
            options.download_limiter.as_deref(),
            options.global_limiter.as_deref(),
            n,
        )
        .await;

        if let Some(hasher) = &mut stream_hasher {
            hasher.update(&buf[..n]);
        }

        file.write_all(&buf[..n])
            .await
            .map_err(|e| EngineError::io("writing .zdl.part", &e))?;

        state.bytes_received += n as u64;
        state.segments[0].received = state.bytes_received;
        state.present_ranges = vec![(0, state.bytes_received)];

        let now = Instant::now();
        if now.duration_since(last_disk_check) >= Duration::from_secs(1) {
            last_disk_check = now;
            let rem = state
                .total_bytes
                .map(|t| t.saturating_sub(state.bytes_received))
                .unwrap_or(64 * 1024);
            check_disk_preflight(options.disk_space.as_ref(), target_dir, rem, state.total_bytes)?;
        }

        if state.bytes_received - last_checkpoint_bytes >= RESUME_CHECKPOINT_BYTES
            || now.duration_since(last_checkpoint_instant) >= options.resume_save_interval
        {
            state.updated_at_unix = now_unix_secs();
            let _ = save_resume_state_sync(resume_path, &state);
            *resume_state = Some(state.clone());
            last_checkpoint_bytes = state.bytes_received;
            last_checkpoint_instant = now;
        }

        if now.duration_since(last_progress_emit) >= options.progress_interval {
            let elapsed = now.duration_since(started_instant).as_secs_f64();
            let speed = if elapsed >= 0.05 && state.bytes_received > 0 {
                Some((state.bytes_received as f64 / elapsed) as u64)
            } else {
                None
            };
            let eta_secs = match (state.total_bytes, speed) {
                (Some(tot), Some(sp)) if sp > 0 && state.bytes_received < tot => {
                    Some((tot - state.bytes_received).div_ceil(sp))
                }
                _ => None,
            };
            on_event(ServerToCore::Progress {
                id,
                bytes_received: state.bytes_received,
                total_bytes: state.total_bytes,
                speed_bytes_per_sec: speed,
                average_speed_bytes_per_sec: speed,
                eta_secs,
                active_connections: 1,
                segments: state.segments.clone(),
                is_endless,
                host_connection_limit: None,
            });
            last_progress_emit = now;
        }
    }

    file.flush()
        .await
        .map_err(|e| EngineError::io("flushing completed .zdl.part", &e))?;
    file.sync_all()
        .await
        .map_err(|e| EngineError::io("syncing completed .zdl.part", &e))?;
    drop(file);

    if !stopped_and_kept
        && let Some(expected_total) = state.total_bytes
        && state.bytes_received != expected_total
    {
        state.segments[0].active = false;
        state.segments[0].worker_id = None;
        state.updated_at_unix = now_unix_secs();
        let _ = save_resume_state_sync(resume_path, &state);
        *resume_state = Some(state.clone());
        return Err(EngineError::network(format!(
            "incomplete download: received {} of {} bytes",
            state.bytes_received, expected_total
        )));
    }

    // Whole-file checksums are skipped when the user manually cuts off an endless/unknown-size
    // stream via "Stop and keep".
    let digest = if !stopped_and_kept && let (Some(expected), Some(hasher)) = (&effective_checksum, stream_hasher) {
        on_event(ServerToCore::StateChanged {
            id,
            state: DownloadLifecycleState::Verifying,
        });
        let computed = hasher.finalize_hex();
        if let Err(mismatch) = check_digest_match(expected, &computed) {
            emit_log(on_event, id, DownloadLogLevel::Error, mismatch.message.clone());
            on_event(ServerToCore::StateChanged {
                id,
                state: DownloadLifecycleState::Damaged {
                    reason: mismatch.message.clone(),
                },
            });
            return Err(mismatch);
        }
        Some((expected.algorithm, computed))
    } else {
        None
    };

    if spec.preserve_server_mtime
        && let Some(lm) = state.last_modified.as_deref()
    {
        apply_server_mtime(part_path, lm);
    }

    let final_path = target_dir.join(filename);
    if spec.mark_origin {
        mark_origin(part_path, spec);
    }
    fs::rename(part_path, &final_path)
        .await
        .map_err(|e| EngineError::io("renaming .zdl.part to final path", &e))?;
    let _ = fs::remove_file(resume_path).await;

    if stopped_and_kept {
        emit_log(
            on_event,
            id,
            DownloadLogLevel::Info,
            format!("Stopped stream and kept {} bytes as `{filename}`", state.bytes_received),
        );
    }

    on_event(ServerToCore::Finished {
        id,
        target_path: final_path.to_string_lossy().into_owned(),
        filename: filename.to_string(),
        total_bytes: state.bytes_received,
        digest: digest.clone(),
    });

    Ok(TransferOutcome::Completed {
        target_path: final_path,
        filename: filename.to_string(),
        total_bytes: state.bytes_received,
        digest,
    })
}

/// Records where a file came from, as browsers on Linux do (`user.xdg.origin.url`, `user.xdg.referrer.url`), so
/// file managers and security tools can show it. Credentials in the address are left out. Errors (a filesystem
/// without extended attributes) are ignored.
fn mark_origin(path: &Path, spec: &DownloadSpec) {
    #[cfg(target_os = "linux")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let clean = |raw: &str| {
            Url::parse(raw)
                .map(|mut u| {
                    let _ = u.set_username("");
                    let _ = u.set_password(None);
                    u.to_string()
                })
                .unwrap_or_default()
        };
        let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
            return;
        };
        let set = |name: &str, value: String| {
            if value.is_empty() {
                return;
            }
            let Ok(c_name) = CString::new(name) else {
                return;
            };
            // SAFETY: both strings are NUL-terminated and live across the call; the value pointer and length match.
            unsafe {
                libc::setxattr(c_path.as_ptr(), c_name.as_ptr(), value.as_ptr().cast(), value.len(), 0);
            }
        };
        set(
            "user.xdg.origin.url",
            clean(spec.origin_url.as_deref().unwrap_or(&spec.url)),
        );
        if let Some(referrer) = spec.referrer.as_deref() {
            set("user.xdg.referrer.url", clean(referrer));
        }
    }
    #[cfg(target_os = "windows")]
    {
        // Write Windows Mark-of-the-Web (`:Zone.Identifier` NTFS ADS) for SmartScreen integration.
        let clean = |raw: &str| {
            Url::parse(raw)
                .map(|mut u| {
                    let _ = u.set_username("");
                    let _ = u.set_password(None);
                    u.to_string()
                })
                .unwrap_or_default()
        };
        let mut ads = path.as_os_str().to_os_string();
        ads.push(":Zone.Identifier");
        let host_url = clean(spec.origin_url.as_deref().unwrap_or(&spec.url));
        let mut body = String::from("[ZoneTransfer]\r\nZoneId=3\r\n");
        if let Some(referrer) = spec.referrer.as_deref() {
            let clean_ref = clean(referrer);
            if !clean_ref.is_empty() {
                body.push_str(&format!("ReferrerUrl={clean_ref}\r\n"));
            }
        }
        if !host_url.is_empty() {
            body.push_str(&format!("HostUrl={host_url}\r\n"));
        }
        let _ = std::fs::write(PathBuf::from(ads), body);
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    let _ = (path, spec);
}

fn apply_server_mtime(path: &Path, last_modified_raw: &str) {
    if let Some(unix_secs) = parse_http_date_unix(last_modified_raw) {
        let ft = filetime::FileTime::from_unix_time(unix_secs as i64, 0);
        let _ = filetime::set_file_mtime(path, ft);
    }
}

async fn load_existing_resume(
    target_dir: &Path,
    existing_filename: Option<&str>,
    spec: &DownloadSpec,
) -> Option<ResumeState> {
    let candidate = existing_filename
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or_else(|| match &spec.filename {
            FilenameChoice::Explicit(name) if !name.is_empty() => Some(name.clone()),
            _ => None,
        })?;
    let rpath = resume_file_path(target_dir, &candidate);
    let ppath = part_file_path(target_dir, &candidate);
    let mut state = load_resume_state_sync(&rpath).ok()?;
    let part_meta = fs::metadata(&ppath).await.ok()?;
    let actual_len = part_meta.len();
    if actual_len == 0 && state.bytes_received == 0 {
        return None;
    }
    if !state.accepts_ranges {
        if state.bytes_received > actual_len {
            state.bytes_received = actual_len;
        }
    } else if state.present_ranges.is_empty() && state.segments.len() == 1 && state.bytes_received > 0 {
        // Migrate D0 single-segment `.zdl.json` that didn't populate `present_ranges`.
        let clamped = state.bytes_received.min(actual_len);
        state.bytes_received = clamped;
        state.segments[0].received = clamped;
        if clamped > 0 {
            state.present_ranges.push((0, clamped));
        }
    }
    Some(state)
}

async fn cleanup_sidecars(target_dir: &Path, filename: &str) {
    let _ = fs::remove_file(part_file_path(target_dir, filename)).await;
    let _ = fs::remove_file(resume_file_path(target_dir, filename)).await;
    let _ = fs::remove_file(format!("{}.tmp", resume_file_path(target_dir, filename).display())).await;
}

fn paused_summary(resume_state: &Option<ResumeState>) -> (String, u64, Option<u64>) {
    match resume_state {
        Some(st) => (st.filename.clone(), st.bytes_received, st.total_bytes),
        None => (String::new(), 0, None),
    }
}

async fn wait_before_retry(
    id: u64,
    attempt: u32,
    wait_dur: Duration,
    control: &TransferControl,
    on_event: &mut (impl FnMut(ServerToCore) + Send),
) -> bool {
    let wait_secs = wait_dur.as_secs().max(1);
    let retry_at_unix = now_unix_secs().saturating_add(wait_secs);
    on_event(ServerToCore::StateChanged {
        id,
        state: DownloadLifecycleState::WaitingToRetry { retry_at_unix, attempt },
    });
    control.sleep_interruptible(wait_dur).await
}

fn emit_log(on_event: &mut (impl FnMut(ServerToCore) + Send), id: u64, level: DownloadLogLevel, message: String) {
    on_event(ServerToCore::Log {
        id,
        entry: DownloadLogEntry {
            timestamp_unix: now_unix_secs(),
            level,
            message,
        },
    });
}

/// Opens the first response for `url`: HTTP(S) with redirects, cookies and waiting pages, or an FTP file from byte 0.
async fn open_initial(
    options: &EngineOptions,
    method: &str,
    url: &Url,
    headers: &[(String, String)],
    jar: &mut CookieJar,
) -> Result<(Url, ResponseHead, PrefetchedBodyReader, Option<std::net::IpAddr>), EngineError> {
    if is_ftp_url(url) {
        let opened = ftp::open_file(options.connector.as_ref(), &options.ftp, url, 0, options.stall_timeout).await?;
        return Ok((
            url.clone(),
            opened.head,
            PrefetchedBodyReader::from_ftp(opened.reader),
            opened.remote_ip,
        ));
    }
    open_with_cookies_and_waiting_pages(options.connector.as_ref(), method, url, headers, jar).await
}

/// When a site login is set and the server answered 401 with a `Digest` challenge, swaps the `Authorization` header in
/// `headers` for the digest answer and returns the session, so the caller asks again and later requests count on.
fn answer_digest_challenge(
    spec: &DownloadSpec,
    head: &ResponseHead,
    method: &str,
    url: &Url,
    headers: &mut Vec<(String, String)>,
) -> Option<DigestSession> {
    let auth = spec.auth.as_ref().filter(|a| !a.username.is_empty())?;
    if head.status != 401 {
        return None;
    }
    let challenges = head
        .headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("www-authenticate"))
        .map(|(_, v)| v.as_str());
    let mut session = DigestSession::from_challenge(challenges, &auth.username, &auth.password)?;
    let value = session.next_authorization(method, url);
    headers.retain(|(k, _)| !k.eq_ignore_ascii_case("authorization"));
    headers.push(("Authorization".to_string(), value));
    Some(session)
}

fn build_spec_headers(spec: &DownloadSpec) -> Vec<(String, String)> {
    let mut headers = Vec::new();
    if let Some(ua) = spec
        .site_rules
        .as_ref()
        .and_then(|r| r.user_agent_override.as_deref())
        .or(spec.user_agent.as_deref())
        .filter(|s| !s.trim().is_empty())
    {
        headers.push(("User-Agent".to_string(), ua.to_string()));
    }
    if let Some(referrer) = spec.referrer.as_deref().filter(|s| !s.trim().is_empty()) {
        headers.push(("Referer".to_string(), referrer.to_string()));
    }
    if let Some(cookie) = spec.cookie_header.as_deref().filter(|s| !s.trim().is_empty()) {
        headers.push(("Cookie".to_string(), cookie.to_string()));
    }
    if let Some(auth) = spec
        .auth
        .as_ref()
        .filter(|a| !a.username.is_empty() || !a.password.is_empty())
        && spec.url.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("http"))
    {
        // Hugging Face takes its access token as a bearer token, and only its own hosts get it.
        let value = if crate::sites::huggingface::is_token_host(&spec.url) {
            format!("Bearer {}", auth.password)
        } else if auth.username.is_empty() {
            String::new()
        } else {
            basic_authorization(&auth.username, &auth.password)
        };
        if !value.is_empty() {
            headers.push(("Authorization".to_string(), value));
        }
    }
    for (k, v) in &spec.extra_headers {
        headers.push((k.clone(), v.clone()));
    }
    if let Some(rules) = &spec.site_rules {
        for (k, v) in &rules.extra_headers {
            headers.push((k.clone(), v.clone()));
        }
    }
    headers
}

/// The most bytes [`fetch_range`] keeps in memory.
pub const MAX_RANGE_IN_MEMORY: u64 = 64 * 1024 * 1024;

/// Opens a ranged GET for bytes `start..end` of `spec.url` and checks that the server answers with exactly those
/// bytes (`206` and a matching `Content-Range`). With `if_range`, a server whose file changed answers `200`, which is
/// refused.
async fn open_range(
    spec: &DownloadSpec,
    options: &EngineOptions,
    start: u64,
    end: u64,
    if_range: Option<&str>,
) -> Result<(ResponseHead, PrefetchedBodyReader), EngineError> {
    if end <= start {
        return Err(EngineError::protocol("an empty range"));
    }
    let url = Url::parse(&spec.url).map_err(|e| EngineError::protocol(format!("invalid URL `{}`: {e}", spec.url)))?;
    let mut jar = CookieJar::new();
    if let Some(c) = spec.cookie_header.as_deref() {
        jar.seed_cookie_header(&url, c);
    }
    let mut headers = build_spec_headers(spec);
    headers.push(("Range".to_string(), format!("bytes={start}-{}", end - 1)));
    if let Some(v) = if_range.filter(|v| !v.trim().is_empty()) {
        headers.push(("If-Range".to_string(), v.to_string()));
    }
    let (final_url, mut head, mut reader, _) = open_initial(options, "GET", &url, &headers, &mut jar).await?;
    if answer_digest_challenge(spec, &head, "GET", &final_url, &mut headers).is_some() {
        (_, head, reader, _) =
            open_with_cookies_and_waiting_pages(options.connector.as_ref(), "GET", &url, &headers, &mut jar).await?;
    }
    if head.status >= 400 {
        return Err(classify_response(head.status, &head.headers, head.retry_after_secs));
    }
    if head.status != 206 {
        return Err(if if_range.is_some() {
            EngineError::new(
                DownloadErrorKind::FileChanged,
                "the file on the server changed, or the server does not send parts of files",
                false,
            )
        } else {
            EngineError::new(
                DownloadErrorKind::RangeRejected,
                "the server does not send parts of files",
                false,
            )
        });
    }
    match head.content_range {
        Some(cr) if cr.start == start && cr.end + 1 == end => {}
        _ => return Err(EngineError::protocol("the server sent different bytes than asked for")),
    }
    Ok((head, reader))
}

/// Fetches bytes `start..end` of `spec.url` into memory (at most [`MAX_RANGE_IN_MEMORY`]), with the response head.
pub async fn fetch_range(
    spec: &DownloadSpec,
    options: &EngineOptions,
    start: u64,
    end: u64,
    if_range: Option<&str>,
) -> Result<(Vec<u8>, ResponseHead), EngineError> {
    if end.saturating_sub(start) > MAX_RANGE_IN_MEMORY {
        return Err(EngineError::protocol("the range is too large to read into memory"));
    }
    let (head, mut reader) = open_range(spec, options, start, end, if_range).await?;
    let want = (end - start) as usize;
    let mut out = Vec::with_capacity(want);
    let mut buf = vec![0u8; 64 * 1024];
    while out.len() < want {
        let n = reader.read_chunk(&mut buf).await?;
        if n == 0 {
            break;
        }
        let take = n.min(want - out.len());
        out.extend_from_slice(&buf[..take]);
    }
    if out.len() != want {
        return Err(EngineError::new(
            DownloadErrorKind::Other,
            "the server sent fewer bytes than asked for",
            true,
        ));
    }
    Ok((out, head))
}

/// Downloads `ranges` (start, end) of `spec.url` again into the finished file at `path`, writing each at its offset,
/// for a repair after an archive test. `if_range` (the ETag or Last-Modified the file came with) keeps bytes of a
/// changed file out. Returns the bytes written.
pub async fn repair_ranges(
    spec: &DownloadSpec,
    options: &EngineOptions,
    path: &Path,
    ranges: &[(u64, u64)],
    if_range: Option<&str>,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<u64, EngineError> {
    use tokio::io::AsyncSeekExt;
    let len = fs::metadata(path)
        .await
        .map_err(|e| EngineError::new(DownloadErrorKind::Other, format!("cannot open the file: {e}"), false))?
        .len();
    if ranges.iter().any(|&(s, e)| e <= s || e > len) {
        return Err(EngineError::protocol("a range to repair lies outside the file"));
    }
    let mut file = OpenOptions::new()
        .write(true)
        .open(path)
        .await
        .map_err(|e| EngineError::new(DownloadErrorKind::Other, format!("cannot open the file: {e}"), false))?;
    let mut written = 0u64;
    let mut buf = vec![0u8; 256 * 1024];
    for &(start, end) in ranges {
        let (_, mut reader) = open_range(spec, options, start, end, if_range).await?;
        file.seek(std::io::SeekFrom::Start(start))
            .await
            .map_err(|e| EngineError::new(DownloadErrorKind::Other, e.to_string(), false))?;
        let mut left = end - start;
        while left > 0 {
            if cancel.load(Ordering::Relaxed) {
                return Err(EngineError::new(DownloadErrorKind::Cancelled, "cancelled", false));
            }
            let n = reader.read_chunk(&mut buf).await?;
            if n == 0 {
                return Err(EngineError::new(
                    DownloadErrorKind::Other,
                    "the server sent fewer bytes than asked for",
                    true,
                ));
            }
            let take = (n as u64).min(left) as usize;
            file.write_all(&buf[..take])
                .await
                .map_err(|e| EngineError::new(DownloadErrorKind::Other, e.to_string(), false))?;
            left -= take as u64;
            written += take as u64;
        }
    }
    file.flush()
        .await
        .map_err(|e| EngineError::new(DownloadErrorKind::Other, e.to_string(), false))?;
    Ok(written)
}

/// Fetches a page (at most `max_bytes`) with the spec's headers and cookies, following redirects and waiting pages,
/// for folder listings and site pages. Returns the final address, the head and the body as text.
pub async fn fetch_page(
    spec: &DownloadSpec,
    options: &EngineOptions,
    url: &Url,
    max_bytes: usize,
) -> Result<(Url, ResponseHead, String), EngineError> {
    let mut jar = CookieJar::new();
    if let Some(c) = spec.cookie_header.as_deref() {
        jar.seed_cookie_header(url, c);
    }
    let mut headers = build_spec_headers(spec);
    let (mut final_url, mut head, mut reader, _) = open_initial(options, "GET", url, &headers, &mut jar).await?;
    if answer_digest_challenge(spec, &head, "GET", &final_url, &mut headers).is_some() {
        (final_url, head, reader, _) =
            open_with_cookies_and_waiting_pages(options.connector.as_ref(), "GET", url, &headers, &mut jar).await?;
    }
    if head.status >= 400 {
        return Err(classify_response(head.status, &head.headers, head.retry_after_secs));
    }
    let mut body = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = reader.read_chunk(&mut buf).await?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&buf[..n]);
        if body.len() > max_bytes {
            return Err(EngineError::protocol("the page is too large"));
        }
    }
    Ok((final_url, head, String::from_utf8_lossy(&body).into_owned()))
}

/// Posts a form (`application/x-www-form-urlencoded`) to `url` with the spec's headers and cookies, following a
/// redirect as `GET`, and returns the final address, the head and the body as text (at most `max_bytes`).
pub async fn post_form(
    spec: &DownloadSpec,
    options: &EngineOptions,
    url: &Url,
    fields: &[(String, String)],
    max_bytes: usize,
) -> Result<(Url, ResponseHead, String), EngineError> {
    let body = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .finish();
    let mut headers = build_spec_headers(spec);
    headers.retain(|(k, _)| !k.eq_ignore_ascii_case("content-type"));
    headers.push(("Content-Type".into(), "application/x-www-form-urlencoded".into()));
    send_body(spec, options, url, headers, body.into_bytes(), max_bytes).await
}

/// Posts JSON (or an empty body when `json` is `None`) to `url`; see [`post_form`].
pub async fn post_json(
    spec: &DownloadSpec,
    options: &EngineOptions,
    url: &Url,
    json: Option<&serde_json::Value>,
    max_bytes: usize,
) -> Result<(Url, ResponseHead, String), EngineError> {
    let mut headers = build_spec_headers(spec);
    let body = match json {
        Some(v) => {
            headers.push(("Content-Type".into(), "application/json".into()));
            v.to_string().into_bytes()
        }
        None => Vec::new(),
    };
    send_body(spec, options, url, headers, body, max_bytes).await
}

/// One API request (a GET, or a POST with `body` as `(content type, bytes)`), answering the status and the body as
/// text whatever the status: services put their error codes in the bodies of 4xx answers.
pub async fn api_request(
    options: &EngineOptions,
    method: &str,
    url: &Url,
    headers: &[(String, String)],
    body: Option<(&str, Vec<u8>)>,
    max_bytes: usize,
) -> Result<(u16, String), EngineError> {
    let mut jar = CookieJar::new();
    let mut headers = headers.to_vec();
    let (_, head, mut reader, _) = match body {
        None => open_initial(options, method, url, &headers, &mut jar).await?,
        Some((content_type, bytes)) => {
            headers.push(("Content-Type".into(), content_type.to_string()));
            crate::http1::post_once_then_follow(options.connector.as_ref(), url, &headers, &bytes, &mut jar).await?
        }
    };
    let mut out = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = reader.read_chunk(&mut buf).await?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
        if out.len() > max_bytes {
            return Err(EngineError::protocol("the answer is too large"));
        }
    }
    Ok((head.status, String::from_utf8_lossy(&out).into_owned()))
}

async fn send_body(
    spec: &DownloadSpec,
    options: &EngineOptions,
    url: &Url,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    max_bytes: usize,
) -> Result<(Url, ResponseHead, String), EngineError> {
    let mut jar = CookieJar::new();
    if let Some(c) = spec.cookie_header.as_deref() {
        jar.seed_cookie_header(url, c);
    }
    let (final_url, head, mut reader, _) =
        crate::http1::post_once_then_follow(options.connector.as_ref(), url, &headers, &body, &mut jar).await?;
    if head.status >= 400 {
        return Err(classify_response(head.status, &head.headers, head.retry_after_secs));
    }
    let mut out = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = reader.read_chunk(&mut buf).await?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
        if out.len() > max_bytes {
            return Err(EngineError::protocol("the answer is too large"));
        }
    }
    Ok((final_url, head, String::from_utf8_lossy(&out).into_owned()))
}

/// Fetches `url` whole (at most `max_bytes`), or bytes `offset..offset+len` of it, as raw bytes: for stream
/// fragments, keys and playlists.
pub async fn fetch_bytes(
    spec: &DownloadSpec,
    options: &EngineOptions,
    url: &Url,
    range: Option<(u64, u64)>,
    max_bytes: usize,
) -> Result<Vec<u8>, EngineError> {
    if let Some((len, offset)) = range {
        let mut s = spec.clone();
        s.url = url.to_string();
        return fetch_range(&s, options, offset, offset + len, None)
            .await
            .map(|(b, _)| b);
    }
    let mut jar = CookieJar::new();
    if let Some(c) = spec.cookie_header.as_deref() {
        jar.seed_cookie_header(url, c);
    }
    let headers = build_spec_headers(spec);
    let (_, head, mut reader, _) = open_initial(options, "GET", url, &headers, &mut jar).await?;
    if head.status >= 400 {
        return Err(classify_response(head.status, &head.headers, head.retry_after_secs));
    }
    let mut body = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = reader.read_chunk(&mut buf).await?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&buf[..n]);
        if body.len() > max_bytes {
            return Err(EngineError::protocol("the fragment is too large"));
        }
    }
    Ok(body)
}
