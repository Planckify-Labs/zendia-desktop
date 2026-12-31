/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Thin adapter bridging Ladybird's Hub messages and the browser core's tab model and commands.

mod devtools;
pub mod gamepads;
mod http_auth;
mod media;
mod notifications_geo;
mod page_requests;
mod passkeys;
mod platform_extras;
pub mod push;
pub mod translation;
pub(crate) mod web_apis;

pub use page_requests::{date_kind, rgba_of};
pub use passkeys::{
    choice_step as passkey_choice_step, message_step as passkey_message_step, pin_step as passkey_pin_step,
    security_key_step as passkey_security_key_step,
};

use crate::hub::{self, startup};
use hub_protocol::ipc_types::hub_server::messages as server;
use hub_protocol::*;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zendia_automation::{AutomationRequest, AutomationResponse};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::address_bar::SearchEngine;
use zendia_browser_core::commands::{Command, CommandError, CommandResult, MediaAction};
use zendia_browser_core::model::{FaviconImage, SessionHistoryBlob, Tab, TabId, TabKind, WindowId};
use zendia_browser_core::session_store::RestoredSession;
use zendia_browser_core::stub::StubBackend;
use zendia_browser_core::tab_source::{PointerEventKind, PointerStep, TabSource, TabUpdate, TouchStage};
use zendia_browser_core::vim_keys::{FieldEdit, VimCommand};

/// A screenshot answer: width, height and RGBA pixels.
pub type ScreenshotPixels = (u32, u32, Vec<u8>);

/// A page as [`HubTabAdapter::capture_page`] gives it.
pub enum PageCapture {
    Picture(ScreenshotPixels),
    /// A PDF or an SVG.
    Document(Vec<u8>),
}

/// What of a page to capture, in device pixels, and as what.
pub struct PageCaptureRequest {
    pub format: Compositing_PageCaptureFormat,
    /// `area` is measured from the corner of what is scrolled into view, not from the top of the document.
    pub from_the_viewport: bool,
    /// Everything there is when `None`. What lies outside the page is left out.
    pub area: Option<Gfx_IntRect>,
    /// The parts of the area that are the pages of a PDF; one page of all of it when empty.
    pub sheets: Vec<Gfx_IntRect>,
    pub grayscale: bool,
    /// The device pixels that one unit of an SVG is.
    pub device_pixels_per_unit: f32,
}

impl PageCaptureRequest {
    pub fn new(format: Compositing_PageCaptureFormat, area: Option<Gfx_IntRect>) -> Self {
        Self {
            format,
            from_the_viewport: false,
            area,
            sheets: Vec::new(),
            grayscale: false,
            device_pixels_per_unit: 1.0,
        }
    }
}

pub fn device_rect(x: u32, y: u32, width: u32, height: u32) -> Gfx_IntRect {
    let pixels = |value: u32| i32::try_from(value).unwrap_or(i32::MAX);
    Gfx_IntRect {
        x: pixels(x),
        y: pixels(y),
        width: pixels(width),
        height: pixels(height),
    }
}

/// The engine pictures at most 16,384 pixels a side at once (`Web::maximum_screenshot_dimension`), and leaves out
/// what is past them.
pub const WIDEST_CAPTURE: u32 = 16_384;
const MOST_ROWS_PER_CAPTURE: u32 = 8_192;
/// As large as a picture of a whole page may get (480 MB of RGBA).
const MOST_PIXELS_OF_A_PICTURE: u64 = 120_000_000;

struct QueuedPointerAction {
    view_id: u64,
    step: PointerStep,
    scale: f64,
}

/// How often pages draw, in millihertz: the display's refresh rate, or 60 under Settings' limit.
static PAGE_FRAME_RATE_MILLIHERTZ: AtomicU32 = AtomicU32::new(60_000);
/// Stable display ID reported by the host windowing system (0 means unknown / `None`).
static PAGE_DISPLAY_ID: AtomicU64 = AtomicU64::new(0);

/// How often pages draw, in frames per second.
pub fn page_frame_rate() -> f64 {
    PAGE_FRAME_RATE_MILLIHERTZ.load(Ordering::Relaxed) as f64 / 1000.0
}

