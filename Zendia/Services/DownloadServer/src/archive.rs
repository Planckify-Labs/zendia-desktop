// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Archive tests, extractions and repairs, run next to the downloads inside the sandbox.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;
use zendia_download_extract::{ExtractError, ExtractOptions};
use zendia_download_protocol::ServerToCore;
use zendia_download_protocol::archive::{ArchiveJob, DamagedRange, ExtractResult};

/// The cancel flag of each download's running test or extraction.
fn cancels() -> &'static Mutex<HashMap<u64, Arc<AtomicBool>>> {
    static MAP: OnceLock<Mutex<HashMap<u64, Arc<AtomicBool>>>> = OnceLock::new();
    MAP.get_or_init(Default::default)
}

fn register(id: u64) -> Arc<AtomicBool> {
    let flag = Arc::new(AtomicBool::new(false));
    let mut map = cancels().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(old) = map.insert(id, Arc::clone(&flag)) {
        old.store(true, Ordering::Relaxed);
    }
    flag
}

fn unregister(id: u64, flag: &Arc<AtomicBool>) {
    let mut map = cancels().lock().unwrap_or_else(|e| e.into_inner());
    if map.get(&id).is_some_and(|f| Arc::ptr_eq(f, flag)) {
        map.remove(&id);
    }
}

/// Stops download `id`'s test, extraction or repair.
/// Whether a job (archive, repair or video) with this id is running.
pub fn is_running(id: u64) -> bool {
    cancels().lock().unwrap_or_else(|e| e.into_inner()).contains_key(&id)
}

pub fn cancel(id: u64) {
    if let Some(flag) = cancels().lock().unwrap_or_else(|e| e.into_inner()).remove(&id) {
        flag.store(true, Ordering::Relaxed);
    }
}

fn options(job: &ArchiveJob) -> ExtractOptions {
    let defaults = ExtractOptions::default();
    ExtractOptions {
        passwords: job.passwords.clone(),
        max_bytes: job.max_bytes.unwrap_or(defaults.max_bytes),
        max_files: defaults.max_files,
        seven_zip: job.seven_zip.as_ref().map(PathBuf::from),
        delete_after: job.delete_after,
    }
}

fn failed(id: u64, e: &ExtractError) -> ServerToCore {
    ServerToCore::ArchiveFailed {
        id,
        kind: e.kind().to_string(),
        message: e.to_string(),
    }
}

fn strings(paths: &[PathBuf]) -> Vec<String> {
    paths.iter().map(|p| p.to_string_lossy().into_owned()).collect()
}

/// Tests (`extract` false) or extracts the archive of download `id`, reporting through `emit`.
pub fn spawn(runtime: &Runtime, id: u64, job: ArchiveJob, extract: bool, emit: impl Fn(ServerToCore) + Send + 'static) {
    let flag = register(id);
    runtime.spawn_blocking(move || {
        let opts = options(&job);
        let path = Path::new(&job.path);
        let event = if extract {
            let mut last = Instant::now() - Duration::from_secs(1);
            let mut progress = |p: zendia_download_extract::Progress| {
                if last.elapsed() >= Duration::from_millis(200) {
                    last = Instant::now();
                    emit(ServerToCore::ExtractProgress {
                        id,
                        done_bytes: p.done_bytes,
                        total_bytes: p.total_bytes,
                        current: p.current,
                    });
                }
            };
            match zendia_download_extract::extract(path, Path::new(&job.dest), &opts, &flag, &mut progress) {
                Ok(r) => ServerToCore::Extracted {
                    id,
                    result: Box::new(ExtractResult {
                        files: r.files,
                        bytes: r.bytes,
                        placed: strings(&r.placed),
                        password: r.password,
                        skipped_links: r.skipped_links,
                        deleted: strings(&r.deleted),
                    }),
                },
                Err(e) => failed(id, &e),
            }
        } else {
            match zendia_download_extract::test_archive(path, &opts, &flag) {
                Ok(report) => ServerToCore::ArchiveTested {
                    id,
                    damaged: report
                        .damaged
                        .into_iter()
                        .map(|d| DamagedRange {
                            name: d.name,
                            reason: d.reason,
                            start: d.start,
                            end: d.end,
                        })
                        .collect(),
                    password: None,
                },
                Err(e) => failed(id, &e),
            }
        };
        unregister(id, &flag);
        emit(event);
    });
}

/// The cancel flag for a repair of download `id`.
pub fn repair_flag(id: u64) -> Arc<AtomicBool> {
    register(id)
}

/// Forgets a finished repair's flag.
pub fn repair_done(id: u64, flag: &Arc<AtomicBool>) {
    unregister(id, flag);
}
