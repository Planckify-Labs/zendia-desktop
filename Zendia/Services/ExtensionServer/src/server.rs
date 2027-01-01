/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Single-threaded core event loop for `ExtensionServer`, hosting `webext::Dispatcher`, `StoreState`,
//! `ExtensionStorage`, and the IPC bridges to the UI process and Ladybird's Hub.

use crate::install::{self, CancelAction, Card, RetryAction, Stage};
use crate::storage::ExtensionStorage;
use crate::store::{
    StoreState, amo_event, amo_install_progress, cws_installed_event, cws_uninstalled_event, store_display_name,
    store_page_key,
};
use base64::Engine;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use webext::bus::{ContextInfo, NO_RECEIVER};
use webext::content_scripts::{self, Target, matching_content_scripts};
use webext::dispatch::{Dispatcher, InstallOptions};
use webext::host::{ApiCall, ApiError, ContextKind, ErrorKind, ExtensionHost, Reply};
use webext::loader::{Files, load_extension_for_locale};
use webext::manifest::{Diagnostic, Severity};
use webext::package::Package;
use webext::permissions::PermissionRequest;
use webext::registry::Registry;
use webext::serve::EXTERNAL_BRIDGE_KEY;
use webext::store::{
    PackageSummary, STORE_BRIDGE_KEY, StoreExpectation, check_store_package, chrome_web_store_download_url,
    permission_warnings, preview_manifest, store_for_url,
};
use zendia_sandbox::{SandboxOutcome, SandboxProfile, enter_sandbox};
use zendia_service::IpcStream;
use zendia_service::{Frame, FrameKind, read_frame, write_frame};

/// Wire protocol version spoken between the UI process and `ExtensionServer`.
pub const PROTOCOL_VERSION: u32 = 1;
pub const SERVICE_NAME: &str = "extension_server";

/// Where the install prompt says that a package file comes from.
const FROM_THIS_COMPUTER: &str = "This computer";
const REPORTED_CHROME_VERSION: &str = "153.0.0.0";
/// Threshold above which `storage.local` stays on disk while extension runtime is deferred on empty `about:newtab`.
const DEFERRED_LOCAL_STORAGE_THRESHOLD_BYTES: u64 = 64 * 1024;
/// Maximum time to hold the first navigation/action while a deferred `webRequest` extension boots its background page.
const WAKE_NETWORK_MAX_WAIT: Duration = Duration::from_millis(2000);
/// Grace period after `background_loaded` for async `storage.local.get` -> `webRequest.addListener` registration.
const WAKE_NETWORK_POST_LOAD_GRACE: Duration = Duration::from_millis(1200);
/// Quiet window before evicting cold program pages in `zendia-extension-server`.
const IDLE_MEMORY_TRIM_DELAY: Duration = Duration::from_secs(3);

enum Inbox {
    Ui(Frame),
    UiDisconnected,
    Hub(Frame),
    HubDisconnected,
}

enum QueuedAction {
    ReloadExtension(String),
    RemoveExtension {
        id: String,
        confirm: bool,
    },
    SetEnabled {
        id: String,
        enabled: bool,
    },
    FinishCwsBegin {
        id: String,
        accepted: bool,
    },
    /// A store install ended (installed, failed for good, or cancelled); the store may start it again.
    EndCwsInstall(String),
    /// The user accepted a package file from this computer.
    InstallOffered {
        install_id: u64,
        bytes: Vec<u8>,
        is_update: bool,
    },
    /// An extension asks for optional permissions. Asked from the main loop, which can look up the extension's name.
    RequestPermissions {
        id: String,
        request: PermissionRequest,
        on_answer: PromptCallback,
    },
    /// A prompt that is accepted without asking. Answered from the main loop, where no borrow is held.
    AcceptPrompt(PromptCallback),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StartReason {
    Startup,
    Install,
    Update,
}

type PromptCallback = Box<dyn FnOnce(bool)>;
type DownloadCallback = Box<dyn FnOnce(Result<Vec<u8>, String>)>;

struct SharedState {
    ui_writer: IpcStream,
    hub_writer: Option<IpcStream>,
    storage: Option<ExtensionStorage>,
    locale: String,
    auto_accept_prompts: bool,
    next_token: u64,
    next_alarm_at_ms: Option<i64>,
    ui_dirty: bool,
    network_interest_dirty: bool,
    network_changed_extensions: HashSet<String>,
    watch_interest_dirty: bool,
    privacy_overrides_dirty: bool,
    defer_heavy_storage: bool,
    suppress_extension_events: bool,
    pending_ui_calls: HashMap<u64, Reply>,
    pending_hub_calls: HashMap<u64, Reply>,
    pending_prompts: HashMap<u64, PromptCallback>,
    pending_downloads: HashMap<u64, DownloadCallback>,
    queued_actions: Vec<QueuedAction>,
    /// The installs the UI shows a card for, by install id.
    installs: HashMap<u64, Card>,
    /// What the Chrome Web Store's install prompt showed, by extension id, for the card once the install runs.
    cws_subjects: HashMap<String, (String, Option<install::Icon>)>,
    /// The open prompt about a package file from this computer: its token and install id. There is one at a time.
    offered_package: Option<(u64, u64)>,
}

impl SharedState {
    fn alloc_token(&mut self) -> u64 {
        let token = self.next_token;
        self.next_token = self.next_token.wrapping_add(1).max(1);
        token
    }

    fn send_ui(&mut self, frame: &Frame) {
        if let Err(error) = write_frame(&mut self.ui_writer, frame) {
            eprintln!("zendia-extension-server: failed writing to UI: {error}");
        }
    }

    fn send_hub(&mut self, frame: &Frame) {
        if let Some(hub) = self.hub_writer.as_mut()
            && let Err(error) = write_frame(hub, frame)
        {
            eprintln!("zendia-extension-server: failed writing to Hub: {error}");
        }
    }

    /// Asks the user. `details` are `{text, highRisk}` objects; `subject` (`{name, version, source}`) names the extension
    /// an install prompt is about. Returns the prompt's token, `None` when prompts are accepted without asking.
    fn request_prompt(
        &mut self,
        title: String,
        message: String,
        details: Vec<Value>,
        accept_label: String,
        subject: Option<Value>,
        on_answer: PromptCallback,
    ) -> Option<u64> {
        if self.auto_accept_prompts {
            self.queued_actions.push(QueuedAction::AcceptPrompt(on_answer));
            return None;
        }
        let token = self.alloc_token();
        self.pending_prompts.insert(token, on_answer);
        self.send_ui(&Frame::event(json!({
            "op": "prompt",
            "token": token,
            "title": title,
            "message": message,
            "details": details,
            "acceptLabel": accept_label,
            "subject": subject,
        })));
        Some(token)
    }

    /// Asks whether to install the package `summary` describes.
    fn request_install_prompt(
        &mut self,
        summary: &PackageSummary,
        source: &str,
        is_update: bool,
        on_answer: PromptCallback,
    ) -> Option<u64> {
        let (verb, accept_label) = if is_update {
            ("Reinstall", "Reinstall")
        } else {
            ("Add", "Add extension")
        };
        let message = if summary.warnings.is_empty() {
            "It asks for no special permissions."
        } else {
            "It will be able to:"
        };
        self.request_prompt(
            format!("{verb} {}?", summary.name),
            message.to_string(),
            summary.warnings.iter().map(|w| install::warning_detail(w)).collect(),
            accept_label.to_string(),
            Some(json!({ "name": summary.name, "version": summary.version, "source": source })),
            on_answer,
        )
    }

    // ---- Install cards ----------------------------------------------------------------------------------------------

    /// Starts a card for an install at `stage`. `on_cancel` answers whoever asked for the install.
    fn install_start(
        &mut self,
        stage: Stage,
        extension_id: String,
        name: String,
        source: String,
        icon: Option<install::Icon>,
        on_cancel: CancelAction,
    ) -> u64 {
        let install_id = self.alloc_token();
        self.installs.insert(
            install_id,
            Card {
                extension_id,
                name,
                source,
                icon,
                failure: None,
                on_cancel: Some(on_cancel),
                on_retry: None,
            },
        );
        self.install_stage(install_id, stage);
        install_id
    }

    /// Whether the install still runs: not cancelled and not given up.
    fn install_is_live(&self, install_id: u64) -> bool {
        self.installs
            .get(&install_id)
            .is_some_and(|card| card.failure.is_none())
    }

    fn install_stage(&mut self, install_id: u64, stage: Stage) {
        let Some(card) = self.installs.get_mut(&install_id) else {
            return;
        };
        card.failure = None;
        let frame = card.stage_json(install_id, stage);
        self.send_ui(&Frame::event(frame));
    }

    /// Shows the failure and keeps the install until the user retries or dismisses it.
    fn install_failed(&mut self, install_id: u64, reason: String, retry: Option<RetryAction>) {
        let Some(card) = self.installs.get_mut(&install_id) else {
            return;
        };
        let frame = card.failed_json(install_id, &reason, retry.is_some());
        card.failure = Some(reason);
        card.on_retry = retry;
        self.send_ui(&Frame::event(frame));
    }

    fn install_done(&mut self, install_id: u64, extension_id: &str, updated: bool) {
        let Some(card) = self.installs.remove(&install_id) else {
            return;
        };
        self.send_ui(&Frame::event(card.installed_json(install_id, extension_id, updated)));
    }

    /// Ends an install without telling whoever asked for it (they were already answered).
    fn install_forget(&mut self, install_id: u64) {
        if self.installs.remove(&install_id).is_some() {
            self.send_ui(&Frame::event(install::cancelled_json(install_id)));
        }
    }

    /// The user stopped the install or gave up a failed one. Returns what answers the requester, to call once no borrow
    /// is held.
    fn install_take_cancel(&mut self, install_id: u64) -> Option<(CancelAction, Option<String>)> {
        let mut card = self.installs.remove(&install_id)?;
        self.send_ui(&Frame::event(install::cancelled_json(install_id)));
        Some((card.on_cancel.take()?, card.failure.take()))
    }

    fn send_api_reply_to_page(&mut self, context_id: u64, request_id: u64, ok: bool, payload: &str) {
        self.send_hub(&Frame::event(json!({
            "op": "api_reply",
            "contextId": context_id,
            "requestId": request_id,
            "ok": ok,
            "json": payload,
        })));
    }

    fn send_to_page_context(&mut self, context_id: u64, message: &Value) {
        self.send_hub(&Frame::event(json!({
            "op": "deliver_to_context",
            "contextId": context_id,
            "json": message.to_string(),
        })));
    }

    /// Fails the install for good, after its requester was already told.
    fn install_failed_final(&mut self, install_id: u64, reason: String) {
        self.install_failed(install_id, reason, None);
        if let Some(card) = self.installs.get_mut(&install_id) {
            card.on_cancel = None;
        }
    }

    fn install_rename(&mut self, install_id: u64, extension_id: &str, name: &str) {
        if let Some(card) = self.installs.get_mut(&install_id) {
            card.extension_id = extension_id.to_string();
            card.name = name.to_string();
        }
    }

    fn install_take_retry(&mut self, install_id: u64) -> Option<RetryAction> {
        self.installs.get_mut(&install_id)?.on_retry.take()
    }

    fn request_hub_download(&mut self, url: String, on_done: DownloadCallback) {
        if self.hub_writer.is_none() {
            on_done(Err("Hub embedder channel is not connected".to_string()));
            return;
        }
        let token = self.alloc_token();
        self.pending_downloads.insert(token, on_done);
        self.send_hub(&Frame::event(json!({
            "op": "download_url",
            "token": token,
            "url": url,
        })));
    }
}

struct ServerHost {
    shared: Rc<RefCell<SharedState>>,
}

impl ExtensionHost for ServerHost {
    fn read_storage(&self, extension_id: &str, key: &str) -> Option<String> {
        let shared = self.shared.borrow();
        let storage = shared.storage.as_ref()?;
        if shared.defer_heavy_storage
            && ((key == "local" && storage.file_size(extension_id, key) > DEFERRED_LOCAL_STORAGE_THRESHOLD_BYTES)
                || (key == "dnr" && storage.file_size(extension_id, key) > 0))
        {
            return None;
        }
        storage.read(extension_id, key)
    }

    fn write_storage(&self, extension_id: &str, key: &str, json: &str) {
        if let Some(storage) = self.shared.borrow().storage.as_ref() {
            storage.write(extension_id, key, json);
        }
    }

    fn now_ms(&self) -> i64 {
        now_ms()
    }

    fn ui_locale(&self) -> String {
        self.shared.borrow().locale.clone()
    }

    fn dispatch_event(&self, extension_id: &str, event: &str, args: Vec<Value>) {
        let mut shared = self.shared.borrow_mut();
        if event.starts_with("__ui.") {
            shared.ui_dirty = true;
            return;
        }
        if event == "__network.changed" {
            shared.network_interest_dirty = true;
            shared.network_changed_extensions.insert(extension_id.to_string());
            return;
        }
        if event == "__idle.changed" {
            shared.watch_interest_dirty = true;
            return;
        }
        if shared.suppress_extension_events {
            return;
        }
        let payload = json!({
            "kind": "event",
            "name": event,
            "args": args,
        });
        shared.send_hub(&Frame::event(json!({
            "op": "deliver_to_extension",
            "extensionId": extension_id,
            "json": payload.to_string(),
        })));
    }

    fn deliver_to_context(&self, context_id: u64, message: Value) {
        let payload = json!({
            "kind": "envelope",
            "envelope": message,
        });
        self.shared.borrow_mut().send_hub(&Frame::event(json!({
            "op": "deliver_to_context",
            "contextId": context_id,
            "json": payload.to_string(),
        })));
    }

    fn call_browser(&self, call: &ApiCall, reply: Reply) {
        let function = call.function.as_str();
        let args = call.args.first().cloned().unwrap_or_else(|| json!({}));

        if function == "host.settings.changed" {
            self.shared.borrow_mut().privacy_overrides_dirty = true;
            reply(Ok(Value::Null));
            return;
        }
        if function == "host.runtime.reload" {
            self.shared
                .borrow_mut()
                .queued_actions
                .push(QueuedAction::ReloadExtension(call.extension_id.clone()));
            reply(Ok(Value::Null));
            return;
        }
        if function == "host.management.uninstall" {
            let target_id = args
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or(&call.extension_id)
                .to_string();
            self.shared
                .borrow_mut()
                .queued_actions
                .push(QueuedAction::RemoveExtension {
                    id: target_id,
                    confirm: true,
                });
            reply(Ok(Value::Null));
            return;
        }
        if function == "host.management.setEnabled" {
            let target_id = args
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or(&call.extension_id)
                .to_string();
            let enabled = args.get("enabled").and_then(Value::as_bool).unwrap_or(true);
            self.shared
                .borrow_mut()
                .queued_actions
                .push(QueuedAction::SetEnabled { id: target_id, enabled });
            reply(Ok(Value::Null));
            return;
        }

        if is_hub_host_call(function) {
            let mut shared = self.shared.borrow_mut();
            if shared.hub_writer.is_none() {
                drop(shared);
                reply(Err(ApiError::runtime("Hub embedder channel is not connected")));
                return;
            }
            let token = shared.alloc_token();
            shared.pending_hub_calls.insert(token, reply);
            shared.send_hub(&Frame::event(json!({
                "op": "hub_host_call",
                "token": token,
                "extensionId": call.extension_id,
                "function": call.function,
                "args": args,
            })));
            return;
        }

        if function.starts_with("host.") {
            let mut shared = self.shared.borrow_mut();
            let token = shared.alloc_token();
            shared.pending_ui_calls.insert(token, reply);
            shared.send_ui(&Frame::event(json!({
                "op": "host_call",
                "token": token,
                "extensionId": call.extension_id,
                "function": call.function,
                "args": args,
            })));
            return;
        }

        if function == "host.runtime.connectNative" || function == "host.runtime.sendNativeMessage" {
            reply(Err(ApiError::runtime("Specified native messaging host not found.")));
            return;
        }

        reply(Err(ApiError::new(
            ErrorKind::NotAvailable,
            format!("{} is not implemented yet in Zendia", call.function),
        )));
    }

    fn request_permissions(&self, extension_id: &str, request: &PermissionRequest, reply: Box<dyn FnOnce(bool)>) {
        self.shared
            .borrow_mut()
            .queued_actions
            .push(QueuedAction::RequestPermissions {
                id: extension_id.to_string(),
                request: request.clone(),
                on_answer: reply,
            });
    }

    fn schedule_alarm_check(&self, at_ms: i64) {
        let mut shared = self.shared.borrow_mut();
        shared.next_alarm_at_ms = Some(match shared.next_alarm_at_ms {
            Some(existing) => existing.min(at_ms),
            None => at_ms,
        });
    }
}

fn name_or_id(info: Option<&Value>, id: &str) -> String {
    info.and_then(|info| info.get("name"))
        .and_then(Value::as_str)
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(id)
        .to_string()
}

fn is_hub_host_call(function: &str) -> bool {
    matches!(
        function,
        "host.tabs.frames"
            | "host.scripting.inject"
            | "host.cookies.get"
            | "host.cookies.getAll"
            | "host.cookies.set"
            | "host.cookies.remove"
            | "host.browsingData.remove"
            | "host.search.engines"
            | "host.offscreen.create"
            | "host.offscreen.close"
    )
}

#[derive(Clone, Debug)]
struct ContextEntry {
    extension_id: String,
    kind: ContextKind,
    is_store: bool,
    store_name: Option<String>,
}

struct QueuedNetworkStage {
    token: u64,
    stage: String,
    is_tab: bool,
    details: Value,
}

struct DeferredUiAction {
    extension_id: String,
    frame: Frame,
    deadline: Instant,
}

struct ServerState {
    dispatcher: Dispatcher,
    shared: Rc<RefCell<SharedState>>,
    store: Option<StoreState>,
    initialized: bool,
    sandbox_entered: bool,
    next_context_id: u64,
    contexts: HashMap<u64, ContextEntry>,
    loaded_cli_ids: HashSet<String>,
    disabled_ids: HashSet<String>,
    private_tab_ids: HashSet<i64>,
    pending_start_reasons: HashMap<String, StartReason>,
    /// True while Zendia opened on viewless `about:newtab` and kept background pages / heavy DNR & storage deferred.
    runtime_deferred: bool,
    deferred_background_ids: Vec<String>,
    deferred_heavy_packages: Vec<(String, PathBuf)>,
    /// Extensions with `webRequest`/`webRequestBlocking` permissions currently booting after a deferred wake.
    pending_wake_network_ids: HashSet<String>,
    wake_network_deadline: Option<Instant>,
    queued_wake_network_stages: Vec<QueuedNetworkStage>,
    deferred_ui_actions: Vec<DeferredUiAction>,
    next_idle_trim_at: Option<Instant>,
    active_tab_id: Option<i64>,
    last_network_interest: u32,
    last_idle_intervals: Vec<u64>,
    last_cookie_interest: bool,
    last_privacy_overrides: Value,
    startup_network_ready_sent: bool,
    icon_cache: RefCell<HashMap<(String, String), Value>>,
}

impl ServerState {
    fn new(ui_writer: IpcStream, hub_writer: Option<IpcStream>) -> Self {
        let shared = Rc::new(RefCell::new(SharedState {
            ui_writer,
            hub_writer,
            storage: None,
            locale: "en-US".to_string(),
            auto_accept_prompts: false,
            next_token: 1,
            next_alarm_at_ms: None,
            ui_dirty: false,
            network_interest_dirty: false,
            network_changed_extensions: HashSet::new(),
            watch_interest_dirty: false,
            privacy_overrides_dirty: false,
            defer_heavy_storage: false,
            suppress_extension_events: false,
            pending_ui_calls: HashMap::new(),
            pending_hub_calls: HashMap::new(),
            pending_prompts: HashMap::new(),
            pending_downloads: HashMap::new(),
            queued_actions: Vec::new(),
            installs: HashMap::new(),
            cws_subjects: HashMap::new(),
            offered_package: None,
        }));
        let host = Rc::new(ServerHost {
            shared: Rc::clone(&shared),
        });
        let dispatcher = Dispatcher::new(host, Registry::builtin());
        Self {
            dispatcher,
            shared,
            store: None,
            initialized: false,
            sandbox_entered: false,
            next_context_id: 1,
            contexts: HashMap::new(),
            loaded_cli_ids: HashSet::new(),
            disabled_ids: HashSet::new(),
            private_tab_ids: HashSet::new(),
            pending_start_reasons: HashMap::new(),
            runtime_deferred: false,
            deferred_background_ids: Vec::new(),
            deferred_heavy_packages: Vec::new(),
            pending_wake_network_ids: HashSet::new(),
            wake_network_deadline: None,
            queued_wake_network_stages: Vec::new(),
            deferred_ui_actions: Vec::new(),
            next_idle_trim_at: None,
            active_tab_id: None,
            last_network_interest: 0,
            last_idle_intervals: Vec::new(),
            last_cookie_interest: false,
            last_privacy_overrides: json!({
                "passwordSavingEnabled": Value::Null,
                "autofillEnabled": Value::Null,
                "autofillAddressEnabled": Value::Null,
                "autofillCreditCardEnabled": Value::Null,
            }),
            startup_network_ready_sent: false,
            icon_cache: RefCell::new(HashMap::new()),
        }
    }

