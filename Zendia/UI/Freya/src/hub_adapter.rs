/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Thin adapter bridging Ladybird's Hub messages and the browser core's tab model and commands.

use crate::hub::{self, startup};
use hub_protocol::ipc_types::hub_server::messages as server;
use hub_protocol::*;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use zendia_automation::{AutomationRequest, AutomationResponse};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::address_bar::SearchEngine;
use zendia_browser_core::commands::{Command, CommandError, CommandResult, MediaAction};
use zendia_browser_core::model::{FaviconImage, Tab, TabId, TabKind};
use zendia_browser_core::stub::StubBackend;
use zendia_browser_core::tab_source::{PointerEventKind, PointerStep, TabSource, TabUpdate, TouchStage};
use zendia_browser_core::vim_keys::{FieldEdit, VimCommand};

/// A screenshot answer: width, height and RGBA pixels.
type ScreenshotPixels = (u32, u32, Vec<u8>);

struct QueuedPointerAction {
    view_id: u64,
    step: PointerStep,
    scale: f64,
}

/// Per-view capability flags cached from `Hub::ViewState` for building context menus.
#[derive(Clone, Copy, Debug, Default)]
pub struct ViewCapabilities {
    pub can_view_source: bool,
    pub can_report_website_issue: bool,
    pub zoom_level: f32,
}

/// Live audio capture, URL, crash, and microphone permission snapshot cached per Hub view.
#[derive(Clone, Debug, Default)]
pub struct ViewMediaState {
    pub url: String,
    pub is_loading: bool,
    pub is_capturing_audio: bool,
    pub uses_microphone_indicator: bool,
    pub microphone_blocked: bool,
    pub permission_origin: Option<URL_Origin>,
    pub crashed: bool,
}

/// Active Hub permission prompt waiting for a user decision (`ViewRequestPermission`).
#[derive(Clone, Debug, PartialEq)]
pub struct PendingPermissionPrompt {
    pub view_id: u64,
    pub answer_id: u64,
    pub request: WebView_PermissionPromptRequest,
    pub shown_reported: bool,
}

impl PendingPermissionPrompt {
    /// Human-readable host or file label for displaying the requesting site in the permission prompt UI.
    pub fn origin_label(&self) -> String {
        if self.request.is_file {
            return "this local file".to_string();
        }
        origin_host_display(&self.request.top_level_origin)
    }

    pub fn permission_label(&self) -> &'static str {
        match self.request.name {
            Web_Permissions_PermissionName::Microphone => "microphone",
            Web_Permissions_PermissionName::Geolocation => "location",
            Web_Permissions_PermissionName::Notifications => "notifications",
        }
    }
}

/// Extracts a readable host (with port when non-default) from a [`URL_Origin`].
pub fn origin_host_display(origin: &URL_Origin) -> String {
    match origin {
        URL_Origin::Tuple(tuple) => {
            let host = match &tuple.host {
                URL_Host::Domain(s) | URL_Host::Opaque(s) => s.as_str().unwrap_or_default().to_string(),
                URL_Host::Ipv4(ip) => std::net::Ipv4Addr::from(*ip).to_string(),
                URL_Host::Ipv6(bytes) => {
                    if bytes.len() == 16 {
                        let mut arr = [0u8; 16];
                        arr.copy_from_slice(bytes);
                        format!("[{}]", std::net::Ipv6Addr::from(arr))
                    } else {
                        "this site".to_string()
                    }
                }
            };
            if host.is_empty() {
                return "this site".to_string();
            }
            match tuple.port {
                Some(port) => format!("{host}:{port}"),
                None => host,
            }
        }
        URL_Origin::Opaque(_) => "this site".to_string(),
    }
}

fn origin_matches_url_string(origin: &URL_Origin, origin_str: &str) -> bool {
    let trimmed = origin_str.trim().trim_end_matches('/');
    let URL_Origin::Tuple(tuple) = origin else {
        return false;
    };
    let scheme = tuple.scheme.as_ref().and_then(|s| s.as_str().ok()).unwrap_or("");
    let host = origin_host_display(origin);
    let serialized = format!("{scheme}://{host}");
    serialized.eq_ignore_ascii_case(trimmed) || host.eq_ignore_ascii_case(trimmed)
}

#[derive(Clone, Copy, Debug)]
struct ViewportState {
    size: (i32, i32),
    device_pixel_ratio: f64,
}

type PermissionPromptsObserver = Box<dyn Fn(Vec<PendingPermissionPrompt>) + Send + Sync>;
type DictationTextSink = Box<dyn Fn(u64, String) + Send + Sync>;

/// Bridges the Hub IPC connection to [`StubBackend`]: forwards core tab/navigation commands to the Hub and translates
/// Hub view events into core tab updates.
pub struct HubTabAdapter {
    core: Arc<StubBackend>,
    viewport: Mutex<ViewportState>,
    capabilities: Mutex<HashMap<u64, ViewCapabilities>>,
    view_media: Mutex<HashMap<u64, ViewMediaState>>,
    view_to_tab: Mutex<HashMap<u64, TabId>>,
    discarded_tabs: Mutex<HashMap<TabId, (Option<u64>, String)>>,
    auxiliary_views: Mutex<HashSet<u64>>,
    dictation_views: Mutex<HashSet<u64>>,
    auxiliary_loading: Mutex<HashMap<u64, bool>>,
    embedder_focus_reported: Mutex<HashSet<u64>>,
    next_request_id: AtomicU64,
    /// Automation World requests sent without the runtime, kept until answered in case the page has none yet.
    automation_requests: Mutex<HashMap<u64, (u64, AutomationRequest)>>,
    /// Synchronous callers (e.g. `AgentAdapter` tool invocations) waiting for a specific `request_id` reply.
    sync_automation_waiters: Mutex<HashMap<u64, std::sync::mpsc::Sender<AutomationResponse>>>,
    /// Auxiliary views hosting sandboxed agent `ui_show` HTML pages, mapped to `(conversation_id, page_id)`.
    agent_ui_views: Mutex<HashMap<u64, (u64, String)>>,
    /// Active permission prompts requested by Hub views (`ViewRequestPermission`).
    pending_permission_prompts: Mutex<Vec<PendingPermissionPrompt>>,
    /// Screenshot tool captures: request id -> RGBA, or `None` when the Hub could not take it.
    screenshot_results: Mutex<HashMap<u64, Option<ScreenshotPixels>>>,
    /// The screenshot tool's latest hover box: `(request number, box in viewport CSS pixels)`.
    element_box: Arc<Mutex<(u64, Option<[f32; 4]>)>>,
    /// Reactive UI observer notified whenever `pending_permission_prompts` changes.
    permission_prompts_observer: Mutex<Option<PermissionPromptsObserver>>,
    /// Sink receiving unsolicited `AutomationResponse::DictationText` pushes from hidden dictation views.
    dictation_text_sink: Mutex<Option<DictationTextSink>>,
    pointer_worker: Mutex<Option<std::sync::mpsc::Sender<QueuedPointerAction>>>,
}

impl HubTabAdapter {
    pub fn new(core: Arc<StubBackend>, device_pixel_ratio: f64) -> Self {
        // Seed the browser core with the search engine Ladybird's settings configured so result providers and
        // address_bar.submit use the user's real default engine.
        let engine = SearchEngine::from_url(&startup().settings.search_url);
        core.set_search_engine(engine);
        Self {
            core,
            viewport: Mutex::new(ViewportState {
                size: (0, 0),
                device_pixel_ratio,
            }),
            capabilities: Mutex::new(HashMap::new()),
            view_media: Mutex::new(HashMap::new()),
            view_to_tab: Mutex::new(HashMap::new()),
            discarded_tabs: Mutex::new(HashMap::new()),
            auxiliary_views: Mutex::new(HashSet::new()),
            dictation_views: Mutex::new(HashSet::new()),
            auxiliary_loading: Mutex::new(HashMap::new()),
            embedder_focus_reported: Mutex::new(HashSet::new()),
            next_request_id: AtomicU64::new(1),
            automation_requests: Mutex::new(HashMap::new()),
            sync_automation_waiters: Mutex::new(HashMap::new()),
            agent_ui_views: Mutex::new(HashMap::new()),
            pending_permission_prompts: Mutex::new(Vec::new()),
            screenshot_results: Mutex::new(HashMap::new()),
            element_box: Arc::new(Mutex::new((0, None))),
            permission_prompts_observer: Mutex::new(None),
            dictation_text_sink: Mutex::new(None),
            pointer_worker: Mutex::new(None),
        }
    }

    pub fn tab_id_for_view(&self, view_id: u64) -> TabId {
        self.view_to_tab
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(&view_id)
            .copied()
            .unwrap_or(TabId(view_id))
    }

