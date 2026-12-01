/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Speech-to-text dictation for the AI agent panel, ported 1:1 from `ZendiaWebChatDictation.sys.mjs`.
//!
//! Uses Google Gemini's web speech-to-text by default and falls back to ChatGPT when Gemini is unavailable or signed
//! out. Each site runs in a hidden `440×620` Hub auxiliary view sharing the browser's ordinary session cookies. Its
//! dictation button is pressed via the Automation World + real trusted Hub clicks, the site asks for the microphone
//! with Zendia's native permission prompt, and incremental text written into the site's composer streams straight into
//! the agent panel. Nothing is ever sent to the site.
//!
//! Set `ZENDIA_DICTATION_DEBUG=1` (or `zendia.dictation.debug = true`) to show the live dictation views in the
//! bottom-left corner of the window and log every step to stderr.

use crate::hub_adapter::HubTabAdapter;
use hub_protocol::URL_URL;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zendia_automation::{AutomationRequest, AutomationResponse};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::stub::StubBackend;
use zendia_browser_core::webchat::builtin_chat_sites;

/// The sites dictation is done with, in priority order: Gemini first, ChatGPT fallback.
pub const DICTATION_SITES: [&str; 2] = ["gemini", "chatgpt"];

const POLL_MS: Duration = Duration::from_millis(200);
const QUERY_TIMEOUT: Duration = Duration::from_millis(5_000);
/// A site that has not shown its dictation button by then has none.
const READY_TIMEOUT: Duration = Duration::from_millis(25_000);
/// A sign-in button can show before the rest of the page: it has to stay.
const LOGIN_SETTLE: Duration = Duration::from_millis(2_500);
/// The press asked for no microphone, and no prompt is up.
const CONNECT_TIMEOUT: Duration = Duration::from_millis(12_000);
/// The prompt went and no microphone came: the user said no.
const REFUSED_AFTER: Duration = Duration::from_millis(3_000);
/// After the site's own stop was pressed, it may keep the microphone while it finishes; revoked only after this long.
const STOP_GRACE: Duration = Duration::from_millis(6_000);
/// A press that is no longer wanted: any microphone the site still gets by then is taken away.
const RELEASE_AFTER: Duration = Duration::from_millis(2_000);
/// What the site writes after the microphone is off is done once it has not changed for this long.
const SETTLE: Duration = Duration::from_millis(1_500);
/// The microphone is off and the site wrote nothing for this long.
const NOTHING_HEARD: Duration = Duration::from_millis(8_000);
const FINISH_TIMEOUT: Duration = Duration::from_millis(20_000);
/// How long after pressing the mic button a site that wants an account says so.
const LOGIN_CHECK: Duration = Duration::from_millis(800);
const MAX_TEXT: usize = 20_000;

/// Four-state dictation lifecycle matching `ZendiaWebChatDictation.sys.mjs`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DictationPhase {
    #[default]
    Idle,
    Connecting,
    Listening,
    Finishing,
}

impl DictationPhase {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Connecting => "connecting",
            Self::Listening => "listening",
            Self::Finishing => "finishing",
        }
    }

    pub const fn is_active(self) -> bool {
        !matches!(self, Self::Idle)
    }
}

/// Site descriptor for one dictation backend (`gemini` or `chatgpt`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DictationSite {
    pub id: String,
    pub name: String,
    pub url: String,
}

impl DictationSite {
    pub fn host(&self) -> String {
        url_host(&self.url).unwrap_or_else(|| self.name.clone())
    }
}

/// Live debug view metadata shown in the bottom-left corner when `ZENDIA_DICTATION_DEBUG=1` or `dictation_debug` is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DictationDebugView {
    pub site_id: String,
    pub site_name: String,
    pub view_id: u64,
    pub state: String,
    pub url: String,
}

/// UI snapshot published whenever dictation state, message, prompting flag, or debug views change.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DictationStatusSnapshot {
    pub phase: DictationPhase,
    pub site_id: Option<String>,
    pub site_name: Option<String>,
    pub message: String,
    pub warning: bool,
    /// True while `phase == Connecting` and the site's microphone permission prompt is currently waiting on the user.
    pub prompting: bool,
    /// Active dictation Hub `view_id` (if any) so the permission prompt overlay knows which hidden view may prompt.
    pub active_view_id: Option<u64>,
    /// Populated only when dictation debugging is enabled.
    pub debug_views: Vec<DictationDebugView>,
}

/// Events streamed from [`DictationController`] to the Freya UI thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DictationUiEvent {
    State(DictationStatusSnapshot),
    Text(String),
}

#[derive(Clone, Debug)]
struct DictationView {
    site: DictationSite,
    view_id: u64,
    home: Option<String>,
    run: u64,
}

struct DictationInner {
    views: HashMap<String, DictationView>,
    making: HashSet<String>,
    phase: DictationPhase,
    active_site: Option<DictationSite>,
    active_view_id: Option<u64>,
    run: u64,
    text: String,
    text_at: Instant,
    note: String,
    prompting: bool,
}

impl Default for DictationInner {
    fn default() -> Self {
        Self {
            views: HashMap::new(),
            making: HashSet::new(),
            phase: DictationPhase::Idle,
            active_site: None,
            active_view_id: None,
            run: 0,
            text: String::new(),
            text_at: Instant::now(),
            note: String::new(),
            prompting: false,
        }
    }
}

/// Window-scoped speech-to-text controller backed by hidden Hub views for Gemini (default) and ChatGPT (fallback).
pub struct DictationController {
    core: Arc<StubBackend>,
    adapter: Arc<HubTabAdapter>,
    inner: Mutex<DictationInner>,
    ui_tx: async_channel::Sender<DictationUiEvent>,
    ui_rx: async_channel::Receiver<DictationUiEvent>,
}