    fn flush_side_effects(&mut self) {
        loop {
            let actions: Vec<QueuedAction> = std::mem::take(&mut self.shared.borrow_mut().queued_actions);
            if actions.is_empty() {
                break;
            }
            for action in actions {
                match action {
                    QueuedAction::ReloadExtension(id) => self.reload_extension(&id),
                    QueuedAction::RemoveExtension { id, confirm } => self.remove_extension(&id, confirm),
                    QueuedAction::SetEnabled { id, enabled } => self.set_extension_enabled(&id, enabled),
                    QueuedAction::FinishCwsBegin { id, accepted } => {
                        if let Some(store) = self.store.as_mut() {
                            if accepted {
                                if let Some(manifest) = store.approved_cws_installs.remove(&format!("pending:{id}")) {
                                    store.approved_cws_installs.insert(id.clone(), manifest);
                                }
                            } else {
                                store.approved_cws_installs.remove(&format!("pending:{id}"));
                                store.installs_in_progress.remove(&id);
                            }
                        }
                        if !accepted {
                            self.shared.borrow_mut().cws_subjects.remove(&id);
                        }
                    }
                    QueuedAction::InstallOffered {
                        install_id,
                        bytes,
                        is_update,
                    } => match self.install_package_bytes(bytes, "", "auto", true, true) {
                        Ok(info) => {
                            let id = info.get("id").and_then(Value::as_str).unwrap_or("");
                            self.shared.borrow_mut().install_done(install_id, id, is_update);
                        }
                        Err(error) => self
                            .shared
                            .borrow_mut()
                            .install_failed_final(install_id, format!("It couldn't be installed: {error}")),
                    },
                    QueuedAction::RequestPermissions { id, request, on_answer } => {
                        self.prompt_for_permissions(&id, &request, on_answer);
                    }
                    QueuedAction::AcceptPrompt(on_answer) => on_answer(true),
                    QueuedAction::EndCwsInstall(id) => {
                        if let Some(store) = self.store.as_mut() {
                            store.installs_in_progress.remove(&id);
                            store.approved_cws_installs.remove(&id);
                        }
                        self.shared.borrow_mut().cws_subjects.remove(&id);
                    }
                }
            }
        }

        let (ui_dirty, net_dirty, watch_dirty, privacy_dirty, net_changed_exts) = {
            let mut shared = self.shared.borrow_mut();
            let ui = std::mem::take(&mut shared.ui_dirty);
            let net = std::mem::take(&mut shared.network_interest_dirty);
            let watch = std::mem::take(&mut shared.watch_interest_dirty);
            let privacy = std::mem::take(&mut shared.privacy_overrides_dirty);
            let exts = std::mem::take(&mut shared.network_changed_extensions);
            (ui, net, watch, privacy, exts)
        };
        if !net_changed_exts.is_empty() && !self.pending_wake_network_ids.is_empty() {
            for ext_id in &net_changed_exts {
                self.pending_wake_network_ids.remove(ext_id);
            }
            if self.pending_wake_network_ids.is_empty() {
                self.finish_wake_network_wait();
            }
        }
        if net_dirty {
            self.push_network_interest();
        }
        // A permission granted or taken back redraws the UI, so that is when the interest may have changed too.
        if watch_dirty || ui_dirty {
            self.push_watch_interest();
        }
        if privacy_dirty || ui_dirty {
            self.push_privacy_overrides();
        }
        if ui_dirty {
            self.push_ui_state();
        }
    }

    fn push_privacy_overrides(&mut self) {
        let next = self
            .dispatcher
            .privacy_service_overrides(|id| !self.disabled_ids.contains(id));
        if next != self.last_privacy_overrides {
            self.last_privacy_overrides = next.clone();
            self.shared.borrow_mut().send_ui(&Frame::event(json!({
                "op": "privacy_overrides",
                "overrides": next,
            })));
        }
    }

