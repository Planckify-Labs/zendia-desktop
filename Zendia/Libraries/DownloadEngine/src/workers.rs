// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Multi-connection HTTP/1.1 segment worker pool, positional sparse `.zdl.part` file writer, 64-byte overlap
//! verification, stall watchdog, slow-worker replacement, and dynamic per-host connection cap adaptation.

use crate::auth::DigestSession;
use crate::error::EngineError;
use crate::fault::{
    CookieJar, classify_response, compute_retry_backoff, detect_unexpected_html_page, may_forward_origin_credentials,
};
use crate::http1::{
    Http1Connection, HttpBodyReader, PrefetchedBodyReader, ResponseHead, connect_http1, now_unix_secs,
    select_if_range_validator,
};
use crate::limiter::acquire_hierarchical;
use crate::planner::{SegmentPlanner, WorkAssignment};
use crate::preflight::check_disk_preflight;
use crate::resume::{RESUME_STATE_VERSION, ResumeState, save_resume_state_sync};
use crate::transfer::{EngineOptions, TransferControl};
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::path::Path;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Notify;
use url::Url;
use zendia_download_protocol::{
    DownloadAuthSpec, DownloadErrorKind, DownloadLogEntry, DownloadLogLevel, DownloadSpec, ServerToCore,
};

const MAX_REUSE_DRAIN_BYTES: u64 = 64 * 1024;
const WORKER_BUF_BYTES: usize = 64 * 1024;

/// Thread-safe handle to `<name>.zdl.part` supporting lock-free positional `pwrite`/`pread` (`write_at`/`read_at`).
#[derive(Clone)]
pub struct SparsePartFile {
    file: Arc<File>,
}

impl SparsePartFile {
    /// Opens or creates `<name>.zdl.part` and sets its logical sparse length to `total_bytes` when known.
    pub fn open(path: &Path, total_bytes: Option<u64>, truncate_existing: bool) -> Result<Self, EngineError> {
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(truncate_existing)
            .open(path)
            .map_err(|e| EngineError::io("opening sparse .zdl.part file", &e))?;

        if let Some(total) = total_bytes {
            let cur_len = file.metadata().map(|m| m.len()).unwrap_or(0);
            if truncate_existing || cur_len != total {
                file.set_len(total)
                    .map_err(|e| EngineError::io("pre-allocating sparse .zdl.part file", &e))?;
            }
        }

        Ok(Self { file: Arc::new(file) })
    }

    pub fn write_all_at(&self, mut buf: &[u8], mut offset: u64) -> Result<(), EngineError> {
        while !buf.is_empty() {
            let n = positional_write(&self.file, buf, offset)
                .map_err(|e| EngineError::io("positional write into .zdl.part", &e))?;
            if n == 0 {
                return Err(EngineError::new(
                    DownloadErrorKind::DiskFull,
                    "positional write into .zdl.part wrote 0 bytes",
                    false,
                ));
            }
            buf = &buf[n..];
            offset += n as u64;
        }
        Ok(())
    }

    pub fn read_exact_at(&self, mut buf: &mut [u8], mut offset: u64) -> Result<(), EngineError> {
        while !buf.is_empty() {
            let n = positional_read(&self.file, buf, offset)
                .map_err(|e| EngineError::io("positional read from .zdl.part for overlap check", &e))?;
            if n == 0 {
                return Err(EngineError::protocol(
                    "unexpected EOF in .zdl.part while verifying overlap bytes",
                ));
            }
            buf = &mut buf[n..];
            offset += n as u64;
        }
        Ok(())
    }

    pub fn sync_data(&self) -> Result<(), EngineError> {
        self.file
            .sync_data()
            .map_err(|e| EngineError::io("syncing .zdl.part data", &e))
    }

    pub fn sync_all(&self) -> Result<(), EngineError> {
        self.file
            .sync_all()
            .map_err(|e| EngineError::io("syncing completed .zdl.part", &e))
    }

    pub fn len(&self) -> Result<u64, EngineError> {
        self.file
            .metadata()
            .map(|m| m.len())
            .map_err(|e| EngineError::io("checking .zdl.part length", &e))
    }

    pub fn is_empty(&self) -> Result<bool, EngineError> {
        self.len().map(|n| n == 0)
    }
}

#[cfg(unix)]
fn positional_write(file: &File, buf: &[u8], offset: u64) -> std::io::Result<usize> {
    use std::os::unix::fs::FileExt;
    file.write_at(buf, offset)
}

#[cfg(unix)]
fn positional_read(file: &File, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
    use std::os::unix::fs::FileExt;
    file.read_at(buf, offset)
}

#[cfg(windows)]
fn positional_write(file: &File, buf: &[u8], offset: u64) -> std::io::Result<usize> {
    use std::os::windows::fs::FileExt;
    file.seek_write(buf, offset)
}

#[cfg(windows)]
fn positional_read(file: &File, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
    use std::os::windows::fs::FileExt;
    file.seek_read(buf, offset)
}

struct WorkerNetWindow {
    segment_id: u32,
    started_at: Instant,
    bytes: u64,
    net_secs: f64,
    abort_slow: bool,
    abort_notify: Arc<Notify>,
}

struct SharedCoordinator {
    planner: SegmentPlanner,
    cookie_jar: CookieJar,
    etag: Option<String>,
    last_modified: Option<String>,
    mime_type: Option<String>,
    server_ip: Option<String>,
    net_windows: HashMap<u32, WorkerNetWindow>,
    recent_peer_bps: std::collections::VecDeque<(u32, f64)>,
    fatal_error: Option<EngineError>,
    pending_logs: Vec<DownloadLogEntry>,
    /// The site login, for answering a `Digest` challenge a segment request meets (a resumed download, a new nonce).
    login: Option<DownloadAuthSpec>,
    /// The Digest session in use; every segment request takes the next request count from it.
    digest: Option<DigestSession>,
}

impl SharedCoordinator {
    fn push_log(&mut self, level: DownloadLogLevel, message: impl Into<String>) {
        self.pending_logs.push(DownloadLogEntry {
            timestamp_unix: now_unix_secs(),
            level,
            message: message.into(),
        });
    }

