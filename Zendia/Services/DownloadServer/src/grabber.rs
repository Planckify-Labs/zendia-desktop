// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The link grabber's work in the server: expanding addresses (site sets and folders), looking links up, ZIPs on
//! servers, and the Click'n'Load listener.

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;
use url::Url;
use zendia_download_engine::folders::{FolderLimits, list_folder};
use zendia_download_engine::remote_zip::{fetch_remote_entries, list_remote_zip};
use zendia_download_engine::{EngineError, EngineOptions, probe_download, sites};
use zendia_download_protocol::archive::ExtractResult;
use zendia_download_protocol::grabber::{ExpandLimits, GrabbedFile, ZipListing};
use zendia_download_protocol::{DownloadSpec, ServerToCore};

type Emit = Arc<dyn Fn(ServerToCore) + Send + Sync>;

fn expand_failed(request_id: u64, e: EngineError) -> ServerToCore {
    ServerToCore::ExpandFailed {
        request_id,
        kind: e.kind,
        message: e.message,
    }
}

/// Whether an address looks like a folder to walk (rather than a page or a file).
fn looks_like_folder(url: &Url) -> bool {
    url.path().ends_with('/') && url.query().is_none()
}

pub fn expand(
    runtime: &Runtime,
    request_id: u64,
    spec: DownloadSpec,
    limits: ExpandLimits,
    opts: EngineOptions,
    emit: Emit,
) {
    runtime.spawn(async move {
        let Ok(url) = Url::parse(&spec.url) else {
            emit(expand_failed(request_id, EngineError::protocol("not an address")));
            return;
        };
        let event = match sites::expand(&spec, &opts, &url).await {
            Some(Ok(set)) => ServerToCore::Expanded {
                request_id,
                title: set.title,
                files: set
                    .files
                    .into_iter()
                    .map(|f| GrabbedFile {
                        url: f.url,
                        path: f.path,
                        size: f.size,
                        sha256: f.sha256,
                        cookie: f.cookie,
                    })
                    .collect(),
                truncated: set.truncated,
            },
            Some(Err(e)) => expand_failed(request_id, e),
            None if looks_like_folder(&url) => {
                let folder_limits = FolderLimits {
                    max_depth: limits.max_depth,
                    max_folders: limits.max_folders,
                    max_files: limits.max_files,
                };
                match list_folder(&spec, &opts, folder_limits).await {
                    Ok(listing) => ServerToCore::Expanded {
                        request_id,
                        title: url
                            .path_segments()
                            .and_then(|mut s| s.rfind(|p| !p.is_empty()).map(str::to_string))
                            .unwrap_or_else(|| url.host_str().unwrap_or("folder").to_string()),
                        files: listing
                            .files
                            .into_iter()
                            .map(|f| GrabbedFile {
                                url: f.url,
                                path: f.path,
                                size: f.size,
                                ..GrabbedFile::default()
                            })
                            .collect(),
                        truncated: listing.truncated,
                    },
                    Err(e) => expand_failed(request_id, e),
                }
            }
            None => expand_failed(
                request_id,
                EngineError::protocol("not a folder or a site Zendia can list"),
            ),
        };
        emit(event);
    });
}

pub fn look_up(runtime: &Runtime, request_id: u64, spec: DownloadSpec, opts: EngineOptions, emit: Emit) {
    runtime.spawn(async move {
        emit(match probe_download(request_id, &spec, &opts).await {
            Ok(ServerToCore::Probed {
                filename,
                total_bytes,
                final_url,
                ..
            }) => ServerToCore::LookedUp {
                request_id,
                filename,
                total_bytes,
                final_url,
            },
            Ok(_) => ServerToCore::LookUpFailed {
                request_id,
                kind: zendia_download_protocol::DownloadErrorKind::Other,
                message: "no answer".into(),
            },
            Err(e) => ServerToCore::LookUpFailed {
                request_id,
                kind: e.kind,
                message: e.message,
            },
        });
    });
}