    fn handle_ui_frame(&mut self, frame: Frame) {
        let op = frame.op().unwrap_or("").to_string();
        match op.as_str() {
            "hello" => {
                let reply = Frame::response_ok(
                    frame.id,
                    json!({
                        "service": SERVICE_NAME,
                        "protocolVersion": PROTOCOL_VERSION,
                    }),
                );
                self.shared.borrow_mut().send_ui(&reply);
            }
            "init" => {
                self.handle_init(&frame.json);
                if frame.kind == FrameKind::Request {
                    self.shared
                        .borrow_mut()
                        .send_ui(&Frame::response_ok(frame.id, json!({ "ok": true })));
                }
            }
            "wake_runtime" => {
                self.wake_deferred_runtime();
            }
            "browser_state" => {
                if let Some(state) = frame.json.get("state") {
                    self.active_tab_id = find_active_tab_id(state);
                    self.private_tab_ids = collect_private_tab_ids(state);
                    let _ = self.dispatcher.host_event("browserState", state);
                    self.shared.borrow_mut().ui_dirty = true;
                }
            }
            "bookmarks_state" => {
                if let Some(state) = frame.json.get("state") {
                    let _ = self.dispatcher.host_event("bookmarksState", state);
                }
            }
            "idle_state" => {
                let _ = self.dispatcher.host_event("idleState", &frame.json);
            }
            "notification_event" => {
                let _ = self.dispatcher.host_event("notificationEvent", &frame.json);
            }
            "install_cancel" => {
                let install_id = frame.json.get("installId").and_then(Value::as_u64).unwrap_or(0);
                let cancel = self.shared.borrow_mut().install_take_cancel(install_id);
                if let Some((on_cancel, failure)) = cancel {
                    on_cancel(failure);
                }
            }
            "install_retry" => {
                let install_id = frame.json.get("installId").and_then(Value::as_u64).unwrap_or(0);
                let retry = self.shared.borrow_mut().install_take_retry(install_id);
                if let Some(retry) = retry {
                    retry();
                }
            }
            "get_ui_state" => {
                let tab_id = frame.json.get("tabId").and_then(Value::as_i64).or(self.active_tab_id);
                let payload = self.build_ui_snapshot(tab_id);
                self.shared.borrow_mut().send_ui(&Frame::response_ok(frame.id, payload));
            }
            "action_clicked" => {
                let ext_id = frame.json.get("extensionId").and_then(Value::as_str).unwrap_or("");
                if self.defer_ui_action_until_background_ready(ext_id, &frame) {
                    return;
                }
                self.execute_action_clicked(&frame);
            }
            "set_site_rules" => {
                let _ = self.dispatcher.host_event("setSiteRules", &frame.json);
                self.shared.borrow_mut().ui_dirty = true;
            }
            "set_action_pinned" => {
                let ext_id = frame.json.get("extensionId").and_then(Value::as_str).unwrap_or("");
                let pinned = frame.json.get("pinned").and_then(Value::as_bool).unwrap_or(true);
                let _ = self
                    .dispatcher
                    .host_event("setActionPinned", &json!({ "extensionId": ext_id, "pinned": pinned }));
                self.shared.borrow_mut().ui_dirty = true;
            }
            "set_private_allowed" => {
                let ext_id = frame.json.get("extensionId").and_then(Value::as_str).unwrap_or("");
                let allowed = frame.json.get("allowed").and_then(Value::as_bool).unwrap_or(false);
                if self.dispatcher.set_private_allowed(ext_id, allowed) {
                    self.push_network_interest();
                    self.push_ui_state();
                }
            }
            "set_enabled" => {
                let ext_id = frame
                    .json
                    .get("extensionId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let enabled = frame.json.get("enabled").and_then(Value::as_bool).unwrap_or(true);
                self.set_extension_enabled(&ext_id, enabled);
            }
            "install_package" => {
                let keep = frame.json.get("keep").and_then(Value::as_bool).unwrap_or(true);
                let require_mozilla_sig = frame
                    .json
                    .get("requireMozillaSignature")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let expected_id = frame
                    .json
                    .get("expectedId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let result = if require_mozilla_sig || expected_id.is_some() {
                    match crate::xpi_verify::verify_mozilla_xpi(&frame.binary, expected_id) {
                        Ok(verified) => {
                            let verified_id = expected_id.unwrap_or(verified.signer_cn.as_str());
                            self.install_package_bytes(frame.binary, verified_id, "auto", keep, false)
                        }
                        Err(err) => Err(format!("Mozilla XPI signature verification failed: {err}")),
                    }
                } else {
                    let from_file = frame.json.get("fromFile").and_then(Value::as_bool).unwrap_or(false);
                    self.install_package_bytes(frame.binary, "", "auto", keep, from_file)
                };
                if frame.kind == FrameKind::Request {
                    match result {
                        Ok(info) => self.shared.borrow_mut().send_ui(&Frame::response_ok(frame.id, info)),
                        Err(err) => self.shared.borrow_mut().send_ui(&Frame::response_err(frame.id, err)),
                    }
                }
            }
            "offer_package" => {
                let file_name = frame.json.get("fileName").and_then(Value::as_str).unwrap_or("");
                self.offer_package(file_name, frame.binary);
            }
            "install_unpacked_files" => {
                let seed = frame
                    .json
                    .get("sourcePath")
                    .and_then(Value::as_str)
                    .unwrap_or("unpacked");
                let result = self.install_unpacked_map(&frame.json, seed);
                if frame.kind == FrameKind::Request {
                    match result {
                        Ok(info) => self.shared.borrow_mut().send_ui(&Frame::response_ok(frame.id, info)),
                        Err(err) => self.shared.borrow_mut().send_ui(&Frame::response_err(frame.id, err)),
                    }
                }
            }
            "remove_extension" => {
                let ext_id = frame
                    .json
                    .get("extensionId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let confirm = frame.json.get("confirm").and_then(Value::as_bool).unwrap_or(false);
                self.remove_extension(&ext_id, confirm);
            }
            "reload_extension" => {
                let ext_id = frame
                    .json
                    .get("extensionId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                self.reload_extension(&ext_id);
            }
            "context_menu_items" => {
                let result = self.dispatcher.host_event("contextMenuItems", &frame.json);
                self.shared.borrow_mut().send_ui(&Frame::response_ok(frame.id, result));
            }
            "context_menu_clicked" => {
                let ext_id = frame.json.get("extensionId").and_then(Value::as_str).unwrap_or("");
                if self.defer_ui_action_until_background_ready(ext_id, &frame) {
                    return;
                }
                let _ = self.dispatcher.host_event("contextMenuClicked", &frame.json);
            }
            "command" => {
                let ext_id = frame.json.get("extensionId").and_then(Value::as_str).unwrap_or("");
                if self.defer_ui_action_until_background_ready(ext_id, &frame) {
                    return;
                }
                self.execute_command(&frame);
            }
            "set_popup_view" => {
                self.shared.borrow_mut().send_hub(&Frame::event(json!({
                    "op": "set_popup_view",
                    "viewId": frame.json.get("viewId").and_then(Value::as_u64).unwrap_or(0),
                    "isPopup": frame.json.get("isPopup").and_then(Value::as_bool).unwrap_or(false),
                })));
                if frame.kind == FrameKind::Request {
                    self.shared
                        .borrow_mut()
                        .send_ui(&Frame::response_ok(frame.id, json!({ "ok": true })));
                }
            }
            "host_call_reply" => {
                let token = frame.json.get("token").and_then(Value::as_u64).unwrap_or(0);
                let ok = frame.json.get("ok").and_then(Value::as_bool).unwrap_or(false);
                let reply = self.shared.borrow_mut().pending_ui_calls.remove(&token);
                if let Some(reply) = reply {
                    if ok {
                        let data = frame.json.get("data").cloned().unwrap_or(Value::Null);
                        reply(Ok(data));
                    } else {
                        let err = frame
                            .json
                            .get("error")
                            .and_then(Value::as_str)
                            .unwrap_or("Host call failed");
                        reply(Err(ApiError::runtime(err)));
                    }
                }
            }
            "prompt_reply" => {
                let token = frame.json.get("token").and_then(Value::as_u64).unwrap_or(0);
                let accepted = frame.json.get("accepted").and_then(Value::as_bool).unwrap_or(false);
                let cb = self.shared.borrow_mut().pending_prompts.remove(&token);
                if let Some(cb) = cb {
                    cb(accepted);
                }
            }
            other => {
                if frame.kind == FrameKind::Request {
                    self.shared
                        .borrow_mut()
                        .send_ui(&Frame::response_err(frame.id, format!("unknown UI op `{other}`")));
                }
            }
        }
    }

    fn handle_init(&mut self, args: &Value) {
        if self.initialized {
            return;
        }
        self.initialized = true;

        let data_dir = args
            .get("dataDir")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("zendia-extensions"));
        let locale = args
            .get("locale")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("en-US")
            .to_string();
        let auto_accept = args.get("autoAcceptPrompts").and_then(Value::as_bool).unwrap_or(false);
        let load_paths: Vec<PathBuf> = args
            .get("loadExtensions")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(PathBuf::from)
                    .collect()
            })
            .unwrap_or_default();
        let defer_runtime = args.get("deferRuntime").and_then(Value::as_bool).unwrap_or(false) && load_paths.is_empty();

        let _ = std::fs::create_dir_all(&data_dir);
        let storage_dir = data_dir.join("Extensions");
        let packages_dir = data_dir.join("ExtensionPackages");
        let _ = std::fs::create_dir_all(&storage_dir);
        let _ = std::fs::create_dir_all(&packages_dir);

        // Lock down the OS sandbox before parsing any untrusted extension files or packages.
        // Normal startup enters the sandbox in `run()` while single-threaded before spawning reader threads.
        if !self.sandbox_entered {
            let profile = SandboxProfile::ExtensionServer {
                data_dir: data_dir.clone(),
                read_only_paths: load_paths.clone(),
            };
            match enter_sandbox(&profile) {
                Ok(SandboxOutcome::Enforced | SandboxOutcome::Disabled) => {
                    self.sandbox_entered = true;
                }
                Ok(SandboxOutcome::Degraded { reason }) => {
                    self.sandbox_entered = true;
                    eprintln!("zendia-extension-server: sandbox degraded: {reason}");
                }
                Err(error) => {
                    eprintln!("zendia-extension-server: sandbox error (failing closed): {error}");
                    return;
                }
            }
        }

        {
            let mut shared = self.shared.borrow_mut();
            shared.storage = Some(ExtensionStorage::new(storage_dir));
            shared.locale = locale;
            shared.auto_accept_prompts = auto_accept;
        }
        self.store = Some(StoreState::new(packages_dir));

        // The user's bookmarks, before any extension runs and may ask for them.
        if let Some(bookmarks) = args.get("bookmarks") {
            let _ = self.dispatcher.host_event("bookmarksState", bookmarks);
        }

        // 1. Stream kept store packages from disk one at a time, backing each lazily by its on-disk archive.
        //    When `deferRuntime` is set (empty `about:newtab` launch), skip loading multi-MB `storage.local` / DNR
        //    rulesets and defer spawning background `HeadlessWebView` renderers until the first web view or action.
        let mut kept_ids = Vec::new();
        let kept_entries = self
            .store
            .as_ref()
            .map(|store| {
                store
                    .read_index()
                    .into_iter()
                    .map(|entry| {
                        let path = store.package_path(&entry);
                        (entry, path)
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if defer_runtime {
            self.runtime_deferred = true;
            let mut shared = self.shared.borrow_mut();
            shared.defer_heavy_storage = true;
            shared.suppress_extension_events = true;
        }
        for (entry, path) in kept_entries {
            let install_res = if defer_runtime {
                self.install_package_file_deferred(&path)
            } else {
                self.install_package_file_internal(&path, "", "auto")
                    .map(|id| (id, false))
            };
            match install_res {
                Ok((id, needs_heavy_reload)) => {
                    if let Some(store) = self.store.as_mut() {
                        store.kept.push(entry);
                    }
                    if defer_runtime && needs_heavy_reload {
                        self.deferred_heavy_packages.push((id.clone(), path));
                    }
                    kept_ids.push(id);
                }
                Err(error) => {
                    eprintln!("zendia-extension-server: kept package `{}` failed: {error}", entry.file);
                }
            }
        }
        if defer_runtime {
            let mut shared = self.shared.borrow_mut();
            shared.defer_heavy_storage = false;
            shared.suppress_extension_events = false;
        }

        // 2. Load --load-extension paths (overriding kept packages with the same ID).
        for path in &load_paths {
            let result = if path.is_dir() {
                self.install_directory_internal(path, "", "auto")
            } else {
                self.install_package_file_internal(path, "", "auto")
            };
            match result {
                Ok(id) => {
                    self.loaded_cli_ids.insert(id.clone());
                    self.start_background_page(&id, StartReason::Install);
                }
                Err(error) => {
                    eprintln!(
                        "zendia-extension-server: could not load extension '{}': {error}",
                        path.display()
                    );
                }
            }
        }

        // 3. Start background pages for kept packages that were not overridden by --load-extension (unless deferred).
        if defer_runtime {
            self.deferred_background_ids = kept_ids
                .into_iter()
                .filter(|id| !self.loaded_cli_ids.contains(id))
                .collect();
            self.runtime_deferred =
                !self.deferred_background_ids.is_empty() || !self.deferred_heavy_packages.is_empty();
        } else {
            for id in kept_ids {
                if !self.loaded_cli_ids.contains(&id) {
                    self.start_background_page(&id, StartReason::Startup);
                }
            }
        }
        // Release transient startup parsing/decompression arenas back to the OS.
        release_unused_heap();
        self.next_idle_trim_at = Some(Instant::now() + IDLE_MEMORY_TRIM_DELAY);

        self.push_network_interest();
        self.push_watch_interest();
        self.push_ui_state();
        if defer_runtime || !self.has_enabled_startup_network_extension() {
            self.notify_startup_network_ready();
        }
    }

    fn execute_action_clicked(&mut self, frame: &Frame) {
        let ext_id = frame.json.get("extensionId").and_then(Value::as_str).unwrap_or("");
        let tab_id = frame.json.get("tabId").and_then(Value::as_i64).or(self.active_tab_id);
        let mut args = json!({ "extensionId": ext_id });
        if let Some(t) = tab_id {
            args["tabId"] = json!(t);
        }
        let result = if self.disabled_ids.contains(ext_id) {
            Value::Null
        } else {
            self.dispatcher.host_event("actionClicked", &args)
        };
        if frame.kind == FrameKind::Request {
            self.shared.borrow_mut().send_ui(&Frame::response_ok(frame.id, result));
        } else if let Some(popup) = result.get("popup").and_then(Value::as_str) {
            self.shared.borrow_mut().send_ui(&Frame::event(json!({
                "op": "open_popup",
                "extensionId": ext_id,
                "popupUrl": popup,
            })));
        }
    }

    fn execute_command(&mut self, frame: &Frame) {
        let ext_id = frame.json.get("extensionId").and_then(Value::as_str).unwrap_or("");
        let result = if self.disabled_ids.contains(ext_id) {
            Value::Null
        } else {
            self.dispatcher.host_event("command", &frame.json)
        };
        if frame.kind == FrameKind::Request {
            self.shared.borrow_mut().send_ui(&Frame::response_ok(frame.id, result));
        } else if let Some(popup) = result.get("popup").and_then(Value::as_str) {
            self.shared.borrow_mut().send_ui(&Frame::event(json!({
                "op": "open_popup",
                "extensionId": ext_id,
                "popupUrl": popup,
            })));
        }
    }

    /// Wakes deferred extensions on the first UI extension action and waits briefly for `ext_id`'s background page to
    /// finish loading so `action.onClicked`, `commands.onCommand`, and popup `runtime.sendMessage` calls never race
    /// an unbooted background script.
    fn defer_ui_action_until_background_ready(&mut self, ext_id: &str, frame: &Frame) -> bool {
        let was_deferred = self.runtime_deferred;
        if was_deferred {
            self.wake_deferred_runtime();
        }
        if !was_deferred
            || self.disabled_ids.contains(ext_id)
            || self.shared.borrow().hub_writer.is_none()
            || !self.pending_start_reasons.contains_key(ext_id)
        {
            return false;
        }
        self.deferred_ui_actions.push(DeferredUiAction {
            extension_id: ext_id.to_string(),
            frame: frame.clone(),
            deadline: Instant::now() + WAKE_NETWORK_MAX_WAIT,
        });
        true
    }

    fn flush_deferred_ui_actions(&mut self, ready_extension_id: Option<&str>) {
        if self.deferred_ui_actions.is_empty() {
            return;
        }
        let now = Instant::now();
        let mut ready = Vec::new();
        let mut remaining = Vec::new();
        for action in self.deferred_ui_actions.drain(..) {
            let is_ready = ready_extension_id.is_some_and(|id| id == action.extension_id)
                || !self.pending_start_reasons.contains_key(&action.extension_id)
                || now >= action.deadline;
            if is_ready {
                ready.push(action);
            } else {
                remaining.push(action);
            }
        }
        self.deferred_ui_actions = remaining;
        for action in ready {
            match action.frame.op() {
                Some("action_clicked") => self.execute_action_clicked(&action.frame),
                Some("command") => self.execute_command(&action.frame),
                Some("context_menu_clicked") => {
                    let _ = self.dispatcher.host_event("contextMenuClicked", &action.frame.json);
                }
                _ => {}
            }
        }
    }

    fn extension_has_permission(&self, id: &str, predicate: impl Fn(&str) -> bool) -> bool {
        self.dispatcher
            .info_for(id)
            .and_then(|info| info.get("permissions").and_then(Value::as_array).cloned())
            .is_some_and(|perms| perms.iter().filter_map(Value::as_str).any(predicate))
    }

    fn has_deferred_network_extension(&self) -> bool {
        self.dispatcher.installed_ids().iter().any(|id| {
            if self.disabled_ids.contains(id) {
                return false;
            }
            self.extension_has_permission(id, |p| {
                matches!(
                    p,
                    "webRequest"
                        | "webRequestBlocking"
                        | "webNavigation"
                        | "declarativeNetRequest"
                        | "declarativeNetRequestWithHostAccess"
                )
            })
        })
    }

    fn wake_deferred_runtime(&mut self) {
        if !self.runtime_deferred {
            return;
        }
        self.runtime_deferred = false;

        // 1. Re-install deferred kept packages that skipped heavy `storage.local` / static DNR ruleset parsing.
        let mut still_disabled_heavy = Vec::new();
        let heavy = std::mem::take(&mut self.deferred_heavy_packages);
        self.shared.borrow_mut().suppress_extension_events = true;
        for (id, path) in heavy {
            if self.loaded_cli_ids.contains(&id) || self.dispatcher.management_info(&id).is_none() {
                continue;
            }
            if self.disabled_ids.contains(&id) {
                still_disabled_heavy.push((id, path));
                continue;
            }
            if let Err(error) = self.install_package_file_internal(&path, "", "auto") {
                eprintln!("zendia-extension-server: failed waking deferred package `{id}`: {error}");
            }
        }
        self.deferred_heavy_packages = still_disabled_heavy;
        {
            let mut shared = self.shared.borrow_mut();
            shared.suppress_extension_events = false;
            // Re-installing static DNR rulesets above emits `__network.changed` synchronously; clear those IDs so
            // `flush_side_effects()` does not mistake DNR reload for a booting background page attaching `webRequest`.
            shared.network_changed_extensions.clear();
        }

        // 2. Start deferred background pages for enabled extensions.
        let bg_ids = std::mem::take(&mut self.deferred_background_ids);
        let mut blocking_ids = HashSet::new();
        let mut non_blocking_net_ids = HashSet::new();
        for id in bg_ids {
            if self.disabled_ids.contains(&id) || self.loaded_cli_ids.contains(&id) {
                continue;
            }
            let has_bg = self.dispatcher.background_url(&id).is_some();
            if has_bg {
                if self.extension_has_permission(&id, |p| p == "webRequestBlocking") {
                    blocking_ids.insert(id.clone());
                } else if self.extension_has_permission(&id, |p| p == "webRequest") {
                    non_blocking_net_ids.insert(id.clone());
                }
            }
            self.start_background_page(&id, StartReason::Startup);
        }

        if self.shared.borrow().hub_writer.is_some() {
            // Prioritize blocking `webRequestBlocking` extensions (e.g. uBlock Origin); fall back to `webRequest`
            // extensions when no blocking one is present. DNR-only extensions (e.g. AdGuard MV3) are ready right now.
            let wait_ids = if !blocking_ids.is_empty() {
                blocking_ids
            } else {
                non_blocking_net_ids
            };
            if !wait_ids.is_empty() {
                self.pending_wake_network_ids = wait_ids;
                self.wake_network_deadline = Some(Instant::now() + WAKE_NETWORK_MAX_WAIT);
            }
        }

        release_unused_heap();
        self.next_idle_trim_at = Some(Instant::now() + IDLE_MEMORY_TRIM_DELAY);
        self.push_network_interest();
        self.push_watch_interest();
    }

    fn finish_wake_network_wait(&mut self) {
        self.pending_wake_network_ids.clear();
        self.wake_network_deadline = None;
        self.push_network_interest();
        let queued = std::mem::take(&mut self.queued_wake_network_stages);
        for item in queued {
            self.dispatch_network_stage(item.token, &item.stage, item.is_tab, &item.details);
        }
    }

    fn dispatch_network_stage(&mut self, token: u64, stage: &str, is_tab: bool, details: &Value) {
        if stage == "navigation" {
            if is_tab {
                let _ = self.dispatcher.host_event("navigation", details);
            }
            return;
        }
        let shared = Rc::clone(&self.shared);
        self.dispatcher.network_event(
            stage,
            details,
            Box::new(move |res| {
                if token == 0 {
                    return;
                }
                let answer = match res {
                    Ok(val) => val.to_string(),
                    Err(_) => "{}".to_string(),
                };
                shared.borrow_mut().send_hub(&Frame::event(json!({
                    "op": "network_answer",
                    "token": token,
                    "answerJson": answer,
                })));
            }),
        );
    }

    fn has_enabled_startup_network_extension(&self) -> bool {
        self.dispatcher.installed_ids().iter().any(|id| {
            if self.disabled_ids.contains(id) || self.dispatcher.background_url(id).is_none() {
                return false;
            }
            self.dispatcher
                .info_for(id)
                .and_then(|info| info.get("permissions").and_then(Value::as_array).cloned())
                .is_some_and(|perms| {
                    perms
                        .iter()
                        .filter_map(Value::as_str)
                        .any(|p| matches!(p, "webRequest" | "webRequestBlocking" | "webNavigation"))
                })
        })
    }

    fn notify_startup_network_ready(&mut self) {
        if !self.startup_network_ready_sent {
            self.startup_network_ready_sent = true;
            self.shared.borrow_mut().send_ui(&Frame::event(json!({
                "op": "startup_network_ready",
            })));
        }
    }

    fn handle_hub_frame(&mut self, frame: Frame) {
        let op = frame.op().unwrap_or("").to_string();
        match op.as_str() {
            "serve" => {
                self.wake_deferred_runtime();
                let url = frame.json.get("url").and_then(Value::as_str).unwrap_or("");
                let initiator = frame
                    .json
                    .get("initiator")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty());
                let incognito = frame.json.get("incognito").and_then(Value::as_bool).unwrap_or(false);
                let reply = match self.dispatcher.serve(url, initiator) {
                    Some(served)
                        if !self.disabled_ids.contains(&served.extension_id)
                            && (!incognito
                                || served.extension_id == webext::store::STORE_BRIDGE_KEY
                                || self.dispatcher.private_allowed(&served.extension_id)) =>
                    {
                        Frame::response_ok_with_binary(
                            frame.id,
                            json!({
                                "found": true,
                                "status": served.status,
                                "mime": served.mime,
                                "csp": served.csp,
                                "extensionId": served.extension_id,
                            }),
                            served.body,
                        )
                    }
                    _ => Frame::response_ok(frame.id, json!({ "found": false })),
                };
                self.shared.borrow_mut().send_hub(&reply);
            }
            "content_script_programs" => {
                self.wake_deferred_runtime();
                let target = document_of(&frame.json);
                let incognito = frame.json.get("incognito").and_then(Value::as_bool).unwrap_or(false);
                let programs = if self.dispatcher.extension_for_url(target.url).is_some() {
                    Value::Array(Vec::new())
                } else {
                    let mut list = self.dispatcher.content_script_programs_in(&target);
                    if let Some(arr) = list.as_array_mut() {
                        arr.retain(|entry| {
                            let ext_id = entry.get("extensionId").and_then(Value::as_str).unwrap_or("");
                            if ext_id == EXTERNAL_BRIDGE_KEY {
                                return self
                                    .dispatcher
                                    .external_connectable_ids_for(target.url)
                                    .into_iter()
                                    .any(|id| {
                                        !self.disabled_ids.contains(&id)
                                            && (!incognito || self.dispatcher.private_allowed(&id))
                                    });
                            }
                            // The store bridge is no extension; an extension runs in a private document only when allowed.
                            let private_ok = !incognito
                                || ext_id == webext::store::STORE_BRIDGE_KEY
                                || self.dispatcher.private_allowed(ext_id);
                            !self.disabled_ids.contains(ext_id) && private_ok
                        });
                    }
                    list
                };
                self.shared.borrow_mut().send_hub(&Frame::response_ok(
                    frame.id,
                    json!({ "programs": programs.to_string() }),
                ));
            }
            "context_init" => {
                self.wake_deferred_runtime();
                let reply = self.handle_hub_context_init(frame.id, &frame.json);
                self.shared.borrow_mut().send_hub(&reply);
            }
            "context_destroyed" => {
                let context_id = frame.json.get("contextId").and_then(Value::as_u64).unwrap_or(0);
                if self.contexts.remove(&context_id).is_some() {
                    self.dispatcher.context_destroyed(context_id);
                }
            }
            "api_call_sync" => {
                let context_id = frame.json.get("contextId").and_then(Value::as_u64).unwrap_or(0);
                let name = frame.json.get("name").and_then(Value::as_str).unwrap_or("");
                let args_json = frame.json.get("argsJson").and_then(Value::as_str).unwrap_or("[]");
                let result = self.handle_api_call_sync(context_id, name, args_json);
                self.shared
                    .borrow_mut()
                    .send_hub(&Frame::response_ok(frame.id, json!({ "result": result })));
            }
            "api_call" => {
                let context_id = frame.json.get("contextId").and_then(Value::as_u64).unwrap_or(0);
                let request_id = frame.json.get("requestId").and_then(Value::as_u64).unwrap_or(0);
                let view_id = frame.json.get("viewId").and_then(Value::as_u64).unwrap_or(0);
                let name = frame.json.get("name").and_then(Value::as_str).unwrap_or("").to_string();
                let args_json = frame
                    .json
                    .get("argsJson")
                    .and_then(Value::as_str)
                    .unwrap_or("[]")
                    .to_string();
                self.handle_api_call(context_id, request_id, view_id, &name, &args_json);
            }
            "network_stage" => {
                self.wake_deferred_runtime();
                let token = frame.json.get("token").and_then(Value::as_u64).unwrap_or(0);
                let stage = frame.json.get("stage").and_then(Value::as_str).unwrap_or("");
                let is_tab = frame.json.get("isTab").and_then(Value::as_bool).unwrap_or(false);
                let details = frame.json.get("details").cloned().unwrap_or_else(|| json!({}));

                // If a deferred `webRequest` blocker is still booting, hold regular tab requests briefly until its
                // listeners attach so the very first navigation from `about:newtab` never leaks unfiltered requests.
                // Never hold requests initiated by an extension background page itself (tabId == -1 / extension origin).
                let initiator_is_extension = details
                    .get("initiator")
                    .or_else(|| details.get("originUrl"))
                    .and_then(Value::as_str)
                    .is_some_and(|u| u.starts_with("chrome-extension://") || u.starts_with("moz-extension://"));
                let url_is_extension = details
                    .get("url")
                    .and_then(Value::as_str)
                    .is_some_and(|u| u.starts_with("chrome-extension://") || u.starts_with("moz-extension://"));
                let tab_id = details.get("tabId").and_then(Value::as_i64).unwrap_or(-1);
                if !self.pending_wake_network_ids.is_empty()
                    && (is_tab || tab_id >= 0)
                    && !initiator_is_extension
                    && !url_is_extension
                {
                    self.queued_wake_network_stages.push(QueuedNetworkStage {
                        token,
                        stage: stage.to_string(),
                        is_tab,
                        details,
                    });
                    return;
                }
                self.dispatch_network_stage(token, stage, is_tab, &details);
            }
            "background_loaded" => {
                let ext_id = frame.json.get("extensionId").and_then(Value::as_str).unwrap_or("");
                if let Some(reason) = self.pending_start_reasons.remove(ext_id) {
                    match reason {
                        StartReason::Install => {
                            self.dispatcher.notify_installed(ext_id, "install", None);
                            if self.loaded_cli_ids.contains(ext_id) {
                                self.dispatcher.notify_startup(ext_id);
                            }
                        }
                        StartReason::Update => {
                            self.dispatcher.notify_installed(ext_id, "update", None);
                        }
                        StartReason::Startup => {
                            self.dispatcher.notify_startup(ext_id);
                        }
                    }
                }
                self.flush_deferred_ui_actions(Some(ext_id));
                if !self.pending_wake_network_ids.is_empty()
                    && self
                        .pending_wake_network_ids
                        .iter()
                        .all(|id| !self.pending_start_reasons.contains_key(id))
                {
                    // Every waited extension finished loading its background page; cap any remaining wait to a short
                    // grace window for async `storage.local.get` -> `webRequest.addListener` setup.
                    let grace_deadline = Instant::now() + WAKE_NETWORK_POST_LOAD_GRACE;
                    self.wake_network_deadline = Some(match self.wake_network_deadline {
                        Some(existing) => existing.min(grace_deadline),
                        None => grace_deadline,
                    });
                }
                self.next_idle_trim_at = Some(Instant::now() + IDLE_MEMORY_TRIM_DELAY);
            }
            "cookie_changed" => {
                let _ = self.dispatcher.host_event("cookieChanged", &frame.json);
            }
            "offscreen_closed" => {
                let _ = self.dispatcher.host_event("offscreenClosed", &frame.json);
            }
            "hub_host_call_reply" => {
                let token = frame.json.get("token").and_then(Value::as_u64).unwrap_or(0);
                let ok = frame.json.get("ok").and_then(Value::as_bool).unwrap_or(false);
                let reply = self.shared.borrow_mut().pending_hub_calls.remove(&token);
                if let Some(reply) = reply {
                    if ok {
                        let data = frame.json.get("data").cloned().unwrap_or(Value::Null);
                        reply(Ok(data));
                    } else {
                        let err = frame
                            .json
                            .get("error")
                            .and_then(Value::as_str)
                            .unwrap_or("Hub host call failed");
                        reply(Err(ApiError::runtime(err)));
                    }
                }
            }
            "download_reply" => {
                let token = frame.json.get("token").and_then(Value::as_u64).unwrap_or(0);
                let ok = frame.json.get("ok").and_then(Value::as_bool).unwrap_or(false);
                let cb = self.shared.borrow_mut().pending_downloads.remove(&token);
                if let Some(cb) = cb {
                    if ok {
                        cb(Ok(frame.binary));
                    } else {
                        let err = frame
                            .json
                            .get("error")
                            .and_then(Value::as_str)
                            .unwrap_or("Download failed")
                            .to_string();
                        cb(Err(err));
                    }
                }
            }
            other => {
                if frame.kind == FrameKind::Request {
                    self.shared
                        .borrow_mut()
                        .send_hub(&Frame::response_err(frame.id, format!("unknown Hub op `{other}`")));
                }
            }
        }
    }

    fn handle_hub_context_init(&mut self, frame_id: u64, req: &Value) -> Frame {
        let url = req.get("url").and_then(Value::as_str).unwrap_or("");
        let origin = req.get("origin").and_then(Value::as_str).unwrap_or("");
        let bridge_key = req.get("bridgeKey").and_then(Value::as_str).unwrap_or("");
        let frame_id_num = req.get("frameId").and_then(Value::as_i64).unwrap_or(0);
        let tab_id = req.get("tabId").and_then(Value::as_i64);
        let is_popup = req.get("isPopup").and_then(Value::as_bool).unwrap_or(false);
        let has_injection_grant = req.get("hasInjectionGrant").and_then(Value::as_bool).unwrap_or(false);

        if bridge_key == STORE_BRIDGE_KEY {
            let store = store_for_url(url);
            let origin_store = if origin.is_empty() || origin == "null" {
                None
            } else {
                store_for_url(&format!("{origin}/"))
            };
            let Some(store) = store.filter(|s| Some(*s) == origin_store) else {
                return Frame::response_ok(frame_id, json!({ "ok": false, "misbehaved": true }));
            };
            let context_id = self.alloc_context_id();
            let store_str = store.as_str().to_string();
            let store_key = store_page_key(&store_str);
            self.contexts.insert(
                context_id,
                ContextEntry {
                    extension_id: store_key.clone(),
                    kind: ContextKind::Other,
                    is_store: true,
                    store_name: Some(store_str.clone()),
                },
            );
            let init_json = json!({ "store": store_str }).to_string();
            return Frame::response_ok(
                frame_id,
                json!({
                    "ok": true,
                    "contextId": context_id,
                    "extensionId": store_key,
                    "initJson": init_json,
                }),
            );
        }

        if bridge_key == EXTERNAL_BRIDGE_KEY {
            // Opaque origins (`"null"` / empty, e.g. sandboxed iframes or data: documents) must never receive
            // `externally_connectable` access even if their serialized URL matches a manifest pattern.
            if origin.is_empty() || origin == "null" {
                return Frame::response_ok(frame_id, json!({ "ok": false }));
            }
            let url_origin = webext::browser::origin_of(url);
            if url_origin != origin {
                return Frame::response_ok(frame_id, json!({ "ok": false, "misbehaved": true }));
            }
            let incognito = req.get("incognito").and_then(Value::as_bool).unwrap_or(false)
                || tab_id.is_some_and(|id| self.private_tab_ids.contains(&id));
            let allowed = self
                .dispatcher
                .external_connectable_ids_for(url)
                .into_iter()
                .any(|id| !self.disabled_ids.contains(&id) && (!incognito || self.dispatcher.private_allowed(&id)));
            if !allowed {
                return Frame::response_ok(frame_id, json!({ "ok": false }));
            }
            let context_id = self.alloc_context_id();
            let created = self.dispatcher.external_context_created(ContextInfo {
                id: context_id,
                extension_id: EXTERNAL_BRIDGE_KEY.to_string(),
                kind: ContextKind::Other,
                tab_id,
                frame_id: Some(frame_id_num),
                url: Some(url.to_string()),
            });
            if created.is_err() {
                return Frame::response_ok(frame_id, json!({ "ok": false }));
            }
            self.contexts.insert(
                context_id,
                ContextEntry {
                    extension_id: EXTERNAL_BRIDGE_KEY.to_string(),
                    kind: ContextKind::Other,
                    is_store: false,
                    store_name: None,
                },
            );
            let Some(init) = self.dispatcher.init_data_for_external_context(context_id) else {
                self.contexts.remove(&context_id);
                self.dispatcher.context_destroyed(context_id);
                return Frame::response_ok(frame_id, json!({ "ok": false }));
            };
            return Frame::response_ok(
                frame_id,
                json!({
                    "ok": true,
                    "contextId": context_id,
                    "extensionId": EXTERNAL_BRIDGE_KEY,
                    "initJson": init.to_string(),
                }),
            );
        }

        let origin_ext = if origin.starts_with("chrome-extension://") || origin.starts_with("moz-extension://") {
            self.dispatcher.extension_for_url(&format!("{origin}/"))
        } else {
            None
        };

        let (extension_id, kind) = if bridge_key.is_empty() {
            let Some(owner) = origin_ext else {
                return Frame::response_ok(frame_id, json!({ "ok": false, "misbehaved": true }));
            };
            if self.disabled_ids.contains(&owner) {
                return Frame::response_ok(frame_id, json!({ "ok": false }));
            }
            let kind = if self.dispatcher.is_background_url(&owner, url) {
                ContextKind::Background
            } else {
                ContextKind::ExtensionPage
            };
            (owner, kind)
        } else {
            let ext_id = bridge_key.to_string();
            if self.disabled_ids.contains(&ext_id) || origin_ext.is_some() {
                return Frame::response_ok(frame_id, json!({ "ok": false }));
            }
            let target = document_of(req);
            let (matches, allowed) = self
                .dispatcher
                .with_extension(&ext_id, |e| {
                    let matches = !matching_content_scripts(&e.manifest, &target).is_empty();
                    (matches, content_scripts::rules_allow(&e.permissions, &target))
                })
                .unwrap_or_default();
            if !has_injection_grant && !matches {
                return Frame::response_ok(frame_id, json!({ "ok": false, "misbehaved": true }));
            }
            // The page did nothing wrong: the user may have just taken the site from the extension.
            if !has_injection_grant && !allowed {
                return Frame::response_ok(frame_id, json!({ "ok": false }));
            }
            (ext_id, ContextKind::ContentScript)
        };

        let context_tab_id = if kind != ContextKind::Background && !is_popup {
            tab_id
        } else {
            None
        };
        let context_frame_id = if kind == ContextKind::ContentScript {
            Some(frame_id_num)
        } else {
            None
        };

        let context_id = self.alloc_context_id();
        let created = self.dispatcher.context_created(ContextInfo {
            id: context_id,
            extension_id: extension_id.clone(),
            kind,
            tab_id: context_tab_id,
            frame_id: context_frame_id,
            url: Some(url.to_string()),
        });
        if created.is_err() {
            return Frame::response_ok(frame_id, json!({ "ok": false }));
        }

        self.contexts.insert(
            context_id,
            ContextEntry {
                extension_id: extension_id.clone(),
                kind,
                is_store: false,
                store_name: None,
            },
        );

        let Some(mut init) = self.dispatcher.init_data_for_context(context_id) else {
            self.contexts.remove(&context_id);
            self.dispatcher.context_destroyed(context_id);
            return Frame::response_ok(frame_id, json!({ "ok": false }));
        };
        if is_popup && kind == ContextKind::ExtensionPage {
            init["isPopup"] = json!(true);
        }

        Frame::response_ok(
            frame_id,
            json!({
                "ok": true,
                "contextId": context_id,
                "extensionId": extension_id,
                "initJson": init.to_string(),
            }),
        )
    }

    fn handle_api_call_sync(&mut self, context_id: u64, name: &str, args_json: &str) -> Option<String> {
        let entry = self.contexts.get(&context_id)?.clone();
        if entry.is_store
            || entry.extension_id == EXTERNAL_BRIDGE_KEY
            || self.disabled_ids.contains(&entry.extension_id)
        {
            return None;
        }
        let args = parse_json_array(args_json);
        let call = ApiCall {
            extension_id: entry.extension_id,
            function: name.to_string(),
            args,
            caller: webext::host::Caller {
                context: entry.kind,
                context_id: Some(context_id),
                tab_id: None,
                frame_id: None,
                url: None,
            },
        };
        let result: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
        let slot = Rc::clone(&result);
        self.dispatcher.dispatch(
            call,
            Box::new(move |res| {
                if let Ok(val) = res {
                    *slot.borrow_mut() = Some(val.to_string());
                }
            }),
        );
        result.borrow_mut().take()
    }

    fn handle_api_call(&mut self, context_id: u64, request_id: u64, view_id: u64, name: &str, args_json: &str) {
        let Some(entry) = self.contexts.get(&context_id).cloned() else {
            self.send_api_reply(context_id, request_id, false, "Extension context invalidated.");
            return;
        };

        if name.starts_with("__ui.") {
            self.send_api_reply(context_id, request_id, true, "null");
            if entry.kind == ContextKind::ExtensionPage {
                self.shared.borrow_mut().send_ui(&Frame::event(json!({
                    "op": "popup_request",
                    "viewId": view_id,
                    "extensionId": entry.extension_id,
                    "name": name,
                    "argsJson": args_json,
                })));
            }
            return;
        }

        if entry.is_store {
            let store_name = entry.store_name.unwrap_or_default();
            self.handle_store_api_call(context_id, request_id, &store_name, name, args_json);
            return;
        }

        if self.disabled_ids.contains(&entry.extension_id) {
            self.send_api_reply(context_id, request_id, false, "Extension is disabled.");
            return;
        }

        // Bound untrusted web-page externally_connectable payloads so a hostile page cannot OOM ExtensionServer.
        const MAX_EXTERNAL_BRIDGE_ARGS_BYTES: usize = 4 * 1024 * 1024;
        if entry.extension_id == EXTERNAL_BRIDGE_KEY && args_json.len() > MAX_EXTERNAL_BRIDGE_ARGS_BYTES {
            self.send_api_reply(context_id, request_id, false, "Message exceeds maximum allowed size.");
            return;
        }

        let args = parse_json_array(args_json);
        if matches!(name, "runtime.sendMessage" | "runtime.connect")
            && let Some(target_id) = args.first().and_then(Value::as_str)
            && target_id != entry.extension_id
            && self.disabled_ids.contains(target_id)
        {
            self.send_api_reply(context_id, request_id, false, NO_RECEIVER);
            return;
        }
        let call = ApiCall {
            extension_id: entry.extension_id,
            function: name.to_string(),
            args,
            caller: webext::host::Caller {
                context: entry.kind,
                context_id: Some(context_id),
                tab_id: None,
                frame_id: None,
                url: None,
            },
        };
        let shared = Rc::clone(&self.shared);
        self.dispatcher.dispatch(
            call,
            Box::new(move |res| match res {
                Ok(val) => {
                    shared.borrow_mut().send_hub(&Frame::event(json!({
                        "op": "api_reply",
                        "contextId": context_id,
                        "requestId": request_id,
                        "ok": true,
                        "json": val.to_string(),
                    })));
                }
                Err(err) => {
                    shared.borrow_mut().send_hub(&Frame::event(json!({
                        "op": "api_reply",
                        "contextId": context_id,
                        "requestId": request_id,
                        "ok": false,
                        "json": err.message,
                    })));
                }
            }),
        );
    }

    fn handle_store_api_call(&mut self, context_id: u64, request_id: u64, store: &str, name: &str, args_json: &str) {
        let args = parse_json_array(args_json);
        let str_arg = |idx: usize| -> String { args.get(idx).and_then(Value::as_str).unwrap_or("").to_string() };

        if store == "chrome" && name.starts_with("cws.") {
            let id = str_arg(0);
            match name {
                "cws.getAll" => {
                    let list = self.dispatcher.management_list().to_string();
                    self.send_api_reply(context_id, request_id, true, &list);
                }
                "cws.get" => match self.dispatcher.management_info(&id) {
                    Some(info) => self.send_api_reply(context_id, request_id, true, &info.to_string()),
                    None => self.send_api_reply(
                        context_id,
                        request_id,
                        false,
                        &format!("Failed to find extension with id {id}."),
                    ),
                },
                "cws.getExtensionStatus" => {
                    let status = if self.dispatcher.management_info(&id).is_some() {
                        if self.disabled_ids.contains(&id) {
                            "disabled"
                        } else {
                            "enabled"
                        }
                    } else {
                        "installable"
                    };
                    self.send_api_reply(context_id, request_id, true, &json!(status).to_string());
                }
                "cws.permissionWarningsByManifest" => {
                    let preview = preview_manifest(&id, "");
                    if preview.get("ok").and_then(Value::as_bool).unwrap_or(false) {
                        let warnings = preview.get("warnings").cloned().unwrap_or_else(|| json!([]));
                        self.send_api_reply(context_id, request_id, true, &warnings.to_string());
                    } else {
                        self.send_api_reply(context_id, request_id, false, "Could not read the manifest.");
                    }
                }
                "cws.permissionWarningsById" => {
                    match self
                        .dispatcher
                        .with_extension(&id, |e| permission_warnings(&e.manifest))
                    {
                        Some(warnings) => {
                            self.send_api_reply(context_id, request_id, true, &json!(warnings).to_string())
                        }
                        None => self.send_api_reply(context_id, request_id, false, "Could not read the manifest."),
                    }
                }
                "cws.beginInstall" => {
                    self.handle_cws_begin_install(context_id, request_id, &args);
                }
                "cws.completeInstall" => {
                    self.handle_cws_complete_install(context_id, request_id, &id);
                }
                "cws.setEnabled" => {
                    if self.dispatcher.management_info(&id).is_none() {
                        self.send_api_reply(
                            context_id,
                            request_id,
                            false,
                            &format!("Failed to find extension with id {id}."),
                        );
                    } else {
                        let enabled = args.get(1).and_then(Value::as_bool).unwrap_or(true);
                        self.set_extension_enabled(&id, enabled);
                        self.send_api_reply(context_id, request_id, true, "");
                    }
                }
                "cws.uninstall" => {
                    let Some(info) = self.dispatcher.management_info(&id) else {
                        self.send_api_reply(
                            context_id,
                            request_id,
                            false,
                            &format!("Failed to find extension with id {id}."),
                        );
                        return;
                    };
                    let confirm = args.get(1).and_then(Value::as_bool).unwrap_or(false);
                    if !confirm {
                        self.finish_uninstall(&id);
                        self.send_api_reply(context_id, request_id, true, "");
                        return;
                    }
                    let display_name = name_or_id(Some(&info), &id);
                    let shared = Rc::clone(&self.shared);
                    let target_id = id.clone();
                    self.shared.borrow_mut().request_prompt(
                        format!("Remove \"{display_name}\"?"),
                        "The extension and the data it stored will be removed.".to_string(),
                        Vec::new(),
                        "Remove".to_string(),
                        None,
                        Box::new(move |accepted| {
                            if !accepted {
                                shared.borrow_mut().send_hub(&Frame::event(json!({
                                    "op": "api_reply",
                                    "contextId": context_id,
                                    "requestId": request_id,
                                    "ok": false,
                                    "json": "User cancelled uninstall",
                                })));
                                return;
                            }
                            shared.borrow_mut().queued_actions.push(QueuedAction::RemoveExtension {
                                id: target_id,
                                confirm: false,
                            });
                            shared.borrow_mut().send_hub(&Frame::event(json!({
                                "op": "api_reply",
                                "contextId": context_id,
                                "requestId": request_id,
                                "ok": true,
                                "json": "",
                            })));
                        }),
                    );
                }
                _ => {
                    self.send_api_reply(
                        context_id,
                        request_id,
                        false,
                        &format!("{name} is not supported by this browser."),
                    );
                }
            }
            return;
        }

        if store == "firefox" && name.starts_with("amo.") {
            let id = str_arg(0);
            match name {
                "amo.getAddonByID" => {
                    let payload = if id.is_empty() {
                        "null".to_string()
                    } else {
                        self.dispatcher
                            .amo_addon(&id)
                            .map_or_else(|| "null".to_string(), |v| v.to_string())
                    };
                    self.send_api_reply(context_id, request_id, true, &payload);
                }
                "amo.install" => {
                    let Some(install_id) = args.first().and_then(Value::as_i64) else {
                        self.send_api_reply(context_id, request_id, false, "Bad install request.");
                        return;
                    };
                    let url = str_arg(1);
                    let hash = str_arg(2);
                    self.handle_amo_install(context_id, request_id, install_id, url, hash);
                }
                "amo.cancel" => self.send_api_reply(context_id, request_id, true, ""),
                "amo.uninstall" => {
                    let removed = self.finish_uninstall(&id);
                    self.send_api_reply(context_id, request_id, true, if removed { "true" } else { "false" });
                }
                "amo.setEnabled" => {
                    let enabled = args.get(1).and_then(Value::as_bool).unwrap_or(true);
                    self.set_extension_enabled(&id, enabled);
                    self.send_api_reply(context_id, request_id, true, "");
                }
                _ => self.send_api_reply(
                    context_id,
                    request_id,
                    false,
                    &format!("{name} is not supported by this browser."),
                ),
            }
            return;
        }

        self.send_api_reply(context_id, request_id, false, "This store API is not available here.");
    }

    fn handle_cws_begin_install(&mut self, context_id: u64, request_id: u64, args: &[Value]) {
        let Some(details) = args.first().and_then(Value::as_object) else {
            self.send_api_reply(context_id, request_id, true, &json!("unknown_error").to_string());
            return;
        };
        let id = details.get("id").and_then(Value::as_str).unwrap_or("").to_string();
        let manifest = details
            .get("manifest")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let localized_name = details.get("localizedName").and_then(Value::as_str).unwrap_or("");

        if chrome_web_store_download_url(&id, REPORTED_CHROME_VERSION).is_none() {
            self.send_api_reply(context_id, request_id, true, &json!("invalid_id").to_string());
            return;
        }
        if self
            .store
            .as_ref()
            .is_some_and(|s| s.installs_in_progress.contains(&id))
        {
            self.send_api_reply(context_id, request_id, true, &json!("install_in_progress").to_string());
            return;
        }

        let preview = preview_manifest(&manifest, localized_name);
        if !preview.get("ok").and_then(Value::as_bool).unwrap_or(false) {
            self.send_api_reply(context_id, request_id, true, &json!("manifest_error").to_string());
            return;
        }
        let display_name = preview
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(&id)
            .to_string();
        let warnings: Vec<String> = preview
            .get("warnings")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        let is_update = self.dispatcher.management_info(&id).is_some();

        if let Some(store) = self.store.as_mut() {
            store.installs_in_progress.insert(id.clone());
        }

        let version = preview.get("version").and_then(Value::as_str).unwrap_or("").to_string();
        let title = if is_update {
            format!("Reinstall {display_name}?")
        } else {
            format!("Add {display_name}?")
        };
        let message = if warnings.is_empty() {
            "It asks for no special permissions.".to_string()
        } else {
            "It will be able to:".to_string()
        };

        if let Some(store) = self.store.as_mut() {
            store.approved_cws_installs.insert(format!("pending:{id}"), manifest);
        }
        self.shared
            .borrow_mut()
            .cws_subjects
            .insert(id.clone(), (display_name.clone(), None));
        let icon_url = details.get("iconUrl").and_then(Value::as_str).unwrap_or("").to_string();
        let shared = Rc::clone(&self.shared);
        let ext_id = id.clone();
        let token = self.shared.borrow_mut().request_prompt(
            title,
            message,
            warnings.iter().map(|w| install::warning_detail(w)).collect(),
            if is_update { "Reinstall" } else { "Add extension" }.to_string(),
            Some(json!({ "name": display_name, "version": version, "source": "Chrome Web Store" })),
            Box::new(move |accepted| {
                let mut s = shared.borrow_mut();
                s.queued_actions
                    .push(QueuedAction::FinishCwsBegin { id: ext_id, accepted });
                s.send_hub(&Frame::event(json!({
                    "op": "api_reply",
                    "contextId": context_id,
                    "requestId": request_id,
                    "ok": true,
                    "json": if accepted { "\"\"" } else { "\"user_cancelled\"" },
                })));
            }),
        );
        if let Some(token) = token {
            self.fetch_prompt_icon(token, &id, &icon_url);
        }
    }

    /// Gets the store's icon for an open install prompt and hands it to the UI. HTTPS and `data:` URLs only.
    fn fetch_prompt_icon(&mut self, token: u64, extension_id: &str, icon_url: &str) {
        let deliver = {
            let shared = Rc::clone(&self.shared);
            let extension_id = extension_id.to_string();
            move |bytes: Vec<u8>| {
                let Some(icon) = install::sniff_icon(&bytes) else {
                    return;
                };
                let mut s = shared.borrow_mut();
                if let Some(subject) = s.cws_subjects.get_mut(&extension_id) {
                    subject.1 = Some(icon.clone());
                }
                let mut frame = icon.to_json();
                frame["op"] = json!("prompt_icon");
                frame["token"] = json!(token);
                s.send_ui(&Frame::event(frame));
            }
        };
        if icon_url.starts_with("data:") {
            if let Some(bytes) = install::data_url_bytes(icon_url) {
                deliver(bytes);
            }
            return;
        }
        if !icon_url.starts_with("https://") || self.shared.borrow().hub_writer.is_none() {
            return;
        }
        self.shared.borrow_mut().request_hub_download(
            icon_url.to_string(),
            Box::new(move |result| {
                if let Ok(bytes) = result {
                    deliver(bytes);
                }
            }),
        );
    }

    fn handle_cws_complete_install(&mut self, context_id: u64, request_id: u64, extension_id: &str) {
        let approved = self
            .store
            .as_mut()
            .and_then(|s| s.approved_cws_installs.remove(extension_id));
        let Some(approved_manifest) = approved else {
            if let Some(s) = self.store.as_mut() {
                s.installs_in_progress.remove(extension_id);
            }
            self.send_api_reply(context_id, request_id, false, "No install of this item was approved.");
            return;
        };

        let Some(url) = chrome_web_store_download_url(extension_id, REPORTED_CHROME_VERSION) else {
            if let Some(s) = self.store.as_mut() {
                s.installs_in_progress.remove(extension_id);
            }
            self.send_api_reply(context_id, request_id, false, "Invalid extension id.");
            return;
        };

        let (name, icon) = self
            .shared
            .borrow()
            .cws_subjects
            .get(extension_id)
            .cloned()
            .unwrap_or_else(|| (extension_id.to_string(), None));
        let shared = Rc::clone(&self.shared);
        let ext_id = extension_id.to_string();
        let install_id = self.shared.borrow_mut().install_start(
            Stage::Downloading,
            extension_id.to_string(),
            name,
            "Chrome Web Store".to_string(),
            icon,
            Box::new(move |failure| {
                let mut s = shared.borrow_mut();
                let reason = failure.unwrap_or_else(|| "User cancelled install".to_string());
                s.send_api_reply_to_page(context_id, request_id, false, &reason);
                s.queued_actions.push(QueuedAction::EndCwsInstall(ext_id));
            }),
        );

        CwsDownload {
            shared: Rc::clone(&self.shared),
            dispatcher: self.dispatcher.clone(),
            install_id,
            extension_id: extension_id.to_string(),
            approved_manifest,
            url,
            context_id,
            request_id,
            packages_dir: self.packages_dir(),
        }
        .start();
    }

    fn handle_amo_install(
        &mut self,
        context_id: u64,
        request_id: u64,
        page_install_id: i64,
        url: String,
        hash: String,
    ) {
        if !url.starts_with("https://") {
            self.send_api_reply(
                context_id,
                request_id,
                false,
                "Extension packages are only downloaded over HTTPS.",
            );
            return;
        }

        let shared = Rc::clone(&self.shared);
        let install_id = self.shared.borrow_mut().install_start(
            Stage::Downloading,
            String::new(),
            amo_name_from_url(&url),
            store_display_name("firefox").to_string(),
            None,
            Box::new(move |failure| {
                let mut s = shared.borrow_mut();
                let message = match &failure {
                    Some(_) => amo_install_progress(
                        page_install_id,
                        "onDownloadFailed",
                        "STATE_DOWNLOAD_FAILED",
                        Some("ERROR_NETWORK_FAILURE"),
                        None,
                    ),
                    None => amo_install_progress(page_install_id, "onInstallCancelled", "STATE_CANCELLED", None, None),
                };
                s.send_to_page_context(context_id, &message);
                let reason = failure.unwrap_or_else(|| "User cancelled install".to_string());
                s.send_api_reply_to_page(context_id, request_id, false, &reason);
            }),
        );

        AmoDownload {
            shared: Rc::clone(&self.shared),
            dispatcher: self.dispatcher.clone(),
            install_id,
            page_install_id,
            url,
            hash,
            context_id,
            request_id,
            packages_dir: self.packages_dir(),
        }
        .start();
    }

    /// A package file from this computer was opened: shows what the extension may do, and installs it once accepted.
    fn offer_package(&mut self, file_name: &str, bytes: Vec<u8>) {
        let previous = self.shared.borrow_mut().offered_package.take();
        if let Some((token, install_id)) = previous {
            let mut s = self.shared.borrow_mut();
            if s.pending_prompts.remove(&token).is_some() {
                s.install_forget(install_id);
            }
        }

        let locale = self.shared.borrow().locale.clone();
        let install_id = self.shared.borrow_mut().install_start(
            Stage::Checking,
            String::new(),
            file_name.to_string(),
            FROM_THIS_COMPUTER.to_string(),
            None,
            Box::new(|_| {}),
        );
        let summary = match summarize_package(&bytes, &locale) {
            Ok(summary) => summary,
            Err(error) => {
                self.shared
                    .borrow_mut()
                    .install_failed_final(install_id, format!("It couldn't be installed: {error}"));
                return;
            }
        };

        let is_update = self.dispatcher.management_info(&summary.id).is_some();
        let shared = Rc::clone(&self.shared);
        let mut s = self.shared.borrow_mut();
        s.install_rename(install_id, &summary.id, &summary.name);
        s.install_stage(install_id, Stage::AwaitingApproval);
        let token = s.request_install_prompt(
            &summary,
            FROM_THIS_COMPUTER,
            is_update,
            Box::new(move |accepted| {
                let mut s = shared.borrow_mut();
                s.offered_package = None;
                if accepted {
                    s.install_stage(install_id, Stage::Installing);
                    s.queued_actions.push(QueuedAction::InstallOffered {
                        install_id,
                        bytes,
                        is_update,
                    });
                } else {
                    s.install_forget(install_id);
                }
            }),
        );
        s.offered_package = token.map(|token| (token, install_id));
    }

    fn packages_dir(&self) -> PathBuf {
        self.store
            .as_ref()
            .map(|s| s.packages_dir().to_path_buf())
            .unwrap_or_else(|| std::env::temp_dir().join("zendia-ext-packages"))
    }

    fn send_api_reply(&mut self, context_id: u64, request_id: u64, ok: bool, payload: &str) {
        self.shared.borrow_mut().send_hub(&Frame::event(json!({
            "op": "api_reply",
            "contextId": context_id,
            "requestId": request_id,
            "ok": ok,
            "json": payload,
        })));
    }

    fn alloc_context_id(&mut self) -> u64 {
        let id = self.next_context_id;
        self.next_context_id = self.next_context_id.wrapping_add(1).max(1);
        id
    }

    /// `from_file` is for a package the user has as a file, which may come from anywhere.
    fn install_package_bytes(
        &mut self,
        bytes: Vec<u8>,
        id_override: &str,
        base_url: &str,
        keep: bool,
        from_file: bool,
    ) -> Result<Value, String> {
        let was_installed = false;
        let locale = self.shared.borrow().locale.clone();
        let id = if keep && let Some(store) = self.store.as_mut() {
            install_package_and_keep(
                &self.dispatcher,
                bytes,
                &locale,
                id_override,
                base_url,
                from_file,
                store,
            )?
        } else {
            self.install_package_internal(bytes, id_override, base_url)?
        };
        self.apply_default_unpinned_if_new(&id);
        self.icon_cache.borrow_mut().retain(|(eid, _), _| eid != &id);
        self.deferred_background_ids.retain(|eid| eid != &id);
        self.deferred_heavy_packages.retain(|(eid, _)| eid != &id);
        self.disabled_ids.remove(&id);
        self.stop_background_page(&id);
        self.start_background_page(
            &id,
            if was_installed {
                StartReason::Update
            } else {
                StartReason::Install
            },
        );
        self.push_network_interest();
        self.push_watch_interest();
        self.push_ui_state();
        release_unused_heap();
        Ok(self
            .dispatcher
            .management_info(&id)
            .unwrap_or_else(|| json!({ "id": id })))
    }

    fn install_unpacked_map(&mut self, req: &Value, seed: &str) -> Result<Value, String> {
        let mut files = Files::new();
        if let Some(entries) = req.get("files").and_then(Value::as_array) {
            for entry in entries {
                let path = entry
                    .get("path")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "file entry missing `path`".to_string())?;
                let data_b64 = entry
                    .get("data")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "file entry missing `data`".to_string())?;
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(data_b64)
                    .map_err(|error| format!("invalid base64 for `{path}`: {error}"))?;
                files.insert(path, bytes);
            }
        } else if let Some(map) = req.get("files").and_then(Value::as_object) {
            for (path, val) in map {
                let data_b64 = val
                    .as_str()
                    .ok_or_else(|| format!("file entry `{path}` must be base64 string"))?;
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(data_b64)
                    .map_err(|error| format!("invalid base64 for `{path}`: {error}"))?;
                files.insert(path.as_str(), bytes);
            }
        } else {
            return Err("missing `files` for unpacked install".to_string());
        }
        let id = self.install_files_with_zendia_defaults(files, None, "", "auto", Some(seed))?;
        self.loaded_cli_ids.insert(id.clone());
        self.deferred_background_ids.retain(|eid| eid != &id);
        self.deferred_heavy_packages.retain(|(eid, _)| eid != &id);
        self.disabled_ids.remove(&id);
        self.stop_background_page(&id);
        self.start_background_page(&id, StartReason::Install);
        self.push_network_interest();
        self.push_watch_interest();
        self.push_ui_state();
        Ok(self
            .dispatcher
            .management_info(&id)
            .unwrap_or_else(|| json!({ "id": id })))
    }

    fn install_package_internal(
        &mut self,
        bytes: Vec<u8>,
        id_override: &str,
        base_url: &str,
    ) -> Result<String, String> {
        let locale = self.shared.borrow().locale.clone();
        let id = install_package_into_dispatcher(&self.dispatcher, bytes, &locale, id_override, base_url)?;
        self.icon_cache.borrow_mut().retain(|(eid, _), _| eid != &id);
        self.apply_default_unpinned_if_new(&id);
        Ok(id)
    }

    fn install_package_file_internal(
        &mut self,
        path: &Path,
        id_override: &str,
        base_url: &str,
    ) -> Result<String, String> {
        let locale = self.shared.borrow().locale.clone();
        let id = install_package_file_into_dispatcher(&self.dispatcher, path, &locale, id_override, base_url)?;
        self.icon_cache.borrow_mut().retain(|(eid, _), _| eid != &id);
        self.apply_default_unpinned_if_new(&id);
        Ok(id)
    }

    /// Lightweight metadata-only install used while `runtime_deferred` is active on empty `about:newtab`: avoids
    /// parsing multi-MB static DNR rulesets and `storage.local` blobs while keeping icons, permissions, shortcuts,
    /// toolbar pin state, and site rules 100% intact. Returns `(id, needs_heavy_reload)`.
    fn install_package_file_deferred(&mut self, path: &Path) -> Result<(String, bool), String> {
        let locale = self.shared.borrow().locale.clone();
        let bytes = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let seed: String = webext::encoding::sha256(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let pkg = Package::open(bytes).map_err(|e| e.to_string())?;
        let files = Files::from_package_file(path.to_path_buf(), &pkg).map_err(|e| e.to_string())?;
        let crx_id = pkg.crx_header().and_then(|c| c.extension_id());
        let signed_id = pkg.mozilla_signed_id();
        drop(pkg);
        let effective_override = if crx_id.is_none() {
            signed_id.as_deref().unwrap_or("")
        } else {
            ""
        };
        let mut ext = load_extension_for_locale(&files, crx_id.as_deref(), &locale).map_err(load_errors)?;
        let id = if !effective_override.is_empty() {
            effective_override.to_string()
        } else if let Some(id) = ext.id.clone() {
            id
        } else {
            webext::encoding::chrome_extension_id_from_public_key(seed.as_bytes())
        };
        let has_dnr_rulesets = !ext.manifest.declarative_net_request_rulesets.is_empty();
        let has_heavy_storage = self.shared.borrow().storage.as_ref().is_some_and(|storage| {
            storage.file_size(&id, "local") > DEFERRED_LOCAL_STORAGE_THRESHOLD_BYTES
                || storage.file_size(&id, "dnr") > 0
        });
        let needs_heavy_reload = has_dnr_rulesets || has_heavy_storage;
        if has_dnr_rulesets {
            ext.manifest.declarative_net_request_rulesets.clear();
        }
        let resolved_base_url = webext::serve::default_base_url(&id, &ext.manifest);
        self.dispatcher.install(
            &id,
            ext.manifest,
            InstallOptions {
                base_url: resolved_base_url,
                locales: ext.locales,
                files,
            },
        );
        if id == UBLOCK_ID {
            self.dispatcher.default_private_allowed(&id, true);
        }
        self.icon_cache.borrow_mut().retain(|(eid, _), _| eid != &id);
        self.apply_default_unpinned_if_new(&id);
        Ok((id, needs_heavy_reload))
    }

    fn install_directory_internal(&mut self, path: &Path, id_override: &str, base_url: &str) -> Result<String, String> {
        let canonical = std::fs::canonicalize(path)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| path.to_string_lossy().into_owned());
        let files = Files::from_dir_lazy(path).map_err(|e| format!("cannot read '{}': {e}", path.display()))?;
        self.install_files_with_zendia_defaults(files, None, id_override, base_url, Some(&canonical))
    }

    fn install_files_with_zendia_defaults(
        &mut self,
        files: Files,
        crx_id: Option<&str>,
        id_override: &str,
        base_url: &str,
        derive_id_from: Option<&str>,
    ) -> Result<String, String> {
        let locale = self.shared.borrow().locale.clone();
        let id = install_files_into_dispatcher(
            &self.dispatcher,
            files,
            crx_id,
            &locale,
            id_override,
            base_url,
            derive_id_from,
        )?;
        self.icon_cache.borrow_mut().retain(|(eid, _), _| eid != &id);
        self.apply_default_unpinned_if_new(&id);
        Ok(id)
    }

    /// Matches Zen/Zendia's `CustomizableUI` default (`AREA_ADDONS`): newly installed extensions live in the Site Data
    /// Panel's Extensions grid until the user explicitly pins them to the toolbar.
    fn apply_default_unpinned_if_new(&self, id: &str) {
        apply_default_unpinned_if_new(&self.shared, &self.dispatcher, id);
    }

    fn start_background_page(&mut self, id: &str, reason: StartReason) {
        if self.disabled_ids.contains(id) {
            return;
        }
        let Some(url) = self.dispatcher.background_url(id) else {
            if reason != StartReason::Startup {
                self.dispatcher.notify_installed(
                    id,
                    if reason == StartReason::Update {
                        "update"
                    } else {
                        "install"
                    },
                    None,
                );
            }
            return;
        };
        self.pending_start_reasons.insert(id.to_string(), reason);
        self.shared.borrow_mut().send_hub(&Frame::event(json!({
            "op": "start_background_page",
            "extensionId": id,
            "url": url,
        })));
    }

    /// Stops the background page, and with it the extension's offscreen page (the Hub closes both).
    fn stop_background_page(&mut self, id: &str) {
        self.pending_start_reasons.remove(id);
        let _ = self
            .dispatcher
            .host_event("offscreenClosed", &json!({ "extensionId": id }));
        self.shared.borrow_mut().send_hub(&Frame::event(json!({
            "op": "stop_background_page",
            "extensionId": id,
        })));
    }

    fn reload_extension(&mut self, id: &str) {
        self.wake_deferred_runtime();
        self.stop_background_page(id);
        self.start_background_page(id, StartReason::Startup);
        let base_url = self
            .dispatcher
            .info_for(id)
            .and_then(|v| v.get("baseUrl").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_default();
        self.shared.borrow_mut().send_hub(&Frame::event(json!({
            "op": "reload_extension_pages",
            "extensionId": id,
            "baseUrl": base_url,
        })));
    }

    fn set_extension_enabled(&mut self, id: &str, enabled: bool) {
        if self.dispatcher.management_info(id).is_none() {
            return;
        }
        if enabled {
            if self.disabled_ids.remove(id) {
                if self.runtime_deferred {
                    if !self.deferred_background_ids.iter().any(|eid| eid == id) {
                        self.deferred_background_ids.push(id.to_string());
                    }
                } else {
                    if let Some(pos) = self.deferred_heavy_packages.iter().position(|(eid, _)| eid == id) {
                        let (_, path) = self.deferred_heavy_packages.remove(pos);
                        if let Err(error) = self.install_package_file_internal(&path, "", "auto") {
                            eprintln!("zendia-extension-server: failed reloading enabled package `{id}`: {error}");
                        }
                    }
                    self.start_background_page(id, StartReason::Startup);
                }
            }
        } else if self.disabled_ids.insert(id.to_string()) {
            self.pending_wake_network_ids.remove(id);
            self.stop_background_page(id);
            // Tear down any live contexts/ports belonging to the disabled extension so open `runtime.connect`
            // channels cannot keep delivering messages while disabled.
            let stale_contexts: Vec<u64> = self
                .contexts
                .iter()
                .filter_map(|(&cid, entry)| (!entry.is_store && entry.extension_id == id).then_some(cid))
                .collect();
            for cid in stale_contexts {
                self.contexts.remove(&cid);
                self.dispatcher.context_destroyed(cid);
            }
        }
        self.push_network_interest();
        self.push_watch_interest();
        self.push_privacy_overrides();
        self.push_ui_state();
    }

    /// What to call an extension in a prompt: its name, or its id if it has none.
    fn extension_name(&self, id: &str) -> String {
        name_or_id(self.dispatcher.management_info(id).as_ref(), id)
    }

    fn prompt_for_permissions(&self, id: &str, request: &PermissionRequest, on_answer: PromptCallback) {
        let name = self.extension_name(id);
        let mut details = Vec::new();
        for perm in &request.permissions {
            details.push(format!("Permission: {perm}"));
        }
        for origin in &request.origins {
            details.push(format!("Access site: {origin}"));
        }
        self.shared.borrow_mut().request_prompt(
            format!("Allow additional permissions for \"{name}\"?"),
            "This extension is requesting additional access:".to_string(),
            install::plain_details(details),
            "Allow".to_string(),
            None,
            on_answer,
        );
    }

    fn remove_extension(&mut self, id: &str, confirm: bool) {
        if self.dispatcher.management_info(id).is_none() {
            return;
        }
        if !confirm {
            self.finish_uninstall(id);
            return;
        }
        let name = self.extension_name(id);
        let target_id = id.to_string();
        let shared = Rc::clone(&self.shared);
        self.shared.borrow_mut().request_prompt(
            format!("Remove \"{name}\"?"),
            "The extension and the data it stored will be removed.".to_string(),
            Vec::new(),
            "Remove".to_string(),
            None,
            Box::new(move |accepted| {
                if accepted {
                    shared.borrow_mut().queued_actions.push(QueuedAction::RemoveExtension {
                        id: target_id,
                        confirm: false,
                    });
                }
            }),
        );
    }

    fn finish_uninstall(&mut self, id: &str) -> bool {
        if self.dispatcher.management_info(id).is_none() {
            return false;
        }
        self.stop_background_page(id);
        let stale_contexts: Vec<u64> = self
            .contexts
            .iter()
            .filter_map(|(&cid, entry)| (!entry.is_store && entry.extension_id == id).then_some(cid))
            .collect();
        for cid in stale_contexts {
            self.contexts.remove(&cid);
            self.dispatcher.context_destroyed(cid);
        }
        self.dispatcher.uninstall(id);
        self.disabled_ids.remove(id);
        self.loaded_cli_ids.remove(id);
        self.deferred_background_ids.retain(|eid| eid != id);
        self.deferred_heavy_packages.retain(|(eid, _)| eid != id);
        self.pending_wake_network_ids.remove(id);
        self.icon_cache.borrow_mut().retain(|(eid, _), _| eid != id);
        if let Some(store) = self.store.as_mut() {
            // Re-sync kept list from disk in case a store install updated it in a callback.
            store.kept = store.read_index();
            store.remove_kept_package(id);
        }
        if let Some(storage) = self.shared.borrow().storage.as_ref() {
            storage.remove_all(id);
        }
        // Notify open store pages.
        {
            let mut shared = self.shared.borrow_mut();
            shared.send_hub(&Frame::event(json!({
                "op": "deliver_to_extension",
                "extensionId": store_page_key("chrome"),
                "json": cws_uninstalled_event(id).to_string(),
            })));
            for ev in ["onUninstalling", "onUninstalled"] {
                shared.send_hub(&Frame::event(json!({
                    "op": "deliver_to_extension",
                    "extensionId": store_page_key("firefox"),
                    "json": amo_event(ev, id).to_string(),
                })));
            }
        }
        self.push_network_interest();
        self.push_watch_interest();
        self.push_privacy_overrides();
        self.push_ui_state();
        release_unused_heap();
        true
    }

    fn push_network_interest(&mut self) {
        let interest = self.dispatcher.host_event("networkInterest", &json!({}));
        let mut stages: u32 = 0;
        const STAGE_NAMES: [&str; 9] = [
            "beforeRequest",
            "beforeSendHeaders",
            "sendHeaders",
            "headersReceived",
            "authRequired",
            "beforeRedirect",
            "responseStarted",
            "completed",
            "errorOccurred",
        ];
        if let Some(names) = interest.get("stages").and_then(Value::as_array) {
            for name in names.iter().filter_map(Value::as_str) {
                if let Some(idx) = STAGE_NAMES.iter().position(|s| *s == name) {
                    stages |= 1u32 << idx;
                }
            }
        }
        if interest.get("navigation").and_then(Value::as_bool).unwrap_or(false) {
            stages |= 1u32 << 16;
        }
        // If every extension is disabled, tell renderers not to report network stages.
        if self
            .dispatcher
            .installed_ids()
            .iter()
            .all(|id| self.disabled_ids.contains(id))
        {
            stages = 0;
        } else if (self.runtime_deferred || !self.pending_wake_network_ids.is_empty())
            && self.has_deferred_network_extension()
        {
            // Keep BeforeRequest armed while network-filtering extensions are deferred or waking so the very first
            // navigation from `about:newtab` always traps into `network_stage`, wakes them, and gets filtered.
            stages |= 1u32 << 0;
        }
        if stages != self.last_network_interest {
            self.last_network_interest = stages;
            self.shared.borrow_mut().send_hub(&Frame::event(json!({
                "op": "set_network_interest",
                "stages": stages,
            })));
            if stages != 0 && !self.runtime_deferred && self.pending_wake_network_ids.is_empty() {
                self.notify_startup_network_ready();
            }
        }
    }

    /// Tells the UI for how long the user must be idle for an extension to hear of it, and the Hub whether any extension
    /// hears of cookie changes, so that neither watches for nobody.
    fn push_watch_interest(&mut self) {
        let mut idle_intervals = std::collections::BTreeSet::new();
        let mut cookies = false;
        for id in self.dispatcher.installed_ids() {
            if self.disabled_ids.contains(&id) {
                continue;
            }
            idle_intervals.extend(self.dispatcher.idle_interval(&id));
            cookies |= self.dispatcher.wants_cookie_changes(&id);
        }
        let idle_intervals: Vec<u64> = idle_intervals.into_iter().collect();
        if idle_intervals != self.last_idle_intervals {
            self.shared.borrow_mut().send_ui(&Frame::event(json!({
                "op": "idle_interest",
                "intervals": idle_intervals,
            })));
            self.last_idle_intervals = idle_intervals;
        }
        if cookies != self.last_cookie_interest {
            self.last_cookie_interest = cookies;
            self.shared.borrow_mut().send_hub(&Frame::event(json!({
                "op": "set_cookie_interest",
                "enabled": cookies,
            })));
        }
    }

    fn push_ui_state(&mut self) {
        let snapshot = self.build_ui_snapshot(self.active_tab_id);
        self.shared.borrow_mut().send_ui(&Frame::event(json!({
            "op": "ui_state",
            "snapshot": snapshot,
        })));
    }

    fn build_ui_snapshot(&self, tab_id: Option<i64>) -> Value {
        let mut args = json!({});
        if let Some(t) = tab_id {
            args["tabId"] = json!(t);
        }
        let ui_list = self.dispatcher.host_event("uiState", &args);
        let mut extensions = Vec::new();

        if let Some(items) = ui_list.as_array() {
            for item in items {
                let Some(ext_id) = item.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let mgmt = self.dispatcher.management_info(ext_id).unwrap_or(Value::Null);
                let enabled =
                    !self.disabled_ids.contains(ext_id) && mgmt.get("enabled").and_then(Value::as_bool).unwrap_or(true);
                let description = mgmt
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let mut permissions: Vec<String> = mgmt
                    .get("permissions")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                    .unwrap_or_default();
                if let Some(hosts) = mgmt.get("hostPermissions").and_then(Value::as_array) {
                    for h in hosts.iter().filter_map(Value::as_str) {
                        permissions.push(h.to_string());
                    }
                }

                let icon_data = self.resolve_icon_data(ext_id, item, 32);

                let mut enriched = item.clone();
                if let Some(obj) = enriched.as_object_mut() {
                    obj.insert("enabled".to_string(), json!(enabled));
                    obj.insert("description".to_string(), json!(description));
                    obj.insert("permissions".to_string(), json!(permissions));
                    // Which store it came from, for the site panel's "Report Extension".
                    let store = self
                        .store
                        .as_ref()
                        .and_then(|store| store.kept.iter().find(|kept| kept.id == ext_id))
                        .map(|kept| kept.store.clone());
                    obj.insert("store".to_string(), json!(store));
                    if let Some(icon) = icon_data {
                        obj.insert("iconData".to_string(), icon);
                    }
                }
                extensions.push(enriched);
            }
        }

        let commands = self.dispatcher.host_event("commands", &json!({}));
        json!({
            "extensions": extensions,
            "commands": commands,
        })
    }

    /// Resolves the best icon for `ext_id` (checking `action.icon` first, then manifest `icons`) into an inline
    /// base64-encoded image or RGBA pixel payload so the UI renders real extension icons with zero extra IPCs.
    fn resolve_icon_data(&self, ext_id: &str, ui_item: &Value, desired_px: i64) -> Option<Value> {
        if let Some(action_icon) = ui_item.get("action").and_then(|a| a.get("icon"))
            && let Some(resolved) = self.encode_core_icon(ext_id, action_icon, desired_px)
        {
            return Some(resolved);
        }
        let manifest_icons = ui_item.get("icons")?;
        let wrapped = json!({ "kind": "paths", "paths": manifest_icons });
        self.encode_core_icon(ext_id, &wrapped, desired_px)
    }

    fn encode_core_icon(&self, ext_id: &str, icon: &Value, desired_px: i64) -> Option<Value> {
        let obj = icon.as_object()?;
        let kind = obj.get("kind").and_then(Value::as_str)?;
        fn pick_best(list: &[Value], desired_px: i64) -> Option<&Value> {
            let mut best: Option<(&Value, i64)> = None;
            for entry in list {
                let sz = entry.get("size").and_then(Value::as_i64).unwrap_or(0);
                let better = match best {
                    None => true,
                    Some((_, best_sz)) => {
                        (sz >= desired_px && (best_sz < desired_px || sz < best_sz))
                            || (sz < desired_px && best_sz < desired_px && sz > best_sz)
                    }
                };
                if better {
                    best = Some((entry, sz));
                }
            }
            best.map(|(v, _)| v)
        }

        if kind == "paths" {
            let paths = obj.get("paths").and_then(Value::as_array)?;
            let chosen = pick_best(paths, desired_px)?;
            let path = chosen.get("path").and_then(Value::as_str)?;
            let cache_key = (ext_id.to_string(), path.to_string());
            if let Some(cached) = self.icon_cache.borrow().get(&cache_key) {
                return Some(cached.clone());
            }
            let bytes = self
                .dispatcher
                .with_extension(ext_id, |e| e.files.read_bytes(path).map(|b| b.into_owned()))
                .flatten()?;
            let mime = mime_for_icon_path(path, &bytes);
            let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
            let payload = json!({
                "kind": "encoded",
                "mime": mime,
                "data": encoded,
            });
            self.icon_cache.borrow_mut().insert(cache_key, payload.clone());
            return Some(payload);
        }

        if kind == "pixels" {
            let images = obj.get("images").and_then(Value::as_array)?;
            let chosen = pick_best(images, desired_px)?;
            let width = chosen.get("width").and_then(Value::as_u64)?;
            let height = chosen.get("height").and_then(Value::as_u64)?;
            let rgba = chosen.get("rgba").and_then(Value::as_str)?;
            return Some(json!({
                "kind": "rgba",
                "width": width,
                "height": height,
                "data": rgba,
            }));
        }

        None
    }
}

/// The document a Hub request is about, for what runs in it.
fn document_of(req: &Value) -> Target<'_> {
    let text = |key: &str| req.get(key).and_then(Value::as_str).filter(|s| !s.is_empty());
    let is_top_frame = req.get("isTopFrame").and_then(Value::as_bool).unwrap_or(true);
    Target {
        page_url: text("pageUrl"),
        tab_id: req.get("tabId").and_then(Value::as_i64),
        ..Target::new(text("url").unwrap_or(""), is_top_frame, text("fallbackUrl"))
    }
}

fn mime_for_icon_path(path: &str, bytes: &[u8]) -> &'static str {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".svg") || bytes.starts_with(b"<svg") || bytes.starts_with(b"<?xml") {
        "image/svg+xml"
    } else if lower.ends_with(".png") || bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        "image/png"
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else {
        "application/octet-stream"
    }
}

