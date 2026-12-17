/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! End-to-end Web Chat Ask controller (`ZendiaWebChatAsk` + `ZendiaWebChatDock` + `ZendiaWebChatChild` orchestration).
//!
//! Owns the canonical per-site auxiliary Hub views, gathers selections/pages/links/images/regions/tabs via Automation
//! World (plus cookie-authenticated fetches and painted-frame crops), renders Zendia prompt templates, drives all 8
//! built-in chat site adapters (plus custom sites) with trusted Hub clicks and Enter fallback, watches replies for
//! replying/unseen badge state, and puts replies back into remembered editable page fields.

use crate::agents::crop_frame_to_png;
use crate::hub_adapter::HubTabAdapter;
use base64::Engine as _;
use freya::elements::image::ImageHandle;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use zendia_automation::{AutomationRequest, AutomationResponse, WebChatFilePayload};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::commands::Command;
use zendia_browser_core::contributions::SidePanelId;
use zendia_browser_core::dnd::DragPayload;
use zendia_browser_core::model::{ChatSite, ChatSiteId, TabId};
use zendia_browser_core::picker::{PickerItem, PickerLayout, PickerRequest};
use zendia_browser_core::region::RegionRect;
use zendia_browser_core::stub::StubBackend;
use zendia_browser_core::webchat::{
    AskKind, AskTabContent, AskTemplateInput, DEFAULT_PAGE_LIMIT, DEFAULT_TEXT_LIMIT, MAX_ASK_TABS, MAX_DROPPED_BYTES,
    MAX_DROPPED_IMAGE_BYTES, TOAST_NO_IMAGE, TOAST_NO_REPLY, TOAST_NO_SELECTION, WEBCHAT_PANEL_ID, WebChatAskRequest,
    WebChatAskTarget, WebChatImageAttachment, WebChatPutBackTarget, WebChatSiteStatus, ask_prompt,
    decode_image_data_url, dropped_image_filename, filter_dropped_files, find_prompt, infer_mime_type, is_same_address,
    language_name, prompts_for, render_prompt_template, sniff_image_mime, template_values, toast_file_failed,
    toast_no_attach, toast_not_ready, toast_upload_stuck, topic_of, unquote_reply, word_count,
};

const QUERY_TIMEOUT: Duration = Duration::from_secs(8);
const LOAD_TIMEOUT: Duration = Duration::from_secs(20);
const READY_TIMEOUT: Duration = Duration::from_secs(30);
const DROP_READY_IDLE_TIMEOUT: Duration = Duration::from_secs(5);
const PROBE_INTERVAL: Duration = Duration::from_millis(250);
const SEND_POLL_INTERVAL: Duration = Duration::from_millis(180);
const SEND_TIMEOUT: Duration = Duration::from_secs(45);
const ENTER_AFTER: Duration = Duration::from_millis(2500);
const CONFIRM_SENT_TIMEOUT: Duration = Duration::from_millis(4000);
const ATTACH_SHOWN_TIMEOUT: Duration = Duration::from_millis(2500);
const ATTACH_TAKEN_TIMEOUT: Duration = Duration::from_millis(5000);
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(60);
const UPLOAD_SETTLE: Duration = Duration::from_millis(600);
const WATCH_INTERVAL: Duration = Duration::from_millis(600);
const NO_REPLY_TIMEOUT: Duration = Duration::from_secs(90);
const REPLY_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const MAX_FETCH_BYTES: usize = 8 * 1024 * 1024;
const LINK_FETCH_TIMEOUT: Duration = Duration::from_secs(10);
const IMAGE_FETCH_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_HTTP_REDIRECTS: usize = 5;

/// Callback providing the latest painted CPU frame, DPR, and zoom level of a live browser tab.
pub type TabFrameProvider = Arc<dyn Fn(TabId) -> Option<(ImageHandle, f64, f32)> + Send + Sync>;

#[derive(Clone)]
struct PreparedAsk {
    target: WebChatAskTarget,
    tab_id: Option<TabId>,
    kind: AskKind,
    input: AskTemplateInput,
    files: Vec<WebChatFilePayload>,
    page_topic: Option<String>,
    remember_put_back: bool,
    lang_code: String,
    default_send: bool,
}

/// What a drop on the agent becomes ([`WebChatController::agent_drop`]).
pub struct AgentDropResult {
    /// The message text: the prompt when one was chosen, else what the drop adds (text, an address).
    pub text: String,
    /// Files to attach as `(name, MIME type, bytes)`.
    pub files: Vec<(String, String, Vec<u8>)>,
    /// Whether the message goes at once.
    pub send: bool,
}

/// A toast when nothing could be read from a drop (an image a page would not give, a video with no frame).
const TOAST_DROP_UNREADABLE: &str = "Could not read what was dropped.";

/// A toast when a prompt about a video frame finds no picture (audio, or a page that would not give its frame).
const TOAST_NO_FRAME: &str = "No video frame to ask about.";

/// The source hint the Automation World reads as "the video playing in this page" (`webChatImage`).
const PLAYING_VIDEO_HINT: &str = "zendia:playing-video";

/// A drop, read: what its prompts fill in and what it attaches.
#[derive(Clone)]
struct DropSubject {
    /// The prompts' kind (`None`: files, which only attach).
    kind: Option<AskKind>,
    input: AskTemplateInput,
    files: Vec<WebChatFilePayload>,
    page_topic: Option<String>,
    tab_id: Option<TabId>,
    /// A page or link with readable text: the title its Markdown file is named after.
    page_title_for_file: Option<String>,
}

impl DropSubject {
    /// What a drop puts in a chat site's box without a prompt: the text itself, or the kind's "Ask…" template (a
    /// page's or link's title, address and text; each tab's; an image's or frame's source).
    fn plain_webchat_text(&self) -> String {
        match self.kind {
            Some(AskKind::Selection) => self.input.text.clone(),
            Some(kind) => {
                let values = template_values(&self.input, DEFAULT_TEXT_LIMIT, DEFAULT_PAGE_LIMIT);
                render_prompt_template(&ask_prompt(kind).prompt, &values)
                    .trim_end()
                    .to_string()
            }
            None => String::new(),
        }
    }

    /// What a drop puts in the agent's message without a prompt (its content goes as files).
    fn plain_agent_text(&self) -> String {
        let input = &self.input;
        match self.kind {
            Some(AskKind::Selection) => input.text.clone(),
            Some(AskKind::Link) => input.url.clone(),
            Some(AskKind::Page | AskKind::Video) => {
                if input.title.trim().is_empty() || input.title == input.url {
                    input.url.clone()
                } else {
                    format!("{} \u{2014} {}", input.title, input.url)
                }
            }
            Some(AskKind::Tabs) => input
                .tabs
                .iter()
                .map(|t| format!("{} \u{2014} {}", t.title, t.url))
                .collect::<Vec<_>>()
                .join("\n"),
            _ => String::new(),
        }
    }

    /// The readable text of a dropped page, link or tabs, as Markdown files.
    fn content_files(&self) -> Vec<(String, String, Vec<u8>)> {
        let as_file = |title: &str, url: &str, text: &str| {
            let stem: String = title
                .chars()
                .map(|c| {
                    if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' {
                        c
                    } else {
                        ' '
                    }
                })
                .collect::<String>()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let stem: String = stem.chars().take(60).collect();
            let stem = if stem.is_empty() { "page".to_string() } else { stem };
            let body = format!("# {title}\n\n{url}\n\n{}\n", text.trim());
            (format!("{stem}.md"), "text/markdown".to_string(), body.into_bytes())
        };
        match self.kind {
            Some(AskKind::Link | AskKind::Page) => self
                .page_title_for_file
                .as_ref()
                .map(|title| vec![as_file(title, &self.input.url, &self.input.page)])
                .unwrap_or_default(),
            Some(AskKind::Tabs) => self
                .input
                .tabs
                .iter()
                .filter(|t| !t.text.trim().is_empty())
                .map(|t| as_file(&t.title, &t.url, &t.text))
                .collect(),
            _ => Vec::new(),
        }
    }
}

#[derive(Clone)]
struct PutBackRecord {
    tab_id: TabId,
    site_id: ChatSiteId,
    view_id: u64,
    reply_text: Option<String>,
    ready: bool,
}

struct ControllerState {
    views: HashMap<(ChatSiteId, Option<String>), u64>,
    site_topics: HashMap<(ChatSiteId, Option<String>), String>,
    site_status: BTreeMap<ChatSiteId, WebChatSiteStatus>,
    panel_open: bool,
    active_site: Option<ChatSiteId>,
    put_back: Option<PutBackRecord>,
    prepared: HashMap<String, PreparedAsk>,
    watch_gen: HashMap<ChatSiteId, u64>,
    active_image_mark_tab: Option<TabId>,
}

/// Process-wide Web Chat controller bridging `BrowserCore`, `HubTabAdapter`, `WebChatPanel`, and Automation World.
pub struct WebChatController {
    core: Arc<StubBackend>,
    adapter: Arc<HubTabAdapter>,
    frame_provider: TabFrameProvider,
    inner: Mutex<ControllerState>,
    view_create_lock: Mutex<()>,
    views_seq: AtomicU64,
    next_token: AtomicU64,
}

impl WebChatController {
    pub fn new(core: Arc<StubBackend>, adapter: Arc<HubTabAdapter>, frame_provider: TabFrameProvider) -> Arc<Self> {
        let initial_site = core.model().active_chat_site_id.clone();
        Arc::new(Self {
            core,
            adapter,
            frame_provider,
            inner: Mutex::new(ControllerState {
                views: HashMap::new(),
                site_topics: HashMap::new(),
                site_status: BTreeMap::new(),
                panel_open: false,
                active_site: initial_site,
                put_back: None,
                prepared: HashMap::new(),
                watch_gen: HashMap::new(),
                active_image_mark_tab: None,
            }),
            view_create_lock: Mutex::new(()),
            views_seq: AtomicU64::new(0),
            next_token: AtomicU64::new(1),
        })
    }

    // ----------------------------------------------------------------------------------------------------------------
    // Canonical per-site Hub view registry (shared by WebChatPanel UI and background Ask workers)
    // ----------------------------------------------------------------------------------------------------------------

    pub fn views_generation(&self) -> u64 {
        self.views_seq.load(Ordering::Acquire)
    }

    fn active_container(&self) -> Option<String> {
        self.core.model().webchat_active_container()
    }

    pub fn view_for_site(&self, site_id: &ChatSiteId) -> Option<u64> {
        let key = (site_id.clone(), self.active_container());
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .views
            .get(&key)
            .copied()
    }

    pub fn ensure_view_for_site(&self, site: &ChatSite) -> Option<u64> {
        let container = self.active_container();
        let key = (site.id.clone(), container.clone());
        // Fast path when view already exists.
        if let Some(view_id) = self
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .views
            .get(&key)
            .copied()
            && self.adapter.has_view(view_id)
        {
            return Some(view_id);
        }
        // Serialize creation so the WebChatPanel UI thread and background Ask workers never race to create two Hub
        // views for the same chat site and account container.
        let _create_guard = self.view_create_lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(view_id) = self
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .views
            .get(&key)
            .copied()
        {
            if self.adapter.has_view(view_id) {
                return Some(view_id);
            }
            self.inner.lock().unwrap_or_else(|e| e.into_inner()).views.remove(&key);
        }
        let view_id = self
            .adapter
            .create_auxiliary_view_in_container(&site.url, container.as_deref())?;
        {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            st.views.insert(key, view_id);
        }
        self.views_seq.fetch_add(1, Ordering::AcqRel);
        Some(view_id)
    }

