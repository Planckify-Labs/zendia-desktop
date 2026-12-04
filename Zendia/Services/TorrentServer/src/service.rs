// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The IPC side: `hello`, `init` (folders and sandbox), and `cmd` frames carrying [`TorrentCoreToServer`].

use crate::session::Torrents;
use serde::Deserialize;
use serde_json::{Value, json};
use std::fs;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use zendia_download_protocol::TORRENT_SERVICE_NAME;
use zendia_download_protocol::torrent::{TORRENT_PROTOCOL_VERSION, TorrentCoreToServer, TorrentServerToCore};
use zendia_sandbox::{SandboxProfile, enter_sandbox};
use zendia_service::{Frame, FrameKind, ServiceConnection};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InitPayload {
    data_dir: String,
    #[serde(default)]
    download_dirs: Vec<String>,
}

pub fn run(ui_stream: UnixStream) -> Result<(), String> {
    run_with_sandbox(ui_stream, true)
}

pub fn run_with_sandbox(ui_stream: UnixStream, enforce_sandbox: bool) -> Result<(), String> {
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
                enforce_sandbox,
                frame,
            );
        },
        move || {
            let _ = done_tx.send(());
        },
    )
    .map_err(|e| format!("failed to start IPC reader: {e}"))?;
    *conn_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(conn);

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

fn handle_init(
    payload: &Value,
    conn: &Arc<ServiceConnection>,
    runtime: &Arc<tokio::runtime::Runtime>,
    torrents: &Arc<Mutex<Option<Arc<Torrents>>>>,
    enforce_sandbox: bool,
) -> Result<String, String> {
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
    for dir in &download_dirs {
        let _ = fs::create_dir_all(dir);
    }
    let default_folder = download_dirs
        .first()
        .cloned()
        .unwrap_or_else(|| state_dir.join("downloads"));

    let emit_conn = Arc::clone(conn);
    let created = Torrents::new(
        Arc::clone(runtime),
        state_dir.clone(),
        default_folder,
        Arc::new(move |event| emit(&emit_conn, event)),
    );
    *torrents.lock().unwrap_or_else(|e| e.into_inner()) = Some(created);

    if !enforce_sandbox {
        return Ok("Disabled".to_string());
    }
    let outcome = enter_sandbox(&SandboxProfile::TorrentServer {
        download_dirs,
        state_dir,
    })
    .map_err(|e| format!("sandbox setup failed: {e}"))?;
    Ok(format!("{outcome:?}"))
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