    fn build_resume_state(&self, spec: &DownloadSpec, final_url: &Url, filename: &str) -> ResumeState {
        ResumeState {
            version: RESUME_STATE_VERSION,
            url: spec.url.clone(),
            final_url: final_url.to_string(),
            filename: filename.to_string(),
            total_bytes: Some(self.planner.total_bytes()),
            bytes_received: self.planner.total_received(),
            accepts_ranges: true,
            is_endless: false,
            etag: self.etag.clone(),
            last_modified: self.last_modified.clone(),
            mime_type: self.mime_type.clone(),
            server_ip: self.server_ip.clone(),
            segments: self.planner.snapshots(),
            present_ranges: self.planner.present_ranges().to_vec(),
            cookies: if spec.is_private {
                Vec::new()
            } else {
                self.cookie_jar.cookies().to_vec()
            },
            updated_at_unix: now_unix_secs(),
        }
    }
}

struct OpenConnTracker {
    counter: Arc<AtomicU32>,
    counted: bool,
}

impl OpenConnTracker {
    fn new(counter: Arc<AtomicU32>) -> Self {
        Self {
            counter,
            counted: false,
        }
    }

    fn mark_open(&mut self) {
        if !self.counted {
            self.counter.fetch_add(1, Ordering::SeqCst);
            self.counted = true;
        }
    }

    fn mark_closed(&mut self) {
        if self.counted {
            self.counter.fetch_sub(1, Ordering::SeqCst);
            self.counted = false;
        }
    }
}

impl Drop for OpenConnTracker {
    fn drop(&mut self) {
        self.mark_closed();
    }
}

/// Outcome of running the multi-connection segmented coordinator.
pub enum SegmentedRunResult {
    Completed {
        total_bytes: u64,
        last_modified: Option<String>,
        reused_connections: u64,
    },
    Paused {
        bytes_received: u64,
        total_bytes: u64,
    },
    Cancelled,
}