    /// Destroys all live Web Chat auxiliary views belonging to a removed account container.
    pub fn remove_container_views(&self, container: &str) {
        let removed_ids: Vec<u64> = {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let mut ids = Vec::new();
            st.views.retain(|(_, c), vid| {
                if c.as_deref() == Some(container) {
                    ids.push(*vid);
                    false
                } else {
                    true
                }
            });
            st.site_topics.retain(|(_, c), _| c.as_deref() != Some(container));
            ids
        };
        for view_id in removed_ids {
            self.adapter.destroy_auxiliary_view(view_id);
        }
        self.views_seq.fetch_add(1, Ordering::AcqRel);
    }

    pub fn is_loading(&self, site_id: &ChatSiteId) -> bool {
        let Some(view_id) = self.view_for_site(site_id) else {
            return true;
        };
        self.adapter.is_auxiliary_loading(view_id)
    }

    pub fn reload_site(&self, site_id: &ChatSiteId) {
        if let Some(view_id) = self.view_for_site(site_id) {
            self.adapter.reload_auxiliary_view(view_id);
        }
    }

    pub fn navigate_home(&self, site: &ChatSite) {
        let key = (site.id.clone(), self.active_container());
        let view_id = {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            st.site_topics.remove(&key);
            st.views.get(&key).copied()
        };
        if let Some(view_id) = view_id {
            self.adapter.navigate_auxiliary_view(view_id, &site.url);
        }
    }

    pub fn new_chat_all(&self) {
        let model = self.core.model();
        let container = model.webchat_active_container();
        let sites = model.chat_sites.clone();
        let open_views: Vec<(ChatSite, u64)> = {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            st.site_topics.retain(|(_, c), _| c != &container);
            sites
                .into_iter()
                .filter_map(|site| {
                    let vid = st.views.get(&(site.id.clone(), container.clone())).copied()?;
                    Some((site, vid))
                })
                .collect()
        };
        for (site, view_id) in open_views {
            self.adapter.navigate_auxiliary_view(view_id, &site.url);
        }
    }

    // ----------------------------------------------------------------------------------------------------------------
    // Panel / active site / badge lifecycle notifications
    // ----------------------------------------------------------------------------------------------------------------

    pub fn on_panel_visibility(&self, open: bool) {
        let status_snapshot = {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            st.panel_open = open;
            if open && let Some(active) = st.active_site.clone().or_else(|| self.core.model().active_chat_site_id) {
                st.active_site = Some(active.clone());
                if let Some(entry) = st.site_status.get_mut(&active) {
                    entry.unseen = false;
                }
            }
            st.site_status.clone()
        };
        self.core.feed_webchat_site_status(status_snapshot);
    }

    pub fn on_site_seen(&self, site_id: &ChatSiteId) {
        let status_snapshot = {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            st.active_site = Some(site_id.clone());
            if let Some(entry) = st.site_status.get_mut(site_id) {
                entry.unseen = false;
            }
            st.site_status.clone()
        };
        self.core.feed_webchat_site_status(status_snapshot);
    }

    pub fn on_picker_closed(&self) {
        let tab_id = {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            st.active_image_mark_tab.take()
        };
        if let Some(tab_id) = tab_id {
            let adapter = Arc::clone(&self.adapter);
            thread::spawn(move || {
                let _ = adapter.eval_automation_sync(tab_id, AutomationRequest::WebChatUnmarkImages, QUERY_TIMEOUT);
            });
        }
    }

    // ----------------------------------------------------------------------------------------------------------------
    // Public entry points invoked from BrowserRuntime on CoreEvent / ViewRequest
    // ----------------------------------------------------------------------------------------------------------------

    /// Runs a structured Web Chat Ask request asynchronously on a worker thread.
    pub fn run_ask(self: &Arc<Self>, request: WebChatAskRequest) {
        let this = Arc::clone(self);
        let _ = thread::Builder::new().name("zendia-webchat-ask".into()).spawn(move || {
            this.execute_ask(request);
        });
    }

    /// Resolves a prompt chosen from the Web Chat prompt picker (`webchat.ask_prepared`).
    pub fn run_prepared_ask(self: &Arc<Self>, token: String, prompt_id: String, send: bool) {
        let prepared = {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            st.prepared.remove(&token)
        };
        let Some(prep) = prepared else { return };
        let this = Arc::clone(self);
        let _ = thread::Builder::new()
            .name("zendia-webchat-prepared".into())
            .spawn(move || {
                this.dispatch_prepared(prep, &prompt_id, send);
            });
    }

    /// Labels visible on-screen images on `tab_id` and opens the keyboard image picker (or picks directly if only 1).
    pub fn pick_image(self: &Arc<Self>, tab_id: Option<TabId>, site_id: Option<ChatSiteId>, all: bool) {
        let this = Arc::clone(self);
        let _ = thread::Builder::new()
            .name("zendia-webchat-pick-image".into())
            .spawn(move || {
                let resolved_tab = tab_id.or_else(|| this.core.model().active_tab);
                let Some(tab_id) = resolved_tab else {
                    this.core.show_webchat_toast(TOAST_NO_IMAGE);
                    return;
                };
                let Ok(data) = this.eval_tab_webchat(tab_id, AutomationRequest::WebChatMarkImages) else {
                    this.core.show_webchat_toast(TOAST_NO_IMAGE);
                    return;
                };
                let items = data.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
                if items.is_empty() {
                    this.core.show_webchat_toast(TOAST_NO_IMAGE);
                    return;
                }
                if items.len() == 1
                    && let Some(mark) = items[0].get("mark").and_then(Value::as_str)
                {
                    let target = if all {
                        WebChatAskTarget::All
                    } else {
                        WebChatAskTarget::Site(site_id)
                    };
                    this.execute_ask(WebChatAskRequest {
                        target,
                        tab_id: Some(tab_id),
                        kind: Some(AskKind::Image),
                        image_mark: Some(mark.to_string()),
                        ..Default::default()
                    });
                    return;
                }

                {
                    let mut st = this.inner.lock().unwrap_or_else(|e| e.into_inner());
                    st.active_image_mark_tab = Some(tab_id);
                }
                let picker_items: Vec<PickerItem> = items
                    .iter()
                    .filter_map(|entry| {
                        let mark = entry.get("mark").and_then(Value::as_str)?;
                        let label = entry.get("label").and_then(Value::as_str).unwrap_or("Image");
                        let w = entry.get("width").and_then(Value::as_u64).unwrap_or(0);
                        let h = entry.get("height").and_then(Value::as_u64).unwrap_or(0);
                        let mut item = PickerItem::new(
                            format!("img-{mark}"),
                            format!("[{}] {label}", mark.to_ascii_uppercase()),
                            "webchat.pick_image_chosen",
                        )
                        .key(mark.to_string())
                        .detail(format!("{w}\u{00d7}{h}"))
                        .arg("tab_id", tab_id.0.to_string())
                        .arg("mark", mark.to_string());
                        if let Some(ref sid) = site_id {
                            item = item.arg("site_id", sid.0.clone());
                        }
                        if all {
                            item = item.arg("all", "true");
                        }
                        Some(item)
                    })
                    .collect();
                let picker = PickerRequest::new(
                    "webchat-pick-image",
                    "Pick an image to ask about",
                    PickerLayout::List,
                    picker_items,
                );
                this.core.open_custom_picker(picker);
            });
    }