    pub fn session_history_items(&self, tab_id: TabId, direction: i32) -> Vec<(i32, String)> {
        let Ok(view_id) = self.view_id_for_tab(tab_id, "navigation.history_items") else {
            return Vec::new();
        };
        hub::connection()
            .send_sync(server::ViewSessionHistoryTraversalItems { view_id, direction })
            .map(|reply| {
                reply
                    .items
                    .into_iter()
                    .map(|item| (item.step, item.url.as_str().to_string()))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn view_capabilities(&self, view_id: u64) -> ViewCapabilities {
        self.capabilities
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(&view_id)
            .copied()
            .unwrap_or(ViewCapabilities {
                can_view_source: true,
                can_report_website_issue: false,
                zoom_level: 1.0,
            })
    }

    pub fn search_engine_name(&self) -> Option<String> {
        let name = self.core.model().search_engine.name;
        if name.is_empty() { None } else { Some(name) }
    }

    fn record_capabilities(&self, view_id: u64, state: &Hub_ViewState) {
        let caps = ViewCapabilities {
            can_view_source: state.can_view_source,
            can_report_website_issue: state.can_report_website_issue,
            zoom_level: if state.zoom_level > 0.0 {
                state.zoom_level as f32
            } else {
                1.0
            },
        };
        self.capabilities
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(view_id, caps);
        let mic_blocked = state.site_permission_rows.iter().any(|row| {
            row.name == Web_Permissions_PermissionName::Microphone
                && row.decision == Some(WebView_PermissionDecision::Block)
        });
        let media_url = {
            let u = state.url.as_str();
            if !u.is_empty() {
                u.to_string()
            } else {
                state.displayed_url.as_str().to_string()
            }
        };
        {
            let mut media = self.view_media.lock().unwrap_or_else(|error| error.into_inner());
            let entry = media.entry(view_id).or_default();
            if !media_url.is_empty() {
                entry.url = media_url.clone();
            }
            entry.is_loading = state.is_loading;
            entry.is_capturing_audio = state.is_capturing_audio;
            entry.uses_microphone_indicator = state.uses_microphone_indicator_visible;
            entry.microphone_blocked = mic_blocked;
            entry.permission_origin = state.permission_origin.clone();
            if !state.crash_overlay_active {
                entry.crashed = false;
            }
        }
        // The engine's permission manager keeps location, microphone and notification decisions; mirror them so the
        // site panel lists what the user answered in a prompt, and the microphone while the page captures from it.
        if self.has_view(view_id) && !media_url.is_empty() {
            use zendia_browser_core::site_info::{PermissionState, SitePermissionKind};
            let rows: Vec<(SitePermissionKind, Option<PermissionState>)> = [
                (
                    Web_Permissions_PermissionName::Geolocation,
                    SitePermissionKind::Location,
                ),
                (
                    Web_Permissions_PermissionName::Microphone,
                    SitePermissionKind::Microphone,
                ),
                (
                    Web_Permissions_PermissionName::Notifications,
                    SitePermissionKind::Notifications,
                ),
            ]
            .into_iter()
            .map(|(name, kind)| {
                let decision = state
                    .site_permission_rows
                    .iter()
                    .find(|row| row.name == name)
                    .and_then(|row| match row.decision {
                        Some(WebView_PermissionDecision::Allow) => Some(PermissionState::Allow),
                        Some(WebView_PermissionDecision::AllowOnce) if row.one_time_grant_is_live => {
                            Some(PermissionState::Allow)
                        }
                        Some(WebView_PermissionDecision::Block) => Some(PermissionState::Block),
                        _ => None,
                    });
                (kind, decision)
            })
            .collect();
            self.core.feed_engine_site_permissions(&media_url, &rows);
            self.core
                .feed_tab_microphone_in_use(self.tab_id_for_view(view_id), state.is_capturing_audio);
        }
        self.core
            .feed_zoom_level_for_tab(self.tab_id_for_view(view_id), caps.zoom_level);
    }

    pub fn has_view(&self, view_id: u64) -> bool {
        self.core.model().tab_by_view_id(view_id).is_some()
            || self
                .auxiliary_views
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .contains(&view_id)
    }

    /// Takes an Automation World reply from the Hub's embedder channel. A document that has no runtime yet gets the
    /// request again with it; replies for synchronous waiters go straight to the waiter; any other answer goes to core.
    pub fn on_embedder_reply(&self, view_id: u64, request_id: u64, result_json: &str) {
        let request = self
            .automation_requests
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&request_id);
        let waiter = self
            .sync_automation_waiters
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&request_id);
        let response = match zendia_automation::parse_response(result_json) {
            Ok(response) => response,
            Err(error) => {
                eprintln!("zendia: unreadable automation reply: {error}");
                return;
            }
        };
        if response == AutomationResponse::NeedRuntime {
            if let Some((view_id, request)) = request {
                self.post_automation_with_waiter(view_id, request, true, waiter);
            }
            return;
        }
        if let Some(tx) = waiter {
            let _ = tx.send(response);
            return;
        }
        if let AutomationResponse::DictationText { text } = response {
            if let Some(sink) = self
                .dictation_text_sink
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .as_ref()
            {
                sink(view_id, text);
            }
            return;
        }
        if matches!(response, AutomationResponse::EditableFocus { .. }) {
            self.embedder_focus_reported
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .insert(view_id);
        }
        self.core
            .feed_automation_response(self.tab_id_for_view(view_id), response);
    }

    /// Resets per-document state when `view_id` begins loading a new document (`MD-02`, `MD-03`).
    pub fn on_load_start(&self, view_id: u64) {
        self.embedder_focus_reported
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        self.core.feed_tab_load_started(self.tab_id_for_view(view_id));
        self.core.on_tab_navigated(self.tab_id_for_view(view_id), None);
    }

    /// Eagerly installs the Automation World runtime once `view_id` finishes loading so focus, scroll, resize, and
    /// copy listeners are active before the first vim command (`INS-02`, `JMP-04`, `SL-02`, `YNK-02`), and installs
    /// the `window.zendia` bridge on sandboxed agent `ui_show` auxiliary views.
    pub fn on_load_finish(&self, view_id: u64) {
        self.core.feed_tab_load_finished(self.tab_id_for_view(view_id));
        if let Some((conversation_id, page_id)) = self
            .agent_ui_views
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(&view_id)
            .cloned()
        {
            self.post_automation(
                view_id,
                AutomationRequest::InstallAgentUiBridge {
                    conversation_id,
                    page_id,
                },
                true,
            );
            return;
        }
        if self
            .dictation_views
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .contains(&view_id)
        {
            // Hidden dictation views run only dictation probes/actions, never vim or CAPTCHA page watchers.
            return;
        }
        if self.has_view(view_id) {
            self.post_automation(view_id, AutomationRequest::Init { watch_mutations: false }, true);
            self.post_automation(view_id, self.glance_config(), true);
            self.post_automation(view_id, self.download_keys_config(), true);
            // The site panel shows its reader button only on pages that can be read in reader view.
            self.post_automation(view_id, AutomationRequest::ReaderableCheck, true);
        }
    }

    /// The key a page's links open in Glance with, or none while Glance is off.
    fn glance_config(&self) -> AutomationRequest {
        let settings = self.core.model().settings;
        AutomationRequest::GlanceConfig {
            trigger: settings
                .glance_enabled
                .then(|| settings.glance_trigger.as_str().to_string()),
        }
    }

    /// The keys that send a clicked link to Zendia's download engine, or leave it to the browser.
    fn download_keys_config(&self) -> AutomationRequest {
        let capture = self.core.model().download_prefs.capture;
        AutomationRequest::DownloadKeysConfig {
            force: capture.force_key.page_name().map(str::to_string),
            skip: capture.skip_key.page_name().map(str::to_string),
        }
    }

    /// Tells every tab's page the download capture keys, after the capture settings changed.
    pub fn push_download_keys_config(&self) {
        let request = self.download_keys_config();
        let views: Vec<u64> = self.core.model().tabs.iter().filter_map(|tab| tab.view_id).collect();
        for view_id in views {
            self.post_automation(view_id, request.clone(), true);
        }
    }

    /// Tells every tab's page the Glance key, after the Glance settings changed.
    pub fn push_glance_config(&self) {
        let request = self.glance_config();
        let views: Vec<u64> = self.core.model().tabs.iter().filter_map(|tab| tab.view_id).collect();
        for view_id in views {
            self.post_automation(view_id, request.clone(), true);
        }
    }

    /// Evaluates `request` in an arbitrary Hub `view_id`'s Automation World (including auxiliary/dictation views) and
    /// blocks the calling worker thread until a reply arrives or `timeout` elapses.
    pub fn eval_automation_view_sync(
        &self,
        view_id: u64,
        request: AutomationRequest,
        timeout: std::time::Duration,
    ) -> Result<AutomationResponse, String> {
        if !self.has_view(view_id) {
            return Err("view does not exist".to_string());
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let request_id = self
            .post_automation_with_waiter(view_id, request, false, Some(tx))
            .ok_or_else(|| "failed to build automation script".to_string())?;
        match rx.recv_timeout(timeout) {
            Ok(resp) => Ok(resp),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                self.sync_automation_waiters
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .remove(&request_id);
                Err("no answer".to_string())
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Err("page automation channel closed".to_string()),
        }
    }

    /// Installs a sink for unsolicited `AutomationResponse::DictationText` pushes from hidden dictation views.
    pub fn set_dictation_text_sink(&self, sink: impl Fn(u64, String) + Send + Sync + 'static) {
        *self
            .dictation_text_sink
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(Box::new(sink));
    }

    /// Asks the Hub for `view_id`'s visible area or whole page as a bitmap; [`Self::take_screenshot_result`] gives it.
    pub fn request_screenshot(&self, view_id: u64, full_page: bool) -> u64 {
        static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);
        let request_id = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
        hub::connection().post_or_log(server::ZendiaTakeScreenshot {
            view_id,
            request_id,
            screenshot_type: if full_page {
                WebView_ViewImplementation_ScreenshotType::Full
            } else {
                WebView_ViewImplementation_ScreenshotType::Visible
            },
        });
        request_id
    }

    pub fn on_screenshot_taken(&self, request_id: u64, rgba: Option<(u32, u32, Vec<u8>)>) {
        self.screenshot_results
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(request_id, rgba);
    }

    /// `None` while the capture is on its way; `Some(None)` when it failed.
    pub fn take_screenshot_result(&self, request_id: u64) -> Option<Option<(u32, u32, Vec<u8>)>> {
        self.screenshot_results
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&request_id)
    }

    /// Asks `tab_id`'s page for the element box under `(x, y)` on a worker thread; [`Self::element_box`] has the
    /// newest answer.
    pub fn request_element_box(self: &Arc<Self>, tab_id: TabId, x: f32, y: f32) -> u64 {
        let slot = Arc::clone(&self.element_box);
        let number = {
            let mut guard = slot.lock().unwrap_or_else(|error| error.into_inner());
            guard.0 += 1;
            guard.0
        };
        let adapter = Arc::clone(self);
        std::thread::spawn(move || {
            let answer = adapter.eval_automation_sync(
                tab_id,
                AutomationRequest::ElementBoxAt { x, y },
                std::time::Duration::from_millis(400),
            );
            let rect = match answer {
                Ok(AutomationResponse::ElementBox { x, y, width, height }) if width > 0.0 && height > 0.0 => {
                    Some([x, y, width, height])
                }
                _ => None,
            };
            let mut guard = slot.lock().unwrap_or_else(|error| error.into_inner());
            // Only the newest question's answer counts.
            if guard.0 == number {
                *guard = (number, rect);
            }
        });
        number
    }

    pub fn element_box(&self) -> Option<[f32; 4]> {
        self.element_box.lock().unwrap_or_else(|error| error.into_inner()).1
    }

