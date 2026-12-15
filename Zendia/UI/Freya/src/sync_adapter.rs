/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Supervision, OS keyring brokering, and IPC adapter for the sandboxed `zendia-sync-server` process.

use crate::hub_adapter::HubTabAdapter;
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::commands::{Command, CommandError, CommandResult};
use zendia_browser_core::download_prefs::SecretStore;
use zendia_browser_core::model::ServiceStatus;
use zendia_browser_core::settings::SettingsGroupId;
use zendia_browser_core::stub::StubBackend;
use zendia_browser_core::sync::{SyncEndpoints, SyncEnginesConfig, SyncedWebExtStorage};
use zendia_browser_core::sync_source::SyncSource;
use zendia_service::{Frame, ServiceConnection, find_service_executable, spawn_service, verify_service_handshake};
use zendia_sync_protocol::{CoreToSync, FXA_WEBCHANNEL_ID, SYNC_PROTOCOL_VERSION, SYNC_SERVICE_NAME, SyncToCore};

const SYNC_BIN_NAME: &str = "zendia-sync-server";

/// UI-thread supervision events emitted by [`SyncAdapter`].
#[derive(Debug)]
pub enum SyncUiEvent {
    ServiceDisconnected { reason: String, uptime: Duration },
}

struct LiveSyncService {
    conn: Option<Arc<ServiceConnection>>,
    child: Option<Child>,
    shutting_down: bool,
    generation: u64,
    started_at: Option<Instant>,
}

/// Supervises `zendia-sync-server`, brokers OS keyring requests, bridges FxA WebChannel messages, and implements
/// [`SyncSource`] for [`StubBackend`].
pub struct SyncAdapter {
    core: Arc<StubBackend>,
    hub_adapter: Arc<HubTabAdapter>,
    secrets: Arc<dyn SecretStore>,
    state_dir: PathBuf,
    extensions_dir: PathBuf,
    endpoints: SyncEndpoints,
    tx_ui: async_channel::Sender<SyncUiEvent>,
    rx_ui: async_channel::Receiver<SyncUiEvent>,
    live: Mutex<LiveSyncService>,
    /// Itself, for the account's push messages, which arrive on the push service's thread.
    me: std::sync::Weak<SyncAdapter>,
    account_push_connected: std::sync::atomic::AtomicBool,
}

impl SyncAdapter {
    pub fn new(
        core: Arc<StubBackend>,
        hub_adapter: Arc<HubTabAdapter>,
        secrets: Arc<dyn SecretStore>,
        state_dir: PathBuf,
        extensions_dir: PathBuf,
    ) -> Arc<Self> {
        let (tx_ui, rx_ui) = async_channel::unbounded();
        Arc::new_cyclic(|me| Self {
            core,
            hub_adapter,
            secrets,
            state_dir,
            extensions_dir,
            endpoints: SyncEndpoints::from_env(),
            tx_ui,
            rx_ui,
            live: Mutex::new(LiveSyncService {
                conn: None,
                child: None,
                shutting_down: false,
                generation: 0,
                started_at: None,
            }),
            me: me.clone(),
            account_push_connected: std::sync::atomic::AtomicBool::new(false),
        })
    }

    pub fn receiver(&self) -> async_channel::Receiver<SyncUiEvent> {
        self.rx_ui.clone()
    }