/// Stable display ID for `CreateView` / `ViewSetDisplayMetadata`, when known.
pub fn page_display_id() -> Option<u64> {
    let id = PAGE_DISPLAY_ID.load(Ordering::Relaxed);
    (id != 0).then_some(id)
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
    /// The user said no when the page last asked for the microphone, or closed the question.
    pub microphone_refused: bool,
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
            Web_Permissions_PermissionName::Camera => "camera",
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
type WebChannelMessageSink = Arc<dyn Fn(u64, String, String, String, Option<String>, String, bool) + Send + Sync>;
type BeforeViewCreatedHook = Arc<dyn Fn() + Send + Sync>;

/// Bridges the Hub IPC connection to [`StubBackend`]: forwards core tab/navigation commands to the Hub and translates
/// Hub view events into core tab updates.
/// Fullscreen states waiting for their view's next viewport size ([`TabSource::set_view_is_fullscreen`]).
fn pending_viewport_fullscreen() -> &'static Mutex<HashMap<u64, bool>> {
    static PENDING: std::sync::OnceLock<Mutex<HashMap<u64, bool>>> = std::sync::OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Sends `view_id`'s waiting fullscreen state, if there is one: after its new viewport size, or when the wait ends.
pub fn flush_pending_viewport_fullscreen(view_id: u64) {
    let Some(is_fullscreen) = pending_viewport_fullscreen()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .remove(&view_id)
    else {
        return;
    };
    hub::connection().post_or_log(server::ViewSetIsFullscreen {
        view_id,
        is_fullscreen: if is_fullscreen {
            Web_ViewportIsFullscreen::Yes
        } else {
            Web_ViewportIsFullscreen::No
        },
    });
}

pub struct HubTabAdapter {
    core: Arc<StubBackend>,
    viewport: Mutex<ViewportState>,
    capabilities: Mutex<HashMap<u64, ViewCapabilities>>,
    view_media: Mutex<HashMap<u64, ViewMediaState>>,
    view_to_tab: Mutex<HashMap<u64, TabId>>,
    /// Recently closed `(TabId -> view_id)` mappings so multi-window `TabClosed` listeners clean up
    /// the exact Hub surface view even when `view_id != tab_id.0` (e.g. after discard+reload).
    closed_tab_views: Mutex<HashMap<TabId, u64>>,
    discarded_tabs: Mutex<HashMap<TabId, (Option<u64>, String)>>,
    restored_session_histories: Mutex<HashMap<TabId, SessionHistoryBlob>>,
    /// Navigations to an unloaded tab that wait for its restored history to finish loading: sent at once, the restore
    /// wins and the view stays on `about:blank`.
    loads_after_restore: Mutex<HashMap<u64, URL_URL>>,
    auxiliary_views: Mutex<HashSet<u64>>,
    dictation_views: Mutex<HashSet<u64>>,
    auxiliary_loading: Mutex<HashMap<u64, bool>>,
    embedder_focus_reported: Mutex<HashSet<u64>>,
    next_request_id: AtomicU64,
    /// Automation World requests sent without the runtime, kept until answered in case the page has none yet.
    automation_requests: Mutex<HashMap<u64, (u64, AutomationRequest, &'static str)>>,
    /// Synchronous callers (e.g. `AgentAdapter` tool invocations) waiting for a specific `request_id` reply.
    sync_automation_waiters: Mutex<HashMap<u64, (u64, std::sync::mpsc::Sender<AutomationResponse>)>>,
    /// Auxiliary views hosting sandboxed agent `ui_show` HTML pages, mapped to `(conversation_id, page_id)`.
    agent_ui_views: Mutex<HashMap<u64, (u64, String)>>,
    /// Timestamp of the last real native Freya pointer/key interaction on each auxiliary `agent_ui_views` view.
    /// Verified in Rust before executing privileged `AgentUiBridge` actions so untrusted JS cannot spoof clicks.
    agent_ui_last_interaction: Mutex<HashMap<u64, std::time::Instant>>,
    /// Active permission prompts requested by Hub views (`ViewRequestPermission`).
    pending_permission_prompts: Mutex<Vec<PendingPermissionPrompt>>,
    /// Screenshot tool captures: request id -> RGBA, or `None` when the Hub could not take it.
    screenshot_results: Mutex<HashMap<u64, Option<ScreenshotPixels>>>,
    /// Who waits for the captures of [`HubTabAdapter::capture_page`].
    page_captures: Mutex<HashMap<u64, std::sync::mpsc::Sender<Option<PageCapture>>>>,
    /// The screenshot tool's latest hover box: `(request number, box in viewport CSS pixels)`.
    element_box: Arc<Mutex<(u64, Option<[f32; 4]>)>>,
    /// Reactive UI observer notified whenever `pending_permission_prompts` changes.
    permission_prompts_observer: Mutex<Option<PermissionPromptsObserver>>,
    /// Sink receiving unsolicited `AutomationResponse::DictationText` pushes from hidden dictation views.
    dictation_text_sink: Mutex<Option<DictationTextSink>>,
    /// Sink receiving verified FxA `AutomationResponse::WebChannelToChrome` messages.
    webchannel_sink: Mutex<Option<WebChannelMessageSink>>,
    /// One-shot callback fired right before the first real Hub view is created so deferred extensions wake early.
    before_view_created_hook: Mutex<Option<BeforeViewCreatedHook>>,
    first_view_notified: AtomicBool,
    /// Configured FxA origin allowed to receive and send WebChannel messages.
    webchannel_origin: String,
    pointer_worker: Mutex<Option<std::sync::mpsc::Sender<QueuedPointerAction>>>,
    /// Maps WebContent `page_id` (from `ViewInstallBackingStores`) to its Hub `view_id` for web notification routing.
    page_to_view: Mutex<HashMap<u64, u64>>,
    /// Platform geolocation backend (`org.freedesktop.GeoClue2` on Linux).
    geolocation: Mutex<Option<Arc<dyn zendia_browser_core::geolocation::GeolocationBackend>>>,
    devtools: Mutex<devtools::DevToolsBridgeState>,
    media_state: Mutex<media::MediaAdapterState>,
    select_dropdown_requests: Mutex<HashMap<u64, u64>>,
    /// Current resolved dark-mode preference synced to Hub (`UiInfoChanged` + `ViewSetSystemTheme`).
    page_color_scheme_dark: AtomicBool,
}

impl HubTabAdapter {
    pub fn new(core: Arc<StubBackend>, device_pixel_ratio: f64) -> Self {
        // Seed the browser core with the search engine Ladybird's settings configured so result providers and
        // address_bar.submit use the user's real default engine.
        let s = startup();
        let custom_engines: Vec<SearchEngine> = s
            .settings
            .custom_search_engines
            .iter()
            .map(|(name, url, sug)| SearchEngine::new(name, url).with_suggestions_url(sug.clone()))
            .collect();
        core.feed_custom_search_engines(custom_engines);
        let engine = match s.settings.search_engine_name.as_deref() {
            Some(name) => {
                let mut eng = SearchEngine::new(name, &s.settings.search_url);
                if s.settings.search_suggestions_url.is_some() {
                    eng = eng.with_suggestions_url(s.settings.search_suggestions_url.clone());
                }
                eng
            }
            None => SearchEngine::from_url(&s.settings.search_url),
        };
        core.set_search_engine(engine);
        core.feed_devtools_initial_state(
            s.devtools_enabled,
            s.devtools_port,
            s.user_agent.clone(),
            s.navigator_compatibility_mode,
            s.scripting_enabled,
            s.blocks_pop_ups,
            s.settings.show_tab_performance_monitor,
        );
        if !s.crash_report_directory.as_os_str().is_empty() {
            core.feed_crash_report_directory(s.crash_report_directory.clone());
        }
        Self {
            core,
            viewport: Mutex::new(ViewportState {
                size: (0, 0),
                device_pixel_ratio,
            }),
            capabilities: Mutex::new(HashMap::new()),
            view_media: Mutex::new(HashMap::new()),
            view_to_tab: Mutex::new(HashMap::new()),
            closed_tab_views: Mutex::new(HashMap::new()),
            discarded_tabs: Mutex::new(HashMap::new()),
            loads_after_restore: Mutex::new(HashMap::new()),
            restored_session_histories: Mutex::new(HashMap::new()),
            auxiliary_views: Mutex::new(HashSet::new()),
            dictation_views: Mutex::new(HashSet::new()),
            auxiliary_loading: Mutex::new(HashMap::new()),
            embedder_focus_reported: Mutex::new(HashSet::new()),
            next_request_id: AtomicU64::new(1),
            automation_requests: Mutex::new(HashMap::new()),
            sync_automation_waiters: Mutex::new(HashMap::new()),
            agent_ui_views: Mutex::new(HashMap::new()),
            agent_ui_last_interaction: Mutex::new(HashMap::new()),
            pending_permission_prompts: Mutex::new(Vec::new()),
            screenshot_results: Mutex::new(HashMap::new()),
            page_captures: Mutex::new(HashMap::new()),
            element_box: Arc::new(Mutex::new((0, None))),
            permission_prompts_observer: Mutex::new(None),
            dictation_text_sink: Mutex::new(None),
            webchannel_sink: Mutex::new(None),
            before_view_created_hook: Mutex::new(None),
            first_view_notified: AtomicBool::new(false),
            webchannel_origin: zendia_sync_protocol::SyncEndpoints::from_env().webchannel_origin(),
            pointer_worker: Mutex::new(None),
            page_to_view: Mutex::new(HashMap::new()),
            geolocation: Mutex::new(None),
            devtools: Mutex::new(devtools::DevToolsBridgeState::default()),
            media_state: Mutex::new(media::MediaAdapterState::default()),
            select_dropdown_requests: Mutex::new(HashMap::new()),
            page_color_scheme_dark: AtomicBool::new(
                crate::ui::liquid_glass::GlassAppearance::cached_desktop_prefers_dark()
                    .flatten()
                    .unwrap_or(false),
            ),
        }
    }

    pub fn set_select_dropdown_request_id(&self, view_id: u64, request_id: u64) {
        self.select_dropdown_requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(view_id, request_id);
    }

    pub fn set_before_view_created_hook(&self, hook: BeforeViewCreatedHook) {
        *self
            .before_view_created_hook
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(hook);
    }

    fn notify_before_view_created(&self) {
        if !self.first_view_notified.swap(true, Ordering::SeqCst)
            && let Some(hook) = self
                .before_view_created_hook
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone()
        {
            hook();
        }
    }

    /// Tells the engine the window holds the pointer that the view's page asked to lock, so the page gets its lock.
    pub fn did_capture_pointer(&self, view_id: u64) {
        hub::connection().post_or_log(server::ViewDidCapturePointer { view_id });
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

    /// Re-applies the search engine configured in Hub's `Settings.json` (including custom engines and
    /// `suggestionsUrl`) so onboarding's default engine cannot clobber an explicit Hub configuration.
    pub fn sync_startup_search_engine(&self) {
        let s = startup();
        if let Some(name) = s.settings.search_engine_name.as_deref() {
            let mut eng = SearchEngine::new(name, &s.settings.search_url);
            if s.settings.search_suggestions_url.is_some() {
                eng = eng.with_suggestions_url(s.settings.search_suggestions_url.clone());
            }
            self.core.set_search_engine(eng);
        }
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
                (Web_Permissions_PermissionName::Camera, SitePermissionKind::Camera),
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
            self.core.feed_tab_device_usage(
                self.tab_id_for_view(view_id),
                Some(state.uses_camera_indicator_visible),
                Some(state.is_capturing_audio || state.uses_microphone_indicator_visible),
                None,
                Some(state.uses_location_indicator_visible),
            );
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
            || self.has_pip_view(view_id)
    }

    /// Takes an Automation World reply from the Hub's embedder channel. A document that has no runtime yet gets the
    /// request again with it; replies for synchronous waiters go straight to the waiter; horizontal scrollability
    /// probes return `Some((probe_id, can_scroll))` for the UI's gesture pipeline; any other answer goes to core.
    pub fn on_embedder_reply(
        self: &Arc<Self>,
        view_id: u64,
        request_id: u64,
        result_json: &str,
    ) -> Option<(u64, bool)> {
        let request = self
            .automation_requests
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&request_id);
        let waiter = self
            .sync_automation_waiters
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&request_id)
            .map(|(_, tx)| tx);
        let response = match zendia_automation::parse_response(result_json) {
            Ok(response) => response,
            Err(error) => {
                eprintln!("zendia: unreadable automation reply: {error}");
                if let Some(tx) = waiter {
                    let _ = tx.send(AutomationResponse::Message {
                        text: format!("unreadable automation reply: {error}"),
                    });
                }
                return None;
            }
        };
        if response == AutomationResponse::NeedRuntime {
            if let Some((view_id, request, world)) = request {
                self.post_automation_in_world(view_id, request, true, waiter, world);
            }
            return None;
        }
        if let Some(tx) = waiter {
            let _ = tx.send(response);
            return None;
        }
        if let AutomationResponse::HorizontalScrollability { probe_id, can_scroll } = response {
            return Some((probe_id, can_scroll));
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
            return None;
        }
        if let AutomationResponse::WebChannelToChrome {
            origin,
            channel_id,
            command,
            message_id,
            data_json,
        } = response
        {
            let tab_id = self.tab_id_for_view(view_id);
            let is_private = self.core.model().private_tabs.contains(&tab_id);
            if let Some(sink) = self
                .webchannel_sink
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .as_ref()
            {
                sink(tab_id.0, origin, channel_id, command, message_id, data_json, is_private);
            }
            return None;
        }
        if matches!(response, AutomationResponse::EditableFocus { .. }) {
            self.embedder_focus_reported
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .insert(view_id);
        }
        let mut response = response;
        if let AutomationResponse::AgentUiBridge {
            ref mut conversation_id,
            ref mut page_id,
            ref action,
            ..
        } = response
        {
            let Some((trusted_cid, trusted_pid)) = self
                .agent_ui_views
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .get(&view_id)
                .cloned()
            else {
                // Only registered sandboxed `ui_show` auxiliary views may invoke `AgentUiBridge`.
                return None;
            };
            // Bind to the trusted conversation/page metadata recorded when the view was created.
            *conversation_id = trusted_cid;
            *page_id = Some(trusted_pid);
            if action != "height" {
                const BRIDGE_GESTURE_WINDOW: std::time::Duration = std::time::Duration::from_millis(2500);
                let has_recent_gesture = {
                    let mut guard = self
                        .agent_ui_last_interaction
                        .lock()
                        .unwrap_or_else(|error| error.into_inner());
                    match guard.remove(&view_id) {
                        Some(at) => at.elapsed() <= BRIDGE_GESTURE_WINDOW,
                        None => false,
                    }
                };
                if !has_recent_gesture {
                    return None;
                }
            }
        }
        let is_captcha_gone = matches!(response, AutomationResponse::CaptchaWatchGone { .. });
        let tab_id = self.tab_id_for_view(view_id);
        self.core.feed_automation_response(tab_id, response.clone());
        if is_captcha_gone && self.core.has_pending_captcha_drops() {
            let core = Arc::clone(&self.core);
            let _ = std::thread::Builder::new()
                .name("zendia-captcha-drop-sweep".to_string())
                .spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(
                        zendia_browser_core::captcha::REPLACE_WAIT_MS + 50,
                    ));
                    core.sweep_expired_captcha_drops();
                });
        }
        self.on_media_automation_event(view_id, &response);
        None
    }

    /// Asynchronously asks `view_id`'s Automation World whether the element chain at `(x, y)` CSS pixels can scroll
    /// horizontally in the swipe direction (`delta_x > 0` = Back / scroll left, `delta_x < 0` = Forward / scroll right).
    pub fn probe_horizontal_scrollability(&self, view_id: u64, probe_id: u64, x: f64, y: f64, delta_x: f64) -> bool {
        if !self.has_view(view_id) {
            return false;
        }
        self.post_automation_with_waiter(
            view_id,
            AutomationRequest::CanHorizontalScroll {
                probe_id,
                x,
                y,
                delta_x,
            },
            false,
            None,
        )
        .is_some()
    }

    /// Resets per-document state when `view_id` begins loading a new document (`MD-02`, `MD-03`).
    pub fn on_load_start(&self, view_id: u64) {
        self.embedder_focus_reported
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        self.sync_automation_waiters
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .retain(|_, (vid, _)| *vid != view_id);
        self.automation_requests
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .retain(|_, (vid, _, _)| *vid != view_id);
        let tab_id = self.tab_id_for_view(view_id);
        self.clear_view_media_tracking(view_id, tab_id);
        self.core.feed_tab_media_stopped(tab_id, false);
        self.core.feed_tab_load_started(tab_id);
        self.core.on_tab_navigated(tab_id, None);
    }

    /// Eagerly installs the Automation World runtime once `view_id` finishes loading so focus, scroll, resize, and
    /// copy listeners are active before the first vim command (`INS-02`, `JMP-04`, `SL-02`, `YNK-02`), and installs
    /// the `window.zendia` bridge on sandboxed agent `ui_show` auxiliary views.
    pub fn on_load_finish(&self, view_id: u64) {
        self.core.feed_tab_load_finished(self.tab_id_for_view(view_id));
        self.on_load_finish_translation(view_id);
        if crate::page_a11y::is_screen_reader_active() && self.has_view(view_id) && !self.has_pip_view(view_id) {
            hub::connection().post_or_log(server::ViewRequestAccessibilityTree { view_id });
        }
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
            // Hidden dictation views run only dictation probes/actions, never vim or challenge page watchers.
            return;
        }
        if self.has_view(view_id) && !self.has_pip_view(view_id) {
            // Send the 518 KB Automation World runtime once on `Init`; the immediately following
            // configuration/probe messages run in the same world (with transparent `NeedRuntime` retry).
            self.post_automation(view_id, AutomationRequest::Init { watch_mutations: false }, true);
            self.post_automation(view_id, self.glance_config(), false);
            self.post_automation(view_id, self.download_keys_config(), false);
            self.post_automation(view_id, self.pip_config(), false);
            // The site panel shows its reader button only on pages that can be read in reader view.
            self.post_automation(view_id, AutomationRequest::ReaderableCheck, false);
            // The password manager watches the page's login forms: it fills, offers and saves logins.
            if !self.is_auxiliary_view(view_id) {
                self.post_automation(view_id, AutomationRequest::LoginWatch, false);
                self.post_automation(view_id, AutomationRequest::MediaSnapshot, false);
                let url_now = self
                    .view_media
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&view_id)
                    .map(|m| m.url.clone())
                    .unwrap_or_default();
                self.maybe_install_webchannel(view_id, &url_now, false);
            }
        }
    }

    /// Registers the handler receiving verified FxA `WebChannelToChrome` messages from the Automation World.
    pub fn set_webchannel_sink(&self, sink: WebChannelMessageSink) {
        *self.webchannel_sink.lock().unwrap_or_else(|e| e.into_inner()) = Some(sink);
    }

    /// Sends a Chrome -> Content FxA WebChannel reply to `tab_id` (only when origin still matches).
    pub fn post_webchannel_to_content(
        &self,
        tab_id: u64,
        allowed_origin: String,
        channel_id: String,
        message_json: String,
    ) {
        if let Some(view_id) = self.view_id_for_tab_opt(TabId(tab_id)) {
            self.post_automation(
                view_id,
                AutomationRequest::WebChannelToContent {
                    allowed_origin,
                    channel_id,
                    message_json,
                },
                false,
            );
        }
    }

    fn maybe_install_webchannel(&self, view_id: u64, url: &str, with_runtime: bool) {
        if self.is_auxiliary_view(view_id) {
            return;
        }
        let tab_id = self.tab_id_for_view(view_id);
        if self.core.model().private_tabs.contains(&tab_id) {
            return;
        }
        let Ok(parsed) = url::Url::parse(url) else {
            return;
        };
        let origin = parsed.origin().ascii_serialization();
        if origin != self.webchannel_origin {
            return;
        }
        self.post_automation(
            view_id,
            AutomationRequest::InstallWebChannel {
                allowed_origin: origin,
                channel_id: zendia_sync_protocol::FXA_WEBCHANNEL_ID.to_string(),
            },
            with_runtime,
        );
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
            self.post_automation(view_id, request.clone(), false);
        }
    }

    /// Tells every tab's page the Glance key, after the Glance settings changed.
    pub fn push_glance_config(&self) {
        let request = self.glance_config();
        let views: Vec<u64> = self.core.model().tabs.iter().filter_map(|tab| tab.view_id).collect();
        for view_id in views {
            self.post_automation(view_id, request.clone(), false);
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
                self.automation_requests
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

    /// Has the Hub picture a page, or write it as a document, and waits for it. Not for the UI thread.
    pub fn capture_page(
        &self,
        view_id: u64,
        request: PageCaptureRequest,
        timeout: Duration,
    ) -> Result<PageCapture, String> {
        static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);
        let request_id = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = std::sync::mpsc::channel();
        let captures = || self.page_captures.lock().unwrap_or_else(|error| error.into_inner());
        captures().insert(request_id, sender);
        hub::connection().post_or_log(server::ZendiaCapturePage {
            view_id,
            request_id,
            format: request.format,
            from_the_viewport: request.from_the_viewport,
            area: request.area,
            sheets: request.sheets,
            grayscale: request.grayscale,
            device_pixels_per_unit: request.device_pixels_per_unit,
        });
        let answer = receiver.recv_timeout(timeout);
        captures().remove(&request_id);
        match answer {
            Ok(Some(capture)) => Ok(capture),
            Ok(None) => Err("The page could not be captured".to_string()),
            Err(_) => Err("The page took too long to be captured".to_string()),
        }
    }

    /// The Hub's answer to [`Self::capture_page`].
    pub fn on_page_captured(&self, request_id: u64, capture: Option<PageCapture>) {
        let waiting = self
            .page_captures
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&request_id);
        if let Some(waiting) = waiting {
            let _ = waiting.send(capture);
        }
    }

    /// Pictures rows of a page `width` device pixels wide, from the top of its document, in parts that the engine
    /// takes. Fewer rows than `count` come back where the page ends before them.
    pub fn capture_rows(&self, view_id: u64, width: u32, top: u32, count: u32) -> Result<ScreenshotPixels, String> {
        let mut rows = (0, 0, Vec::new());
        while rows.1 < count {
            let part = (count - rows.1).min(MOST_ROWS_PER_CAPTURE);
            let area = device_rect(0, top + rows.1, width, part);
            let capture = self.capture_page(
                view_id,
                PageCaptureRequest::new(Compositing_PageCaptureFormat::Bitmap, Some(area)),
                Duration::from_secs(60),
            )?;
            let PageCapture::Picture((part_width, part_height, pixels)) = capture else {
                return Err("The page came as a document in place of a picture".to_string());
            };
            if rows.1 > 0 && part_width != rows.0 {
                return Err("The page changed while it was pictured".to_string());
            }
            rows.0 = part_width;
            rows.1 += part_height;
            if rows.2.is_empty() {
                rows.2 = pixels;
            } else {
                rows.2.extend_from_slice(&pixels);
            }
            if part_height < part {
                break;
            }
        }
        Ok(rows)
    }

    /// Pictures a whole page, however tall it is.
    pub fn capture_whole_page(&self, view_id: u64) -> Result<ScreenshotPixels, String> {
        const ROWS: u32 = MOST_ROWS_PER_CAPTURE - 1;
        let mut whole: ScreenshotPixels = (0, 0, Vec::new());
        loop {
            // One row more than is kept says whether the page goes on.
            let (width, height, mut pixels) = self.capture_rows(view_id, WIDEST_CAPTURE, whole.1, ROWS + 1)?;
            if whole.1 > 0 && width != whole.0 {
                return Err("The page changed while it was pictured".to_string());
            }
            let goes_on = height > ROWS;
            let kept = height.min(ROWS);
            pixels.truncate(width as usize * kept as usize * 4);
            whole.0 = width;
            whole.1 += kept;
            if whole.2.is_empty() {
                whole.2 = pixels;
            } else {
                whole.2.extend_from_slice(&pixels);
            }
            if !goes_on {
                return Ok(whole);
            }
            if u64::from(whole.0) * u64::from(whole.1) > MOST_PIXELS_OF_A_PICTURE {
                return Err("The page is too tall for a picture. Save it as SVG or PDF".to_string());
            }
        }
    }

    /// Pictures what is scrolled into view of a page.
    pub fn capture_visible(&self, view_id: u64) -> Result<ScreenshotPixels, String> {
        let request = PageCaptureRequest {
            from_the_viewport: true,
            ..PageCaptureRequest::new(Compositing_PageCaptureFormat::Bitmap, None)
        };
        match self.capture_page(view_id, request, Duration::from_secs(20))? {
            PageCapture::Picture(picture) => Ok(picture),
            PageCapture::Document(_) => Err("The page came as a document in place of a picture".to_string()),
        }
    }

    /// Writes a page as SVG: `area` of the viewport in device pixels, or the whole page.
    pub fn capture_svg(
        &self,
        view_id: u64,
        area: Option<Gfx_IntRect>,
        from_the_viewport: bool,
    ) -> Result<Vec<u8>, String> {
        let request = PageCaptureRequest {
            from_the_viewport,
            device_pixels_per_unit: self.viewport().1 as f32,
            ..PageCaptureRequest::new(Compositing_PageCaptureFormat::Svg, area)
        };
        match self.capture_page(view_id, request, Duration::from_secs(120))? {
            PageCapture::Document(svg) => Ok(svg),
            PageCapture::Picture(_) => Err("The page came as a picture in place of SVG".to_string()),
        }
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
        self.core.feed_engine_permission_defaults(settings.permission_defaults);
        self.core.feed_engine_privacy_snapshot(settings.privacy_snapshot);
        self.core.feed_engine_website_scheme(settings.website_scheme);
        let custom_engines: Vec<SearchEngine> = settings
            .custom_search_engines
            .iter()
            .map(|(name, url, sug)| SearchEngine::new(name, url).with_suggestions_url(sug.clone()))
            .collect();
        self.core.feed_custom_search_engines(custom_engines);
        if let Some(name) = settings.search_engine_name.as_deref() {
            let mut eng = SearchEngine::new(name, &settings.search_url);
            if settings.search_suggestions_url.is_some() {
                eng = eng.with_suggestions_url(settings.search_suggestions_url.clone());
            }
            self.core.set_search_engine(eng);
        }
        self.core
            .feed_performance_monitor_setting(settings.show_tab_performance_monitor);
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

    /// Records a `ViewRequestPermission` prompt from Hub and notifies the core and UI overlay.
    pub fn on_request_permission(&self, view_id: u64, answer_id: u64, request: WebView_PermissionPromptRequest) {
        let is_dictation = self.is_dictation_view(view_id);
        let tab_id = (!self.is_auxiliary_view(view_id)).then(|| self.tab_id_for_view(view_id));
        let is_private = tab_id.is_some_and(|tid| self.core.model().private_tabs.contains(&tid));
        let core_prompt = notifications_geo::build_core_permission_prompt(
            view_id,
            answer_id,
            &request,
            tab_id,
            is_private,
            is_dictation,
        );
        let is_microphone = request.name == Web_Permissions_PermissionName::Microphone;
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
        if is_microphone
            && let Some(media) = self
                .view_media
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .get_mut(&view_id)
        {
            media.microphone_refused = false;
        }
        self.core.feed_permission_prompt(core_prompt);
        self.notify_permission_prompts_with(snapshot);
    }

    /// Removes a cancelled permission prompt (`ViewCancelPermissionPrompt`) from Hub.
    pub fn on_cancel_permission_prompt(&self, view_id: u64, request: &WebView_PermissionPromptRequest) {
        let kind = notifications_geo::prompt_kind_from_hub(request.name);
        let origin = notifications_geo::serialize_hub_origin(&request.top_level_origin);
        self.core.feed_permission_prompt_cancelled(
            view_id,
            Some(kind),
            (!origin.is_empty()).then_some(origin.as_str()),
        );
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

    /// Tells Hub which camera or microphone the user chose in a prompt (`ViewDidChoosePermissionPromptDevice`).
    pub fn choose_permission_prompt_device(&self, view_id: u64, answer_id: u64, device_id: &str) {
        let request = self
            .pending_permission_prompts
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
            .find(|p| p.view_id == view_id && p.answer_id == answer_id)
            .map(|p| p.request.clone());
        let Some(request) = request else {
            return;
        };
        // Only a device the engine offered is chosen (the microphone list may be the system's own).
        if !request.devices.iter().any(|device| device.id.0 == device_id.as_bytes()) {
            return;
        }
        hub::connection().post_or_log(server::ViewDidChoosePermissionPromptDevice {
            view_id,
            request,
            device_id: libipc_rust::wire::ByteString(device_id.as_bytes().to_vec()),
        });
    }

    /// Sends the user's permission prompt answer to Hub (`ViewAnswerPermissionRequest`) and removes the prompt.
    pub fn answer_permission_prompt(&self, view_id: u64, answer_id: u64, outcome: Web_Permissions_PromptOutcome) {
        let (snapshot, was_microphone) = {
            let mut list = self
                .pending_permission_prompts
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let Some(index) = list
                .iter()
                .position(|p| p.view_id == view_id && p.answer_id == answer_id)
            else {
                return;
            };
            let removed = list.remove(index);
            (
                list.clone(),
                removed.request.name == Web_Permissions_PermissionName::Microphone,
            )
        };
        if was_microphone {
            let mut media = self.view_media.lock().unwrap_or_else(|error| error.into_inner());
            media.entry(view_id).or_default().microphone_refused = !matches!(
                outcome,
                Web_Permissions_PromptOutcome::AllowAlways | Web_Permissions_PromptOutcome::AllowOnce
            );
        }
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
        self.core.feed_permission_prompt_cancelled(view_id, None, None);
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
        match indicator {
            WebView_TabIndicator::UsingCamera => {
                if !self.is_auxiliary_view(view_id) {
                    self.core
                        .feed_tab_device_usage(self.tab_id_for_view(view_id), Some(visible), None, None, None);
                }
            }
            WebView_TabIndicator::UsingMicrophone => {
                {
                    let mut media = self.view_media.lock().unwrap_or_else(|error| error.into_inner());
                    media.entry(view_id).or_default().uses_microphone_indicator = visible;
                }
                if !self.is_auxiliary_view(view_id) {
                    self.core
                        .feed_tab_device_usage(self.tab_id_for_view(view_id), None, Some(visible), None, None);
                }
            }
            WebView_TabIndicator::UsingLocation => {
                if !self.is_auxiliary_view(view_id) {
                    self.core
                        .feed_tab_device_usage(self.tab_id_for_view(view_id), None, None, None, Some(visible));
                }
            }
            WebView_TabIndicator::PlayingAudio => {
                self.on_audio_indicator_changed(view_id, visible);
            }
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
        let tab_id = self.tab_id_for_view(view_id);
        self.core
            .feed_tab_device_usage(tab_id, Some(false), Some(false), Some(false), Some(false));
        self.core.feed_permission_prompt_cancelled(view_id, None, None);
        self.clear_view_media_tracking(view_id, tab_id);
        self.core.feed_tab_media_stopped(tab_id, false);
        self.core.feed_engine_wake_lock(view_id, false);
        self.core.feed_tab_load_crashed(tab_id);
        // NB: Whatever the crashed page asked has nobody left to answer.
        self.core.feed_page_dialogs_dropped(tab_id);
        self.core.feed_passkey_prompt_dropped(tab_id);
        self.core.feed_http_auth_view_gone(view_id, tab_id);
        self.page_requests_view_gone(view_id);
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

    /// Sets display identity and how often pages draw, in frames per second, and tells every open view (new views start at it).
    pub fn set_display_metadata(&self, display_id: Option<u64>, frames_per_second: f64) {
        if !frames_per_second.is_finite() || frames_per_second < 1.0 {
            return;
        }
        let millihertz = (frames_per_second * 1000.0).round() as u32;
        let next_display_id = display_id.unwrap_or(0);
        let prev_rate = PAGE_FRAME_RATE_MILLIHERTZ.swap(millihertz, Ordering::Relaxed);
        let prev_display_id = if display_id.is_some() {
            PAGE_DISPLAY_ID.swap(next_display_id, Ordering::Relaxed)
        } else {
            PAGE_DISPLAY_ID.load(Ordering::Relaxed)
        };
        if prev_rate == millihertz && (display_id.is_none() || prev_display_id == next_display_id) {
            return;
        }
        let effective_display_id = page_display_id();
        let mut views: HashSet<u64> = self.core.model().tabs.iter().filter_map(|tab| tab.view_id).collect();
        views.extend(
            self.auxiliary_views
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .copied(),
        );
        views.extend(
            self.dictation_views
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .copied(),
        );
        views.extend(
            self.agent_ui_views
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .keys()
                .copied(),
        );
        let hub = hub::connection();
        for view_id in views {
            hub.post_or_log(server::ViewSetDisplayMetadata {
                view_id,
                display_id: effective_display_id,
                maximum_frames_per_second: frames_per_second,
                high_dynamic_range_headroom: None,
            });
        }
    }

    /// Whether web views currently prefer the dark color scheme (`prefers-color-scheme: dark`).
    pub fn page_color_scheme_is_dark(&self) -> bool {
        self.page_color_scheme_dark.load(Ordering::Acquire)
    }

    /// Propagates the resolved browser theme (`is_dark`) to Hub (`interface_color_scheme` / `prefers-color-scheme` /
    /// CSS `color-scheme`) and updates `Gfx::SystemTheme` (`IsDark`) on every live web view.
    pub fn set_page_color_scheme(&self, is_dark: bool) {
        self.page_color_scheme_dark.store(is_dark, Ordering::Release);
        let scheme = if is_dark {
            Web_CSS_PreferredColorScheme::Dark
        } else {
            Web_CSS_PreferredColorScheme::Light
        };
        hub::update_ui_info(|info| {
            if info.interface_color_scheme == scheme {
                return false;
            }
            info.interface_color_scheme = scheme;
            true
        });

        let mut views: HashSet<u64> = self.core.model().tabs.iter().filter_map(|tab| tab.view_id).collect();
        views.extend(
            self.auxiliary_views
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .copied(),
        );
        views.extend(
            self.dictation_views
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .copied(),
        );
        views.extend(
            self.agent_ui_views
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .keys()
                .copied(),
        );
        let theme = crate::page_style::system_theme(is_dark);
        let hub = hub::connection();
        for view_id in views {
            hub.post_or_log(server::ViewSetSystemTheme {
                view_id,
                theme: theme.clone(),
            });
        }
    }

    /// Sets how often pages draw, in frames per second, and tells every open view (new views start at it).
    pub fn set_page_frame_rate(&self, frames_per_second: f64) {
        self.set_display_metadata(None, frames_per_second);
    }

    /// Creates a hidden auxiliary Hub view for speech-to-text dictation (`440×620`, matching `.zendia-dictation-browser`).
    pub fn create_dictation_view(&self, url: &str) -> Option<u64> {
        self.notify_before_view_created();
        let (_, device_pixel_ratio) = self.viewport();
        let dpr = if device_pixel_ratio > 0.0 {
            device_pixel_ratio
        } else {
            1.0
        };
        let is_dark = self.page_color_scheme_is_dark();
        let hub = hub::connection();
        let created = match hub.send_sync(server::CreateView {
            request: Hub_NewViewRequest {
                is_private: WebView_IsPrivate::No,
                device_pixel_ratio: dpr,
                maximum_frames_per_second: page_frame_rate(),
                display_id: page_display_id(),
                high_dynamic_range_headroom: None,
                system_theme: crate::page_style::system_theme(is_dark),
                screen_rects: None,
                owner_view_id: None,
                page_host_id: None,
                websites_prefer_dark: is_dark,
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
        self.set_up_view(view_id, false);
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

    /// Creates a hidden view with nothing in it, which hears the user for the site at `url` while its page loads. That
    /// takes the user's permission for the site.
    pub fn create_listening_view(&self, url: &str) -> Option<u64> {
        self.notify_before_view_created();
        let is_dark = self.page_color_scheme_is_dark();
        let hub = hub::connection();
        let created = match hub.send_sync(server::CreateView {
            request: Hub_NewViewRequest {
                is_private: WebView_IsPrivate::No,
                device_pixel_ratio: 1.0,
                maximum_frames_per_second: page_frame_rate(),
                display_id: page_display_id(),
                high_dynamic_range_headroom: None,
                system_theme: crate::page_style::system_theme(is_dark),
                screen_rects: None,
                owner_view_id: None,
                page_host_id: None,
                websites_prefer_dark: is_dark,
                is_tab: false,
            },
        }) {
            Ok(created) => created,
            Err(error) => {
                eprintln!("zendia: Unable to create the page that listens: {error}");
                return None;
            }
        };
        self.auxiliary_views
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(created.view_id);
        self.set_up_view(created.view_id, false);
        hub.post_or_log(server::ZendiaListenForSite {
            view_id: created.view_id,
            url: url.to_string().into(),
        });
        Some(created.view_id)
    }

    /// Creates a hidden view that loads `html` at `width_css` × `height_css` CSS pixels and `dpr` device pixels each:
    /// the print dialog's copy of a page, laid out at the paper's width.
    pub fn create_print_view(&self, html: String, width_css: f64, height_css: f64, dpr: f64) -> Option<u64> {
        self.notify_before_view_created();
        let hub = hub::connection();
        let created = match hub.send_sync(server::CreateView {
            request: Hub_NewViewRequest {
                is_private: WebView_IsPrivate::No,
                device_pixel_ratio: dpr,
                maximum_frames_per_second: page_frame_rate(),
                display_id: page_display_id(),
                high_dynamic_range_headroom: None,
                // NB: Paper is light: the copy is drawn in the light scheme whatever the window's is.
                system_theme: crate::page_style::system_theme(false),
                screen_rects: None,
                owner_view_id: None,
                page_host_id: None,
                websites_prefer_dark: false,
                is_tab: false,
            },
        }) {
            Ok(created) => created,
            Err(error) => {
                eprintln!("zendia: Unable to create the print view: {error}");
                return None;
            }
        };
        let view_id = created.view_id;
        self.auxiliary_views
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(view_id);
        self.set_up_view(view_id, false);
        self.set_print_view_size(view_id, width_css, height_css, dpr);
        // NB: A view that is not visible does not render, and the print copy must be pictured.
        hub.post_or_log(server::ViewSetSystemVisibilityState {
            view_id,
            visibility_state: Web_HTML_VisibilityState::Visible,
        });
        self.record_capabilities(view_id, &created.state);
        hub.post_or_log(server::ViewLoadHtml {
            view_id,
            html: libipc_rust::wire::ByteString(html.into_bytes()),
        });
        Some(view_id)
    }

    pub fn set_print_view_size(&self, view_id: u64, width_css: f64, height_css: f64, dpr: f64) {
        hub::connection().post_or_log(server::ViewSetViewport {
            view_id,
            size: Web_DevicePixelSize {
                width: (width_css * dpr).round() as i32,
                height: (height_css * dpr).round() as i32,
            },
            device_pixel_ratio: dpr,
        });
    }

    /// Takes the print copy away.
    pub fn destroy_print_view(&self, view_id: u64) {
        self.auxiliary_views
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        hub::connection().post_or_log(server::DestroyView { view_id });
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
        let position = self.css_to_device_point(view_id, x, y);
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
        let world = request.world_name();
        self.eval_automation_sync_in_world(tab_id, request, world, timeout)
    }

    /// Evaluates `request` in `tab_id`'s named isolated world (`AUTOMATION_WORLD_NAME` or
    /// `AUTOMATION_ACTIVATION_WORLD_NAME`) and blocks until a reply arrives or `timeout` elapses.
    pub fn eval_automation_sync_in_world(
        &self,
        tab_id: TabId,
        request: AutomationRequest,
        world: &'static str,
        timeout: std::time::Duration,
    ) -> Result<AutomationResponse, String> {
        let view_id = self
            .view_id_for_tab(tab_id, "agent.automation")
            .map_err(|e| e.to_string())?;
        let (tx, rx) = std::sync::mpsc::channel();
        let request_id = self
            .post_automation_in_world(view_id, request, false, Some(tx), world)
            .ok_or_else(|| "failed to build automation script".to_string())?;
        match rx.recv_timeout(timeout) {
            Ok(resp) => Ok(resp),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                self.sync_automation_waiters
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .remove(&request_id);
                self.automation_requests
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .remove(&request_id);
                Err("page automation timed out".to_string())
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Err("page automation channel closed".to_string()),
        }
    }

    /// Keeps a background tab's Hub view visible while an AI agent is actively driving it, and restores `Hidden`
    /// when done if the tab is not currently visible in any OS window or active split group.
    pub fn set_tab_keep_awake(&self, tab_id: TabId, awake: bool) {
        let Ok(view_id) = self.view_id_for_tab(tab_id, "agent.keep_awake") else {
            return;
        };
        if awake {
            hub::connection().post_or_log(server::ViewSetSystemVisibilityState {
                view_id,
                visibility_state: Web_HTML_VisibilityState::Visible,
            });
        } else {
            let model = self.core.model();
            let visible_anywhere = model.active_tab == Some(tab_id)
                || model.windows.iter().any(|w| {
                    w.active_tab == Some(tab_id)
                        || w.active_tab.is_some_and(|act| {
                            model
                                .split_groups
                                .iter()
                                .any(|g| g.tab_ids.contains(&act) && g.tab_ids.contains(&tab_id))
                        })
                });
            if !visible_anywhere {
                hub::connection().post_or_log(server::ViewSetSystemVisibilityState {
                    view_id,
                    visibility_state: Web_HTML_VisibilityState::Hidden,
                });
            }
        }
    }

    /// Returns the Hub `view_id` currently backing `tab_id`, if any.
    pub fn view_id_for_tab_opt(&self, tab_id: TabId) -> Option<u64> {
        self.view_id_for_tab(tab_id, "lookup").ok()
    }

    /// Returns the Hub `view_id` last associated with `tab_id`, checking active views first and
    /// falling back to recently closed tabs.
    pub fn closed_view_id_for_tab(&self, tab_id: TabId) -> Option<u64> {
        self.view_id_for_tab_opt(tab_id).or_else(|| {
            self.closed_tab_views
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&tab_id)
                .copied()
        })
    }

    /// Reads the `Cookie` HTTP header value Hub stores for `url` (scoped to `view_id`'s cookie jar when provided).
    pub fn cookies_for_url(&self, view_id: Option<u64>, url: &str) -> Option<String> {
        let reply = hub::connection()
            .send_sync(server::ZendiaCookiesForUrl {
                view_id,
                url: URL_URL::from_serialization(url.to_string()),
            })
            .ok()?;
        let header = reply.cookie_header.as_str().ok()?.trim().to_string();
        (!header.is_empty()).then_some(header)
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
        self.send_trusted_key_to_view(view_id, key_name, shift, ctrl, alt, meta);
        Ok(())
    }

    /// Sends a real trusted Hub key press (`KeyDown` + `KeyUp`) directly to `view_id` (tab or auxiliary view).
    pub fn send_trusted_key_to_view(
        &self,
        view_id: u64,
        key_name: &str,
        shift: bool,
        ctrl: bool,
        alt: bool,
        meta: bool,
    ) {
        if !self.has_view(view_id) {
            return;
        }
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
        let (key, code_point, should_insert_text, implicit_shift) = match key_name {
            "Enter" => (Web_UIEvents_KeyCode::Key_Return, 0x0d_u32, false, false),
            "Escape" => (Web_UIEvents_KeyCode::Key_Escape, 0x1b, false, false),
            "Tab" => (Web_UIEvents_KeyCode::Key_Tab, 0x09, false, false),
            "Backspace" => (Web_UIEvents_KeyCode::Key_Backspace, 0x08, false, false),
            "Delete" => (Web_UIEvents_KeyCode::Key_Delete, 0x7f, false, false),
            "Insert" => (Web_UIEvents_KeyCode::Key_Insert, 0, false, false),
            " " | "Space" => (Web_UIEvents_KeyCode::Key_Space, 0x20, !ctrl && !alt && !meta, false),
            "ArrowUp" => (Web_UIEvents_KeyCode::Key_Up, 0, false, false),
            "ArrowDown" => (Web_UIEvents_KeyCode::Key_Down, 0, false, false),
            "ArrowLeft" => (Web_UIEvents_KeyCode::Key_Left, 0, false, false),
            "ArrowRight" => (Web_UIEvents_KeyCode::Key_Right, 0, false, false),
            "Home" => (Web_UIEvents_KeyCode::Key_Home, 0, false, false),
            "End" => (Web_UIEvents_KeyCode::Key_End, 0, false, false),
            "PageUp" => (Web_UIEvents_KeyCode::Key_PageUp, 0, false, false),
            "PageDown" => (Web_UIEvents_KeyCode::Key_PageDown, 0, false, false),
            "F1" => (Web_UIEvents_KeyCode::Key_F1, 0, false, false),
            "F2" => (Web_UIEvents_KeyCode::Key_F2, 0, false, false),
            "F3" => (Web_UIEvents_KeyCode::Key_F3, 0, false, false),
            "F4" => (Web_UIEvents_KeyCode::Key_F4, 0, false, false),
            "F5" => (Web_UIEvents_KeyCode::Key_F5, 0, false, false),
            "F6" => (Web_UIEvents_KeyCode::Key_F6, 0, false, false),
            "F7" => (Web_UIEvents_KeyCode::Key_F7, 0, false, false),
            "F8" => (Web_UIEvents_KeyCode::Key_F8, 0, false, false),
            "F9" => (Web_UIEvents_KeyCode::Key_F9, 0, false, false),
            "F10" => (Web_UIEvents_KeyCode::Key_F10, 0, false, false),
            "F11" => (Web_UIEvents_KeyCode::Key_F11, 0, false, false),
            "F12" => (Web_UIEvents_KeyCode::Key_F12, 0, false, false),
            single => {
                let mut chars = single.chars();
                let raw_ch = chars.next().unwrap_or(' ');
                let ch = if shift && raw_ch.is_ascii_lowercase() {
                    raw_ch.to_ascii_uppercase()
                } else {
                    raw_ch
                };
                let (key_code, needs_shift) = match ch {
                    'a' | 'A' => (Web_UIEvents_KeyCode::Key_A, ch.is_ascii_uppercase()),
                    'b' | 'B' => (Web_UIEvents_KeyCode::Key_B, ch.is_ascii_uppercase()),
                    'c' | 'C' => (Web_UIEvents_KeyCode::Key_C, ch.is_ascii_uppercase()),
                    'd' | 'D' => (Web_UIEvents_KeyCode::Key_D, ch.is_ascii_uppercase()),
                    'e' | 'E' => (Web_UIEvents_KeyCode::Key_E, ch.is_ascii_uppercase()),
                    'f' | 'F' => (Web_UIEvents_KeyCode::Key_F, ch.is_ascii_uppercase()),
                    'g' | 'G' => (Web_UIEvents_KeyCode::Key_G, ch.is_ascii_uppercase()),
                    'h' | 'H' => (Web_UIEvents_KeyCode::Key_H, ch.is_ascii_uppercase()),
                    'i' | 'I' => (Web_UIEvents_KeyCode::Key_I, ch.is_ascii_uppercase()),
                    'j' | 'J' => (Web_UIEvents_KeyCode::Key_J, ch.is_ascii_uppercase()),
                    'k' | 'K' => (Web_UIEvents_KeyCode::Key_K, ch.is_ascii_uppercase()),
                    'l' | 'L' => (Web_UIEvents_KeyCode::Key_L, ch.is_ascii_uppercase()),
                    'm' | 'M' => (Web_UIEvents_KeyCode::Key_M, ch.is_ascii_uppercase()),
                    'n' | 'N' => (Web_UIEvents_KeyCode::Key_N, ch.is_ascii_uppercase()),
                    'o' | 'O' => (Web_UIEvents_KeyCode::Key_O, ch.is_ascii_uppercase()),
                    'p' | 'P' => (Web_UIEvents_KeyCode::Key_P, ch.is_ascii_uppercase()),
                    'q' | 'Q' => (Web_UIEvents_KeyCode::Key_Q, ch.is_ascii_uppercase()),
                    'r' | 'R' => (Web_UIEvents_KeyCode::Key_R, ch.is_ascii_uppercase()),
                    's' | 'S' => (Web_UIEvents_KeyCode::Key_S, ch.is_ascii_uppercase()),
                    't' | 'T' => (Web_UIEvents_KeyCode::Key_T, ch.is_ascii_uppercase()),
                    'u' | 'U' => (Web_UIEvents_KeyCode::Key_U, ch.is_ascii_uppercase()),
                    'v' | 'V' => (Web_UIEvents_KeyCode::Key_V, ch.is_ascii_uppercase()),
                    'w' | 'W' => (Web_UIEvents_KeyCode::Key_W, ch.is_ascii_uppercase()),
                    'x' | 'X' => (Web_UIEvents_KeyCode::Key_X, ch.is_ascii_uppercase()),
                    'y' | 'Y' => (Web_UIEvents_KeyCode::Key_Y, ch.is_ascii_uppercase()),
                    'z' | 'Z' => (Web_UIEvents_KeyCode::Key_Z, ch.is_ascii_uppercase()),
                    '0' => (Web_UIEvents_KeyCode::Key_0, false),
                    '1' => (Web_UIEvents_KeyCode::Key_1, false),
                    '2' => (Web_UIEvents_KeyCode::Key_2, false),
                    '3' => (Web_UIEvents_KeyCode::Key_3, false),
                    '4' => (Web_UIEvents_KeyCode::Key_4, false),
                    '5' => (Web_UIEvents_KeyCode::Key_5, false),
                    '6' => (Web_UIEvents_KeyCode::Key_6, false),
                    '7' => (Web_UIEvents_KeyCode::Key_7, false),
                    '8' => (Web_UIEvents_KeyCode::Key_8, false),
                    '9' => (Web_UIEvents_KeyCode::Key_9, false),
                    '!' => (Web_UIEvents_KeyCode::Key_ExclamationPoint, true),
                    '@' => (Web_UIEvents_KeyCode::Key_AtSign, true),
                    '#' => (Web_UIEvents_KeyCode::Key_Hashtag, true),
                    '$' => (Web_UIEvents_KeyCode::Key_Dollar, true),
                    '%' => (Web_UIEvents_KeyCode::Key_Percent, true),
                    '^' => (Web_UIEvents_KeyCode::Key_Circumflex, true),
                    '&' => (Web_UIEvents_KeyCode::Key_Ampersand, true),
                    '*' => (Web_UIEvents_KeyCode::Key_Asterisk, true),
                    '(' => (Web_UIEvents_KeyCode::Key_LeftParen, true),
                    ')' => (Web_UIEvents_KeyCode::Key_RightParen, true),
                    '-' => (Web_UIEvents_KeyCode::Key_Minus, false),
                    '_' => (Web_UIEvents_KeyCode::Key_Underscore, true),
                    '=' => (Web_UIEvents_KeyCode::Key_Equal, false),
                    '+' => (Web_UIEvents_KeyCode::Key_Plus, true),
                    '[' => (Web_UIEvents_KeyCode::Key_LeftBracket, false),
                    '{' => (Web_UIEvents_KeyCode::Key_LeftBrace, true),
                    ']' => (Web_UIEvents_KeyCode::Key_RightBracket, false),
                    '}' => (Web_UIEvents_KeyCode::Key_RightBrace, true),
                    '\\' => (Web_UIEvents_KeyCode::Key_Backslash, false),
                    '|' => (Web_UIEvents_KeyCode::Key_Pipe, true),
                    ';' => (Web_UIEvents_KeyCode::Key_Semicolon, false),
                    ':' => (Web_UIEvents_KeyCode::Key_Colon, true),
                    '\'' => (Web_UIEvents_KeyCode::Key_Apostrophe, false),
                    '"' => (Web_UIEvents_KeyCode::Key_DoubleQuote, true),
                    ',' => (Web_UIEvents_KeyCode::Key_Comma, false),
                    '<' => (Web_UIEvents_KeyCode::Key_LessThan, true),
                    '.' => (Web_UIEvents_KeyCode::Key_Period, false),
                    '>' => (Web_UIEvents_KeyCode::Key_GreaterThan, true),
                    '/' => (Web_UIEvents_KeyCode::Key_Slash, false),
                    '?' => (Web_UIEvents_KeyCode::Key_QuestionMark, true),
                    '`' => (Web_UIEvents_KeyCode::Key_Backtick, false),
                    '~' => (Web_UIEvents_KeyCode::Key_Tilde, true),
                    _ => (Web_UIEvents_KeyCode::Key_Invalid, false),
                };
                (key_code, ch as u32, !ctrl && !alt && !meta, needs_shift)
            }
        };
        if implicit_shift {
            modifiers = modifiers | Web_UIEvents_KeyModifier::Mod_Shift;
        }
        for r#type in [Web_KeyEvent_Type::KeyDown, Web_KeyEvent_Type::KeyUp] {
            hub::connection().post_or_log(server::ViewEnqueueKeyEvent {
                view_id,
                input_id: 0,
                event: Web_KeyEvent {
                    r#type,
                    key,
                    physical_key: key,
                    unmodified_key: key,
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
    }

    /// Sends real trusted keystrokes character-by-character to `tab_id`'s focused element.
    pub fn type_trusted_text(&self, tab_id: TabId, text: &str) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "agent.type")?;
        let mut buf = [0u8; 4];
        for ch in text.chars() {
            match ch {
                '\n' => self.send_trusted_key_to_view(view_id, "Enter", false, false, false, false),
                '\r' => {}
                '\t' => self.send_trusted_key_to_view(view_id, "Tab", false, false, false, false),
                c => {
                    let s = c.encode_utf8(&mut buf);
                    self.send_trusted_key_to_view(view_id, s, false, false, false, false);
                }
            }
        }
        Ok(())
    }

    /// Sends a trusted Hub mouse hover (`MouseMove`) at CSS `(x, y)` on `tab_id`.
    pub fn hover_at(&self, tab_id: TabId, x: f64, y: f64) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "agent.hover")?;
        let position = self.css_to_device_point(view_id, x, y);
        hub::connection().post_or_log(server::ViewEnqueueMouseEvent {
            view_id,
            input_id: 0,
            event: click_event(
                Web_MouseEvent_Type::MouseMove,
                position,
                false,
                Web_UIEvents_KeyModifier::Mod_None,
            ),
        });
        Ok(())
    }

    /// Sends a trusted Hub double-click at CSS `(x, y)` on `tab_id`.
    pub fn double_click_at(&self, tab_id: TabId, x: f64, y: f64) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "agent.double_click")?;
        let position = self.css_to_device_point(view_id, x, y);
        for (r#type, held, click_count) in [
            (Web_MouseEvent_Type::MouseMove, false, 0),
            (Web_MouseEvent_Type::MouseDown, true, 1),
            (Web_MouseEvent_Type::MouseUp, false, 1),
            (Web_MouseEvent_Type::MouseDown, true, 2),
            (Web_MouseEvent_Type::MouseUp, false, 2),
        ] {
            let mut ev = click_event(r#type, position.clone(), held, Web_UIEvents_KeyModifier::Mod_None);
            ev.click_count = click_count;
            hub::connection().post_or_log(server::ViewEnqueueMouseEvent {
                view_id,
                input_id: 0,
                event: ev,
            });
        }
        Ok(())
    }

    /// Sends a trusted Hub right-click (secondary button) at CSS `(x, y)` on `tab_id`.
    pub fn right_click_at(&self, tab_id: TabId, x: f64, y: f64) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "agent.right_click")?;
        let position = self.css_to_device_point(view_id, x, y);
        for (r#type, held) in [
            (Web_MouseEvent_Type::MouseMove, false),
            (Web_MouseEvent_Type::MouseDown, true),
            (Web_MouseEvent_Type::MouseUp, false),
        ] {
            let mut ev = click_event(r#type, position.clone(), false, Web_UIEvents_KeyModifier::Mod_None);
            if r#type != Web_MouseEvent_Type::MouseMove {
                ev.button = Web_UIEvents_MouseButton::Secondary;
            }
            if held {
                ev.buttons = Web_UIEvents_MouseButton::Secondary;
            }
            hub::connection().post_or_log(server::ViewEnqueueMouseEvent {
                view_id,
                input_id: 0,
                event: ev,
            });
        }
        Ok(())
    }

    fn css_to_device_point(&self, view_id: u64, x: f64, y: f64) -> Web_DevicePixelPoint {
        let (_, device_pixel_ratio) =
            crate::ui::page::surface_store::viewport_for_view(view_id).unwrap_or_else(|| self.viewport());
        let dpr = if device_pixel_ratio > 0.0 {
            device_pixel_ratio
        } else {
            1.0
        };
        let zoom = f64::from(self.view_capabilities(view_id).zoom_level.max(0.1));
        let scale = dpr * zoom;
        Web_DevicePixelPoint {
            x: (x * scale).round() as i32,
            y: (y * scale).round() as i32,
        }
    }

    /// Creates an auxiliary Hub view for a sandboxed agent `ui_show` HTML page, registering `(conversation_id, page_id)`
    /// *before* loading `url` so `on_load_finish` never races ahead of metadata registration.
    pub fn create_agent_ui_view(&self, url: &str, conversation_id: u64, page_id: String) -> Option<u64> {
        self.create_auxiliary_view_with_hook(url, None, |view_id| {
            self.agent_ui_views
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .insert(view_id, (conversation_id, page_id));
        })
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
        let world = request.world_name();
        self.post_automation_in_world(view_id, request, with_runtime, waiter, world)
    }

    /// Posts an automation request to the named world: [`zendia_automation::AUTOMATION_WORLD_NAME`], or
    /// [`zendia_automation::AUTOMATION_ACTIVATION_WORLD_NAME`] for a request the user made through Zendia's own UI that
    /// needs user activation in the page.
    fn post_automation_in_world(
        &self,
        view_id: u64,
        request: AutomationRequest,
        with_runtime: bool,
        waiter: Option<std::sync::mpsc::Sender<AutomationResponse>>,
        world: &'static str,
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
                .insert(request_id, (view_id, tx));
        }
        if !with_runtime {
            self.automation_requests
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .insert(request_id, (view_id, request, world));
        }
        hub::connection().post_or_log(server::ViewEmbedderMessage {
            view_id,
            request_id,
            world: libipc_rust::wire::Utf8String::from(world),
            script: libipc_rust::wire::Utf8String::from(script),
        });
        Some(request_id)
    }

    /// Creates a persistent non-tab Hub view (used by Web chat sites) and navigates it to `url`.
    ///
    /// Auxiliary views share the browser's cookies like any tab without appearing in the tab sidebar.
    pub fn create_auxiliary_view(&self, url: &str) -> Option<u64> {
        self.create_auxiliary_view_in_container(url, None)
    }

    /// Creates a persistent non-tab Hub view in an optional isolated browsing container (`ZendiaCreateViewInContainer`
    /// when `container` is `Some`, or regular browsing when `None`) and navigates it to `url`.
    pub fn create_auxiliary_view_in_container(&self, url: &str, container: Option<&str>) -> Option<u64> {
        self.create_auxiliary_view_with_hook(url, container, |_| {})
    }

    fn create_auxiliary_view_with_hook(
        &self,
        url: &str,
        container: Option<&str>,
        before_load: impl FnOnce(u64),
    ) -> Option<u64> {
        self.notify_before_view_created();
        let is_dark = self.page_color_scheme_is_dark();
        let (_, device_pixel_ratio) = self.viewport();
        let created = match create_tab_view(
            Hub_NewViewRequest {
                is_private: WebView_IsPrivate::No,
                device_pixel_ratio,
                maximum_frames_per_second: page_frame_rate(),
                display_id: page_display_id(),
                high_dynamic_range_headroom: None,
                system_theme: crate::page_style::system_theme(is_dark),
                screen_rects: None,
                owner_view_id: None,
                page_host_id: None,
                websites_prefer_dark: is_dark,
                is_tab: false,
            },
            container.map(str::to_string),
        ) {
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
        self.set_up_view(view_id, false);
        self.record_capabilities(view_id, &created.state);
        let _ = self.core.invoke(Command::Vim(VimCommand::RegisterAuxiliaryPage {
            tab_id: TabId(view_id),
            registered: true,
        }));
        before_load(view_id);
        load_in_hub(view_id, URL_URL::from_serialization(url.to_string()));
        Some(view_id)
    }

    /// Creates an auxiliary Hub view for a WebExtension HTML popup, invokes `before_load(view_id)` so
    /// `ExtensionServer` can mark the view as a popup before WebContent initializes its extension context, and then
    /// navigates it to `url`.
    pub fn create_extension_popup_view(&self, url: &str, before_load: impl FnOnce(u64)) -> Option<u64> {
        self.notify_before_view_created();
        let is_dark = self.page_color_scheme_is_dark();
        let (_, device_pixel_ratio) = self.viewport();
        let hub = hub::connection();
        let created = match hub.send_sync(server::CreateView {
            request: Hub_NewViewRequest {
                is_private: WebView_IsPrivate::No,
                device_pixel_ratio,
                maximum_frames_per_second: page_frame_rate(),
                display_id: page_display_id(),
                high_dynamic_range_headroom: None,
                system_theme: crate::page_style::system_theme(is_dark),
                screen_rects: None,
                owner_view_id: None,
                page_host_id: None,
                websites_prefer_dark: is_dark,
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
        self.set_up_view(view_id, false);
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
        self.core.feed_page_dialogs_dropped(self.tab_id_for_view(view_id));
        self.core.feed_passkey_prompt_dropped(self.tab_id_for_view(view_id));
        self.core
            .feed_http_auth_view_gone(view_id, self.tab_id_for_view(view_id));
        self.page_requests_view_gone(view_id);
        self.agent_ui_views
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        self.agent_ui_last_interaction
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        self.embedder_focus_reported
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        self.sync_automation_waiters
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .retain(|_, (vid, _)| *vid != view_id);
        self.automation_requests
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .retain(|_, (vid, _, _)| *vid != view_id);
        self.capabilities
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        self.loads_after_restore
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        let _ = self.core.invoke(Command::Vim(VimCommand::RegisterAuxiliaryPage {
            tab_id: TabId(view_id),
            registered: false,
        }));
        hub::connection().post_or_log(server::DestroyView { view_id });
    }

    /// Loads the extension store page in `view_id` again, now that its install buttons can work, unless the tab has
    /// moved on.
    pub fn load_store_page_again(&self, view_id: u64) {
        let url = self
            .core
            .model()
            .tab(self.tab_id_for_view(view_id))
            .map(|tab| tab.url.clone())
            .filter(|url| zendia_browser_core::site_info::is_extension_store_page(url));
        // NB: Not a reload: the page may still be on its way, and a reload would bring back the one before it.
        if let Some(url) = url
            && self.has_view(view_id)
        {
            load_in_hub(view_id, URL_URL::from_serialization(url));
        }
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
    /// The tabs the window starts with: each restored window's front tab (when there was a saved session), then the
    /// addresses the browser was started with, or a new tab when there is nothing else.
    pub fn open_initial_tabs(&self, restored: Option<RestoredSession>) {
        if let Some(restored) = restored {
            // Activate secondary windows first, then primary window last so Window 1 stays active in front.
            let mut ordered: Vec<(WindowId, Option<TabId>)> = Vec::with_capacity(restored.windows.len());
            if restored.windows.len() > 1 {
                ordered.extend_from_slice(&restored.windows[1..]);
            }
            if let Some(first) = restored.windows.first() {
                ordered.push(*first);
            }
            for (window_id, active_tab) in ordered {
                if let Some(tab_id) = active_tab {
                    let _ = self.core.invoke_in(window_id, Command::TabActivate { tab_id });
                }
            }
        }
        let urls = startup().initial_urls.clone();
        if urls.is_empty() && self.core.model().tabs.is_empty() {
            let _ = self.open_url_tab(None, None, true);
        }
        for url in urls {
            // NB: Until `about:welcome` has been gone through, the Hub gives it as the page to start with. Zendia has
            //     an onboarding of its own (`ui::onboarding`), so nobody goes through that one.
            if url.as_str() == "about:welcome" {
                continue;
            }
            let url = URL_URL::from_serialization(crate::settings::new_tab_url(url.as_str()).to_string());
            let _ = self.open_url_tab(Some(url), None, true);
        }
        // Only downloads were asked for: the window still gets a tab.
        if self.core.model().tabs.is_empty() {
            let _ = self.open_url_tab(None, None, true);
        }
        hub::connection().post_or_log(server::UiDidStart);
    }

    fn set_up_view(&self, view_id: u64, reports_session_history: bool) {
        let (viewport, device_pixel_ratio) = self.viewport();
        let hub = hub::connection();
        let presents_from_cpu_memory = !freya_winit::supports_gpu_presentation();
        hub.post_or_log(server::ViewSetPresentsFromCpuMemory {
            view_id,
            presents_from_cpu_memory,
        });
        hub.post_or_log(server::ViewSetReportsSessionHistory {
            view_id,
            reports_session_history,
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

    /// Adopts an existing Hub view into `window_id`'s tab list, placed after `after` when given.
    pub fn adopt_view_in_window(
        &self,
        window_id: WindowId,
        view_id: u64,
        state: &Hub_ViewState,
        after: Option<TabId>,
        activate_tab: bool,
        is_private: bool,
    ) -> TabId {
        if self.has_view(view_id) {
            return self.tab_id_for_view(view_id);
        }
        let tab_id = self.core.allocate_tab_id_for_view(view_id);
        self.view_to_tab
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(view_id, tab_id);
        self.set_up_view(view_id, !is_private);
        self.record_capabilities(view_id, state);
        let should_activate = activate_tab
            || self
                .core
                .model()
                .window(window_id)
                .is_none_or(|w| w.active_tab.is_none());
        let tab = Tab {
            id: tab_id,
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
            can_undo: state.can_undo,
            can_redo: state.can_redo,
            is_node_picker_active: state.is_node_picker_active,
            is_audible: state.plays_audio_indicator_visible,
            is_muted: state.page_mute_state == Web_HTML_MuteState::Muted,
            closing: false,
        };
        self.core.feed_tab_opened_in_window(window_id, tab, after, false);
        // Re-sync display metadata after the view is registered in `core.model().tabs` so an async `CreateView`
        // (such as initial tab creation) cannot miss a `notify_display_metadata` update that raced while in flight.
        if let Some(display_id) = page_display_id() {
            hub::connection().post_or_log(server::ViewSetDisplayMetadata {
                view_id,
                display_id: Some(display_id),
                maximum_frames_per_second: page_frame_rate(),
                high_dynamic_range_headroom: None,
            });
        }
        self.sync_view_state_devtools(view_id, state);
        if should_activate {
            self.activate_view_for_tab(view_id, tab_id);
        }
        tab_id
    }

    /// Adopts an existing Hub view into the appropriate window's tab list, placed after `after` when given.
    pub fn adopt_view(&self, view_id: u64, state: &Hub_ViewState, after: Option<TabId>, activate_tab: bool) -> TabId {
        let model = self.core.model();
        let window_id = after
            .and_then(|after_id| model.window_for_tab(after_id))
            .unwrap_or_else(|| self.core.invoking_or_focused_window());
        let is_private = after.is_some_and(|after_id| model.private_tabs.contains(&after_id))
            || model.window(window_id).is_some_and(|w| w.is_private);
        drop(model);
        self.adopt_view_in_window(window_id, view_id, state, after, activate_tab, is_private)
    }

    /// Adopts an existing Hub view as a Background Tab owned by `owner`.
    ///
    /// Background tabs never attach to a space or sidebar list and never steal active focus from the main window.
    pub fn adopt_background_view_in_window(
        &self,
        window_id: WindowId,
        view_id: u64,
        state: &Hub_ViewState,
        owner: zendia_browser_core::background_tabs::BackgroundTabOwner,
        is_private: bool,
    ) -> TabId {
        if self.has_view(view_id) {
            return self.tab_id_for_view(view_id);
        }
        let tab_id = self.core.allocate_tab_id_for_view(view_id);
        self.view_to_tab
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(view_id, tab_id);
        self.set_up_view(view_id, !is_private);
        self.record_capabilities(view_id, state);
        let tab = Tab {
            id: tab_id,
            view_id: Some(view_id),
            space_id: None,
            folder_id: None,
            split_group_id: None,
            kind: TabKind::Background,
            title: state.title.to_string_lossy(),
            custom_title: None,
            url: state.displayed_url.as_str().to_string(),
            favicon: None,
            favicon_image: None,
            is_loading: state.is_loading,
            can_navigate_back: state.can_navigate_back,
            can_navigate_forward: state.can_navigate_forward,
            can_undo: state.can_undo,
            can_redo: state.can_redo,
            is_node_picker_active: state.is_node_picker_active,
            is_audible: state.plays_audio_indicator_visible,
            is_muted: state.page_mute_state == Web_HTML_MuteState::Muted,
            closing: false,
        };
        self.core.feed_background_tab_opened(window_id, tab, owner);
        if let Some(display_id) = page_display_id() {
            hub::connection().post_or_log(server::ViewSetDisplayMetadata {
                view_id,
                display_id: Some(display_id),
                maximum_frames_per_second: page_frame_rate(),
                high_dynamic_range_headroom: None,
            });
        }
        self.sync_view_state_devtools(view_id, state);
        tab_id
    }

    /// Creates a new Hub view, adopts it as a `TabKind::Background` tab owned by `owner`, and loads `url`.
    /// Never changes the main window's active tab or inserts into the sidebar tab strip.
    pub fn open_background_tab_returning_id(
        &self,
        url: Option<URL_URL>,
        owner: zendia_browser_core::background_tabs::BackgroundTabOwner,
        after: Option<TabId>,
    ) -> Result<TabId, CommandError> {
        let model = self.core.model();
        let window_id = after
            .and_then(|after_id| model.window_for_tab(after_id))
            .unwrap_or_else(|| self.core.invoking_or_focused_window());
        let is_private = model.window(window_id).is_some_and(|w| w.is_private);
        drop(model);

        let url = url.unwrap_or_else(|| URL_URL::from_serialization("about:blank".to_string()));
        let upgraded = self.core.apply_https_only_upgrade(url.as_str(), is_private);
        let url = if upgraded != url.as_str() {
            URL_URL::from_serialization(upgraded)
        } else {
            url
        };

        self.notify_before_view_created();
        let (_, device_pixel_ratio) = self.viewport();
        let is_dark = self.page_color_scheme_is_dark();
        let request = Hub_NewViewRequest {
            is_private: if is_private {
                WebView_IsPrivate::Yes
            } else {
                WebView_IsPrivate::No
            },
            device_pixel_ratio,
            maximum_frames_per_second: page_frame_rate(),
            display_id: page_display_id(),
            high_dynamic_range_headroom: None,
            system_theme: crate::page_style::system_theme(is_dark),
            screen_rects: None,
            owner_view_id: None,
            page_host_id: None,
            websites_prefer_dark: is_dark,
            is_tab: true,
        };
        let container = if is_private {
            None
        } else {
            self.container_for_new_tab(window_id, after)
        };
        let created = create_tab_view(request, container)
            .map_err(|error| CommandError::Failed(format!("unable to create Hub view: {error}")))?;
        let tab_id =
            self.adopt_background_view_in_window(window_id, created.view_id, &created.state, owner, is_private);
        if url.as_str() != "about:blank" {
            load_in_hub(created.view_id, url);
        }
        Ok(tab_id)
    }

    /// Adopts a view a page opened (`target=_blank`, `window.open`). One a pinned tab or an Essential opened stays in
    /// the background until its address shows whether it is another site's page, which opens in Glance instead, as
    /// the old Zendia's `gZenGlanceManager.onTabOpen` did. Child views spawned from a Background Tab stay in
    /// Background Tabs under the same owner.
    pub fn adopt_opened_view(&self, view_id: u64, state: &Hub_ViewState, opener: TabId, activate_tab: bool) {
        if let Some(owner) = self.core.model().background_tab_owner(opener).cloned() {
            let model = self.core.model();
            let window_id = model
                .window_for_tab(opener)
                .unwrap_or_else(|| self.core.invoking_or_focused_window());
            let is_private =
                model.private_tabs.contains(&opener) || model.window(window_id).is_some_and(|w| w.is_private);
            drop(model);
            self.adopt_background_view_in_window(window_id, view_id, state, owner, is_private);
            return;
        }
        if self.core.opener_opens_in_glance(opener) {
            let tab_id = self.adopt_view(view_id, state, Some(opener), false);
            self.core.await_glance_url(tab_id, opener, activate_tab);
        } else {
            self.adopt_view(view_id, state, Some(opener), activate_tab);
        }
    }

    /// Adopts a page a site opened as a popup (`window.open` with features, `hints.popup`) into a popup window of its
    /// own, as Firefox does (`browser.link.open_newwindow.restriction` 2), at the size and place the page asked for.
    pub fn adopt_popup_view(&self, view_id: u64, state: &Hub_ViewState, opener: TabId, hints: &Web_HTML_WebViewHints) {
        let model = self.core.model();
        let opener_window = model.window_for_tab(opener);
        let is_private = model.private_tabs.contains(&opener)
            || opener_window
                .and_then(|id| model.window(id))
                .is_some_and(|w| w.is_private);
        drop(model);
        let positive = |value: Option<i32>| value.filter(|v| *v > 0).map(|v| v as u32);
        let placement = zendia_browser_core::windows::PopupPlacement {
            width: positive(hints.width),
            height: positive(hints.height),
            x: hints.screen_x,
            y: hints.screen_y,
        };
        let window_id = self.core.open_popup_window(opener_window, is_private, placement);
        self.adopt_view_in_window(window_id, view_id, state, None, true, is_private);
    }

    /// The container ("Profile") of the space a new tab goes to: the space of the tab it follows, or the window's.
    /// None for the ordinary session.
    fn container_for_new_tab(&self, window_id: WindowId, after: Option<TabId>) -> Option<String> {
        let model = self.core.model();
        let space = after
            .and_then(|tab_id| model.tab(tab_id).and_then(|tab| tab.space_id))
            .or_else(|| model.window(window_id).and_then(|window| window.active_space))
            .or(model.active_space)?;
        container_of_space(&model, space)
    }

    /// Returns `true` when `tab` is a lazy empty `about:newtab` tab that has never needed a Hub
    /// view yet (as opposed to an explicitly unloaded/discarded or session-restored tab).
    fn is_lazy_empty_tab(&self, tab: &Tab) -> bool {
        if tab.view_id.is_some() || tab.url != "about:newtab" {
            return false;
        }
        if self.core.model().unloaded_tabs.contains(&tab.id) {
            return false;
        }
        if self
            .discarded_tabs
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .contains_key(&tab.id)
        {
            return false;
        }
        !self
            .restored_session_histories
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .contains_key(&tab.id)
    }

    /// Opens an empty `about:newtab` tab without spawning a Hub view, `WebContent`, or `RequestServer`.
    /// Freya renders the native `HomeTabSurface` directly over window glass, and `load_url` wakes a
    /// real Hub view lazily on the first navigation.
    fn open_lazy_empty_tab_in_window(&self, window_id: WindowId, after: Option<TabId>, activate_tab: bool) -> TabId {
        let tab_id = self.core.allocate_lazy_tab_id();
        let should_activate = activate_tab
            || self
                .core
                .model()
                .window(window_id)
                .is_none_or(|w| w.active_tab.is_none());
        let tab = Tab {
            id: tab_id,
            view_id: None,
            space_id: None,
            folder_id: None,
            split_group_id: None,
            kind: TabKind::Normal,
            title: "New Tab".to_string(),
            custom_title: None,
            url: "about:newtab".to_string(),
            favicon: None,
            favicon_image: None,
            is_loading: false,
            can_navigate_back: false,
            can_navigate_forward: false,
            can_undo: false,
            can_redo: false,
            is_node_picker_active: false,
            is_audible: false,
            is_muted: false,
            closing: false,
        };
        self.core.feed_tab_opened_in_window(window_id, tab, after, false);
        if should_activate {
            hub::connection().post_or_log(server::ActiveViewChanged { view_id: None });
            self.core.feed_tab_activated(Some(tab_id));
        }
        tab_id
    }

    /// Creates a new Hub view inside `window_id` (private when `is_private` is true), adopts it, and loads `url`.
    pub fn create_and_adopt_tab_in_window(
        &self,
        window_id: WindowId,
        url: Option<URL_URL>,
        after: Option<TabId>,
        activate_tab: bool,
        is_private: bool,
    ) -> Result<TabId, CommandError> {
        let url = url.unwrap_or_else(|| {
            if is_private {
                URL_URL::from_serialization("about:blank".to_string())
            } else {
                URL_URL::from_serialization(startup().settings.new_tab_page_url.clone())
            }
        });
        let upgraded = self.core.apply_https_only_upgrade(url.as_str(), is_private);
        let url = if upgraded != url.as_str() {
            URL_URL::from_serialization(upgraded)
        } else {
            url
        };
        if !is_private && url.as_str() == "about:newtab" {
            return Ok(self.open_lazy_empty_tab_in_window(window_id, after, activate_tab));
        }

        self.notify_before_view_created();
        let (_, device_pixel_ratio) = self.viewport();
        let is_dark = self.page_color_scheme_is_dark();
        let request = Hub_NewViewRequest {
            is_private: if is_private {
                WebView_IsPrivate::Yes
            } else {
                WebView_IsPrivate::No
            },
            device_pixel_ratio,
            maximum_frames_per_second: page_frame_rate(),
            display_id: page_display_id(),
            high_dynamic_range_headroom: None,
            system_theme: crate::page_style::system_theme(is_dark),
            screen_rects: None,
            owner_view_id: None,
            page_host_id: None,
            websites_prefer_dark: is_dark,
            is_tab: true,
        };
        let failed = |error: String| {
            eprintln!("zendia: Unable to open a tab: {error}");
            CommandError::Failed(format!("unable to create Hub view: {error}"))
        };
        // A tab of a space with a container opens in the container's browsing session.
        let container = if is_private {
            None
        } else {
            self.container_for_new_tab(window_id, after)
        };
        let created = create_tab_view(request, container).map_err(failed)?;

        let tab_id = self.adopt_view_in_window(
            window_id,
            created.view_id,
            &created.state,
            after,
            activate_tab,
            is_private,
        );
        load_in_hub(created.view_id, url);
        Ok(tab_id)
    }

    /// Opens a navigation the engine prepared (a form posted to a new tab, a link with its referrer and policies) in a
    /// new tab after `after` (`app_open_navigation_in_new_tab`): a new view, adopted as a tab, loads it as is.
    pub fn open_navigation_tab(
        &self,
        navigation: Web_HTML_PreparedNavigationDescriptor,
        after: Option<TabId>,
        activate_tab: bool,
        is_private: bool,
    ) -> Result<TabId, CommandError> {
        self.notify_before_view_created();
        let model = self.core.model();
        let window_id = after
            .and_then(|after_id| model.window_for_tab(after_id))
            .filter(|window| model.window(*window).is_some_and(|w| w.is_private == is_private))
            .unwrap_or_else(|| self.core.invoking_or_focused_window());
        drop(model);
        let (_, device_pixel_ratio) = self.viewport();
        let container = if is_private {
            None
        } else {
            self.container_for_new_tab(window_id, after)
        };
        let is_dark = self.page_color_scheme_is_dark();
        let created = create_tab_view(
            Hub_NewViewRequest {
                is_private: if is_private {
                    WebView_IsPrivate::Yes
                } else {
                    WebView_IsPrivate::No
                },
                device_pixel_ratio,
                maximum_frames_per_second: page_frame_rate(),
                display_id: page_display_id(),
                high_dynamic_range_headroom: None,
                system_theme: crate::page_style::system_theme(is_dark),
                screen_rects: None,
                owner_view_id: None,
                page_host_id: None,
                websites_prefer_dark: is_dark,
                is_tab: true,
            },
            container,
        )
        .map_err(|error| CommandError::Failed(format!("unable to create Hub view: {error}")))?;
        let tab_id = self.adopt_view_in_window(
            window_id,
            created.view_id,
            &created.state,
            after,
            activate_tab,
            is_private,
        );
        self.load_navigation_in_view(created.view_id, navigation);
        Ok(tab_id)
    }

    /// Loads a navigation the engine prepared in a view (`view_load_navigation`).
    pub fn load_navigation_in_view(&self, view_id: u64, navigation: Web_HTML_PreparedNavigationDescriptor) {
        hub::connection().post_or_log(server::ViewLoadNavigation { view_id, navigation });
    }

    /// Creates a new Hub view, adopts it as a tab, and loads `url` (or the configured new tab page), returning its
    /// [`TabId`].
    pub fn open_url_tab_returning_id(
        &self,
        url: Option<URL_URL>,
        after: Option<TabId>,
        activate_tab: bool,
    ) -> Result<TabId, CommandError> {
        let model = self.core.model();
        let window_id = after
            .and_then(|after_id| model.window_for_tab(after_id))
            .unwrap_or_else(|| self.core.invoking_or_focused_window());
        let is_private = model.window(window_id).is_some_and(|w| w.is_private);
        drop(model);
        self.create_and_adopt_tab_in_window(window_id, url, after, activate_tab, is_private)
    }

    /// Records an updated session-history snapshot pushed by Hub for a non-private view.
    pub fn on_session_history_changed(&self, view_id: u64, snapshot: &WebView_SessionHistorySnapshot) {
        let tab_id = self.tab_id_for_view(view_id);
        if self.core.model().private_tabs.contains(&tab_id) {
            return;
        }
        if let Ok(hex) = hub_protocol::encode_session_history_snapshot_hex(snapshot) {
            self.core.feed_tab_session_history(tab_id, hex);
        }
    }

    /// Feeds Hub's `beforeunload` close-preflight completion back into the core's window/quit state machine.
    pub fn on_close_preflight_finished(&self, _view_id: u64, request_id: u64, may_close: bool) {
        self.core.feed_close_preflight_finished(request_id, may_close);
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
        {
            let mut closed = self.closed_tab_views.lock().unwrap_or_else(|error| error.into_inner());
            if closed.len() > 128 {
                closed.clear();
            }
            closed.insert(tab_id, view_id);
        }
        self.discarded_tabs
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&tab_id);
        self.restored_session_histories
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&tab_id);
        self.capabilities
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        self.loads_after_restore
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        self.embedder_focus_reported
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        self.sync_automation_waiters
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .retain(|_, (vid, _)| *vid != view_id);
        self.automation_requests
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .retain(|_, (vid, _, _)| *vid != view_id);
        self.clear_view_media_tracking(view_id, tab_id);
        self.core.feed_engine_wake_lock(view_id, false);
        crate::ui::page::surface_store::clear_global_view_mounts(view_id);
        crate::runtime::remove_view_frames_any_thread(view_id);
        hub::connection().post_or_log(server::DestroyView { view_id });
        if let Some(next) = self.core.feed_tab_closed(tab_id) {
            let _ = self.activate_tab(next);
        }
        crate::ui::chrome::sidebar::favicon::purge_dead_entries();
        crate::runtime::trim_process_memory();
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
                can_undo: Some(state.can_undo),
                can_redo: Some(state.can_redo),
                is_node_picker_active: Some(state.is_node_picker_active),
                is_audible: Some(state.plays_audio_indicator_visible),
                is_muted: Some(state.page_mute_state == Web_HTML_MuteState::Muted),
                ..TabUpdate::default()
            },
        );
        self.sync_view_state_devtools(view_id, state);
        self.sync_view_audio_and_mute(view_id, state);
        self.on_view_state_translation(view_id, state);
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
        let url_for_wc = url.clone();
        self.core.feed_tab_updated(
            self.tab_id_for_view(view_id),
            TabUpdate {
                url: Some(url),
                ..TabUpdate::default()
            },
        );
        self.maybe_install_webchannel(view_id, &url_for_wc, true);
    }

    pub fn on_loading_state_changed(&self, view_id: u64, is_loading: bool) {
        {
            let mut media = self.view_media.lock().unwrap_or_else(|error| error.into_inner());
            media.entry(view_id).or_default().is_loading = is_loading;
        }
        if !is_loading
            && let Some(url) = self
                .loads_after_restore
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(&view_id)
        {
            load_in_hub(view_id, url);
        }
        self.core.feed_tab_updated(
            self.tab_id_for_view(view_id),
            TabUpdate {
                is_loading: Some(is_loading),
                ..TabUpdate::default()
            },
        );
    }

    pub(crate) fn view_id_for_tab(&self, tab_id: TabId, command: &str) -> Result<u64, CommandError> {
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

    /// Gives an unloaded tab its view again, with its session history (sessionStorage, mute, back/forward), without
    /// bringing it to the front. Loads the tab's own URL when `load_saved` and the history did not restore a page.
    /// Returns the new view and whether its history was restored; `Ok(None)` when the tab has a view already or does
    /// not exist.
    pub(crate) fn wake_tab_view(&self, tab_id: TabId, load_saved: bool) -> Result<Option<(u64, bool)>, CommandError> {
        let (existing_tab, is_private) = {
            let model = self.core.model();
            (model.tab(tab_id).cloned(), model.private_tabs.contains(&tab_id))
        };
        if let Some(tab) = existing_tab
            && tab.view_id.is_none()
        {
            self.notify_before_view_created();
            let discarded = self
                .discarded_tabs
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(&tab_id);
            let restored_history_hex = self
                .restored_session_histories
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(&tab_id)
                .map(|blob| blob.to_hex());
            let (_, device_pixel_ratio) = self.viewport();
            let hub = hub::connection();
            // NB: A tab that loads again does so in its own space's container.
            let container = if is_private {
                None
            } else {
                tab.space_id
                    .and_then(|space| container_of_space(&self.core.model(), space))
            };
            let is_dark = self.page_color_scheme_is_dark();
            let created = create_tab_view(
                Hub_NewViewRequest {
                    is_private: if is_private {
                        WebView_IsPrivate::Yes
                    } else {
                        WebView_IsPrivate::No
                    },
                    device_pixel_ratio,
                    maximum_frames_per_second: page_frame_rate(),
                    display_id: page_display_id(),
                    high_dynamic_range_headroom: None,
                    system_theme: crate::page_style::system_theme(is_dark),
                    screen_rects: None,
                    owner_view_id: None,
                    page_host_id: None,
                    websites_prefer_dark: is_dark,
                    is_tab: true,
                },
                container,
            )
            .map_err(|error| CommandError::Failed(format!("unable to restore discarded tab view: {error}")))?;
            let new_view_id = created.view_id;
            self.view_to_tab
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .insert(new_view_id, tab_id);
            self.set_up_view(new_view_id, !is_private);
            self.core.set_tab_view_id(tab_id, Some(new_view_id));
            if let Some(display_id) = page_display_id() {
                hub.post_or_log(server::ViewSetDisplayMetadata {
                    view_id: new_view_id,
                    display_id: Some(display_id),
                    maximum_frames_per_second: page_frame_rate(),
                    high_dynamic_range_headroom: None,
                });
            }
            if self.core.model().active_tab == Some(tab_id) {
                hub.post_or_log(server::ActiveViewChanged {
                    view_id: Some(new_view_id),
                });
            }
            self.record_capabilities(new_view_id, &created.state);
            // Restore sessionStorage & mute state first (matching Ladybird `UI/Qt/Tab.cpp::ensure_loaded`),
            // then restore session history or fall back to loading the preserved URL directly.
            let (discarded_tab_state_id, saved_url) = match discarded {
                Some((id, url)) => (id, Some(url)),
                None => (None, None),
            };
            if let Some(discarded_tab_state_id) = discarded_tab_state_id {
                hub.post_or_log(server::ViewRestoreStateOfDiscardedTab {
                    view_id: new_view_id,
                    discarded_tab_state_id,
                });
            }
            let mut restored_from_snapshot = false;
            if let Some(hex) = restored_history_hex
                && let Ok(snapshot) = hub_protocol::decode_session_history_snapshot_hex(&hex)
                && let Ok(reply) = hub.send_sync(server::ViewRestoreSessionHistoryFromSnapshot {
                    view_id: new_view_id,
                    snapshot,
                })
            {
                restored_from_snapshot = reply.restored;
            }
            if load_saved && !restored_from_snapshot {
                let target_url = saved_url
                    .filter(|url| !url.is_empty())
                    .or_else(|| (!tab.url.is_empty()).then_some(tab.url));
                if let Some(url) = target_url {
                    load_in_hub(new_view_id, URL_URL::from_serialization(url));
                }
            }
            return Ok(Some((new_view_id, restored_from_snapshot)));
        }
        Ok(None)
    }
}

fn load_in_hub(view_id: u64, url: URL_URL) {
    hub::connection().post_or_log(server::ViewLoad {
        view_id,
        url: Some(url),
        history_behavior: Web_Bindings_NavigationHistoryBehavior::Auto,
    });
}

/// A press of the primary button at `position`, as a user's click would make it (`modifiers` holds Ctrl for capital hints, `JMP-03`).
/// Cancels the pointer press in a view's page (`MouseCancel`): a drag the page started ends there with `dragend`, and
/// the page takes input again. Used when a page's drag ends over Zendia's UI or outside the window.
pub fn cancel_page_pointer(view_id: u64) {
    hub::connection().post_or_log(server::ViewEnqueueMouseEvent {
        view_id,
        input_id: 0,
        event: click_event(
            Web_MouseEvent_Type::MouseCancel,
            Web_DevicePixelPoint { x: 0, y: 0 },
            false,
            Web_UIEvents_KeyModifier::Mod_None,
        ),
    });
}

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
        ends_middle_button_scroll: false,
        async_scroll_performed_default_action: false,
        id: 0,
        scrollbar_dragged_by_compositor: None,
        pointer_data: Web_PointerInputData { properties: None },
        wheel_gesture_mark: None,
        locked_pointer_movement: None,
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
        physical_key: Web_UIEvents_KeyCode::Key_Backspace,
        unmodified_key: Web_UIEvents_KeyCode::Key_Backspace,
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
    fn answer_passkey(&self, view_id: u64, answer: zendia_browser_core::passkeys::PasskeyEngineAnswer) {
        passkeys::send_passkey_answer(view_id, answer);
    }

    fn answer_http_auth(&self, view_id: u64, answer_id: u64, answer: &str) {
        http_auth::send_http_auth_answer(view_id, answer_id, answer);
    }

    fn answer_page_request(&self, view_id: u64, answer_id: u64, answer: &str) {
        web_apis::send_page_request_answer(view_id, answer_id, answer);
    }

    fn set_protocol_handlers(&self, json: &str) {
        web_apis::send_protocol_handlers(json);
    }

    fn set_storage_access_grants(&self, json: &str) {
        web_apis::send_storage_access_grants(json);
    }

    fn load_passkeys(&self) {
        hub::connection().post_or_log(server::ZendiaLoadPasskeys { request_id: 0 });
    }

    fn remove_passkey(&self, id: &str) {
        hub::connection().post_or_log(server::ZendiaRemovePasskey {
            request_id: 0,
            id: libipc_rust::wire::Utf8String::from(id),
        });
    }

    fn answer_page_dialog(
        &self,
        dialog: &zendia_browser_core::page_dialog::PageDialog,
        answer: &zendia_browser_core::page_dialog::PageDialogAnswer,
    ) -> CommandResult {
        self.send_dialog_answer(dialog, answer);
        Ok(())
    }

    fn update_color_picker(&self, tab_id: TabId, rgba: [u8; 4]) -> CommandResult {
        self.send_color_update(tab_id, rgba);
        Ok(())
    }

    fn base_domain(&self, host: &str) -> Option<String> {
        self.engine_base_domain(host)
    }

    fn click_at(&self, tab_id: TabId, x: f64, y: f64) -> CommandResult {
        self.click_at_with_modifiers(tab_id, x, y, false)
    }

    fn click_at_with_modifiers(&self, tab_id: TabId, x: f64, y: f64, ctrl: bool) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "click")?;
        let position = self.css_to_device_point(view_id, x, y);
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
        if let Some((motion, count)) =
            should_use_compositor_wheel_scroll(&request, self.core.scroll_focus_for_tab(tab_id).is_some())
        {
            use zendia_automation::ScrollMotion;
            let (device_size, dpr) =
                crate::ui::page::surface_store::viewport_for_view(view_id).unwrap_or_else(|| self.viewport());
            let dpr = if dpr.is_finite() && dpr > 0.0 { dpr } else { 1.0 };
            let css_height = (device_size.1.max(1) as f64) / dpr;
            let count = count.max(1) as f64;
            const STEP_CSS_PX: f64 = 60.0;
            const MAX_DELTA_CSS_PX: f64 = 50_000.0;
            let (dx, dy) = match motion {
                ScrollMotion::Down => (0.0, STEP_CSS_PX * count),
                ScrollMotion::Up => (0.0, -STEP_CSS_PX * count),
                ScrollMotion::Right => (STEP_CSS_PX * count, 0.0),
                ScrollMotion::Left => (-STEP_CSS_PX * count, 0.0),
                ScrollMotion::HalfPageDown => (0.0, css_height * 0.5 * count),
                ScrollMotion::HalfPageUp => (0.0, -css_height * 0.5 * count),
                ScrollMotion::PageDown => (0.0, css_height * 0.9 * count),
                ScrollMotion::PageUp => (0.0, -css_height * 0.9 * count),
                ScrollMotion::Top | ScrollMotion::Bottom => unreachable!(),
            };
            let event = crate::input::keyboard_scroll_wheel_event(
                device_size,
                dx.clamp(-MAX_DELTA_CSS_PX, MAX_DELTA_CSS_PX),
                dy.clamp(-MAX_DELTA_CSS_PX, MAX_DELTA_CSS_PX),
            );
            hub::connection().post_or_log(server::ViewEnqueueMouseEvent {
                view_id,
                input_id: 0,
                event,
            });
            return Ok(());
        }
        self.post_automation(view_id, request, false);
        Ok(())
    }

    fn set_site_permission(
        &self,
        origin_str: &str,
        permission: zendia_browser_core::site_info::SitePermissionKind,
        state: zendia_browser_core::site_info::PermissionState,
    ) -> CommandResult {
        // Push goes with the permission to show notifications.
        if permission == zendia_browser_core::site_info::SitePermissionKind::Notifications
            && state != zendia_browser_core::site_info::PermissionState::Allow
        {
            push::forget_push_subscriptions_of(origin_str);
        }
        self.set_site_permission_via_hub(origin_str, permission, state);
        Ok(())
    }

    fn notification_shown(&self, id: u64) {
        hub::connection().post_or_log(server::NotificationShown { id });
    }

    fn notification_failed(&self, id: u64) {
        hub::connection().post_or_log(server::NotificationFailed { id });
    }

    fn notification_clicked(&self, id: u64) {
        hub::connection().post_or_log(server::NotificationClicked { id });
    }

    fn notification_closed(&self, id: u64, by_user: bool) {
        hub::connection().post_or_log(server::NotificationClosed { id, by_user });
    }

    fn answer_permission_prompt(
        &self,
        view_id: u64,
        answer_id: u64,
        outcome: zendia_browser_core::permissions::PermissionAnswerOutcome,
    ) {
        HubTabAdapter::answer_permission_prompt(
            self,
            view_id,
            answer_id,
            notifications_geo::to_hub_permission_outcome(outcome),
        );
    }

    fn choose_permission_prompt_device(&self, view_id: u64, answer_id: u64, device_id: &str) {
        HubTabAdapter::choose_permission_prompt_device(self, view_id, answer_id, device_id);
    }

    fn did_show_permission_prompt(&self, view_id: u64, answer_id: u64) {
        HubTabAdapter::mark_permission_prompt_shown(self, view_id, answer_id);
    }

    fn set_permission_policy(
        &self,
        permission: zendia_browser_core::site_info::SitePermissionKind,
        block_new: bool,
    ) -> CommandResult {
        self.set_permission_policy_via_hub(permission, block_new);
        Ok(())
    }

    fn stop_tab_device_sharing(&self, tab_id: TabId) {
        self.stop_tab_device_sharing_via_hub(tab_id);
        if let Ok(view_id) = self.view_id_for_tab(tab_id, "sharing.stop") {
            self.stop_display_capture_of_view(view_id);
            hub::connection().post_or_log(server::ZendiaSetCaptureMuted {
                view_id,
                is_camera: false,
                muted: false,
            });
            hub::connection().post_or_log(server::ZendiaSetCaptureMuted {
                view_id,
                is_camera: true,
                muted: false,
            });
        }
    }

    fn set_tab_capture_muted(&self, tab_id: TabId, is_camera: bool, muted: bool) {
        if let Ok(view_id) = self.view_id_for_tab(tab_id, "sharing.toggle") {
            hub::connection().post_or_log(server::ZendiaSetCaptureMuted {
                view_id,
                is_camera,
                muted,
            });
        }
    }

    fn continue_push_subscribe(&self, answer_id: u64, details_json: &str, allowed: bool) {
        HubTabAdapter::continue_push_subscribe(self, answer_id, details_json, allowed);
    }

    fn start_display_capture(&self, tab_id: TabId, view_id: u64, answer_id: u64, target_id: Option<&str>) {
        HubTabAdapter::start_display_capture(self, tab_id, view_id, answer_id, target_id);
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

    fn exit_pointer_lock_for_tab(&self, tab_id: TabId) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "pointer_lock.exit")?;
        hub::connection().post_or_log(server::ViewExitPointerLock { view_id });
        Ok(())
    }

    fn import_cookies(&self, cookies_json: &str) -> Result<usize, CommandError> {
        hub::connection()
            .send_sync(server::ZendiaImportCookies {
                cookies_json: libipc_rust::wire::Utf8String::from(cookies_json),
            })
            .map(|reply| reply.imported as usize)
            .map_err(|error| CommandError::Failed(format!("import_cookies failed: {error}")))
    }

    fn clear_site_data(&self, base_domain: &str) -> CommandResult {
        push::forget_push_subscriptions_of_base_domain(base_domain);
        hub::connection().post_or_log(server::ZendiaClearSiteData {
            base_domain: libipc_rust::wire::Utf8String::from(base_domain),
        });
        Ok(())
    }

    fn read_engine_settings(&self) -> Option<String> {
        let reply = hub::connection().send_sync(server::ZendiaEngineSettings).ok()?;
        reply.settings_json.as_str().ok().map(str::to_string)
    }

    fn set_engine_setting(&self, name: &str, value_json: &str) -> CommandResult {
        hub::connection().post_or_log(server::ZendiaSetEngineSetting {
            name: libipc_rust::wire::Utf8String::from(name),
            value_json: libipc_rust::wire::Utf8String::from(value_json),
        });
        Ok(())
    }

    fn change_engine_settings(&self, changes: serde_json::Value) -> CommandResult {
        self.post_settings_change(changes);
        Ok(())
    }

    fn estimate_browsing_data(&self, request_id: u64, since_ms: i64) -> CommandResult {
        hub::connection().post_or_log(server::ZendiaEstimateBrowsingData { request_id, since_ms });
        Ok(())
    }

    fn clear_browsing_data(&self, request_id: u64, options_json: &str) -> CommandResult {
        hub::connection().post_or_log(server::ZendiaClearBrowsingData {
            request_id,
            options_json: libipc_rust::wire::Utf8String::from(options_json),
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
        // NB: A find always shows every match since upstream removed the Highlight All option.
        _highlight_all: bool,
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
        let parsed = url.and_then(|input| location::url_for_location(input, &self.core.search_url()));
        self.open_url_tab(parsed, after, activate)
    }

    fn new_tab_in_window(
        &self,
        window_id: WindowId,
        url: Option<&str>,
        after: Option<TabId>,
        activate: bool,
        is_private: bool,
    ) -> CommandResult {
        let parsed = url.and_then(|input| location::url_for_location(input, &self.core.search_url()));
        if let Some(u) = parsed.as_ref()
            && let s = u.as_str()
            && s.starts_with(zendia_browser_core::stub::HANDOVER_SCHEME)
            && self.core.take_handover(s)
        {
            return Ok(());
        }
        self.create_and_adopt_tab_in_window(window_id, parsed, after, activate, is_private)
            .map(|_| ())
    }

    fn close_tab_immediately(&self, tab_id: TabId) -> CommandResult {
        let view_id = self.core.model().tab(tab_id).and_then(|t| t.view_id).or_else(|| {
            self.view_to_tab
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .iter()
                .find(|(_, tid)| **tid == tab_id)
                .map(|(vid, _)| *vid)
        });
        self.discarded_tabs
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&tab_id);
        self.restored_session_histories
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&tab_id);
        let Some(view_id) = view_id else {
            return Ok(());
        };
        self.view_to_tab
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        self.capabilities
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        self.loads_after_restore
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        self.embedder_focus_reported
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        self.sync_automation_waiters
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .retain(|_, (vid, _)| *vid != view_id);
        self.automation_requests
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .retain(|_, (vid, _, _)| *vid != view_id);
        self.clear_view_media_tracking(view_id, tab_id);
        self.core.feed_engine_wake_lock(view_id, false);
        crate::ui::page::surface_store::clear_global_view_mounts(view_id);
        crate::runtime::remove_view_frames_any_thread(view_id);
        let hub = hub::connection();
        hub.post_or_log(server::ViewPrepareForImmediateClose { view_id });
        hub.post_or_log(server::DestroyView { view_id });
        Ok(())
    }

    fn request_close_preflight(&self, tab_id: TabId, request_id: u64) -> bool {
        let Some(view_id) = self.core.model().tab(tab_id).and_then(|t| t.view_id) else {
            return false;
        };
        hub::connection().post_or_log(server::ViewRequestClosePreflight { view_id, request_id });
        true
    }

    fn reset_private_browsing_session(&self) {
        hub::connection().post_or_log(server::ResetPrivateBrowsingSession);
    }

    fn session_history_snapshot_hex(&self, tab_id: TabId) -> Option<String> {
        let model = self.core.model();
        if model.private_tabs.contains(&tab_id) {
            return None;
        }
        let view_id = model.tab(tab_id).and_then(|t| t.view_id)?;
        drop(model);
        let reply = hub::connection()
            .send_sync(server::ViewSessionHistorySnapshot { view_id })
            .ok()?;
        let snapshot = reply.snapshot?;
        hub_protocol::encode_session_history_snapshot_hex(&snapshot).ok()
    }

    fn set_restored_session_history_hex(&self, tab_id: TabId, snapshot_hex: String) {
        if snapshot_hex.is_empty() {
            return;
        }
        self.set_restored_session_history(tab_id, SessionHistoryBlob::from_hex(&snapshot_hex));
    }

    fn set_restored_session_history(&self, tab_id: TabId, snapshot: SessionHistoryBlob) {
        if snapshot.is_empty() {
            return;
        }
        self.restored_session_histories
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(tab_id, snapshot);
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
            crate::ui::chrome::sidebar::favicon::purge_dead_entries();
            crate::runtime::trim_process_memory();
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
            // Its script dialogs go meanwhile, as upstream's tabs do while closing.
            self.core.feed_page_dialogs_suppressed(tab_id, true);
            hub::connection().post_or_log(server::ViewRequestClose { view_id });
        }
        Ok(())
    }

    fn activate_tab(&self, tab_id: TabId) -> CommandResult {
        let has_media_sessions = !self.core.model().media_sessions.is_empty();
        if self
            .core
            .model()
            .tab(tab_id)
            .is_some_and(|tab| self.is_lazy_empty_tab(tab))
        {
            hub::connection().post_or_log(server::ActiveViewChanged { view_id: None });
            self.core.feed_tab_activated(Some(tab_id));
            if has_media_sessions {
                self.wake_media_poller();
            }
            return Ok(());
        }
        if let Some((new_view_id, _)) = self.wake_tab_view(tab_id, true)? {
            self.activate_view_for_tab(new_view_id, tab_id);
            if has_media_sessions {
                self.wake_media_poller();
            }
            return Ok(());
        }
        let view_id = self.view_id_for_tab(tab_id, "tab.activate")?;
        self.activate_view_for_tab(view_id, tab_id);
        if has_media_sessions {
            self.wake_media_poller();
        }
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
            if self.core.model().active_tab.is_none() {
                hub::connection().post_or_log(server::ActiveViewChanged { view_id: None });
            }
            return Ok(());
        };
        if !tab.is_loading
            && let Some(snapshot_hex) = self.session_history_snapshot_hex(tab_id)
        {
            self.set_restored_session_history_hex(tab_id, snapshot_hex);
        }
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
        self.loads_after_restore
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        self.embedder_focus_reported
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&view_id);
        self.sync_automation_waiters
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .retain(|_, (vid, _)| *vid != view_id);
        self.automation_requests
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .retain(|_, (vid, _, _)| *vid != view_id);
        self.clear_view_media_tracking(view_id, tab_id);
        self.core.feed_engine_wake_lock(view_id, false);
        crate::ui::page::surface_store::clear_global_view_mounts(view_id);
        crate::runtime::remove_view_frames_any_thread(view_id);
        self.core.set_tab_view_id(tab_id, None);
        hub.post_or_log(server::DestroyView { view_id });
        if self.core.model().active_tab.is_none() {
            hub.post_or_log(server::ActiveViewChanged { view_id: None });
        }
        Ok(())
    }

    fn new_background_tab(
        &self,
        url: Option<&str>,
        owner: &zendia_browser_core::background_tabs::BackgroundTabOwner,
    ) -> Result<TabId, CommandError> {
        let parsed = url
            .filter(|s| !s.is_empty())
            .map(|s| URL_URL::from_serialization(s.to_string()));
        self.open_background_tab_returning_id(parsed, owner.clone(), None)
    }

    fn wake_tab(&self, tab_id: TabId) -> CommandResult {
        let _ = self.wake_tab_view(tab_id, true)?;
        Ok(())
    }

    fn reload(&self, tab_id: TabId, bypass_cache: bool) -> CommandResult {
        if self
            .core
            .model()
            .tab(tab_id)
            .is_some_and(|tab| self.is_lazy_empty_tab(tab))
        {
            return Ok(());
        }
        // Reloading an unloaded tab is loading it.
        if self.wake_tab_view(tab_id, true)?.is_some() {
            return Ok(());
        }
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
        let Some(url) = location::url_for_location(input, &self.core.search_url()) else {
            return Err(CommandError::InvalidArgument {
                command: "navigation.load_url".to_string(),
                message: "location input is empty".to_string(),
            });
        };
        if url.as_str() == "about:newtab"
            && self
                .core
                .model()
                .tab(tab_id)
                .is_some_and(|tab| self.is_lazy_empty_tab(tab))
        {
            return Ok(());
        }
        // An unloaded tab loads in place, behind the current one, as a discarded tab does in Chrome when an extension
        // navigates it; its back history is kept.
        let woken = self.wake_tab_view(tab_id, false)?;
        let view_id = match woken {
            Some((view_id, _)) => view_id,
            None => self.view_id_for_tab(tab_id, "navigation.load_url")?,
        };
        let is_private = self.core.model().private_tabs.contains(&tab_id);
        let upgraded = self.core.apply_https_only_upgrade(url.as_str(), is_private);
        let url = if upgraded != url.as_str() {
            URL_URL::from_serialization(upgraded)
        } else {
            url
        };
        if woken.is_some_and(|(_, restored)| restored) {
            self.loads_after_restore
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .insert(view_id, url);
            return Ok(());
        }
        load_in_hub(view_id, url);
        Ok(())
    }

    fn inspect_element(&self, tab_id: TabId) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "page.inspect_element")?;
        hub::connection().post_or_log(server::ViewInspectContextMenuElement { view_id });
        Ok(())
    }

    fn copy_context_menu_image(&self, tab_id: TabId) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "page.copy_image")?;
        // The page answers with the image as `AppInsertClipboardItem`.
        hub::connection().post_or_log(server::ViewCopyContextMenuImage { view_id });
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

    fn media_session_control(&self, tab_id: TabId, control: zendia_browser_core::media::MediaControl) -> CommandResult {
        self.send_media_session_control(tab_id, control)
    }

    fn pip_toggle_for_tab(&self, tab_id: TabId, video_ref: Option<u64>, auto_pip: bool) -> CommandResult {
        self.request_pip_toggle_for_tab(tab_id, video_ref, auto_pip)
    }

    fn pip_close(&self, pip_view_id: u64, video_keeps_playing: bool) -> CommandResult {
        self.send_pip_close(pip_view_id, video_keeps_playing)
    }

    fn pip_control(
        &self,
        owner_tab_id: TabId,
        pip_view_id: u64,
        action: zendia_browser_core::pip::PipControlAction,
    ) -> CommandResult {
        self.send_pip_control(owner_tab_id, pip_view_id, action)
    }

    fn select_dropdown_choose(&self, tab_id: TabId, item_id: Option<u32>) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "page.select_dropdown_choose")?;
        let request_id = self
            .select_dropdown_requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&view_id)
            .unwrap_or(0);
        hub::connection().post_or_log(server::ViewSelectDropdownClosed {
            view_id,
            request_id,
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
        let Some(parsed) = location::url_for_location(url, &self.core.search_url()) else {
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

    fn toggle_devtools_enabled(&self) -> CommandResult {
        self.do_toggle_devtools_enabled()
    }
    fn launch_devtools_client(&self, active_tab_id: Option<TabId>) -> CommandResult {
        self.do_launch_devtools_client(active_tab_id)
    }
    fn request_process_snapshots(&self) -> CommandResult {
        self.do_request_process_snapshots()
    }
    fn terminate_process(&self, pid: i64) -> CommandResult {
        self.do_terminate_process(pid)
    }
    fn set_shows_line_box_borders(&self, enabled: bool) -> CommandResult {
        self.do_set_shows_line_box_borders(enabled)
    }
    fn set_shows_caret_hit_test_debug_overlay(&self, enabled: bool) -> CommandResult {
        self.do_set_shows_caret_hit_test_debug_overlay(enabled)
    }
    fn set_shows_compositor_layers(&self, enabled: bool) -> CommandResult {
        self.do_set_shows_compositor_layers(enabled)
    }
    fn set_shows_tab_performance_monitor(&self, enabled: bool) -> CommandResult {
        self.do_set_shows_tab_performance_monitor(enabled)
    }
    fn compositor_layer_set_hidden(&self, tab_id: TabId, layer_id: u64, hidden: bool) -> CommandResult {
        self.do_compositor_layer_set_hidden(tab_id, layer_id, hidden)
    }
    fn compositor_layer_set_selected(&self, tab_id: TabId, layer_ids: &[u64]) -> CommandResult {
        self.do_compositor_layer_set_selected(tab_id, layer_ids)
    }
    fn compositor_layer_set_hovered(&self, tab_id: TabId, layer_id: Option<u64>) -> CommandResult {
        self.do_compositor_layer_set_hovered(tab_id, layer_id)
    }
    fn compositor_layer_show_only(&self, tab_id: TabId, layer_ids: &[u64]) -> CommandResult {
        self.do_compositor_layer_show_only(tab_id, layer_ids)
    }
    fn compositor_layer_show_all(&self, tab_id: TabId) -> CommandResult {
        self.do_compositor_layer_show_all(tab_id)
    }
    fn compositor_layer_reset_raster_counts(&self, tab_id: TabId) -> CommandResult {
        self.do_compositor_layer_reset_raster_counts(tab_id)
    }
    fn debug_dump(&self, tab_id: Option<TabId>, kind: zendia_browser_core::devtools::DebugDumpKind) -> CommandResult {
        self.do_debug_dump(tab_id, kind)
    }
    fn debug_collect_garbage(&self, tab_id: TabId) -> CommandResult {
        self.do_debug_collect_garbage(tab_id)
    }
    fn debug_report_leaked_documents(&self, tab_id: TabId) -> CommandResult {
        self.do_debug_report_leaked_documents(tab_id)
    }
    fn debug_crash_current_page(&self, tab_id: TabId) -> CommandResult {
        self.do_debug_crash_current_page(tab_id)
    }
    fn debug_crash_compositor(&self) -> CommandResult {
        self.do_debug_crash_compositor()
    }
    fn set_user_agent(&self, user_agent: &str) -> CommandResult {
        self.do_set_user_agent(user_agent)
    }
    fn set_navigator_compatibility_mode(
        &self,
        mode: zendia_browser_core::devtools::NavigatorCompatMode,
    ) -> CommandResult {
        self.do_set_navigator_compatibility_mode(mode)
    }
    fn set_scripting_enabled(&self, enabled: bool) -> CommandResult {
        self.do_set_scripting_enabled(enabled)
    }
    fn set_blocks_pop_ups(&self, enabled: bool) -> CommandResult {
        self.do_set_blocks_pop_ups(enabled)
    }
    fn set_preferred_contrast(&self, contrast: zendia_browser_core::devtools::PreferredContrast) -> CommandResult {
        self.do_set_preferred_contrast(contrast)
    }
    fn set_preferred_motion(&self, motion: zendia_browser_core::devtools::PreferredMotion) -> CommandResult {
        self.do_set_preferred_motion(motion)
    }
    fn undo(&self, tab_id: TabId) -> CommandResult {
        self.do_undo(tab_id)
    }
    fn redo(&self, tab_id: TabId) -> CommandResult {
        self.do_redo(tab_id)
    }
    fn request_search_suggestions(&self, engine_name: &str, query: &str) -> Option<u64> {
        self.do_request_search_suggestions(engine_name, query)
    }
    fn cancel_search_suggestions(&self, request_id: u64) -> CommandResult {
        self.do_cancel_search_suggestions(request_id)
    }
    fn sync_search_engine_settings(
        &self,
        engine: &SearchEngine,
        custom_engines: &[SearchEngine],
        suggestions_enabled: bool,
    ) -> CommandResult {
        self.do_sync_search_engine_settings(engine, custom_engines, suggestions_enabled)
    }
    fn request_website_issue_report(&self, tab_id: TabId) -> CommandResult {
        self.do_request_website_issue_report(tab_id)
    }
    fn set_view_is_fullscreen(&self, view_id: u64, is_fullscreen: bool) {
        // The page goes on with its fullscreen steps (`fullscreenchange`, the promise) once it hears this, and reads
        // its size then: upstream sends it with the new viewport size. The page area takes its new size a frame or
        // two later, so this waits for that size and goes right after it (or after a moment, if it does not change).
        pending_viewport_fullscreen()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(view_id, is_fullscreen);
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(400));
            flush_pending_viewport_fullscreen(view_id);
        });
    }

    fn exit_view_fullscreen(&self, view_id: u64) {
        hub::connection().post_or_log(server::ViewExitFullscreen { view_id });
    }

    fn deny_view_fullscreen_window(&self, view_id: u64) {
        hub::connection().post_or_log(server::ViewDenyFullscreenWindow { view_id });
    }
}