    /// Mirrors the engine's site settings (Tracking Protection exceptions, autoplay rules) from the Hub's settings
    /// JSON, at startup and whenever the Hub reports a change.
    pub fn on_settings_json(&self, json: &[u8]) {
        let settings = crate::settings::Settings::from_json(json);
        self.core
            .feed_engine_site_settings(settings.content_blocker_disabled_sites, settings.autoplay_site_filters);
    }

    fn post_settings_change(&self, changes: serde_json::Value) {
        static NEXT_CHANGE_ID: AtomicU64 = AtomicU64::new(1);
        hub::connection().post_or_log(server::UpdateSettings {
            change_id: NEXT_CHANGE_ID.fetch_add(1, Ordering::Relaxed),
            changes_json: libipc_rust::wire::ByteString(changes.to_string().into_bytes()),
        });
    }

    /// Installs a UI observer notified whenever pending Hub permission prompts change.
    pub fn set_permission_prompts_observer(
        &self,
        observer: impl Fn(Vec<PendingPermissionPrompt>) + Send + Sync + 'static,
    ) {
        let snapshot = self
            .pending_permission_prompts
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        *self
            .permission_prompts_observer
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(Box::new(observer));
        self.notify_permission_prompts_with(snapshot);
    }

    fn notify_permission_prompts_with(&self, snapshot: Vec<PendingPermissionPrompt>) {
        if let Some(observer) = self
            .permission_prompts_observer
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_ref()
        {
            observer(snapshot);
        }
    }

    /// Records a `ViewRequestPermission` prompt from Hub and notifies the UI overlay.
    pub fn on_request_permission(&self, view_id: u64, answer_id: u64, request: WebView_PermissionPromptRequest) {
        let snapshot = {
            let mut list = self
                .pending_permission_prompts
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            list.retain(|p| !(p.view_id == view_id && p.answer_id == answer_id));
            list.push(PendingPermissionPrompt {
                view_id,
                answer_id,
                request,
                shown_reported: false,
            });
            list.clone()
        };
        self.notify_permission_prompts_with(snapshot);
    }

    /// Removes a cancelled permission prompt (`ViewCancelPermissionPrompt`) from Hub.
    pub fn on_cancel_permission_prompt(&self, view_id: u64, request: &WebView_PermissionPromptRequest) {
        let snapshot = {
            let mut list = self
                .pending_permission_prompts
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let before = list.len();
            list.retain(|p| {
                !(p.view_id == view_id
                    && p.request.name == request.name
                    && p.request.top_level_origin == request.top_level_origin
                    && p.request.kind == request.kind)
            });
            if list.len() == before {
                return;
            }
            list.clone()
        };
        self.notify_permission_prompts_with(snapshot);
    }

    /// Tells Hub that a pending permission prompt was shown on screen (`ViewDidShowPermissionPrompt`).
    pub fn mark_permission_prompt_shown(&self, view_id: u64, answer_id: u64) {
        let req = {
            let mut list = self
                .pending_permission_prompts
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let Some(entry) = list
                .iter_mut()
                .find(|p| p.view_id == view_id && p.answer_id == answer_id)
            else {
                return;
            };
            if entry.shown_reported {
                return;
            }
            entry.shown_reported = true;
            entry.request.clone()
        };
        hub::connection().post_or_log(server::ViewDidShowPermissionPrompt { view_id, request: req });
    }

    /// Returns whether `view_id` is a hidden speech-to-text dictation view.
    pub fn is_dictation_view(&self, view_id: u64) -> bool {
        self.dictation_views
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .contains(&view_id)
    }

    /// Returns whether `view_id` is a non-tab auxiliary view (WebChat panel, dictation, or extension popup).
    pub fn is_auxiliary_view(&self, view_id: u64) -> bool {
        self.auxiliary_views
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .contains(&view_id)
    }

    /// Sends the user's permission prompt answer to Hub (`ViewAnswerPermissionRequest`) and removes the prompt.
    pub fn answer_permission_prompt(&self, view_id: u64, answer_id: u64, outcome: Web_Permissions_PromptOutcome) {
        let snapshot = {
            let mut list = self
                .pending_permission_prompts
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let before = list.len();
            list.retain(|p| !(p.view_id == view_id && p.answer_id == answer_id));
            if list.len() == before {
                return;
            }
            list.clone()
        };
        // Keep hidden dictation views visible and focused when microphone access is granted so `getUserMedia()`
        // passes Ladybird's `is_in_view() && document.has_focus()` check immediately after the prompt settles.
        if self.is_dictation_view(view_id)
            && matches!(
                outcome,
                Web_Permissions_PromptOutcome::AllowAlways | Web_Permissions_PromptOutcome::AllowOnce
            )
        {
            self.set_dictation_view_active(view_id, true);
        }
        hub::connection().post_or_log(server::ViewAnswerPermissionRequest {
            view_id,
            answer_id,
            outcome,
        });
        self.notify_permission_prompts_with(snapshot);
    }

    /// Dismisses/cancels any pending permission prompts belonging to `view_id`.
    pub fn dismiss_permission_prompts_for_view(&self, view_id: u64) {
        let (removed, snapshot) = {
            let mut list = self
                .pending_permission_prompts
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let mut removed = Vec::new();
            list.retain(|p| {
                if p.view_id == view_id {
                    removed.push(p.answer_id);
                    false
                } else {
                    true
                }
            });
            if removed.is_empty() {
                return;
            }
            (removed, list.clone())
        };
        for answer_id in removed {
            hub::connection().post_or_log(server::ViewAnswerPermissionRequest {
                view_id,
                answer_id,
                outcome: Web_Permissions_PromptOutcome::Cancelled,
            });
        }
        self.notify_permission_prompts_with(snapshot);
    }

    /// Returns whether `view_id` currently has a pending microphone permission prompt waiting on the user.
    pub fn has_microphone_prompt_for_view(&self, view_id: u64) -> bool {
        self.pending_permission_prompts
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
            .any(|p| p.view_id == view_id && p.request.name == Web_Permissions_PermissionName::Microphone)
    }

    /// Updates cached tab indicator state when Hub sends `ViewTabIndicatorChange`.
    pub fn on_tab_indicator_change(&self, view_id: u64, indicator: WebView_TabIndicator, visible: bool) {
        if indicator == WebView_TabIndicator::UsingMicrophone {
            let mut media = self.view_media.lock().unwrap_or_else(|error| error.into_inner());
            media.entry(view_id).or_default().uses_microphone_indicator = visible;
        }
    }

    /// Marks `view_id` as crashed when Hub sends `ViewWebContentCrashed`.
    pub fn on_web_content_crashed(&self, view_id: u64) {
        {
            let mut media = self.view_media.lock().unwrap_or_else(|error| error.into_inner());
            let entry = media.entry(view_id).or_default();
            entry.crashed = true;
            entry.is_capturing_audio = false;
            entry.uses_microphone_indicator = false;
        }
        self.core.feed_tab_load_crashed(self.tab_id_for_view(view_id));
    }

    /// Returns a snapshot of cached media/capture/URL state for `view_id`.
    pub fn view_media_state(&self, view_id: u64) -> ViewMediaState {
        self.view_media
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(&view_id)
            .cloned()
            .unwrap_or_default()
    }

    /// Creates a hidden auxiliary Hub view for speech-to-text dictation (`440×620`, matching `.zendia-dictation-browser`).
    pub fn create_dictation_view(&self, url: &str) -> Option<u64> {
        let (_, device_pixel_ratio) = self.viewport();
        let dpr = if device_pixel_ratio > 0.0 {
            device_pixel_ratio
        } else {
            1.0
        };
        let hub = hub::connection();
        let created = match hub.send_sync(server::CreateView {
            request: Hub_NewViewRequest {
                is_private: WebView_IsPrivate::No,
                device_pixel_ratio: dpr,
                maximum_frames_per_second: 60.0,
                display_id: None,
                screen_shows_high_dynamic_range: false,
                system_theme: crate::page_style::system_theme(),
                screen_rects: None,
                owner_view_id: None,
                websites_prefer_dark: false,
                is_tab: false,
            },
        }) {
            Ok(created) => created,
            Err(error) => {
                eprintln!("zendia: Unable to create dictation view for `{url}`: {error}");
                return None;
            }
        };
        let view_id = created.view_id;
        self.auxiliary_views
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(view_id);
        self.dictation_views
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(view_id);
        self.auxiliary_loading
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(view_id, true);
        self.set_up_view(view_id);
        // Set exact 440x620 viewport (about the web chat panel's size) so sites lay out as they do there.
        hub.post_or_log(server::ViewSetViewport {
            view_id,
            size: Web_DevicePixelSize {
                width: (440.0 * dpr).round() as i32,
                height: (620.0 * dpr).round() as i32,
            },
            device_pixel_ratio: dpr,
        });
        // Keep active during initial load so timers/frameworks render the dictation button without background throttling.
        hub.post_or_log(server::ViewSetSystemVisibilityState {
            view_id,
            visibility_state: Web_HTML_VisibilityState::Visible,
        });
        self.record_capabilities(view_id, &created.state);
        load_in_hub(view_id, URL_URL::from_serialization(url.to_string()));
        Some(view_id)
    }

    /// Activates or deactivates a hidden dictation view.
    ///
    /// While active, both `Visible` and `has_system_focus = true` are set so `navigator.mediaDevices.getUserMedia()`
    /// passes Ladybird's `is_in_view() && document.has_focus()` check without stealing Freya's OS window focus.
    pub fn set_dictation_view_active(&self, view_id: u64, active: bool) {
        if !self.has_view(view_id) {
            return;
        }
        let hub = hub::connection();
        hub.post_or_log(server::ViewSetSystemVisibilityState {
            view_id,
            visibility_state: if active {
                Web_HTML_VisibilityState::Visible
            } else {
                Web_HTML_VisibilityState::Hidden
            },
        });
        hub.post_or_log(server::ViewSetHasSystemFocus {
            view_id,
            has_system_focus: active,
        });
    }

