// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Debrid accounts in the server: an account's check, the sign-ins, and torrents a service fetches before its files
//! come down over HTTP. Secrets arrive with each request and are kept only in memory for its length.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;
use zendia_download_engine::unlock::{self, DevicePoll, Service};
use zendia_download_engine::{EngineOptions, TransferControl, TransferOutcome, run_download};
use zendia_download_protocol::debrid::{DebridAccountInfo, DebridTorrentJob};
use zendia_download_protocol::{
    DownloadErrorKind, DownloadLogEntry, DownloadLogLevel, DownloadSpec, FilenameChoice, ServerToCore,
};

type Emit = Arc<dyn Fn(ServerToCore) + Send + Sync>;

fn service_of(id: &str) -> Result<Service, String> {
    Service::from_id(id).ok_or_else(|| format!("unknown service `{id}`"))
}

/// Checks an account: its state and the hosts it unlocks.
pub fn check(runtime: &Runtime, request_id: u64, service: String, secret: String, options: EngineOptions, emit: Emit) {
    runtime.spawn(async move {
        let answer = async {
            let s = service_of(&service)?;
            let info = unlock::account(s, &secret, &options).await.map_err(|e| e.message)?;
            let hosts = unlock::hosts(s, &secret, &options).await.unwrap_or_default();
            Ok::<_, String>((info, hosts))
        }
        .await;
        emit(match answer {
            Ok((info, hosts)) => ServerToCore::DebridChecked {
                request_id,
                info: Some(DebridAccountInfo {
                    name: info.name,
                    premium: info.premium,
                    premium_until: info.premium_until,
                    traffic_left: info.traffic_left,
                }),
                hosts,
                error: None,
            },
            Err(error) => ServerToCore::DebridChecked {
                request_id,
                info: None,
                hosts: Vec::new(),
                error: Some(error),
            },
        });
    });
}

fn sign_ins() -> &'static Mutex<HashMap<u64, Arc<AtomicBool>>> {
    static M: OnceLock<Mutex<HashMap<u64, Arc<AtomicBool>>>> = OnceLock::new();
    M.get_or_init(Default::default)
}

pub fn cancel_sign_in(request_id: u64) {
    if let Some(flag) = sign_ins().lock().unwrap_or_else(|e| e.into_inner()).remove(&request_id) {
        flag.store(true, Ordering::Relaxed);
    }
}

/// A sign-in by code: shows the code, then asks the service until the person has typed it.
pub fn device_sign_in(runtime: &Runtime, request_id: u64, service: String, options: EngineOptions, emit: Emit) {
    let cancel = Arc::new(AtomicBool::new(false));
    sign_ins()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(request_id, Arc::clone(&cancel));
    runtime.spawn(async move {
        let failed = |message: String| ServerToCore::DebridSignInFailed { request_id, message };
        let s = match service_of(&service) {
            Ok(s) => s,
            Err(e) => return emit(failed(e)),
        };
        let code = match unlock::device_start(s, &options).await {
            Ok(c) => c,
            Err(e) => return emit(failed(e.message)),
        };
        emit(ServerToCore::DebridDeviceCode {
            request_id,
            user_code: code.user_code.clone(),
            verification_url: code.verification_url.clone(),
            expires_in_secs: code.expires_in_secs,
        });
        let until = Instant::now() + Duration::from_secs(code.expires_in_secs.max(60));
        loop {
            tokio::time::sleep(Duration::from_secs(code.interval_secs.max(2))).await;
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            match unlock::device_poll(s, &code, &options).await {
                Ok(DevicePoll::Signed(secret)) => {
                    sign_ins().lock().unwrap_or_else(|e| e.into_inner()).remove(&request_id);
                    return emit(ServerToCore::DebridSigned { request_id, secret });
                }
                Ok(DevicePoll::Expired) => break,
                Ok(DevicePoll::Pending) | Err(_) => {}
            }
            if Instant::now() > until {
                break;
            }
        }
        sign_ins().lock().unwrap_or_else(|e| e.into_inner()).remove(&request_id);
        emit(failed(format!("{}: the code expired; start again", s.name())));
    });
}