    /// Spawns (or respawns) `zendia-sync-server`, verifies the handshake, and initializes its sandbox.
    pub fn start(self: &Arc<Self>) -> Result<(), String> {
        self.stop_child(false);
        let _ = fs::create_dir_all(&self.state_dir);
        self.core.feed_sync_service_status(ServiceStatus::Starting);

        let exe_path = find_service_executable(SYNC_BIN_NAME, Some("ZENDIA_SYNC_SERVER")).map_err(|e| {
            let msg = format!("unable to locate `{SYNC_BIN_NAME}`: {e}");
            self.core.feed_sync_service_status(ServiceStatus::Stopped {
                reason: Some(msg.clone()),
            });
            msg
        })?;
        let spawned = spawn_service(&exe_path, &[], false).map_err(|e| {
            let msg = format!("failed to spawn `{}`: {e}", exe_path.display());
            self.core.feed_sync_service_status(ServiceStatus::Stopped {
                reason: Some(msg.clone()),
            });
            msg
        })?;
        let mut child = spawned.child;
        let ui_stream = spawned.ui_stream;

        let generation = {
            let mut live = self.live.lock().unwrap_or_else(|e| e.into_inner());
            live.generation = live.generation.wrapping_add(1);
            live.shutting_down = false;
            live.generation
        };

        let weak_self = Arc::downgrade(self);
        let conn = ServiceConnection::start(
            ui_stream,
            "zendia-sync-ui",
            {
                let weak_self = weak_self.clone();
                move |frame| {
                    if let Some(adapter) = weak_self.upgrade() {
                        adapter.on_service_frame(frame);
                    }
                }
            },
            move || {
                if let Some(adapter) = weak_self.upgrade() {
                    adapter.on_service_disconnected(generation);
                }
            },
        )
        .map_err(|e| {
            let _ = child.kill();
            let _ = child.wait();
            let msg = format!("failed to attach SyncServer socket: {e}");
            self.core.feed_sync_service_status(ServiceStatus::Stopped {
                reason: Some(msg.clone()),
            });
            msg
        })?;

        if let Err(err) = verify_service_handshake(&conn, SYNC_SERVICE_NAME, SYNC_PROTOCOL_VERSION) {
            let _ = child.kill();
            let _ = child.wait();
            let msg = format!("SyncServer handshake failed: {err}");
            self.core.feed_sync_service_status(ServiceStatus::Stopped {
                reason: Some(msg.clone()),
            });
            return Err(msg);
        }

        // Store `conn` before sending `Init` so keyring broker replies (`SecretGet`) during `Init` can flow back.
        {
            let mut live = self.live.lock().unwrap_or_else(|e| e.into_inner());
            live.conn = Some(Arc::clone(&conn));
            live.child = Some(child);
            live.started_at = Some(Instant::now());
        }

        let init_cmd = CoreToSync::Init {
            state_dir: self.state_dir.to_string_lossy().into_owned(),
            endpoints: self.endpoints.clone(),
            secret_storage_location: self.secrets.location(),
        };
        if let Err(err) = conn.request_sync(
            json!({ "op": "cmd", "cmd": init_cmd }),
            Vec::new(),
            Duration::from_secs(10),
        ) {
            self.stop_child(false);
            let msg = format!("SyncServer init failed: {err}");
            self.core.feed_sync_service_status(ServiceStatus::Stopped {
                reason: Some(msg.clone()),
            });
            return Err(msg);
        }

        self.core.feed_sync_service_status(ServiceStatus::Running);
        Ok(())
    }

    /// Gives the account a push subscription (autopush), once per run, and passes its messages to SyncServer, so
    /// sent tabs and other devices' syncs arrive at once rather than at the next sync.
    fn connect_account_push(&self) {
        if self
            .account_push_connected
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        let weak = self.me.clone();
        crate::hub_adapter::push::set_fxa_push_handler(move |payload| {
            if let Some(adapter) = weak.upgrade() {
                let _ = adapter.send_cmd(CoreToSync::PushReceived { payload });
            }
        });
        let weak = self.me.clone();
        std::thread::spawn(move || {
            let Some(record) = crate::hub_adapter::push::fxa_push_subscription() else {
                return;
            };
            if let Some(adapter) = weak.upgrade() {
                let _ = adapter.send_cmd(CoreToSync::SetPushSubscription {
                    endpoint: record.endpoint,
                    public_key: record.keys.public_key,
                    auth_key: record.keys.auth,
                });
            }
        });
    }