    /// Sends a real trusted Hub mouse click (`MouseMove` + `MouseDown` + `MouseUp`) to an auxiliary view at CSS `(x, y)`.
    pub fn click_auxiliary_view_at(&self, view_id: u64, x: f64, y: f64) {
        if !self.has_view(view_id) {
            return;
        }
        let (_, device_pixel_ratio) = self.viewport();
        let dpr = if device_pixel_ratio > 0.0 {
            device_pixel_ratio
        } else {
            1.0
        };
        let zoom = f64::from(self.view_capabilities(view_id).zoom_level.max(0.1));
        let scale = dpr * zoom;
        let position = Web_DevicePixelPoint {
            x: (x * scale).round() as i32,
            y: (y * scale).round() as i32,
        };
        for (r#type, held) in [
            (Web_MouseEvent_Type::MouseMove, false),
            (Web_MouseEvent_Type::MouseDown, true),
            (Web_MouseEvent_Type::MouseUp, false),
        ] {
            hub::connection().post_or_log(server::ViewEnqueueMouseEvent {
                view_id,
                input_id: 0,
                event: click_event(r#type, position.clone(), held, Web_UIEvents_KeyModifier::Mod_None),
            });
        }
    }

    /// Posts an arbitrary [`AutomationRequest`] to `view_id` in the Automation World (`EXT-01`).
    pub fn post_automation_request(&self, view_id: u64, request: AutomationRequest) {
        if self.has_view(view_id) {
            self.post_automation(view_id, request, false);
        }
    }

    /// Evaluates `request` in `tab_id`'s Automation World and blocks the calling worker thread until a reply arrives
    /// or `timeout` elapses. Transparently retries with the runtime injected if the page reports `NeedRuntime`.
    pub fn eval_automation_sync(
        &self,
        tab_id: TabId,
        request: AutomationRequest,
        timeout: std::time::Duration,
    ) -> Result<AutomationResponse, String> {
        let view_id = self
            .view_id_for_tab(tab_id, "agent.automation")
            .map_err(|e| e.to_string())?;
        let (tx, rx) = std::sync::mpsc::channel();
        let request_id = self
            .post_automation_with_waiter(view_id, request, false, Some(tx))
            .ok_or_else(|| "failed to build automation script".to_string())?;
        match rx.recv_timeout(timeout) {
            Ok(resp) => Ok(resp),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                self.sync_automation_waiters
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .remove(&request_id);
                Err("page automation timed out".to_string())
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Err("page automation channel closed".to_string()),
        }
    }

    /// Keeps a background tab's Hub view visible while an AI agent is actively driving it, and restores `Hidden`
    /// when done if the tab is not currently active.
    pub fn set_tab_keep_awake(&self, tab_id: TabId, awake: bool) {
        let Ok(view_id) = self.view_id_for_tab(tab_id, "agent.keep_awake") else {
            return;
        };
        if awake {
            hub::connection().post_or_log(server::ViewSetSystemVisibilityState {
                view_id,
                visibility_state: Web_HTML_VisibilityState::Visible,
            });
        } else if self.core.model().active_tab != Some(tab_id) {
            hub::connection().post_or_log(server::ViewSetSystemVisibilityState {
                view_id,
                visibility_state: Web_HTML_VisibilityState::Hidden,
            });
        }
    }

    /// Sends a real trusted Hub key press (`KeyDown` + `KeyUp`) to `tab_id`'s WebContent view so user-activation-gated
    /// APIs (such as `HTMLMediaElement::play()` via YouTube's `k`/`Space` shortcuts) succeed.
    pub fn send_trusted_key(
        &self,
        tab_id: TabId,
        key_name: &str,
        shift: bool,
        ctrl: bool,
        alt: bool,
        meta: bool,
    ) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "agent.press")?;
        let mut modifiers = Web_UIEvents_KeyModifier::Mod_None;
        if shift {
            modifiers = modifiers | Web_UIEvents_KeyModifier::Mod_Shift;
        }
        if ctrl {
            modifiers = modifiers | Web_UIEvents_KeyModifier::Mod_Ctrl;
        }
        if alt {
            modifiers = modifiers | Web_UIEvents_KeyModifier::Mod_Alt;
        }
        if meta {
            modifiers = modifiers | Web_UIEvents_KeyModifier::Mod_Super;
        }
        let (key, code_point, should_insert_text) = match key_name {
            "Enter" => (Web_UIEvents_KeyCode::Key_Return, 0x0d_u32, false),
            "Escape" => (Web_UIEvents_KeyCode::Key_Escape, 0x1b, false),
            "Tab" => (Web_UIEvents_KeyCode::Key_Tab, 0x09, false),
            "Backspace" => (Web_UIEvents_KeyCode::Key_Backspace, 0x08, false),
            "Delete" => (Web_UIEvents_KeyCode::Key_Delete, 0x7f, false),
            " " | "Space" => (Web_UIEvents_KeyCode::Key_Space, 0x20, !ctrl && !alt && !meta),
            "ArrowUp" => (Web_UIEvents_KeyCode::Key_Up, 0, false),
            "ArrowDown" => (Web_UIEvents_KeyCode::Key_Down, 0, false),
            "ArrowLeft" => (Web_UIEvents_KeyCode::Key_Left, 0, false),
            "ArrowRight" => (Web_UIEvents_KeyCode::Key_Right, 0, false),
            "Home" => (Web_UIEvents_KeyCode::Key_Home, 0, false),
            "End" => (Web_UIEvents_KeyCode::Key_End, 0, false),
            "PageUp" => (Web_UIEvents_KeyCode::Key_PageUp, 0, false),
            "PageDown" => (Web_UIEvents_KeyCode::Key_PageDown, 0, false),
            "F1" => (Web_UIEvents_KeyCode::Key_F1, 0, false),
            "F2" => (Web_UIEvents_KeyCode::Key_F2, 0, false),
            "F3" => (Web_UIEvents_KeyCode::Key_F3, 0, false),
            "F4" => (Web_UIEvents_KeyCode::Key_F4, 0, false),
            "F5" => (Web_UIEvents_KeyCode::Key_F5, 0, false),
            "F6" => (Web_UIEvents_KeyCode::Key_F6, 0, false),
            "F7" => (Web_UIEvents_KeyCode::Key_F7, 0, false),
            "F8" => (Web_UIEvents_KeyCode::Key_F8, 0, false),
            "F9" => (Web_UIEvents_KeyCode::Key_F9, 0, false),
            "F10" => (Web_UIEvents_KeyCode::Key_F10, 0, false),
            "F11" => (Web_UIEvents_KeyCode::Key_F11, 0, false),
            "F12" => (Web_UIEvents_KeyCode::Key_F12, 0, false),
            single => {
                let mut chars = single.chars();
                let ch = chars.next().unwrap_or(' ');
                let key_code = match ch.to_ascii_uppercase() {
                    'A' => Web_UIEvents_KeyCode::Key_A,
                    'B' => Web_UIEvents_KeyCode::Key_B,
                    'C' => Web_UIEvents_KeyCode::Key_C,
                    'D' => Web_UIEvents_KeyCode::Key_D,
                    'E' => Web_UIEvents_KeyCode::Key_E,
                    'F' => Web_UIEvents_KeyCode::Key_F,
                    'G' => Web_UIEvents_KeyCode::Key_G,
                    'H' => Web_UIEvents_KeyCode::Key_H,
                    'I' => Web_UIEvents_KeyCode::Key_I,
                    'J' => Web_UIEvents_KeyCode::Key_J,
                    'K' => Web_UIEvents_KeyCode::Key_K,
                    'L' => Web_UIEvents_KeyCode::Key_L,
                    'M' => Web_UIEvents_KeyCode::Key_M,
                    'N' => Web_UIEvents_KeyCode::Key_N,
                    'O' => Web_UIEvents_KeyCode::Key_O,
                    'P' => Web_UIEvents_KeyCode::Key_P,
                    'Q' => Web_UIEvents_KeyCode::Key_Q,
                    'R' => Web_UIEvents_KeyCode::Key_R,
                    'S' => Web_UIEvents_KeyCode::Key_S,
                    'T' => Web_UIEvents_KeyCode::Key_T,
                    'U' => Web_UIEvents_KeyCode::Key_U,
                    'V' => Web_UIEvents_KeyCode::Key_V,
                    'W' => Web_UIEvents_KeyCode::Key_W,
                    'X' => Web_UIEvents_KeyCode::Key_X,
                    'Y' => Web_UIEvents_KeyCode::Key_Y,
                    'Z' => Web_UIEvents_KeyCode::Key_Z,
                    '0' => Web_UIEvents_KeyCode::Key_0,
                    '1' => Web_UIEvents_KeyCode::Key_1,
                    '2' => Web_UIEvents_KeyCode::Key_2,
                    '3' => Web_UIEvents_KeyCode::Key_3,
                    '4' => Web_UIEvents_KeyCode::Key_4,
                    '5' => Web_UIEvents_KeyCode::Key_5,
                    '6' => Web_UIEvents_KeyCode::Key_6,
                    '7' => Web_UIEvents_KeyCode::Key_7,
                    '8' => Web_UIEvents_KeyCode::Key_8,
                    '9' => Web_UIEvents_KeyCode::Key_9,
                    '/' => Web_UIEvents_KeyCode::Key_Slash,
                    '.' => Web_UIEvents_KeyCode::Key_Period,
                    ',' => Web_UIEvents_KeyCode::Key_Comma,
                    '-' => Web_UIEvents_KeyCode::Key_Minus,
                    '=' => Web_UIEvents_KeyCode::Key_Equal,
                    _ => Web_UIEvents_KeyCode::Key_Invalid,
                };
                (key_code, ch as u32, !ctrl && !alt && !meta)
            }
        };
        for r#type in [Web_KeyEvent_Type::KeyDown, Web_KeyEvent_Type::KeyUp] {
            hub::connection().post_or_log(server::ViewEnqueueKeyEvent {
                view_id,
                input_id: 0,
                event: Web_KeyEvent {
                    r#type,
                    key,
                    modifiers,
                    code_point,
                    repeat: false,
                    should_insert_text: should_insert_text && r#type == Web_KeyEvent_Type::KeyDown,
                    async_scroll_performed_default_action: false,
                    user_input_scroll_count_with_nothing_to_scroll: None,
                    id: 0,
                    native_editing_binding_resolved: false,
                    editing_commands: Vec::new(),
                },
            });
        }
        Ok(())
    }

    /// Creates an auxiliary Hub view for a sandboxed agent `ui_show` HTML page, registering `(conversation_id, page_id)`
    /// so the `window.zendia` bridge and auto-height observer are installed when the document finishes loading.
    pub fn create_agent_ui_view(&self, url: &str, conversation_id: u64, page_id: String) -> Option<u64> {
        let view_id = self.create_auxiliary_view(url)?;
        self.agent_ui_views
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(view_id, (conversation_id, page_id));
        Some(view_id)
    }

    /// Updates `(conversation_id, page_id)` metadata for an existing agent `ui_show` auxiliary view before reloading.
    pub fn update_agent_ui_view_meta(&self, view_id: u64, conversation_id: u64, page_id: String) {
        let mut guard = self.agent_ui_views.lock().unwrap_or_else(|error| error.into_inner());
        if guard.contains_key(&view_id) {
            guard.insert(view_id, (conversation_id, page_id));
        }
    }

    /// The page counted find in page's matches, or moved to one.
    pub fn on_find_in_page(&self, view_id: u64, current: usize, total: Option<usize>) {
        self.core
            .feed_find_result(self.tab_id_for_view(view_id), current, total);
    }

    fn post_automation(&self, view_id: u64, request: AutomationRequest, with_runtime: bool) {
        let _ = self.post_automation_with_waiter(view_id, request, with_runtime, None);
    }

    fn post_automation_with_waiter(
        &self,
        view_id: u64,
        request: AutomationRequest,
        with_runtime: bool,
        waiter: Option<std::sync::mpsc::Sender<AutomationResponse>>,
    ) -> Option<u64> {
        let script = match zendia_automation::build_eval_script(&request, with_runtime) {
            Ok(script) => script,
            Err(error) => {
                eprintln!("zendia: failed to build automation script: {error}");
                return None;
            }
        };
        let request_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        if let Some(tx) = waiter {
            self.sync_automation_waiters
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .insert(request_id, tx);
        }
        if !with_runtime {
            self.automation_requests
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .insert(request_id, (view_id, request));
        }
        hub::connection().post_or_log(server::ViewEmbedderMessage {
            view_id,
            request_id,
            world: libipc_rust::wire::Utf8String::from(zendia_automation::AUTOMATION_WORLD_NAME),
            script: libipc_rust::wire::Utf8String::from(script),
        });
        Some(request_id)
    }

    /// Creates a persistent non-tab Hub view (used by Web chat sites) and navigates it to `url`.
    ///
    /// Auxiliary views share the browser's cookies like any tab without appearing in the tab sidebar.
    pub fn create_auxiliary_view(&self, url: &str) -> Option<u64> {
        let (_, device_pixel_ratio) = self.viewport();
        let hub = hub::connection();
        let created = match hub.send_sync(server::CreateView {
            request: Hub_NewViewRequest {
                is_private: WebView_IsPrivate::No,
                device_pixel_ratio,
                maximum_frames_per_second: 60.0,
                display_id: None,
                screen_shows_high_dynamic_range: false,
                system_theme: crate::page_style::system_theme(),
                screen_rects: None,
                owner_view_id: None,
                websites_prefer_dark: false,
                is_tab: false,
            },
        }) {
            Ok(created) => created,
            Err(error) => {
                eprintln!("zendia: Unable to create web chat view for `{url}`: {error}");
                return None;
            }
        };

        let view_id = created.view_id;
        self.auxiliary_views
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(view_id);
        self.auxiliary_loading
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(view_id, true);
        self.set_up_view(view_id);
        self.record_capabilities(view_id, &created.state);
        let _ = self.core.invoke(Command::Vim(VimCommand::RegisterAuxiliaryPage {
            tab_id: TabId(view_id),
            registered: true,
        }));
        load_in_hub(view_id, URL_URL::from_serialization(url.to_string()));
        Some(view_id)
    }

    /// Creates an auxiliary Hub view for a WebExtension HTML popup, invokes `before_load(view_id)` so
    /// `ExtensionServer` can mark the view as a popup before WebContent initializes its extension context, and then
    /// navigates it to `url`.
    pub fn create_extension_popup_view(&self, url: &str, before_load: impl FnOnce(u64)) -> Option<u64> {
        let (_, device_pixel_ratio) = self.viewport();
        let hub = hub::connection();
        let created = match hub.send_sync(server::CreateView {
            request: Hub_NewViewRequest {
                is_private: WebView_IsPrivate::No,
                device_pixel_ratio,
                maximum_frames_per_second: 60.0,
                display_id: None,
                screen_shows_high_dynamic_range: false,
                system_theme: Core_AnonymousBuffer::default(),
                screen_rects: None,
                owner_view_id: None,
                websites_prefer_dark: false,
                is_tab: false,
            },
        }) {
            Ok(created) => created,
            Err(error) => {
                eprintln!("zendia: Unable to create extension popup view for `{url}`: {error}");
                return None;
            }
        };

        let view_id = created.view_id;
        self.auxiliary_views
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(view_id);
        self.auxiliary_loading
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(view_id, true);
        self.set_up_view(view_id);
        self.record_capabilities(view_id, &created.state);
        let _ = self.core.invoke(Command::Vim(VimCommand::RegisterAuxiliaryPage {
            tab_id: TabId(view_id),
            registered: true,
        }));
        before_load(view_id);
        load_in_hub(view_id, URL_URL::from_serialization(url.to_string()));
        Some(view_id)
    }

    /// Destroys an auxiliary Hub view (such as a closed WebExtension popup).
    pub fn destroy_auxiliary_view(&self, view_id: u64) {
        self.auxiliary_views
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        self.dictation_views
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        self.auxiliary_loading
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        self.view_media
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        self.dismiss_permission_prompts_for_view(view_id);
        self.agent_ui_views
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        self.embedder_focus_reported
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        self.capabilities
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        let _ = self.core.invoke(Command::Vim(VimCommand::RegisterAuxiliaryPage {
            tab_id: TabId(view_id),
            registered: false,
        }));
        hub::connection().post_or_log(server::DestroyView { view_id });
    }

    /// Reloads an auxiliary Hub view (e.g. an active Web chat site).
    pub fn reload_auxiliary_view(&self, view_id: u64) {
        if !self.has_view(view_id) {
            return;
        }
        self.auxiliary_loading
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(view_id, true);
        hub::connection().post_or_log(server::ViewReload {
            view_id,
            bypass_cache: WebView_BypassCache::No,
        });
    }

    /// Navigates an auxiliary Hub view to `url` (e.g. starting a new chat at the site's home URL).
    pub fn navigate_auxiliary_view(&self, view_id: u64, url: &str) {
        if !self.has_view(view_id) {
            return;
        }
        self.auxiliary_loading
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(view_id, true);
        load_in_hub(view_id, URL_URL::from_serialization(url.to_string()));
    }

    /// Records loading state changes for auxiliary views so the web chat progress bar settles on load finish.
    pub fn note_auxiliary_loading(&self, view_id: u64, is_loading: bool) {
        let is_aux = self
            .auxiliary_views
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .contains(&view_id);
        if is_aux {
            self.auxiliary_loading
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .insert(view_id, is_loading);
        }
    }

    /// Returns whether an auxiliary Hub view is currently loading.
    pub fn is_auxiliary_loading(&self, view_id: u64) -> bool {
        self.auxiliary_loading
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(&view_id)
            .copied()
            .unwrap_or(false)
    }

    pub fn viewport(&self) -> ((i32, i32), f64) {
        let vp = *self.viewport.lock().unwrap_or_else(|error| error.into_inner());
        (vp.size, vp.device_pixel_ratio)
    }

    /// Records the default page stage dimensions used when creating new Hub views before their [`PageSurface`]
    /// measures its own layout rect. Never broadcasts `ViewSetViewport` to existing views; each mounted surface
    /// manages its own viewport independently.
    pub fn set_default_viewport(&self, size: (i32, i32), device_pixel_ratio: f64) -> bool {
        let mut vp = self.viewport.lock().unwrap_or_else(|error| error.into_inner());
        if vp.size == size && vp.device_pixel_ratio == device_pixel_ratio {
            return false;
        }
        vp.size = size;
        vp.device_pixel_ratio = device_pixel_ratio;
        true
    }

    /// Opens the initial tabs passed from the Hub at startup and notifies the Hub that the UI started.
    pub fn open_initial_tabs(&self) {
        let urls = startup().initial_urls.clone();
        if urls.is_empty() {
            let _ = self.open_url_tab(None, None, true);
        }
        for url in urls {
            let _ = self.open_url_tab(Some(url), None, true);
        }
        // Only downloads were asked for: the window still gets a tab.
        if self.core.model().tabs.is_empty() {
            let _ = self.open_url_tab(None, None, true);
        }
        hub::connection().post_or_log(server::UiDidStart);
    }

    fn set_up_view(&self, view_id: u64) {
        let (viewport, device_pixel_ratio) = self.viewport();
        let hub = hub::connection();
        hub.post_or_log(server::ViewSetPresentsFromCpuMemory {
            view_id,
            presents_from_cpu_memory: true,
        });
        hub.post_or_log(server::ViewSetHostsRemoteLayer {
            view_id,
            hosts_remote_layer: false,
        });
        hub.post_or_log(server::ViewSetUserStyle {
            view_id,
            source: libipc_rust::wire::Utf8String::from(crate::page_style::PAGE_USER_STYLE),
        });
        if viewport.0 > 0 && viewport.1 > 0 {
            hub.post_or_log(server::ViewSetViewport {
                view_id,
                size: Web_DevicePixelSize {
                    width: viewport.0,
                    height: viewport.1,
                },
                device_pixel_ratio,
            });
        }
        hub.post_or_log(server::ViewSetSystemVisibilityState {
            view_id,
            visibility_state: Web_HTML_VisibilityState::Hidden,
        });
        hub.post_or_log(server::ViewSetCurrentTabOfWindow {
            view_id,
            current_tab_of_window: false,
        });
    }

    /// Makes a Hub view the active tab in both the Hub and the browser core.
    ///
    /// Visibility (`ViewSetSystemVisibilityState`) and `ViewSetCurrentTabOfWindow` are managed per mounted
    /// [`PageSurface`], so activating one pane in a split view does not hide sibling panes that remain on screen.
    pub fn activate_view(&self, view_id: u64) {
        self.activate_view_for_tab(view_id, self.tab_id_for_view(view_id));
    }

    fn activate_view_for_tab(&self, view_id: u64, tab_id: TabId) {
        hub::connection().post_or_log(server::ActiveViewChanged { view_id: Some(view_id) });
        self.core.feed_tab_activated(Some(tab_id));
    }

    /// Adopts an existing Hub view into the core's tab list, placed after `after` when given.
    pub fn adopt_view(&self, view_id: u64, state: &Hub_ViewState, after: Option<TabId>, activate_tab: bool) {
        if self.has_view(view_id) {
            return;
        }
        self.view_to_tab
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(view_id, TabId(view_id));
        self.set_up_view(view_id);
        self.record_capabilities(view_id, state);
        let should_activate = activate_tab || self.core.model().active_tab.is_none();
        let tab = Tab {
            id: TabId(view_id),
            view_id: Some(view_id),
            space_id: None,
            folder_id: None,
            split_group_id: None,
            kind: TabKind::Normal,
            title: state.title.to_string_lossy(),
            custom_title: None,
            url: state.displayed_url.as_str().to_string(),
            favicon: None,
            favicon_image: None,
            is_loading: state.is_loading,
            can_navigate_back: state.can_navigate_back,
            can_navigate_forward: state.can_navigate_forward,
            is_audible: false,
            is_muted: false,
            closing: false,
        };
        self.core.feed_tab_opened(tab, after, false);
        if should_activate {
            self.activate_view_for_tab(view_id, TabId(view_id));
        }
    }

    /// Adopts a view a page opened (`target=_blank`, `window.open`). One a pinned tab or an Essential opened stays in
    /// the background until its address shows whether it is another site's page, which opens in Glance instead, as
    /// the old Zendia's `gZenGlanceManager.onTabOpen` did.
    pub fn adopt_opened_view(&self, view_id: u64, state: &Hub_ViewState, opener: TabId, activate_tab: bool) {
        if self.core.opener_opens_in_glance(opener) {
            self.adopt_view(view_id, state, Some(opener), false);
            self.core.await_glance_url(TabId(view_id), opener, activate_tab);
        } else {
            self.adopt_view(view_id, state, Some(opener), activate_tab);
        }
    }

    /// Creates a new Hub view, adopts it as a tab, and loads `url` (or the configured new tab page), returning its
    /// [`TabId`].
    pub fn open_url_tab_returning_id(
        &self,
        url: Option<URL_URL>,
        after: Option<TabId>,
        activate_tab: bool,
    ) -> Result<TabId, CommandError> {
        let (_, device_pixel_ratio) = self.viewport();
        let hub = hub::connection();
        let created = hub
            .send_sync(server::CreateView {
                request: Hub_NewViewRequest {
                    is_private: WebView_IsPrivate::No,
                    device_pixel_ratio,
                    maximum_frames_per_second: 60.0,
                    display_id: None,
                    screen_shows_high_dynamic_range: false,
                    system_theme: crate::page_style::system_theme(),
                    screen_rects: None,
                    owner_view_id: None,
                    websites_prefer_dark: false,
                    is_tab: true,
                },
            })
            .map_err(|error| {
                eprintln!("zendia: Unable to open a tab: {error}");
                CommandError::Failed(format!("unable to create Hub view: {error}"))
            })?;

        self.adopt_view(created.view_id, &created.state, after, activate_tab);
        let url = url.unwrap_or_else(|| URL_URL::from_serialization(startup().settings.new_tab_page_url.clone()));
        load_in_hub(created.view_id, url);
        Ok(TabId(created.view_id))
    }

    /// Creates a new Hub view, adopts it as a tab, and loads `url` (or the configured new tab page).
    pub fn open_url_tab(&self, url: Option<URL_URL>, after: Option<TabId>, activate_tab: bool) -> CommandResult {
        // `zendia --download <url>`: a download, not a tab.
        if let Some(u) = url.as_ref()
            && let s = u.as_str()
            && s.starts_with(zendia_browser_core::stub::HANDOVER_SCHEME)
            && self.core.take_handover(s)
        {
            return Ok(());
        }
        self.open_url_tab_returning_id(url, after, activate_tab).map(|_| ())
    }

    /// Destroys a closed Hub view, removes the tab from the core, and activates the next tab if needed.
    pub fn finish_close_tab(&self, view_id: u64) {
        if !self.has_view(view_id) {
            return;
        }
        let tab_id = self
            .view_to_tab
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id)
            .unwrap_or(TabId(view_id));
        self.discarded_tabs
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&tab_id);
        self.capabilities
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        self.embedder_focus_reported
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        hub::connection().post_or_log(server::DestroyView { view_id });
        if let Some(next) = self.core.feed_tab_closed(tab_id) {
            let _ = self.activate_tab(next);
        }
    }

    pub fn on_view_state_changed(&self, view_id: u64, state: &Hub_ViewState) {
        let tab_id = self.tab_id_for_view(view_id);
        self.record_capabilities(view_id, state);
        self.core.feed_tab_updated(
            tab_id,
            TabUpdate {
                title: Some(state.title.to_string_lossy()),
                url: Some(state.displayed_url.as_str().to_string()),
                is_loading: Some(state.is_loading),
                can_navigate_back: Some(state.can_navigate_back),
                can_navigate_forward: Some(state.can_navigate_forward),
                ..TabUpdate::default()
            },
        );
        // Once WebContent reports editable focus directly over the embedder channel (`INS-01`), do not overwrite
        // non-IME editable elements (`email`, `number`, `date`, `<select>`) with `input_method_state.is_enabled`.
        let has_embedder_focus = self
            .embedder_focus_reported
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .contains(&view_id);
        if !has_embedder_focus {
            let editing = state.input_method_state.is_enabled;
            if self.core.page_is_editing(tab_id) != editing {
                let _ = self.core.invoke(Command::Vim(VimCommand::EditableFocusChanged {
                    tab_id: Some(tab_id),
                    editing,
                }));
            }
        }
    }

    pub fn on_title_changed(&self, view_id: u64, title: String) {
        self.core.feed_tab_updated(
            self.tab_id_for_view(view_id),
            TabUpdate {
                title: Some(title),
                ..TabUpdate::default()
            },
        );
    }

    pub fn on_favicon_changed(&self, view_id: u64, favicon: Option<FaviconImage>) {
        self.core.feed_tab_updated(
            self.tab_id_for_view(view_id),
            TabUpdate {
                favicon_image: Some(favicon),
                ..TabUpdate::default()
            },
        );
    }

    pub fn on_url_changed(&self, view_id: u64, url: String) {
        {
            let mut media = self.view_media.lock().unwrap_or_else(|error| error.into_inner());
            media.entry(view_id).or_default().url = url.clone();
        }
        self.core.feed_tab_updated(
            self.tab_id_for_view(view_id),
            TabUpdate {
                url: Some(url),
                ..TabUpdate::default()
            },
        );
    }

    pub fn on_loading_state_changed(&self, view_id: u64, is_loading: bool) {
        {
            let mut media = self.view_media.lock().unwrap_or_else(|error| error.into_inner());
            media.entry(view_id).or_default().is_loading = is_loading;
        }
        self.core.feed_tab_updated(
            self.tab_id_for_view(view_id),
            TabUpdate {
                is_loading: Some(is_loading),
                ..TabUpdate::default()
            },
        );
    }

    fn view_id_for_tab(&self, tab_id: TabId, command: &str) -> Result<u64, CommandError> {
        if let Some(view_id) = self.core.model().tab(tab_id).and_then(|tab| tab.view_id) {
            return Ok(view_id);
        }
        if self
            .auxiliary_views
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .contains(&tab_id.0)
        {
            return Ok(tab_id.0);
        }
        Err(CommandError::TargetNotFound {
            command: command.to_string(),
            target: format!("Hub view for tab {}", tab_id.0),
        })
    }
}

