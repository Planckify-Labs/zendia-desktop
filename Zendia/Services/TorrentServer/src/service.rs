// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The IPC side: `hello`, `init` (folders and sandbox), and `cmd` frames carrying [`TorrentCoreToServer`].

use crate::session::Torrents;
use serde::Deserialize;
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use zendia_download_protocol::TORRENT_SERVICE_NAME;
use zendia_download_protocol::torrent::{TORRENT_PROTOCOL_VERSION, TorrentCoreToServer, TorrentServerToCore};
use zendia_sandbox::{SandboxProfile, enter_sandbox};
use zendia_service::IpcStream;
use zendia_service::{Frame, FrameKind, ServiceConnection};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InitPayload {
    data_dir: String,
    #[serde(default)]
    download_dirs: Vec<String>,
}

pub fn run(ui_stream: IpcStream) -> Result<(), String> {
    run_with_sandbox(ui_stream, true)
}

pub fn run_with_sandbox(mut ui_stream: IpcStream, enforce_sandbox: bool) -> Result<(), String> {
    // Handle `hello` and `init` synchronously while single-threaded so Landlock and seccomp restrict the main thread
    // BEFORE Tokio worker threads and the IPC reader thread are spawned.
    let mut boot_init: Option<(u64, String, PathBuf, PathBuf)> = None;
    let mut deferred_frames = Vec::new();
    while boot_init.is_none() {
        let Some(frame) =
            zendia_service::read_frame(&mut ui_stream).map_err(|e| format!("failed to read bootstrap frame: {e}"))?
        else {
            return Ok(());
        };
        if frame.kind == FrameKind::Request {
            match frame.op().unwrap_or_default() {
                "hello" => {
                    let _ = zendia_service::write_frame(
                        &mut ui_stream,
                        &Frame::response_ok(
                            frame.id,
                            json!({ "service": TORRENT_SERVICE_NAME, "protocolVersion": TORRENT_PROTOCOL_VERSION }),
                        ),
                    );
                }
                "init" => match prepare_and_sandbox_init(&frame.json, enforce_sandbox) {
                    Ok((status, state_dir, default_folder)) => {
                        boot_init = Some((frame.id, status, state_dir, default_folder));
                    }
                    Err(err) => {
                        let _ = zendia_service::write_frame(&mut ui_stream, &Frame::response_err(frame.id, &err));
                        return Err(err);
                    }
                },
                _ => {
                    deferred_frames.push(frame);
                    break;
                }
            }
        } else {
            deferred_frames.push(frame);
            break;
        }
    }

    let sandbox_entered = boot_init.is_some();
    let runtime = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .map_err(|e| format!("failed to start tokio runtime: {e}"))?,
    );
    let (done_tx, done_rx) = mpsc::channel::<()>();
    let conn_slot: Arc<Mutex<Option<Arc<ServiceConnection>>>> = Arc::new(Mutex::new(None));
    let torrents: Arc<Mutex<Option<Arc<Torrents>>>> = Arc::new(Mutex::new(None));

    let slot_for_cb = Arc::clone(&conn_slot);
    let torrents_for_cb = Arc::clone(&torrents);
    let runtime_for_cb = Arc::clone(&runtime);
    let done_for_shutdown = done_tx.clone();
    let done_for_deferred = done_tx.clone();
    let conn = ServiceConnection::start(
        ui_stream,
        "zendia-torrent-server-ipc",
        move |frame| {
            let Some(conn) = slot_for_cb.lock().unwrap_or_else(|e| e.into_inner()).clone() else {
                return;
            };
            handle_frame(
                &conn,
                &runtime_for_cb,
                &torrents_for_cb,
                &done_for_shutdown,
                enforce_sandbox && !sandbox_entered,
                frame,
            );
        },
        move || {
            let _ = done_tx.send(());
        },
    )
    .map_err(|e| format!("failed to start IPC reader: {e}"))?;
    *conn_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::clone(&conn));

    if let Some((req_id, status, state_dir, default_folder)) = boot_init {
        let emit_conn = Arc::clone(&conn);
        let created = Torrents::new(
            Arc::clone(&runtime),
            state_dir,
            default_folder,
            Arc::new(move |event| emit(&emit_conn, event)),
        );
        *torrents.lock().unwrap_or_else(|e| e.into_inner()) = Some(created);
        let _ = conn.send(&Frame::response_ok(req_id, json!({ "sandbox": status })));
    }
    for frame in deferred_frames {
        handle_frame(
            &conn,
            &runtime,
            &torrents,
            &done_for_deferred,
            enforce_sandbox && !sandbox_entered,
            frame,
        );
    }

    let _ = done_rx.recv();
    if let Some(torrents) = torrents.lock().unwrap_or_else(|e| e.into_inner()).take() {
        torrents.shutdown();
    }
    Ok(())
}

fn emit(conn: &ServiceConnection, event: TorrentServerToCore) {
    if let Ok(val) = serde_json::to_value(event) {
        let _ = conn.send_event(json!({ "op": "event", "event": val }));
    }
}