fn find_active_tab_id(browser_state: &Value) -> Option<i64> {
    let last_win = browser_state.get("lastFocusedWindowId").and_then(Value::as_i64);
    let windows = browser_state.get("windows").and_then(Value::as_array)?;
    let pick_in = |win: &Value| -> Option<i64> {
        win.get("tabs")?
            .as_array()?
            .iter()
            .find(|t| t.get("active").and_then(Value::as_bool).unwrap_or(false))
            .and_then(|t| t.get("id").and_then(Value::as_i64))
    };
    if let Some(wid) = last_win
        && let Some(win) = windows
            .iter()
            .find(|w| w.get("id").and_then(Value::as_i64) == Some(wid))
        && let Some(tab) = pick_in(win)
    {
        return Some(tab);
    }
    windows.iter().find_map(pick_in)
}

fn collect_private_tab_ids(browser_state: &Value) -> HashSet<i64> {
    let mut out = HashSet::new();
    let Some(windows) = browser_state.get("windows").and_then(Value::as_array) else {
        return out;
    };
    for win in windows {
        let win_private = win.get("incognito").and_then(Value::as_bool).unwrap_or(false);
        let Some(tabs) = win.get("tabs").and_then(Value::as_array) else {
            continue;
        };
        for tab in tabs {
            let tab_private = tab.get("incognito").and_then(Value::as_bool).unwrap_or(win_private);
            if tab_private && let Some(id) = tab.get("id").and_then(Value::as_i64) {
                out.insert(id);
            }
        }
    }
    out
}