impl DictationController {
    pub fn new(core: Arc<StubBackend>, adapter: Arc<HubTabAdapter>) -> Arc<Self> {
        let (ui_tx, ui_rx) = async_channel::unbounded();
        let controller = Arc::new(Self {
            core,
            adapter: Arc::clone(&adapter),
            inner: Mutex::new(DictationInner::default()),
            ui_tx,
            ui_rx,
        });
        let weak = Arc::downgrade(&controller);
        adapter.set_dictation_text_sink(move |view_id, text| {
            if let Some(ctrl) = weak.upgrade() {
                ctrl.receive_text(view_id, &text);
            }
        });
        controller
    }

    pub fn ui_receiver(&self) -> async_channel::Receiver<DictationUiEvent> {
        self.ui_rx.clone()
    }

    pub fn debug_enabled(&self) -> bool {
        env_dictation_debug() || self.core.model().settings.dictation_debug
    }

    pub fn phase(&self) -> DictationPhase {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).phase
    }

    pub fn is_active(&self) -> bool {
        self.phase().is_active()
    }

    /// Whether the active dictation site's microphone permission prompt is currently waiting on the user.
    pub fn is_prompting(&self) -> bool {
        let (phase, view_id) = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            (inner.phase, inner.active_view_id)
        };
        phase == DictationPhase::Connecting
            && view_id.is_some_and(|vid| self.adapter.has_microphone_prompt_for_view(vid))
    }

    /// Returns the Hub `view_id` currently allowed to show a microphone prompt while dictation is active.
    pub fn active_prompt_view_id(&self) -> Option<u64> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.phase.is_active() {
            inner.active_view_id
        } else {
            None
        }
    }

    /// Preloads the first site's page (`gemini`) when the agent panel opens so it is ready when the mic is pressed.
    pub fn warm_up(self: &Arc<Self>) {
        if !self.core.model().settings.dictation_preload {
            return;
        }
        let site = self.site_of(DICTATION_SITES[0]);
        {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if inner.views.contains_key(&site.id) || inner.making.contains(&site.id) {
                return;
            }
        }
        let this = Arc::clone(self);
        std::thread::spawn(move || {
            let Some(view) = this.ensure_view(&site) else {
                return;
            };
            this.publish_debug_snapshot();
            // Let the preloaded page finish its initial render, then put it to sleep if no dictation started so an
            // unused warm-up view does not burn background timers.
            let deadline = Instant::now() + READY_TIMEOUT;
            while Instant::now() < deadline {
                if this.is_active() {
                    return;
                }
                let media = this.adapter.view_media_state(view.view_id);
                if media.crashed {
                    return;
                }
                if !media.is_loading {
                    if let Ok(data) = this.query_dictation(
                        view.view_id,
                        AutomationRequest::DictationProbe {
                            site: view.site.id.clone(),
                        },
                    ) && data.get("state").and_then(|v| v.as_str()) == Some("ready")
                    {
                        if let Some(url) = data.get("url").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                            let mut inner = this.inner.lock().unwrap_or_else(|e| e.into_inner());
                            if let Some(stored) = inner.views.get_mut(&view.site.id)
                                && stored.view_id == view.view_id
                            {
                                stored.home = Some(url.to_string());
                            }
                        }
                        break;
                    }
                }
                std::thread::sleep(Duration::from_millis(500));
            }
            this.deactivate_view(view.view_id);
            this.publish_debug_snapshot();
        });
    }

    /// Microphone button action: start from idle, cancel while connecting, finish while listening (no-op while finishing).
    pub fn toggle(self: &Arc<Self>) {
        match self.phase() {
            DictationPhase::Idle => self.start(),
            DictationPhase::Connecting => self.cancel(),
            DictationPhase::Listening => self.stop(),
            DictationPhase::Finishing => {}
        }
    }

    /// Starts dictation, trying Gemini first and falling back to ChatGPT if Gemini cannot dictate.
    pub fn start(self: &Arc<Self>) {
        let run = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if inner.phase != DictationPhase::Idle {
                return;
            }
            inner.phase = DictationPhase::Connecting;
            inner.run = inner.run.wrapping_add(1);
            inner.text.clear();
            inner.text_at = Instant::now();
            inner.note.clear();
            inner.prompting = false;
            inner.run
        };
        self.log("start");
        let this = Arc::clone(self);
        std::thread::spawn(move || {
            this.run_start(run);
        });
    }

    /// Finishes an active dictation: the site turns what it heard into text, which is kept.
    pub fn stop(self: &Arc<Self>) {
        let (phase, view, run) = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let view = inner
                .active_view_id
                .and_then(|vid| inner.views.values().find(|v| v.view_id == vid).cloned());
            (inner.phase, view, inner.run)
        };
        if phase == DictationPhase::Connecting {
            self.cancel();
            return;
        }
        let Some(view) = view else {
            return;
        };
        if phase != DictationPhase::Listening {
            return;
        }
        self.emit(
            DictationPhase::Finishing,
            Some(view.site.clone()),
            format!("{} is writing it down\u{2026}", view.site.name),
            false,
            false,
        );
        let this = Arc::clone(self);
        std::thread::spawn(move || {
            let mut pressed = false;
            if this.has_microphone(view.view_id) {
                match this.query_dictation(
                    view.view_id,
                    AutomationRequest::DictationStop {
                        site: view.site.id.clone(),
                    },
                ) {
                    Ok(data) => {
                        this.click_if_requested(view.view_id, &data);
                        pressed = data.get("pressed").and_then(|v| v.as_bool()).unwrap_or(false);
                        this.log(&format!("stop: {data}"));
                    }
                    Err(_) => {
                        // The page is going: the microphone is taken in finish().
                    }
                }
            } else {
                this.log("stop: the site had already let go of the microphone");
            }
            this.run_finish(&view, run, pressed);
        });
    }

    /// Cancels an active or connecting dictation: nothing of what was said is kept.
    pub fn cancel(self: &Arc<Self>) {
        let view = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if inner.phase == DictationPhase::Idle {
                return;
            }
            inner.run = inner.run.wrapping_add(1);
            inner.text.clear();
            inner.prompting = false;
            inner.phase = DictationPhase::Idle;
            let view = inner
                .active_view_id
                .and_then(|vid| inner.views.values().find(|v| v.view_id == vid).cloned());
            inner.active_view_id = None;
            inner.active_site = None;
            view
        };
        if let Some(v) = view {
            // Dismiss any visible permission prompt immediately on the UI thread, then clean up the page off-thread so
            // canceling never blocks the UI waiting on WebContent.
            self.adapter.dismiss_permission_prompts_for_view(v.view_id);
            let this = Arc::clone(self);
            std::thread::spawn(move || {
                this.cancel_page(&v);
                if this.has_microphone(v.view_id) {
                    this.revoke_microphone(v.view_id);
                }
                let _ = this.query_dictation(
                    v.view_id,
                    AutomationRequest::DictationFinish {
                        site: v.site.id.clone(),
                    },
                );
                this.deactivate_view(v.view_id);
                this.adapter.dismiss_permission_prompts_for_view(v.view_id);
            });
        }
        self.emit(DictationPhase::Idle, None, String::new(), false, false);
    }

    /// Destroys all hidden dictation views on window shutdown.
    pub fn shutdown(&self) {
        let view_ids: Vec<u64> = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.run = inner.run.wrapping_add(1);
            inner.phase = DictationPhase::Idle;
            inner.active_view_id = None;
            inner.active_site = None;
            inner.views.drain().map(|(_, v)| v.view_id).collect()
        };
        for view_id in view_ids {
            self.adapter.destroy_auxiliary_view(view_id);
        }
    }

    /// Receives an incremental transcription pushed from a hidden dictation view.
    pub fn receive_text(&self, view_id: u64, raw: &str) {
        let text = without_controls(&raw.chars().take(MAX_TEXT).collect::<String>());
        let changed = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if inner.phase == DictationPhase::Idle || inner.active_view_id != Some(view_id) {
                return;
            }
            if inner.text == text {
                false
            } else {
                inner.text = text.clone();
                inner.text_at = Instant::now();
                true
            }
        };
        if changed {
            let preview: String = text.chars().take(200).collect();
            self.log(&format!("text ({}): {preview}", text.len()));
            let _ = self.ui_tx.send_blocking(DictationUiEvent::Text(text));
        }
    }

    // ---------------------------------------------------------------------------------------------------------------
    // Core state-machine steps (1:1 port of ZendiaWebChatDictation.sys.mjs)
    // ---------------------------------------------------------------------------------------------------------------

    fn run_start(self: &Arc<Self>, run: u64) {
        let mut failed: Vec<(DictationSite, &'static str)> = Vec::new();
        for site_id in DICTATION_SITES {
            if !self.is_current_run(run) {
                return;
            }
            let site = self.site_of(site_id);
            let why = {
                let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                if inner.note.is_empty() {
                    String::new()
                } else {
                    format!("{} \u{00b7} ", inner.note)
                }
            };
            self.emit(
                DictationPhase::Connecting,
                Some(site.clone()),
                format!("{why}Connecting to {} dictation\u{2026}", site.name),
                false,
                false,
            );
            let result = match self.ensure_view(&site) {
                Some(view) => {
                    if !self.is_current_run(run) {
                        return;
                    }
                    self.begin_on_view(view, run)
                }
                None => {
                    self.log(&format!("{} dictation failed: could not create view", site.name));
                    "unavailable"
                }
            };
            if !self.is_current_run(run) {
                return;
            }
            if result == "listening" {
                return;
            }
            if result == "refused" || result == "blocked" {
                self.end_session();
                let host = site.host();
                let message = if result == "blocked" {
                    format!("The microphone is blocked for {host}. Allow it in the site's permissions to dictate.")
                } else {
                    format!("{host} was not allowed to use the microphone.")
                };
                self.emit(DictationPhase::Idle, None, message, true, false);
                return;
            }
            failed.push((site.clone(), result));
            self.destroy_view(&site.id);
        }
        if !self.is_current_run(run) {
            return;
        }
        self.end_session();
        if let Some((login_site, _)) = failed.iter().find(|(_, res)| *res == "login") {
            let _ = self
                .adapter
                .open_url_tab(Some(URL_URL::from_serialization(login_site.url.clone())), None, true);
            self.emit(
                DictationPhase::Idle,
                None,
                format!(
                    "Sign in to {} in the tab that opened, then press the mic again.",
                    login_site.name
                ),
                true,
                false,
            );
            return;
        }
        self.emit(
            DictationPhase::Idle,
            None,
            "Dictation is not available: neither Gemini nor ChatGPT showed its microphone button.".to_string(),
            true,
            false,
        );
    }

    fn begin_on_view(self: &Arc<Self>, mut view: DictationView, run: u64) -> &'static str {
        let ready = self.wait_ready(&mut view, run);
        if ready != "ready" {
            return ready;
        }
        if self.adapter.view_media_state(view.view_id).microphone_blocked {
            return "blocked";
        }
        // From here the page's prompt shows in the window.
        view.run = run;
        let connecting_message = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if inner.run != run {
                return "cancelled";
            }
            inner.active_view_id = Some(view.view_id);
            inner.active_site = Some(view.site.clone());
            if let Some(stored) = inner.views.get_mut(&view.site.id) {
                stored.run = run;
                stored.home = view.home.clone();
            }
            if inner.note.is_empty() {
                format!("Connecting to {} dictation\u{2026}", view.site.name)
            } else {
                format!(
                    "{} \u{00b7} Connecting to {} dictation\u{2026}",
                    inner.note, view.site.name
                )
            }
        };
        // Publish `active_view_id` to the UI BEFORE clicking the mic button so `PermissionPromptOverlay` displays the
        // site's microphone prompt the instant Hub sends `ViewRequestPermission`.
        self.emit(
            DictationPhase::Connecting,
            Some(view.site.clone()),
            connecting_message,
            false,
            false,
        );
        // Ensure system focus + visibility right before clicking so getUserMedia() proceeds immediately.
        self.adapter.set_dictation_view_active(view.view_id, true);

        let started = self.query_dictation(
            view.view_id,
            AutomationRequest::DictationStart {
                site: view.site.id.clone(),
            },
        );
        match &started {
            Ok(data) => self.log(&format!("{} pressed: {data}", view.site.name)),
            Err(err) => self.log(&format!("start: no answer from the page: {err}")),
        }
        if !self.is_current_run(run) {
            self.release_view(&view, run);
            return "cancelled";
        }

        let result = match started {
            Ok(data) if data.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) => {
                // Dispatch real trusted Hub mouse click when the mic button was uncovered.
                self.click_if_requested(view.view_id, &data);
                // Wait up to `LOGIN_CHECK` for an immediate sign-in redirect/dialog, waking early as soon as the site
                // already acquired the microphone or raised its permission prompt.
                let check_deadline = Instant::now() + LOGIN_CHECK;
                while Instant::now() < check_deadline {
                    if !self.is_current_run(run) {
                        self.release_view(&view, run);
                        return "cancelled";
                    }
                    if self.has_microphone(view.view_id) || self.adapter.has_microphone_prompt_for_view(view.view_id) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                if !self.is_current_run(run) {
                    self.release_view(&view, run);
                    return "cancelled";
                }
                let post_login =
                    if self.has_microphone(view.view_id) || self.adapter.has_microphone_prompt_for_view(view.view_id) {
                        false
                    } else {
                        self.query_dictation(
                            view.view_id,
                            AutomationRequest::DictationCheckLogin {
                                site: view.site.id.clone(),
                            },
                        )
                        .ok()
                        .and_then(|d| d.get("login").and_then(|v| v.as_bool()))
                        .unwrap_or(false)
                    };
                if post_login {
                    self.set_note_if_empty(format!("{} needs you signed in", view.site.name));
                    "login"
                } else {
                    self.wait_for_microphone(&view, run)
                }
            }
            _ => "unavailable",
        };
        if !self.is_current_run(run) {
            self.release_view(&view, run);
            return "cancelled";
        }
        if result != "listening" {
            {
                let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                if inner.active_view_id == Some(view.view_id) {
                    inner.active_view_id = None;
                }
            }
            self.release_view(&view, run);
            return result;
        }

        let message = self.listening_message(&view.site);
        self.emit(
            DictationPhase::Listening,
            Some(view.site.clone()),
            message,
            false,
            false,
        );
        self.watch_microphone(view, run);
        "listening"
    }

    fn listening_message(&self, site: &DictationSite) -> String {
        let note = self.inner.lock().unwrap_or_else(|e| e.into_inner()).note.clone();
        let why = if note.is_empty() {
            String::new()
        } else {
            format!(" ({note})")
        };
        format!(
            "Speak now \u{00b7} {} is listening{why} \u{00b7} mic finishes \u{00b7} Enter sends",
            site.name
        )
    }

    fn wait_ready(&self, view: &mut DictationView, run: u64) -> &'static str {
        let deadline = Instant::now() + READY_TIMEOUT;
        let mut login_since: Option<Instant> = None;
        let mut last_seen = String::new();
        while Instant::now() < deadline {
            if !self.is_current_run(run) {
                return "cancelled";
            }
            let media = self.adapter.view_media_state(view.view_id);
            if media.crashed {
                self.set_note_if_empty(format!("{} is not available", view.site.name));
                return "unavailable";
            }
            self.adapter.set_dictation_view_active(view.view_id, true);
            let probe = self
                .query_dictation(
                    view.view_id,
                    AutomationRequest::DictationProbe {
                        site: view.site.id.clone(),
                    },
                )
                .ok();
            if !self.is_current_run(run) {
                return "cancelled";
            }
            let seen = probe
                .as_ref()
                .map(|v| v.to_string())
                .unwrap_or_else(|| "no page yet".to_string());
            if seen != last_seen {
                last_seen = seen.clone();
                self.log(&format!("{} probe: {seen}", view.site.name));
            }
            let state = probe
                .as_ref()
                .and_then(|v| v.get("state"))
                .and_then(|v| v.as_str())
                .unwrap_or("loading");
            if state == "ready" {
                let current_url = probe
                    .as_ref()
                    .and_then(|v| v.get("url"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .or_else(|| {
                        let u = self.adapter.view_media_state(view.view_id).url;
                        (!u.is_empty()).then_some(u)
                    });
                view.home = current_url.clone();
                if let Some(stored) = self
                    .inner
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .views
                    .get_mut(&view.site.id)
                {
                    stored.home = current_url;
                }
                return "ready";
            }
            if state == "login" {
                let since = *login_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= LOGIN_SETTLE {
                    self.set_note_if_empty(format!("{} needs you signed in", view.site.name));
                    return "login";
                }
            } else {
                login_since = None;
            }
            std::thread::sleep(POLL_MS * 2);
        }
        if login_since.is_some() {
            self.set_note_if_empty(format!("{} needs you signed in", view.site.name));
            return "login";
        }
        self.set_note_if_empty(format!("{} is not available", view.site.name));
        "unavailable"
    }

    fn wait_for_microphone(&self, view: &DictationView, run: u64) -> &'static str {
        let since = Instant::now();
        let mut prompted = false;
        let mut prompt_gone: Option<Instant> = None;
        while self.is_current_run(run) {
            if self.has_microphone(view.view_id) {
                self.log(&format!("{} has the microphone", view.site.name));
                return "listening";
            }
            if self.adapter.has_microphone_prompt_for_view(view.view_id) {
                if !prompted {
                    self.log(&format!("{} asks for the microphone", view.site.name));
                    self.emit(
                        DictationPhase::Connecting,
                        Some(view.site.clone()),
                        format!("Allow {} to use the microphone", view.site.host()),
                        false,
                        true,
                    );
                }
                prompted = true;
                prompt_gone = None;
            } else if prompted {
                // Edge-case improvement: if the user explicitly clicked Block on the prompt, return refused right away.
                if self.adapter.view_media_state(view.view_id).microphone_blocked {
                    return "refused";
                }
                let gone = *prompt_gone.get_or_insert_with(Instant::now);
                if gone.elapsed() > REFUSED_AFTER {
                    return "refused";
                }
            } else if since.elapsed() > CONNECT_TIMEOUT {
                let probe = self
                    .query_dictation(
                        view.view_id,
                        AutomationRequest::DictationProbe {
                            site: view.site.id.clone(),
                        },
                    )
                    .ok();
                let signed_out = probe
                    .as_ref()
                    .and_then(|v| v.get("signedOut"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let state = probe
                    .as_ref()
                    .and_then(|v| v.get("state"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if signed_out || state == "login" {
                    self.set_note_if_empty(format!("{} needs you signed in", view.site.name));
                    return "login";
                }
                self.set_note_if_empty(format!("{} did not start listening", view.site.name));
                return "unavailable";
            }
            std::thread::sleep(POLL_MS);
        }
        "cancelled"
    }

    fn watch_microphone(self: &Arc<Self>, view: DictationView, run: u64) {
        let this = Arc::clone(self);
        std::thread::spawn(move || {
            let mut silent_ticks = 0u8;
            loop {
                std::thread::sleep(POLL_MS);
                let still_listening = {
                    let inner = this.inner.lock().unwrap_or_else(|e| e.into_inner());
                    inner.run == run && inner.phase == DictationPhase::Listening
                };
                if !still_listening {
                    return;
                }
                if !this.has_microphone(view.view_id) {
                    silent_ticks = silent_ticks.saturating_add(1);
                    if silent_ticks >= 2 {
                        this.emit(
                            DictationPhase::Finishing,
                            Some(view.site.clone()),
                            format!("{} is writing it down\u{2026}", view.site.name),
                            false,
                            false,
                        );
                        this.run_finish(&view, run, true);
                        return;
                    }
                } else {
                    silent_ticks = 0;
                }
            }
        });
    }

    fn run_finish(&self, view: &DictationView, run: u64, pressed: bool) {
        let stopped_at = Instant::now();
        let mut revoked = false;
        let mut off_at: Option<Instant> = None;
        let mut why = "timed out";
        while self.is_current_run(run) {
            let now = Instant::now();
            let live = self.has_microphone(view.view_id);
            if live {
                off_at = None;
                if !revoked && (!pressed || now.duration_since(stopped_at) > STOP_GRACE) {
                    self.log(&format!("{} still has the microphone: taking it", view.site.name));
                    self.revoke_microphone(view.view_id);
                    revoked = true;
                }
            } else {
                let turned_off = *off_at.get_or_insert(now);
                if turned_off == now {
                    self.log(&format!("{} let go of the microphone", view.site.name));
                }
                let (has_text, text_at) = {
                    let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                    (!inner.text.is_empty(), inner.text_at)
                };
                if has_text && now.duration_since(text_at.max(turned_off)) >= SETTLE {
                    why = "the text settled";
                    break;
                }
                if !has_text && now.duration_since(turned_off) >= NOTHING_HEARD {
                    why = "nothing was written";
                    break;
                }
            }
            if now.duration_since(stopped_at) >= FINISH_TIMEOUT {
                break;
            }
            std::thread::sleep(POLL_MS);
        }
        if !self.is_current_run(run) {
            return;
        }
        // Flush any trailing debounced text before clearing the site's box so nothing heard at the end is dropped.
        // Also ingest the synchronously returned final text directly so we never lose it to an async IPC race.
        if let Ok(data) = self.query_dictation(
            view.view_id,
            AutomationRequest::DictationFinish {
                site: view.site.id.clone(),
            },
        ) && let Some(final_text) = data.get("text").and_then(|v| v.as_str())
            && !final_text.is_empty()
        {
            self.receive_text(view.view_id, final_text);
        }
        // Brief yield so any unsolicited DictationText event posted just before DictationFinish lands on receive_text.
        std::thread::sleep(Duration::from_millis(30));

        let (heard, text_len) = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if inner.run != run {
                return;
            }
            inner.run = inner.run.wrapping_add(1);
            (!inner.text.is_empty(), inner.text.len())
        };
        self.log(&format!("finished: {why}; {text_len} characters"));
        self.end_session_without_finish_query();
        self.emit(
            DictationPhase::Idle,
            None,
            if heard {
                String::new()
            } else {
                format!("{} did not hear anything.", view.site.name)
            },
            !heard,
            false,
        );
    }

    /// A press that is no longer wanted: stops the site and revokes any microphone it still acquires within `RELEASE_AFTER`.
    fn release_view(self: &Arc<Self>, view: &DictationView, run: u64) {
        let still_owns = self
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .views
            .get(&view.site.id)
            .is_some_and(|v| v.run == run);
        if !still_owns {
            return;
        }
        self.cancel_page(view);
        self.adapter.dismiss_permission_prompts_for_view(view.view_id);
        let check = move |this: &Self, view_id: u64, site_id: &str| {
            let should_revoke = {
                let inner = this.inner.lock().unwrap_or_else(|e| e.into_inner());
                inner.views.get(site_id).is_some_and(|v| v.run == run)
                    && inner.active_view_id != Some(view_id)
                    && this.has_microphone(view_id)
            };
            if should_revoke {
                this.revoke_microphone(view_id);
            }
        };
        check(self, view.view_id, &view.site.id);
        let this = Arc::clone(self);
        let view_id = view.view_id;
        let site_id = view.site.id.clone();
        std::thread::spawn(move || {
            std::thread::sleep(RELEASE_AFTER);
            check(&this, view_id, &site_id);
        });
    }

    fn end_session(&self) {
        let view = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let view = inner
                .active_view_id
                .and_then(|vid| inner.views.values().find(|v| v.view_id == vid).cloned());
            inner.active_view_id = None;
            inner.active_site = None;
            inner.phase = DictationPhase::Idle;
            inner.prompting = false;
            view
        };
        if let Some(view) = view {
            if self.has_microphone(view.view_id) {
                self.revoke_microphone(view.view_id);
            }
            let _ = self.query_dictation(
                view.view_id,
                AutomationRequest::DictationFinish {
                    site: view.site.id.clone(),
                },
            );
            self.deactivate_view(view.view_id);
            self.adapter.dismiss_permission_prompts_for_view(view.view_id);
        }
    }

    fn end_session_without_finish_query(&self) {
        let view = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let view = inner
                .active_view_id
                .and_then(|vid| inner.views.values().find(|v| v.view_id == vid).cloned());
            inner.active_view_id = None;
            inner.active_site = None;
            inner.phase = DictationPhase::Idle;
            inner.prompting = false;
            view
        };
        if let Some(view) = view {
            if self.has_microphone(view.view_id) {
                self.revoke_microphone(view.view_id);
            }
            self.deactivate_view(view.view_id);
            self.adapter.dismiss_permission_prompts_for_view(view.view_id);
        }
    }

    fn deactivate_view(&self, view_id: u64) {
        let is_active = self.inner.lock().unwrap_or_else(|e| e.into_inner()).active_view_id == Some(view_id);
        if is_active || self.debug_enabled() {
            return;
        }
        self.adapter.set_dictation_view_active(view_id, false);
    }

    // ---------------------------------------------------------------------------------------------------------------
    // Hidden view management & site resolution
    // ---------------------------------------------------------------------------------------------------------------

    fn site_of(&self, id: &str) -> DictationSite {
        let model_site = self.core.model().chat_sites.iter().find(|s| s.id.0 == id).cloned();
        let builtin = builtin_chat_sites().into_iter().find(|s| s.id.0 == id);
        let chosen = model_site.or(builtin);
        if let Some(site) = chosen {
            let url = if site.id.0 == "gemini" && site.url.trim_end_matches('/') == "https://gemini.google.com" {
                "https://gemini.google.com/app".to_string()
            } else {
                site.url
            };
            DictationSite {
                id: site.id.0,
                name: site.name,
                url,
            }
        } else if id == "chatgpt" {
            DictationSite {
                id: "chatgpt".to_string(),
                name: "ChatGPT".to_string(),
                url: "https://chatgpt.com/".to_string(),
            }
        } else {
            DictationSite {
                id: "gemini".to_string(),
                name: "Gemini".to_string(),
                url: "https://gemini.google.com/app".to_string(),
            }
        }
    }

    fn ensure_view(&self, site: &DictationSite) -> Option<DictationView> {
        // Serialize concurrent callers (e.g. warmUp + start) for the same site so both reuse the one view.
        loop {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if !inner.making.contains(&site.id) {
                inner.making.insert(site.id.clone());
                break;
            }
            drop(inner);
            std::thread::sleep(Duration::from_millis(40));
        }

        let existing = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.views.get(&site.id).cloned()
        };

        let result = if let Some(view) = existing {
            let media = self.adapter.view_media_state(view.view_id);
            if media.crashed || view.site.url != site.url || !self.adapter.has_view(view.view_id) {
                self.log(&format!("{}: view changed or crashed, creating a new page", site.name));
                self.destroy_view(&site.id);
                self.create_view(site)
            } else if media.is_loading {
                self.log(&format!("{}: still loading, as it is", site.name));
                Some(view)
            } else if at_home(&view, &media.url) {
                self.log(&format!("{}: kept page, as it is ({})", site.name, media.url));
                Some(view)
            } else {
                self.log(&format!(
                    "{}: the page moved to {}, loading it again",
                    site.name, media.url
                ));
                {
                    let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(stored) = inner.views.get_mut(&site.id) {
                        stored.home = None;
                    }
                }
                self.adapter.navigate_auxiliary_view(view.view_id, &site.url);
                let mut reloaded = view;
                reloaded.home = None;
                Some(reloaded)
            }
        } else {
            self.create_view(site)
        };

        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .making
            .remove(&site.id);
        result
    }

    fn create_view(&self, site: &DictationSite) -> Option<DictationView> {
        let view_id = self.adapter.create_dictation_view(&site.url)?;
        let view = DictationView {
            site: site.clone(),
            view_id,
            home: None,
            run: 0,
        };
        self.log(&format!("{}: loading {} (view {})", site.name, site.url, view_id));
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .views
            .insert(site.id.clone(), view.clone());
        Some(view)
    }

    fn destroy_view(&self, site_id: &str) {
        let removed = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let view = inner.views.remove(site_id);
            if let Some(ref v) = view
                && inner.active_view_id == Some(v.view_id)
            {
                inner.active_view_id = None;
            }
            view
        };
        if let Some(view) = removed {
            self.adapter.destroy_auxiliary_view(view.view_id);
        }
    }

    // ---------------------------------------------------------------------------------------------------------------
    // Automation World & microphone helpers
    // ---------------------------------------------------------------------------------------------------------------

    fn query_dictation(&self, view_id: u64, request: AutomationRequest) -> Result<serde_json::Value, String> {
        match self
            .adapter
            .eval_automation_view_sync(view_id, request, QUERY_TIMEOUT)?
        {
            AutomationResponse::DictationResult { data } => Ok(data),
            AutomationResponse::Message { text } => Err(text),
            other => Err(format!("unexpected dictation response: {other:?}")),
        }
    }

    fn click_if_requested(&self, view_id: u64, data: &serde_json::Value) {
        if let (Some(x), Some(y)) = (
            data.get("click_x").and_then(|v| v.as_f64()),
            data.get("click_y").and_then(|v| v.as_f64()),
        ) {
            self.adapter.click_auxiliary_view_at(view_id, x, y);
        }
    }

    fn cancel_page(&self, view: &DictationView) {
        let live = self.has_microphone(view.view_id);
        if let Ok(data) = self.query_dictation(
            view.view_id,
            AutomationRequest::DictationCancel {
                site: view.site.id.clone(),
                live,
            },
        ) {
            self.click_if_requested(view.view_id, &data);
        }
    }

    fn has_microphone(&self, view_id: u64) -> bool {
        self.adapter.view_media_state(view_id).is_capturing_audio
    }

    fn revoke_microphone(&self, view_id: u64) {
        let _ = self.query_dictation(view_id, AutomationRequest::DictationRevoke);
    }

    fn is_current_run(&self, run: u64) -> bool {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).run == run
    }

    fn set_note_if_empty(&self, note: String) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.note.is_empty() {
            inner.note = note;
        }
    }

    fn emit(
        &self,
        phase: DictationPhase,
        site: Option<DictationSite>,
        message: String,
        warning: bool,
        prompting: bool,
    ) {
        let snapshot = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.phase = phase;
            inner.active_site = site.clone();
            inner.prompting = prompting;
            let debug_views = self.build_debug_views_locked(&inner);
            DictationStatusSnapshot {
                phase,
                site_id: site.as_ref().map(|s| s.id.clone()),
                site_name: site.as_ref().map(|s| s.name.clone()),
                message: message.clone(),
                warning,
                prompting,
                active_view_id: inner.active_view_id,
                debug_views,
            }
        };
        let shown = if message.is_empty() { "-" } else { &message };
        self.log(&format!("{}: {shown}", phase.as_str()));
        let _ = self.ui_tx.send_blocking(DictationUiEvent::State(snapshot));
    }

    fn publish_debug_snapshot(&self) {
        if !self.debug_enabled() {
            return;
        }
        let snapshot = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let debug_views = self.build_debug_views_locked(&inner);
            DictationStatusSnapshot {
                phase: inner.phase,
                site_id: inner.active_site.as_ref().map(|s| s.id.clone()),
                site_name: inner.active_site.as_ref().map(|s| s.name.clone()),
                message: String::new(),
                warning: false,
                prompting: inner.prompting,
                active_view_id: inner.active_view_id,
                debug_views,
            }
        };
        let _ = self.ui_tx.send_blocking(DictationUiEvent::State(snapshot));
    }

    fn build_debug_views_locked(&self, inner: &DictationInner) -> Vec<DictationDebugView> {
        if !self.debug_enabled() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for site_id in DICTATION_SITES {
            if let Some(view) = inner.views.get(site_id) {
                let state = if inner.active_view_id == Some(view.view_id) {
                    inner.phase.as_str().to_string()
                } else {
                    "kept".to_string()
                };
                let url = self.adapter.view_media_state(view.view_id).url;
                out.push(DictationDebugView {
                    site_id: view.site.id.clone(),
                    site_name: view.site.name.clone(),
                    view_id: view.view_id,
                    state,
                    url,
                });
            }
        }
        out
    }

    fn log(&self, line: &str) {
        if self.debug_enabled() {
            eprintln!("[zendia dictation] {line}");
        }
    }
}