    /// Handles a cropped region PNG captured for Web Chat by opening the `region` prompt picker.
    pub fn handle_region_captured(
        self: &Arc<Self>,
        tab_id: Option<TabId>,
        png_bytes: Vec<u8>,
        site_id: Option<ChatSiteId>,
        all: bool,
    ) {
        let model = self.core.model();
        let tab = tab_id
            .and_then(|id| model.tab(id).cloned())
            .or_else(|| model.active_tab().cloned());
        let title = tab.as_ref().map(|t| t.display_title()).unwrap_or_default();
        let url = tab.as_ref().map(|t| t.url.clone()).unwrap_or_default();
        let lang_code = model
            .webchat_recent_languages
            .first()
            .cloned()
            .unwrap_or_else(|| "en".to_string());
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png_bytes);
        let prep = PreparedAsk {
            target: if all {
                WebChatAskTarget::All
            } else {
                WebChatAskTarget::Site(site_id)
            },
            tab_id: tab.as_ref().map(|t| t.id).or(tab_id),
            kind: AskKind::Region,
            input: AskTemplateInput {
                title,
                url: url.clone(),
                lang: language_name(&lang_code),
                ..Default::default()
            },
            files: vec![WebChatFilePayload {
                name: "region.png".to_string(),
                mime: "image/png".to_string(),
                data_base64: b64,
            }],
            page_topic: topic_of(&url),
            remember_put_back: false,
            lang_code,
            default_send: true,
        };
        self.open_prompt_picker(prep);
    }

    /// Puts the latest finished Web Chat reply back into the remembered editable field on the page.
    pub fn put_reply(self: &Arc<Self>, tab_id_hint: Option<TabId>) {
        let this = Arc::clone(self);
        let _ = thread::Builder::new()
            .name("zendia-webchat-put-reply".into())
            .spawn(move || {
                this.execute_put_reply(tab_id_hint);
            });
    }

    /// Attaches dropped local files to the target (or active) chat site without clearing or sending.
    pub fn attach_dropped_files(self: &Arc<Self>, site_id: Option<ChatSiteId>, paths: Vec<PathBuf>) {
        let this = Arc::clone(self);
        let _ = thread::Builder::new()
            .name("zendia-webchat-drop-files".into())
            .spawn(move || {
                this.execute_drop_files(site_id, paths);
            });
    }

    /// Fetches or reads a dropped image and attaches it to the target (or active) chat site without clearing or sending.
    pub fn attach_dropped_image(self: &Arc<Self>, site_id: Option<ChatSiteId>, image: WebChatImageAttachment) {
        let this = Arc::clone(self);
        let _ = thread::Builder::new()
            .name("zendia-webchat-drop-image".into())
            .spawn(move || {
                this.execute_drop_image(site_id, image);
            });
    }

    /// Passes dropped plain text / links through to the chat site's page as normal drop data.
    pub fn drop_data(
        self: &Arc<Self>,
        site_id: Option<ChatSiteId>,
        text: Option<String>,
        urls: Vec<String>,
        title: Option<String>,
        local_x: Option<f32>,
        local_y: Option<f32>,
    ) {
        let this = Arc::clone(self);
        let _ = thread::Builder::new()
            .name("zendia-webchat-drop-data".into())
            .spawn(move || {
                this.execute_drop_data(site_id, text, urls, title, local_x, local_y);
            });
    }

    /// Something dropped on the web chat panel that asks about itself (`dnd.ask`): with `prompt_id` its prompt is sent
    /// at once to `target`; without one, its content (a page's or link's text, an image, a video frame, files, text)
    /// goes into the site's box, unsent.
    pub fn ask_dropped(self: &Arc<Self>, payload: DragPayload, target: WebChatAskTarget, prompt_id: Option<String>) {
        let this = Arc::clone(self);
        let _ = thread::Builder::new()
            .name("zendia-webchat-drop-ask".into())
            .spawn(move || {
                let Some(subject) = this.resolve_drop_subject(&payload) else {
                    this.core.show_webchat_toast(TOAST_DROP_UNREADABLE);
                    return;
                };
                if prompt_id.is_some() && subject.kind == Some(AskKind::Video) && subject.files.is_empty() {
                    this.core.show_webchat_toast(TOAST_NO_FRAME);
                    return;
                }
                match (prompt_id, subject.kind) {
                    (Some(prompt_id), Some(kind)) => {
                        let lang_code = this.ask_language();
                        let prep = PreparedAsk {
                            target,
                            tab_id: subject.tab_id,
                            kind,
                            input: subject.input,
                            files: subject.files,
                            page_topic: subject.page_topic,
                            remember_put_back: false,
                            lang_code,
                            default_send: true,
                        };
                        this.dispatch_prepared(prep, &prompt_id, true);
                    }
                    _ => {
                        let text = subject.plain_webchat_text();
                        this.deliver_to_targets(&target, text, subject.files, false, None, None);
                    }
                }
            });
    }

    /// What a drop on the agent becomes, off the UI thread: the message text, the files to attach (name, MIME, bytes)
    /// and whether it sends at once (a prompt was chosen). Page and link content goes as a Markdown file.
    pub fn agent_drop(&self, payload: &DragPayload, prompt_id: Option<&str>) -> Result<AgentDropResult, &'static str> {
        let subject = self.resolve_drop_subject(payload).ok_or(TOAST_DROP_UNREADABLE)?;
        let mut files: Vec<(String, String, Vec<u8>)> = subject
            .files
            .iter()
            .filter_map(|f| {
                let bytes = base64::engine::general_purpose::STANDARD.decode(&f.data_base64).ok()?;
                Some((f.name.clone(), f.mime.clone(), bytes))
            })
            .collect();
        if prompt_id.is_some() && subject.kind == Some(AskKind::Video) && subject.files.is_empty() {
            return Err(TOAST_NO_FRAME);
        }
        if let (Some(prompt_id), Some(kind)) = (prompt_id, subject.kind) {
            let custom_json = self.core.model().settings.webchat_custom_prompts_json.clone();
            let prompt = find_prompt(prompt_id, kind, &custom_json).ok_or(TOAST_DROP_UNREADABLE)?;
            let mut input = subject.input.clone();
            input.lang = language_name(&self.ask_language());
            let values = template_values(&input, DEFAULT_TEXT_LIMIT, DEFAULT_PAGE_LIMIT);
            let text = render_prompt_template(&prompt.prompt, &values);
            return Ok(AgentDropResult {
                text,
                files,
                send: true,
            });
        }
        files.extend(subject.content_files());
        Ok(AgentDropResult {
            text: subject.plain_agent_text(),
            files,
            send: false,
        })
    }

    fn ask_language(&self) -> String {
        self.core
            .model()
            .webchat_recent_languages
            .first()
            .cloned()
            .unwrap_or_else(|| "en".to_string())
    }

    /// Reads what a drop stands for: the text, a link's page, an image's bytes, a tab's page (or each tab's), the
    /// frame a video shows with its time, or files.
    fn resolve_drop_subject(&self, payload: &DragPayload) -> Option<DropSubject> {
        let model = self.core.model();
        let lang = language_name(&self.ask_language());
        let active_tab = model.active_tab;
        let tab_meta = |tid: TabId| {
            model
                .tab(tid)
                .map(|t| (t.display_title(), t.url.clone()))
                .unwrap_or_default()
        };
        let subject = match payload {
            DragPayload::Text { text } => {
                let text = text.trim().to_string();
                if text.is_empty() {
                    return None;
                }
                let (title, url) = active_tab.map(tab_meta).unwrap_or_default();
                DropSubject {
                    kind: Some(AskKind::Selection),
                    page_topic: topic_of(&url),
                    input: AskTemplateInput {
                        text,
                        title,
                        url,
                        lang,
                        ..Default::default()
                    },
                    files: Vec::new(),
                    tab_id: active_tab,
                    page_title_for_file: None,
                }
            }
            DragPayload::Link { .. } | DragPayload::HistoryEntry { .. } | DragPayload::Bookmark { .. } => {
                let (url, title) = match payload {
                    DragPayload::HistoryEntry { url, title, .. } | DragPayload::Bookmark { url, title, .. } => {
                        (url.clone(), Some(title.clone()))
                    }
                    DragPayload::Link { url, title } => (url.clone(), title.clone()),
                    _ => return None,
                };
                let (fetched_title, page) = self.fetch_link_text(active_tab, &url);
                let title = Some(fetched_title)
                    .filter(|t| !t.trim().is_empty())
                    .or(title.filter(|t| !t.trim().is_empty()))
                    .unwrap_or_else(|| url.clone());
                DropSubject {
                    kind: Some(AskKind::Link),
                    page_topic: topic_of(&url),
                    page_title_for_file: (!page.trim().is_empty()).then(|| title.clone()),
                    input: AskTemplateInput {
                        title,
                        url,
                        page,
                        lang,
                        ..Default::default()
                    },
                    files: Vec::new(),
                    tab_id: active_tab,
                }
            }
            DragPayload::Image {
                url,
                path,
                title,
                source_tab_id,
                bytes,
                mime,
            } => {
                let (name, mime, bytes) = self.resolve_dropped_image_bytes(WebChatImageAttachment {
                    url: url.clone(),
                    path: path.clone(),
                    title: title.clone(),
                    source_tab_id: *source_tab_id,
                    bytes: bytes.clone(),
                    mime: mime.clone(),
                })?;
                let tab = source_tab_id.or(active_tab);
                let (title, url) = tab.map(tab_meta).unwrap_or_default();
                DropSubject {
                    kind: Some(AskKind::Image),
                    page_topic: topic_of(&url),
                    input: AskTemplateInput {
                        title,
                        url,
                        lang,
                        ..Default::default()
                    },
                    files: vec![WebChatFilePayload {
                        name,
                        mime,
                        data_base64: base64::engine::general_purpose::STANDARD.encode(&bytes),
                    }],
                    tab_id: tab,
                    page_title_for_file: None,
                }
            }
            DragPayload::Tabs { tab_ids } if tab_ids.len() == 1 => {
                let tid = tab_ids[0];
                let (title, url, page) = self.read_tab_page(tid);
                DropSubject {
                    kind: Some(AskKind::Page),
                    page_topic: topic_of(&url),
                    page_title_for_file: (!page.trim().is_empty()).then(|| title.clone()),
                    input: AskTemplateInput {
                        title,
                        url,
                        page,
                        lang,
                        ..Default::default()
                    },
                    files: Vec::new(),
                    tab_id: Some(tid),
                }
            }
            DragPayload::Tabs { tab_ids } => {
                let tabs: Vec<AskTabContent> = tab_ids
                    .iter()
                    .take(MAX_ASK_TABS)
                    .map(|&tid| {
                        let (title, url, text) = self.read_tab_page(tid);
                        AskTabContent { title, url, text }
                    })
                    .collect();
                if tabs.is_empty() {
                    return None;
                }
                DropSubject {
                    kind: Some(AskKind::Tabs),
                    page_topic: None,
                    input: AskTemplateInput {
                        lang,
                        tabs,
                        ..Default::default()
                    },
                    files: Vec::new(),
                    tab_id: tab_ids.first().copied(),
                    page_title_for_file: None,
                }
            }
            DragPayload::Video {
                tab_id,
                url,
                title,
                time_ms,
            } => {
                let data = self
                    .eval_tab_webchat(
                        *tab_id,
                        AutomationRequest::WebChatImage {
                            click_x: None,
                            click_y: None,
                            mark: None,
                            src: Some(PLAYING_VIDEO_HINT.to_string()),
                        },
                    )
                    .ok()
                    .filter(|d| d.get("found").and_then(Value::as_bool).unwrap_or(false));
                // Audio has no picture: the drop is then its link at the time only.
                let file = data
                    .as_ref()
                    .and_then(|d| self.resolve_image_payload(*tab_id, Some(d), None, true));
                let (tab_title, tab_url) = tab_meta(*tab_id);
                let secs = data
                    .as_ref()
                    .and_then(|d| d.get("time").and_then(Value::as_f64))
                    .or(time_ms.map(|ms| ms as f64 / 1000.0));
                let page_url = if tab_url.is_empty() { url.clone() } else { tab_url };
                let at_url = secs
                    .map(|secs| zendia_browser_core::dnd::timestamped_url(&page_url, secs))
                    .unwrap_or(page_url);
                let name = title.clone().filter(|t| !t.trim().is_empty()).unwrap_or(tab_title);
                let title = match secs {
                    Some(secs) => format!("{name} at {}", zendia_browser_core::dnd::format_media_time(secs)),
                    None => name,
                };
                DropSubject {
                    kind: Some(AskKind::Video),
                    page_topic: topic_of(&at_url),
                    input: AskTemplateInput {
                        title,
                        url: at_url,
                        lang,
                        ..Default::default()
                    },
                    files: file.into_iter().collect(),
                    tab_id: Some(*tab_id),
                    page_title_for_file: None,
                }
            }
            DragPayload::Files { .. } | DragPayload::Download { .. } => {
                let files: Vec<WebChatFilePayload> = filter_dropped_files(&payload.local_paths())
                    .into_iter()
                    .filter_map(|path| {
                        let bytes = std::fs::read(&path).ok()?;
                        let mime = infer_mime_type(&path, &bytes);
                        let name = path.file_name()?.to_str()?.to_string();
                        Some(WebChatFilePayload {
                            name,
                            mime,
                            data_base64: base64::engine::general_purpose::STANDARD.encode(&bytes),
                        })
                    })
                    .collect();
                if files.is_empty() {
                    return None;
                }
                DropSubject {
                    kind: None,
                    page_topic: None,
                    input: AskTemplateInput {
                        lang,
                        ..Default::default()
                    },
                    files,
                    tab_id: None,
                    page_title_for_file: None,
                }
            }
        };
        Some(subject)
    }

    /// A tab's page as `(title, url, text)`: read from its live page, else fetched from its address (an unloaded
    /// tab), else only its title and address.
    fn read_tab_page(&self, tab_id: TabId) -> (String, String, String) {
        let model = self.core.model();
        let (title, url) = model
            .tab(tab_id)
            .map(|t| (t.display_title(), t.url.clone()))
            .unwrap_or_default();
        if self.adapter.view_id_for_tab_opt(tab_id).is_some()
            && let Ok(data) = self.eval_tab_webchat(tab_id, AutomationRequest::WebChatPage)
        {
            let text = data.get("text").and_then(Value::as_str).unwrap_or("").to_string();
            if !text.trim().is_empty() {
                let title = data
                    .get("title")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or(title);
                let url = data
                    .get("url")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or(url);
                return (title, url, text);
            }
        }
        if url.starts_with("http://") || url.starts_with("https://") {
            let (fetched_title, text) = self.fetch_link_text(Some(tab_id), &url);
            let title = if fetched_title.trim().is_empty() {
                title
            } else {
                fetched_title
            };
            return (title, url, text);
        }
        (title, url, String::new())
    }

    // ----------------------------------------------------------------------------------------------------------------
    // Internal execution: gathering, prompt picker, delivery, reply watching, put-back
    // ----------------------------------------------------------------------------------------------------------------

    fn execute_ask(self: &Arc<Self>, request: WebChatAskRequest) {
        let model = self.core.model();
        let lang_code = request
            .lang
            .clone()
            .or_else(|| model.webchat_recent_languages.first().cloned())
            .unwrap_or_else(|| "en".to_string());
        let lang_display = language_name(&lang_code);

        // Literal prompt shortcut (used by direct `Command::WebChatAsk { site_id, prompt }`).
        if let Some(literal) = request.literal_prompt.clone()
            && request.prompt_id.is_none()
            && request.kind.is_none()
        {
            let tab_url = request
                .tab_id
                .or(model.active_tab)
                .and_then(|tid| model.tab(tid))
                .map(|t| t.url.clone())
                .unwrap_or_default();
            self.deliver_to_targets(
                &request.target,
                literal,
                Vec::new(),
                request.send,
                topic_of(&tab_url),
                None,
            );
            return;
        }

        let active_tab_id = request.tab_id.or(model.active_tab);
        let Some(gathered) = self.gather_subject(&request, active_tab_id, &lang_code, &lang_display) else {
            return;
        };

        if let Some(ref prompt_id) = request.prompt_id {
            self.dispatch_prepared(gathered, prompt_id, request.send);
        } else {
            self.open_prompt_picker(gathered);
        }
    }

    fn gather_subject(
        &self,
        request: &WebChatAskRequest,
        tab_id: Option<TabId>,
        lang_code: &str,
        lang_display: &str,
    ) -> Option<PreparedAsk> {
        let model = self.core.model();
        match request.kind {
            Some(AskKind::Tabs) => {
                let ids: Vec<TabId> = if !request.tab_ids.is_empty() {
                    request.tab_ids.iter().copied().take(MAX_ASK_TABS).collect()
                } else {
                    model
                        .tabs
                        .iter()
                        .filter(|t| model.active_space.is_none() || t.space_id == model.active_space)
                        .map(|t| t.id)
                        .take(MAX_ASK_TABS)
                        .collect()
                };
                if ids.is_empty() {
                    self.core.show_webchat_toast(TOAST_NO_SELECTION);
                    return None;
                }
                let mut tab_contents = Vec::with_capacity(ids.len());
                for tid in ids {
                    let tab_meta = model.tab(tid);
                    let fallback_title = tab_meta.map(|t| t.display_title()).unwrap_or_default();
                    let fallback_url = tab_meta.map(|t| t.url.clone()).unwrap_or_default();
                    let (title, url, text) = match self.eval_tab_webchat(tid, AutomationRequest::WebChatPage) {
                        Ok(data) => (
                            data.get("title")
                                .and_then(Value::as_str)
                                .filter(|s| !s.is_empty())
                                .unwrap_or(&fallback_title)
                                .to_string(),
                            data.get("url")
                                .and_then(Value::as_str)
                                .filter(|s| !s.is_empty())
                                .unwrap_or(&fallback_url)
                                .to_string(),
                            data.get("text").and_then(Value::as_str).unwrap_or("").to_string(),
                        ),
                        Err(_) => (fallback_title, fallback_url, String::new()),
                    };
                    tab_contents.push(AskTabContent { title, url, text });
                }
                Some(PreparedAsk {
                    target: request.target.clone(),
                    tab_id,
                    kind: AskKind::Tabs,
                    input: AskTemplateInput {
                        lang: lang_display.to_string(),
                        tabs: tab_contents,
                        ..Default::default()
                    },
                    files: Vec::new(),
                    page_topic: None,
                    remember_put_back: false,
                    lang_code: lang_code.to_string(),
                    default_send: request.send,
                })
            }
            Some(AskKind::Link) => {
                let link_url = request.link_url.clone().unwrap_or_default();
                if link_url.is_empty() {
                    self.core.show_webchat_toast(TOAST_NO_SELECTION);
                    return None;
                }
                let (fetched_title, fetched_text) = self.fetch_link_text(tab_id, &link_url);
                let title = if !fetched_title.is_empty() {
                    fetched_title
                } else {
                    request.link_text.clone().unwrap_or_else(|| link_url.clone())
                };
                Some(PreparedAsk {
                    target: request.target.clone(),
                    tab_id,
                    kind: AskKind::Link,
                    input: AskTemplateInput {
                        title,
                        url: link_url.clone(),
                        page: fetched_text,
                        lang: lang_display.to_string(),
                        ..Default::default()
                    },
                    files: Vec::new(),
                    page_topic: topic_of(&link_url),
                    remember_put_back: false,
                    lang_code: lang_code.to_string(),
                    default_send: request.send,
                })
            }
            Some(AskKind::Image | AskKind::Video) => {
                let tid = tab_id?;
                let data = self
                    .eval_tab_webchat(
                        tid,
                        AutomationRequest::WebChatImage {
                            click_x: request.click_x,
                            click_y: request.click_y,
                            mark: request.image_mark.clone(),
                            src: request.media_url.clone(),
                        },
                    )
                    .ok();
                let tab_meta = model.tab(tid);
                let title = data
                    .as_ref()
                    .and_then(|d| d.get("title").and_then(Value::as_str))
                    .map(str::to_string)
                    .unwrap_or_else(|| tab_meta.map(|t| t.display_title()).unwrap_or_default());
                let url = data
                    .as_ref()
                    .and_then(|d| d.get("url").and_then(Value::as_str))
                    .map(str::to_string)
                    .unwrap_or_else(|| tab_meta.map(|t| t.url.clone()).unwrap_or_default());
                let is_video = data
                    .as_ref()
                    .and_then(|d| d.get("video").and_then(Value::as_bool))
                    .unwrap_or(request.kind == Some(AskKind::Video));
                let file = self.resolve_image_payload(tid, data.as_ref(), request.media_url.as_deref(), is_video);
                let Some(file) = file else {
                    self.core.show_webchat_toast(TOAST_NO_IMAGE);
                    return None;
                };
                Some(PreparedAsk {
                    target: request.target.clone(),
                    tab_id: Some(tid),
                    kind: if is_video { AskKind::Video } else { AskKind::Image },
                    input: AskTemplateInput {
                        title,
                        url: url.clone(),
                        lang: lang_display.to_string(),
                        ..Default::default()
                    },
                    files: vec![file],
                    page_topic: topic_of(&url),
                    remember_put_back: false,
                    lang_code: lang_code.to_string(),
                    default_send: request.send,
                })
            }
            Some(AskKind::Selection | AskKind::Editable) => {
                let tid = tab_id?;
                let data = self
                    .eval_tab_webchat(tid, AutomationRequest::WebChatSelection { remember: true })
                    .ok()?;
                let text = data
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if text.is_empty() {
                    self.core.show_webchat_toast(TOAST_NO_SELECTION);
                    return None;
                }
                let editable = data.get("editable").and_then(Value::as_bool).unwrap_or(false);
                let context = data.get("context").and_then(Value::as_str).unwrap_or("").to_string();
                let title = data.get("title").and_then(Value::as_str).unwrap_or("").to_string();
                let url = data.get("url").and_then(Value::as_str).unwrap_or("").to_string();
                let kind = if editable || request.kind == Some(AskKind::Editable) {
                    AskKind::Editable
                } else {
                    AskKind::Selection
                };
                Some(PreparedAsk {
                    target: request.target.clone(),
                    tab_id: Some(tid),
                    kind,
                    input: AskTemplateInput {
                        text,
                        context,
                        title,
                        url: url.clone(),
                        lang: lang_display.to_string(),
                        ..Default::default()
                    },
                    files: Vec::new(),
                    page_topic: topic_of(&url),
                    remember_put_back: editable,
                    lang_code: lang_code.to_string(),
                    default_send: request.send,
                })
            }
            Some(AskKind::Page) => self.gather_page(request, tab_id, lang_code, lang_display),
            Some(AskKind::Region) => None,
            None => {
                // Contextual Ask (`<leader>aa` / `webchat.ask` / `webchat.ask_about`): prefer selection if present,
                // otherwise fall back to the active page.
                if let Some(tid) = tab_id
                    && let Ok(sel) = self.eval_tab_webchat(tid, AutomationRequest::WebChatSelection { remember: true })
                {
                    let text = sel.get("text").and_then(Value::as_str).unwrap_or("").trim().to_string();
                    if !text.is_empty() {
                        let editable = sel.get("editable").and_then(Value::as_bool).unwrap_or(false);
                        let context = sel.get("context").and_then(Value::as_str).unwrap_or("").to_string();
                        let title = sel.get("title").and_then(Value::as_str).unwrap_or("").to_string();
                        let url = sel.get("url").and_then(Value::as_str).unwrap_or("").to_string();
                        return Some(PreparedAsk {
                            target: request.target.clone(),
                            tab_id: Some(tid),
                            kind: if editable {
                                AskKind::Editable
                            } else {
                                AskKind::Selection
                            },
                            input: AskTemplateInput {
                                text,
                                context,
                                title,
                                url: url.clone(),
                                lang: lang_display.to_string(),
                                ..Default::default()
                            },
                            files: Vec::new(),
                            page_topic: topic_of(&url),
                            remember_put_back: editable,
                            lang_code: lang_code.to_string(),
                            default_send: request.send,
                        });
                    }
                }
                self.gather_page(request, tab_id, lang_code, lang_display)
            }
        }
    }

    fn gather_page(
        &self,
        request: &WebChatAskRequest,
        tab_id: Option<TabId>,
        lang_code: &str,
        lang_display: &str,
    ) -> Option<PreparedAsk> {
        let model = self.core.model();
        let tid = tab_id?;
        let tab_meta = model.tab(tid);
        let fallback_title = tab_meta.map(|t| t.display_title()).unwrap_or_default();
        let fallback_url = tab_meta.map(|t| t.url.clone()).unwrap_or_default();
        let (title, url, page) = match self.eval_tab_webchat(tid, AutomationRequest::WebChatPage) {
            Ok(data) => (
                data.get("title")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&fallback_title)
                    .to_string(),
                data.get("url")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&fallback_url)
                    .to_string(),
                data.get("text").and_then(Value::as_str).unwrap_or("").to_string(),
            ),
            Err(_) => (fallback_title, fallback_url, String::new()),
        };
        Some(PreparedAsk {
            target: request.target.clone(),
            tab_id: Some(tid),
            kind: AskKind::Page,
            input: AskTemplateInput {
                title,
                url: url.clone(),
                page,
                lang: lang_display.to_string(),
                ..Default::default()
            },
            files: Vec::new(),
            page_topic: topic_of(&url),
            remember_put_back: false,
            lang_code: lang_code.to_string(),
            default_send: request.send,
        })
    }

    fn open_prompt_picker(&self, prep: PreparedAsk) {
        let custom_json = self.core.model().settings.webchat_custom_prompts_json.clone();
        let words = (!prep.input.text.is_empty()).then(|| word_count(&prep.input.text));
        let lang_display = language_name(&prep.lang_code);
        let prompts = prompts_for(prep.kind, words, &custom_json);
        let token = format!("wc-prep-{}", self.next_token.fetch_add(1, Ordering::Relaxed));
        let kind_title = match prep.kind {
            AskKind::Selection => "Ask about selected text",
            AskKind::Editable => "Ask about text in field",
            AskKind::Image => "Ask about image",
            AskKind::Video => "Ask about video frame",
            AskKind::Region => "Ask about screen region",
            AskKind::Link => "Ask about linked page",
            AskKind::Page => "Ask about this page",
            AskKind::Tabs => "Ask about tabs",
        };
        let is_all = matches!(prep.target, WebChatAskTarget::All);
        let items: Vec<PickerItem> = prompts
            .into_iter()
            .filter(|p| !is_all || p.send)
            .map(|p| {
                let mut label = p.label_for(&lang_display);
                if let Some(ref group) = p.group {
                    label = format!("{group}: {label}");
                }
                let mut item = PickerItem::new(format!("wc-prompt-{}", p.id), label, "webchat.ask_prepared")
                    .arg("token", token.clone())
                    .arg("prompt_id", p.id.clone())
                    .arg("send", if p.send && prep.default_send { "true" } else { "false" });
                if let Some(k) = p.key {
                    item = item.key(k.to_string());
                }
                item
            })
            .collect();
        {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            // Keep prepared table bounded in case user cancels previous pickers.
            if st.prepared.len() > 16 {
                st.prepared.clear();
            }
            st.prepared.insert(token, prep);
        }
        let picker = PickerRequest::new("webchat-prompt-picker", kind_title, PickerLayout::List, items);
        self.core.open_custom_picker(picker);
    }

    fn dispatch_prepared(self: &Arc<Self>, prep: PreparedAsk, prompt_id: &str, send_override: bool) {
        let custom_json = self.core.model().settings.webchat_custom_prompts_json.clone();
        let prompt = find_prompt(prompt_id, prep.kind, &custom_json).unwrap_or_else(|| ask_prompt(prep.kind));
        let values = template_values(&prep.input, DEFAULT_TEXT_LIMIT, DEFAULT_PAGE_LIMIT);
        let rendered = render_prompt_template(&prompt.prompt, &values);
        let effective_send = send_override && prompt.send;
        let target = match (&prep.target, &prompt.site) {
            (WebChatAskTarget::All, _) => WebChatAskTarget::All,
            (WebChatAskTarget::Site(_), Some(fixed_site)) => {
                WebChatAskTarget::Site(Some(ChatSiteId::new(fixed_site.clone())))
            }
            (other, _) => other.clone(),
        };
        let put_back_tab = if prep.remember_put_back && effective_send {
            prep.tab_id
        } else {
            None
        };
        self.deliver_to_targets(
            &target,
            rendered,
            prep.files,
            effective_send,
            prep.page_topic,
            put_back_tab,
        );
    }

    fn deliver_to_targets(
        self: &Arc<Self>,
        target: &WebChatAskTarget,
        prompt_text: String,
        files: Vec<WebChatFilePayload>,
        send: bool,
        page_topic: Option<String>,
        put_back_tab: Option<TabId>,
    ) {
        let model = self.core.model();
        let sites: Vec<ChatSite> = match target {
            WebChatAskTarget::All => model.chat_sites.clone(),
            WebChatAskTarget::Site(Some(id)) => model
                .chat_sites
                .iter()
                .find(|s| &s.id == id)
                .cloned()
                .into_iter()
                .collect(),
            WebChatAskTarget::Site(None) => model
                .active_chat_site()
                .or_else(|| model.chat_sites.first())
                .cloned()
                .into_iter()
                .collect(),
        };
        let Some(first_site) = sites.first().cloned() else {
            return;
        };

        // Select the primary site and open the Web Chat panel.
        let _ = self.core.invoke(Command::WebChatSelectSite {
            site_id: first_site.id.clone(),
        });
        let _ = self.core.invoke(Command::PanelOpen {
            panel_id: SidePanelId::new(WEBCHAT_PANEL_ID),
            focus: !send,
        });

        if sites.len() == 1 {
            self.deliver_to_site(first_site, prompt_text, files, send, page_topic, put_back_tab);
        } else {
            for (idx, site) in sites.into_iter().enumerate() {
                let this = Arc::clone(self);
                let text = prompt_text.clone();
                let att = files.clone();
                let topic = page_topic.clone();
                let pb = if idx == 0 { put_back_tab } else { None };
                let _ = thread::Builder::new()
                    .name(format!("zendia-webchat-site-{}", site.id.0))
                    .spawn(move || {
                        this.deliver_to_site(site, text, att, send, topic, pb);
                    });
            }
        }
    }

    fn deliver_to_site(
        self: &Arc<Self>,
        site: ChatSite,
        prompt_text: String,
        files: Vec<WebChatFilePayload>,
        send: bool,
        page_topic: Option<String>,
        put_back_tab: Option<TabId>,
    ) {
        let Some(view_id) = self.ensure_view_for_site(&site) else {
            self.core.show_webchat_toast(toast_not_ready(&site.name));
            return;
        };

        // Honor `newChatPerPage` (default true): different page topic starts a fresh chat on this site.
        let new_chat_per_page = self.core.model().settings.webchat_new_chat_per_page;
        if new_chat_per_page && let Some(ref topic) = page_topic {
            let topic_key = (site.id.clone(), self.active_container());
            let need_fresh = {
                let st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                st.site_topics.get(&topic_key).is_some_and(|prev| prev != topic)
            };
            if need_fresh {
                // Only navigate home if the site has moved away from its home page or already has replies.
                let probe_now = self.eval_view_webchat(
                    view_id,
                    AutomationRequest::WebChatProbe {
                        site: site.id.0.clone(),
                    },
                );
                let has_conversation = probe_now.as_ref().is_ok_and(|p| {
                    let cur_url = p.get("url").and_then(Value::as_str).unwrap_or("");
                    let replies = p.get("replies").and_then(Value::as_u64).unwrap_or(0);
                    replies > 0 || (!cur_url.is_empty() && !is_same_address(cur_url, &site.url))
                });
                if has_conversation {
                    self.adapter.navigate_auxiliary_view(view_id, &site.url);
                    self.wait_for_view_load(view_id);
                }
            }
            self.inner
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .site_topics
                .insert(topic_key, topic.clone());
        }

        // Wait for the chat site's composer box to become ready.
        let Some(probe) = self.wait_for_composer_ready(&site, view_id) else {
            self.core.show_webchat_toast(toast_not_ready(&site.name));
            return;
        };
        let before_replies = probe.get("replies").and_then(Value::as_u64).unwrap_or(0);
        let before_reply = probe.get("reply").and_then(Value::as_str).unwrap_or("").to_string();

        // Clear any leftover draft before composing an auto-sent Ask prompt.
        if send {
            let _ = self.eval_view_webchat(
                view_id,
                AutomationRequest::WebChatClear {
                    site: site.id.0.clone(),
                },
            );
        }

        // Attach files via paste -> file input -> drag-drop. The prompt goes in as soon as they show; only sending
        // waits for their upload.
        if !files.is_empty() && !self.attach_files(&site, view_id, &files) {
            self.core.show_webchat_toast(toast_no_attach(&site.name));
            return;
        }

        // Insert rendered prompt text.
        if !prompt_text.is_empty() {
            let _ = self.eval_view_webchat(
                view_id,
                AutomationRequest::WebChatInsertText {
                    site: site.id.0.clone(),
                    text: prompt_text,
                },
            );
        }

        if !send {
            let _ = self.eval_view_webchat(
                view_id,
                AutomationRequest::WebChatFocusComposer {
                    site: site.id.0.clone(),
                },
            );
            return;
        }

        if !files.is_empty() && !self.wait_for_uploads(&site, view_id, &files) {
            self.core.show_webchat_toast(toast_upload_stuck(&site.name));
            return;
        }

        // Submit via trusted Hub click on the enabled send button (falling back to trusted Enter on the composer).
        self.submit_and_confirm(&site, view_id, before_replies, &before_reply);

        // Start watching for the reply to finish.
        self.spawn_reply_watcher(site, view_id, before_replies, before_reply, put_back_tab);
    }

    fn wait_for_view_load(&self, view_id: u64) {
        let deadline = Instant::now() + LOAD_TIMEOUT;
        // Brief pause for navigation to flip `is_loading` on.
        thread::sleep(Duration::from_millis(120));
        while Instant::now() < deadline {
            if !self.adapter.is_auxiliary_loading(view_id) {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    fn resolve_target_site(&self, site_id: Option<ChatSiteId>) -> Option<ChatSite> {
        let model = self.core.model();
        match site_id {
            Some(id) => model.chat_sites.iter().find(|s| s.id == id).cloned(),
            None => model.active_chat_site().or_else(|| model.chat_sites.first()).cloned(),
        }
    }

    fn execute_drop_files(&self, site_id: Option<ChatSiteId>, paths: Vec<PathBuf>) {
        let Some(site) = self.resolve_target_site(site_id.clone()) else {
            return;
        };
        if let Some(explicit_id) = site_id {
            let _ = self.core.invoke(Command::WebChatSelectSite { site_id: explicit_id });
        }

        let filtered = filter_dropped_files(&paths);
        let mut files = Vec::with_capacity(filtered.len());
        for path in filtered {
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            if bytes.len() as u64 > MAX_DROPPED_BYTES {
                continue;
            }
            let mime = infer_mime_type(&path, &bytes);
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("file")
                .to_string();
            files.push(WebChatFilePayload {
                name,
                mime,
                data_base64: base64::engine::general_purpose::STANDARD.encode(&bytes),
            });
        }
        if files.is_empty() {
            self.core.show_webchat_toast(toast_file_failed(&site.name));
            return;
        }

        let Some(view_id) = self.ensure_view_for_site(&site) else {
            self.core.show_webchat_toast(toast_file_failed(&site.name));
            return;
        };
        if !self.wait_for_drop_ready(&site, view_id) || !self.attach_files(&site, view_id, &files) {
            self.core.show_webchat_toast(toast_file_failed(&site.name));
            return;
        }
        let _ = self.eval_view_webchat(
            view_id,
            AutomationRequest::WebChatFocusComposer {
                site: site.id.0.clone(),
            },
        );
    }

    fn execute_drop_image(&self, site_id: Option<ChatSiteId>, image: WebChatImageAttachment) {
        let Some(site) = self.resolve_target_site(site_id.clone()) else {
            return;
        };
        if let Some(explicit_id) = site_id {
            let _ = self.core.invoke(Command::WebChatSelectSite { site_id: explicit_id });
        }

        let Some(file) = self.resolve_dropped_image(image) else {
            self.core.show_webchat_toast(toast_no_attach(&site.name));
            return;
        };

        let Some(view_id) = self.ensure_view_for_site(&site) else {
            self.core.show_webchat_toast(toast_no_attach(&site.name));
            return;
        };
        if !self.wait_for_drop_ready(&site, view_id) || !self.attach_files(&site, view_id, &[file]) {
            self.core.show_webchat_toast(toast_no_attach(&site.name));
            return;
        }
        let _ = self.eval_view_webchat(
            view_id,
            AutomationRequest::WebChatFocusComposer {
                site: site.id.0.clone(),
            },
        );
    }

    fn execute_drop_data(
        &self,
        site_id: Option<ChatSiteId>,
        text: Option<String>,
        urls: Vec<String>,
        title: Option<String>,
        local_x: Option<f32>,
        local_y: Option<f32>,
    ) {
        let Some(site) = self.resolve_target_site(site_id) else {
            return;
        };
        let Some(view_id) = self
            .view_for_site(&site.id)
            .or_else(|| self.ensure_view_for_site(&site))
        else {
            return;
        };
        let _ = self.eval_view_webchat(
            view_id,
            AutomationRequest::WebChatDropData {
                site: site.id.0.clone(),
                text,
                urls,
                title,
                x: local_x.map(f64::from),
                y: local_y.map(f64::from),
            },
        );
    }

    fn resolve_dropped_image(&self, image: WebChatImageAttachment) -> Option<WebChatFilePayload> {
        let (name, mime, bytes) = self.resolve_dropped_image_bytes(image)?;
        Some(WebChatFilePayload {
            name,
            mime,
            data_base64: base64::engine::general_purpose::STANDARD.encode(&bytes),
        })
    }

    /// A dropped image as `(file name, MIME type, bytes)`: its own bytes, a local file, a `data:` URL, or fetched
    /// with the source tab's cookies.
    pub(crate) fn resolve_dropped_image_bytes(
        &self,
        image: WebChatImageAttachment,
    ) -> Option<(String, String, Vec<u8>)> {
        // 1. Direct bytes supplied by the OS drag source or engine drag payload.
        if let Some(bytes) = image.bytes {
            if bytes.is_empty() || bytes.len() > MAX_DROPPED_IMAGE_BYTES {
                return None;
            }
            let mime = image
                .mime
                .as_deref()
                .map(|m| m.split(';').next().unwrap_or("").trim().to_ascii_lowercase())
                .filter(|m| m.starts_with("image/"))
                .or_else(|| sniff_image_mime(&bytes).map(str::to_string))?;
            let name = dropped_image_filename(
                image.url.as_deref(),
                image.path.as_deref(),
                image.title.as_deref(),
                &mime,
            );
            return Some((name, mime, bytes));
        }

        // 2. Local image file (e.g. dragged from Zendia's Library Media or Media Preview).
        if let Some(path) = image.path {
            let meta = std::fs::metadata(&path).ok()?;
            if !meta.is_file() || meta.len() > MAX_DROPPED_BYTES {
                return None;
            }
            let bytes = std::fs::read(&path).ok()?;
            if bytes.is_empty() || bytes.len() as u64 > MAX_DROPPED_BYTES {
                return None;
            }
            let mime = image
                .mime
                .as_deref()
                .map(|m| m.split(';').next().unwrap_or("").trim().to_ascii_lowercase())
                .filter(|m| m.starts_with("image/"))
                .or_else(|| sniff_image_mime(&bytes).map(str::to_string))
                .unwrap_or_else(|| infer_mime_type(&path, &bytes));
            let name = dropped_image_filename(
                image.url.as_deref(),
                Some(path.as_path()),
                image.title.as_deref(),
                &mime,
            );
            return Some((name, mime, bytes));
        }

        // 3. URL (`data:` or `http:`/`https:` fetched with the source tab's cookies).
        let raw_url = image.url?.trim().to_string();
        if raw_url.is_empty() {
            return None;
        }
        if raw_url.len() >= 5 && raw_url[..5].eq_ignore_ascii_case("data:") {
            let (bytes, mime) = decode_image_data_url(&raw_url, MAX_DROPPED_IMAGE_BYTES)?;
            let name = dropped_image_filename(Some(&raw_url), None, image.title.as_deref(), &mime);
            return Some((name, mime, bytes));
        }

        let is_http = (raw_url.len() >= 7 && raw_url[..7].eq_ignore_ascii_case("http://"))
            || (raw_url.len() >= 8 && raw_url[..8].eq_ignore_ascii_case("https://"));
        let source_tab = image.source_tab_id.or_else(|| self.core.model().active_tab);
        if is_http {
            let source_view = source_tab.and_then(|tid| self.adapter.view_id_for_tab_opt(tid));
            let cookies = self
                .adapter
                .cookies_for_url(source_view, &raw_url)
                .or_else(|| source_view.and_then(|_| self.adapter.cookies_for_url(None, &raw_url)));
            if let Some((bytes, mime)) = fetch_url_bytes_with_limit(
                &raw_url,
                cookies.as_deref(),
                MAX_DROPPED_IMAGE_BYTES,
                IMAGE_FETCH_TIMEOUT,
            ) && !bytes.is_empty()
                && bytes.len() <= MAX_DROPPED_IMAGE_BYTES
                && mime.starts_with("image/")
            {
                let name = dropped_image_filename(Some(&raw_url), None, image.title.as_deref(), &mime);
                return Some((name, mime, bytes));
            }
        }

        // 4. Only the page can read it (a `blob:` URL, or a server that refuses a fetch from outside the page): the
        //    page that showed the image draws it.
        let tab_id = image.source_tab_id?;
        let data = self
            .eval_tab_webchat(
                tab_id,
                AutomationRequest::WebChatImage {
                    click_x: None,
                    click_y: None,
                    mark: None,
                    src: Some(raw_url.clone()),
                },
            )
            .ok()?;
        if !data.get("found").and_then(Value::as_bool).unwrap_or(false) {
            return None;
        }
        // Drawn by the page, or (a cross-origin image taints its canvas) cut from the painted page.
        let file = self.resolve_image_payload(tab_id, Some(&data), None, false)?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&file.data_base64)
            .ok()?;
        if bytes.is_empty() || bytes.len() > MAX_DROPPED_IMAGE_BYTES {
            return None;
        }
        let mime = Some(file.mime)
            .filter(|m| m.starts_with("image/"))
            .or_else(|| sniff_image_mime(&bytes).map(str::to_string))?;
        // Named by its type: a drawn image is a PNG whatever the URL said.
        let name = dropped_image_filename(None, None, image.title.as_deref(), &mime);
        Some((name, mime, bytes))
    }

    fn wait_for_drop_ready(&self, site: &ChatSite, view_id: u64) -> bool {
        let deadline = Instant::now() + READY_TIMEOUT;
        let mut saw_loading = false;
        let mut idle_since: Option<Instant> = None;
        let mut login_polls: u8 = 0;

        while Instant::now() < deadline {
            if self.adapter.is_auxiliary_loading(view_id) {
                saw_loading = true;
                idle_since = None;
                login_polls = 0;
                thread::sleep(PROBE_INTERVAL);
                continue;
            }
            if let Ok(probe) = self.eval_view_webchat(
                view_id,
                AutomationRequest::WebChatProbe {
                    site: site.id.0.clone(),
                },
            ) {
                if probe.get("ready").and_then(Value::as_bool).unwrap_or(false) {
                    if saw_loading {
                        thread::sleep(Duration::from_millis(250));
                    }
                    return true;
                }
                if probe.get("login").and_then(Value::as_bool).unwrap_or(false) {
                    login_polls = login_polls.saturating_add(1);
                    if login_polls >= 3 {
                        return false;
                    }
                } else {
                    login_polls = 0;
                }
            }
            let since = *idle_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= DROP_READY_IDLE_TIMEOUT {
                return false;
            }
            thread::sleep(PROBE_INTERVAL);
        }
        false
    }

    fn wait_for_composer_ready(&self, site: &ChatSite, view_id: u64) -> Option<Value> {
        let deadline = Instant::now() + READY_TIMEOUT;
        let mut saw_loading = false;
        while Instant::now() < deadline {
            if self.adapter.is_auxiliary_loading(view_id) {
                saw_loading = true;
                thread::sleep(PROBE_INTERVAL);
                continue;
            }
            if let Ok(probe) = self.eval_view_webchat(
                view_id,
                AutomationRequest::WebChatProbe {
                    site: site.id.0.clone(),
                },
            ) && probe.get("ready").and_then(Value::as_bool).unwrap_or(false)
            {
                if saw_loading {
                    // Brief hydration settle on freshly loaded pages.
                    thread::sleep(Duration::from_millis(250));
                }
                return Some(probe);
            }
            thread::sleep(PROBE_INTERVAL);
        }
        None
    }

    fn attach_files(&self, site: &ChatSite, view_id: u64, files: &[WebChatFilePayload]) -> bool {
        let names: Vec<String> = files.iter().map(|f| f.name.clone()).collect();
        let before_count = self
            .eval_view_webchat(
                view_id,
                AutomationRequest::WebChatAttachmentsCount {
                    site: site.id.0.clone(),
                    names: names.clone(),
                },
            )
            .ok()
            .and_then(|v| v.get("count").and_then(Value::as_u64))
            .unwrap_or(0);

        let mut attached = false;
        for way in ["paste", "input", "drop"] {
            let res = self.eval_view_webchat(
                view_id,
                AutomationRequest::WebChatAttach {
                    site: site.id.0.clone(),
                    way: way.to_string(),
                    files: files.to_vec(),
                },
            );
            let Ok(val) = res else {
                continue;
            };
            if !val.get("attempted").and_then(Value::as_bool).unwrap_or(false) {
                continue;
            }
            let wait_timeout =
                if way == "paste" && val.get("default_prevented").and_then(Value::as_bool).unwrap_or(false) {
                    ATTACH_TAKEN_TIMEOUT
                } else {
                    ATTACH_SHOWN_TIMEOUT
                };
            let wait_until = Instant::now() + wait_timeout;
            while Instant::now() < wait_until {
                if let Ok(info) = self.eval_view_webchat(
                    view_id,
                    AutomationRequest::WebChatAttachmentsCount {
                        site: site.id.0.clone(),
                        names: names.clone(),
                    },
                ) {
                    let count = info.get("count").and_then(Value::as_u64).unwrap_or(0);
                    let uploading = info.get("uploading").and_then(Value::as_bool).unwrap_or(false);
                    if count > before_count || uploading {
                        attached = true;
                        break;
                    }
                }
                thread::sleep(Duration::from_millis(120));
            }
            if attached {
                break;
            }
        }
        attached
    }

    /// Waits while the site shows its files uploading (its send button stays off until they're up), at most
    /// [`UPLOAD_TIMEOUT`]. False when they never finished.
    fn wait_for_uploads(&self, site: &ChatSite, view_id: u64, files: &[WebChatFilePayload]) -> bool {
        let names: Vec<String> = files.iter().map(|f| f.name.clone()).collect();
        let deadline = Instant::now() + UPLOAD_TIMEOUT;
        let mut quiet_since: Option<Instant> = None;
        while Instant::now() < deadline {
            let uploading = self
                .eval_view_webchat(
                    view_id,
                    AutomationRequest::WebChatAttachmentsCount {
                        site: site.id.0.clone(),
                        names: names.clone(),
                    },
                )
                .ok()
                .and_then(|v| v.get("uploading").and_then(Value::as_bool))
                .unwrap_or(false);
            if uploading {
                quiet_since = None;
            } else {
                let since = *quiet_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= UPLOAD_SETTLE {
                    return true;
                }
            }
            thread::sleep(Duration::from_millis(150));
        }
        false
    }

    fn submit_and_confirm(&self, site: &ChatSite, view_id: u64, before_replies: u64, before_reply: &str) {
        let start = Instant::now();
        let deadline = start + SEND_TIMEOUT;
        let mut clicked = false;
        let mut sent_via_enter = false;

        while Instant::now() < deadline {
            if let Ok(btn) = self.eval_view_webchat(
                view_id,
                AutomationRequest::WebChatSendButton {
                    site: site.id.0.clone(),
                },
            ) {
                let found = btn.get("found").and_then(Value::as_bool).unwrap_or(false);
                let enabled = btn.get("enabled").and_then(Value::as_bool).unwrap_or(false);
                if found
                    && enabled
                    && let (Some(x), Some(y)) = (
                        btn.get("x").and_then(Value::as_f64),
                        btn.get("y").and_then(Value::as_f64),
                    )
                {
                    self.adapter.click_auxiliary_view_at(view_id, x, y);
                    clicked = true;
                    break;
                }
                if start.elapsed() >= ENTER_AFTER {
                    if let (Some(cx), Some(cy)) = (
                        btn.get("composer_x").and_then(Value::as_f64),
                        btn.get("composer_y").and_then(Value::as_f64),
                    ) {
                        self.adapter.click_auxiliary_view_at(view_id, cx, cy);
                        thread::sleep(Duration::from_millis(40));
                    }
                    let _ = self.eval_view_webchat(
                        view_id,
                        AutomationRequest::WebChatFocusComposer {
                            site: site.id.0.clone(),
                        },
                    );
                    self.adapter
                        .send_trusted_key_to_view(view_id, "Enter", false, false, false, false);
                    sent_via_enter = true;
                    break;
                }
            }
            thread::sleep(SEND_POLL_INTERVAL);
        }

        // Confirm the prompt actually left the composer; if click did not trigger submission, try Enter once.
        let confirm_deadline = Instant::now() + CONFIRM_SENT_TIMEOUT;
        while Instant::now() < confirm_deadline {
            thread::sleep(Duration::from_millis(160));
            if let Ok(probe) = self.eval_view_webchat(
                view_id,
                AutomationRequest::WebChatProbe {
                    site: site.id.0.clone(),
                },
            ) {
                let draft = probe.get("draft").and_then(Value::as_str).unwrap_or("");
                let generating = probe.get("generating").and_then(Value::as_bool).unwrap_or(false);
                let replies = probe.get("replies").and_then(Value::as_u64).unwrap_or(0);
                let reply = probe.get("reply").and_then(Value::as_str).unwrap_or("");
                if draft.is_empty() || generating || replies > before_replies || reply != before_reply {
                    return;
                }
            }
        }
        if clicked && !sent_via_enter {
            let _ = self.eval_view_webchat(
                view_id,
                AutomationRequest::WebChatFocusComposer {
                    site: site.id.0.clone(),
                },
            );
            self.adapter
                .send_trusted_key_to_view(view_id, "Enter", false, false, false, false);
        }
    }

    fn spawn_reply_watcher(
        self: &Arc<Self>,
        site: ChatSite,
        view_id: u64,
        before_replies: u64,
        before_reply: String,
        put_back_tab: Option<TabId>,
    ) {
        let (watch_gen, status_snapshot, put_back_target) = {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let next_gen = st.watch_gen.get(&site.id).copied().unwrap_or(0).wrapping_add(1);
            st.watch_gen.insert(site.id.clone(), next_gen);
            let entry = st.site_status.entry(site.id.clone()).or_default();
            entry.replying = true;
            let pb_target = if let Some(tid) = put_back_tab {
                st.put_back = Some(PutBackRecord {
                    tab_id: tid,
                    site_id: site.id.clone(),
                    view_id,
                    reply_text: None,
                    ready: false,
                });
                Some(WebChatPutBackTarget {
                    tab_id: tid,
                    site_id: site.id.clone(),
                    ready: false,
                })
            } else {
                None
            };
            (next_gen, st.site_status.clone(), pb_target)
        };
        self.core.feed_webchat_site_status(status_snapshot);
        if let Some(target) = put_back_target {
            self.core.feed_webchat_put_back(Some(target));
        }

        let this = Arc::clone(self);
        let _ = thread::Builder::new()
            .name(format!("zendia-webchat-watch-{}", site.id.0))
            .spawn(move || {
                let started = Instant::now();
                let mut saw_activity = false;
                let mut last_reply = String::new();
                let mut stable_polls = 0u8;

                loop {
                    thread::sleep(WATCH_INTERVAL);
                    let still_current = {
                        let st = this.inner.lock().unwrap_or_else(|e| e.into_inner());
                        st.watch_gen.get(&site.id).copied() == Some(watch_gen)
                    };
                    if !still_current {
                        return;
                    }
                    if !this.adapter.has_view(view_id) {
                        break;
                    }
                    let elapsed = started.elapsed();
                    if elapsed >= REPLY_TIMEOUT || (!saw_activity && elapsed >= NO_REPLY_TIMEOUT) {
                        break;
                    }
                    let Ok(probe) = this.eval_view_webchat(
                        view_id,
                        AutomationRequest::WebChatProbe {
                            site: site.id.0.clone(),
                        },
                    ) else {
                        continue;
                    };
                    let generating = probe.get("generating").and_then(Value::as_bool).unwrap_or(false);
                    let replies = probe.get("replies").and_then(Value::as_u64).unwrap_or(0);
                    let reply = probe
                        .get("reply")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_string();

                    let has_new_reply = !reply.is_empty() && (replies > before_replies || reply != before_reply);
                    if generating || has_new_reply {
                        saw_activity = true;
                    }
                    if !generating && has_new_reply {
                        if reply == last_reply {
                            stable_polls = stable_polls.saturating_add(1);
                            if stable_polls >= 2 {
                                break;
                            }
                        } else {
                            last_reply = reply;
                            stable_polls = 1;
                        }
                    } else if generating {
                        if !reply.is_empty() {
                            last_reply = reply;
                        }
                        stable_polls = 0;
                    }
                }

                let (status_snapshot, pb_target) = {
                    let mut st = this.inner.lock().unwrap_or_else(|e| e.into_inner());
                    if st.watch_gen.get(&site.id).copied() != Some(watch_gen) {
                        return;
                    }
                    let is_visible_now = st.panel_open && st.active_site.as_ref() == Some(&site.id);
                    let entry = st.site_status.entry(site.id.clone()).or_default();
                    entry.replying = false;
                    if !last_reply.is_empty() && !is_visible_now {
                        entry.unseen = true;
                    }
                    let pb_update = if !last_reply.is_empty()
                        && let Some(ref mut pb) = st.put_back
                        && pb.site_id == site.id
                        && pb.view_id == view_id
                    {
                        pb.reply_text = Some(unquote_reply(&last_reply));
                        pb.ready = true;
                        Some(Some(WebChatPutBackTarget {
                            tab_id: pb.tab_id,
                            site_id: pb.site_id.clone(),
                            ready: true,
                        }))
                    } else {
                        None
                    };
                    (st.site_status.clone(), pb_update)
                };
                this.core.feed_webchat_site_status(status_snapshot);
                if let Some(target) = pb_target {
                    this.core.feed_webchat_put_back(target);
                }
            });
    }

    fn execute_put_reply(&self, tab_id_hint: Option<TabId>) {
        let record = {
            let st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            st.put_back.clone()
        };
        let Some(rec) = record else {
            self.core.show_webchat_toast(TOAST_NO_REPLY);
            return;
        };
        if let Some(hint) = tab_id_hint
            && hint != rec.tab_id
            && self.core.model().tab(rec.tab_id).is_none()
        {
            self.core.show_webchat_toast(TOAST_NO_REPLY);
            return;
        }
        // If watcher already cached the unquoted reply, use it; otherwise probe the site once for the latest reply.
        let reply = rec.reply_text.filter(|t| !t.is_empty()).or_else(|| {
            let probe = self
                .eval_view_webchat(
                    rec.view_id,
                    AutomationRequest::WebChatProbe {
                        site: rec.site_id.0.clone(),
                    },
                )
                .ok()?;
            let raw = probe.get("reply").and_then(Value::as_str)?.trim();
            (!raw.is_empty()).then(|| unquote_reply(raw))
        });
        let Some(text) = reply else {
            self.core.show_webchat_toast(TOAST_NO_REPLY);
            return;
        };

        match self.eval_tab_webchat(rec.tab_id, AutomationRequest::WebChatReplace { text }) {
            Ok(res) if res.get("ok").and_then(Value::as_bool).unwrap_or(false) => {
                // Keep the target active in case the user asks for another edit, or update tab focus.
                let _ = self.core.invoke(Command::TabActivate { tab_id: rec.tab_id });
            }
            _ => {
                {
                    let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                    st.put_back = None;
                }
                self.core.feed_webchat_put_back(None);
                self.core.show_webchat_toast(TOAST_NO_REPLY);
            }
        }
    }

    // ----------------------------------------------------------------------------------------------------------------
    // Helpers: Automation World evaluation, image resolution, link fetching
    // ----------------------------------------------------------------------------------------------------------------

    fn eval_tab_webchat(&self, tab_id: TabId, request: AutomationRequest) -> Result<Value, String> {
        match self.adapter.eval_automation_sync(tab_id, request, QUERY_TIMEOUT)? {
            AutomationResponse::WebChatResult { data } => Ok(data),
            AutomationResponse::Message { text } => Err(text),
            other => Err(format!("unexpected webchat tab response: {other:?}")),
        }
    }

    fn eval_view_webchat(&self, view_id: u64, request: AutomationRequest) -> Result<Value, String> {
        match self
            .adapter
            .eval_automation_view_sync(view_id, request, QUERY_TIMEOUT)?
        {
            AutomationResponse::WebChatResult { data } => Ok(data),
            AutomationResponse::Message { text } => Err(text),
            other => Err(format!("unexpected webchat view response: {other:?}")),
        }
    }

    fn resolve_image_payload(
        &self,
        tab_id: TabId,
        data: Option<&Value>,
        media_url: Option<&str>,
        is_video: bool,
    ) -> Option<WebChatFilePayload> {
        // 1. Direct canvas-drawn image/video frame from Automation World.
        if let Some(d) = data
            && let Some(b64) = d.get("data_base64").and_then(Value::as_str)
            && !b64.is_empty()
        {
            let name = d
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(if is_video { "video-frame.png" } else { "image.png" })
                .to_string();
            let mime = d.get("mime").and_then(Value::as_str).unwrap_or("image/png").to_string();
            return Some(WebChatFilePayload {
                name,
                mime,
                data_base64: b64.to_string(),
            });
        }

        // 2. Fetch `src` with the tab's cookies (for cross-origin images where `<canvas>` is tainted).
        let src = data
            .and_then(|d| d.get("src").and_then(Value::as_str))
            .filter(|s| !s.is_empty())
            .or(media_url);
        if let Some(url) = src
            && (url.starts_with("http://") || url.starts_with("https://"))
        {
            let view_id = self.adapter.view_id_for_tab_opt(tab_id);
            let cookies = self.adapter.cookies_for_url(view_id, url);
            if let Some((bytes, mime)) = fetch_url_bytes(url, cookies.as_deref()) {
                let ext = match mime.as_str() {
                    "image/jpeg" => "jpg",
                    "image/webp" => "webp",
                    "image/gif" => "gif",
                    "image/svg+xml" => "svg",
                    _ => "png",
                };
                return Some(WebChatFilePayload {
                    name: format!("image.{ext}"),
                    mime,
                    data_base64: base64::engine::general_purpose::STANDARD.encode(&bytes),
                });
            }
        }

        // 3. Fallback: crop the live painted tab frame to the element's viewport rect.
        if let Some(d) = data
            && let Some(r) = d.get("rect").and_then(Value::as_object)
            && let (Some(x), Some(y), Some(w), Some(h)) = (
                r.get("x").and_then(Value::as_f64),
                r.get("y").and_then(Value::as_f64),
                r.get("width").and_then(Value::as_f64),
                r.get("height").and_then(Value::as_f64),
            )
            && let Some((frame, dpr, zoom)) = (self.frame_provider)(tab_id)
        {
            let rect = RegionRect::new(x as f32, y as f32, w as f32, h as f32);
            if let Ok((png, _, _)) = crop_frame_to_png(&frame, Some(rect), false, dpr, zoom) {
                return Some(WebChatFilePayload {
                    name: if is_video { "video-frame.png" } else { "image.png" }.to_string(),
                    mime: "image/png".to_string(),
                    data_base64: base64::engine::general_purpose::STANDARD.encode(&png),
                });
            }
        }
        None
    }

    fn fetch_link_text(&self, tab_id: Option<TabId>, link_url: &str) -> (String, String) {
        // 1. Try page-context fetch first (preserves same-origin cookies/CORS seamlessly).
        if let Some(tid) = tab_id
            && let Ok(AutomationResponse::AgentResult { data }) = self.adapter.eval_automation_sync(
                tid,
                AutomationRequest::AgentFetch {
                    url: link_url.to_string(),
                    method: "GET".to_string(),
                    headers: BTreeMap::new(),
                    body: None,
                },
                QUERY_TIMEOUT,
            )
            && let Some(body) = data.get("body").and_then(Value::as_str)
            && !body.is_empty()
        {
            return extract_html_title_and_text(body);
        }
        // 2. Direct HTTP/HTTPS fetch with the tab's cookies.
        let view_id = tab_id.and_then(|tid| self.adapter.view_id_for_tab_opt(tid));
        let cookies = self.adapter.cookies_for_url(view_id, link_url);
        if let Some((bytes, _)) = fetch_url_bytes(link_url, cookies.as_deref()) {
            let text = String::from_utf8_lossy(&bytes);
            return extract_html_title_and_text(&text);
        }
        (String::new(), String::new())
    }
}

/// Minimal HTTP/1.1 GET helper (direct TCP for `http://`, with `curl` fallback for `https://` when present).
fn fetch_url_bytes(raw_url: &str, cookie_header: Option<&str>) -> Option<(Vec<u8>, String)> {
    fetch_url_bytes_with_limit(raw_url, cookie_header, MAX_FETCH_BYTES, LINK_FETCH_TIMEOUT)
}

fn fetch_url_bytes_with_limit(
    raw_url: &str,
    cookie_header: Option<&str>,
    max_bytes: usize,
    timeout: Duration,
) -> Option<(Vec<u8>, String)> {
    if raw_url.len() >= 7 && raw_url[..7].eq_ignore_ascii_case("http://") {
        return fetch_http_plain_with_limit(raw_url, cookie_header, max_bytes, timeout);
    }
    fetch_via_curl(raw_url, cookie_header, max_bytes, timeout)
}

fn fetch_via_curl(
    raw_url: &str,
    cookie_header: Option<&str>,
    max_bytes: usize,
    timeout: Duration,
) -> Option<(Vec<u8>, String)> {
    // HTTPS fallback using curl if installed (no shell invocation; args passed directly).
    let mut cmd = std::process::Command::new("curl");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.arg("-fsSL")
        .arg("--max-time")
        .arg(timeout.as_secs().max(1).to_string())
        .arg("--max-filesize")
        .arg(max_bytes.to_string())
        .arg("-w")
        .arg("\n__ZENDIA_CT__%{content_type}");
    if let Some(cookies) = cookie_header
        && !cookies.is_empty()
    {
        cmd.arg("-H").arg(format!("Cookie: {cookies}"));
    }
    cmd.arg(raw_url);
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let marker = b"\n__ZENDIA_CT__";
    let pos = output.stdout.windows(marker.len()).rposition(|w| w == marker)?;
    if pos > max_bytes {
        return None;
    }
    let body = output.stdout[..pos].to_vec();
    let ct_raw = String::from_utf8_lossy(&output.stdout[pos + marker.len()..]);
    let mime = ct_raw
        .split(';')
        .next()
        .unwrap_or("application/octet-stream")
        .trim()
        .to_ascii_lowercase();
    Some((body, mime))
}

fn fetch_http_plain_with_limit(
    raw_url: &str,
    cookie_header: Option<&str>,
    max_bytes: usize,
    timeout: Duration,
) -> Option<(Vec<u8>, String)> {
    let initial = url::Url::parse(raw_url).ok()?;
    let initial_origin = (
        initial.scheme().to_string(),
        initial.host_str().unwrap_or("").to_ascii_lowercase(),
        initial.port_or_known_default(),
    );
    let mut current = initial;
    let deadline = Instant::now() + timeout;

    for _ in 0..=MAX_HTTP_REDIRECTS {
        if current.scheme() == "https" {
            let same_origin = current.host_str().unwrap_or("").to_ascii_lowercase() == initial_origin.1
                && current.port_or_known_default() == initial_origin.2;
            let cookies = same_origin.then_some(cookie_header).flatten();
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return None;
            }
            return fetch_via_curl(current.as_str(), cookies, max_bytes, remaining);
        }
        if current.scheme() != "http" {
            return None;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return None;
        }
        let host = current.host_str()?;
        let port = current.port().unwrap_or(80);
        let mut path = current.path().to_string();
        if path.is_empty() {
            path.push('/');
        }
        if let Some(q) = current.query() {
            path.push('?');
            path.push_str(q);
        }

        let mut stream = TcpStream::connect((host, port)).ok()?;
        let _ = stream.set_read_timeout(Some(remaining));
        let _ = stream.set_write_timeout(Some(remaining.min(Duration::from_secs(5))));
        let host_header = if current.port().is_some() {
            format!("{host}:{port}")
        } else {
            host.to_string()
        };
        let mut req = format!("GET {path} HTTP/1.1\r\nHost: {host_header}\r\nConnection: close\r\nAccept: */*\r\n");
        let same_origin = current.scheme() == initial_origin.0
            && host.to_ascii_lowercase() == initial_origin.1
            && current.port_or_known_default() == initial_origin.2;
        if same_origin
            && let Some(cookies) = cookie_header
            && !cookies.is_empty()
        {
            req.push_str(&format!("Cookie: {cookies}\r\n"));
        }
        req.push_str("\r\n");
        stream.write_all(req.as_bytes()).ok()?;

        // Allow up to 64 KiB for HTTP headers + max_bytes + 1 sentinel byte to detect overflow without truncating.
        let read_cap = max_bytes.saturating_add(65536).saturating_add(1) as u64;
        let mut raw = Vec::new();
        stream.take(read_cap).read_to_end(&mut raw).ok()?;
        let header_end = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
        let head = String::from_utf8_lossy(&raw[..header_end]);
        let status = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse::<u16>().ok())?;

        let mut mime = "application/octet-stream".to_string();
        let mut location: Option<String> = None;
        let mut content_length: Option<usize> = None;
        let mut is_chunked = false;
        for line in head.lines().skip(1) {
            if let Some((k, v)) = line.split_once(':') {
                let key = k.trim();
                let val = v.trim();
                if key.eq_ignore_ascii_case("content-type") {
                    mime = val.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
                } else if key.eq_ignore_ascii_case("location") {
                    location = Some(val.to_string());
                } else if key.eq_ignore_ascii_case("content-length") {
                    content_length = val.parse::<usize>().ok();
                } else if key.eq_ignore_ascii_case("transfer-encoding") && val.to_ascii_lowercase().contains("chunked")
                {
                    is_chunked = true;
                }
            }
        }

        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let loc = location?;
            current = current.join(&loc).ok()?;
            continue;
        }
        if !(200..300).contains(&status) {
            return None;
        }
        if content_length.is_some_and(|len| len > max_bytes) {
            return None;
        }

        let body_raw = &raw[header_end + 4..];
        let body = if is_chunked {
            decode_http_chunked(body_raw, max_bytes)?
        } else {
            if body_raw.len() > max_bytes {
                return None;
            }
            body_raw.to_vec()
        };
        return Some((body, mime));
    }
    None
}

