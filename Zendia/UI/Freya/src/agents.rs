/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Supervision and IPC adapter for the `zendia-agent-server` process.
//!
//! Spawns `zendia-agent-server` with an inherited UI IPC socket pair (`ZENDIA_UI_FD`), verifies the version handshake,
//! forwards [`AgentSource`] commands from [`StubBackend`], translates incoming state/conversation events into core
//! updates, and handles `host_call` browser/page automation requests from `AgentServer`'s MCP toolbox.

use crate::captcha_shot::{
    CaptchaCropSpec, SHOT_PADDING, ShotView, encode_engine_shot, image_from_rgba, plan_engine_shot,
};
use crate::devtools_network::DevToolsNetworkFeed;
use crate::hub::startup;
use crate::hub_adapter::{HubTabAdapter, PageCapture, PageCaptureRequest, device_rect};
use base64::Engine as _;
use freya::elements::image::ImageHandle;
use freya::engine::prelude::{
    EncodedImageFormat, FilterMode, MipmapMode, Paint, SamplingOptions, SkRect, raster_n32_premul,
};
use hub_protocol::{Compositing_PageCaptureFormat, URL_URL};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use zendia_automation::{AutomationRequest, AutomationResponse, JumpKind, ViewportRect};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::agent::{
    AGENT_PANEL_ID, AgentHtmlPage, AgentInstruction, AgentSelection, AgentTable, AgentTableRow, AttachmentKind,
    ContextChoice, InstructionAttachment, InstructionId, SteerStatus, WorkSummary,
};
use zendia_browser_core::agent_source::{AgentSource, AgentSyncSettings, CaptchaStateUpdate};
use zendia_browser_core::commands::{Command, CommandError, CommandResult};
use zendia_browser_core::contributions::SidePanelId;
use zendia_browser_core::model::{
    Agent, AgentId, Conversation, ConversationId, ConversationStatus, ConversationStep, ModelEffort, ModelId,
    ModelInfo, ServiceStatus, StepId, StepKind, StepStatus, TabId, TabKind,
};
use zendia_browser_core::page_actions::{HintKey, hint_key_from_notation};
use zendia_browser_core::stub::StubBackend;
use zendia_browser_core::tab_source::TabSource;
use zendia_service::{
    Frame, FrameKind, ServiceConnection, find_service_executable, spawn_service, verify_service_handshake,
};

const AGENT_SERVICE_NAME: &str = "agent_server";
const AGENT_PROTOCOL_VERSION: u32 = 1;
const AGENT_BIN_NAME: &str = "zendia-agent-server";
/// How long AgentServer gets to end its agents when the browser quits.
const STOP_TIMEOUT: Duration = Duration::from_secs(2);
const AUTOMATION_TIMEOUT: Duration = Duration::from_secs(20);
const SCREENSHOT_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_SCREENSHOT_WIDTH: i32 = 1280;
const CAPTCHA_RECT_TIMEOUT: Duration = Duration::from_millis(2500);
/// The page gives up on a sound after 4 s, in each frame on its own.
const CAPTCHA_SOUND_TIMEOUT: Duration = Duration::from_millis(5000);
const CAPTCHA_DRAW_MS: u64 = 8000;
/// How long the challenge that a click opens may take to be there, on a page that is busy drawing it.
const CAPTCHA_OPENED_DRAW_MS: u64 = 12000;
const CAPTCHA_POLL_MS: u64 = 300;
const CAPTCHA_MIN_WIDTH: f32 = 260.0;
const CAPTCHA_MIN_HEIGHT: f32 = 260.0;
const CAPTCHA_LABELS_WAIT_MS: u64 = 2000;
/// How long what a click opened in the page is given before it is shot, and one that shows no picture.
const CAPTCHA_OPENED_SETTLE_MS: u64 = 1000;
const CAPTCHA_OPENED_PICTURELESS_MS: u64 = 6000;
/// Grace window after clicking an expired/retryable checkbox (e.g. reCAPTCHA's expired-check message)
/// before treating a lingering `failed` banner as a hard failure.
const CAPTCHA_EXPIRED_RETRY_GRACE_MS: u64 = 3000;
/// Tells the page which shot a click on a checkbox is for.
static CAPTCHA_OPEN_ROUND: AtomicU64 = AtomicU64::new(1);
const CAPTCHA_LABELS_SETTLE_MS: u64 = 150;
const CAPTCHA_PARTS_DRAW_MS: u64 = 5000;
const CAPTCHA_PARTS_STILL_MS: u64 = 250;

/// Logs what the browser subagent sees and why it shoots what it shoots, with `ZENDIA_CAPTCHA_DEBUG=1`.
fn captcha_say(line: impl FnOnce() -> String) {
    static ENABLED: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| std::env::var("ZENDIA_CAPTCHA_DEBUG").is_ok_and(|v| !v.is_empty() && v != "0"));
    if *ENABLED {
        eprintln!("[zendia challenge] {}", line());
    }
}

/// For each crop, its base64 JPEG with the width and height, or why there is none.
pub type CaptchaShots = Vec<Result<(String, u32, u32), String>>;

/// Events pushed from `AgentServer` that require UI-thread execution (Skia frame screenshot capture, opening log tabs,
/// toasts, and restart supervision).
#[derive(Debug)]
pub enum AgentUiEvent {
    ScreenshotRequest {
        tab_id: TabId,
        reply: mpsc::Sender<Result<(String, u32, u32), String>>,
    },
    CaptchaCaptureCrops {
        tab_id: TabId,
        crops: Vec<CaptchaCropSpec>,
        view_width_css: Option<f32>,
        reply: mpsc::Sender<Result<CaptchaShots, String>>,
    },
    OpenLogFile {
        path: String,
    },
    Toast {
        message: String,
    },
    ServiceDisconnected {
        reason: String,
    },
}

struct LiveService {
    conn: Option<Arc<ServiceConnection>>,
    child: Option<Child>,
    shutting_down: bool,
    generation: u64,
}

/// Manages the `zendia-agent-server` child process and bridges it to [`StubBackend`] and [`HubTabAdapter`].
pub struct AgentAdapter {
    core: Arc<StubBackend>,
    hub_adapter: Arc<HubTabAdapter>,
    devtools_network: Arc<DevToolsNetworkFeed>,
    tx_ui: async_channel::Sender<AgentUiEvent>,
    rx_ui: async_channel::Receiver<AgentUiEvent>,
    live: Mutex<LiveService>,
    start_lock: Mutex<()>,
    me: Weak<Self>,
}

impl AgentAdapter {
    pub fn new(core: Arc<StubBackend>, hub_adapter: Arc<HubTabAdapter>) -> Arc<Self> {
        let (tx_ui, rx_ui) = async_channel::unbounded();
        let hub_for_port = Arc::clone(&hub_adapter);
        let devtools_network =
            DevToolsNetworkFeed::new(Arc::new(move || hub_for_port.ensure_background_devtools_for_network()));
        {
            let feed_yield = Arc::clone(&devtools_network);
            let feed_resume = Arc::clone(&devtools_network);
            hub_adapter.set_devtools_yield_hooks(
                Arc::new(move || feed_yield.yield_to_external_client()),
                Arc::new(move || feed_resume.resume_after_external_client()),
            );
        }
        Arc::new_cyclic(|me| Self {
            core,
            hub_adapter,
            devtools_network,
            tx_ui,
            rx_ui,
            live: Mutex::new(LiveService {
                conn: None,
                child: None,
                shutting_down: false,
                generation: 0,
            }),
            start_lock: Mutex::new(()),
            me: me.clone(),
        })
    }

    /// Returns true when `zendia-agent-server` is already connected or shutting down.
    pub fn is_started(&self) -> bool {
        let live = self.live.lock().unwrap_or_else(|e| e.into_inner());
        live.conn.is_some() || live.shutting_down
    }

    /// Lazily starts `zendia-agent-server` on demand if it is not already running.
    pub fn ensure_started(&self) -> Result<(), String> {
        if !self.core.model().settings.ai_enabled {
            return Err("AI features are turned off.".to_string());
        }
        {
            let live = self.live.lock().unwrap_or_else(|e| e.into_inner());
            if live.conn.is_some() {
                return Ok(());
            }
            if live.shutting_down {
                return Err("AgentServer is shutting down".to_string());
            }
        }
        let _guard = self.start_lock.lock().unwrap_or_else(|e| e.into_inner());
        if !self.core.model().settings.ai_enabled {
            return Err("AI features are turned off.".to_string());
        }
        {
            let live = self.live.lock().unwrap_or_else(|e| e.into_inner());
            if live.conn.is_some() {
                return Ok(());
            }
            if live.shutting_down {
                return Err("AgentServer is shutting down".to_string());
            }
        }
        let arc = self
            .me
            .upgrade()
            .ok_or_else(|| "AgentAdapter has been dropped".to_string())?;
        arc.start()
    }

    /// Exposes the engine-level DevTools network feed so the runtime can start watching tabs when the agent panel
    /// opens or query it in QA.
    pub fn devtools_network(&self) -> &Arc<DevToolsNetworkFeed> {
        &self.devtools_network
    }

    pub fn receiver(&self) -> async_channel::Receiver<AgentUiEvent> {
        self.rx_ui.clone()
    }

    /// Spawns (or respawns) `zendia-agent-server`, verifies the protocol handshake, and sends `init`.
    pub fn start(self: &Arc<Self>) -> Result<(), String> {
        if !self.core.model().settings.ai_enabled {
            return Err("AI features are turned off.".to_string());
        }
        self.stop_child(false);
        self.core.feed_agent_service_status(ServiceStatus::Starting);

        let exe_path = match find_agent_server_executable() {
            Ok(p) => p,
            Err(err) => {
                self.core.feed_agent_service_status(ServiceStatus::Stopped {
                    reason: Some(format!("AgentServer is not running ({err}).")),
                });
                return Err(err);
            }
        };
        let spawned = match spawn_service(&exe_path, &[], false) {
            Ok(s) => s,
            Err(e) => {
                let reason = format!("failed to spawn `{}`: {e}", exe_path.display());
                self.core.feed_agent_service_status(ServiceStatus::Stopped {
                    reason: Some(reason.clone()),
                });
                return Err(reason);
            }
        };
        let mut child = spawned.child;
        let ui_stream = spawned.ui_stream;

        let generation = {
            let mut live = self.live.lock().unwrap_or_else(|e| e.into_inner());
            live.generation = live.generation.wrapping_add(1);
            live.generation
        };

        let weak_self = Arc::downgrade(self);
        let conn = ServiceConnection::start(
            ui_stream,
            "zendia-agent-ui",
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
            let reason = format!("failed to attach AgentServer socket: {e}");
            self.core.feed_agent_service_status(ServiceStatus::Stopped {
                reason: Some(reason.clone()),
            });
            reason
        })?;

        if let Err(err) = verify_service_handshake(&conn, AGENT_SERVICE_NAME, AGENT_PROTOCOL_VERSION) {
            let _ = child.kill();
            let _ = child.wait();
            let reason = format!("AgentServer handshake failed: {err}");
            self.core.feed_agent_service_status(ServiceStatus::Stopped {
                reason: Some(reason.clone()),
            });
            return Err(reason);
        }

        {
            let mut live = self.live.lock().unwrap_or_else(|e| e.into_inner());
            live.conn = Some(Arc::clone(&conn));
            live.child = Some(child);
        }

        let (
            min_next_conv_id,
            loop_enabled,
            steal_focus,
            captcha_enabled,
            captcha_labels,
            captcha_agent,
            captcha_model,
        ) = {
            let model = self.core.model();
            let next_id = model.conversations.iter().map(|c| c.id.0).max().unwrap_or(0) + 1;
            (
                next_id,
                model.settings.agent_loop_enabled,
                model.settings.agent_steal_focus,
                model.settings.agent_captcha_enabled,
                model.settings.agent_captcha_labels,
                model.settings.agent_captcha_agent.clone(),
                model.settings.agent_captcha_model.clone(),
            )
        };

        let captcha_subagent_allowed = zendia_browser_core::captcha::captcha_subagent_allowed();
        let captcha_subagent_ui_visible = zendia_browser_core::captcha::captcha_subagent_ui_visible();
        let init_payload = json!({
            "op": "init",
            "dataDir": startup().data_directory.to_string_lossy(),
            "minNextConvId": min_next_conv_id,
            "loopEnabled": loop_enabled,
            "stealFocus": steal_focus,
            "captchaEnabled": captcha_enabled,
            "captchaLabels": captcha_labels,
            "captchaAgent": captcha_agent,
            "captchaModel": captcha_model,
            "captchaSubagentAllowed": captcha_subagent_allowed,
            "captchaSubagentUiVisible": captcha_subagent_ui_visible,
        });
        if let Err(err) = conn.request_sync(init_payload, Vec::new(), Duration::from_secs(10)) {
            let reason = format!("AgentServer init failed: {err}");
            self.stop_child(false);
            self.core.feed_agent_service_status(ServiceStatus::Stopped {
                reason: Some(reason.clone()),
            });
            return Err(reason);
        }

        if !self.core.model().settings.ai_enabled {
            self.stop_child(false);
            self.core.feed_agent_service_status(ServiceStatus::Stopped {
                reason: Some("AI features are turned off.".to_string()),
            });
            return Err("AI features are turned off.".to_string());
        }