#[allow(clippy::too_many_arguments)]
pub async fn run_segmented_download(
    id: u64,
    spec: &DownloadSpec,
    initial_url: &Url,
    final_url: &Url,
    filename: &str,
    total_bytes: u64,
    part_path: &Path,
    resume_path: &Path,
    target_dir: &Path,
    initial_probe_reader: Option<PrefetchedBodyReader>,
    initial_etag: Option<String>,
    initial_last_modified: Option<String>,
    initial_mime_type: Option<String>,
    initial_server_ip: Option<String>,
    cookie_jar: CookieJar,
    existing_resume: Option<&ResumeState>,
    base_headers: Vec<(String, String)>,
    digest: Option<DigestSession>,
    control: &Arc<TransferControl>,
    options: &EngineOptions,
    on_event: &mut (impl FnMut(ServerToCore) + Send),
) -> Result<SegmentedRunResult, EngineError> {
    let host_str = final_url.host_str().unwrap_or_default().to_string();
    let initial_requested = control
        .requested_connections_override()
        .unwrap_or_else(|| effective_spec_connections(spec));
    let initial_host_cap = options.host_limits.learned_limit(&host_str).unwrap_or(128);

    let truncate_part = existing_resume.is_none();
    let part_file = SparsePartFile::open(part_path, Some(total_bytes), truncate_part)?;

    let mut planner = if let Some(prev) = existing_resume {
        SegmentPlanner::from_snapshots(
            total_bytes,
            initial_requested,
            initial_host_cap,
            options.min_split_size,
            &prev.segments,
            &prev.present_ranges,
        )
        .unwrap_or_else(|| {
            SegmentPlanner::new(total_bytes, initial_requested, initial_host_cap, options.min_split_size)
        })
    } else {
        SegmentPlanner::new(total_bytes, initial_requested, initial_host_cap, options.min_split_size)
    };

    // Pre-claim initial segments before spawning workers so Workers 1..K immediately issue bounded Range requests!
    let target_workers = planner.effective_connection_limit();
    let mut preclaimed: HashMap<u32, WorkAssignment> = HashMap::new();
    for wid in 0..target_workers {
        if let Some(job) = planner.claim_work(wid) {
            preclaimed.insert(wid, job);
        }
    }

    let coord = Arc::new(Mutex::new(SharedCoordinator {
        planner,
        cookie_jar,
        etag: initial_etag,
        last_modified: initial_last_modified,
        mime_type: initial_mime_type,
        server_ip: initial_server_ip,
        net_windows: HashMap::new(),
        recent_peer_bps: std::collections::VecDeque::with_capacity(16),
        fatal_error: None,
        pending_logs: Vec::new(),
        login: spec.auth.clone().filter(|a| !a.username.is_empty()),
        digest,
    }));

    // Persist initial `.zdl.json` immediately before transferring bytes.
    {
        let mut st = coord
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .build_resume_state(spec, final_url, filename);
        for seg in &mut st.segments {
            seg.active = false;
            seg.worker_id = None;
        }
        save_resume_state_sync(resume_path, &st)?;
    }

    let work_notify = Arc::new(Notify::new());
    let done_notify = Arc::new(Notify::new());
    let working_conns = Arc::new(AtomicU32::new(0));
    let reused_conns = Arc::new(AtomicU64::new(0));

    let mut probe_reader_slot = initial_probe_reader;
    let mut join_set = tokio::task::JoinSet::new();
    let mut spawned_worker_ids: std::collections::HashSet<u32> = std::collections::HashSet::new();

    for wid in 0..target_workers {
        let first_job = preclaimed.remove(&wid);
        let first_reader = if wid == 0 { probe_reader_slot.take() } else { None };
        if first_job.is_none() && first_reader.is_none() && wid > 0 {
            continue;
        }
        spawned_worker_ids.insert(wid);
        join_set.spawn(run_worker_task(
            wid,
            first_job,
            first_reader,
            initial_url.clone(),
            final_url.clone(),
            host_str.clone(),
            spec.filename_hint(),
            base_headers.clone(),
            part_file.clone(),
            Arc::clone(&coord),
            Arc::clone(control),
            options.clone(),
            Arc::clone(&work_notify),
            Arc::clone(&done_notify),
            Arc::clone(&working_conns),
            Arc::clone(&reused_conns),
        ));
    }

    let session_started = Instant::now();
    let initial_bytes = coord.lock().unwrap_or_else(|e| e.into_inner()).planner.total_received();
    let mut prev_speed_sample = (Instant::now(), initial_bytes);
    let mut smoothed_speed: Option<u64> = None;
    let mut last_progress_emit = Instant::now()
        .checked_sub(options.progress_interval)
        .unwrap_or_else(Instant::now);
    let mut last_checkpoint_save = Instant::now();
    let mut last_disk_check = Instant::now();

    let tick_period = options
        .progress_interval
        .min(Duration::from_millis(100))
        .max(Duration::from_millis(25));

    loop {
        // Drain any pending log entries to UI.
        {
            let logs = {
                let mut g = coord.lock().unwrap_or_else(|e| e.into_inner());
                std::mem::take(&mut g.pending_logs)
            };
            for entry in logs {
                on_event(ServerToCore::Log { id, entry });
            }
        }

        // Check cancellation / pause / completion / fatal error.
        if control.is_cancelled() {
            join_set.abort_all();
            while join_set.join_next().await.is_some() {}
            return Ok(SegmentedRunResult::Cancelled);
        }

        if control.is_paused() {
            work_notify.notify_waiters();
            while join_set.join_next().await.is_some() {}
            let mut st = {
                let mut g = coord.lock().unwrap_or_else(|e| e.into_inner());
                g.planner.release_all_workers();
                g.build_resume_state(spec, final_url, filename)
            };
            for seg in &mut st.segments {
                seg.active = false;
                seg.worker_id = None;
            }
            let _ = part_file.sync_data();
            save_resume_state_sync(resume_path, &st)?;
            return Ok(SegmentedRunResult::Paused {
                bytes_received: st.bytes_received,
                total_bytes,
            });
        }

        // Apply dynamic `UpdateOptions { max_connections }` if changed while running!
        if let Some(new_req) = control.requested_connections_override() {
            let need_more_up_to = {
                let mut g = coord.lock().unwrap_or_else(|e| e.into_inner());
                if g.planner.requested_connections() != new_req {
                    g.planner.set_requested_connections(new_req);
                    g.push_log(
                        DownloadLogLevel::Info,
                        format!("Adjusted target connections to {new_req}"),
                    );
                }
                g.planner.effective_connection_limit()
            };
            for wid in 0..need_more_up_to {
                if !spawned_worker_ids.contains(&wid) {
                    spawned_worker_ids.insert(wid);
                    join_set.spawn(run_worker_task(
                        wid,
                        None,
                        None,
                        initial_url.clone(),
                        final_url.clone(),
                        host_str.clone(),
                        spec.filename_hint(),
                        base_headers.clone(),
                        part_file.clone(),
                        Arc::clone(&coord),
                        Arc::clone(control),
                        options.clone(),
                        Arc::clone(&work_notify),
                        Arc::clone(&done_notify),
                        Arc::clone(&working_conns),
                        Arc::clone(&reused_conns),
                    ));
                }
            }
            work_notify.notify_waiters();
        }

        let (is_done, maybe_fatal) = {
            let g = coord.lock().unwrap_or_else(|e| e.into_inner());
            (g.planner.is_complete(), g.fatal_error.clone())
        };

        if let Some(err) = maybe_fatal {
            join_set.abort_all();
            while join_set.join_next().await.is_some() {}
            save_checkpoint(&coord, &part_file, spec, final_url, filename, resume_path);
            return Err(err);
        }

        if is_done {
            work_notify.notify_waiters();
            while join_set.join_next().await.is_some() {}
            part_file.sync_all()?;
            let actual_len = part_file.len()?;
            if actual_len != total_bytes {
                return Err(EngineError::network(format!(
                    "part file length mismatch after completion: expected {total_bytes}, got {actual_len}"
                )));
            }
            let lm = coord.lock().unwrap_or_else(|e| e.into_inner()).last_modified.clone();
            return Ok(SegmentedRunResult::Completed {
                total_bytes,
                last_modified: lm,
                reused_connections: reused_conns.load(Ordering::SeqCst),
            });
        }

        // Reap any finished worker tasks; if work still remains and active workers < effective_limit, respawn!
        while let Some(joined) = join_set.try_join_next() {
            if let Ok((finished_wid, maybe_err)) = joined {
                spawned_worker_ids.remove(&finished_wid);
                if let Some(err) = maybe_err {
                    let mut g = coord.lock().unwrap_or_else(|e| e.into_inner());
                    if g.fatal_error.is_none() {
                        g.fatal_error = Some(err);
                    }
                }
            }
        }

        {
            let (need_workers, eff_limit, has_fatal) = {
                let g = coord.lock().unwrap_or_else(|e| e.into_inner());
                let need =
                    !g.planner.is_complete() && (spawned_worker_ids.is_empty() || g.planner.has_unclaimed_work());
                (need, g.planner.effective_connection_limit(), g.fatal_error.is_some())
            };
            if need_workers && !has_fatal && (spawned_worker_ids.len() as u32) < eff_limit {
                for wid in 0..eff_limit {
                    if spawned_worker_ids.contains(&wid) {
                        continue;
                    }
                    spawned_worker_ids.insert(wid);
                    join_set.spawn(run_worker_task(
                        wid,
                        None,
                        None,
                        initial_url.clone(),
                        final_url.clone(),
                        host_str.clone(),
                        spec.filename_hint(),
                        base_headers.clone(),
                        part_file.clone(),
                        Arc::clone(&coord),
                        Arc::clone(control),
                        options.clone(),
                        Arc::clone(&work_notify),
                        Arc::clone(&done_notify),
                        Arc::clone(&working_conns),
                        Arc::clone(&reused_conns),
                    ));
                }
            }
        }

        // Slow-worker detection (excluding limiter sleep and disk write time!).
        evaluate_slow_workers(&coord, options);

        let now = Instant::now();

        // Periodic disk space check while transferring.
        if now.duration_since(last_disk_check) >= Duration::from_secs(1) {
            last_disk_check = now;
            let remaining =
                total_bytes.saturating_sub(coord.lock().unwrap_or_else(|e| e.into_inner()).planner.total_received());
            if let Err(disk_err) =
                check_disk_preflight(options.disk_space.as_ref(), target_dir, remaining, Some(total_bytes))
            {
                join_set.abort_all();
                while join_set.join_next().await.is_some() {}
                save_checkpoint(&coord, &part_file, spec, final_url, filename, resume_path);
                return Err(disk_err);
            }
        }

        // Periodic atomic `.zdl.json` checkpoint.
        if now.duration_since(last_checkpoint_save) >= options.resume_save_interval {
            last_checkpoint_save = now;
            save_checkpoint(&coord, &part_file, spec, final_url, filename, resume_path);
        }

        // Throttled `ServerToCore::Progress` emission.
        if now.duration_since(last_progress_emit) >= options.progress_interval {
            let (bytes_received, active_conns, segments, host_cap) = {
                let g = coord.lock().unwrap_or_else(|e| e.into_inner());
                let cap = options.host_limits.learned_limit(&host_str);
                (
                    g.planner.total_received(),
                    g.planner.active_worker_count(),
                    g.planner.snapshots(),
                    cap,
                )
            };

            let dt = now.duration_since(prev_speed_sample.0).as_secs_f64();
            if dt >= 0.12 {
                let db = bytes_received.saturating_sub(prev_speed_sample.1);
                let inst_bps = (db as f64 / dt) as u64;
                smoothed_speed = Some(match smoothed_speed {
                    Some(prev) if inst_bps > 0 => ((prev as f64 * 0.45) + (inst_bps as f64 * 0.55)) as u64,
                    _ => inst_bps,
                });
                prev_speed_sample = (now, bytes_received);
            }

            let session_elapsed = now.duration_since(session_started).as_secs_f64();
            let session_bytes = bytes_received.saturating_sub(initial_bytes);
            let avg_speed = if session_elapsed >= 0.05 && session_bytes > 0 {
                Some((session_bytes as f64 / session_elapsed) as u64)
            } else {
                smoothed_speed
            };
            let current_speed = smoothed_speed.filter(|&s| s > 0).or(avg_speed);
            let eta_secs = match current_speed {
                Some(sp) if sp > 0 && bytes_received < total_bytes => Some((total_bytes - bytes_received).div_ceil(sp)),
                _ => None,
            };

            on_event(ServerToCore::Progress {
                id,
                bytes_received,
                total_bytes: Some(total_bytes),
                speed_bytes_per_sec: current_speed,
                average_speed_bytes_per_sec: avg_speed,
                eta_secs,
                active_connections: active_conns,
                segments,
                is_endless: false,
                host_connection_limit: host_cap,
            });
            last_progress_emit = now;
        }

        tokio::select! {
            _ = tokio::time::sleep(tick_period) => {}
            _ = done_notify.notified() => {}
            _ = control.notified() => {}
        }
    }
}