fn load_in_hub(view_id: u64, url: URL_URL) {
    hub::connection().post_or_log(server::ViewLoad {
        view_id,
        url,
        history_behavior: Web_Bindings_NavigationHistoryBehavior::Auto,
    });
}

/// A press of the primary button at `position`, as a user's click would make it (`modifiers` holds Ctrl for capital hints, `JMP-03`).
fn click_event(
    r#type: Web_MouseEvent_Type,
    position: Web_DevicePixelPoint,
    held: bool,
    modifiers: Web_UIEvents_KeyModifier,
) -> Web_MouseEvent {
    Web_MouseEvent {
        r#type,
        position: position.clone(),
        screen_position: position,
        button: if r#type == Web_MouseEvent_Type::MouseMove {
            Web_UIEvents_MouseButton::None
        } else {
            Web_UIEvents_MouseButton::Primary
        },
        buttons: if held {
            Web_UIEvents_MouseButton::Primary
        } else {
            Web_UIEvents_MouseButton::None
        },
        modifiers,
        wheel_delta_x: 0.0,
        wheel_delta_y: 0.0,
        wheel_tick_120ths_x: 0.0,
        wheel_tick_120ths_y: 0.0,
        wheel_delta_precision: Web_WheelDeltaPrecision::Discrete,
        scroll_gesture_phase: Web_ScrollGesturePhase::None,
        click_count: if r#type == Web_MouseEvent_Type::MouseMove { 0 } else { 1 },
        async_scroll_performed_default_action: false,
        id: 0,
        scrollbar_dragged_by_compositor: None,
        pointer_data: Web_PointerInputData { properties: None },
        wheel_gesture_mark: None,
    }
}