/// Mega-Debrid's sign-in with a user name and password; the secret kept is both (it signs in again when its token
/// is refused, as the service ends a token at every sign-in elsewhere).
pub fn password_sign_in(
    runtime: &Runtime,
    request_id: u64,
    service: String,
    login: String,
    password: String,
    options: EngineOptions,
    emit: Emit,
) {
    runtime.spawn(async move {
        let answer = async {
            let s = service_of(&service)?;
            unlock::sign_in_password(s, &login, &password, &options)
                .await
                .map_err(|e| e.message)?;
            Ok::<_, String>(serde_json::json!({ "login": login, "password": password }).to_string())
        }
        .await;
        emit(match answer {
            Ok(secret) => ServerToCore::DebridSigned { request_id, secret },
            Err(message) => ServerToCore::DebridSignInFailed { request_id, message },
        });
    });
}

/// A torrent file's place inside the download folder, or none when its name would land outside it (`../`, an
/// absolute path).
pub fn safe_path(root: &Path, inner: &str) -> Option<PathBuf> {
    let mut out = root.to_path_buf();
    let mut any = false;
    for part in Path::new(inner).components() {
        match part {
            Component::Normal(p) => {
                out.push(p);
                any = true;
            }
            Component::CurDir => {}
            _ => return None,
        }
    }
    any.then_some(out)
}

fn log(id: u64, message: String) -> ServerToCore {
    ServerToCore::Log {
        id,
        entry: DownloadLogEntry {
            timestamp_unix: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
            level: DownloadLogLevel::Info,
            message,
        },
    }
}

fn failed(id: u64, message: String, retryable: bool) -> ServerToCore {
    ServerToCore::Failed {
        id,
        kind: DownloadErrorKind::Other,
        message,
        retryable,
        retry_at_unix: None,
    }
}

/// Sends the torrent to the service (once), waits while the service fetches it, then downloads its files.
pub fn start_torrent(runtime: &Runtime, id: u64, job: DebridTorrentJob, options: EngineOptions, emit: Emit) {
    let cancel = crate::archive::repair_flag(id);
    runtime.spawn(async move {
        let event = run_torrent(id, &job, &options, &cancel, &emit).await;
        crate::archive::repair_done(id, &cancel);
        if crate::video::take_paused_public(id)
            && matches!(
                event,
                ServerToCore::Failed {
                    kind: DownloadErrorKind::Cancelled,
                    ..
                }
            )
        {
            return;
        }
        emit(event);
    });
}