fn evaluate_slow_workers(coord: &Mutex<SharedCoordinator>, options: &EngineOptions) {
    let min_sample_secs = (options.slow_worker_window.as_secs_f64() * 0.75).max(0.05);
    let max_window_secs = options.slow_worker_window.as_secs_f64().max(0.1);
    let now = Instant::now();
    let mut guard = coord.lock().unwrap_or_else(|e| e.into_inner());
    if guard.planner.effective_connection_limit() <= 1 {
        return;
    }

    // Active candidates include both workers with `net_secs >= min_sample_secs` AND workers whose wall elapsed since
    // segment start exceeds `options.slow_worker_window` while trickling very slowly between chunks.
    let active_candidates: Vec<(u32, u32, f64)> = guard
        .net_windows
        .iter()
        .filter_map(|(&wid, w)| {
            if w.abort_slow {
                return None;
            }
            let wall_secs = now.duration_since(w.started_at).as_secs_f64();
            if w.net_secs >= min_sample_secs {
                Some((wid, w.segment_id, w.bytes as f64 / w.net_secs))
            } else if wall_secs >= max_window_secs {
                Some((wid, w.segment_id, w.bytes as f64 / wall_secs.max(1e-3)))
            } else {
                None
            }
        })
        .collect();

    // Build reference peer speeds combining live active workers + recently completed peer segments on other workers.
    let mut peer_pool: Vec<(u32, f64)> = active_candidates.iter().map(|&(wid, _, bps)| (wid, bps)).collect();
    for &(peer_wid, peer_bps) in &guard.recent_peer_bps {
        if !peer_pool.iter().any(|(w, _)| *w == peer_wid) {
            peer_pool.push((peer_wid, peer_bps));
        }
    }

    if peer_pool.len() >= 2 && !active_candidates.is_empty() {
        let mut speeds: Vec<f64> = peer_pool.iter().map(|&(_, bps)| bps).collect();
        speeds.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let mid = speeds.len() / 2;
        let median_bps = if speeds.len() % 2 == 1 {
            speeds[mid]
        } else {
            0.5 * (speeds[mid - 1] + speeds[mid])
        };

        if median_bps > 1024.0 {
            let mut slow_victims = Vec::new();
            for (wid, seg_id, bps) in &active_candidates {
                let rem = guard.planner.segment_remaining(*seg_id);
                // Replace if `< 25%` of peer median and still has work left (either splittable OR holding up final completion).
                let other_workers_idle = (guard.net_windows.len() as u32) < guard.planner.effective_connection_limit();
                if *bps < median_bps * 0.25 && (rem >= options.min_split_size || (other_workers_idle && rem > 4096)) {
                    slow_victims.push((*wid, *bps as u64, median_bps as u64));
                }
            }
            for (wid, slow_bps, med_bps) in slow_victims {
                if let Some(entry) = guard.net_windows.get_mut(&wid) {
                    entry.abort_slow = true;
                    entry.abort_notify.notify_waiters();
                }
                guard.push_log(
                    DownloadLogLevel::Warning,
                    format!(
                        "Replacing slow connection #{wid} ({} B/s < 25% of peer median {} B/s)",
                        slow_bps, med_bps
                    ),
                );
            }
        }
    }

    // Decay windows exceeding `slow_worker_window` so throughput reflects recent network speed.
    for w in guard.net_windows.values_mut() {
        if w.net_secs > max_window_secs {
            w.bytes /= 2;
            w.net_secs *= 0.5;
        }
    }
}

fn save_checkpoint(
    coord: &Mutex<SharedCoordinator>,
    part_file: &SparsePartFile,
    spec: &DownloadSpec,
    final_url: &Url,
    filename: &str,
    resume_path: &Path,
) {
    let _ = part_file.sync_data();
    let st = coord
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .build_resume_state(spec, final_url, filename);
    let _ = save_resume_state_sync(resume_path, &st);
}