/// Returns whether `ZENDIA_DICTATION_DEBUG` is enabled in the process environment.
pub fn env_dictation_debug() -> bool {
    std::env::var("ZENDIA_DICTATION_DEBUG")
        .ok()
        .is_some_and(|v| !v.is_empty() && v != "0" && !v.eq_ignore_ascii_case("false"))
}

/// Strips control characters except horizontal tab (`\t`) and line feed (`\n`), matching `withoutControls` in
/// `ZendiaWebChatDictation.sys.mjs`.
pub fn without_controls(text: &str) -> String {
    text.chars()
        .filter(|&ch| {
            let code = ch as u32;
            code == 9 || code == 10 || (code >= 32 && code != 127)
        })
        .collect()
}

/// Inserts `said` between `before` and `after` with smart single-space separation, matching `#onDictationText` in
/// `ZendiaAgentDock.sys.mjs`.
pub fn splice_dictated_text(before: &str, after: &str, text: &str) -> (String, usize, bool) {
    let said = text.trim();
    let heard = !said.is_empty();
    let space = |left: &str, right: &str| -> &'static str {
        if !left.is_empty()
            && !right.is_empty()
            && !left.ends_with(char::is_whitespace)
            && !right.starts_with(char::is_whitespace)
        {
            " "
        } else {
            ""
        }
    };
    let head = format!("{before}{}", space(before, said));
    let tail = if heard {
        format!("{}{after}", space(said, after))
    } else {
        after.to_string()
    };
    let cursor = head.len() + said.len();
    (format!("{head}{said}{tail}"), cursor, heard)
}