pub fn list_zip(runtime: &Runtime, request_id: u64, spec: DownloadSpec, opts: EngineOptions, emit: Emit) {
    runtime.spawn(async move {
        emit(match list_remote_zip(&spec, &opts).await {
            Ok(zip) => ServerToCore::RemoteZipListed {
                request_id,
                total_bytes: zip.total_len,
                entries: zip
                    .entries
                    .iter()
                    .enumerate()
                    .map(|(index, e)| ZipListing {
                        index,
                        name: e.name.clone(),
                        size: e.size,
                        compressed: e.compressed_size,
                        is_dir: e.is_dir,
                        encrypted: e.encrypted(),
                        supported: e.method_supported() && !e.aes(),
                    })
                    .collect(),
            },
            Err(e) => expand_failed(request_id, e),
        });
    });
}

#[allow(clippy::too_many_arguments)]
pub fn fetch_zip(
    runtime: &Runtime,
    id: u64,
    spec: DownloadSpec,
    indexes: Vec<usize>,
    dest: String,
    passwords: Vec<String>,
    opts: EngineOptions,
    emit: Emit,
) {
    let flag = crate::archive::repair_flag(id);
    runtime.spawn(async move {
        let failed = |e: EngineError| ServerToCore::ArchiveFailed {
            id,
            kind: match e.kind {
                zendia_download_protocol::DownloadErrorKind::Cancelled => "cancelled".into(),
                zendia_download_protocol::DownloadErrorKind::Damaged => "damaged".into(),
                _ => "io".into(),
            },
            message: e.message,
        };
        let event = match list_remote_zip(&spec, &opts).await {
            Err(e) => failed(e),
            Ok(zip) => {
                let progress_emit = Arc::clone(&emit);
                let mut last = Instant::now() - Duration::from_secs(1);
                let progress = move |p: zendia_download_extract::Progress| {
                    if last.elapsed() >= Duration::from_millis(200) {
                        last = Instant::now();
                        progress_emit(ServerToCore::ExtractProgress {
                            id,
                            done_bytes: p.done_bytes,
                            total_bytes: p.total_bytes,
                            current: p.current,
                        });
                    }
                };
                match fetch_remote_entries(
                    &spec,
                    &opts,
                    &zip,
                    &indexes,
                    Path::new(&dest),
                    passwords,
                    1 << 40,
                    Arc::clone(&flag),
                    progress,
                )
                .await
                {
                    Ok(r) => ServerToCore::Extracted {
                        id,
                        result: Box::new(ExtractResult {
                            files: r.files,
                            bytes: r.bytes,
                            placed: r.placed.iter().map(|p| p.to_string_lossy().into_owned()).collect(),
                            password: r.password,
                            skipped_links: r.skipped_links,
                            deleted: Vec::new(),
                        }),
                    },
                    Err(e) => failed(e),
                }
            }
        };
        crate::archive::repair_done(id, &flag);
        emit(event);
    });
}

fn listener() -> &'static Mutex<Option<tokio::task::JoinHandle<()>>> {
    static L: OnceLock<Mutex<Option<tokio::task::JoinHandle<()>>>> = OnceLock::new();
    L.get_or_init(Default::default)
}

/// Starts or stops the Click'n'Load listener.
pub fn set_click_n_load(runtime: &Runtime, enabled: bool, emit: Emit) {
    if let Some(old) = listener().lock().unwrap_or_else(|e| e.into_inner()).take() {
        old.abort();
    }
    if !enabled {
        emit(ServerToCore::ClickNLoadStatus {
            listening: false,
            error: None,
        });
        return;
    }
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], zendia_download_engine::clicknload::PORT));
    let offer = Arc::clone(&emit);
    let started = runtime.block_on(zendia_download_engine::clicknload::listen(addr, move |package| {
        offer(ServerToCore::ClickNLoadOffer {
            package: Box::new(package),
        })
    }));
    match started {
        Ok(task) => {
            *listener().lock().unwrap_or_else(|e| e.into_inner()) = Some(task);
            emit(ServerToCore::ClickNLoadStatus {
                listening: true,
                error: None,
            });
        }
        Err(e) => emit(ServerToCore::ClickNLoadStatus {
            listening: false,
            error: Some(format!("Could not listen on 127.0.0.1:{}: {e}", addr.port())),
        }),
    }
}
