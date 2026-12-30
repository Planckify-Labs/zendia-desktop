// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! IPC loop and Tokio task supervisor for `zendia-download-server`.

use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;
use zendia_download_engine::{
    EngineOptions, FtpOptions, HostLimits, RateLimiter, SmartConnector, TransferControl, TransferOutcome,
    compute_file_checksum, part_file_path, probe_download, resume_file_path, run_download,
};
use zendia_download_protocol::{
    CoreToServer, DownloadErrorKind, DownloadKind, DownloadLifecycleState, DownloadLogEntry, DownloadLogLevel,
    DownloadSpec, LearnedHostCapInfo, NetworkConfigSpec, NetworkTestKind, PROTOCOL_VERSION, ProxyMode, SERVICE_NAME,
    ServerToCore,
};
use zendia_sandbox::{SandboxProfile, enter_sandbox};
use zendia_service::IpcStream;
use zendia_service::{Frame, FrameKind, ServiceConnection};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InitPayload {
    data_dir: String,
    #[serde(default)]
    download_dirs: Vec<String>,
    #[serde(default)]
    helper_dir: Option<String>,
}

struct ActiveJob {
    spec: DownloadSpec,
    filename: Option<String>,
    target_path: Option<PathBuf>,
    control: Option<Arc<TransferControl>>,
    limiter: Arc<RateLimiter>,
}

struct ServerState {
    jobs: HashMap<u64, ActiveJob>,
    global_limiter: Arc<RateLimiter>,
    host_limits: Arc<HostLimits>,
    connector: SmartConnector,
    network: NetworkConfigSpec,
    /// Downloads the kill switch paused; they start again when the bound adapter is back.
    held_by_kill_switch: HashSet<u64>,
}

impl ServerState {
    /// Engine options for one download: its own proxy and adapter on top of the shared network stack, and the
    /// connection settings from Settings -> Downloads.
    fn engine_options(&self, spec: &DownloadSpec) -> EngineOptions {
        let is_ftp = spec.kind == DownloadKind::Ftp || spec.url.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("ftp"));
        let connector = self.connector.scoped_for_spec(spec, is_ftp);
        // Active mode needs the server to reach us directly, which a proxy cannot carry.
        let behind_proxy = spec.proxy.is_some() || !matches!(self.network.proxy_mode, ProxyMode::None);
        let ftp = FtpOptions {
            passive: spec.ftp_passive.unwrap_or(self.network.ftp_passive) || behind_proxy,
            login: spec.auth.clone(),
            ignore_modified: spec.ignore_mtime_on_resume || self.network.ignore_mtime_on_resume,
        };
        EngineOptions {
            connector: Arc::new(connector),
            host_limits: Arc::clone(&self.host_limits),
            max_auto_retries: self.network.max_auto_retries,
            stall_timeout: Duration::from_secs(self.network.stall_timeout_secs.max(2)),
            ftp,
            ..EngineOptions::default()
        }
    }
}

pub fn run(ui_stream: IpcStream) -> Result<(), String> {
    run_with_sandbox(ui_stream, true)
}