/// Formats a Vim key token like `<A-Space>` for user-facing labels (`Alt+Space`), matching `holdKeyLabel` in
/// `ZendiaAgentDock.sys.mjs`.
pub fn hold_key_label(token: &str) -> String {
    let trimmed = token.trim();
    let Some(inner) = trimmed.strip_prefix('<').and_then(|s| s.strip_suffix('>')) else {
        return trimmed.to_string();
    };
    let parts: Vec<&str> = inner.split('-').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return trimmed.to_string();
    }
    let mut out = Vec::with_capacity(parts.len());
    for (idx, part) in parts.iter().enumerate() {
        if idx + 1 < parts.len() {
            match *part {
                "C" | "c" => out.push("Ctrl".to_string()),
                "A" | "a" | "M" | "m" => out.push("Alt".to_string()),
                "S" | "s" => out.push("Shift".to_string()),
                "D" | "d" => out.push("Super".to_string()),
                other => out.push(other.to_string()),
            }
        } else {
            out.push((*part).to_string());
        }
    }
    out.join("+")
}

fn url_host(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?;
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

fn url_host_and_path(url: &str) -> Option<(String, String)> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let without_frag = rest.split(['?', '#']).next().unwrap_or(rest);
    let (authority, path) = match without_frag.find('/') {
        Some(idx) => (&without_frag[..idx], &without_frag[idx..]),
        None => (without_frag, "/"),
    };
    let host = authority.rsplit('@').next()?;
    if host.is_empty() {
        return None;
    }
    Some((host.to_ascii_lowercase(), path.to_string()))
}