#[allow(clippy::too_many_arguments)]
async fn run_worker_task(
    wid: u32,
    mut next_job: Option<WorkAssignment>,
    mut inherited_reader: Option<PrefetchedBodyReader>,
    initial_url: Url,
    final_url: Url,
    host_str: String,
    explicit_filename: Option<String>,
    base_headers: Vec<(String, String)>,
    part_file: SparsePartFile,
    coord: Arc<Mutex<SharedCoordinator>>,
    control: Arc<TransferControl>,
    options: EngineOptions,
    work_notify: Arc<Notify>,
    done_notify: Arc<Notify>,
    working_conns: Arc<AtomicU32>,
    reused_conns: Arc<AtomicU64>,
) -> (u32, Option<EngineError>) {
    let mut persistent_conn: Option<Http1Connection> = None;
    let mut conn_tracker = OpenConnTracker::new(Arc::clone(&working_conns));
    if inherited_reader.is_some() {
        conn_tracker.mark_open();
    }
    let mut retry_attempt: u32 = 0;
    let abort_notify = Arc::new(Notify::new());
    let mut buf = vec![0u8; WORKER_BUF_BYTES];

    loop {
        if control.is_cancelled() || control.is_paused() {
            release_worker_state(&coord, wid);
            return (wid, None);
        }

        // Check if requested_connections or host_limit dropped below our worker slot.
        {
            let g = coord.lock().unwrap_or_else(|e| e.into_inner());
            if g.fatal_error.is_some() || g.planner.is_complete() {
                drop(g);
                release_worker_state(&coord, wid);
                done_notify.notify_waiters();
                return (wid, None);
            }
            if next_job.is_none() && wid >= g.planner.effective_connection_limit() {
                return (wid, None);
            }
        }

        let job = match next_job.take() {
            Some(j) => j,
            None => {
                let claimed = {
                    let mut g = coord.lock().unwrap_or_else(|e| e.into_inner());
                    if wid >= g.planner.effective_connection_limit() {
                        None
                    } else {
                        let c = g.planner.claim_work(wid);
                        if let Some(ref assigned) = c
                            && let Some((parent_id, split_at)) = assigned.split_from
                        {
                            g.push_log(
                                DownloadLogLevel::Info,
                                format!("Connection #{wid} split segment #{parent_id} at byte {split_at}"),
                            );
                        }
                        c
                    }
                };
                match claimed {
                    Some(j) => j,
                    None => {
                        let (complete, limit) = {
                            let g = coord.lock().unwrap_or_else(|e| e.into_inner());
                            (g.planner.is_complete(), g.planner.effective_connection_limit())
                        };
                        if complete {
                            done_notify.notify_waiters();
                            return (wid, None);
                        }
                        if wid >= limit {
                            return (wid, None);
                        }
                        // Wait briefly in case an active slow/stalled worker releases a segment we can help finish.
                        tokio::select! {
                            _ = work_notify.notified() => continue,
                            _ = control.notified() => continue,
                            _ = tokio::time::sleep(Duration::from_millis(120)) => {
                                let done_now = coord.lock().unwrap_or_else(|e| e.into_inner()).planner.is_complete();
                                if done_now {
                                    done_notify.notify_waiters();
                                    return (wid, None);
                                }
                                continue;
                            }
                        }
                    }
                }
            }
        };

        // Execute `job` (`[job.write_start, job.end)` with `job.overlap_bytes` prefix check).
        let reader_res: Result<(PrefetchedBodyReader, bool), EngineError> =
            if let Some(probe_reader) = inherited_reader.take() {
                if job.write_start == 0 && job.overlap_bytes == 0 {
                    Ok((probe_reader, false))
                } else {
                    open_segment_request(
                        &mut persistent_conn,
                        &job,
                        &initial_url,
                        &final_url,
                        explicit_filename.as_deref(),
                        &base_headers,
                        &coord,
                        &options,
                    )
                    .await
                }
            } else {
                open_segment_request(
                    &mut persistent_conn,
                    &job,
                    &initial_url,
                    &final_url,
                    explicit_filename.as_deref(),
                    &base_headers,
                    &coord,
                    &options,
                )
                .await
            };

        let (mut reader, was_reused) = match reader_res {
            Ok(pair) => {
                if pair.1 {
                    reused_conns.fetch_add(1, Ordering::SeqCst);
                }
                retry_attempt = 0;
                pair
            }
            Err(err) => {
                persistent_conn = None;
                conn_tracker.mark_closed();
                // Check if this was an extra connection rejected by the server (`429`/`503`/refused/reset) while
                // at least 1 sibling connection is actively working!
                if err.is_extra_connection_refusal() {
                    // Brief yield so sibling connections in the same startup wave register in `working_conns`.
                    tokio::time::sleep(Duration::from_millis(12)).await;
                    let working = working_conns.load(Ordering::SeqCst);
                    if working >= 1 {
                        if let Some(new_cap) = options.host_limits.observe_extra_connection_refused(&host_str, working)
                        {
                            let mut g = coord.lock().unwrap_or_else(|e| e.into_inner());
                            g.planner.set_host_limit(new_cap);
                            g.push_log(
                                DownloadLogLevel::Warning,
                                format!("Host `{host_str}` limited concurrent connections to {new_cap}"),
                            );
                        } else {
                            let mut g = coord.lock().unwrap_or_else(|e| e.into_inner());
                            g.planner.set_host_limit(working);
                        }
                        release_worker_state(&coord, wid);
                        work_notify.notify_waiters();
                        return (wid, None);
                    }
                }

                release_worker_state(&coord, wid);
                work_notify.notify_waiters();

                if !err.retryable || retry_attempt >= options.max_auto_retries {
                    return (wid, Some(err));
                }

                retry_attempt += 1;
                let backoff = compute_retry_backoff(
                    retry_attempt,
                    err.retry_after_secs,
                    options.base_retry_backoff,
                    options.max_retry_backoff,
                );
                {
                    let mut g = coord.lock().unwrap_or_else(|e| e.into_inner());
                    g.push_log(
                        DownloadLogLevel::Warning,
                        format!(
                            "Connection #{wid} error ({}); retrying in {:.1}s (attempt {retry_attempt})",
                            err.message,
                            backoff.as_secs_f64()
                        ),
                    );
                }
                if !control.sleep_interruptible(backoff).await {
                    return (wid, None);
                }
                continue;
            }
        };

        let _unused_reused = was_reused;
        conn_tracker.mark_open();

        // Perform 64-byte overlap verification before writing a single new byte!
        if job.overlap_bytes > 0 {
            let ov_len = job.overlap_bytes as usize;
            let mut network_overlap = vec![0u8; ov_len];
            let ov_read = tokio::select! {
                res = tokio::time::timeout(options.stall_timeout, reader.read_exact(&mut network_overlap)) => {
                    match res {
                        Ok(inner) => inner,
                        Err(_) => Err(EngineError::timeout("connection stalled reading overlap bytes")),
                    }
                }
                _ = control.notified() => {
                    release_worker_state(&coord, wid);
                    return (wid, None);
                }
            };

            if let Err(err) = ov_read {
                persistent_conn = None;
                conn_tracker.mark_closed();
                release_worker_state(&coord, wid);
                work_notify.notify_waiters();
                if err.retryable && retry_attempt < options.max_auto_retries {
                    retry_attempt += 1;
                    let backoff = compute_retry_backoff(
                        retry_attempt,
                        err.retry_after_secs,
                        options.base_retry_backoff,
                        options.max_retry_backoff,
                    );
                    if !control.sleep_interruptible(backoff).await {
                        return (wid, None);
                    }
                    continue;
                }
                return (wid, Some(err));
            }

            let mut disk_overlap = vec![0u8; ov_len];
            if let Err(err) = part_file.read_exact_at(&mut disk_overlap, job.write_start - job.overlap_bytes) {
                release_worker_state(&coord, wid);
                return (wid, Some(err));
            }
            if network_overlap != disk_overlap {
                release_worker_state(&coord, wid);
                return (
                    wid,
                    Some(EngineError::file_changed(
                        "Remote file content changed (64-byte overlap verification mismatch)",
                    )),
                );
            }
        }

        // Register throughput tracking window for this segment.
        {
            let mut g = coord.lock().unwrap_or_else(|e| e.into_inner());
            g.net_windows.insert(
                wid,
                WorkerNetWindow {
                    segment_id: job.segment_id,
                    started_at: Instant::now(),
                    bytes: 0,
                    net_secs: 0.0,
                    abort_slow: false,
                    abort_notify: Arc::clone(&abort_notify),
                },
            );
        }

        let mut cursor = job.write_start;
        let mut segment_finished_cleanly = false;
        let mut aborted_slow = false;
        let mut stream_err: Option<EngineError> = None;

        loop {
            if control.is_cancelled() || control.is_paused() {
                break;
            }

            let (seg_end, slow_flagged, fatal) = {
                let g = coord.lock().unwrap_or_else(|e| e.into_inner());
                let end = g.planner.segment_end(job.segment_id).unwrap_or(cursor);
                let slow = g.net_windows.get(&wid).is_some_and(|w| w.abort_slow);
                (end, slow, g.fatal_error.is_some())
            };
            if fatal {
                break;
            }
            if slow_flagged {
                aborted_slow = true;
                break;
            }
            if cursor >= seg_end {
                segment_finished_cleanly = true;
                break;
            }

            let max_want = ((seg_end - cursor).min(buf.len() as u64)) as usize;
            let net_started = Instant::now();
            let read_outcome = tokio::select! {
                res = tokio::time::timeout(options.stall_timeout, reader.read_chunk(&mut buf[..max_want])) => Some(res),
                _ = abort_notify.notified() => {
                    aborted_slow = true;
                    None
                }
                _ = control.notified() => None,
            };

            let Some(timed_res) = read_outcome else {
                break;
            };
            let net_dt = net_started.elapsed().as_secs_f64();

            let n = match timed_res {
                Ok(Ok(0)) => {
                    // Check if our segment actually finished (another worker may have split our end right to `cursor`).
                    let cur_end = coord
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .planner
                        .segment_end(job.segment_id)
                        .unwrap_or(cursor);
                    if cursor >= cur_end {
                        segment_finished_cleanly = true;
                    } else {
                        stream_err = Some(EngineError::network(format!(
                            "connection #{wid} closed early at byte {cursor} before {cur_end}"
                        )));
                    }
                    break;
                }
                Ok(Ok(n)) => n,
                Ok(Err(err)) => {
                    stream_err = Some(err);
                    break;
                }
                Err(_) => {
                    stream_err = Some(EngineError::timeout(format!(
                        "connection #{wid} stalled for {:?}",
                        options.stall_timeout
                    )));
                    break;
                }
            };

            // Re-check dynamic `seg_end` after network read so we never write past a concurrent midpoint split!
            let current_end = coord
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .planner
                .segment_end(job.segment_id)
                .unwrap_or(cursor);
            let to_commit = ((current_end.saturating_sub(cursor)).min(n as u64)) as usize;

            if to_commit > 0 {
                // Token-bucket rate limiting (excluded from `net_dt` so slow-worker detection never trips on limiters!).
                let _limiter_wait = acquire_hierarchical(
                    options.download_limiter.as_deref(),
                    options.global_limiter.as_deref(),
                    to_commit,
                )
                .await;

                if control.is_cancelled() || control.is_paused() {
                    break;
                }

                // Positional write into `.zdl.part` (also excluded from `net_dt`).
                if let Err(w_err) = part_file.write_all_at(&buf[..to_commit], cursor) {
                    stream_err = Some(w_err);
                    break;
                }

                let (accepted, seg_done) = {
                    let mut g = coord.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(win) = g.net_windows.get_mut(&wid) {
                        win.bytes += to_commit as u64;
                        win.net_secs += net_dt.max(1e-6);
                    }
                    g.planner.record_progress(job.segment_id, wid, to_commit as u64)
                };
                cursor += accepted;
                if seg_done {
                    segment_finished_cleanly = true;
                    break;
                }
            } else {
                segment_finished_cleanly = true;
                break;
            }
        }

        {
            let mut g = coord.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(win) = g.net_windows.remove(&wid)
                && segment_finished_cleanly
                && win.bytes > 0
            {
                let bps = win.bytes as f64 / win.net_secs.max(1e-4);
                if g.recent_peer_bps.len() >= 16 {
                    g.recent_peer_bps.pop_front();
                }
                g.recent_peer_bps.push_back((wid, bps));
            }
            if !segment_finished_cleanly {
                g.planner.release_worker(wid);
            }
        }

        if segment_finished_cleanly {
            persistent_conn = reader.drain_and_into_reusable(MAX_REUSE_DRAIN_BYTES).await;
            if persistent_conn.is_none() {
                conn_tracker.mark_closed();
            }
            let all_done = coord.lock().unwrap_or_else(|e| e.into_inner()).planner.is_complete();
            if all_done {
                done_notify.notify_waiters();
                return (wid, None);
            }
            work_notify.notify_waiters();
            continue;
        }

        persistent_conn = None;
        conn_tracker.mark_closed();
        work_notify.notify_waiters();

        if aborted_slow {
            // Brief pause so fast peers split/claim our released tail first before we open a fresh TCP socket.
            if !control.sleep_interruptible(Duration::from_millis(60)).await {
                return (wid, None);
            }
            continue;
        }

        if let Some(err) = stream_err {
            if !err.retryable || retry_attempt >= options.max_auto_retries {
                return (wid, Some(err));
            }
            retry_attempt += 1;
            let backoff = compute_retry_backoff(
                retry_attempt,
                err.retry_after_secs,
                options.base_retry_backoff,
                options.max_retry_backoff,
            );
            {
                let mut g = coord.lock().unwrap_or_else(|e| e.into_inner());
                g.push_log(
                    DownloadLogLevel::Warning,
                    format!(
                        "Connection #{wid} interrupted ({}); reconnecting in {:.1}s",
                        err.message,
                        backoff.as_secs_f64()
                    ),
                );
            }
            if !control.sleep_interruptible(backoff).await {
                return (wid, None);
            }
        }
    }
}