fn decode_http_chunked(raw: &[u8], max_bytes: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut pos = 0;
    loop {
        let rest = raw.get(pos..)?;
        let line_end = rest.windows(2).position(|w| w == b"\r\n")?;
        let size_str = std::str::from_utf8(&rest[..line_end]).ok()?.split(';').next()?.trim();
        let chunk_len = usize::from_str_radix(size_str, 16).ok()?;
        pos += line_end + 2;
        if chunk_len == 0 {
            return Some(out);
        }
        if out.len().checked_add(chunk_len)? > max_bytes {
            return None;
        }
        let chunk = raw.get(pos..pos + chunk_len)?;
        out.extend_from_slice(chunk);
        pos += chunk_len;
        if raw.get(pos..pos + 2) != Some(b"\r\n") {
            return None;
        }
        pos += 2;
    }
}

/// Extracts `<title>` and clean readable text from an HTML document fetched for a Linked Page Ask prompt.
pub fn extract_html_title_and_text(html: &str) -> (String, String) {
    let lower = html.to_ascii_lowercase();
    let title = if let (Some(s), Some(e)) = (lower.find("<title"), lower.find("</title>")) {
        if let Some(gt) = html[s..].find('>') {
            let start = s + gt + 1;
            if start < e {
                decode_basic_entities(html[start..e].trim())
            } else {
                String::new()
            }
        } else {
            String::new()
        }
    } else {
        String::new()
    };

    // Strip script/style blocks and HTML tags into normalized text paragraphs.
    let mut cleaned = String::with_capacity(html.len().min(65536));
    let bytes = html.as_bytes();
    let mut i = 0;
    let mut in_tag = false;
    let mut tag_buf = String::new();
    let mut skip_until: Option<&'static str> = None;

    while i < bytes.len() {
        if let Some(end_marker) = skip_until {
            if lower[i..].starts_with(end_marker) {
                i += end_marker.len();
                skip_until = None;
                continue;
            }
            i += 1;
            continue;
        }
        let ch = html[i..].chars().next().unwrap_or('\0');
        let clen = ch.len_utf8();
        if ch == '<' {
            in_tag = true;
            tag_buf.clear();
        } else if ch == '>' && in_tag {
            in_tag = false;
            let tag_lower = tag_buf.trim().to_ascii_lowercase();
            let name = tag_lower
                .trim_start_matches('/')
                .split_whitespace()
                .next()
                .unwrap_or("");
            if !tag_lower.starts_with('/') {
                if name == "script" {
                    skip_until = Some("</script>");
                } else if name == "style" {
                    skip_until = Some("</style>");
                } else if name == "noscript" {
                    skip_until = Some("</noscript>");
                }
            }
            if matches!(
                name,
                "p" | "div" | "br" | "li" | "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "article" | "section"
            ) {
                cleaned.push('\n');
            }
        } else if in_tag {
            if tag_buf.len() < 40 {
                tag_buf.push(ch);
            }
        } else {
            cleaned.push(ch);
        }
        i += clen;
    }

    let decoded = decode_basic_entities(&cleaned);
    let mut lines = Vec::new();
    for line in decoded.lines() {
        let collapsed: String = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if !collapsed.is_empty() {
            lines.push(collapsed);
        }
    }
    (title, lines.join("\n\n"))
}