fn normalize_home_path(host: &str, path: &str) -> String {
    // Google multi-account redirect: `/u/0/app` -> `/app` on `gemini.google.com`.
    if host == "gemini.google.com"
        && let Some(rest) = path.strip_prefix("/u/")
        && let Some((digits, tail)) = rest.split_once('/')
        && !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
    {
        return format!("/{tail}");
    }
    path.to_string()
}

fn at_home(view: &DictationView, current_url: &str) -> bool {
    if current_url.is_empty() || current_url == "about:blank" {
        return false;
    }
    let home_url = view.home.as_deref().unwrap_or(&view.site.url);
    match (url_host_and_path(current_url), url_host_and_path(home_url)) {
        (Some((at_host, at_path)), Some((home_host, home_path))) => {
            at_host == home_host
                && normalize_home_path(&at_host, &at_path) == normalize_home_path(&home_host, &home_path)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_controls_keeps_tab_newline_and_printable() {
        assert_eq!(without_controls("hi\x00\tthere\n\x07world\x7f!"), "hi\tthere\nworld!");
    }

    #[test]
    fn splice_dictated_text_inserts_smart_spaces() {
        let (out, cursor, heard) = splice_dictated_text("hello", "world", "  nice  ");
        assert_eq!(out, "hello nice world");
        assert_eq!(cursor, "hello nice".len());
        assert!(heard);

        let (out2, _, heard2) = splice_dictated_text("hello ", " world", "nice");
        assert_eq!(out2, "hello nice world");
        assert!(heard2);

        let (out3, _, heard3) = splice_dictated_text("hello", "world", "   ");
        assert_eq!(out3, "helloworld");
        assert!(!heard3);
    }

    #[test]
    fn hold_key_label_formats_vim_tokens() {
        assert_eq!(hold_key_label("<A-Space>"), "Alt+Space");
        assert_eq!(hold_key_label("<C-S-D>"), "Ctrl+Shift+D");
        assert_eq!(hold_key_label("<D-Space>"), "Super+Space");
    }

    #[test]
    fn at_home_compares_host_and_path_ignoring_query() {
        let view = DictationView {
            site: DictationSite {
                id: "gemini".to_string(),
                name: "Gemini".to_string(),
                url: "https://gemini.google.com/app".to_string(),
            },
            view_id: 1,
            home: Some("https://gemini.google.com/app".to_string()),
            run: 0,
        };
        assert!(at_home(&view, "https://gemini.google.com/app?hl=en"));
        assert!(at_home(&view, "https://gemini.google.com/u/0/app"));
        assert!(at_home(&view, "https://gemini.google.com/u/1/app?hl=en"));
        assert!(!at_home(&view, "https://gemini.google.com/app/123456"));
        assert!(!at_home(&view, "https://accounts.google.com/signin"));
        assert!(!at_home(&view, "about:blank"));
    }
}