/// Returns the incremental scroll motion to dispatch directly to the compositor's native wheel path.
///
/// When a page has an explicit scroll-area focus (`zs`/`zl`/`[z`/`]z`), incremental Vim scroll motions must
/// bypass the viewport-center wheel shortcut and run through the Automation World so the locked container
/// scrolls directly (without chaining into the main page or firing outside wheel events) and refreshes its
/// focus border state.
fn should_use_compositor_wheel_scroll(
    request: &AutomationRequest,
    has_scroll_focus: bool,
) -> Option<(zendia_automation::ScrollMotion, u32)> {
    if has_scroll_focus {
        return None;
    }
    match request {
        AutomationRequest::Scroll { motion, count }
            if !matches!(
                motion,
                zendia_automation::ScrollMotion::Top | zendia_automation::ScrollMotion::Bottom
            ) =>
        {
            Some((*motion, *count))
        }
        _ => None,
    }
}

/// A tab's new Hub view, whichever session it was created in.
struct CreatedTabView {
    view_id: u64,
    state: Hub_ViewState,
}

/// A space's container ("Profile"); none for the ordinary session ("Default").
fn container_of_space(
    model: &zendia_browser_core::model::BrowserModel,
    space: zendia_browser_core::model::SpaceId,
) -> Option<String> {
    let profile = model.space_appearance(space).profile;
    let profile = profile.trim();
    (!profile.is_empty() && !profile.eq_ignore_ascii_case("default")).then(|| profile.to_string())
}