// ---- Store installs -------------------------------------------------------------------------------------------------
//
// Each download can be started again from the install card's Retry. Callbacks never hold a borrow of the shared state
// while they call into the dispatcher, which may call back.

/// Matches Zen/Zendia's `CustomizableUI` default (`AREA_ADDONS`): newly installed extensions live in the Site Data
/// Panel's Extensions grid until the user explicitly pins them to the toolbar.
fn apply_default_unpinned_if_new(shared: &Rc<RefCell<SharedState>>, dispatcher: &Dispatcher, id: &str) {
    let has_saved_pinned = shared
        .borrow()
        .storage
        .as_ref()
        .and_then(|s| s.read(id, "ui"))
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|v| v.get("pinned").and_then(Value::as_bool))
        .is_some();
    if !has_saved_pinned {
        let _ = dispatcher.host_event("setActionPinned", &json!({ "extensionId": id, "pinned": false }));
    }
}

/// Starts a newly installed (or reinstalled) extension's background page and tells it why it runs.
fn activate_installed(
    shared: &Rc<RefCell<SharedState>>,
    dispatcher: &Dispatcher,
    installed_id: &str,
    was_installed: bool,
) {
    apply_default_unpinned_if_new(shared, dispatcher, installed_id);
    let _ = dispatcher.host_event("offscreenClosed", &json!({ "extensionId": installed_id }));
    if let Some(bg_url) = dispatcher.background_url(installed_id) {
        let mut s = shared.borrow_mut();
        s.send_hub(&Frame::event(json!({
            "op": "stop_background_page",
            "extensionId": installed_id,
        })));
        s.send_hub(&Frame::event(json!({
            "op": "start_background_page",
            "extensionId": installed_id,
            "url": bg_url,
        })));
    }
    dispatcher.notify_installed(installed_id, if was_installed { "update" } else { "install" }, None);
    let mut s = shared.borrow_mut();
    s.ui_dirty = true;
    s.network_interest_dirty = true;
}