fn release_worker_state(coord: &Mutex<SharedCoordinator>, wid: u32) {
    let mut g = coord.lock().unwrap_or_else(|e| e.into_inner());
    g.net_windows.remove(&wid);
    g.planner.release_worker(wid);
}

#[allow(clippy::too_many_arguments)]
async fn open_segment_request(
    persistent_conn: &mut Option<Http1Connection>,
    job: &WorkAssignment,
    initial_url: &Url,
    final_url: &Url,
    explicit_filename: Option<&str>,
    base_headers: &[(String, String)],
    coord: &Mutex<SharedCoordinator>,
    options: &EngineOptions,
) -> Result<(PrefetchedBodyReader, bool), EngineError> {
    let range_start = job.http_range_start();
    let range_end = job.http_range_end_inclusive();
    let total_expected = {
        let g = coord.lock().unwrap_or_else(|e| e.into_inner());
        g.planner.total_bytes()
    };

    if crate::ftp::is_ftp_url(final_url) {
        let expected_modified = if options.ftp.ignore_modified {
            None
        } else {
            coord.lock().unwrap_or_else(|e| e.into_inner()).last_modified.clone()
        };
        let (head, body) = crate::ftp::open_range(
            options.connector.as_ref(),
            &options.ftp,
            final_url,
            range_start,
            range_end,
            expected_modified.as_deref(),
            options.stall_timeout,
        )
        .await?;
        validate_ranged_head(&head, range_start, total_expected, coord)?;
        return Ok((PrefetchedBodyReader::from_ftp(body), false));
    }

    let (jar_cookie, validator) = {
        let g = coord.lock().unwrap_or_else(|e| e.into_inner());
        let cookie = g.cookie_jar.cookie_header_for(final_url, now_unix_secs());
        let val = select_if_range_validator(g.etag.as_deref(), g.last_modified.as_deref());
        (cookie, val)
    };

    let allow_sensitive = may_forward_origin_credentials(initial_url, final_url);
    // A 401 with a Digest challenge is answered once: the session it starts signs this and every later request.
    let mut digest_retry_left = allow_sensitive;
    loop {
        let mut req_headers = Vec::with_capacity(base_headers.len() + 3);
        let mut added_cookie = false;
        for (k, v) in base_headers {
            if k.eq_ignore_ascii_case("range") || k.eq_ignore_ascii_case("if-range") {
                continue;
            }
            if k.eq_ignore_ascii_case("cookie") {
                if let Some(jc) = &jar_cookie {
                    req_headers.push(("Cookie".to_string(), jc.clone()));
                    added_cookie = true;
                } else if allow_sensitive {
                    req_headers.push((k.clone(), v.clone()));
                    added_cookie = true;
                }
                continue;
            }
            if k.eq_ignore_ascii_case("authorization") && !allow_sensitive {
                continue;
            }
            req_headers.push((k.clone(), v.clone()));
        }
        if !added_cookie && let Some(jc) = jar_cookie.clone() {
            req_headers.push(("Cookie".to_string(), jc));
        }

        req_headers.push(("Range".to_string(), format!("bytes={range_start}-{range_end}")));
        if let Some(v) = validator.clone() {
            req_headers.push(("If-Range".to_string(), v));
        }
        if allow_sensitive && let Some(session) = coord.lock().unwrap_or_else(|e| e.into_inner()).digest.as_mut() {
            req_headers.retain(|(k, _)| !k.eq_ignore_ascii_case("authorization"));
            req_headers.push((
                "Authorization".to_string(),
                session.next_authorization("GET", final_url),
            ));
        }

        // Try reusing our persistent keep-alive connection first; if the server closed an idle keep-alive socket between
        // segments, transparently dial a fresh connection once!
        let (conn, head, reused) = if let Some(mut existing) = persistent_conn.take() {
            match tokio::time::timeout(
                options.stall_timeout,
                existing.send_request("GET", final_url, &req_headers),
            )
            .await
            {
                Ok(Ok(h)) => (existing, h, true),
                _ => {
                    let mut fresh = connect_http1(options.connector.as_ref(), final_url).await?;
                    let h = tokio::time::timeout(
                        options.stall_timeout,
                        fresh.send_request("GET", final_url, &req_headers),
                    )
                    .await
                    .map_err(|_| EngineError::timeout("timed out waiting for ranged HTTP headers"))??;
                    (fresh, h, false)
                }
            }
        } else {
            let mut fresh = connect_http1(options.connector.as_ref(), final_url).await?;
            let h = tokio::time::timeout(
                options.stall_timeout,
                fresh.send_request("GET", final_url, &req_headers),
            )
            .await
            .map_err(|_| EngineError::timeout("timed out waiting for ranged HTTP headers"))??;
            (fresh, h, false)
        };

        if head.status == 401 && digest_retry_left {
            digest_retry_left = false;
            let mut g = coord.lock().unwrap_or_else(|e| e.into_inner());
            let challenges = head
                .headers
                .iter()
                .filter(|(k, _)| k.eq_ignore_ascii_case("www-authenticate"))
                .map(|(_, v)| v.as_str());
            if let Some(login) = g.login.clone()
                && let Some(session) = DigestSession::from_challenge(challenges, &login.username, &login.password)
            {
                g.digest = Some(session);
                // The 401's body is left unread on `conn`, so it is dropped and the retry dials afresh.
                drop(conn);
                continue;
            }
        }

        if head.status >= 400 {
            return Err(classify_response(head.status, &head.headers, head.retry_after_secs));
        }

        let mut reader = PrefetchedBodyReader::new(HttpBodyReader::new(conn, "GET", &head));

        // Detect unexpected HTML login/error pages returned on ranged continuation.
        if head
            .mime_type
            .as_deref()
            .is_some_and(|m| m == "text/html" || m == "application/xhtml+xml")
        {
            let sniff = reader.peek_initial(1024).await?;
            if let Some(html_err) = detect_unexpected_html_page(
                final_url,
                explicit_filename,
                head.content_disposition.as_deref(),
                head.mime_type.as_deref(),
                true,
                sniff,
            ) {
                return Err(html_err);
            }
        }

        match validate_ranged_head(&head, range_start, total_expected, coord) {
            Ok(()) => return Ok((reader, reused)),
            Err(err) if head.status == 200 && err.kind == DownloadErrorKind::RangeRejected && err.retryable => {
                // The whole, unchanged file instead of the part (a cache in front of the server ignores ranges, as
                // Wikimedia's do): read past what this range does not need, as a browser resuming would, and go on
                // with one connection so the start of the file is not fetched again by every worker.
                {
                    let mut g = coord.lock().unwrap_or_else(|e| e.into_inner());
                    g.planner.set_host_limit(1);
                    g.push_log(
                        DownloadLogLevel::Warning,
                        format!(
                            "The server ignores byte ranges here: reading past the first {:.1} MB on one connection",
                            range_start as f64 / 1e6
                        ),
                    );
                }
                skip_bytes(&mut reader, range_start).await?;
                return Ok((reader, false));
            }
            Err(err) => return Err(err),
        }
    }
}