fn decode_basic_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_extractor_strips_scripts_and_preserves_title_and_paragraphs() {
        let html = "<html><head><title>Linked &amp; Tested</title><style>body{color:red}</style></head>\
                    <body><script>var x = 1;</script><article><h1>Heading</h1><p>First paragraph.</p>\
                    <p>Second &lt;item&gt;.</p></article></body></html>";
        let (title, text) = extract_html_title_and_text(html);
        assert_eq!(title, "Linked & Tested");
        assert!(text.contains("Heading"));
        assert!(text.contains("First paragraph."));
        assert!(text.contains("Second <item>."));
        assert!(!text.contains("var x"));
        assert!(!text.contains("color:red"));
    }

    #[test]
    fn http_fetch_supports_cookies_redirects_chunked_and_rejects_oversized() {
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().expect("addr").port();
        let server = thread::spawn(move || {
            for _ in 0..5 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let path = first_line.split_whitespace().nth(1).unwrap_or("/");
                let has_cookie = req
                    .lines()
                    .any(|l| l.to_ascii_lowercase().starts_with("cookie:") && l.contains("auth=secret"));

                match path {
                    "/redirect" => {
                        let resp = "HTTP/1.1 302 Found\r\nLocation: /secret.png\r\nContent-Length: 0\r\n\r\n";
                        let _ = stream.write_all(resp.as_bytes());
                    }
                    "/secret.png" if has_cookie => {
                        let body = b"\x89PNG\r\n\x1a\nok";
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: image/png; charset=binary\r\nContent-Length: {}\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.write_all(body);
                    }
                    "/secret.png" => {
                        let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n");
                    }
                    "/chunked.png" => {
                        let resp = b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n\x89PNG\r\n2\r\nok\r\n0\r\n\r\n";
                        let _ = stream.write_all(resp);
                    }
                    "/huge.png" => {
                        let body = vec![0xABu8; 64];
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.write_all(&body);
                    }
                    _ => {
                        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
                    }
                }
            }
        });

        let base = format!("http://127.0.0.1:{port}");
        // 1. Redirect + same-origin cookie forwarding
        let (bytes, mime) = fetch_url_bytes_with_limit(
            &format!("{base}/redirect"),
            Some("auth=secret"),
            1024,
            Duration::from_secs(5),
        )
        .expect("redirected authed fetch");
        assert_eq!(bytes, b"\x89PNG\r\n\x1a\nok");
        assert_eq!(mime, "image/png");

        // 2. Without cookie -> 403 -> None
        assert!(
            fetch_url_bytes_with_limit(&format!("{base}/secret.png"), None, 1024, Duration::from_secs(5)).is_none()
        );

        // 3. Chunked transfer encoding
        let (chunked, mime) =
            fetch_url_bytes_with_limit(&format!("{base}/chunked.png"), None, 1024, Duration::from_secs(5))
                .expect("chunked fetch");
        assert_eq!(chunked, b"\x89PNGok");
        assert_eq!(mime, "image/png");

        // 4. Oversized body (> max_bytes) rejected cleanly
        assert!(fetch_url_bytes_with_limit(&format!("{base}/huge.png"), None, 32, Duration::from_secs(5)).is_none());

        let _ = server.join();
    }
}