fn keep_package(packages_dir: &Path, installed_id: &str, store: &str, bytes: &[u8]) -> Option<PathBuf> {
    let mut kept = StoreState::new(packages_dir.to_path_buf());
    kept.kept = kept.read_index();
    kept.save_kept_package_path(installed_id, store, bytes).ok()
}

/// A readable name for the card while an addons.mozilla.org package downloads, from its file name
/// (`.../dark_reader-4.9.1.xpi` gives "dark reader").
fn amo_name_from_url(url: &str) -> String {
    let file = url
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .rsplit('/')
        .next()
        .unwrap_or("");
    let stem = file.strip_suffix(".xpi").unwrap_or(file);
    let stem = match stem.rsplit_once('-') {
        Some((name, version)) if version.starts_with(|c: char| c.is_ascii_digit()) => name,
        _ => stem,
    };
    stem.replace(['_', '+'], " ").trim().to_string()
}

#[derive(Clone)]
struct CwsDownload {
    shared: Rc<RefCell<SharedState>>,
    dispatcher: Dispatcher,
    install_id: u64,
    extension_id: String,
    approved_manifest: String,
    url: String,
    context_id: u64,
    request_id: u64,
    packages_dir: PathBuf,
}

impl CwsDownload {
    fn start(self) {
        let shared = Rc::clone(&self.shared);
        let install_id = self.install_id;
        if shared.borrow().hub_writer.is_none() {
            shared.borrow_mut().install_failed(
                install_id,
                "The browser's network service is not connected.".to_string(),
                Some(Box::new(move || self.start())),
            );
            return;
        }
        shared.borrow_mut().install_stage(install_id, Stage::Downloading);
        let url = self.url.clone();
        shared
            .borrow_mut()
            .request_hub_download(url, Box::new(move |result| self.finish(result)));
    }

    fn finish(self, result: Result<Vec<u8>, String>) {
        let shared = Rc::clone(&self.shared);
        let install_id = self.install_id;
        if !shared.borrow().install_is_live(install_id) {
            return;
        }
        let bytes = match result {
            Ok(bytes) => bytes,
            Err(error) => {
                let retry = self.clone();
                shared.borrow_mut().install_failed(
                    install_id,
                    format!("Couldn't download it. {error}."),
                    Some(Box::new(move || retry.start())),
                );
                return;
            }
        };

        shared.borrow_mut().install_stage(install_id, Stage::Checking);
        let expectation = StoreExpectation {
            id: Some(&self.extension_id),
            hash: None,
            approved_manifest: Some(&self.approved_manifest),
        };
        if let Err(error) = check_store_package(&bytes, &expectation) {
            let retry = self.clone();
            shared.borrow_mut().install_failed(
                install_id,
                format!("The download didn't pass the browser's check: {error}"),
                Some(Box::new(move || retry.start())),
            );
            return;
        }

        shared.borrow_mut().install_stage(install_id, Stage::Installing);
        let was_installed = self.dispatcher.management_info(&self.extension_id).is_some();
        let locale = shared.borrow().locale.clone();
        match install_store_package_into_dispatcher(&self.dispatcher, &self.packages_dir, "chrome", bytes, &locale) {
            Ok(installed_id) => {
                activate_installed(&shared, &self.dispatcher, &installed_id, was_installed);
                release_unused_heap();
                let info = self.dispatcher.management_info(&installed_id);
                let mut s = shared.borrow_mut();
                if let Some(info) = info {
                    s.send_hub(&Frame::event(json!({
                        "op": "deliver_to_extension",
                        "extensionId": store_page_key("chrome"),
                        "json": cws_installed_event(&info).to_string(),
                    })));
                }
                s.send_api_reply_to_page(self.context_id, self.request_id, true, "");
                s.install_done(install_id, &installed_id, was_installed);
                s.queued_actions.push(QueuedAction::EndCwsInstall(self.extension_id));
            }
            Err(error) => {
                let mut s = shared.borrow_mut();
                s.send_api_reply_to_page(self.context_id, self.request_id, false, &error);
                s.queued_actions.push(QueuedAction::EndCwsInstall(self.extension_id));
                s.install_failed_final(install_id, format!("It couldn't be installed: {error}"));
            }
        }
    }
}

#[derive(Clone)]
struct AmoDownload {
    shared: Rc<RefCell<SharedState>>,
    dispatcher: Dispatcher,
    install_id: u64,
    page_install_id: i64,
    url: String,
    hash: String,
    context_id: u64,
    request_id: u64,
    packages_dir: PathBuf,
}

impl AmoDownload {
    fn start(self) {
        let shared = Rc::clone(&self.shared);
        let install_id = self.install_id;
        if shared.borrow().hub_writer.is_none() {
            shared.borrow_mut().install_failed(
                install_id,
                "The browser's network service is not connected.".to_string(),
                Some(Box::new(move || self.start())),
            );
            return;
        }
        {
            let mut s = shared.borrow_mut();
            s.install_stage(install_id, Stage::Downloading);
            s.send_to_page_context(
                self.context_id,
                &amo_install_progress(
                    self.page_install_id,
                    "onDownloadStarted",
                    "STATE_DOWNLOADING",
                    None,
                    None,
                ),
            );
        }
        let url = self.url.clone();
        shared
            .borrow_mut()
            .request_hub_download(url, Box::new(move |result| self.finish(result)));
    }

    fn finish(self, result: Result<Vec<u8>, String>) {
        let shared = Rc::clone(&self.shared);
        let install_id = self.install_id;
        if !shared.borrow().install_is_live(install_id) {
            return;
        }
        let bytes = match result {
            Ok(bytes) => bytes,
            Err(error) => {
                let retry = self.clone();
                shared.borrow_mut().install_failed(
                    install_id,
                    format!("Couldn't download it. {error}."),
                    Some(Box::new(move || retry.start())),
                );
                return;
            }
        };

        let size = bytes.len();
        shared.borrow_mut().install_stage(install_id, Stage::Checking);
        let expectation = StoreExpectation {
            id: None,
            hash: (!self.hash.is_empty()).then_some(self.hash.as_str()),
            approved_manifest: None,
        };
        let summary = match check_store_package(&bytes, &expectation) {
            Ok(summary) => summary,
            Err(error) => {
                let retry = self.clone();
                shared.borrow_mut().install_failed(
                    install_id,
                    format!("The download didn't pass the browser's check: {error}"),
                    Some(Box::new(move || retry.start())),
                );
                return;
            }
        };
        if let Err(error) = crate::xpi_verify::verify_mozilla_xpi(&bytes, Some(&summary.id)) {
            let retry = self.clone();
            shared.borrow_mut().install_failed(
                install_id,
                format!("The download's signature could not be verified: {error}"),
                Some(Box::new(move || retry.start())),
            );
            return;
        }

        let is_update = self.dispatcher.management_info(&summary.id).is_some();
        {
            let mut s = shared.borrow_mut();
            s.install_rename(install_id, &summary.id, &summary.name);
            s.install_stage(install_id, Stage::AwaitingApproval);
            s.send_to_page_context(
                self.context_id,
                &amo_install_progress(
                    self.page_install_id,
                    "onDownloadEnded",
                    "STATE_DOWNLOADED",
                    None,
                    Some(size),
                ),
            );
        }

        let flow = self.clone();
        shared.borrow_mut().request_install_prompt(
            &summary,
            store_display_name("firefox"),
            is_update,
            Box::new(move |accepted| flow.answered(accepted, bytes, is_update)),
        );
    }

    fn answered(self, accepted: bool, bytes: Vec<u8>, is_update: bool) {
        let shared = Rc::clone(&self.shared);
        let install_id = self.install_id;
        let size = bytes.len();
        if !accepted {
            let mut s = shared.borrow_mut();
            s.send_to_page_context(
                self.context_id,
                &amo_install_progress(
                    self.page_install_id,
                    "onInstallCancelled",
                    "STATE_CANCELLED",
                    None,
                    None,
                ),
            );
            s.send_api_reply_to_page(self.context_id, self.request_id, false, "User cancelled install");
            s.install_forget(install_id);
            return;
        }

        {
            let mut s = shared.borrow_mut();
            s.install_stage(install_id, Stage::Installing);
            s.send_to_page_context(
                self.context_id,
                &amo_install_progress(
                    self.page_install_id,
                    "onInstallStarted",
                    "STATE_INSTALLING",
                    None,
                    Some(size),
                ),
            );
        }
        let locale = shared.borrow().locale.clone();
        match install_store_package_into_dispatcher(&self.dispatcher, &self.packages_dir, "firefox", bytes, &locale) {
            Ok(installed_id) => {
                activate_installed(&shared, &self.dispatcher, &installed_id, is_update);
                release_unused_heap();
                let mut s = shared.borrow_mut();
                s.send_to_page_context(
                    self.context_id,
                    &amo_install_progress(
                        self.page_install_id,
                        "onInstallEnded",
                        "STATE_INSTALLED",
                        None,
                        Some(size),
                    ),
                );
                for event in ["onInstalling", "onInstalled"] {
                    s.send_hub(&Frame::event(json!({
                        "op": "deliver_to_extension",
                        "extensionId": store_page_key("firefox"),
                        "json": amo_event(event, &installed_id).to_string(),
                    })));
                }
                s.send_api_reply_to_page(self.context_id, self.request_id, true, "true");
                s.install_done(install_id, &installed_id, is_update);
            }
            Err(error) => {
                let mut s = shared.borrow_mut();
                s.send_to_page_context(
                    self.context_id,
                    &amo_install_progress(
                        self.page_install_id,
                        "onInstallFailed",
                        "STATE_INSTALL_FAILED",
                        Some("ERROR_CORRUPT_FILE"),
                        None,
                    ),
                );
                s.send_api_reply_to_page(self.context_id, self.request_id, false, &error);
                s.install_failed_final(install_id, format!("It couldn't be installed: {error}"));
            }
        }
    }
}