/// Reads and drops the first `count` bytes of a response body.
async fn skip_bytes(reader: &mut PrefetchedBodyReader, mut count: u64) -> Result<(), EngineError> {
    let mut buf = vec![0u8; 256 * 1024];
    while count > 0 {
        let want = (count as usize).min(buf.len());
        let n = reader.read_chunk(&mut buf[..want]).await?;
        if n == 0 {
            return Err(EngineError::protocol(
                "the server's answer ended before the part asked for",
            ));
        }
        count -= n as u64;
    }
    Ok(())
}

fn validate_ranged_head(
    head: &ResponseHead,
    expected_range_start: u64,
    expected_total: u64,
    coord: &Mutex<SharedCoordinator>,
) -> Result<(), EngineError> {
    if head.status == 200 {
        // When we sent `Range` + `If-Range` on a file known to support ranges, a `200 OK` means `If-Range` failed
        // because the file changed on the server (or a gateway stripped Range when offset > 0).
        let g = coord.lock().unwrap_or_else(|e| e.into_inner());
        let etag_changed = match (g.etag.as_deref(), head.etag.as_deref()) {
            (Some(a), Some(b)) => a.trim() != b.trim(),
            _ => false,
        };
        let lm_changed = g.etag.is_none()
            && match (g.last_modified.as_deref(), head.last_modified.as_deref()) {
                (Some(a), Some(b)) => a.trim() != b.trim(),
                _ => false,
            };
        let len_changed = head.content_length.is_some_and(|cl| cl != expected_total);
        if etag_changed || lm_changed || len_changed {
            return Err(EngineError::file_changed(
                "Remote file changed on server during ranged request (server answered 200 OK instead of 206)",
            ));
        }
        if expected_range_start > 0 {
            // Same file (its validators and length match): a cache in front of the server ignored the range, as
            // Wikimedia's do on a miss. Asking again after a pause usually gets the part.
            return Err(EngineError::new(
                zendia_download_protocol::DownloadErrorKind::RangeRejected,
                "The server sent the whole file instead of the part asked for; asking again",
                true,
            ));
        }
        return Err(EngineError::range_rejected(
            "Server ignored byte range request after advertising range support",
        ));
    }

    if head.status != 206 {
        return Err(classify_response(head.status, &head.headers, head.retry_after_secs));
    }

    let Some(cr) = head.content_range else {
        return Err(EngineError::range_rejected(format!(
            "HTTP 206 Partial Content missing valid Content-Range: {:?}",
            head.raw_content_range
        )));
    };
    if cr.start != expected_range_start {
        return Err(EngineError::range_rejected(format!(
            "Content-Range starts at {} instead of requested {}",
            cr.start, expected_range_start
        )));
    }
    if let Some(new_total) = cr.total
        && new_total != expected_total
    {
        return Err(EngineError::file_changed(format!(
            "Remote file size changed from {expected_total} to {new_total} bytes"
        )));
    }

    let mut g = coord.lock().unwrap_or_else(|e| e.into_inner());
    if let (Some(old_etag), Some(new_etag)) = (g.etag.as_deref(), head.etag.as_deref())
        && old_etag.trim() != new_etag.trim()
    {
        return Err(EngineError::file_changed(
            "Remote file ETag changed between segment requests",
        ));
    }
    if g.etag.is_none()
        && let (Some(old_lm), Some(new_lm)) = (g.last_modified.as_deref(), head.last_modified.as_deref())
        && old_lm.trim() != new_lm.trim()
    {
        return Err(EngineError::file_changed(
            "Remote file Last-Modified timestamp changed between segment requests",
        ));
    }
    if g.etag.is_none() && head.etag.is_some() {
        g.etag = head.etag.clone();
    }
    if g.last_modified.is_none() && head.last_modified.is_some() {
        g.last_modified = head.last_modified.clone();
    }
    Ok(())
}

pub fn effective_spec_connections(spec: &DownloadSpec) -> u32 {
    spec.site_rules
        .as_ref()
        .and_then(|r| r.max_connections)
        .unwrap_or(spec.max_connections)
        .clamp(1, 128)
}

trait SpecFilenameExt {
    fn filename_hint(&self) -> Option<String>;
}

impl SpecFilenameExt for DownloadSpec {
    fn filename_hint(&self) -> Option<String> {
        match &self.filename {
            zendia_download_protocol::FilenameChoice::Explicit(s) if !s.trim().is_empty() => Some(s.clone()),
            _ => None,
        }
    }
}