fn handle_frame(
    conn: &Arc<ServiceConnection>,
    runtime: &Arc<tokio::runtime::Runtime>,
    torrents: &Arc<Mutex<Option<Arc<Torrents>>>>,
    done_tx: &mpsc::Sender<()>,
    enforce_sandbox: bool,
    frame: Frame,
) {
    let parse_cmd = |json: &Value| -> Result<TorrentCoreToServer, String> {
        let value = json.get("cmd").cloned().unwrap_or_else(|| json.clone());
        serde_json::from_value(value).map_err(|e| format!("invalid cmd: {e}"))
    };
    match frame.kind {
        FrameKind::Request => match frame.op().unwrap_or_default() {
            "hello" => {
                let _ = conn.send(&Frame::response_ok(
                    frame.id,
                    json!({ "service": TORRENT_SERVICE_NAME, "protocolVersion": TORRENT_PROTOCOL_VERSION }),
                ));
            }
            "init" => match handle_init(&frame.json, conn, runtime, torrents, enforce_sandbox) {
                Ok(status) => {
                    let _ = conn.send(&Frame::response_ok(frame.id, json!({ "sandbox": status })));
                }
                Err(err) => {
                    let _ = conn.send(&Frame::response_err(frame.id, err));
                }
            },
            "cmd" => match parse_cmd(&frame.json) {
                Ok(cmd) => {
                    dispatch(torrents, done_tx, cmd);
                    let _ = conn.send(&Frame::response_ok(frame.id, json!({})));
                }
                Err(err) => {
                    let _ = conn.send(&Frame::response_err(frame.id, err));
                }
            },
            other => {
                let _ = conn.send(&Frame::response_err(
                    frame.id,
                    format!("unknown TorrentServer request op `{other}`"),
                ));
            }
        },
        FrameKind::Event => {
            if let Ok(cmd) = parse_cmd(&frame.json) {
                dispatch(torrents, done_tx, cmd);
            }
        }
        FrameKind::Response => {}
    }
}

fn prepare_and_sandbox_init(payload: &Value, enforce_sandbox: bool) -> Result<(String, PathBuf, PathBuf), String> {
    let parsed: InitPayload =
        serde_json::from_value(payload.clone()).map_err(|e| format!("invalid init payload: {e}"))?;
    let data_dir = PathBuf::from(&parsed.data_dir);
    let state_dir = data_dir.join("torrent-server");
    let mut download_dirs: Vec<PathBuf> = parsed.download_dirs.into_iter().map(PathBuf::from).collect();
    if download_dirs.is_empty()
        && let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        download_dirs.push(PathBuf::from(home).join("Downloads"));
    }
    let _ = fs::create_dir_all(&state_dir);
    let private_tmp = state_dir.join("tmp");
    let _ = fs::create_dir_all(&private_tmp);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&private_tmp, fs::Permissions::from_mode(0o700));
        // SAFETY: Called during single-threaded bootstrap before Tokio / IPC threads spawn.
        unsafe { std::env::set_var("TMPDIR", &private_tmp) };
    }
    for dir in &download_dirs {
        let _ = fs::create_dir_all(dir);
    }
    let default_folder = download_dirs
        .first()
        .cloned()
        .unwrap_or_else(|| state_dir.join("downloads"));

    let status = if !enforce_sandbox {
        "Disabled".to_string()
    } else {
        let outcome = enter_sandbox(&SandboxProfile::TorrentServer {
            download_dirs,
            state_dir: state_dir.clone(),
        })
        .map_err(|e| format!("sandbox setup failed: {e}"))?;
        format!("{outcome:?}")
    };
    Ok((status, state_dir, default_folder))
}

fn handle_init(
    payload: &Value,
    conn: &Arc<ServiceConnection>,
    runtime: &Arc<tokio::runtime::Runtime>,
    torrents: &Arc<Mutex<Option<Arc<Torrents>>>>,
    enforce_sandbox: bool,
) -> Result<String, String> {
    let (status, state_dir, default_folder) = prepare_and_sandbox_init(payload, enforce_sandbox)?;
    let emit_conn = Arc::clone(conn);
    let created = Torrents::new(
        Arc::clone(runtime),
        state_dir,
        default_folder,
        Arc::new(move |event| emit(&emit_conn, event)),
    );
    *torrents.lock().unwrap_or_else(|e| e.into_inner()) = Some(created);
    Ok(status)
}

fn dispatch(torrents: &Arc<Mutex<Option<Arc<Torrents>>>>, done_tx: &mpsc::Sender<()>, cmd: TorrentCoreToServer) {
    if matches!(cmd, TorrentCoreToServer::Shutdown) {
        let _ = done_tx.send(());
        return;
    }
    let Some(t) = torrents.lock().unwrap_or_else(|e| e.into_inner()).clone() else {
        return;
    };
    match cmd {
        TorrentCoreToServer::Configure { settings } => t.configure(settings),
        TorrentCoreToServer::Inspect { request_id, source } => t.inspect(request_id, source),
        TorrentCoreToServer::CancelInspect { request_id } => t.cancel_inspect(request_id),
        TorrentCoreToServer::Add { id, source, options } => t.add(id, source, options),
        TorrentCoreToServer::Pause { id } => t.pause(id),
        TorrentCoreToServer::Resume { id } => t.resume(id),
        TorrentCoreToServer::Recheck { id } => t.recheck(id),
        TorrentCoreToServer::Announce { id } => t.announce(id),
        TorrentCoreToServer::Remove { id, delete_files } => t.remove(id, delete_files),
        TorrentCoreToServer::SetFiles { id, only_files } => t.set_files(id, only_files),
        TorrentCoreToServer::SetLimits {
            id,
            download_bps,
            upload_bps,
            ratio_limit,
        } => t.set_limits(id, download_bps, upload_bps, ratio_limit),
        TorrentCoreToServer::WatchDetails { id } => t.watch(id),
        TorrentCoreToServer::FetchFeed { feed_id, url } => t.fetch_feed(feed_id, url),
        TorrentCoreToServer::Shutdown => {}
    }
}