    /// Cleanly stops `zendia-sync-server` when the browser exits.
    pub fn shutdown(&self) {
        let conn = {
            let mut live = self.live.lock().unwrap_or_else(|e| e.into_inner());
            live.shutting_down = true;
            live.conn.take()
        };
        if let Some(conn) = conn {
            let _ = conn.send_event(json!({
                "op": "cmd",
                "cmd": CoreToSync::Shutdown,
            }));
        }
        let mut child_opt = self.live.lock().unwrap_or_else(|e| e.into_inner()).child.take();
        if let Some(ref mut child) = child_opt {
            for _ in 0..10 {
                if let Ok(Some(_)) = child.try_wait() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn stop_child(&self, mark_shutting_down: bool) {
        let (conn, mut child) = {
            let mut live = self.live.lock().unwrap_or_else(|e| e.into_inner());
            if mark_shutting_down {
                live.shutting_down = true;
            }
            (live.conn.take(), live.child.take())
        };
        drop(conn);
        if let Some(ref mut child) = child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn send_cmd(&self, cmd: CoreToSync) -> CommandResult {
        let conn = self
            .live
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .conn
            .clone()
            .ok_or_else(|| CommandError::BackendUnavailable("SyncServer is not running".to_string()))?;
        conn.send_event(json!({
            "op": "cmd",
            "cmd": cmd,
        }))
        .map_err(|e| CommandError::Failed(format!("SyncServer IPC failed: {e}")))
    }

    /// Forwards a verified Content -> Chrome FxA WebChannel message into `SyncServer`.
    #[allow(clippy::too_many_arguments)]
    pub fn on_webchannel_message(
        &self,
        tab_id: u64,
        origin: String,
        channel_id: String,
        command: String,
        message_id: Option<String>,
        data_json: String,
        is_private: bool,
    ) {
        if is_private {
            return;
        }
        if origin != self.endpoints.webchannel_origin() || channel_id != FXA_WEBCHANNEL_ID {
            return;
        }
        let data: serde_json::Value = serde_json::from_str(&data_json).unwrap_or_else(|_| json!({}));
        let _ = self.send_cmd(CoreToSync::WebChannelMessage {
            tab_id,
            origin,
            channel_id,
            command,
            message_id,
            data,
            is_private,
        });
    }

    fn on_service_frame(&self, frame: Frame) {
        let Some(event_val) = frame.json.get("syncEvent").cloned() else {
            return;
        };
        let event: SyncToCore = match serde_json::from_value(event_val) {
            Ok(ev) => ev,
            Err(err) => {
                eprintln!("zendia: unreadable SyncServer event: {err}");
                return;
            }
        };

        match event {
            SyncToCore::StateChanged { state } => {
                let signed_in = state.status.is_signed_in();
                self.core.feed_sync_state(*state);
                if signed_in {
                    self.connect_account_push();
                }
            }
            SyncToCore::OpenUrl { url, background } => {
                self.open_url_in_non_private_window(url, !background);
            }
            SyncToCore::WebChannelReply {
                tab_id,
                origin,
                channel_id,
                message,
            } => {
                if origin == self.endpoints.webchannel_origin() && channel_id == FXA_WEBCHANNEL_ID {
                    let message_json = serde_json::to_string(&message).unwrap_or_else(|_| "{}".to_string());
                    self.hub_adapter
                        .post_webchannel_to_content(tab_id, origin, channel_id, message_json);
                }
            }
            SyncToCore::OpenSettingsSync => {
                let _ = self.core.invoke(Command::SettingsOpen {
                    group: Some(SettingsGroupId::Sync),
                });
            }
            SyncToCore::OpenSyncedTabs => {
                let _ = self.core.invoke(Command::SyncedTabsOpen);
            }
            SyncToCore::RequestLocalSnapshot { request_id, .. } => {
                let webext = read_webext_sync_storage(&self.extensions_dir);
                let snapshot = self.core.build_sync_local_snapshot(webext);
                let _ = self.send_cmd(CoreToSync::ProvideLocalSnapshot {
                    request_id,
                    snapshot: Box::new(snapshot),
                });
            }
            SyncToCore::ApplyRemoteChanges { delta } => {
                if !delta.upsert_webext_storage.is_empty() {
                    write_webext_sync_storage(&self.extensions_dir, &delta.upsert_webext_storage);
                }
                self.core.apply_sync_remote_delta(*delta);
            }
            SyncToCore::IncomingTabs {
                tabs,
                sender_device_name,
            } => {
                self.core.feed_incoming_synced_tabs(tabs, sender_device_name);
            }
            SyncToCore::IncomingCloseTabs {
                urls,
                sender_device_name,
            } => {
                self.core.feed_incoming_close_tabs(urls, sender_device_name);
            }
            SyncToCore::ConfirmCanLinkAccount { .. } | SyncToCore::ConfirmRemoteSpaceDelete { .. } => {
                // StateChanged carries the pending prompt and opens the dialog via BrowserCore.
            }
            SyncToCore::WipeLocalData => {
                self.core.wipe_local_synced_data();
            }
            SyncToCore::TabSentConfirmation { target_label } => {
                self.core.feed_tab_sent_confirmation(&target_label);
            }
            SyncToCore::SecretGet { request_id, key } => {
                let value = self.secrets.get(&key);
                let _ = self.send_cmd(CoreToSync::SecretResponse {
                    request_id,
                    value,
                    error: None,
                });
            }
            SyncToCore::SecretSet {
                request_id,
                key,
                label,
                value,
            } => {
                let error = self.secrets.set(&key, &label, &value).err();
                let _ = self.send_cmd(CoreToSync::SecretResponse {
                    request_id,
                    value: None,
                    error,
                });
            }
            SyncToCore::SecretDelete { request_id, key } => {
                let error = self.secrets.delete(&key).err();
                let _ = self.send_cmd(CoreToSync::SecretResponse {
                    request_id,
                    value: None,
                    error,
                });
            }
        }
    }

    fn open_url_in_non_private_window(&self, url: String, activate: bool) {
        let model = self.core.model();
        let target_window = model
            .focused_window
            .filter(|wid| model.window(*wid).is_some_and(|w| !w.is_private))
            .or_else(|| model.windows.iter().find(|w| !w.is_private).map(|w| w.id));
        drop(model);
        let cmd = Command::TabNew {
            url: Some(url),
            after: None,
            activate,
        };
        let _ = match target_window {
            Some(wid) => self.core.invoke_in(wid, cmd),
            None => self.core.invoke(cmd),
        };
    }

    fn on_service_disconnected(&self, generation: u64) {
        let (should_notify, uptime) = {
            let mut live = self.live.lock().unwrap_or_else(|e| e.into_inner());
            if live.generation != generation || live.shutting_down {
                return;
            }
            live.conn = None;
            let uptime = live.started_at.map_or(Duration::ZERO, |t| t.elapsed());
            (true, uptime)
        };
        if should_notify {
            self.core.feed_sync_service_status(ServiceStatus::Stopped {
                reason: Some("SyncServer exited unexpectedly".to_string()),
            });
            let _ = self.tx_ui.try_send(SyncUiEvent::ServiceDisconnected {
                reason: "SyncServer exited unexpectedly".to_string(),
                uptime,
            });
        }
    }
}

impl SyncSource for SyncAdapter {
    fn begin_sign_in(&self, entrypoint: &str, reauth_email: Option<&str>) -> CommandResult {
        self.send_cmd(CoreToSync::BeginOAuthFlow {
            entrypoint: entrypoint.to_string(),
            scopes: Vec::new(),
            reauth_email: reauth_email.map(str::to_string),
        })
    }

    fn sign_out(&self, delete_local_data: bool) -> CommandResult {
        self.send_cmd(CoreToSync::SignOut {
            delete_local_data,
            local_only: false,
        })
    }

    fn disconnect_sync(&self) -> CommandResult {
        self.send_cmd(CoreToSync::DisconnectSync)
    }

    fn turn_on_sync(&self) -> CommandResult {
        self.send_cmd(CoreToSync::TurnOnSync)
    }

    fn sync_now(&self, reason: &str) -> CommandResult {
        let webext = read_webext_sync_storage(&self.extensions_dir);
        let snapshot = self.core.build_sync_local_snapshot(webext);
        self.send_cmd(CoreToSync::SyncNow {
            reason: reason.to_string(),
            snapshot: Box::new(snapshot),
        })
    }

    fn set_engines(&self, engines: SyncEnginesConfig) -> CommandResult {
        self.send_cmd(CoreToSync::SetEngines { engines })
    }

    fn set_device_name(&self, name: &str) -> CommandResult {
        self.send_cmd(CoreToSync::SetDeviceName { name: name.to_string() })
    }

    fn manage_account(&self) -> CommandResult {
        self.send_cmd(CoreToSync::ManageAccountUrl)
    }

    fn manage_devices(&self) -> CommandResult {
        self.send_cmd(CoreToSync::ManageDevicesUrl)
    }

    fn refresh_devices(&self) -> CommandResult {
        self.send_cmd(CoreToSync::RefreshDevices)
    }

    fn confirm_can_link_account(&self, request_id: u64, allow: bool) -> CommandResult {
        self.send_cmd(CoreToSync::ConfirmCanLinkAccount { request_id, allow })
    }

    fn confirm_remote_space_delete(&self, space_uuid: &str, delete: bool) -> CommandResult {
        self.send_cmd(CoreToSync::ConfirmRemoteSpaceDelete {
            space_uuid: space_uuid.to_string(),
            delete,
        })
    }

    fn send_tab(&self, target_device_id: Option<&str>, url: &str, title: &str, private: bool) -> CommandResult {
        self.send_cmd(CoreToSync::SendTab {
            target_device_id: target_device_id.map(str::to_string),
            url: url.to_string(),
            title: title.to_string(),
            private,
        })
    }

    fn close_remote_tab(&self, target_device_id: &str, url: &str) -> CommandResult {
        self.send_cmd(CoreToSync::CloseRemoteTab {
            target_device_id: target_device_id.to_string(),
            url: url.to_string(),
        })
    }

    fn notify_local_change(&self, engine: &str) {
        let _ = self.send_cmd(CoreToSync::NotifyLocalChange {
            engine: engine.to_string(),
        });
    }

    fn restart_service(&self) -> CommandResult {
        self.core.feed_sync_service_status(ServiceStatus::Restarting);
        let _ = self.tx_ui.try_send(SyncUiEvent::ServiceDisconnected {
            reason: "Restarting SyncServer".to_string(),
            uptime: Duration::from_secs(60),
        });
        Ok(())
    }
}

fn sanitize_ext_component(component: &str) -> String {
    let sanitized: String = component
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if sanitized.is_empty() || sanitized == "." || sanitized == ".." {
        "_".to_string()
    } else {
        sanitized
    }
}

/// Reads `<dataDir>/Extensions/*/sync.json` files for `extension-storage` sync.
fn read_webext_sync_storage(extensions_dir: &Path) -> Vec<SyncedWebExtStorage> {
    let Ok(entries) = fs::read_dir(extensions_dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(ext_id) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let sync_file = path.join("sync.json");
        let Ok(raw) = fs::read_to_string(&sync_file) else {
            continue;
        };
        let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(&raw) else {
            continue;
        };
        let mut data = serde_json::Map::new();
        for (k, v) in map {
            data.insert(k, v);
        }
        if !data.is_empty() {
            out.push(SyncedWebExtStorage {
                extension_id: ext_id.to_string(),
                data,
            });
        }
    }
    out
}

/// Writes synced extension storage areas back into `<dataDir>/Extensions/<ext_id>/sync.json`.
fn write_webext_sync_storage(extensions_dir: &Path, items: &[SyncedWebExtStorage]) {
    for item in items {
        let dir = extensions_dir.join(sanitize_ext_component(&item.extension_id));
        if fs::create_dir_all(&dir).is_err() {
            continue;
        }
        let target = dir.join("sync.json");
        let tmp = dir.join("sync.json.part");
        if let Ok(bytes) = serde_json::to_vec(&item.data)
            && fs::write(&tmp, &bytes).is_ok()
        {
            let _ = fs::rename(&tmp, &target);
        }
    }
}