/// A Backspace press that runs `commands` in the page's focused field, as a platform's editing key binding would.
fn editing_key_event(
    is_down: bool,
    modifiers: Web_UIEvents_KeyModifier,
    commands: Vec<Web_TextEditingCommand>,
) -> Web_KeyEvent {
    Web_KeyEvent {
        r#type: if is_down {
            Web_KeyEvent_Type::KeyDown
        } else {
            Web_KeyEvent_Type::KeyUp
        },
        key: Web_UIEvents_KeyCode::Key_Backspace,
        modifiers,
        code_point: 0x08,
        repeat: false,
        should_insert_text: false,
        async_scroll_performed_default_action: false,
        user_input_scroll_count_with_nothing_to_scroll: None,
        id: 0,
        native_editing_binding_resolved: is_down,
        editing_commands: if is_down { commands } else { Vec::new() },
    }
}

impl TabSource for HubTabAdapter {
    fn click_at(&self, tab_id: TabId, x: f64, y: f64) -> CommandResult {
        self.click_at_with_modifiers(tab_id, x, y, false)
    }

    fn click_at_with_modifiers(&self, tab_id: TabId, x: f64, y: f64, ctrl: bool) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "click")?;
        let (_, device_pixel_ratio) = self.viewport();
        let zoom = f64::from(self.view_capabilities(view_id).zoom_level.max(0.1));
        let scale = device_pixel_ratio * zoom;
        let position = Web_DevicePixelPoint {
            x: (x * scale).round() as i32,
            y: (y * scale).round() as i32,
        };
        let press_modifiers = if ctrl {
            Web_UIEvents_KeyModifier::Mod_Ctrl
        } else {
            Web_UIEvents_KeyModifier::Mod_None
        };
        for (r#type, held, modifiers) in [
            (
                Web_MouseEvent_Type::MouseMove,
                false,
                Web_UIEvents_KeyModifier::Mod_None,
            ),
            (Web_MouseEvent_Type::MouseDown, true, press_modifiers),
            (Web_MouseEvent_Type::MouseUp, false, press_modifiers),
        ] {
            hub::connection().post_or_log(server::ViewEnqueueMouseEvent {
                view_id,
                input_id: 0,
                event: click_event(r#type, position.clone(), held, modifiers),
            });
        }
        Ok(())
    }

    fn dispatch_pointer_steps(&self, tab_id: TabId, steps: &[PointerStep]) -> CommandResult {
        if steps.is_empty() {
            return Ok(());
        }
        let view_id = self.view_id_for_tab(tab_id, "pointer")?;
        let (_, device_pixel_ratio) = self.viewport();
        let zoom = f64::from(self.view_capabilities(view_id).zoom_level.max(0.1));
        let scale = device_pixel_ratio * zoom;
        let send_one = |view_id: u64, step: PointerStep, scale: f64| {
            let position = Web_DevicePixelPoint {
                x: (step.x * scale).round() as i32,
                y: (step.y * scale).round() as i32,
            };
            let r#type = match step.kind {
                PointerEventKind::Move => Web_MouseEvent_Type::MouseMove,
                PointerEventKind::Down => Web_MouseEvent_Type::MouseDown,
                PointerEventKind::Up => Web_MouseEvent_Type::MouseUp,
            };
            hub::connection().post_or_log(server::ViewEnqueueMouseEvent {
                view_id,
                input_id: 0,
                event: click_event(r#type, position, step.buttons != 0, Web_UIEvents_KeyModifier::Mod_None),
            });
            if let Some(touch) = step.touch {
                let stage = match touch {
                    TouchStage::Start => "start",
                    TouchStage::Move => "move",
                    TouchStage::End => "end",
                };
                let req = AutomationRequest::DispatchTouch {
                    stage: stage.to_string(),
                    x: step.x as f32,
                    y: step.y as f32,
                    reset_chain: touch == TouchStage::Start,
                };
                if let Ok(script) = zendia_automation::build_eval_script(&req, false) {
                    hub::connection().post_or_log(server::ViewEmbedderMessage {
                        view_id,
                        request_id: 0,
                        world: libipc_rust::wire::Utf8String::from(zendia_automation::AUTOMATION_WORLD_NAME),
                        script: libipc_rust::wire::Utf8String::from(script),
                    });
                }
            }
        };

        let mut guard = self.pointer_worker.lock().unwrap_or_else(|error| error.into_inner());
        let needs_worker = guard.is_some() || steps.iter().any(|s| s.pause_ms > 0);
        if !needs_worker {
            drop(guard);
            for &step in steps {
                send_one(view_id, step, scale);
            }
            return Ok(());
        }
        let sender = guard
            .get_or_insert_with(|| {
                let (tx, rx) = std::sync::mpsc::channel::<QueuedPointerAction>();
                std::thread::spawn(move || {
                    while let Ok(item) = rx.recv() {
                        send_one(item.view_id, item.step, item.scale);
                        if item.step.pause_ms > 0 {
                            std::thread::sleep(std::time::Duration::from_millis(item.step.pause_ms));
                        }
                    }
                });
                tx
            })
            .clone();
        drop(guard);
        for &step in steps {
            let _ = sender.send(QueuedPointerAction { view_id, step, scale });
        }
        Ok(())
    }

    fn edit_field(&self, tab_id: TabId, edit: FieldEdit) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, edit.name())?;
        match edit {
            FieldEdit::DeleteToLineStart => {
                // Route `<C-u>` through the Automation World so column-0 caret on line > 1 never deletes `\n` (`INS-03`).
                self.post_automation(view_id, AutomationRequest::EditDeleteToLineStart, false);
                return Ok(());
            }
            FieldEdit::DeleteToLineEnd => {
                self.post_automation(view_id, AutomationRequest::EditDeleteToLineEnd, false);
                return Ok(());
            }
            FieldEdit::DeleteCharForward => {
                self.post_automation(view_id, AutomationRequest::EditDeleteCharForward, false);
                return Ok(());
            }
            FieldEdit::DeleteWordBackward | FieldEdit::DeleteCharBackward => {}
        }
        let command = |r#type, extend_selection| Web_TextEditingCommand {
            r#type,
            extend_selection,
        };
        let (modifiers, commands) = match edit {
            FieldEdit::DeleteWordBackward => (
                Web_UIEvents_KeyModifier::Mod_Ctrl,
                vec![command(Web_TextEditingCommand_Type::DeleteWordBackward, false)],
            ),
            FieldEdit::DeleteToLineStart | FieldEdit::DeleteToLineEnd | FieldEdit::DeleteCharForward => unreachable!(),
            FieldEdit::DeleteCharBackward => (
                Web_UIEvents_KeyModifier::Mod_None,
                vec![command(Web_TextEditingCommand_Type::DeleteBackward, false)],
            ),
        };
        for is_down in [true, false] {
            hub::connection().post_or_log(server::ViewEnqueueKeyEvent {
                view_id,
                input_id: 0,
                event: editing_key_event(is_down, modifiers, commands.clone()),
            });
        }
        Ok(())
    }

    fn run_automation(&self, tab_id: TabId, request: AutomationRequest) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "automation")?;
        self.post_automation(view_id, request, false);
        Ok(())
    }

    fn set_site_permission(
        &self,
        origin_str: &str,
        permission: zendia_browser_core::site_info::SitePermissionKind,
        state: zendia_browser_core::site_info::PermissionState,
    ) -> CommandResult {
        let name = match permission {
            zendia_browser_core::site_info::SitePermissionKind::Microphone => {
                Web_Permissions_PermissionName::Microphone
            }
            zendia_browser_core::site_info::SitePermissionKind::Location => Web_Permissions_PermissionName::Geolocation,
            zendia_browser_core::site_info::SitePermissionKind::Notifications => {
                Web_Permissions_PermissionName::Notifications
            }
            _ => return Ok(()),
        };
        let decision = match state {
            zendia_browser_core::site_info::PermissionState::Allow => Some(WebView_PermissionDecision::Allow),
            zendia_browser_core::site_info::PermissionState::Block => Some(WebView_PermissionDecision::Block),
            // The engine's three kinds take only allow, block or ask.
            _ => None,
        };
        let target = {
            let media = self.view_media.lock().unwrap_or_else(|error| error.into_inner());
            media.iter().find_map(|(&vid, info)| {
                let origin = info.permission_origin.as_ref()?;
                if origin_matches_url_string(origin, origin_str) {
                    Some((vid, origin.clone()))
                } else {
                    None
                }
            })
        };
        if let Some((view_id, origin)) = target {
            hub::connection().post_or_log(server::ViewSetSitePermission {
                view_id,
                origin,
                name,
                decision,
            });
        }
        Ok(())
    }

    fn site_data_info(&self, url: &str) -> Option<zendia_browser_core::site_info::SiteDataUsage> {
        let reply = hub::connection()
            .send_sync(server::ZendiaSiteDataInfo {
                url: URL_URL::from_serialization(url),
            })
            .ok()?;
        Some(zendia_browser_core::site_info::SiteDataUsage {
            base_domain: reply.base_domain.as_str().ok()?.to_string(),
            has_cookies: reply.has_cookies,
            has_storage: reply.has_storage,
            storage_bytes: reply.storage_bytes,
        })
    }

    fn clear_site_data(&self, base_domain: &str) -> CommandResult {
        hub::connection().post_or_log(server::ZendiaClearSiteData {
            base_domain: libipc_rust::wire::Utf8String::from(base_domain),
        });
        Ok(())
    }

    fn set_content_blocker_disabled_sites(&self, hosts: &[String]) -> CommandResult {
        self.post_settings_change(serde_json::json!({ "contentBlockers": { "disabledSites": hosts } }));
        Ok(())
    }

    fn set_autoplay_site_filters(&self, filters: &[(String, String)]) -> CommandResult {
        let filters: Vec<serde_json::Value> = filters
            .iter()
            .map(|(filter, policy)| serde_json::json!({ "filter": filter, "policy": policy }))
            .collect();
        self.post_settings_change(serde_json::json!({ "autoplay": { "siteFilters": filters } }));
        Ok(())
    }

    fn find_in_page(&self, tab_id: TabId, query: &str) -> CommandResult {
        self.find_in_page_with_options(tab_id, query, false, false, true)
    }

    fn find_in_page_with_options(
        &self,
        tab_id: TabId,
        query: &str,
        match_case: bool,
        _whole_words: bool,
        highlight_all: bool,
    ) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "page.find")?;
        hub::connection().post_or_log(server::ViewFindInPage {
            view_id,
            query: libipc_rust::wire::Utf16String::from(query),
            case_sensitivity: if match_case {
                AK_CaseSensitivity::CaseSensitive
            } else {
                AK_CaseSensitivity::CaseInsensitive
            },
            highlight_all_matches: highlight_all,
        });
        Ok(())
    }

    fn find_in_page_step(&self, tab_id: TabId, backwards: bool) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "search.step")?;
        if backwards {
            hub::connection().post_or_log(server::ViewFindInPagePreviousMatch { view_id });
        } else {
            hub::connection().post_or_log(server::ViewFindInPageNextMatch { view_id });
        }
        Ok(())
    }

    fn find_in_page_end(&self, tab_id: TabId) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "page.find_end")?;
        hub::connection().post_or_log(server::ViewFindInPageEnd { view_id });
        Ok(())
    }

    fn new_tab(&self, url: Option<&str>, after: Option<TabId>, activate: bool) -> CommandResult {
        let parsed = url.and_then(|input| location::url_for_location(input, &startup().settings.search_url));
        self.open_url_tab(parsed, after, activate)
    }

    fn close_tab(&self, tab_id: TabId, force: bool) -> CommandResult {
        let model = self.core.model();
        let Some(tab) = model.tab(tab_id) else {
            return Err(CommandError::TargetNotFound {
                command: "tab.close".to_string(),
                target: format!("tab {}", tab_id.0),
            });
        };
        let Some(view_id) = tab.view_id else {
            drop(model);
            self.discarded_tabs
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(&tab_id);
            if let Some(next) = self.core.feed_tab_closed(tab_id) {
                let _ = self.activate_tab(next);
            }
            return Ok(());
        };
        let tab_closing = tab.closing;
        drop(model);
        if force || tab_closing {
            // NB: A page that does not answer is closed without asking it again.
            self.finish_close_tab(view_id);
        } else {
            self.core.feed_tab_updated(
                tab_id,
                TabUpdate {
                    closing: Some(true),
                    ..TabUpdate::default()
                },
            );
            // NB: The page may ask the user whether to leave first. Once it may close, the Hub tells us to close the tab.
            hub::connection().post_or_log(server::ViewRequestClose { view_id });
        }
        Ok(())
    }

    fn activate_tab(&self, tab_id: TabId) -> CommandResult {
        let existing_tab = self.core.model().tab(tab_id).cloned();
        if let Some(tab) = existing_tab
            && tab.view_id.is_none()
        {
            let discarded = self
                .discarded_tabs
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(&tab_id);
            let (_, device_pixel_ratio) = self.viewport();
            let hub = hub::connection();
            let created = hub
                .send_sync(server::CreateView {
                    request: Hub_NewViewRequest {
                        is_private: WebView_IsPrivate::No,
                        device_pixel_ratio,
                        maximum_frames_per_second: 60.0,
                        display_id: None,
                        screen_shows_high_dynamic_range: false,
                        system_theme: crate::page_style::system_theme(),
                        screen_rects: None,
                        owner_view_id: None,
                        websites_prefer_dark: false,
                        is_tab: true,
                    },
                })
                .map_err(|error| CommandError::Failed(format!("unable to restore discarded tab view: {error}")))?;
            let new_view_id = created.view_id;
            self.view_to_tab
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .insert(new_view_id, tab_id);
            self.core.set_tab_view_id(tab_id, Some(new_view_id));
            self.set_up_view(new_view_id);
            self.record_capabilities(new_view_id, &created.state);
            match discarded {
                Some((Some(discarded_tab_state_id), _)) => {
                    hub.post_or_log(server::ViewRestoreStateOfDiscardedTab {
                        view_id: new_view_id,
                        discarded_tab_state_id,
                    });
                }
                Some((None, saved_url)) if !saved_url.is_empty() => {
                    load_in_hub(new_view_id, URL_URL::from_serialization(saved_url));
                }
                _ if !tab.url.is_empty() => {
                    load_in_hub(new_view_id, URL_URL::from_serialization(tab.url));
                }
                _ => {}
            }
            self.activate_view_for_tab(new_view_id, tab_id);
            return Ok(());
        }
        let view_id = self.view_id_for_tab(tab_id, "tab.activate")?;
        self.activate_view_for_tab(view_id, tab_id);
        Ok(())
    }

    fn navigate_back(&self, tab_id: TabId) -> CommandResult {
        self.navigate_history(tab_id, -1)
    }

    fn navigate_forward(&self, tab_id: TabId) -> CommandResult {
        self.navigate_history(tab_id, 1)
    }

    fn navigate_history(&self, tab_id: TabId, delta: i32) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "navigation.history")?;
        hub::connection().post_or_log(server::ViewTraverseTheHistoryByDelta { view_id, delta });
        Ok(())
    }

    fn navigate_history_to_step(&self, tab_id: TabId, step: i32) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "navigation.history_step")?;
        hub::connection().post_or_log(server::ViewTraverseTheHistoryToStep { view_id, step });
        Ok(())
    }

    fn set_tab_muted(&self, tab_id: TabId, _muted: bool) -> CommandResult {
        if let Ok(view_id) = self.view_id_for_tab(tab_id, "tab.toggle_mute") {
            hub::connection().post_or_log(server::ViewTogglePageMuteState { view_id });
        }
        Ok(())
    }

    fn unload_tab(&self, tab_id: TabId) -> CommandResult {
        let tab = self.core.model().tab(tab_id).cloned();
        let Some(tab) = tab else {
            return Ok(());
        };
        let Some(view_id) = tab.view_id else {
            return Ok(());
        };
        let hub = hub::connection();
        let discarded_id = hub
            .send_sync(server::ViewKeepStateForDiscarding { view_id })
            .ok()
            .and_then(|reply| reply.discarded_tab_state_id);
        self.discarded_tabs
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(tab_id, (discarded_id, tab.url));
        self.view_to_tab
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        self.capabilities
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        self.embedder_focus_reported
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        self.core.set_tab_view_id(tab_id, None);
        hub.post_or_log(server::DestroyView { view_id });
        Ok(())
    }

    fn reload(&self, tab_id: TabId, bypass_cache: bool) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "navigation.reload")?;
        hub::connection().post_or_log(server::ViewReload {
            view_id,
            bypass_cache: if bypass_cache {
                WebView_BypassCache::Yes
            } else {
                WebView_BypassCache::No
            },
        });
        Ok(())
    }

    fn stop_loading(&self, tab_id: TabId) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "navigation.stop")?;
        hub::connection().post_or_log(server::ViewStopLoading { view_id });
        Ok(())
    }

    fn load_url(&self, tab_id: TabId, input: &str) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "navigation.load_url")?;
        let Some(url) = location::url_for_location(input, &startup().settings.search_url) else {
            return Err(CommandError::InvalidArgument {
                command: "navigation.load_url".to_string(),
                message: "location input is empty".to_string(),
            });
        };
        load_in_hub(view_id, url);
        Ok(())
    }

    fn inspect_element(&self, tab_id: TabId) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "page.inspect_element")?;
        hub::connection().post_or_log(server::ViewInspectContextMenuElement { view_id });
        Ok(())
    }

    fn cut_selection(&self, tab_id: TabId) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "page.cut")?;
        // Trigger the page's own cut action through the Automation World so `YNK-02` records the cut text into the yank ring.
        self.post_automation(view_id, AutomationRequest::CutSelection, false);
        Ok(())
    }

    fn copy_selection(&self, tab_id: TabId) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "page.copy")?;
        // Trigger the page's own copy action so `copy` listeners run and both `text/html` and `text/plain` are copied.
        self.post_automation(view_id, AutomationRequest::CopySelection, false);
        Ok(())
    }

    fn paste(&self, tab_id: TabId, match_style: bool) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "page.paste")?;
        hub::connection().post_or_log(server::ViewPaste {
            view_id,
            paste_mode: if match_style {
                Web_Clipboard_PasteMode::PlainTextOnly
            } else {
                Web_Clipboard_PasteMode::AllMimeTypes
            },
        });
        Ok(())
    }

    fn select_all(&self, tab_id: TabId) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "page.select_all")?;
        hub::connection().post_or_log(server::ViewSelectAll { view_id });
        Ok(())
    }

    fn view_source(&self, tab_id: TabId) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "page.view_source")?;
        hub::connection().post_or_log(server::ViewGetSource { view_id });
        Ok(())
    }

    fn replace_misspelling(&self, tab_id: TabId, replacement: &str) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "page.replace_misspelling")?;
        hub::connection().post_or_log(server::ViewReplaceContextMenuMisspelling {
            view_id,
            replacement: libipc_rust::wire::Utf16String::from(replacement),
        });
        Ok(())
    }

    fn ignore_misspelling(&self, tab_id: TabId, word: &str) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "page.ignore_misspelling")?;
        hub::connection().post_or_log(server::ViewIgnoreMisspelling {
            view_id,
            word: libipc_rust::wire::Utf16String::from(word),
        });
        Ok(())
    }

    fn learn_misspelling(&self, tab_id: TabId, word: &str) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "page.learn_misspelling")?;
        hub::connection().post_or_log(server::ViewLearnMisspelling {
            view_id,
            word: libipc_rust::wire::Utf16String::from(word),
        });
        Ok(())
    }

    fn media_action(&self, tab_id: TabId, action: MediaAction) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "media.action")?;
        let ipc_action = match action {
            MediaAction::TogglePlay => WebView_ContextMenuMediaAction::TogglePlay,
            MediaAction::ToggleMute => WebView_ContextMenuMediaAction::ToggleMute,
            MediaAction::ToggleControls => WebView_ContextMenuMediaAction::ToggleControls,
            MediaAction::ToggleLoop => WebView_ContextMenuMediaAction::ToggleLoop,
            MediaAction::TogglePictureInPicture => WebView_ContextMenuMediaAction::TogglePictureInPicture,
            MediaAction::ToggleFullscreen => WebView_ContextMenuMediaAction::ToggleFullscreen,
        };
        hub::connection().post_or_log(server::ViewDoContextMenuMediaAction {
            view_id,
            action: ipc_action,
        });
        Ok(())
    }

    fn select_dropdown_choose(&self, tab_id: TabId, item_id: Option<u32>) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "page.select_dropdown_choose")?;
        hub::connection().post_or_log(server::ViewSelectDropdownClosed {
            view_id,
            selected_item_id: item_id,
        });
        Ok(())
    }

    fn zoom_in(&self, tab_id: TabId) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "zoom.in")?;
        hub::connection().post_or_log(server::ViewZoomIn { view_id });
        Ok(())
    }

    fn zoom_out(&self, tab_id: TabId) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "zoom.out")?;
        hub::connection().post_or_log(server::ViewZoomOut { view_id });
        Ok(())
    }

    fn zoom_reset(&self, tab_id: TabId) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "zoom.reset")?;
        hub::connection().post_or_log(server::ViewResetZoom { view_id });
        Ok(())
    }

    fn open_url_in_new_tab(&self, tab_id: TabId, url: &str, activate: bool) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "page.open_link_in_new_tab")?;
        let Some(parsed) = location::url_for_location(url, &startup().settings.search_url) else {
            return Err(CommandError::InvalidArgument {
                command: "page.open_link_in_new_tab".to_string(),
                message: "url is empty".to_string(),
            });
        };
        hub::connection().post_or_log(server::ViewOpenUrlInNewTab {
            view_id,
            url: parsed,
            activate_tab: if activate {
                Web_HTML_ActivateTab::Yes
            } else {
                Web_HTML_ActivateTab::No
            },
        });
        Ok(())
    }
}