async fn run_torrent(
    id: u64,
    job: &DebridTorrentJob,
    options: &EngineOptions,
    cancel: &Arc<AtomicBool>,
    emit: &Emit,
) -> ServerToCore {
    let cancelled = || ServerToCore::Failed {
        id,
        kind: DownloadErrorKind::Cancelled,
        message: "cancelled".into(),
        retryable: false,
        retry_at_unix: None,
    };
    let s = match service_of(&job.service) {
        Ok(s) => s,
        Err(e) => return failed(id, e, false),
    };
    let remote = match &job.remote_id {
        Some(r) => r.clone(),
        None => match unlock::torrent_add(s, &job.secret, &job.magnet, options).await {
            Ok(r) => {
                emit(ServerToCore::DebridRemoteId {
                    id,
                    remote_id: r.clone(),
                });
                r
            }
            Err(e) => return failed(id, e.message, e.retryable),
        },
    };
    // The service fetches it on its own servers: up to a day.
    let started = Instant::now();
    let mut wait = Duration::from_secs(2);
    let mut last_pct = -1i32;
    let state = loop {
        if cancel.load(Ordering::Relaxed) {
            return cancelled();
        }
        match unlock::torrent_state(s, &job.secret, &remote, options).await {
            Ok(st) if st.ready => break st,
            Ok(st) if st.error.is_some() => {
                return failed(id, format!("{}: {}", s.name(), st.error.unwrap_or_default()), false);
            }
            Ok(st) => {
                let pct = (st.progress * 100.0).round() as i32;
                if pct != last_pct {
                    last_pct = pct;
                    emit(log(id, format!("{pct}% at {}", s.name())));
                }
            }
            Err(e) if e.retryable => {}
            Err(e) => return failed(id, e.message, false),
        }
        if started.elapsed() > Duration::from_secs(24 * 3600) {
            return failed(id, format!("{} did not get the torrent within a day", s.name()), true);
        }
        tokio::time::sleep(wait).await;
        wait = (wait * 3 / 2).min(Duration::from_secs(30));
    };
    if state.files.is_empty() {
        return failed(id, format!("{} listed no files for the torrent", s.name()), false);
    }
    let root = Path::new(&job.folder);
    let dir = if state.files.len() > 1 {
        match safe_path(root, &job.name) {
            Some(d) => d,
            None => {
                return failed(
                    id,
                    "the torrent's name would land outside its folder; nothing was written".into(),
                    false,
                );
            }
        }
    } else {
        root.to_path_buf()
    };
    let mut places = Vec::new();
    for (i, f) in state.files.iter().enumerate() {
        let inner = if f.path.is_empty() {
            format!("file {}", i + 1)
        } else {
            f.path.clone()
        };
        match safe_path(&dir, &inner) {
            Some(p) => places.push(p),
            None => {
                return failed(
                    id,
                    format!("a file name would land outside the folder ({inner}); nothing was written"),
                    false,
                );
            }
        }
    }
    let total: Option<u64> = state.files.iter().try_fold(0u64, |a, f| f.size.map(|s| a + s));
    let done = Arc::new(Mutex::new(0u64));
    let control = Arc::new(TransferControl::new());
    let (c2, ctl) = (Arc::clone(cancel), Arc::clone(&control));
    let watcher = tokio::spawn(async move {
        while !c2.load(Ordering::Relaxed) {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        ctl.request_cancel();
    });
    for (f, place) in state.files.iter().zip(&places) {
        if cancel.load(Ordering::Relaxed) {
            watcher.abort();
            return cancelled();
        }
        // Already here, whole: not downloaded again.
        if let (Some(size), Ok(meta)) = (f.size, std::fs::metadata(place))
            && meta.len() == size
        {
            *done.lock().unwrap_or_else(|e| e.into_inner()) += size;
            continue;
        }
        let link = match unlock::torrent_file_link(s, &job.secret, &remote, f, options).await {
            Ok(l) => l,
            Err(e) => {
                watcher.abort();
                return failed(id, e.message, e.retryable);
            }
        };
        let folder = place.parent().unwrap_or(&dir).to_string_lossy().into_owned();
        let mut spec = DownloadSpec::new(link, folder).with_max_connections(8);
        spec.filename = FilenameChoice::Explicit(
            place
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
        );
        spec.origin_url = Some(job.magnet.clone());
        let before = *done.lock().unwrap_or_else(|e| e.into_inner());
        let emit2 = Arc::clone(emit);
        let started = Instant::now();
        let r = run_download(id, &spec, None, Arc::clone(&control), options, move |ev| {
            if let ServerToCore::Progress {
                bytes_received,
                speed_bytes_per_sec,
                active_connections,
                ..
            } = ev
            {
                let now = before + bytes_received;
                emit2(ServerToCore::Progress {
                    id,
                    bytes_received: now,
                    total_bytes: total,
                    speed_bytes_per_sec,
                    average_speed_bytes_per_sec: Some(
                        (bytes_received as f64 / started.elapsed().as_secs_f64().max(0.1)) as u64,
                    ),
                    eta_secs: None,
                    active_connections,
                    segments: Vec::new(),
                    is_endless: false,
                    host_connection_limit: None,
                });
            }
        })
        .await;
        match r {
            Ok(TransferOutcome::Completed { .. }) => {
                *done.lock().unwrap_or_else(|e| e.into_inner()) +=
                    std::fs::metadata(place).map(|m| m.len()).unwrap_or(0);
            }
            Ok(_) => {
                watcher.abort();
                return cancelled();
            }
            Err(e) => {
                watcher.abort();
                return if cancel.load(Ordering::Relaxed) {
                    cancelled()
                } else {
                    failed(id, e.message, e.retryable)
                };
            }
        }
    }
    watcher.abort();
    // Every file is here: the torrent leaves the account's list.
    let _ = unlock::torrent_delete(s, &job.secret, &remote, options).await;
    let target = if places.len() == 1 {
        places[0].clone()
    } else {
        dir.clone()
    };
    ServerToCore::Finished {
        id,
        target_path: target.to_string_lossy().into_owned(),
        filename: target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        total_bytes: *done.lock().unwrap_or_else(|e| e.into_inner()),
        digest: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn torrent_file_names_stay_inside_their_folder() {
        let root = Path::new("/dl/Album");
        assert_eq!(
            safe_path(root, "CD1/01.flac"),
            Some(PathBuf::from("/dl/Album/CD1/01.flac"))
        );
        assert_eq!(safe_path(root, "../../etc/passwd"), None);
        assert_eq!(safe_path(root, "/etc/passwd"), None);
        assert_eq!(safe_path(root, "./a/./b"), Some(PathBuf::from("/dl/Album/a/b")));
        assert_eq!(safe_path(root, ""), None);
    }
}