pub fn run_with_sandbox(mut ui_stream: IpcStream, enforce_sandbox: bool) -> Result<(), String> {
    let state = Arc::new(Mutex::new(ServerState {
        jobs: HashMap::new(),
        global_limiter: Arc::new(RateLimiter::new(None)),
        host_limits: Arc::new(HostLimits::default()),
        connector: SmartConnector::default(),
        network: NetworkConfigSpec::default(),
        held_by_kill_switch: HashSet::new(),
    }));

    // Handle `hello` and `init` synchronously while single-threaded so Landlock and seccomp apply BEFORE Tokio worker
    // threads or the IPC reader thread are spawned (Landlock only restricts the calling thread and future children).
    let mut deferred_frames = Vec::new();
    let mut sandbox_entered = false;
    while !sandbox_entered {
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
                            json!({
                                "service": SERVICE_NAME,
                                "protocolVersion": PROTOCOL_VERSION,
                            }),
                        ),
                    );
                }
                "init" => match handle_init(&frame.json, &state, enforce_sandbox) {
                    Ok(sandbox_status) => {
                        sandbox_entered = true;
                        let _ = zendia_service::write_frame(
                            &mut ui_stream,
                            &Frame::response_ok(frame.id, json!({ "sandbox": sandbox_status })),
                        );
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

    let runtime = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .map_err(|e| format!("failed to start tokio runtime: {e}"))?,
    );

    let (done_tx, done_rx) = mpsc::channel::<()>();
    let conn_slot: Arc<Mutex<Option<Arc<ServiceConnection>>>> = Arc::new(Mutex::new(None));
    let slot_for_cb = Arc::clone(&conn_slot);
    let rt_for_cb = Arc::clone(&runtime);
    let state_for_cb = Arc::clone(&state);
    let done_for_shutdown = done_tx.clone();
    let done_for_deferred = done_tx.clone();

    let conn = ServiceConnection::start(
        ui_stream,
        "zendia-download-server-ipc",
        move |frame| {
            let Some(conn) = slot_for_cb.lock().unwrap_or_else(|e| e.into_inner()).clone() else {
                return;
            };
            handle_frame(
                &conn,
                &rt_for_cb,
                &state_for_cb,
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
    for frame in deferred_frames {
        handle_frame(
            &conn,
            &runtime,
            &state,
            &done_for_deferred,
            enforce_sandbox && !sandbox_entered,
            frame,
        );
    }
    spawn_adapter_watch(&conn, &runtime, &state);

    let _ = done_rx.recv();
    pause_all_jobs(&state);
    Ok(())
}

fn pause_all_jobs(state: &Mutex<ServerState>) {
    let guard = state.lock().unwrap_or_else(|e| e.into_inner());
    for job in guard.jobs.values() {
        if let Some(ctrl) = &job.control {
            ctrl.request_pause();
        }
    }
}

fn handle_frame(
    conn: &Arc<ServiceConnection>,
    runtime: &Arc<Runtime>,
    state: &Arc<Mutex<ServerState>>,
    done_tx: &mpsc::Sender<()>,
    enforce_sandbox: bool,
    frame: Frame,
) {
    match frame.kind {
        FrameKind::Request => {
            let op = frame.op().unwrap_or_default();
            match op {
                "hello" => {
                    let _ = conn.send(&Frame::response_ok(
                        frame.id,
                        json!({
                            "service": SERVICE_NAME,
                            "protocolVersion": PROTOCOL_VERSION,
                        }),
                    ));
                }
                "init" => match handle_init(&frame.json, state, enforce_sandbox) {
                    Ok(sandbox_status) => {
                        let _ = conn.send(&Frame::response_ok(frame.id, json!({ "sandbox": sandbox_status })));
                    }
                    Err(err) => {
                        let _ = conn.send(&Frame::response_err(frame.id, err));
                    }
                },
                "cmd" => {
                    if let Some(cmd_val) = frame.json.get("cmd").cloned() {
                        match serde_json::from_value::<CoreToServer>(cmd_val) {
                            Ok(cmd) => {
                                dispatch_command(conn, runtime, state, done_tx, cmd);
                                let _ = conn.send(&Frame::response_ok(frame.id, json!({})));
                            }
                            Err(err) => {
                                let _ = conn.send(&Frame::response_err(frame.id, format!("invalid cmd: {err}")));
                            }
                        }
                    } else {
                        let _ = conn.send(&Frame::response_err(frame.id, "missing `cmd` field"));
                    }
                }
                other => {
                    let _ = conn.send(&Frame::response_err(
                        frame.id,
                        format!("unknown DownloadServer request op `{other}`"),
                    ));
                }
            }
        }
        FrameKind::Event => {
            let cmd_res = if frame.op() == Some("cmd") {
                frame
                    .json
                    .get("cmd")
                    .cloned()
                    .ok_or_else(|| "missing `cmd`".to_string())
                    .and_then(|v| serde_json::from_value::<CoreToServer>(v).map_err(|e| e.to_string()))
            } else {
                serde_json::from_value::<CoreToServer>(frame.json).map_err(|e| e.to_string())
            };
            if let Ok(cmd) = cmd_res {
                dispatch_command(conn, runtime, state, done_tx, cmd);
            }
        }
        FrameKind::Response => {}
    }
}

fn handle_init(payload: &Value, state: &Mutex<ServerState>, enforce_sandbox: bool) -> Result<String, String> {
    let parsed: InitPayload =
        serde_json::from_value(payload.clone()).map_err(|e| format!("invalid init payload: {e}"))?;
    let data_dir = PathBuf::from(&parsed.data_dir);
    let state_dir = data_dir.join("download-server");
    let downloads_meta_dir = data_dir.join("downloads");
    let helper_dir = parsed
        .helper_dir
        .map(PathBuf::from)
        .unwrap_or_else(|| data_dir.join("download-helpers"));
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
    let _ = fs::create_dir_all(&downloads_meta_dir);
    let _ = fs::create_dir_all(&helper_dir);
    crate::video::set_root(helper_dir.clone());
    for dir in &download_dirs {
        let _ = fs::create_dir_all(dir);
    }
    crate::video::sweep_leftovers(&helper_dir, &download_dirs);

    // Permit `<dataDir>/downloads` inside Landlock so `host-limits.json` atomic `.tmp` + `rename` succeeds.
    if !download_dirs.contains(&downloads_meta_dir) {
        download_dirs.push(downloads_meta_dir.clone());
    }

    let host_limits = Arc::new(HostLimits::new(Some(downloads_meta_dir.join("host-limits.json"))));
    state.lock().unwrap_or_else(|e| e.into_inner()).host_limits = host_limits;

    if !enforce_sandbox {
        return Ok("Disabled".to_string());
    }

    let profile = SandboxProfile::DownloadServer {
        download_dirs,
        state_dir,
        helper_dir,
    };
    let outcome = enter_sandbox(&profile).map_err(|e| format!("sandbox setup failed: {e}"))?;
    Ok(format!("{outcome:?}"))
}

/// An event sender for work that outlives the command.
fn emitter(conn: &Arc<ServiceConnection>) -> Arc<dyn Fn(ServerToCore) + Send + Sync> {
    let conn = Arc::clone(conn);
    Arc::new(move |ev| emit_event(&conn, ev))
}

fn emit_event(conn: &ServiceConnection, event: ServerToCore) {
    if let Ok(val) = serde_json::to_value(event) {
        let _ = conn.send_event(json!({
            "op": "event",
            "event": val,
        }));
    }
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn dispatch_command(
    conn: &Arc<ServiceConnection>,
    runtime: &Arc<Runtime>,
    state: &Arc<Mutex<ServerState>>,
    done_tx: &mpsc::Sender<()>,
    cmd: CoreToServer,
) {
    match cmd {
        CoreToServer::Start { id, spec } => {
            let existing = if spec.restart_from_scratch {
                state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .jobs
                    .get(&id)
                    .and_then(|j| j.filename.clone())
            } else {
                None
            };
            spawn_download_task(conn, runtime, state, id, *spec, existing);
        }
        CoreToServer::Resume { id, spec } => {
            let (resolved_spec, existing_name) = {
                let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(job) = guard.jobs.get_mut(&id) {
                    if let Some(prev_ctrl) = &job.control {
                        prev_ctrl.request_pause();
                    }
                    if let Some(new_spec) = spec {
                        job.spec = *new_spec;
                    }
                    (Some(job.spec.clone()), job.filename.clone())
                } else {
                    (spec.map(|b| *b), None)
                }
            };
            if let Some(spec) = resolved_spec {
                let resume_name = existing_name.or_else(|| match &spec.filename {
                    zendia_download_protocol::FilenameChoice::Explicit(n) if !n.is_empty() => Some(n.clone()),
                    _ => None,
                });
                spawn_download_task(conn, runtime, state, id, spec, resume_name);
            } else {
                emit_event(
                    conn,
                    ServerToCore::Failed {
                        id,
                        kind: DownloadErrorKind::Other,
                        message: "Cannot resume unknown download without DownloadSpec".to_string(),
                        retryable: true,
                        retry_at_unix: None,
                    },
                );
            }
        }
        CoreToServer::Pause { id } => {
            if crate::archive::is_running(id) {
                crate::video::pause(id);
            }
            let had_active = {
                let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(job) = guard.jobs.get_mut(&id)
                    && let Some(ctrl) = job.control.take()
                {
                    ctrl.request_pause();
                    true
                } else {
                    false
                }
            };
            if !had_active {
                emit_event(
                    conn,
                    ServerToCore::StateChanged {
                        id,
                        state: DownloadLifecycleState::Paused,
                    },
                );
            }
        }
        CoreToServer::Cancel { id } => {
            // A video job or an archive job stops through its flag.
            crate::archive::cancel(id);
            let cleanup_info = {
                let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(job) = guard.jobs.get_mut(&id) {
                    if let Some(ctrl) = job.control.take() {
                        ctrl.request_cancel();
                        None
                    } else {
                        Some((PathBuf::from(&job.spec.target_folder), job.filename.clone()))
                    }
                } else {
                    None
                }
            };
            if let Some((dir, maybe_name)) = cleanup_info {
                if let Some(name) = maybe_name {
                    remove_sidecars_sync(&dir, &name);
                }
                emit_event(
                    conn,
                    ServerToCore::StateChanged {
                        id,
                        state: DownloadLifecycleState::Cancelled,
                    },
                );
            }
        }
        CoreToServer::StopKeep { id } => {
            if crate::archive::is_running(id) {
                crate::video::stop_keep(id);
            }
            let guard = state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(job) = guard.jobs.get(&id)
                && let Some(ctrl) = &job.control
            {
                ctrl.request_stop_keep();
            }
        }
        CoreToServer::Remove { id, delete_file } => {
            let removed = {
                let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                guard.jobs.remove(&id)
            };
            if let Some(job) = removed {
                if let Some(ctrl) = job.control {
                    ctrl.request_cancel();
                }
                let dir = PathBuf::from(&job.spec.target_folder);
                if let Some(name) = &job.filename {
                    remove_sidecars_sync(&dir, name);
                    if delete_file {
                        let _ = fs::remove_file(dir.join(name));
                    }
                }
                if delete_file && let Some(path) = job.target_path {
                    let _ = fs::remove_file(path);
                }
            }
        }
        CoreToServer::Verify {
            id,
            algorithm,
            expected,
        } => {
            let maybe_path = {
                let guard = state.lock().unwrap_or_else(|e| e.into_inner());
                guard.jobs.get(&id).and_then(|j| {
                    j.target_path.clone().or_else(|| {
                        j.filename
                            .as_ref()
                            .map(|n| PathBuf::from(&j.spec.target_folder).join(n))
                    })
                })
            };
            if let Some(path) = maybe_path {
                let conn = Arc::clone(conn);
                runtime.spawn(async move {
                    emit_event(
                        &conn,
                        ServerToCore::StateChanged {
                            id,
                            state: DownloadLifecycleState::Verifying,
                        },
                    );
                    match compute_file_checksum(&path, algorithm).await {
                        Ok(hex) => {
                            let expected_clean = expected.as_deref().map(str::trim).filter(|s| !s.is_empty());
                            if let Some(want) = expected_clean
                                && !hex.eq_ignore_ascii_case(want)
                            {
                                let reason = format!(
                                    "{} checksum mismatch (expected {want}, got {hex})",
                                    algorithm.display_name()
                                );
                                emit_event(
                                    &conn,
                                    ServerToCore::Log {
                                        id,
                                        entry: DownloadLogEntry {
                                            timestamp_unix: now_unix(),
                                            level: DownloadLogLevel::Error,
                                            message: reason.clone(),
                                        },
                                    },
                                );
                                emit_event(
                                    &conn,
                                    ServerToCore::StateChanged {
                                        id,
                                        state: DownloadLifecycleState::Damaged { reason },
                                    },
                                );
                            } else {
                                emit_event(
                                    &conn,
                                    ServerToCore::Log {
                                        id,
                                        entry: DownloadLogEntry {
                                            timestamp_unix: now_unix(),
                                            level: DownloadLogLevel::Info,
                                            message: format!("Verified {}: {hex}", algorithm.display_name()),
                                        },
                                    },
                                );
                                let size = tokio::fs::metadata(&path).await.map(|m| m.len()).unwrap_or(0);
                                emit_event(
                                    &conn,
                                    ServerToCore::Finished {
                                        id,
                                        target_path: path.to_string_lossy().into_owned(),
                                        filename: path
                                            .file_name()
                                            .map(|s| s.to_string_lossy().into_owned())
                                            .unwrap_or_default(),
                                        total_bytes: size,
                                        digest: Some((algorithm, hex)),
                                    },
                                );
                            }
                        }
                        Err(err) => {
                            emit_event(
                                &conn,
                                ServerToCore::Failed {
                                    id,
                                    kind: err.kind,
                                    message: err.message,
                                    retryable: false,
                                    retry_at_unix: None,
                                },
                            );
                        }
                    }
                });
            }
        }
        CoreToServer::SetLimits {
            global_bytes_per_sec,
            per_download,
        } => {
            let guard = state.lock().unwrap_or_else(|e| e.into_inner());
            guard.global_limiter.set_limit(global_bytes_per_sec);
            for (dl_id, limit) in per_download {
                if let Some(job) = guard.jobs.get(&dl_id) {
                    job.limiter.set_limit(limit);
                }
            }
        }
        CoreToServer::UpdateOptions {
            id,
            max_connections,
            speed_limit,
            headers,
        } => {
            let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(job) = guard.jobs.get_mut(&id) {
                if let Some(mc) = max_connections {
                    let clamped = mc.clamp(1, 128);
                    job.spec.max_connections = clamped;
                    if let Some(ctrl) = &job.control {
                        ctrl.set_max_connections(clamped);
                    }
                }
                if let Some(limit_choice) = speed_limit {
                    let opt = limit_choice.filter(|&v| v > 0);
                    job.spec.speed_limit_bytes_per_sec = opt;
                    job.limiter.set_limit(opt);
                }
                if let Some(hdrs) = headers {
                    job.spec.extra_headers = hdrs;
                }
            }
        }
        CoreToServer::Probe { request_id, spec } => {
            let opts = state.lock().unwrap_or_else(|e| e.into_inner()).engine_options(&spec);
            let conn = Arc::clone(conn);
            runtime.spawn(async move {
                match probe_download(request_id, &spec, &opts).await {
                    Ok(ev) => emit_event(&conn, ev),
                    Err(err) => emit_event(
                        &conn,
                        ServerToCore::ProbeFailed {
                            request_id,
                            kind: err.kind,
                            message: err.message,
                        },
                    ),
                }
            });
        }
        CoreToServer::SetNetworkConfig { config } => {
            {
                let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                guard.connector.apply_network_config(&config);
                guard.network = *config;
            }
            emit_network_status(conn, state);
        }
        CoreToServer::RefreshNetworkAdapters => {
            let monitor = state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .connector
                .adapter_monitor()
                .clone();
            monitor.refresh_from_os();
            emit_network_status(conn, state);
        }
        CoreToServer::ClearLearnedHostLimit { host } => {
            let limits = Arc::clone(&state.lock().unwrap_or_else(|e| e.into_inner()).host_limits);
            limits.clear(host.as_deref());
            emit_network_status(conn, state);
        }
        CoreToServer::TestArchive { id, job } => {
            let conn = Arc::clone(conn);
            crate::archive::spawn(runtime, id, *job, false, move |ev| emit_event(&conn, ev));
        }
        CoreToServer::ExtractArchive { id, job } => {
            let conn = Arc::clone(conn);
            crate::archive::spawn(runtime, id, *job, true, move |ev| emit_event(&conn, ev));
        }
        CoreToServer::CancelArchive { id } => crate::archive::cancel(id),
        CoreToServer::Expand {
            request_id,
            spec,
            limits,
        } => {
            let opts = state.lock().unwrap_or_else(|e| e.into_inner()).engine_options(&spec);
            crate::grabber::expand(runtime, request_id, *spec, limits, opts, emitter(conn));
        }
        CoreToServer::LookUp { request_id, spec } => {
            let opts = state.lock().unwrap_or_else(|e| e.into_inner()).engine_options(&spec);
            crate::grabber::look_up(runtime, request_id, *spec, opts, emitter(conn));
        }
        CoreToServer::ListRemoteZip { request_id, spec } => {
            let opts = state.lock().unwrap_or_else(|e| e.into_inner()).engine_options(&spec);
            crate::grabber::list_zip(runtime, request_id, *spec, opts, emitter(conn));
        }
        CoreToServer::FetchRemoteZip {
            id,
            spec,
            indexes,
            dest,
            passwords,
        } => {
            let opts = state.lock().unwrap_or_else(|e| e.into_inner()).engine_options(&spec);
            crate::grabber::fetch_zip(runtime, id, *spec, indexes, dest, passwords, opts, emitter(conn));
        }
        CoreToServer::SetClickNLoad { enabled } => {
            crate::grabber::set_click_n_load(runtime, enabled, emitter(conn));
        }
        CoreToServer::HelpersStatus { own } => {
            crate::video::set_own(own.into_iter().map(|(k, v)| (k, PathBuf::from(v))).collect());
            let helpers = crate::helpers::status(&crate::video::helpers_root(), &crate::video::own());
            emit_event(conn, ServerToCore::Helpers { helpers });
        }
        CoreToServer::InstallHelper { name, version } => {
            let opts = state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .engine_options(&DownloadSpec::new(String::new(), String::new()));
            runtime.spawn(crate::helpers::install(
                crate::video::helpers_root(),
                name,
                version,
                opts,
                emitter(conn),
            ));
        }
        CoreToServer::RollBackHelper { name } => {
            let root = crate::video::helpers_root();
            match root.roll_back(&name) {
                Ok(Some(v)) => emit_event(conn, ServerToCore::HelperInstalled { name, version: v }),
                Ok(None) => emit_event(
                    conn,
                    ServerToCore::HelperFailed {
                        name,
                        message: "there is no earlier version".into(),
                    },
                ),
                Err(e) => emit_event(
                    conn,
                    ServerToCore::HelperFailed {
                        name,
                        message: e.to_string(),
                    },
                ),
            }
        }
        CoreToServer::CheckHelperUpdates => {
            let opts = state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .engine_options(&DownloadSpec::new(String::new(), String::new()));
            runtime.spawn(crate::helpers::check_updates(
                crate::video::helpers_root(),
                opts,
                emitter(conn),
            ));
        }
        CoreToServer::ResolveVideo {
            request_id,
            url,
            cookies,
            options,
            flat,
        } => crate::video::resolve(runtime, request_id, url, cookies, *options, flat, emitter(conn)),
        CoreToServer::DebridCheck {
            request_id,
            service,
            secret,
        } => {
            let opts = state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .engine_options(&DownloadSpec::new(String::new(), String::new()));
            crate::debrid::check(runtime, request_id, service, secret, opts, emitter(conn));
        }
        CoreToServer::DebridDeviceStart { request_id, service } => {
            let opts = state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .engine_options(&DownloadSpec::new(String::new(), String::new()));
            crate::debrid::device_sign_in(runtime, request_id, service, opts, emitter(conn));
        }
        CoreToServer::DebridDeviceCancel { request_id } => crate::debrid::cancel_sign_in(request_id),
        CoreToServer::DebridPasswordSignIn {
            request_id,
            service,
            login,
            password,
        } => {
            let opts = state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .engine_options(&DownloadSpec::new(String::new(), String::new()));
            crate::debrid::password_sign_in(runtime, request_id, service, login, password, opts, emitter(conn));
        }
        CoreToServer::StartDebridTorrent { id, job } => {
            let opts = state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .engine_options(&DownloadSpec::new(job.magnet.clone(), job.folder.clone()));
            crate::debrid::start_torrent(runtime, id, *job, opts, emitter(conn));
        }
        CoreToServer::CheckGallery { request_id, url } => {
            crate::gallery::check(runtime, request_id, url, emitter(conn));
        }
        CoreToServer::StartGallery { id, job } => crate::gallery::start(runtime, id, *job, emitter(conn)),
        CoreToServer::StartVideo { id, job } => {
            let opts = state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .engine_options(&DownloadSpec::new(job.url.clone(), job.folder.clone()));
            crate::video::start(runtime, id, *job, opts, emitter(conn));
        }
        CoreToServer::RepairRanges {
            id,
            spec,
            path,
            ranges,
            validator,
        } => {
            let opts = state.lock().unwrap_or_else(|e| e.into_inner()).engine_options(&spec);
            let conn = Arc::clone(conn);
            let flag = crate::archive::repair_flag(id);
            runtime.spawn(async move {
                let result = zendia_download_engine::transfer::repair_ranges(
                    &spec,
                    &opts,
                    Path::new(&path),
                    &ranges,
                    validator.as_deref(),
                    &flag,
                )
                .await;
                crate::archive::repair_done(id, &flag);
                emit_event(
                    &conn,
                    match result {
                        Ok(bytes) => ServerToCore::Repaired { id, bytes },
                        Err(e) => ServerToCore::RepairFailed { id, message: e.message },
                    },
                );
            });
        }
        CoreToServer::TestNetwork { request_id, kind } => {
            let base = state.lock().unwrap_or_else(|e| e.into_inner()).connector.clone();
            let conn = Arc::clone(conn);
            runtime.spawn(async move {
                let result = run_network_test(&base, request_id, kind).await;
                emit_event(&conn, result);
            });
        }
        CoreToServer::Shutdown => {
            pause_all_jobs(state);
            let _ = done_tx.send(());
        }
    }
}

fn spawn_download_task(
    conn: &Arc<ServiceConnection>,
    runtime: &Arc<Runtime>,
    state: &Arc<Mutex<ServerState>>,
    id: u64,
    spec: DownloadSpec,
    existing_filename: Option<String>,
) {
    let control = Arc::new(TransferControl::new());
    let (global_limiter, dl_limiter, base_opts, known_name) = {
        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(prev) = guard.jobs.get_mut(&id)
            && let Some(prev_ctrl) = prev.control.take()
        {
            prev_ctrl.request_pause();
        }
        let limiter = Arc::new(RateLimiter::new(spec.speed_limit_bytes_per_sec));
        let inherited_name = existing_filename.or_else(|| guard.jobs.get(&id).and_then(|j| j.filename.clone()));
        guard.jobs.insert(
            id,
            ActiveJob {
                spec: spec.clone(),
                filename: inherited_name.clone(),
                target_path: None,
                control: Some(Arc::clone(&control)),
                limiter: Arc::clone(&limiter),
            },
        );
        guard.held_by_kill_switch.remove(&id);
        (
            Arc::clone(&guard.global_limiter),
            limiter,
            guard.engine_options(&spec),
            inherited_name,
        )
    };

    let conn_clone = Arc::clone(conn);
    let state_clone = Arc::clone(state);
    let ctrl_for_task = Arc::clone(&control);
    runtime.spawn(async move {
        let opts = EngineOptions {
            global_limiter: Some(global_limiter),
            download_limiter: Some(dl_limiter),
            progress_interval: Duration::from_millis(200),
            ..base_opts
        };
        let state_for_ev = Arc::clone(&state_clone);
        let conn_for_ev = Arc::clone(&conn_clone);
        let res = run_download(
            id,
            &spec,
            known_name.as_deref(),
            Arc::clone(&ctrl_for_task),
            &opts,
            move |ev| {
                if let ServerToCore::Probed { filename, .. } = &ev {
                    let mut guard = state_for_ev.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(job) = guard.jobs.get_mut(&id) {
                        job.filename = Some(filename.clone());
                    }
                }
                emit_event(&conn_for_ev, ev);
            },
        )
        .await;

        match res {
            Ok(TransferOutcome::Completed {
                target_path, filename, ..
            }) => {
                let mut guard = state_clone.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(job) = guard.jobs.get_mut(&id) {
                    job.filename = Some(filename);
                    job.target_path = Some(target_path);
                    if job.control.as_ref().is_some_and(|c| Arc::ptr_eq(c, &ctrl_for_task)) {
                        job.control = None;
                    }
                }
            }
            Ok(TransferOutcome::Paused { filename, .. }) => {
                let mut guard = state_clone.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(job) = guard.jobs.get_mut(&id) {
                    if !filename.is_empty() {
                        job.filename = Some(filename);
                    }
                    if job.control.as_ref().is_some_and(|c| Arc::ptr_eq(c, &ctrl_for_task)) {
                        job.control = None;
                    }
                }
            }
            Ok(TransferOutcome::Cancelled) => {
                let mut guard = state_clone.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(job) = guard.jobs.get_mut(&id)
                    && job.control.as_ref().is_some_and(|c| Arc::ptr_eq(c, &ctrl_for_task))
                {
                    job.control = None;
                }
            }
            Err(err) => {
                {
                    let mut guard = state_clone.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(job) = guard.jobs.get_mut(&id)
                        && job.control.as_ref().is_some_and(|c| Arc::ptr_eq(c, &ctrl_for_task))
                    {
                        job.control = None;
                    }
                }
                // `run_download` already emitted `StateChanged { Damaged }` when `err.kind == Damaged`; only emit
                // `Failed` for non-Damaged errors so `Damaged` status is preserved on the row.
                if !matches!(
                    err.kind,
                    DownloadErrorKind::Damaged | DownloadErrorKind::ChecksumMismatch
                ) {
                    emit_event(
                        &conn_clone,
                        ServerToCore::Failed {
                            id,
                            kind: err.kind,
                            message: err.message,
                            retryable: err.retryable,
                            retry_at_unix: None,
                        },
                    );
                }
            }
        }
    });
}

fn remove_sidecars_sync(dir: &Path, filename: &str) {
    let _ = fs::remove_file(part_file_path(dir, filename));
    let _ = fs::remove_file(resume_file_path(dir, filename));
}

/// Reports adapters, the bound adapter's state and the learned host limits to the core.
fn emit_network_status(conn: &ServiceConnection, state: &Mutex<ServerState>) {
    let (monitor, limits) = {
        let guard = state.lock().unwrap_or_else(|e| e.into_inner());
        (
            guard.connector.adapter_monitor().clone(),
            Arc::clone(&guard.host_limits),
        )
    };
    let (adapters, bound_interface, bound_interface_up, reason) = monitor.status_snapshot();
    let learned_hosts = limits
        .snapshot()
        .into_iter()
        .map(|(host, entry)| LearnedHostCapInfo {
            host,
            limit: entry.limit,
            expires_at_unix: entry.expires_at_unix,
        })
        .collect();
    emit_event(
        conn,
        ServerToCore::NetworkStatus {
            adapters,
            bound_interface,
            bound_interface_up,
            reason,
            learned_hosts,
        },
    );
}

/// Watches the network adapters. When the bound adapter goes away with the kill switch on, every running download
/// is paused with the reason in its log, and started again once the adapter is back.
fn spawn_adapter_watch(conn: &Arc<ServiceConnection>, runtime: &Arc<Runtime>, state: &Arc<Mutex<ServerState>>) {
    let conn = Arc::clone(conn);
    let state = Arc::clone(state);
    let rt = Arc::clone(runtime);
    runtime.spawn(async move {
        let monitor = state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .connector
            .adapter_monitor()
            .clone();
        let mut was_up = true;
        loop {
            tokio::select! {
                _ = monitor.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(2)) => {
                    monitor.refresh_from_os();
                }
            }
            let (_, bound, up, reason) = monitor.status_snapshot();
            let kill_switch = state.lock().unwrap_or_else(|e| e.into_inner()).network.kill_switch;
            if bound.is_some() && kill_switch && was_up && !up {
                let reason = reason.unwrap_or_else(|| "The bound network adapter went away".to_string());
                hold_running_downloads(&conn, &state, &reason);
            } else if (!was_up && up) || bound.is_none() || !kill_switch {
                release_held_downloads(&conn, &rt, &state);
            }
            if was_up != up {
                emit_network_status(&conn, &state);
            }
            was_up = up;
        }
    });
}

fn hold_running_downloads(conn: &ServiceConnection, state: &Mutex<ServerState>, reason: &str) {
    let held: Vec<u64> = {
        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
        let ids: Vec<u64> = guard
            .jobs
            .iter_mut()
            .filter_map(|(id, job)| {
                let ctrl = job.control.take()?;
                ctrl.request_pause();
                Some(*id)
            })
            .collect();
        guard.held_by_kill_switch.extend(ids.iter().copied());
        ids
    };
    for id in held {
        emit_event(
            conn,
            ServerToCore::Log {
                id,
                entry: DownloadLogEntry {
                    timestamp_unix: now_unix(),
                    level: DownloadLogLevel::Warning,
                    message: format!("{reason}. Paused until it is back."),
                },
            },
        );
    }
}

fn release_held_downloads(conn: &Arc<ServiceConnection>, runtime: &Arc<Runtime>, state: &Arc<Mutex<ServerState>>) {
    let to_resume: Vec<(u64, DownloadSpec, Option<String>)> = {
        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
        let held: Vec<u64> = guard.held_by_kill_switch.drain().collect();
        held.into_iter()
            .filter_map(|id| guard.jobs.get(&id).map(|j| (id, j.spec.clone(), j.filename.clone())))
            .collect()
    };
    for (id, spec, name) in to_resume {
        emit_event(
            conn,
            ServerToCore::Log {
                id,
                entry: DownloadLogEntry {
                    timestamp_unix: now_unix(),
                    level: DownloadLogLevel::Info,
                    message: "The network adapter is back. Resuming.".to_string(),
                },
            },
        );
        spawn_download_task(conn, runtime, state, id, spec, name);
    }
}

/// Runs a DNS or proxy check from Settings and says how it went.
async fn run_network_test(base: &SmartConnector, request_id: u64, kind: NetworkTestKind) -> ServerToCore {
    let started = Instant::now();
    match kind {
        NetworkTestKind::Dns {
            config,
            bound_interface,
            test_host,
        } => {
            let resolver = base.dns_resolver().with_config(*config);
            let host = test_host
                .filter(|h| !h.trim().is_empty())
                .unwrap_or_else(|| "example.com".to_string());
            match resolver
                .resolve(&host, bound_interface.as_deref(), Duration::from_secs(8))
                .await
            {
                Ok(ips) => ServerToCore::NetworkTestResult {
                    request_id,
                    is_dns: true,
                    ok: true,
                    latency_ms: Some(started.elapsed().as_millis() as u64),
                    detail: format!(
                        "{host} is {}",
                        ips.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ")
                    ),
                },
                Err(err) => ServerToCore::NetworkTestResult {
                    request_id,
                    is_dns: true,
                    ok: false,
                    latency_ms: None,
                    detail: err.message,
                },
            }
        }
        NetworkTestKind::Proxy { config, test_url } => {
            let connector = base.with_network_config(&config);
            let url = test_url
                .filter(|u| !u.trim().is_empty())
                .unwrap_or_else(|| "https://example.com/".to_string());
            let mut spec = DownloadSpec::new(url.clone(), std::env::temp_dir().to_string_lossy().to_string());
            spec.restart_from_scratch = true;
            let opts = EngineOptions {
                connector: Arc::new(connector),
                max_auto_retries: 0,
                ..EngineOptions::default()
            };
            match probe_download(request_id, &spec, &opts).await {
                Ok(_) => ServerToCore::NetworkTestResult {
                    request_id,
                    is_dns: false,
                    ok: true,
                    latency_ms: Some(started.elapsed().as_millis() as u64),
                    detail: format!("Reached {url}"),
                },
                Err(err) => ServerToCore::NetworkTestResult {
                    request_id,
                    is_dns: false,
                    ok: false,
                    latency_ms: None,
                    detail: err.message,
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use zendia_download_lab::{LabServer, expected_virtual_bytes};
    use zendia_download_protocol::ChecksumAlgorithm;
    use zendia_service::verify_service_handshake;

    #[test]
    fn an_archive_is_tested_repaired_from_its_server_and_extracted_over_ipc() {
        use zendia_download_extract::zip::build::{Item, zip};
        use zendia_download_protocol::archive::ArchiveJob;

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let server = rt.block_on(LabServer::start("127.0.0.1:0", None)).unwrap();
        let dir = std::env::temp_dir().join(format!("zdl-archive-ipc-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let dl_dir = dir.join("downloads");
        fs::create_dir_all(&dl_dir).unwrap();

        // Stored, so that byte 45 000 falls inside b.bin.
        let b_data: Vec<u8> = (0..60_000u32).map(|i| (i % 251) as u8).collect();
        let good = zip(
            &[
                Item {
                    deflate: false,
                    ..Item::file("pack/a.bin", &[1u8; 40_000])
                },
                Item {
                    deflate: false,
                    ..Item::file("pack/b.bin", &b_data)
                },
                Item::file("pack/c.txt", b"third"),
            ],
            false,
        );
        server.add_file("/pack.zip", good.clone(), "application/zip");
        let mut hurt = good.clone();
        hurt[45_000] ^= 0xFF;
        let path = dl_dir.join("pack.zip");
        fs::write(&path, &hurt).unwrap();

        let (ui_sock, srv_sock) = zendia_service::ipc_pair().unwrap();
        std::thread::spawn(move || {
            let _ = run_with_sandbox(srv_sock, false);
        });
        let (ev_tx, ev_rx) = mpsc::channel::<ServerToCore>();
        let client = ServiceConnection::start(
            ui_sock,
            "test-archive-ui",
            move |frame| {
                if let Some(ev_val) = frame.json.get("event").cloned()
                    && let Ok(ev) = serde_json::from_value::<ServerToCore>(ev_val)
                {
                    let _ = ev_tx.send(ev);
                }
            },
            || {},
        )
        .unwrap();
        verify_service_handshake(&client, SERVICE_NAME, PROTOCOL_VERSION).unwrap();
        client
            .request_sync(
                json!({"op": "init", "dataDir": dir.join("profile").to_string_lossy(), "downloadDirs": [dl_dir.to_string_lossy()]}),
                Vec::new(),
                Duration::from_secs(5),
            )
            .unwrap();
        let send = |cmd: CoreToServer| client.send_event(json!({"op": "cmd", "cmd": cmd})).unwrap();
        let wait = |pred: &dyn Fn(&ServerToCore) -> bool| loop {
            let ev = ev_rx.recv_timeout(Duration::from_secs(10)).expect("an event");
            if pred(&ev) {
                return ev;
            }
        };
        let job = ArchiveJob {
            path: path.to_string_lossy().into_owned(),
            ..ArchiveJob::default()
        };

        send(CoreToServer::TestArchive {
            id: 7,
            job: Box::new(job.clone()),
        });
        let ServerToCore::ArchiveTested { damaged, .. } = wait(&|e| matches!(e, ServerToCore::ArchiveTested { .. }))
        else {
            unreachable!()
        };
        assert_eq!(damaged.len(), 1);
        assert_eq!(damaged[0].name, "pack/b.bin");

        server.clear_requests();
        let spec = DownloadSpec::new(server.url("/pack.zip"), dl_dir.to_string_lossy());
        send(CoreToServer::RepairRanges {
            id: 7,
            spec: Box::new(spec),
            path: job.path.clone(),
            ranges: vec![(damaged[0].start, damaged[0].end)],
            validator: None,
        });
        let repaired = wait(&|e| matches!(e, ServerToCore::Repaired { .. } | ServerToCore::RepairFailed { .. }));
        assert_eq!(
            repaired,
            ServerToCore::Repaired {
                id: 7,
                bytes: damaged[0].end - damaged[0].start
            }
        );
        let ranges: Vec<String> = server
            .requests()
            .iter()
            .filter_map(|r| r.header("range").map(str::to_string))
            .collect();
        assert_eq!(
            ranges,
            vec![format!("bytes={}-{}", damaged[0].start, damaged[0].end - 1)]
        );
        assert_eq!(fs::read(&path).unwrap(), good);

        send(CoreToServer::TestArchive {
            id: 7,
            job: Box::new(job.clone()),
        });
        let ok = wait(&|e| matches!(e, ServerToCore::ArchiveTested { .. }));
        assert!(matches!(ok, ServerToCore::ArchiveTested { ref damaged, .. } if damaged.is_empty()));

        let mut extract = job.clone();
        extract.dest = dl_dir.join("out").to_string_lossy().into_owned();
        extract.delete_after = true;
        send(CoreToServer::ExtractArchive {
            id: 7,
            job: Box::new(extract),
        });
        let ServerToCore::Extracted { result, .. } =
            wait(&|e| matches!(e, ServerToCore::Extracted { .. } | ServerToCore::ArchiveFailed { .. }))
        else {
            panic!("extraction failed")
        };
        assert_eq!(result.files, 3);
        assert_eq!(fs::read(dl_dir.join("out/pack/c.txt")).unwrap(), b"third");
        assert!(!path.exists(), "the archive was removed afterwards");
        let _ = client.send_event(json!({"op": "cmd", "cmd": CoreToServer::Shutdown}));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn download_server_handshake_multi_conn_pause_resume_and_verify_over_ipc() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let server = rt.block_on(LabServer::start("127.0.0.1:0", None)).unwrap();

        let root = if Path::new("/dev/shm").is_dir() {
            PathBuf::from("/dev/shm")
        } else {
            std::env::temp_dir()
        };
        let dir = root.join(format!("zdl-d1-server-ipc-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let data_dir = dir.join("profile");
        let dl_dir = dir.join("downloads");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&dl_dir).unwrap();

        let (ui_sock, srv_sock) = zendia_service::ipc_pair().unwrap();
        let srv_thread = std::thread::spawn(move || {
            run_with_sandbox(srv_sock, false).unwrap();
        });

        let (ev_tx, ev_rx) = mpsc::channel::<ServerToCore>();
        let client = ServiceConnection::start(
            ui_sock,
            "test-dl-ui",
            move |frame| {
                if let Some(ev_val) = frame.json.get("event").cloned()
                    && let Ok(ev) = serde_json::from_value::<ServerToCore>(ev_val)
                {
                    let _ = ev_tx.send(ev);
                }
            },
            || {},
        )
        .unwrap();

        let info = verify_service_handshake(&client, SERVICE_NAME, PROTOCOL_VERSION).unwrap();
        assert_eq!(info.service, SERVICE_NAME);

        let init_reply = client
            .request_sync(
                json!({
                    "op": "init",
                    "dataDir": data_dir.to_string_lossy(),
                    "downloadDirs": [dl_dir.to_string_lossy()],
                }),
                Vec::new(),
                Duration::from_secs(5),
            )
            .unwrap();
        assert_eq!(init_reply.json.get("ok").and_then(Value::as_bool), Some(true));

        let size = 1024 * 1024usize;
        let spec = DownloadSpec::new(
            server.url(&format!("/gen/{size}/ipc-test.bin?slow=300000")),
            dl_dir.to_string_lossy(),
        )
        .with_max_connections(4);

        client
            .send_event(json!({
                "op": "cmd",
                "cmd": CoreToServer::Start { id: 42, spec: Box::new(spec.clone()) }
            }))
            .unwrap();

        let mut saw_progress = false;
        while let Ok(ev) = ev_rx.recv_timeout(Duration::from_secs(5)) {
            if let ServerToCore::Progress {
                bytes_received,
                segments,
                ..
            } = ev
                && bytes_received > 0
                && !segments.is_empty()
            {
                saw_progress = true;
                break;
            }
        }
        assert!(saw_progress, "expected multi-segment progress event before pause");

        client
            .send_event(json!({
                "op": "cmd",
                "cmd": CoreToServer::Pause { id: 42 }
            }))
            .unwrap();

        let mut saw_paused = false;
        while let Ok(ev) = ev_rx.recv_timeout(Duration::from_secs(5)) {
            if matches!(
                ev,
                ServerToCore::StateChanged {
                    id: 42,
                    state: DownloadLifecycleState::Paused
                }
            ) {
                saw_paused = true;
                break;
            }
        }
        assert!(saw_paused, "expected Paused state event");

        client
            .send_event(json!({
                "op": "cmd",
                "cmd": CoreToServer::Resume { id: 42, spec: Some(Box::new(spec)) }
            }))
            .unwrap();

        let mut finished_path = None;
        while let Ok(ev) = ev_rx.recv_timeout(Duration::from_secs(15)) {
            if let ServerToCore::Finished {
                id: 42, target_path, ..
            } = ev
            {
                finished_path = Some(target_path);
                break;
            }
        }
        let path = finished_path.expect("expected Finished event after resume");
        let expected_bytes = expected_virtual_bytes(0, size, 0x00);
        assert_eq!(fs::read(&path).unwrap(), expected_bytes);

        // Exercise manual `Verify` command on completed file (mismatch -> Damaged).
        client
            .send_event(json!({
                "op": "cmd",
                "cmd": CoreToServer::Verify {
                    id: 42,
                    algorithm: ChecksumAlgorithm::Sha256,
                    expected: Some("0000000000000000".to_string()),
                }
            }))
            .unwrap();

        let mut saw_damaged = false;
        while let Ok(ev) = ev_rx.recv_timeout(Duration::from_secs(5)) {
            if matches!(
                ev,
                ServerToCore::StateChanged {
                    id: 42,
                    state: DownloadLifecycleState::Damaged { .. }
                }
            ) {
                saw_damaged = true;
                break;
            }
        }
        assert!(saw_damaged, "expected Damaged state event on checksum mismatch");

        client
            .send_event(json!({
                "op": "cmd",
                "cmd": CoreToServer::Shutdown
            }))
            .unwrap();
        drop(client);
        srv_thread.join().unwrap();
        let _ = fs::remove_dir_all(&dir);
    }
}