        self.core.feed_agent_service_status(ServiceStatus::Running);
        // Replay any challenges detected before `AgentServer` was lazily started so handoff & Summarize challenge have
        // current state immediately.
        for (tab_id, update) in self.core.all_captcha_watch_snapshots() {
            let _ = conn.send_event(json!({
                "op": "captcha_state",
                "tabId": tab_id.0,
                "url": update.url,
                "text": update.text,
                "state": update.state,
                "how": update.how,
                "audio": update.audio,
                "asksOnPage": update.asks_on_page,
                "hasDetections": update.has_detections,
            }));
        }
        Ok(())
    }

    pub fn shutdown(&self) {
        self.devtools_network.shutdown();
        self.stop_child(true);
    }

    /// Stops `zendia-agent-server` when the user disables AI features without preventing a future restart if
    /// AI features are re-enabled later in the same session.
    ///
    /// Never blocks the UI thread waiting for child exit: disconnects immediately and reaps the child off-thread.
    pub fn stop_if_running(&self) {
        let (conn, child) = {
            let mut live = self.live.lock().unwrap_or_else(|e| e.into_inner());
            if live.conn.is_none() && live.child.is_none() {
                return;
            }
            live.generation = live.generation.wrapping_add(1);
            (live.conn.take(), live.child.take())
        };
        if let Some(conn) = conn {
            conn.shutdown();
        }
        if let Some(mut child) = child {
            let _ = thread::Builder::new()
                .name("zendia-agent-stop".to_string())
                .spawn(move || {
                    let deadline = Instant::now() + STOP_TIMEOUT;
                    while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
                        thread::sleep(Duration::from_millis(5));
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                });
        }
        self.core.mark_agent_conversations_stopped();
        self.core.feed_agent_driving_tabs(BTreeMap::new());
        self.core.feed_agent_service_status(ServiceStatus::Stopped {
            reason: Some("AI features are turned off.".to_string()),
        });
    }

    fn stop_child(&self, permanent: bool) {
        let mut live = self.live.lock().unwrap_or_else(|e| e.into_inner());
        if permanent {
            live.shutting_down = true;
        }
        // NB: The server's reader thread has a handle on the socket too, so dropping ours does not close it.
        if let Some(conn) = live.conn.take() {
            conn.shutdown();
        }
        if let Some(mut child) = live.child.take() {
            // The server ends the agents it runs once we are gone. Killed outright, it would leave them behind, working
            // on for a browser that has closed.
            let deadline = Instant::now() + STOP_TIMEOUT;
            while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn connection_if_running(&self) -> Option<Arc<ServiceConnection>> {
        self.live.lock().unwrap_or_else(|e| e.into_inner()).conn.clone()
    }

    fn connection(&self) -> Result<Arc<ServiceConnection>, CommandError> {
        if let Some(conn) = self.connection_if_running() {
            return Ok(conn);
        }
        self.ensure_started().map_err(CommandError::Failed)?;
        self.connection_if_running()
            .ok_or_else(|| CommandError::BackendUnavailable("AgentServer is not running".to_string()))
    }

    fn send_op(&self, payload: Value) -> CommandResult {
        let conn = self.connection()?;
        conn.send_event(payload)
            .map_err(|e| CommandError::Failed(format!("AgentServer send failed: {e}")))
    }

    fn send_op_if_running(&self, payload: Value) {
        if let Some(conn) = self.connection_if_running() {
            let _ = conn.send_event(payload);
        }
    }

    fn on_service_disconnected(&self, generation: u64) {
        let should_notify = {
            let mut live = self.live.lock().unwrap_or_else(|e| e.into_inner());
            if live.shutting_down || live.generation != generation {
                false
            } else {
                live.conn = None;
                if let Some(mut child) = live.child.take() {
                    let _ = child.try_wait();
                }
                true
            }
        };
        if should_notify {
            let reason = "AgentServer process exited unexpectedly".to_string();
            self.core.mark_agent_conversations_stopped();
            self.core.feed_agent_driving_tabs(BTreeMap::new());
            self.core.feed_agent_service_status(ServiceStatus::Stopped {
                reason: Some(reason.clone()),
            });
            let _ = self.tx_ui.send_blocking(AgentUiEvent::ServiceDisconnected { reason });
        }
    }

    fn on_service_frame(self: &Arc<Self>, frame: Frame) {
        if frame.kind == FrameKind::Request && frame.op() == Some("host_call") {
            let adapter = Arc::clone(self);
            let _ = thread::Builder::new()
                .name("zendia-agent-host-call".to_string())
                .spawn(move || adapter.handle_host_call_request(frame));
            return;
        }

        let Some(event) = frame.json.get("event").and_then(Value::as_str) else {
            return;
        };
        match event {
            "agents_catalog" => self.handle_agents_catalog(&frame.json),
            "agent_settings" => self.handle_agent_settings(&frame.json),
            "agent_instructions" => self.handle_agent_instructions(&frame.json),
            "conversation_updated" => self.handle_conversation_updated(&frame.json),
            "conversation_removed" => {
                if let Some(cid) = frame.json.get("conversationId").and_then(Value::as_u64) {
                    self.core.feed_conversation_removed(ConversationId(cid));
                }
            }
            "active_conversation_changed" => {
                if let Some(tid) = frame.json.get("tabId").and_then(Value::as_u64) {
                    let cid = frame
                        .json
                        .get("conversationId")
                        .and_then(Value::as_u64)
                        .map(ConversationId);
                    self.core.feed_active_conversation_changed(TabId(tid), cid);
                }
            }
            "driving_tabs_changed" => {
                let mut map = BTreeMap::new();
                if let Some(obj) = frame.json.get("drivingTabs").and_then(Value::as_object) {
                    for (k, v) in obj {
                        if let (Ok(tid), Some(aid)) = (k.parse::<u64>(), v.as_str()) {
                            map.insert(TabId(tid), AgentId::new(aid));
                        }
                    }
                }
                self.core.feed_agent_driving_tabs(map);
            }
            "keep_awake" => {
                if let Some(tid) = frame.json.get("tabId").and_then(Value::as_u64) {
                    let awake = frame.json.get("awake").and_then(Value::as_bool).unwrap_or(false);
                    self.hub_adapter.set_tab_keep_awake(TabId(tid), awake);
                }
            }
            "open_log_file" => {
                if let Some(path) = frame.json.get("path").and_then(Value::as_str) {
                    let _ = self
                        .tx_ui
                        .send_blocking(AgentUiEvent::OpenLogFile { path: path.to_string() });
                }
            }
            "toast" => {
                if let Some(message) = frame.json.get("message").and_then(Value::as_str) {
                    let _ = self.tx_ui.send_blocking(AgentUiEvent::Toast {
                        message: message.to_string(),
                    });
                }
            }
            _ => {}
        }
    }

    fn handle_agents_catalog(&self, json: &Value) {
        let mut agents = Vec::new();
        let mut versions = BTreeMap::new();
        let mut install_cmds = BTreeMap::new();

        if let Some(arr) = json.get("agents").and_then(Value::as_array) {
            for item in arr {
                let Some(id_str) = item.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let id = AgentId::new(id_str);
                let rgb = item
                    .get("accentRgb")
                    .and_then(Value::as_array)
                    .filter(|a| a.len() >= 3)
                    .map(|a| {
                        (
                            a[0].as_u64().unwrap_or(130) as u8,
                            a[1].as_u64().unwrap_or(170) as u8,
                            a[2].as_u64().unwrap_or(255) as u8,
                        )
                    })
                    .unwrap_or((130, 170, 255));
                agents.push(Agent {
                    id: id.clone(),
                    name: item.get("name").and_then(Value::as_str).unwrap_or(id_str).to_string(),
                    description: item
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    icon: item
                        .get("icon")
                        .and_then(Value::as_str)
                        .unwrap_or("sparkles")
                        .to_string(),
                    accent_rgb: rgb,
                    available: item.get("available").and_then(Value::as_bool).unwrap_or(false),
                });
                if let Some(ver) = item.get("version").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    versions.insert(id.clone(), ver.to_string());
                }
                if let Some(cmd) = item.get("install").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    install_cmds.insert(id, cmd.to_string());
                }
            }
        }

        let mut models_by_agent: BTreeMap<AgentId, Vec<ModelInfo>> = BTreeMap::new();
        if let Some(obj) = json.get("modelsByAgent").and_then(Value::as_object) {
            for (aid, val) in obj {
                if let Some(arr) = val.as_array() {
                    let parsed: Vec<ModelInfo> = arr.iter().filter_map(parse_model_info).collect();
                    models_by_agent.insert(AgentId::new(aid), parsed);
                }
            }
        }

        let default_agent_id = json
            .get("defaultAgentId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(AgentId::new);
        let selections = parse_selections(json.get("selections"));

        self.core.feed_agents_catalog(
            agents,
            models_by_agent,
            versions,
            install_cmds,
            default_agent_id,
            selections,
        );
    }

    fn handle_agent_settings(&self, json: &Value) {
        let default_agent_id = json
            .get("defaultAgentId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(AgentId::new);
        let selections = parse_selections(json.get("selections"));
        self.core.feed_agent_settings(default_agent_id, selections);
    }

    fn handle_agent_instructions(&self, json: &Value) {
        let items: Vec<AgentInstruction> = json
            .get("instructions")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(parse_instruction).collect())
            .unwrap_or_default();
        self.core.feed_agent_instructions(items);
    }

    fn handle_conversation_updated(&self, json: &Value) {
        let Some(conv_val) = json.get("conversation") else {
            return;
        };
        let Some((conv, tabs, unsent, log_path, work, updated_at_ms)) = parse_conversation(conv_val) else {
            return;
        };
        let cid = conv.id;
        self.core.feed_conversation_updated(conv);
        self.core
            .feed_conversation_meta(cid, tabs, unsent, log_path, work, updated_at_ms);
    }

    fn handle_host_call_request(&self, frame: Frame) {
        let func = frame.json.get("fn").and_then(Value::as_str).unwrap_or("");
        let args = frame.json.get("args").cloned().unwrap_or_else(|| json!({}));
        let res = self.dispatch_host_call(func, &args);
        if let Some(conn) = self.connection_if_running() {
            let reply = match res {
                Ok(data) => Frame::response_ok(frame.id, data),
                Err(err) => Frame::response_err(frame.id, err),
            };
            let _ = conn.send(&reply);
        }
    }

    /// The agents' download tools (Settings -> Downloads -> Automation can turn them off).
    fn downloads_call(&self, call: &Value) -> Result<Value, String> {
        use zendia_browser_core::downloads::add::StartWhen;
        use zendia_browser_core::downloads::format_bytes;
        use zendia_browser_core::downloads::video::ButtonLookup;
        if !self.core.model().download_prefs.outside.agents {
            return Err("Agents may not manage downloads: Settings -> Downloads -> Automation turns this on".into());
        }
        let op = call.get("op").and_then(Value::as_str).unwrap_or("");
        let args = call.get("args").cloned().unwrap_or_else(|| json!({}));
        let s = |k: &str| args.get(k).and_then(Value::as_str).map(str::to_string);
        // A look-up answers from the download server: wait for it here (this runs on its own thread).
        let wait_lookup = |url: &str| -> Result<ButtonLookup, String> {
            self.core.look_up_video_for_outside(url).map_err(|e| e.to_string())?;
            let until = std::time::Instant::now() + std::time::Duration::from_secs(120);
            loop {
                if let Some(answer) = self.core.video_lookup_for_outside(url) {
                    return answer;
                }
                if std::time::Instant::now() > until {
                    return Err("yt-dlp did not answer within two minutes".into());
                }
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
        };
        match op {
            "list" => Ok(Value::Array(self.core.downloads_for_outside())),
            "add" => {
                let url = s("url").ok_or("missing url")?;
                if let Some(quality) = s("quality") {
                    wait_lookup(&url)?;
                    self.core
                        .download_video_for_outside(&url, &quality)
                        .map_err(|e| e.to_string())?;
                    return Ok(json!({ "text": format!("Added the video in {quality}.") }));
                }
                let later = args.get("later").and_then(Value::as_bool).unwrap_or(false);
                let start = if later { StartWhen::Later } else { StartWhen::Now };
                match self
                    .core
                    .add_from_outside(&url, s("folder"), None, start)
                    .map_err(|e| e.to_string())?
                {
                    Some(id) => Ok(json!({ "text": format!("Added as download {}.", id.0), "id": id.0 })),
                    None => Ok(
                        json!({ "text": "It is a torrent: the torrent dialog opened for the user to choose its files." }),
                    ),
                }
            }
            "control" => {
                let id = args.get("id").and_then(Value::as_u64).ok_or("missing id")?;
                let action = s("action").ok_or("missing action")?;
                self.core.control_from_outside(id, &action).map_err(|e| e.to_string())?;
                Ok(json!({ "ok": true }))
            }
            "video_lookup" => {
                let url = s("url").ok_or("missing url")?;
                let ButtonLookup::Ready { title, picks, best, .. } = wait_lookup(&url)? else {
                    return Err("no qualities found".into());
                };
                let mut lines = vec![format!(
                    "{}{}",
                    title.unwrap_or_else(|| url.clone()),
                    best.map(|b| format!(" (up to {b})")).unwrap_or_default()
                )];
                lines.push("Qualities (pass the id as downloads_add's quality):".into());
                for p in picks {
                    lines.push(format!(
                        "- {} ({}){}",
                        p.id,
                        p.label,
                        p.estimate
                            .map(|e| format!(", about {}", format_bytes(e)))
                            .unwrap_or_default()
                    ));
                }
                Ok(json!({ "text": lines.join("\n") }))
            }
            other => Err(format!("unknown downloads call `{other}`")),
        }
    }

    fn dispatch_host_call(&self, func: &str, args: &Value) -> Result<Value, String> {
        match func {
            "downloads" => self.downloads_call(args),
            "tabs_list" => {
                let model = self.core.model();
                let list: Vec<Value> = model
                    .tabs
                    .iter()
                    .map(|t| {
                        let active = model.active_tab == Some(t.id);
                        let pinned = matches!(t.kind, TabKind::Pinned | TabKind::Essential);
                        let unloaded = model.is_tab_unloaded(t.id);
                        let background = t.kind == TabKind::Background;
                        let owner = model.background_tab_owner(t.id).map(|o| match o {
                            zendia_browser_core::background_tabs::BackgroundTabOwner::User => "user".to_string(),
                            zendia_browser_core::background_tabs::BackgroundTabOwner::Agent { agent_id, .. } => {
                                format!("agent:{}", agent_id.0)
                            }
                        });
                        json!({
                            "id": t.id.0,
                            "title": t.display_title(),
                            "url": t.url,
                            "active": active,
                            "pinned": pinned,
                            "unloaded": unloaded,
                            "loading": t.is_loading,
                            "audible": t.is_audible,
                            "muted": t.is_muted,
                            "background": background,
                            "owner": owner,
                        })
                    })
                    .collect();
                Ok(Value::Array(list))
            }
            "tab_open" => {
                let url = args
                    .get("url")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(|s| URL_URL::from_serialization(s.to_string()));
                let background = args.get("background").and_then(Value::as_bool).unwrap_or(false);
                let after = args.get("afterTab").and_then(Value::as_u64).map(TabId);
                let agent_owner = args
                    .get("agentId")
                    .and_then(Value::as_str)
                    .zip(args.get("conversationId").and_then(Value::as_u64))
                    .map(|(aid, cid)| {
                        let title = args.get("runTitle").and_then(Value::as_str).unwrap_or("").to_string();
                        zendia_browser_core::background_tabs::BackgroundTabOwner::agent(
                            AgentId::new(aid),
                            ConversationId(cid),
                            title,
                        )
                    });
                let tab_id = if let Some(owner) = agent_owner {
                    self.hub_adapter
                        .open_background_tab_returning_id(url, owner, after)
                        .map_err(|e| e.to_string())?
                } else {
                    self.hub_adapter
                        .open_url_tab_returning_id(url, after, !background)
                        .map_err(|e| e.to_string())?
                };
                let model = self.core.model();
                let tab = model.tab(tab_id);
                Ok(json!({
                    "id": tab_id.0,
                    "title": tab.map(|t| t.display_title()).unwrap_or_default(),
                    "url": tab.map(|t| t.url.clone()).unwrap_or_default(),
                    "active": model.active_tab == Some(tab_id),
                    "pinned": tab.is_some_and(|t| matches!(t.kind, TabKind::Pinned | TabKind::Essential)),
                    "unloaded": model.is_tab_unloaded(tab_id),
                    "loading": tab.is_some_and(|t| t.is_loading),
                    "audible": tab.is_some_and(|t| t.is_audible),
                    "muted": tab.is_some_and(|t| t.is_muted),
                    "background": tab.is_some_and(|t| t.kind == TabKind::Background),
                }))
            }
            "tab_switch" => {
                let tab_id = TabId(
                    args.get("tabId")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| "missing tabId".to_string())?,
                );
                let show = args.get("show").and_then(Value::as_bool).unwrap_or(true);
                if show {
                    self.core
                        .invoke(Command::TabActivate { tab_id })
                        .map_err(|e| e.to_string())?;
                }
                Ok(json!({ "ok": true }))
            }
            "tab_close" => {
                let tab_id = TabId(
                    args.get("tabId")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| "missing tabId".to_string())?,
                );
                self.core
                    .invoke(Command::TabClose {
                        tab_id: Some(tab_id),
                        force: true,
                    })
                    .map_err(|e| e.to_string())?;
                Ok(json!({ "ok": true }))
            }
            "page_navigate" => {
                let tab_id = TabId(
                    args.get("tabId")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| "missing tabId".to_string())?,
                );
                let url = args
                    .get("url")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "missing url".to_string())?
                    .to_string();
                self.core
                    .invoke(Command::NavigationLoadUrl {
                        tab_id: Some(tab_id),
                        input: url,
                    })
                    .map_err(|e| e.to_string())?;
                Ok(json!({ "ok": true }))
            }
            "tab_reload" => {
                let tab_id = TabId(
                    args.get("tabId")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| "missing tabId".to_string())?,
                );
                self.core
                    .invoke(Command::NavigationReload {
                        tab_id: Some(tab_id),
                        bypass_cache: false,
                    })
                    .map_err(|e| e.to_string())?;
                Ok(json!({ "ok": true }))
            }
            "browser_action" => {
                let command_name = args
                    .get("command")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "missing command".to_string())?;
                let mut pairs: Vec<(String, String)> = Vec::new();
                if let Some(obj) = args.get("args").and_then(Value::as_object) {
                    for (k, v) in obj {
                        let s = match v {
                            Value::String(s) => s.clone(),
                            Value::Bool(b) => b.to_string(),
                            Value::Number(n) => n.to_string(),
                            Value::Null => continue,
                            other => other.to_string(),
                        };
                        pairs.push((k.clone(), s));
                    }
                }
                if !pairs.iter().any(|(k, _)| k == "tab_id")
                    && let Some(tid) = args.get("tabId").and_then(Value::as_u64)
                {
                    pairs.push(("tab_id".to_string(), tid.to_string()));
                }
                let cmd = Command::from_name_and_args(command_name, &pairs).map_err(|e| e.to_string())?;
                if let Some(tid) = args.get("tabId").and_then(Value::as_u64)
                    && let Some(wid) = self.core.model().window_for_tab(TabId(tid))
                {
                    self.core.invoke_in(wid, cmd).map_err(|e| e.to_string())?;
                } else {
                    self.core.invoke(cmd).map_err(|e| e.to_string())?;
                }
                Ok(json!({ "ok": true }))
            }
            "agent_observe" => {
                let tab_id = TabId(
                    args.get("tabId")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| "missing tabId".to_string())?,
                );
                if let Some(dialog_obs) = self.blocking_dialog_observation(tab_id) {
                    return Ok(dialog_obs);
                }
                let outline = args.get("outline").and_then(Value::as_bool).unwrap_or(false);
                let scope = args.get("scope").and_then(Value::as_str).map(str::to_string);
                self.eval_agent_result(tab_id, AutomationRequest::AgentObserve { outline, scope })
            }
            "agent_act" => {
                let tab_id = TabId(
                    args.get("tabId")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| "missing tabId".to_string())?,
                );
                let action = args.get("action").and_then(Value::as_str).unwrap_or("").to_string();
                let element = args.get("element").and_then(Value::as_str).map(str::to_string);
                let text = args.get("text").and_then(Value::as_str).map(str::to_string);
                let x = args.get("x").and_then(Value::as_f64);
                let y = args.get("y").and_then(Value::as_f64);
                let agent_color = args.get("agentColor").and_then(Value::as_str).map(str::to_string);
                let quiet = args.get("quiet").and_then(Value::as_bool).unwrap_or(false);

                if action == "dialog" {
                    return self.answer_page_dialog(tab_id, text.as_deref());
                }
                if let Some(dialog_err) = self.blocking_dialog_error(tab_id) {
                    return Ok(json!({ "ok": false, "error": dialog_err }));
                }

                let mut res = self.eval_agent_result_in_world(
                    tab_id,
                    AutomationRequest::AgentAct {
                        action,
                        element,
                        text,
                        x,
                        y,
                        agent_color,
                        quiet,
                    },
                    zendia_automation::AUTOMATION_ACTIVATION_WORLD_NAME,
                )?;
                let extract_pt = |key: &str| {
                    res.get(key)
                        .and_then(Value::as_object)
                        .and_then(|o| Some((o.get("x")?.as_f64()?, o.get("y")?.as_f64()?)))
                };
                let trusted_click = extract_pt("trusted_click");
                let trusted_double_click = extract_pt("trusted_double_click");
                let trusted_right_click = extract_pt("trusted_right_click");
                let trusted_hover = extract_pt("trusted_hover");
                let trusted_key = res.get("trusted_key").and_then(Value::as_object).and_then(|o| {
                    Some((
                        o.get("key")?.as_str()?.to_string(),
                        o.get("shift").and_then(Value::as_bool).unwrap_or(false),
                        o.get("ctrl").and_then(Value::as_bool).unwrap_or(false),
                        o.get("alt").and_then(Value::as_bool).unwrap_or(false),
                        o.get("meta").and_then(Value::as_bool).unwrap_or(false),
                    ))
                });
                let trusted_type = res
                    .get("trusted_type")
                    .and_then(Value::as_object)
                    .and_then(|o| o.get("text").and_then(Value::as_str).map(str::to_string));

                let mut dispatched_trusted = false;
                let mut settle_ms = 160u64;
                if let Some((px, py)) = trusted_click {
                    self.hub_adapter.set_tab_keep_awake(tab_id, true);
                    self.hub_adapter.click_at(tab_id, px, py).map_err(|e| e.to_string())?;
                    dispatched_trusted = true;
                } else if let Some((px, py)) = trusted_double_click {
                    self.hub_adapter.set_tab_keep_awake(tab_id, true);
                    self.hub_adapter
                        .double_click_at(tab_id, px, py)
                        .map_err(|e| e.to_string())?;
                    dispatched_trusted = true;
                } else if let Some((px, py)) = trusted_right_click {
                    self.hub_adapter.set_tab_keep_awake(tab_id, true);
                    self.hub_adapter
                        .right_click_at(tab_id, px, py)
                        .map_err(|e| e.to_string())?;
                    dispatched_trusted = true;
                } else if let Some((px, py)) = trusted_hover {
                    self.hub_adapter.set_tab_keep_awake(tab_id, true);
                    self.hub_adapter.hover_at(tab_id, px, py).map_err(|e| e.to_string())?;
                    settle_ms = 140;
                    dispatched_trusted = true;
                } else if let Some((key, shift, ctrl, alt, meta)) = trusted_key {
                    self.hub_adapter.set_tab_keep_awake(tab_id, true);
                    self.hub_adapter
                        .send_trusted_key(tab_id, &key, shift, ctrl, alt, meta)
                        .map_err(|e| e.to_string())?;
                    settle_ms = 140;
                    dispatched_trusted = true;
                } else if let Some(typed) = trusted_type {
                    self.hub_adapter.set_tab_keep_awake(tab_id, true);
                    self.hub_adapter
                        .type_trusted_text(tab_id, &typed)
                        .map_err(|e| e.to_string())?;
                    settle_ms = 140;
                    dispatched_trusted = true;
                }

                if dispatched_trusted {
                    let before_ver = res.get("before_version").and_then(Value::as_u64).unwrap_or(0);
                    let before_href = res.get("before_href").and_then(Value::as_str).unwrap_or("").to_string();
                    let frame_id = res.get("frame_id").and_then(Value::as_str).map(str::to_string);
                    let frame_before_ver = res.get("frame_before_version").and_then(Value::as_u64);
                    let regard_element = res.get("regard_element").and_then(Value::as_str).map(str::to_string);
                    thread::sleep(Duration::from_millis(settle_ms));

                    let (navigated, changed) = if self.blocking_dialog_observation(tab_id).is_some() {
                        (None, true)
                    } else if self.core.model().tab(tab_id).is_some_and(|t| t.is_loading) {
                        (Some("document"), true)
                    } else {
                        match self.hub_adapter.eval_automation_sync(
                            tab_id,
                            AutomationRequest::AgentVersion { regard_element },
                            Duration::from_secs(3),
                        ) {
                            Ok(AutomationResponse::AgentResult { data }) => {
                                let after_ver = data.get("version").and_then(Value::as_u64).unwrap_or(before_ver);
                                let after_href = data.get("url").and_then(Value::as_str).unwrap_or("");
                                let loading = data.get("loading").and_then(Value::as_bool).unwrap_or(false)
                                    || self.core.model().tab(tab_id).is_some_and(|t| t.is_loading);
                                let nav = if loading {
                                    Some("document")
                                } else if !after_href.is_empty() && after_href != before_href {
                                    Some("same-document")
                                } else {
                                    None
                                };
                                let frame_changed = match (&frame_id, frame_before_ver) {
                                    (Some(fid), Some(fprev)) => data
                                        .get("child_versions")
                                        .and_then(|cv| cv.get(fid))
                                        .and_then(Value::as_u64)
                                        .is_none_or(|fcur| fcur != fprev),
                                    _ => false,
                                };
                                (nav, nav.is_some() || after_ver != before_ver || frame_changed)
                            }
                            _ => {
                                let tab = self.core.model().tab(tab_id).cloned();
                                let looks_nav = tab
                                    .as_ref()
                                    .is_some_and(|t| t.is_loading || (!before_href.is_empty() && t.url != before_href));
                                if looks_nav {
                                    (Some("document"), true)
                                } else {
                                    (None, true)
                                }
                            }
                        }
                    };
                    if let Some(obj) = res.as_object_mut() {
                        obj.remove("trusted_click");
                        obj.remove("trusted_double_click");
                        obj.remove("trusted_right_click");
                        obj.remove("trusted_hover");
                        obj.remove("trusted_key");
                        obj.remove("trusted_type");
                        obj.remove("before_version");
                        obj.remove("before_href");
                        obj.remove("frame_id");
                        obj.remove("frame_before_version");
                        obj.remove("regard_element");
                        obj.insert("navigated".to_string(), json!(navigated));
                        obj.insert("changed".to_string(), json!(changed));
                    }
                }
                Ok(res)
            }
            "agent_extract" => {
                let tab_id = TabId(
                    args.get("tabId")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| "missing tabId".to_string())?,
                );
                let id = args.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                let offset = args.get("offset").and_then(Value::as_u64).map(|v| v as u32);
                let limit = args.get("limit").and_then(Value::as_u64).map(|v| v as u32);
                self.eval_agent_result(tab_id, AutomationRequest::AgentExtract { id, offset, limit })
            }
            "agent_fetch" => {
                let tab_id = TabId(
                    args.get("tabId")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| "missing tabId".to_string())?,
                );
                let url = args.get("url").and_then(Value::as_str).unwrap_or("").to_string();
                let method = args.get("method").and_then(Value::as_str).unwrap_or("GET").to_string();
                let mut headers = BTreeMap::new();
                if let Some(obj) = args.get("headers").and_then(Value::as_object) {
                    for (k, v) in obj {
                        if let Some(s) = v.as_str() {
                            headers.insert(k.clone(), s.to_string());
                        }
                    }
                }
                let body = args.get("body").and_then(Value::as_str).map(str::to_string);
                self.eval_agent_result(
                    tab_id,
                    AutomationRequest::AgentFetch {
                        url,
                        method,
                        headers,
                        body,
                    },
                )
            }
            "agent_version" => {
                let tab_id = TabId(
                    args.get("tabId")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| "missing tabId".to_string())?,
                );
                if self.blocking_dialog_observation(tab_id).is_some() {
                    let url = self.core.model().tab(tab_id).map(|t| t.url.clone()).unwrap_or_default();
                    return Ok(json!({
                        "version": 0,
                        "loading": false,
                        "url": url,
                        "frames": [],
                        "child_versions": {},
                        "userInputAgeMs": 999999999u64,
                    }));
                }
                self.eval_agent_result(tab_id, AutomationRequest::AgentVersion { regard_element: None })
            }
            "agent_network_start" => {
                let tab_id = TabId(
                    args.get("tabId")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| "missing tabId".to_string())?,
                );
                let clear = args.get("clear").and_then(Value::as_bool).unwrap_or(false);
                if let Some(view_id) = self.hub_adapter.view_id_for_tab_opt(tab_id) {
                    self.devtools_network.watch_tab(tab_id, view_id, clear);
                }
                // Also arm Automation World fallback so fetch/XHR still capture if external DevTools claims the slot.
                let _ = self.hub_adapter.eval_automation_sync(
                    tab_id,
                    AutomationRequest::AgentNetworkStart,
                    AUTOMATION_TIMEOUT,
                );
                Ok(json!({ "ok": true }))
            }
            "agent_network_drain" => {
                let tab_id = TabId(
                    args.get("tabId")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| "missing tabId".to_string())?,
                );
                if self.devtools_network.is_watching(tab_id) {
                    let entries = self.devtools_network.drain_tab(tab_id);
                    // Drain and discard the page-side fallback buffer so it stays bounded without duplicating entries.
                    let _ = self.eval_agent_result(tab_id, AutomationRequest::AgentNetworkDrain);
                    Ok(json!({ "entries": entries }))
                } else {
                    let data = self.eval_agent_result(tab_id, AutomationRequest::AgentNetworkDrain)?;
                    let entries = data
                        .as_array()
                        .cloned()
                        .or_else(|| data.get("entries").and_then(Value::as_array).cloned())
                        .unwrap_or_default();
                    Ok(json!({ "entries": entries }))
                }
            }
            "agent_media_check" => {
                let tab_id = TabId(
                    args.get("tabId")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| "missing tabId".to_string())?,
                );
                let sample_ms = args.get("sampleMs").and_then(Value::as_u64).unwrap_or(1000) as u32;
                self.eval_agent_result(tab_id, AutomationRequest::AgentMediaCheck { sample_ms })
            }
            "page_screenshot" => {
                let tab_id = TabId(
                    args.get("tabId")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| "missing tabId".to_string())?,
                );
                let (tx, rx) = mpsc::channel();
                self.tx_ui
                    .send_blocking(AgentUiEvent::ScreenshotRequest { tab_id, reply: tx })
                    .map_err(|_| "UI thread unavailable for screenshot".to_string())?;
                let (data, width, height) = rx
                    .recv_timeout(SCREENSHOT_TIMEOUT)
                    .map_err(|_| "screenshot timed out".to_string())??;
                Ok(json!({ "data": data, "width": width, "height": height }))
            }
            "agent_vim" => {
                let tab_id = TabId(
                    args.get("tabId")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| "missing tabId".to_string())?,
                );
                let action = args.get("action").and_then(Value::as_str).unwrap_or("");
                let key = args.get("key").and_then(Value::as_str);
                let or_page = args.get("orPage").and_then(Value::as_bool).unwrap_or(true);
                self.handle_agent_vim(tab_id, action, key, or_page)
            }
            "captcha_live_state" => {
                let tab_id = TabId(
                    args.get("tabId")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| "missing tabId".to_string())?,
                );
                self.handle_captcha_live_state(tab_id)
            }
            "captcha_to_front" => {
                if !zendia_browser_core::captcha::captcha_subagent_allowed() {
                    return Err("Browser subagent is disabled in this build".to_string());
                }
                let tab_id = TabId(
                    args.get("tabId")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| "missing tabId".to_string())?,
                );
                self.handle_captcha_to_front(tab_id)
            }
            "captcha_capture" => {
                if !zendia_browser_core::captcha::captcha_subagent_allowed() {
                    return Err("Browser subagent is disabled in this build".to_string());
                }
                let tab_id = TabId(
                    args.get("tabId")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| "missing tabId".to_string())?,
                );
                let max_width = args
                    .get("maxWidth")
                    .and_then(Value::as_u64)
                    .unwrap_or(MAX_SCREENSHOT_WIDTH as u64)
                    .clamp(160, 2560) as u32;
                let want_labels = args.get("wantLabels").and_then(Value::as_bool).unwrap_or(true);
                let skip_prepare = args.get("skipPrepare").and_then(Value::as_bool).unwrap_or(false);
                let already_labeled = args.get("alreadyLabeled").and_then(Value::as_bool).unwrap_or(false);
                let want_parts = args.get("wantParts").and_then(Value::as_bool).unwrap_or(!skip_prepare);
                self.handle_captcha_capture(
                    tab_id,
                    max_width,
                    want_labels,
                    skip_prepare,
                    already_labeled,
                    want_parts,
                )
            }
            other => Err(format!("unknown host_call `{other}`")),
        }
    }

    fn eval_captcha_json(&self, tab_id: TabId, request: AutomationRequest) -> Option<Value> {
        match self
            .hub_adapter
            .eval_automation_sync(tab_id, request, CAPTCHA_RECT_TIMEOUT)
        {
            Ok(AutomationResponse::AgentResult { data }) => Some(data),
            _ => None,
        }
    }

    fn handle_agent_vim(&self, tab_id: TabId, action: &str, key: Option<&str>, or_page: bool) -> Result<Value, String> {
        {
            let model = self.core.model();
            if model.tab(tab_id).is_none() {
                return Err(format!("tab t{} is not open", tab_id.0));
            }
            if model.is_tab_unloaded(tab_id) {
                return Err(format!("tab t{} is unloaded", tab_id.0));
            }
        }
        match action {
            "start" => {
                self.core.agent_start_vim_jump(tab_id, JumpKind::Captcha, or_page)?;
                self.wait_for_agent_vim(tab_id, Duration::from_millis(2500));
            }
            "key" => {
                let raw = key.unwrap_or("");
                let hint = Self::parse_agent_vim_key(raw).ok_or_else(|| {
                    if raw.trim().is_empty() {
                        "Give key for action \"key\" (for example a, <CR>, <Tab>, <Esc>, <BS>, <Space>).".to_string()
                    } else {
                        format!(
                            "Unrecognized vim key `{raw}`. Use one character or a token such as <CR>, <Tab>, <Esc>, <BS>, <Space>, <Left>, <Right>, <Up>, <Down>, <C-r>, <C-a>, <C-p>."
                        )
                    }
                })?;
                if self.core.page_hints_for_tab(tab_id).is_none() {
                    return Err(format!(
                        "No active vim labels or cursor on t{}. Call page_vim with action \"start\" first.",
                        tab_id.0
                    ));
                }
                let should_poll = matches!(hint, HintKey::Enter)
                    || matches!(&hint, HintKey::Chord(token) if token == "<C-r>" || token == "<C-a>");
                self.core
                    .agent_feed_page_hint_key(tab_id, hint)
                    .map_err(|error| error.to_string())?;
                self.wait_for_agent_vim(tab_id, Duration::from_millis(1500));
                thread::sleep(Duration::from_millis(120));
                if should_poll {
                    self.maybe_poll_agent_vim(tab_id);
                    self.wait_for_agent_vim(tab_id, Duration::from_millis(1000));
                }
            }
            "cancel" => self.core.agent_cancel_page_hints(tab_id),
            "state" => {
                self.maybe_poll_agent_vim(tab_id);
                self.wait_for_agent_vim(tab_id, Duration::from_millis(1000));
            }
            other => {
                return Err(format!(
                    "Unknown vim action `{other}`. Use start, key, cancel, or state."
                ));
            }
        }
        Ok(self.agent_vim_snapshot(tab_id))
    }

    fn wait_for_agent_vim(&self, tab_id: TabId, max_wait: Duration) {
        let deadline = Instant::now() + max_wait;
        loop {
            match self.core.page_hints_for_tab(tab_id) {
                None => return,
                Some(session)
                    if session.awaiting.is_none()
                        && !session.switching
                        && session.pending_cursor_drag.is_none()
                        && session.pending_purpose.is_none() =>
                {
                    return;
                }
                _ => {}
            }
            if Instant::now() >= deadline {
                return;
            }
            thread::sleep(Duration::from_millis(40));
        }
    }

    fn maybe_poll_agent_vim(&self, tab_id: TabId) {
        let Some(session) = self.core.page_hints_for_tab(tab_id) else {
            return;
        };
        if session.awaiting.is_some()
            || session.switching
            || session.pending_cursor_drag.is_some()
            || session.pending_purpose.is_some()
        {
            return;
        }
        let watches = session.cursor_pad.as_ref().is_some_and(|pad| pad.watches_captcha)
            || (session.cursor_pad.is_none() && session.staying);
        if watches {
            let _ = self.core.agent_poll_page_hints(tab_id);
        }
    }

    fn parse_agent_vim_key(raw: &str) -> Option<HintKey> {
        if raw == " " {
            return Some(HintKey::Space);
        }
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let lower = trimmed.to_ascii_lowercase();
        let token = match lower.as_str() {
            "cr" | "enter" | "return" | "<cr>" | "<enter>" => "<CR>",
            "esc" | "escape" | "<esc>" => "<Esc>",
            "tab" | "<tab>" => "<Tab>",
            "bs" | "backspace" | "<bs>" => "<BS>",
            "space" | "spacebar" | "<space>" => "<Space>",
            "left" | "arrowleft" | "arrow-left" | "<left>" => "<Left>",
            "right" | "arrowright" | "arrow-right" | "<right>" => "<Right>",
            "up" | "arrowup" | "arrow-up" | "<up>" => "<Up>",
            "down" | "arrowdown" | "arrow-down" | "<down>" => "<Down>",
            "s-left" | "<s-left>" => "<S-Left>",
            "s-right" | "<s-right>" => "<S-Right>",
            "s-up" | "<s-up>" => "<S-Up>",
            "s-down" | "<s-down>" => "<S-Down>",
            "c-r" | "ctrl+r" | "ctrl-r" | "control+r" | "<c-r>" => "<C-r>",
            "c-a" | "ctrl+a" | "ctrl-a" | "control+a" | "<c-a>" => "<C-a>",
            "c-p" | "ctrl+p" | "ctrl-p" | "control+p" | "<c-p>" => "<C-p>",
            "c-l" | "ctrl+l" | "ctrl-l" | "control+l" | "<c-l>" => "<C-l>",
            _ => trimmed,
        };
        let key = hint_key_from_notation(token);
        if key == HintKey::Other { None } else { Some(key) }
    }

    fn agent_vim_snapshot(&self, tab_id: TabId) -> Value {
        let session = self.core.page_hints_for_tab(tab_id);
        let editing = self.core.agent_vim_editing_for_tab(tab_id);
        let challenge = self.handle_captcha_live_state(tab_id).unwrap_or(Value::Null);
        let Some(session) = session else {
            return json!({
                "active": false,
                "editing": editing,
                "challenge": challenge,
            });
        };
        let round = |n: f32| (n * 10.0).round() / 10.0;
        let labels: Vec<Value> = session
            .visible_items()
            .map(|item| {
                json!({
                    "label": item.label,
                    "x": round(item.rect.x + item.rect.width / 2.0),
                    "y": round(item.rect.y + item.rect.height / 2.0),
                    "w": round(item.rect.width),
                    "h": round(item.rect.height),
                    "kind": item.kind,
                    "challenge": item.challenge,
                    "drag": item.drag,
                    "slider": item.slider,
                    "picture": item.picture,
                    "purpose": item.purpose,
                    "active": item.active,
                })
            })
            .collect();
        let cursor = session.cursor_pad.as_ref().map(|pad| {
            let layout = pad.shown_layout();
            let tags: Vec<Value> = layout
                .map(|layout| {
                    layout
                        .labels
                        .iter()
                        .enumerate()
                        .map(|(index, label)| {
                            let point = layout
                                .points
                                .get(index)
                                .copied()
                                .or_else(|| {
                                    layout
                                        .rects
                                        .get(index)
                                        .map(|rect| (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0))
                                })
                                .unwrap_or((0.0, 0.0));
                            json!({
                                "label": label,
                                "x": round(point.0),
                                "y": round(point.1),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            json!({
                "x": round(pad.cursor.0),
                "y": round(pad.cursor.1),
                "holding": pad.holding.is_some(),
                "click_on_jump": pad.click_on_jump,
                "typed": pad.typed,
                "count": pad.count,
                "clicks": pad.clicks.iter().map(|(x, y)| json!({ "x": round(*x), "y": round(*y) })).collect::<Vec<_>>(),
                "layout": layout.map(|layout| layout.kind.name()),
                "layout_index": pad.layout_index,
                "layout_count": pad.layouts.len(),
                "tags": tags,
                "banner": pad.banner,
                "notice": pad.notice,
                "prompt": pad.prompt_text(),
                "can_verify": pad.can_verify,
            })
        });
        let mode = if session.cursor_pad.is_some() {
            "cursor"
        } else if session.kind == JumpKind::Hints {
            "page"
        } else {
            "challenge"
        };
        json!({
            "active": true,
            "mode": mode,
            "ready": session.awaiting.is_none() && !session.switching,
            "editing": editing,
            "staying": session.staying,
            "typed": session.typed,
            "pattern": session.pattern,
            "notice": session.notice,
            "prompt": session.prompt_text(),
            "labels": labels,
            "cursor": cursor,
            "challenge": challenge,
        })
    }

    fn handle_captcha_live_state(&self, tab_id: TabId) -> Result<Value, String> {
        if let Some(data) = self.eval_captcha_json(tab_id, AutomationRequest::CaptchaLiveState) {
            return Ok(data);
        }
        Ok(json!({ "state": "none", "how": Value::Null, "passed": false, "failed": false, "checkbox": false }))
    }

    fn handle_captcha_to_front(&self, tab_id: TabId) -> Result<Value, String> {
        let model = self.core.model();
        let win = model.window_for_tab(tab_id);
        let is_bg = model.is_background_tab(tab_id);
        drop(model);
        let reveal = if is_bg {
            Command::BackgroundTabsOpen {
                select_tab: Some(tab_id),
                scope: None,
                collapse_rail: true,
            }
        } else {
            Command::TabActivate { tab_id }
        };
        let open_panel = Command::PanelOpen {
            panel_id: SidePanelId::new(AGENT_PANEL_ID),
            focus: false,
        };
        if let Some(wid) = win {
            let _ = self.core.invoke_in(wid, reveal);
            let _ = self.core.invoke_in(wid, open_panel);
        } else {
            let _ = self.core.invoke(reveal);
            let _ = self.core.invoke(open_panel);
        }
        Ok(json!({ "ok": true }))
    }

    fn parse_viewport_rect(val: &Value) -> Option<ViewportRect> {
        let x = val.get("left").or_else(|| val.get("x")).and_then(Value::as_f64)? as f32;
        let y = val.get("top").or_else(|| val.get("y")).and_then(Value::as_f64)? as f32;
        let width = val.get("width").and_then(Value::as_f64)? as f32;
        let height = val.get("height").and_then(Value::as_f64)? as f32;
        if width.is_finite() && height.is_finite() && width > 0.5 && height > 0.5 {
            Some(ViewportRect { x, y, width, height })
        } else {
            None
        }
    }

    /// Has the engine draw each crop anew at its own scale, so that it is sharper than the page is on screen. An error
    /// says that not even the first could be drawn.
    fn draw_captcha_crops(
        &self,
        tab_id: TabId,
        measured: &Value,
        crops: &[CaptchaCropSpec],
    ) -> Result<CaptchaShots, String> {
        let view_id = self
            .core
            .model()
            .tab(tab_id)
            .and_then(|tab| tab.view_id)
            .ok_or_else(|| "tab is unloaded or has no active view".to_string())?;
        let number = |name: &str| {
            let value = measured.get(name).and_then(Value::as_f64).unwrap_or(0.0) as f32;
            (value > 0.0).then_some(value).ok_or_else(|| format!("no {name}"))
        };
        let zoom = self.hub_adapter.view_capabilities(view_id).zoom_level;
        let zoom = if zoom.is_finite() && zoom > 0.05 { zoom } else { 1.0 };
        let px_per_css = number("devicePixelRatio")?;
        let view = ShotView {
            width_css: number("viewWidth")?,
            height_css: number("viewHeight")?,
            px_per_css,
            dpr: px_per_css / zoom,
        };
        let hints = self.core.page_hints_for_tab(tab_id);
        let deadline = Instant::now() + SCREENSHOT_TIMEOUT;
        let draw = |spec: &CaptchaCropSpec| {
            let shot = plan_engine_shot(&view, spec)
                .ok_or_else(|| "challenge rectangle lies outside the viewport".to_string())?;
            let (x, y, width, height) = shot.area;
            let mut request = PageCaptureRequest::new(
                Compositing_PageCaptureFormat::Bitmap,
                Some(device_rect(x, y, width, height)),
            );
            request.from_the_viewport = true;
            request.device_pixels_per_unit = shot.device_pixels_per_pixel;
            let left = deadline.saturating_duration_since(Instant::now());
            match self.hub_adapter.capture_page(view_id, request, left)? {
                PageCapture::Picture((width, height, pixels)) => {
                    let image = image_from_rgba(width, height, &pixels)?;
                    encode_engine_shot(&image, &shot, hints.as_ref().filter(|_| spec.with_labels))
                }
                PageCapture::Document(_) => Err("the challenge came as a document in place of a picture".to_string()),
            }
        };
        let mut shots = Vec::with_capacity(crops.len());
        for spec in crops {
            let shot = draw(spec);
            if shots.is_empty()
                && let Err(error) = shot
            {
                return Err(error);
            }
            shots.push(shot);
        }
        Ok(shots)
    }

    fn handle_captcha_capture(
        &self,
        tab_id: TabId,
        max_width: u32,
        want_labels: bool,
        skip_prepare: bool,
        already_labeled: bool,
        want_parts: bool,
    ) -> Result<Value, String> {
        // Whether the challenge was found inside a frame of the page, by that frame's own document.
        let mut seen_in_frame = skip_prepare;
        let state: &'static str = if skip_prepare {
            "settled"
        } else {
            let mut deadline = Instant::now() + Duration::from_millis(CAPTCHA_DRAW_MS);
            let mut last_place: Option<String> = None;
            let mut resolved = "timeout";
            // Whether a checkbox was seen, so a challenge may still open; and where the shot was when one was clicked, and
            // when: what a click opens in the page (a popup, a puzzle) is no frame of a challenge, and is known by the shot
            // moving to it.
            let round = CAPTCHA_OPEN_ROUND.fetch_add(1, Ordering::Relaxed);
            let mut checkbox = false;
            let mut clicked_here = false;
            let mut clicked: Option<(Option<String>, Instant)> = None;
            while Instant::now() < deadline {
                if self.core.model().tab(tab_id).is_none() {
                    return Err("tab closed during challenge capture".to_string());
                }
                let inspect = self.eval_captcha_json(
                    tab_id,
                    AutomationRequest::CaptchaInspect {
                        stay: false,
                        want_parts: false,
                    },
                );
                let cand = inspect
                    .as_ref()
                    .and_then(|v| v.get("candidate"))
                    .filter(|v| !v.is_null());
                let (open, drawn, is_challenge_frame, pictureless, place) = if let Some(c) = cand {
                    let rect = Self::parse_viewport_rect(c);
                    let challenge = c.get("challenge").and_then(Value::as_bool).unwrap_or(false);
                    let frame = c.get("frame").and_then(Value::as_bool).unwrap_or(false);
                    let full_w =
                        c.get("fullWidth")
                            .and_then(Value::as_f64)
                            .unwrap_or_else(|| rect.map_or(0.0, |r| f64::from(r.width))) as f32;
                    let full_h = c
                        .get("fullHeight")
                        .and_then(Value::as_f64)
                        .unwrap_or_else(|| rect.map_or(0.0, |r| f64::from(r.height)))
                        as f32;
                    let drawn = c.get("drawn").and_then(Value::as_bool).unwrap_or(false);
                    let pics = c.get("pictures").and_then(Value::as_u64).unwrap_or(0);
                    let fkey = c.get("frameKey").and_then(Value::as_str).unwrap_or("");
                    let open = challenge && full_w >= CAPTCHA_MIN_WIDTH && full_h >= CAPTCHA_MIN_HEIGHT;
                    let place = rect.map(|r| {
                        format!(
                            "{fkey}:{}:{}:{}:{}:{pics}",
                            r.x.round() as i32,
                            r.y.round() as i32,
                            r.width.round() as i32,
                            r.height.round() as i32
                        )
                    });
                    (open, drawn, challenge && frame, !frame && pics == 0, place)
                } else {
                    (false, false, false, false, None)
                };

                seen_in_frame |= inspect
                    .as_ref()
                    .and_then(|v| v.get("inSubFrame"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);

                let still = place.is_some() && place == last_place;
                captcha_say(|| {
                    format!(
                        "poll: place={} open={open} drawn={drawn} still={still} left={}ms",
                        place.as_deref().unwrap_or("-"),
                        deadline.saturating_duration_since(Instant::now()).as_millis()
                    )
                });
                last_place = place.clone();

                if open && drawn {
                    resolved = "open";
                    break;
                }

                if let Some(peek) = self.eval_captcha_json(tab_id, AutomationRequest::CaptchaLiveState) {
                    let passed = peek.get("passed").and_then(Value::as_bool).unwrap_or(false)
                        || peek.get("state").and_then(Value::as_str) == Some("solved");
                    // The box that the page draws is ticked by the click itself, before the challenge it opens is there.
                    let only_ticked = peek.get("ticked").and_then(Value::as_bool).unwrap_or(false)
                        && clicked
                            .as_ref()
                            .is_some_and(|(_, at)| (at.elapsed().as_millis() as u64) < CAPTCHA_OPENED_PICTURELESS_MS);
                    if passed && !only_ticked {
                        resolved = "passed";
                        break;
                    }
                    let peek_checkbox = peek.get("checkbox").and_then(Value::as_bool).unwrap_or(false);
                    checkbox |= peek_checkbox;
                    let failed = peek.get("failed").and_then(Value::as_bool).unwrap_or(false)
                        || peek.get("state").and_then(Value::as_str) == Some("failed");
                    // An expired checkbox widget (e.g. reCAPTCHA's expired-check message)
                    // still exposes an unchecked clickable checkbox: click it first instead of aborting as failed,
                    // and allow a brief grace period after clicking while the old expired banner clears.
                    let retryable_expired_checkbox = failed
                        && peek_checkbox
                        && (clicked.is_none()
                            || clicked.as_ref().is_some_and(|(_, at)| {
                                (at.elapsed().as_millis() as u64) < CAPTCHA_EXPIRED_RETRY_GRACE_MS
                            }));
                    if failed && !retryable_expired_checkbox {
                        resolved = "failed";
                        break;
                    }
                }

                // A challenge frame still opening is waited on. Anything else that is drawn and holds still is what there
                // is to shoot, unless a checkbox can still open more.
                let settled = cand.is_some() && !open && !is_challenge_frame && drawn && still;
                if settled && !checkbox {
                    resolved = "settled";
                    break;
                }
                // What a click opened in the page is shot once its puzzle is past its spinner: a picture of it is up and
                // holds still. A puzzle drawn with no picture element (a CSS background) gets a little longer instead.
                if settled
                    && let Some((from, at)) = &clicked
                    && place != *from
                    && at.elapsed().as_millis() as u64 >= CAPTCHA_OPENED_SETTLE_MS
                    && (!pictureless || at.elapsed().as_millis() as u64 >= CAPTCHA_OPENED_PICTURELESS_MS)
                {
                    resolved = "clicked";
                    break;
                }

                // The click on "I'm not a robot" that the user would have to make, made for them, so that the shot and
                // their part start at the challenge.
                if let Some(answer) = self.eval_captcha_json(
                    tab_id,
                    AutomationRequest::CaptchaOpen {
                        round,
                        skip: clicked_here,
                    },
                ) {
                    clicked_here |= answer.get("here").and_then(Value::as_bool).unwrap_or(false);
                    if let Some(opened) = answer
                        .get("opened")
                        .and_then(Value::as_array)
                        .filter(|opened| !opened.is_empty())
                    {
                        captcha_say(|| format!("clicked the checkbox of {}", Value::from(opened.clone())));
                        if clicked.is_none() {
                            deadline = Instant::now() + Duration::from_millis(CAPTCHA_OPENED_DRAW_MS);
                        }
                        clicked = Some((place, Instant::now()));
                    }
                }
                thread::sleep(Duration::from_millis(CAPTCHA_POLL_MS));
            }
            resolved
        };
        captcha_say(|| format!("the wait for the challenge ended: {state}"));

        let captcha_key = self.core.captcha_jump_key();
        if state == "passed" {
            return Ok(json!({
                "state": "passed",
                "labeled": Value::Null,
                "captchaKey": captcha_key,
            }));
        }

        // Read-only keyboard jump labeling (`gc` with `orPage: true`) when enabled and challenge is actionable.
        let labeled: Option<&'static str> = if skip_prepare {
            already_labeled.then_some("captcha")
        } else if want_labels && matches!(state, "open" | "settled" | "clicked") {
            if self.core.start_captcha_labels_for_tab(tab_id) {
                let wait_until = Instant::now() + Duration::from_millis(CAPTCHA_LABELS_WAIT_MS);
                let mut kind = None;
                while Instant::now() < wait_until {
                    let (ready, k) = self.core.captcha_label_status_for_tab(tab_id);
                    if ready {
                        kind = k;
                        break;
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                if kind.is_some() {
                    thread::sleep(Duration::from_millis(CAPTCHA_LABELS_SETTLE_MS));
                }
                kind
            } else {
                None
            }
        } else {
            None
        };

        captcha_say(|| format!("labeled: {}", labeled.unwrap_or("no")));

        // Re-inspect with `stay = labeled.is_some()` so labels are not shifted by scrolling, and gather challenge parts.
        let mut inspect = self.eval_captcha_json(
            tab_id,
            AutomationRequest::CaptchaInspect {
                stay: skip_prepare || labeled.is_some(),
                want_parts,
            },
        );

        // A challenge's own frame says when all its pictures are there, the example in its instruction too, which can come
        // after the grid.
        let waits_for_pictures = |inspect: &Option<Value>| {
            let candidate = inspect.as_ref().and_then(|v| v.get("candidate"));
            let is = |name: &str| candidate.and_then(|c| c.get(name)).and_then(Value::as_bool);
            (is("frame") == Some(true) || is("inside") == Some(true)) && is("drawn") == Some(false)
        };
        let pictures_until = Instant::now() + Duration::from_millis(CAPTCHA_PARTS_DRAW_MS);
        while want_parts && waits_for_pictures(&inspect) && Instant::now() < pictures_until {
            thread::sleep(Duration::from_millis(CAPTCHA_POLL_MS / 2));
            let next = self.eval_captcha_json(
                tab_id,
                AutomationRequest::CaptchaInspect {
                    stay: skip_prepare || labeled.is_some(),
                    want_parts: true,
                },
            );
            if next.is_none() {
                break;
            }
            inspect = next;
        }

        // Wait for multi-part challenge images to finish loading and settle in place (`#shootParts`).
        if want_parts
            && inspect
                .as_ref()
                .and_then(|v| v.get("candidate"))
                .and_then(|c| c.get("parts"))
                .is_some_and(|p| !p.is_null())
        {
            let parts_until = Instant::now() + Duration::from_millis(CAPTCHA_PARTS_DRAW_MS);
            let mut prev_still = inspect
                .as_ref()
                .and_then(|v| v.get("candidate"))
                .and_then(|c| c.get("parts"))
                .and_then(|p| p.get("still"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            while Instant::now() < parts_until {
                thread::sleep(Duration::from_millis(CAPTCHA_PARTS_STILL_MS));
                let next = self.eval_captcha_json(
                    tab_id,
                    AutomationRequest::CaptchaInspect {
                        stay: skip_prepare || labeled.is_some(),
                        want_parts: true,
                    },
                );
                let Some(next_val) = next else {
                    break;
                };
                let parts_obj = next_val
                    .get("candidate")
                    .and_then(|c| c.get("parts"))
                    .filter(|p| !p.is_null());
                let Some(p) = parts_obj else {
                    break;
                };
                let loading = p.get("loading").and_then(Value::as_bool).unwrap_or(false);
                let cur_still = p.get("still").and_then(Value::as_str).unwrap_or("").to_string();
                inspect = Some(next_val);
                if !loading && cur_still == prev_still {
                    break;
                }
                prev_still = cur_still;
            }
        }

        // Allow a freshly switched, scrolled, or newly labeled tab a brief moment to present its painted frame.
        thread::sleep(Duration::from_millis(if skip_prepare { 50 } else { 120 }));

        let view_width_css = inspect
            .as_ref()
            .and_then(|v| v.get("viewWidth"))
            .and_then(Value::as_f64)
            .map(|v| v as f32);
        let cand = inspect
            .as_ref()
            .and_then(|v| v.get("candidate"))
            .filter(|v| !v.is_null());
        // Nothing answers now, but the challenge was last seen in a frame, where a click replaced it with a puzzle that
        // has no name: that frame, whole, is closer to it than the page.
        let last_frame_rect = inspect
            .as_ref()
            .filter(|_| labeled.is_none() && seen_in_frame)
            .and_then(|v| v.get("lastFrame"))
            .and_then(Self::parse_viewport_rect);
        let candidate_rect = cand.and_then(Self::parse_viewport_rect);
        let main_rect = candidate_rect.or(last_frame_rect);
        let parts_val = if !want_parts {
            None
        } else {
            cand.and_then(|c| c.get("parts")).filter(|p| !p.is_null())
        };
        let parts_area_rect = parts_val
            .and_then(|p| p.get("area"))
            .and_then(Self::parse_viewport_rect);
        let inst_val = parts_val.and_then(|p| p.get("instruction")).filter(|i| !i.is_null());
        let inst_text = inst_val
            .and_then(|i| i.get("text"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let inst_pictures = inst_val
            .and_then(|i| i.get("pictures"))
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32;
        let inst_rect = inst_val.and_then(|i| i.get("rect")).and_then(Self::parse_viewport_rect);

        let mut crops = Vec::new();
        crops.push(CaptchaCropSpec {
            rect_css: main_rect,
            padding_css: if candidate_rect.is_some() { SHOT_PADDING } else { 0.0 },
            max_width,
            with_labels: labeled.is_some(),
        });
        let area_idx = if let Some(ar) = parts_area_rect {
            let idx = crops.len();
            crops.push(CaptchaCropSpec {
                rect_css: Some(ar),
                padding_css: 0.0,
                max_width,
                with_labels: labeled.is_some(),
            });
            Some(idx)
        } else {
            None
        };
        let inst_idx = if inst_text.is_some()
            && let Some(ir) = inst_rect
        {
            let idx = crops.len();
            crops.push(CaptchaCropSpec {
                rect_css: Some(ir),
                padding_css: 0.0,
                max_width,
                // Keep the instruction header unobstructed by jump labels.
                with_labels: false,
            });
            Some(idx)
        } else {
            None
        };

        let drawn = inspect
            .as_ref()
            .ok_or_else(|| "the page did not answer".to_string())
            .and_then(|measured| self.draw_captcha_crops(tab_id, measured, &crops));
        let rendered = match drawn {
            Ok(rendered) => rendered,
            Err(error) => {
                captcha_say(|| format!("shot from the last frame, as the engine drew none: {error}"));
                let (tx, rx) = mpsc::channel();
                self.tx_ui
                    .send_blocking(AgentUiEvent::CaptchaCaptureCrops {
                        tab_id,
                        crops,
                        view_width_css,
                        reply: tx,
                    })
                    .map_err(|_| "UI thread unavailable for challenge capture".to_string())?;
                rx.recv_timeout(SCREENSHOT_TIMEOUT)
                    .map_err(|_| "Challenge capture timed out".to_string())??
            }
        };
        captcha_say(|| {
            let sizes = rendered.iter().map(|shot| match shot {
                Ok((_, width, height)) => format!("{width}x{height}"),
                Err(error) => error.clone(),
            });
            format!("shots: {}", sizes.collect::<Vec<_>>().join(", "))
        });

        // What the challenge says, for who would rather hear it, or cannot see its picture.
        let sound = self
            .hub_adapter
            .eval_automation_sync(tab_id, AutomationRequest::CaptchaSound, CAPTCHA_SOUND_TIMEOUT)
            .ok()
            .and_then(|response| match response {
                AutomationResponse::AgentResult { data } => Some(data),
                _ => None,
            })
            .unwrap_or(Value::Null);
        captcha_say(|| match sound.get("data").and_then(Value::as_str) {
            Some(data) => format!(
                "sound: {} in {} letters",
                sound["mime"].as_str().unwrap_or("?"),
                data.len()
            ),
            None => "sound: none".to_string(),
        });

        let main_shot = rendered.first().and_then(|r| r.as_ref().ok());
        let (data, width, height) = match main_shot {
            Some((d, w, h)) => (Some(d.as_str()), *w, *h),
            None => (None, 0, 0),
        };

        let area_json = area_idx
            .and_then(|i| rendered.get(i))
            .and_then(|r| r.as_ref().ok())
            .map(|(d, w, h)| json!({ "data": d, "width": w, "height": h }));
        let inst_shot_json = inst_idx
            .and_then(|i| rendered.get(i))
            .and_then(|r| r.as_ref().ok())
            .map(|(d, w, h)| json!({ "data": d, "width": w, "height": h }));
        let inst_json = inst_text.map(|text| {
            json!({
                "text": text,
                "pictures": inst_pictures,
                "shot": inst_shot_json,
            })
        });
        let parts_json = if area_json.is_some() || inst_json.is_some() {
            json!({
                "area": area_json,
                "instruction": inst_json,
            })
        } else {
            Value::Null
        };

        Ok(json!({
            "state": state,
            "labeled": labeled,
            "captchaKey": captcha_key,
            "data": data,
            "width": width,
            "height": height,
            "cropped": main_rect.is_some(),
            "parts": parts_json,
            "sound": sound,
        }))
    }

    fn blocking_dialog_observation(&self, tab_id: TabId) -> Option<Value> {
        use zendia_browser_core::page_dialog::PageDialogKind;
        let model = self.core.model();
        let dialog = model.page_dialogs.get(&tab_id)?;
        if !dialog.kind.is_modal() {
            return None;
        }
        let kind_str = match &dialog.kind {
            PageDialogKind::Alert { .. } => "alert",
            PageDialogKind::Confirm { .. } => "confirm",
            PageDialogKind::Prompt { .. } => "prompt",
            PageDialogKind::BeforeUnload => "beforeunload",
            PageDialogKind::ExternalUrl { .. } => "external_url",
            PageDialogKind::Color { .. } | PageDialogKind::Date { .. } => return None,
        };
        let tab = model.tab(tab_id);
        Some(json!({
            "title": tab.map(|t| t.display_title()).unwrap_or_default(),
            "url": tab.map(|t| t.url.clone()).unwrap_or_default(),
            "loading": tab.is_some_and(|t| t.is_loading),
            "scroll": { "y": 0, "height": 0, "viewport": 0 },
            "elements": [],
            "omitted": 0,
            "frames": [],
            "text": "",
            "textCut": false,
            "dialog": {
                "kind": kind_str,
                "heading": dialog.heading(),
                "message": dialog.message(),
            }
        }))
    }

    fn blocking_dialog_error(&self, tab_id: TabId) -> Option<String> {
        let model = self.core.model();
        let dialog = model.page_dialogs.get(&tab_id)?;
        if !dialog.kind.is_modal() {
            return None;
        }
        Some(format!(
            "A browser dialog is blocking this page ({}: {}). Answer it first with page_act({{ action: \"dialog\", text: \"accept\" | \"dismiss\" | \"<prompt reply>\" }}).",
            dialog.heading(),
            dialog.message()
        ))
    }

    fn answer_page_dialog(&self, tab_id: TabId, raw: Option<&str>) -> Result<Value, String> {
        use zendia_browser_core::page_dialog::PageDialogKind;
        let dialog = self.core.model().page_dialogs.get(&tab_id).cloned();
        let Some(dialog) = dialog else {
            return Ok(json!({ "ok": false, "error": "There is no open browser dialog on this tab." }));
        };
        let answer_str = raw.unwrap_or("accept").trim();
        let lower = answer_str.to_ascii_lowercase();
        let (accepted, prompt_text) = match &dialog.kind {
            PageDialogKind::Prompt { .. } => {
                if matches!(lower.as_str(), "dismiss" | "cancel" | "false") {
                    (false, None)
                } else if matches!(lower.as_str(), "accept" | "ok" | "true") {
                    (true, Some(String::new()))
                } else {
                    (true, Some(answer_str.to_string()))
                }
            }
            _ => {
                let acc = !matches!(lower.as_str(), "dismiss" | "cancel" | "no" | "false");
                (acc, None)
            }
        };
        self.core
            .invoke(Command::PageDialogAnswer {
                tab_id: Some(tab_id),
                accepted,
                text: prompt_text,
                color: None,
                checked: false,
            })
            .map_err(|e| e.to_string())?;
        thread::sleep(Duration::from_millis(120));
        let done = if accepted {
            "Accepted browser dialog".to_string()
        } else {
            "Dismissed browser dialog".to_string()
        };
        Ok(json!({ "ok": true, "done": done, "navigated": null, "changed": true }))
    }

    fn eval_agent_result(&self, tab_id: TabId, request: AutomationRequest) -> Result<Value, String> {
        self.eval_agent_result_in_world(tab_id, request, zendia_automation::AUTOMATION_WORLD_NAME)
    }

    fn eval_agent_result_in_world(
        &self,
        tab_id: TabId,
        request: AutomationRequest,
        world: &'static str,
    ) -> Result<Value, String> {
        let resp = self
            .hub_adapter
            .eval_automation_sync_in_world(tab_id, request, world, AUTOMATION_TIMEOUT)?;
        match resp {
            AutomationResponse::AgentResult { data } => Ok(data),
            other => Err(format!("unexpected automation response: {other:?}")),
        }
    }
}

/// Notes that this profile sent something to an agent. Written once, and empty: only that it exists matters.
fn remember_use() {
    let path = use_marker();
    if path.exists() {
        return;
    }
    let written = std::fs::create_dir_all(path.parent().expect("a file in a folder")).and_then(|()| {
        std::fs::File::create(&path)?;
        Ok(())
    });
    if let Err(error) = written {
        eprintln!("zendia: failed to write {}: {error}", path.display());
    }
}

fn use_marker() -> PathBuf {
    startup().data_directory.join("agent").join("used")
}

/// Whether this profile ever sent something to an agent. AgentServer starts with the browser only for those who did.
pub fn was_used() -> bool {
    use_marker().exists()
}

impl AgentSource for AgentAdapter {
    fn send(
        &self,
        conversation_id: Option<ConversationId>,
        tab_id: Option<TabId>,
        agent_id: Option<AgentId>,
        prompt: String,
        files: Vec<String>,
    ) -> CommandResult {
        remember_use();
        // A mentioned tab is one the agent is asked to work on: an unloaded one loads now, behind the page on screen.
        for tab in zendia_browser_core::mention::mentioned_tabs(&prompt) {
            if let Err(err) = self.hub_adapter.wake_tab_view(tab, true) {
                eprintln!("zendia: failed to load a mentioned tab: {err}");
            }
        }
        self.send_op(json!({
            "op": "agent_send",
            "conversationId": conversation_id.map(|c| c.0),
            "tabId": tab_id.map(|t| t.0),
            "agentId": agent_id.map(|a| a.0),
            "prompt": prompt,
            "files": files,
        }))
    }

    fn stop(&self, conversation_id: Option<ConversationId>, tab_id: Option<TabId>) -> CommandResult {
        self.send_op(json!({
            "op": "agent_stop",
            "conversationId": conversation_id.map(|c| c.0),
            "tabId": tab_id.map(|t| t.0),
        }))
    }

    fn new_conversation(&self, tab_id: Option<TabId>, agent_id: Option<AgentId>) -> CommandResult {
        if !self.core.model().agents.iter().any(|a| a.available) {
            let _ = self.refresh_agents();
        }
        self.send_op(json!({
            "op": "agent_new",
            "tabId": tab_id.map(|t| t.0),
            "agentId": agent_id.map(|a| a.0),
        }))
    }

    fn select_agent(&self, agent_id: &AgentId, tab_id: Option<TabId>) -> CommandResult {
        let resolved_tab = tab_id.or_else(|| self.core.model().active_tab).map(|t| t.0);
        self.send_op(json!({
            "op": "agent_select",
            "agentId": agent_id.0,
            "tabId": resolved_tab,
        }))
    }

    fn ensure_connected(&self, agent_id: &AgentId) -> CommandResult {
        self.send_op(json!({
            "op": "agent_ensure_connected",
            "agentId": agent_id.0,
        }))
    }

    fn set_model(&self, agent_id: &AgentId, model_id: Option<ModelId>) -> CommandResult {
        self.send_op(json!({
            "op": "agent_set_model",
            "agentId": agent_id.0,
            "modelId": model_id.map(|m| m.0),
        }))
    }

    fn set_effort(&self, agent_id: &AgentId, effort: Option<ModelEffort>) -> CommandResult {
        self.send_op(json!({
            "op": "agent_set_effort",
            "agentId": agent_id.0,
            "effort": effort.map(ModelEffort::as_str),
        }))
    }

    fn set_context(&self, agent_id: &AgentId, context_id: Option<String>) -> CommandResult {
        self.send_op(json!({
            "op": "agent_set_context",
            "agentId": agent_id.0,
            "contextId": context_id,
        }))
    }

    fn confirm(&self, conversation_id: ConversationId, step_id: StepId, allow: bool) -> CommandResult {
        self.send_op(json!({
            "op": "agent_confirm",
            "conversationId": conversation_id.0,
            "stepId": step_id.0,
            "allow": allow,
        }))
    }

    fn switch_conversation(&self, conversation_id: ConversationId, tab_id: Option<TabId>) -> CommandResult {
        self.send_op(json!({
            "op": "agent_switch_conversation",
            "conversationId": conversation_id.0,
            "tabId": tab_id.map(|t| t.0),
        }))
    }

    fn mark_seen(&self, conversation_id: ConversationId) -> CommandResult {
        self.send_op(json!({
            "op": "agent_mark_seen",
            "conversationId": conversation_id.0,
        }))
    }

    fn dismiss(&self, conversation_id: ConversationId) -> CommandResult {
        self.send_op(json!({
            "op": "agent_dismiss",
            "conversationId": conversation_id.0,
        }))
    }

    fn instruction_add(&self) -> CommandResult {
        self.send_op(json!({ "op": "instruction_add" }))
    }

    fn instruction_update(
        &self,
        id: InstructionId,
        enabled: Option<bool>,
        title: Option<String>,
        text: Option<String>,
    ) -> CommandResult {
        self.send_op(json!({
            "op": "instruction_update",
            "id": id.0,
            "enabled": enabled,
            "title": title,
            "text": text,
        }))
    }

    fn instruction_remove(&self, id: InstructionId) -> CommandResult {
        self.send_op(json!({
            "op": "instruction_remove",
            "id": id.0,
        }))
    }

    fn instruction_set_file(&self, id: InstructionId, file: Option<InstructionAttachment>) -> CommandResult {
        let file_json = file.map(|f| json!({ "name": f.name, "path": f.path }));
        self.send_op(json!({
            "op": "instruction_set_file",
            "id": id.0,
            "file": file_json,
        }))
    }

    fn open_log(&self, tab_id: Option<TabId>) -> CommandResult {
        self.send_op(json!({
            "op": "agent_open_log",
            "tabId": tab_id.map(|t| t.0),
        }))
    }

    fn refresh_agents(&self) -> CommandResult {
        self.send_op(json!({ "op": "agent_refresh_agents" }))
    }

    fn refresh_models(&self, agent_id: Option<&AgentId>) -> CommandResult {
        self.send_op(json!({
            "op": "agent_refresh_models",
            "agentId": agent_id.map(|a| a.0.as_str()),
        }))
    }

    fn restart_service(&self) -> CommandResult {
        self.stop_child(false);
        self.core.mark_agent_conversations_stopped();
        self.core.feed_agent_driving_tabs(BTreeMap::new());
        self.core.feed_agent_service_status(ServiceStatus::Restarting);
        let _ = self.tx_ui.send_blocking(AgentUiEvent::ServiceDisconnected {
            reason: "Restarting AgentServer".to_string(),
        });
        Ok(())
    }

    fn sync_settings(&self, settings: AgentSyncSettings) {
        self.send_op_if_running(json!({
            "op": "agent_set_prefs",
            "loopEnabled": settings.loop_enabled,
            "stealFocus": settings.steal_focus,
            "captchaEnabled": settings.captcha_enabled,
            "captchaLabels": settings.captcha_labels,
            "captchaAgent": settings.captcha_agent,
            "captchaModel": settings.captcha_model,
        }));
    }

    fn ui_bridge_prompt(&self, conversation_id: ConversationId, text: String) -> CommandResult {
        self.send_op(json!({
            "op": "ui_bridge_prompt",
            "conversationId": conversation_id.0,
            "text": text,
        }))
    }

    fn on_tab_closed(&self, tab_id: TabId) {
        self.devtools_network.unwatch_tab(tab_id);
        self.send_op_if_running(json!({
            "op": "tab_closed",
            "tabId": tab_id.0,
        }));
    }

    fn on_tab_activated(&self, tab_id: TabId) {
        self.send_op_if_running(json!({
            "op": "tab_activated",
            "tabId": tab_id.0,
        }));
    }

    fn on_captcha_state_changed(&self, tab_id: TabId, update: CaptchaStateUpdate) {
        captcha_say(|| {
            format!(
                "tab {}: {}, {} ({}) [{}]",
                tab_id.0,
                update.text,
                update.state.as_deref().unwrap_or("none"),
                update.how.as_deref().unwrap_or("-"),
                update.url
            )
        });
        self.send_op_if_running(json!({
            "op": "captcha_state",
            "tabId": tab_id.0,
            "url": update.url,
            "text": update.text,
            "state": update.state,
            "how": update.how,
            "audio": update.audio,
            "asksOnPage": update.asks_on_page,
            "hasDetections": update.has_detections,
        }));
    }

    fn summarize_captcha(&self, tab_id: Option<TabId>) -> CommandResult {
        if !zendia_browser_core::captcha::captcha_subagent_allowed() {
            return Ok(());
        }
        let Some(target_tab) = tab_id.or_else(|| self.core.model().active_tab) else {
            return Ok(());
        };
        let snapshot = self.core.captcha_watch_snapshot(target_tab);
        let mut payload = json!({
            "op": "agent_summarize_captcha",
            "tabId": target_tab.0,
        });
        if let Some(update) = snapshot
            && let Some(obj) = payload.as_object_mut()
        {
            obj.insert("url".to_string(), json!(update.url));
            obj.insert("text".to_string(), json!(update.text));
            obj.insert("state".to_string(), json!(update.state));
            obj.insert("how".to_string(), json!(update.how));
            obj.insert("audio".to_string(), json!(update.audio));
            obj.insert("asksOnPage".to_string(), json!(update.asks_on_page));
            obj.insert("hasDetections".to_string(), json!(update.has_detections));
        }
        self.send_op(payload)
    }

    fn resume_captcha(&self, tab_id: Option<TabId>) -> CommandResult {
        if !zendia_browser_core::captcha::captcha_subagent_allowed() {
            return Ok(());
        }
        let Some(target_tab) = tab_id.or_else(|| self.core.model().active_tab) else {
            return Ok(());
        };
        self.send_op(json!({
            "op": "agent_resume_captcha",
            "tabId": target_tab.0,
        }))
    }
}

/// Scales raw RGBA screenshot pixels (from `HubTabAdapter::request_screenshot`, e.g. for background tabs) to at most
/// [`MAX_SCREENSHOT_WIDTH`] pixels wide and encodes them as a base64 JPEG (quality 80).
pub fn encode_rgba_screenshot_jpeg(width: u32, height: u32, rgba: &[u8]) -> Result<(String, u32, u32), String> {
    let sw = i32::try_from(width).map_err(|_| "invalid screenshot width".to_string())?;
    let sh = i32::try_from(height).map_err(|_| "invalid screenshot height".to_string())?;
    if sw <= 0 || sh <= 0 || rgba.len() < (sw as usize) * (sh as usize) * 4 {
        return Err("Hub screenshot returned empty pixel buffer".to_string());
    }
    let info = skia_safe::ImageInfo::new(
        (sw, sh),
        skia_safe::ColorType::RGBA8888,
        skia_safe::AlphaType::Unpremul,
        None,
    );
    let data = skia_safe::Data::new_copy(rgba);
    let src = skia_safe::images::raster_from_data(&info, data, (sw as usize) * 4)
        .ok_or_else(|| "failed to build Skia image from Hub screenshot".to_string())?;
    let (dw, dh) = if sw > MAX_SCREENSHOT_WIDTH {
        let scale = f64::from(MAX_SCREENSHOT_WIDTH) / f64::from(sw);
        (MAX_SCREENSHOT_WIDTH, ((f64::from(sh) * scale).round() as i32).max(1))
    } else {
        (sw, sh)
    };
    let img = if dw != sw || dh != sh {
        let mut surface =
            raster_n32_premul((dw, dh)).ok_or_else(|| "failed to allocate screenshot raster surface".to_string())?;
        let dst_rect = SkRect::from_wh(dw as f32, dh as f32);
        let paint = Paint::default();
        surface.canvas().draw_image_rect_with_sampling_options(
            &src,
            None,
            dst_rect,
            SamplingOptions::new(FilterMode::Linear, MipmapMode::Linear),
            &paint,
        );
        surface.image_snapshot()
    } else {
        src
    };
    let encoded = img
        .encode(None, EncodedImageFormat::JPEG, Some(80))
        .ok_or_else(|| "failed to encode Hub screenshot as JPEG".to_string())?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(encoded.as_bytes());
    Ok((b64, dw as u32, dh as u32))
}

/// Scales a painted Skia page frame to at most [`MAX_SCREENSHOT_WIDTH`] pixels wide and encodes it as a base64 JPEG
/// (quality 80), returning `(base64_jpeg, width, height)`.
pub fn encode_screenshot_jpeg(frame: &ImageHandle) -> Result<(String, u32, u32), String> {
    let src = &frame.image;
    let sw = src.width();
    let sh = src.height();
    if sw <= 0 || sh <= 0 {
        return Err("painted frame has empty dimensions".to_string());
    }
    let (dw, dh) = if sw > MAX_SCREENSHOT_WIDTH {
        let scale = f64::from(MAX_SCREENSHOT_WIDTH) / f64::from(sw);
        (MAX_SCREENSHOT_WIDTH, ((f64::from(sh) * scale).round() as i32).max(1))
    } else {
        (sw, sh)
    };
    let img = if dw != sw || dh != sh {
        let mut surface =
            raster_n32_premul((dw, dh)).ok_or_else(|| "failed to allocate screenshot raster surface".to_string())?;
        let dst_rect = SkRect::from_wh(dw as f32, dh as f32);
        let paint = Paint::default();
        surface.canvas().draw_image_rect_with_sampling_options(
            src,
            None,
            dst_rect,
            SamplingOptions::new(FilterMode::Linear, MipmapMode::Linear),
            &paint,
        );
        surface.image_snapshot()
    } else {
        src.clone()
    };
    let encoded = img
        .encode(None, EncodedImageFormat::JPEG, Some(80))
        .ok_or_else(|| "failed to encode screenshot as JPEG".to_string())?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(encoded.as_bytes());
    Ok((b64, dw as u32, dh as u32))
}

/// Crops a painted Skia tab frame to a logical CSS-pixel `rect` (or the whole viewport when `whole_page` is true or
/// `rect` is `None`) and encodes it as PNG bytes for Agent attachments or Web Chat Ask image/region attachments.
pub fn crop_frame_to_png(
    handle: &ImageHandle,
    rect: Option<zendia_browser_core::region::RegionRect>,
    whole_page: bool,
    device_pixel_ratio: f64,
    zoom_level: f32,
) -> Result<(Vec<u8>, u32, u32), String> {
    let src = &handle.image;
    let sw = src.width();
    let sh = src.height();
    if sw <= 0 || sh <= 0 {
        return Err("empty page frame".to_string());
    }
    let dpr = if device_pixel_ratio.is_finite() && device_pixel_ratio > 0.0 {
        device_pixel_ratio as f32
    } else {
        1.0
    };
    let zoom = if zoom_level.is_finite() && zoom_level > 0.05 {
        zoom_level
    } else {
        1.0
    };
    let scale = dpr * zoom;

    let (sx, sy, cw, ch) = if let Some(r) = rect.filter(|_| !whole_page) {
        let x0 = (r.x * scale).floor().clamp(0.0, (sw - 1) as f32);
        let y0 = (r.y * scale).floor().clamp(0.0, (sh - 1) as f32);
        let x1 = ((r.x + r.width) * scale).ceil().clamp(x0 + 1.0, sw as f32);
        let y1 = ((r.y + r.height) * scale).ceil().clamp(y0 + 1.0, sh as f32);
        (x0, y0, (x1 - x0).max(1.0), (y1 - y0).max(1.0))
    } else {
        (0.0f32, 0.0f32, sw as f32, sh as f32)
    };

    let dst_w = (cw.round() as i32).clamp(1, 4096);
    let dst_h = (ch.round() as i32).clamp(1, 4096);
    let mut surface =
        raster_n32_premul((dst_w, dst_h)).ok_or_else(|| "failed to allocate region crop raster surface".to_string())?;
    let src_rect = SkRect::from_xywh(sx, sy, cw, ch);
    let dst_rect = SkRect::from_wh(dst_w as f32, dst_h as f32);
    let paint = Paint::default();
    surface.canvas().draw_image_rect_with_sampling_options(
        src,
        Some((&src_rect, skia_safe::canvas::SrcRectConstraint::Strict)),
        dst_rect,
        SamplingOptions::new(FilterMode::Linear, MipmapMode::None),
        &paint,
    );
    let encoded = surface
        .image_snapshot()
        .encode(None, EncodedImageFormat::PNG, None)
        .ok_or_else(|| "failed to encode cropped region as PNG".to_string())?;
    Ok((encoded.as_bytes().to_vec(), dst_w as u32, dst_h as u32))
}

fn find_agent_server_executable() -> Result<PathBuf, String> {
    find_service_executable(AGENT_BIN_NAME, Some("ZENDIA_AGENT_SERVER")).map_err(|e| e.to_string())
}

fn parse_selections(val: Option<&Value>) -> BTreeMap<AgentId, AgentSelection> {
    let mut map = BTreeMap::new();
    let Some(obj) = val.and_then(Value::as_object) else {
        return map;
    };
    for (aid, entry) in obj {
        let model_id = entry
            .get("model_id")
            .or_else(|| entry.get("modelId"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ModelId::new);
        let effort = entry.get("effort").and_then(Value::as_str).and_then(ModelEffort::parse);
        let context_id = entry
            .get("context_id")
            .or_else(|| entry.get("contextId"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        map.insert(
            AgentId::new(aid),
            AgentSelection {
                model_id,
                effort,
                context_id,
            },
        );
    }
    map
}

fn parse_model_info(val: &Value) -> Option<ModelInfo> {
    let id = val.get("id").and_then(Value::as_str)?;
    let name = val.get("name").and_then(Value::as_str).unwrap_or(id);
    let provider = val
        .get("section")
        .or_else(|| val.get("provider"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let efforts: Vec<ModelEffort> = val
        .get("efforts")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .filter_map(ModelEffort::parse)
                .collect()
        })
        .unwrap_or_default();
    let default_effort = val
        .get("defaultEffort")
        .or_else(|| val.get("default_effort"))
        .and_then(Value::as_str)
        .and_then(ModelEffort::parse)
        .or_else(|| efforts.first().copied())
        .unwrap_or(ModelEffort::Medium);
    let context_choices: Vec<ContextChoice> = val
        .get("contexts")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .enumerate()
                .filter_map(|(idx, c)| {
                    let cid = c.get("id").and_then(Value::as_str)?.to_string();
                    let label = c.get("label").and_then(Value::as_str).unwrap_or(&cid).to_string();
                    let tokens = c.get("tokens").and_then(Value::as_u64).unwrap_or(200_000) as u32;
                    let is_default = c.get("default").and_then(Value::as_bool).unwrap_or(idx == 0);
                    Some(ContextChoice {
                        id: cid,
                        label,
                        tokens,
                        is_default,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let context_window = context_choices
        .iter()
        .find(|c| c.is_default)
        .or_else(|| context_choices.first())
        .map(|c| c.tokens)
        .or_else(|| val.get("context").and_then(Value::as_u64).map(|n| n as u32))
        .unwrap_or(200_000);
    let inputs: Vec<&str> = val
        .get("input")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let (inputs_known, supports_images, supports_video, supports_audio, supports_pdf) = if inputs.is_empty() {
        zendia_browser_core::agent::infer_model_capabilities(&format!("{id} {name}"))
    } else {
        (
            true,
            inputs.contains(&"image"),
            inputs.contains(&"video"),
            inputs.contains(&"audio"),
            inputs.contains(&"pdf"),
        )
    };
    Some(ModelInfo {
        id: ModelId::new(id),
        name: name.to_string(),
        provider,
        context_window,
        effort: default_effort,
        section: val.get("section").and_then(Value::as_str).map(str::to_string),
        detail: val.get("detail").and_then(Value::as_str).map(str::to_string),
        efforts,
        context_choices,
        supports_images,
        supports_video,
        supports_audio,
        supports_pdf,
        inputs_known,
    })
}

fn parse_instruction(val: &Value) -> Option<AgentInstruction> {
    let id = val.get("id").and_then(Value::as_u64)?;
    let enabled = val.get("enabled").and_then(Value::as_bool).unwrap_or(true);
    let title = val.get("title").and_then(Value::as_str).unwrap_or("").to_string();
    let text = val.get("text").and_then(Value::as_str).unwrap_or("").to_string();
    let file = val.get("file").and_then(Value::as_object).and_then(|f| {
        let name = f.get("name").and_then(Value::as_str)?.to_string();
        let path = f.get("path").and_then(Value::as_str)?.to_string();
        let size_bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let kind = AttachmentKind::from_filename(&name);
        Some(InstructionAttachment {
            name,
            path,
            size_bytes,
            kind,
        })
    });
    Some(AgentInstruction {
        id: InstructionId(id),
        enabled,
        title,
        text,
        file,
    })
}

type ParsedConversation = (
    Conversation,
    Vec<TabId>,
    Option<String>,
    Option<String>,
    Option<WorkSummary>,
    Option<u64>,
);

fn parse_conversation(val: &Value) -> Option<ParsedConversation> {
    let id = ConversationId(val.get("id").and_then(Value::as_u64)?);
    let agent_id = AgentId::new(val.get("agentId").and_then(Value::as_str).unwrap_or("claude"));
    let tab_id = val.get("tabId").and_then(Value::as_u64).map(TabId);
    let tabs: Vec<TabId> = val
        .get("tabs")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_u64).map(TabId).collect())
        .unwrap_or_default();
    let title = val.get("title").and_then(Value::as_str).unwrap_or("").to_string();
    let model_id = ModelId::new(val.get("modelId").and_then(Value::as_str).unwrap_or(""));
    let status = match val.get("status").and_then(Value::as_str).unwrap_or("idle") {
        "working" => ConversationStatus::Working,
        "waiting_for_user" => ConversationStatus::WaitingForUser,
        "finished" => ConversationStatus::Finished,
        "stopped" => ConversationStatus::Stopped,
        _ => ConversationStatus::Idle,
    };
    let steps: Vec<ConversationStep> = val
        .get("steps")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_step).collect())
        .unwrap_or_default();
    let unseen = val.get("unseen").and_then(Value::as_bool).unwrap_or(false);
    let elapsed_secs = val.get("elapsedSecs").and_then(Value::as_u64).unwrap_or(0);
    let updated_at_ms = val.get("updatedAtMs").and_then(Value::as_u64).filter(|&ms| ms > 0);
    let unsent = val
        .get("unsent")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let log_path = val
        .get("logPath")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let work = val.get("work").and_then(Value::as_object).map(|w| WorkSummary {
        done: w.get("done").and_then(Value::as_u64).unwrap_or(0) as u32,
        total: w.get("total").and_then(Value::as_u64).unwrap_or(0) as u32,
        blocked: w.get("blocked").and_then(Value::as_u64).unwrap_or(0) as u32,
        paused_reason: w.get("pausedReason").and_then(Value::as_str).map(str::to_string),
    });

    Some((
        Conversation {
            id,
            agent_id,
            tab_id,
            title,
            model_id,
            status,
            steps,
            unseen,
            elapsed_secs,
        },
        tabs,
        unsent,
        log_path,
        work,
        updated_at_ms,
    ))
}

fn parse_step(val: &Value) -> Option<ConversationStep> {
    let id = StepId(val.get("id").and_then(Value::as_u64)?);
    let kind_obj = val.get("kind")?;
    let kind_tag = kind_obj.get("kind").and_then(Value::as_str)?;
    let kind = match kind_tag {
        "user_prompt" => StepKind::UserPrompt,
        "thinking" => StepKind::Thinking,
        "tool_call" => StepKind::ToolCall {
            tool: kind_obj
                .get("tool")
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string(),
        },
        "response" => StepKind::Response,
        "confirmation" => StepKind::Confirmation {
            prompt: kind_obj.get("prompt").and_then(Value::as_str).unwrap_or("").to_string(),
            resolved: kind_obj.get("resolved").and_then(Value::as_bool),
        },
        "agent_table" => {
            let title = kind_obj
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("Table")
                .to_string();
            let columns: Vec<String> = kind_obj
                .get("columns")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            let rows: Vec<AgentTableRow> = kind_obj
                .get("rows")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .map(|r| {
                            let cells = r
                                .get("cells")
                                .and_then(Value::as_array)
                                .map(|ca| {
                                    ca.iter()
                                        .map(|c| match c {
                                            Value::String(s) => s.clone(),
                                            Value::Number(n) => n.to_string(),
                                            Value::Bool(b) => b.to_string(),
                                            _ => String::new(),
                                        })
                                        .collect()
                                })
                                .unwrap_or_default();
                            let url = r
                                .get("url")
                                .and_then(Value::as_str)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string);
                            let tab_id = r
                                .get("tab")
                                .and_then(Value::as_str)
                                .and_then(|s| s.strip_prefix('t').unwrap_or(s).parse::<u64>().ok())
                                .or_else(|| r.get("tab").and_then(Value::as_u64))
                                .map(TabId);
                            AgentTableRow { cells, url, tab_id }
                        })
                        .collect()
                })
                .unwrap_or_default();
            let note = kind_obj
                .get("note")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            StepKind::AgentTable(AgentTable {
                title,
                columns,
                rows,
                note,
            })
        }
        "html_page" => StepKind::HtmlPage(AgentHtmlPage {
            id: kind_obj.get("id").and_then(Value::as_str).unwrap_or("page").to_string(),
            title: kind_obj
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("View")
                .to_string(),
            height: kind_obj.get("height").and_then(Value::as_u64).unwrap_or(200) as u32,
            css: kind_obj.get("css").and_then(Value::as_str).unwrap_or("").to_string(),
            html: kind_obj.get("html").and_then(Value::as_str).unwrap_or("").to_string(),
            js: kind_obj.get("js").and_then(Value::as_str).unwrap_or("").to_string(),
            draft: kind_obj.get("draft").and_then(Value::as_bool).unwrap_or(false),
            revision: kind_obj.get("revision").and_then(Value::as_u64).unwrap_or(1),
        }),
        "note" => StepKind::Note,
        "error" => StepKind::Error,
        _ => return None,
    };

    let summary = val.get("summary").and_then(Value::as_str).unwrap_or("").to_string();
    let detail = val
        .get("detail")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let status = match val.get("status").and_then(Value::as_str).unwrap_or("completed") {
        "pending" => StepStatus::Pending,
        "running" => StepStatus::Running,
        "failed" => StepStatus::Failed,
        "waiting_for_user" => StepStatus::WaitingForUser,
        _ => StepStatus::Completed,
    };
    let files: Vec<String> = val
        .get("files")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    let steer = match val.get("steer").and_then(Value::as_str) {
        Some("queued") => Some(SteerStatus::Queued),
        Some("steering") => Some(SteerStatus::Steering),
        Some("delivered") => Some(SteerStatus::Delivered),
        _ => None,
    };
    let streaming = val.get("streaming").and_then(Value::as_bool).unwrap_or(false);
    let subagent = val.get("subagent").and_then(Value::as_bool).unwrap_or(false);

    Some(ConversationStep {
        id,
        kind,
        summary,
        detail,
        status,
        files,
        steer,
        streaming,
        subagent,
    })
}