fn parse_json_array(json_text: &str) -> Vec<Value> {
    match serde_json::from_str::<Value>(json_text) {
        Ok(Value::Array(items)) => items,
        _ => Vec::new(),
    }
}

/// Returns unused allocator arenas back to the OS after large startup/install parsing spikes.
fn release_unused_heap() {
    zendia_service::release_unused_heap();
}

fn load_errors(diagnostics: Vec<Diagnostic>) -> String {
    diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| format!("{}: {}", d.field, d.message))
        .collect::<Vec<_>>()
        .join("; ")
}

/// What the prompt says about a package file from this computer. Unlike a store's package it may carry no id: it then
/// gets the one that [`install_package_and_keep`] derives from its contents.
fn summarize_package(bytes: &[u8], locale: &str) -> Result<PackageSummary, String> {
    let pkg = Package::open(bytes.to_vec()).map_err(|e| e.to_string())?;
    let files = Files::from_package(&pkg).map_err(|e| e.to_string())?;
    let crx_id = pkg.crx_header().and_then(|c| c.extension_id());
    let signed_id = pkg.mozilla_signed_id().filter(|_| crx_id.is_none());
    let ext = load_extension_for_locale(&files, crx_id.as_deref(), locale).map_err(load_errors)?;
    let id = signed_id.or(ext.id).unwrap_or_else(|| {
        let seed: String = webext::encoding::sha256(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        webext::encoding::chrome_extension_id_from_public_key(seed.as_bytes())
    });
    Ok(PackageSummary {
        id,
        name: ext.display_name,
        warnings: permission_warnings(&ext.manifest),
        version: ext.manifest.version,
    })
}

fn install_package_file_into_dispatcher(
    dispatcher: &Dispatcher,
    path: &Path,
    locale: &str,
    id_override: &str,
    base_url: &str,
) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let seed: String = webext::encoding::sha256(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let pkg = Package::open(bytes).map_err(|e| e.to_string())?;
    let files = Files::from_package_file(path.to_path_buf(), &pkg).map_err(|e| e.to_string())?;
    let crx_id = pkg.crx_header().and_then(|c| c.extension_id());
    let signed_id = pkg.mozilla_signed_id();
    drop(pkg);
    let effective_override = if id_override.is_empty() && crx_id.is_none() {
        signed_id.as_deref().unwrap_or("")
    } else {
        id_override
    };
    install_files_into_dispatcher(
        dispatcher,
        files,
        crx_id.as_deref(),
        locale,
        effective_override,
        base_url,
        Some(&seed),
    )
}

fn install_package_and_keep(
    dispatcher: &Dispatcher,
    bytes: Vec<u8>,
    locale: &str,
    id_override: &str,
    base_url: &str,
    from_file: bool,
    store: &mut StoreState,
) -> Result<String, String> {
    let seed: String = webext::encoding::sha256(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let raw_for_save = bytes.clone();
    let pkg = Package::open(bytes).map_err(|e| e.to_string())?;
    let crx_id = pkg.crx_header().and_then(|c| c.extension_id());
    let signed_id = pkg.mozilla_signed_id();
    let effective_override = if id_override.is_empty() && crx_id.is_none() {
        signed_id.as_deref().unwrap_or("")
    } else {
        id_override
    };
    let manifest_text = pkg
        .read_text("manifest.json")
        .ok_or_else(|| "manifest.json: the package has no manifest.json".to_string())?;
    let parsed_manifest = webext::manifest::parse_manifest(&manifest_text);
    let manifest = parsed_manifest
        .manifest
        .ok_or_else(|| "manifest.json: invalid manifest".to_string())?;
    let preview_id = if !effective_override.is_empty() {
        effective_override.to_string()
    } else if !manifest.key.is_empty()
        && let Some(der) = webext::encoding::base64_decode(&manifest.key)
    {
        webext::encoding::chrome_extension_id_from_public_key(&der)
    } else if let Some(crx) = &crx_id {
        crx.clone()
    } else if !manifest.gecko_id.is_empty() {
        manifest.gecko_id.clone()
    } else {
        webext::encoding::chrome_extension_id_from_public_key(seed.as_bytes())
    };
    let resolved_base = if base_url.is_empty() || base_url == "auto" {
        webext::serve::default_base_url(&preview_id, &manifest)
    } else {
        base_url.to_string()
    };
    // NB: Nothing in a `.crx` proves that it came from the Chrome Web Store.
    let store_kind = if from_file && crate::xpi_verify::verify_mozilla_xpi(&raw_for_save, None).is_err() {
        "file"
    } else if resolved_base.starts_with("moz-extension://") {
        "firefox"
    } else {
        "chrome"
    };
    let files = if let Ok(saved_path) = store.save_kept_package_path(&preview_id, store_kind, &raw_for_save) {
        Files::from_package_file(saved_path, &pkg).map_err(|e| e.to_string())?
    } else {
        Files::from_package(&pkg).map_err(|e| e.to_string())?
    };
    drop(pkg);
    drop(raw_for_save);
    install_files_into_dispatcher(
        dispatcher,
        files,
        crx_id.as_deref(),
        locale,
        effective_override,
        base_url,
        Some(&seed),
    )
}

fn install_store_package_into_dispatcher(
    dispatcher: &Dispatcher,
    packages_dir: &Path,
    store_kind: &str,
    bytes: Vec<u8>,
    locale: &str,
) -> Result<String, String> {
    let seed: String = webext::encoding::sha256(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let raw_for_save = bytes.clone();
    let pkg = Package::open(bytes).map_err(|e| e.to_string())?;
    let crx_id = pkg.crx_header().and_then(|c| c.extension_id());
    let signed_id = pkg.mozilla_signed_id();
    let effective_override = if crx_id.is_none() {
        signed_id.as_deref().unwrap_or("")
    } else {
        ""
    };
    let manifest_text = pkg
        .read_text("manifest.json")
        .ok_or_else(|| "manifest.json: the package has no manifest.json".to_string())?;
    let parsed_manifest = webext::manifest::parse_manifest(&manifest_text);
    let manifest = parsed_manifest
        .manifest
        .ok_or_else(|| "manifest.json: invalid manifest".to_string())?;
    let preview_id = if !effective_override.is_empty() {
        effective_override.to_string()
    } else if !manifest.key.is_empty()
        && let Some(der) = webext::encoding::base64_decode(&manifest.key)
    {
        webext::encoding::chrome_extension_id_from_public_key(&der)
    } else if let Some(crx) = &crx_id {
        crx.clone()
    } else if !manifest.gecko_id.is_empty() {
        manifest.gecko_id.clone()
    } else {
        webext::encoding::chrome_extension_id_from_public_key(seed.as_bytes())
    };
    let files = if let Some(saved_path) = keep_package(packages_dir, &preview_id, store_kind, &raw_for_save) {
        Files::from_package_file(saved_path, &pkg).map_err(|e| e.to_string())?
    } else {
        Files::from_package(&pkg).map_err(|e| e.to_string())?
    };
    drop(pkg);
    drop(raw_for_save);
    install_files_into_dispatcher(
        dispatcher,
        files,
        crx_id.as_deref(),
        locale,
        effective_override,
        "auto",
        Some(&seed),
    )
}

fn install_package_into_dispatcher(
    dispatcher: &Dispatcher,
    bytes: Vec<u8>,
    locale: &str,
    id_override: &str,
    base_url: &str,
) -> Result<String, String> {
    let seed: String = webext::encoding::sha256(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let pkg = Package::open(bytes).map_err(|e| e.to_string())?;
    let files = Files::from_package(&pkg).map_err(|e| e.to_string())?;
    let crx_id = pkg.crx_header().and_then(|c| c.extension_id());
    let signed_id = pkg.mozilla_signed_id();
    let effective_override = if id_override.is_empty() && crx_id.is_none() {
        signed_id.as_deref().unwrap_or("")
    } else {
        id_override
    };
    install_files_into_dispatcher(
        dispatcher,
        files,
        crx_id.as_deref(),
        locale,
        effective_override,
        base_url,
        Some(&seed),
    )
}

fn install_files_into_dispatcher(
    dispatcher: &Dispatcher,
    files: Files,
    crx_id: Option<&str>,
    locale: &str,
    id_override: &str,
    base_url: &str,
    derive_id_from: Option<&str>,
) -> Result<String, String> {
    let ext = load_extension_for_locale(&files, crx_id, locale).map_err(load_errors)?;
    let id = if !id_override.is_empty() {
        id_override.to_string()
    } else if let Some(id) = ext.id.clone() {
        id
    } else if let Some(seed) = derive_id_from {
        webext::encoding::chrome_extension_id_from_public_key(seed.as_bytes())
    } else {
        return Err("the package declares no extension ID".to_string());
    };
    let resolved_base_url = if base_url.is_empty() || base_url == "auto" {
        webext::serve::default_base_url(&id, &ext.manifest)
    } else {
        base_url.to_string()
    };
    dispatcher.install(
        &id,
        ext.manifest,
        InstallOptions {
            base_url: resolved_base_url,
            locales: ext.locales,
            files,
        },
    );
    // Firefox runs no extension in private windows until the user allows it. The old Zendia allowed uBlock, which
    // Zendia installs itself, so it blocks there from the start.
    if id == UBLOCK_ID {
        dispatcher.default_private_allowed(&id, true);
    }
    Ok(id)
}

/// uBlock Origin, which the Shield installs (`zendia_browser_core::ublock::UBLOCK_ID`).
const UBLOCK_ID: &str = "uBlock0@raymondhill.net";

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Runs the `ExtensionServer` main loop until the UI connection closes.
pub fn run(mut ui_stream: IpcStream, hub_stream: Option<IpcStream>) -> io::Result<()> {
    // Bootstrap `hello` + `init` while single-threaded so Landlock and seccomp lock down the entire process
    // BEFORE `ext-ui-reader` or `ext-hub-reader` threads are spawned.
    let mut early_ui_frames: Vec<Frame> = Vec::new();
    let init_frame = loop {
        let Some(frame) = read_frame(&mut ui_stream)? else {
            return Ok(());
        };
        let op = frame.op().unwrap_or("");
        match op {
            "hello" => {
                let reply = Frame::response_ok(
                    frame.id,
                    json!({
                        "service": SERVICE_NAME,
                        "protocolVersion": PROTOCOL_VERSION,
                    }),
                );
                let _ = write_frame(&mut ui_stream, &reply);
            }
            "init" => {
                let data_dir = frame
                    .json
                    .get("dataDir")
                    .and_then(Value::as_str)
                    .map(PathBuf::from)
                    .unwrap_or_else(|| std::env::temp_dir().join("zendia-extensions"));
                let load_paths: Vec<PathBuf> = frame
                    .json
                    .get("loadExtensions")
                    .and_then(Value::as_array)
                    .map(|list| {
                        list.iter()
                            .filter_map(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(PathBuf::from)
                            .collect()
                    })
                    .unwrap_or_default();
                let _ = std::fs::create_dir_all(&data_dir);
                let _ = std::fs::create_dir_all(data_dir.join("Extensions"));
                let _ = std::fs::create_dir_all(data_dir.join("ExtensionPackages"));

                let profile = SandboxProfile::ExtensionServer {
                    data_dir,
                    read_only_paths: load_paths,
                };
                match enter_sandbox(&profile) {
                    Ok(SandboxOutcome::Enforced | SandboxOutcome::Disabled) => {}
                    Ok(SandboxOutcome::Degraded { reason }) => {
                        eprintln!("zendia-extension-server: sandbox degraded: {reason}");
                    }
                    Err(error) => {
                        let msg = format!("sandbox error: {error}");
                        eprintln!("zendia-extension-server: {msg}");
                        if frame.kind == FrameKind::Request {
                            let _ = write_frame(&mut ui_stream, &Frame::response_err(frame.id, &msg));
                        }
                        return Err(io::Error::other(msg));
                    }
                }
                break frame;
            }
            _ => {
                early_ui_frames.push(frame);
            }
        }
    };

    let mut ui_reader = ui_stream.try_clone()?;
    let (tx, rx) = mpsc::channel::<Inbox>();

    let ui_tx = tx.clone();
    std::thread::Builder::new()
        .name("ext-ui-reader".to_string())
        .spawn(move || {
            while let Ok(Some(frame)) = read_frame(&mut ui_reader) {
                if ui_tx.send(Inbox::Ui(frame)).is_err() {
                    break;
                }
            }
            let _ = ui_tx.send(Inbox::UiDisconnected);
        })?;

    let hub_writer = if let Some(stream) = hub_stream {
        let mut hub_reader = stream.try_clone()?;
        let hub_tx = tx.clone();
        std::thread::Builder::new()
            .name("ext-hub-reader".to_string())
            .spawn(move || {
                while let Ok(Some(frame)) = read_frame(&mut hub_reader) {
                    if hub_tx.send(Inbox::Hub(frame)).is_err() {
                        break;
                    }
                }
                let _ = hub_tx.send(Inbox::HubDisconnected);
            })?;
        Some(stream)
    } else {
        None
    };

    let mut state = ServerState::new(ui_stream, hub_writer);
    state.sandbox_entered = true;
    state.handle_ui_frame(init_frame);
    state.flush_side_effects();
    for frame in early_ui_frames {
        state.handle_ui_frame(frame);
        state.flush_side_effects();
    }

    loop {
        let alarm_wait = state
            .shared
            .borrow()
            .next_alarm_at_ms
            .map(|at| Duration::from_millis((at - now_ms()).max(0) as u64));
        let storage_wait = state
            .shared
            .borrow()
            .storage
            .as_ref()
            .and_then(ExtensionStorage::next_flush_delay);
        let now_instant = Instant::now();
        let wake_net_wait = state
            .wake_network_deadline
            .map(|at| at.saturating_duration_since(now_instant));
        let deferred_ui_wait = state
            .deferred_ui_actions
            .iter()
            .map(|a| a.deadline.saturating_duration_since(now_instant))
            .min();
        let idle_trim_wait = state
            .next_idle_trim_at
            .map(|at| at.saturating_duration_since(now_instant));
        let wait_duration = [
            alarm_wait,
            storage_wait,
            wake_net_wait,
            deferred_ui_wait,
            idle_trim_wait,
        ]
        .into_iter()
        .flatten()
        .min();

        let msg = match wait_duration {
            Some(dur) => match rx.recv_timeout(dur) {
                Ok(m) => Some(m),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            },
            None => match rx.recv() {
                Ok(m) => Some(m),
                Err(_) => break,
            },
        };

        if let Some(msg) = msg {
            match msg {
                Inbox::Ui(frame) => state.handle_ui_frame(frame),
                Inbox::UiDisconnected => break,
                Inbox::Hub(frame) => state.handle_hub_frame(frame),
                Inbox::HubDisconnected => {
                    let (hub_calls, downloads): (Vec<Reply>, Vec<DownloadCallback>) = {
                        let mut shared = state.shared.borrow_mut();
                        shared.hub_writer = None;
                        (
                            shared.pending_hub_calls.drain().map(|(_, r)| r).collect(),
                            shared.pending_downloads.drain().map(|(_, cb)| cb).collect(),
                        )
                    };
                    state.pending_start_reasons.clear();
                    state.finish_wake_network_wait();
                    state.flush_deferred_ui_actions(None);
                    for reply in hub_calls {
                        reply(Err(ApiError::new(ErrorKind::Runtime, "Browser engine disconnected.")));
                    }
                    for cb in downloads {
                        cb(Err("Browser engine disconnected.".to_string()));
                    }
                }
            }
        }

        // Fire due alarms if any.
        let due = state.shared.borrow().next_alarm_at_ms.is_some_and(|at| now_ms() >= at);
        if due {
            state.shared.borrow_mut().next_alarm_at_ms = None;
            state.dispatcher.tick();
        }

        if let Some(storage) = state.shared.borrow().storage.as_ref() {
            storage.flush_due();
        }

        let now_instant = Instant::now();
        if state.wake_network_deadline.is_some_and(|at| now_instant >= at) {
            state.finish_wake_network_wait();
        }
        if !state.deferred_ui_actions.is_empty() && state.deferred_ui_actions.iter().any(|a| now_instant >= a.deadline)
        {
            state.flush_deferred_ui_actions(None);
        }
        if state.next_idle_trim_at.is_some_and(|at| now_instant >= at) {
            state.next_idle_trim_at = None;
            zendia_service::release_cold_program_pages();
        }

        state.flush_side_effects();
    }

    if let Some(storage) = state.shared.borrow().storage.as_ref() {
        storage.flush_all();
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_server_handshake_and_fixture_install_work() {
        let (ui_client, ui_server) = zendia_service::ipc_pair().unwrap();
        let (hub_client, hub_server) = zendia_service::ipc_pair().unwrap();

        let thread = std::thread::spawn(move || {
            run(ui_server, Some(hub_server)).unwrap();
        });

        let mut ui = ui_client;
        let mut hub = hub_client;

        // 1. Protocol version handshake.
        write_frame(
            &mut ui,
            &Frame::request(
                1,
                json!({ "op": "hello", "expectedService": SERVICE_NAME, "protocolVersion": PROTOCOL_VERSION }),
            ),
        )
        .unwrap();
        let hello = read_frame(&mut ui).unwrap().unwrap();
        assert_eq!(hello.id, 1);
        assert_eq!(hello.json["data"]["protocolVersion"], PROTOCOL_VERSION);

        // 2. Init with a temp data dir (sandbox disabled so test can clean up easily).
        let tmp = std::env::temp_dir().join(format!("zendia-extsrv-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../cgx-webext/Tests/Fixtures/storage-popup");
        let load_list = if fixture.is_dir() {
            vec![fixture.to_string_lossy().into_owned()]
        } else {
            Vec::new()
        };

        // SAFETY: test runs single-threaded for this env flag before server init reads it.
        unsafe { std::env::set_var("ZENDIA_DISABLE_SANDBOX", "1") };
        write_frame(
            &mut ui,
            &Frame::request(
                2,
                json!({
                    "op": "init",
                    "dataDir": tmp.to_string_lossy(),
                    "locale": "en-US",
                    "loadExtensions": load_list,
                    "autoAcceptPrompts": true,
                }),
            ),
        )
        .unwrap();

        // Expect ui_state event and init response.
        let mut saw_init_reply = false;
        let mut ui_snapshot = None;
        for _ in 0..4 {
            let f = read_frame(&mut ui).unwrap().unwrap();
            if f.kind == FrameKind::Response && f.id == 2 {
                saw_init_reply = true;
            } else if f.op() == Some("ui_state") {
                ui_snapshot = Some(f.json["snapshot"].clone());
            }
            if saw_init_reply && ui_snapshot.is_some() {
                break;
            }
        }
        assert!(saw_init_reply);
        if fixture.is_dir() {
            let exts = ui_snapshot.unwrap()["extensions"].as_array().unwrap().clone();
            assert_eq!(exts.len(), 1);
            let base_url = exts[0]["baseUrl"].as_str().unwrap();

            // 3. Hub can serve the extension's popup.html over the embedder channel!
            write_frame(
                &mut hub,
                &Frame::request(
                    10,
                    json!({ "op": "serve", "url": format!("{base_url}popup.html"), "initiator": "" }),
                ),
            )
            .unwrap();
            loop {
                let hf = read_frame(&mut hub).unwrap().unwrap();
                if hf.kind == FrameKind::Response && hf.id == 10 {
                    assert_eq!(hf.json["data"]["found"], true);
                    assert_eq!(hf.json["data"]["status"], 200);
                    assert!(!hf.binary.is_empty());
                    break;
                }
            }
        }

        drop(ui);
        drop(hub);
        thread.join().unwrap();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// The next frame with `op`, past any others.
    fn next_op(stream: &mut impl std::io::Read, op: &str) -> Value {
        loop {
            let frame = read_frame(stream).unwrap().unwrap();
            if frame.op() == Some(op) {
                return frame.json;
            }
        }
    }

    #[test]
    fn what_the_browser_owns_goes_to_it_and_its_changes_come_back() {
        let (mut ui, ui_server) = zendia_service::ipc_pair().unwrap();
        let (mut hub, hub_server) = zendia_service::ipc_pair().unwrap();
        let thread = std::thread::spawn(move || run(ui_server, Some(hub_server)).unwrap());

        let tmp = std::env::temp_dir().join(format!("zendia-extsrv-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let extension = tmp.join("extension");
        std::fs::create_dir_all(&extension).unwrap();
        let manifest = json!({
            "manifest_version": 3,
            "name": "Watcher",
            "version": "1",
            "permissions": ["bookmarks", "cookies", "idle", "offscreen"],
            "optional_permissions": ["history"],
            "host_permissions": ["<all_urls>"],
            "background": { "service_worker": "background.js" },
        });
        std::fs::write(extension.join("manifest.json"), manifest.to_string()).unwrap();
        std::fs::write(extension.join("background.js"), "").unwrap();
        std::fs::write(extension.join("offscreen.html"), "<p>hidden").unwrap();

        // SAFETY: as in the test above, which sets the same flag to the same value.
        unsafe { std::env::set_var("ZENDIA_DISABLE_SANDBOX", "1") };
        let hello = json!({ "op": "hello", "expectedService": SERVICE_NAME, "protocolVersion": PROTOCOL_VERSION });
        write_frame(&mut ui, &Frame::request(1, hello)).unwrap();
        let tree = |title: &str| {
            let page = json!({ "id": "12", "title": title, "url": "https://user.test/" });
            let bar = json!({ "id": "1", "title": "Bookmarks bar", "children": [page] });
            json!({ "defaultParentId": "1", "root": { "id": "0", "title": "", "children": [bar] } })
        };
        let init = json!({
            "op": "init",
            "dataDir": tmp.join("data").to_string_lossy(),
            "locale": "en-US",
            "loadExtensions": [extension.to_string_lossy()],
            "autoAcceptPrompts": true,
            "bookmarks": tree("The user's own"),
        });
        write_frame(&mut ui, &Frame::request(2, init)).unwrap();

        // Someone listens now, so the UI and the Hub start to watch.
        assert_eq!(next_op(&mut ui, "idle_interest")["intervals"], json!([60]));
        let snapshot = next_op(&mut ui, "ui_state")["snapshot"].clone();
        assert_eq!(next_op(&mut hub, "set_cookie_interest")["enabled"], true);

        let base_url = snapshot["extensions"][0]["baseUrl"].as_str().unwrap().to_string();
        let page = json!({
            "op": "context_init",
            "url": format!("{base_url}page.html"),
            "origin": base_url.trim_end_matches('/'),
        });
        write_frame(&mut hub, &Frame::request(10, page)).unwrap();
        let context_id = loop {
            let frame = read_frame(&mut hub).unwrap().unwrap();
            if frame.kind == FrameKind::Response && frame.id == 10 {
                break frame.json["data"]["contextId"].as_u64().unwrap();
            }
        };
        let mut request_id = 0;
        let mut call = |hub: &mut _, name: &str, args: Value| {
            request_id += 1;
            let call = json!({
                "op": "api_call",
                "contextId": context_id,
                "requestId": request_id,
                "name": name,
                "argsJson": args.to_string(),
            });
            write_frame(hub, &Frame::event(call)).unwrap();
        };
        let result = |reply: Value| -> Value { serde_json::from_str(reply["json"].as_str().unwrap()).unwrap() };

        call(&mut hub, "bookmarks.search", json!(["user.test"]));
        let found = result(next_op(&mut hub, "api_reply"));
        assert_eq!(found[0]["title"], "The user's own");

        // A bookmark is made when the UI says so, under the id it gives.
        let details = json!([{ "parentId": "1", "title": "New", "url": "https://new.test/" }]);
        call(&mut hub, "bookmarks.create", details.clone());
        let asked = next_op(&mut ui, "host_call");
        assert_eq!(asked["function"], "host.bookmarks.create");
        assert_eq!(
            (&asked["args"]["title"], &asked["args"]["index"]),
            (&json!("New"), &json!(1))
        );
        let made = json!({
            "op": "host_call_reply", "token": asked["token"], "ok": true, "data": { "id": "14", "index": 1 },
        });
        write_frame(&mut ui, &Frame::event(made)).unwrap();
        assert_eq!(result(next_op(&mut hub, "api_reply"))["id"], "14");

        // And one the UI refuses is an error, not a success.
        call(&mut hub, "bookmarks.create", details);
        let asked = next_op(&mut ui, "host_call");
        let refused = json!({ "op": "host_call_reply", "token": asked["token"], "ok": false, "error": "No." });
        write_frame(&mut ui, &Frame::event(refused)).unwrap();
        assert_eq!(next_op(&mut hub, "api_reply")["ok"], false);

        // The user's own edit.
        write_frame(
            &mut ui,
            &Frame::event(json!({ "op": "bookmarks_state", "state": tree("Renamed") })),
        )
        .unwrap();
        // The two channels are not ordered with each other: ask until the edit is in.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            call(&mut hub, "bookmarks.search", json!(["user.test"]));
            let found = result(next_op(&mut hub, "api_reply"));
            if found[0]["title"] == "Renamed" {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "the edit never arrived: {found}");
        }

        // Prompts are accepted without asking here.
        call(&mut hub, "permissions.request", json!([{ "permissions": ["history"] }]));
        assert_eq!(result(next_op(&mut hub, "api_reply")), true);

        // An offscreen page is the Hub's to open.
        let details = json!([{ "url": "offscreen.html", "reasons": ["DOM_PARSER"], "justification": "a test" }]);
        call(&mut hub, "offscreen.createDocument", details);
        let asked = next_op(&mut hub, "hub_host_call");
        assert_eq!(asked["function"], "host.offscreen.create");
        assert_eq!(asked["args"]["url"], format!("{base_url}offscreen.html"));
        let opened = json!({ "op": "hub_host_call_reply", "token": asked["token"], "ok": true, "data": null });
        write_frame(&mut hub, &Frame::event(opened)).unwrap();
        assert_eq!(next_op(&mut hub, "api_reply")["ok"], true);

        drop(ui);
        drop(hub);
        thread.join().unwrap();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn prompts_call_an_extension_by_its_id_only_without_a_name() {
        assert_eq!(name_or_id(Some(&json!({ "name": "Watcher" })), "abc"), "Watcher");
        assert_eq!(name_or_id(Some(&json!({ "name": " " })), "abc"), "abc");
        assert_eq!(name_or_id(Some(&json!({})), "abc"), "abc");
        assert_eq!(name_or_id(None, "abc"), "abc");
    }

    #[test]
    fn a_permission_prompt_names_the_extension_and_its_answer_arrives() {
        let (mut ui, ui_server) = zendia_service::ipc_pair().unwrap();
        let (mut hub, hub_server) = zendia_service::ipc_pair().unwrap();
        // A frame that never comes fails the test instead of hanging it.
        for stream in [&ui, &hub] {
            stream.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        }
        let thread = std::thread::spawn(move || run(ui_server, Some(hub_server)).unwrap());

        let tmp = std::env::temp_dir().join(format!("zendia-extsrv-permissions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let extension = tmp.join("extension");
        std::fs::create_dir_all(extension.join("_locales/en")).unwrap();
        let manifest = json!({
            "manifest_version": 3,
            "name": "__MSG_extName__",
            "version": "1",
            "default_locale": "en",
            "optional_permissions": ["history"],
        });
        let messages = json!({ "extName": { "message": "Readable Name" } });
        std::fs::write(extension.join("manifest.json"), manifest.to_string()).unwrap();
        std::fs::write(extension.join("_locales/en/messages.json"), messages.to_string()).unwrap();

        // SAFETY: as in the first test of this module, which sets the same flag to the same value.
        unsafe { std::env::set_var("ZENDIA_DISABLE_SANDBOX", "1") };
        let init = json!({
            "op": "init",
            "dataDir": tmp.join("data").to_string_lossy(),
            "locale": "en-US",
            "loadExtensions": [extension.to_string_lossy()],
        });
        write_frame(&mut ui, &Frame::request(1, init)).unwrap();

        let snapshot = next_op(&mut ui, "ui_state")["snapshot"].clone();
        let base_url = snapshot["extensions"][0]["baseUrl"].as_str().unwrap().to_string();
        let page = json!({
            "op": "context_init",
            "url": format!("{base_url}page.html"),
            "origin": base_url.trim_end_matches('/'),
        });
        write_frame(&mut hub, &Frame::request(10, page)).unwrap();
        let context_id = loop {
            let frame = read_frame(&mut hub).unwrap().unwrap();
            if frame.kind == FrameKind::Response && frame.id == 10 {
                break frame.json["data"]["contextId"].as_u64().unwrap();
            }
        };

        for (request_id, accepted) in [(1, false), (2, true)] {
            let call = json!({
                "op": "api_call",
                "contextId": context_id,
                "requestId": request_id,
                "name": "permissions.request",
                "argsJson": json!([{ "permissions": ["history"] }]).to_string(),
            });
            write_frame(&mut hub, &Frame::event(call)).unwrap();
            let prompt = next_op(&mut ui, "prompt");
            assert_eq!(prompt["title"], "Allow additional permissions for \"Readable Name\"?");
            assert_eq!(prompt["details"][0]["text"], "Permission: history");
            let answer = json!({ "op": "prompt_reply", "token": prompt["token"], "accepted": accepted });
            write_frame(&mut ui, &Frame::event(answer)).unwrap();
            let reply = next_op(&mut hub, "api_reply");
            assert_eq!(
                (&reply["contextId"], &reply["requestId"]),
                (&json!(context_id), &json!(request_id))
            );
            assert_eq!(
                (&reply["ok"], &reply["json"]),
                (&json!(true), &json!(accepted.to_string()))
            );
        }

        drop(ui);
        drop(hub);
        thread.join().unwrap();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn an_opened_package_is_installed_only_once_accepted() {
        let (mut ui, ui_server) = zendia_service::ipc_pair().unwrap();
        let (hub, hub_server) = zendia_service::ipc_pair().unwrap();
        let thread = std::thread::spawn(move || run(ui_server, Some(hub_server)).unwrap());
        let tmp = std::env::temp_dir().join(format!("zendia-extsrv-offer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        // SAFETY: as in the first test of this module, which sets the same flag to the same value.
        unsafe { std::env::set_var("ZENDIA_DISABLE_SANDBOX", "1") };
        let init = json!({ "op": "init", "dataDir": tmp.to_string_lossy(), "locale": "en-US", "loadExtensions": [] });
        write_frame(&mut ui, &Frame::request(1, init)).unwrap();

        // An unsigned package without an id, as a developer sends one around.
        let package = |name: &str| {
            let manifest = json!({
                "manifest_version": 3,
                "name": name,
                "version": "1.2",
                "permissions": ["history"],
                "host_permissions": ["<all_urls>"],
            });
            build_stored_zip(&[("manifest.json", manifest.to_string().as_bytes())])
        };
        let offer = |ui: &mut _, bytes: Vec<u8>| {
            let frame = json!({ "op": "offer_package", "fileName": "tool.xpi" });
            write_frame(ui, &Frame::event_with_binary(frame, bytes)).unwrap();
        };
        let answer = |ui: &mut _, prompt: &Value, accepted: bool| {
            let reply = json!({ "op": "prompt_reply", "token": prompt["token"], "accepted": accepted });
            write_frame(ui, &Frame::event(reply)).unwrap();
        };
        // The stages of the install card up to `last`.
        let until = |ui: &mut _, last: &str| loop {
            let card = next_op(ui, "install_progress");
            if card["stage"] == last {
                break card;
            }
            assert_ne!(card["stage"], "installed", "installed before {last}");
        };

        offer(&mut ui, package("Tool"));
        let prompt = next_op(&mut ui, "prompt");
        assert_eq!(prompt["title"], "Add Tool?");
        assert_eq!(
            prompt["subject"],
            json!({ "name": "Tool", "version": "1.2", "source": "This computer" })
        );
        assert!(!prompt["details"].as_array().unwrap().is_empty());
        answer(&mut ui, &prompt, false);
        until(&mut ui, "cancelled");

        // A second file takes the place of a prompt nobody answered.
        offer(&mut ui, package("Unanswered"));
        let unanswered = next_op(&mut ui, "prompt");
        offer(&mut ui, package("Tool"));
        until(&mut ui, "cancelled");
        let prompt = next_op(&mut ui, "prompt");
        assert_eq!(prompt["title"], "Add Tool?");
        answer(&mut ui, &unanswered, true);
        answer(&mut ui, &prompt, true);
        let installed = until(&mut ui, "installed");
        assert_eq!(
            (&installed["name"], &installed["updated"]),
            (&json!("Tool"), &json!(false))
        );

        // Nobody vouches for it, so it is not shown as coming from a store.
        let index = std::fs::read_to_string(tmp.join("ExtensionPackages/index.json")).unwrap();
        let index: Value = serde_json::from_str(&index).unwrap();
        assert_eq!(index["extensions"][0]["store"], "file");

        // The prompt recognises it now, by the same id.
        offer(&mut ui, package("Tool"));
        let prompt = next_op(&mut ui, "prompt");
        assert_eq!(prompt["title"], "Reinstall Tool?");
        answer(&mut ui, &prompt, true);
        let again = until(&mut ui, "installed");
        assert_eq!(
            (&again["extensionId"], &again["updated"]),
            (&installed["extensionId"], &json!(true))
        );

        offer(&mut ui, b"not a package".to_vec());
        assert_eq!(until(&mut ui, "failed")["canRetry"], false);

        drop(ui);
        drop(hub);
        thread.join().unwrap();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn defer_runtime_skips_background_start_until_woken_and_restores_heavy_local_storage() {
        let tmp = std::env::temp_dir().join(format!("zendia-extsrv-defer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let data_dir = tmp.join("data");
        let packages_dir = data_dir.join("ExtensionPackages");
        let storage_dir = data_dir.join("Extensions");
        std::fs::create_dir_all(&packages_dir).unwrap();
        std::fs::create_dir_all(&storage_dir).unwrap();

        // Build a minimal valid uncompressed ZIP (.xpi) package with a background page and webRequestBlocking.
        let ext_id = "defer-test@zendia.test";
        let manifest = json!({
            "manifest_version": 2,
            "name": "Deferred Blocker",
            "version": "1.0",
            "browser_specific_settings": { "gecko": { "id": ext_id } },
            "permissions": ["storage", "webRequest", "webRequestBlocking", "<all_urls>"],
            "background": { "scripts": ["bg.js"] },
        })
        .to_string();
        let xpi_bytes = build_stored_zip(&[
            ("manifest.json", manifest.as_bytes()),
            ("bg.js", b"console.log('ready');"),
        ]);
        let mut store = StoreState::new(packages_dir);
        store.save_kept_package_path(ext_id, "firefox", &xpi_bytes).unwrap();

        // Persist a >64 KiB `local.json` so deferred startup leaves it on disk until woken.
        let big_payload = "x".repeat(80 * 1024);
        let storage = ExtensionStorage::new(storage_dir);
        storage.write(ext_id, "local", &json!({ "blob": big_payload }).to_string());
        storage.flush_all();

        let (mut ui, ui_server) = zendia_service::ipc_pair().unwrap();
        let (mut hub, hub_server) = zendia_service::ipc_pair().unwrap();
        let thread = std::thread::spawn(move || run(ui_server, Some(hub_server)).unwrap());

        // SAFETY: matches existing tests in this module.
        unsafe { std::env::set_var("ZENDIA_DISABLE_SANDBOX", "1") };
        write_frame(
            &mut ui,
            &Frame::request(
                1,
                json!({
                    "op": "init",
                    "dataDir": data_dir.to_string_lossy(),
                    "locale": "en-US",
                    "loadExtensions": [],
                    "autoAcceptPrompts": true,
                    "deferRuntime": true,
                }),
            ),
        )
        .unwrap();

        // 1. UI still receives `ui_state` + `startup_network_ready` + init reply immediately.
        let mut snapshot = None;
        let mut got_ready = false;
        let mut got_init = false;
        for _ in 0..8 {
            let f = read_frame(&mut ui).unwrap().unwrap();
            if f.kind == FrameKind::Response && f.id == 1 {
                got_init = true;
            } else if f.op() == Some("ui_state") {
                snapshot = Some(f.json["snapshot"].clone());
            } else if f.op() == Some("startup_network_ready") {
                got_ready = true;
            }
            if got_init && snapshot.is_some() && got_ready {
                break;
            }
        }
        assert!(got_init && got_ready);
        let exts = snapshot.unwrap()["extensions"].as_array().unwrap().clone();
        assert_eq!(exts.len(), 1);
        assert_eq!(exts[0]["id"], ext_id);
        let base_url = exts[0]["baseUrl"].as_str().unwrap().to_string();

        // 2. Hub receives preliminary `BeforeRequest` interest (`stages & 1 != 0`), and NO `start_background_page` yet.
        let interest = next_op(&mut hub, "set_network_interest");
        assert_ne!(interest["stages"].as_u64().unwrap() & 1, 0);

        // 3. First tab navigation hits `network_stage`: server wakes background page, holds the request until the
        //    background finishes booting, then answers `network_answer`, and heavy `storage.local` is restored intact.
        write_frame(
            &mut hub,
            &Frame::event(json!({
                "op": "network_stage",
                "token": 77,
                "stage": "beforeRequest",
                "isTab": true,
                "details": {
                    "requestId": "1",
                    "url": "https://example.com/",
                    "method": "GET",
                    "type": "main_frame",
                    "tabId": 1,
                    "frameId": 0,
                    "parentFrameId": -1,
                },
            })),
        )
        .unwrap();

        let started = next_op(&mut hub, "start_background_page");
        assert_eq!(started["extensionId"], ext_id);

        // Simulate background context initializing and reading `storage.local`.
        write_frame(
            &mut hub,
            &Frame::request(
                20,
                json!({
                    "op": "context_init",
                    "url": started["url"],
                    "origin": base_url.trim_end_matches('/'),
                }),
            ),
        )
        .unwrap();
        let context_id = loop {
            let f = read_frame(&mut hub).unwrap().unwrap();
            if f.kind == FrameKind::Response && f.id == 20 {
                break f.json["data"]["contextId"].as_u64().unwrap();
            }
        };
        write_frame(
            &mut hub,
            &Frame::event(json!({
                "op": "api_call",
                "contextId": context_id,
                "requestId": 1,
                "name": "storage.local.get",
                "argsJson": "[\"blob\"]",
            })),
        )
        .unwrap();
        let storage_reply = next_op(&mut hub, "api_reply");
        assert_eq!(storage_reply["ok"], true);
        let parsed: Value = serde_json::from_str(storage_reply["json"].as_str().unwrap()).unwrap();
        assert_eq!(parsed["blob"].as_str().unwrap().len(), 80 * 1024);

        // Once background finishes loading, the held `network_stage` is released and answered cleanly.
        write_frame(
            &mut hub,
            &Frame::event(json!({ "op": "background_loaded", "extensionId": ext_id })),
        )
        .unwrap();
        let net_answer = next_op(&mut hub, "network_answer");
        assert_eq!(net_answer["token"], 77);

        drop(ui);
        drop(hub);
        thread.join().unwrap();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data) in entries {
            let offset = out.len() as u32;
            let crc = crc32_ieee(data);
            let name_bytes = name.as_bytes();
            let len = data.len() as u32;
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(data);

            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&len.to_le_bytes());
            central.extend_from_slice(&len.to_le_bytes());
            central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name_bytes);
        }
        let cd_offset = out.len() as u32;
        let cd_size = central.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    fn crc32_ieee(bytes: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for &b in bytes {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if (crc & 1) != 0 {
                    (crc >> 1) ^ 0xedb8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }
}