/// Creates a tab's Hub view, in the container's browsing session when it has one.
fn create_tab_view(request: Hub_NewViewRequest, container: Option<String>) -> Result<CreatedTabView, String> {
    let hub = hub::connection();
    match container {
        Some(container) => hub
            .send_sync(server::ZendiaCreateViewInContainer {
                request,
                container: container.into(),
            })
            .map(|created| CreatedTabView {
                view_id: created.view_id,
                state: created.state,
            })
            .map_err(|error| error.to_string()),
        None => hub
            .send_sync(server::CreateView { request })
            .map(|created| CreatedTabView {
                view_id: created.view_id,
                state: created.state,
            })
            .map_err(|error| error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zendia_automation::ScrollMotion;

    #[test]
    fn compositor_wheel_scroll_shortcut_bypasses_when_scroll_focus_is_locked() {
        let down = AutomationRequest::Scroll {
            motion: ScrollMotion::Down,
            count: 3,
        };
        let half_down = AutomationRequest::Scroll {
            motion: ScrollMotion::HalfPageDown,
            count: 1,
        };
        let top = AutomationRequest::Scroll {
            motion: ScrollMotion::Top,
            count: 1,
        };

        assert_eq!(
            should_use_compositor_wheel_scroll(&down, false),
            Some((ScrollMotion::Down, 3))
        );
        assert_eq!(
            should_use_compositor_wheel_scroll(&half_down, false),
            Some((ScrollMotion::HalfPageDown, 1))
        );
        assert_eq!(should_use_compositor_wheel_scroll(&top, false), None);

        // When a scroll region is explicitly locked (`zs`), every scroll motion routes through Automation World.
        assert_eq!(should_use_compositor_wheel_scroll(&down, true), None);
        assert_eq!(should_use_compositor_wheel_scroll(&half_down, true), None);
        assert_eq!(should_use_compositor_wheel_scroll(&top, true), None);
        assert_eq!(
            should_use_compositor_wheel_scroll(&AutomationRequest::ScrollReset, false),
            None
        );
    }
}
