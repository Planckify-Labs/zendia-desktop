// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! What pages ask that the user decides in the permission prompt, besides the engine's own permissions: a site that
//! offers to open links of a scheme (`navigator.registerProtocolHandler`, `protocol_handlers.rs`), and a site embedded
//! in another that asks for its cookies there (`document.requestStorageAccess`).

use super::StubBackend;
use crate::BrowserCore as _;
use crate::commands::{Command, CommandError, CommandResult};
use crate::events::Event;
use crate::model::TabId;
use crate::permissions::{PermissionAnswerOutcome, PermissionPrompt, PermissionPromptKind, PermissionPromptStyle};
use crate::protocol_handlers::{ProtocolHandlerRequest, ProtocolHandlers, SchemeAction, WebProtocolHandler};
use crate::site_info::{SiteInfo, origin_for_url};

/// A page's request that waits for the user in the permission prompt.
#[derive(Clone, Debug)]
pub(super) enum PendingPagePermission {
    ProtocolHandler(ProtocolHandlerRequest),
    StorageAccess {
        top: String,
        embedded: String,
        private: bool,
    },
    /// `getDisplayMedia()`: once the user allows, the desktop's picker asks what to share (`screen_capture.rs`).
    DisplayMedia {
        tab_id: TabId,
    },
    /// `PushManager.subscribe()` of a site without the permission to show notifications: once the user answers, the
    /// subscription goes on (or is refused). `answer_id` is the Hub's request's.
    Push {
        answer_id: u64,
        details_json: String,
    },
    /// `navigator.storage.persist()`: the user decides whether the site may keep persistent storage.
    PersistentStorage {
        origin: String,
    },
}

/// The prompt of a Push request is keyed apart from the view's own page requests.
pub const PUSH_PROMPT_ANSWER_BASE: u64 = 1 << 62;

/// The handlers, where they are kept, the requests that wait, and private windows' storage access grants (kept for
/// the session only, as Firefox's private browsing keeps them).
#[derive(Default)]
pub(super) struct PagePermissionState {
    pub(super) protocol_handlers_path: Option<std::path::PathBuf>,
    pending: std::collections::HashMap<(u64, u64), PendingPagePermission>,
    private_storage_access: std::collections::BTreeSet<(String, String)>,
}

impl PagePermissionState {
    pub(super) fn is_pending(&self, view_id: u64, answer_id: u64) -> bool {
        self.pending.contains_key(&(view_id, answer_id))
    }
}

/// What a page's details say of the requesting document (filled in by the UI process).
struct RequestingDocument {
    origin: String,
    top_level_origin: String,
    secure: bool,
    activation: bool,
}

impl RequestingDocument {
    fn from_json(json: &str) -> Option<Self> {
        let value: serde_json::Value = serde_json::from_str(json).ok()?;
        let text = |key: &str| value.get(key).and_then(serde_json::Value::as_str).map(str::to_string);
        let flag = |key: &str| value.get(key).and_then(serde_json::Value::as_bool).unwrap_or(false);
        Some(Self {
            origin: text("origin")?,
            top_level_origin: text("topLevelOrigin")?,
            secure: flag("secure"),
            activation: flag("activation"),
        })
    }
}

fn granted(granted: bool) -> String {
    serde_json::json!({ "granted": granted }).to_string()
}

impl StubBackend {
    /// Takes the handlers kept in the profile (`protocol-handlers.json`) and where to keep them, and tells the engine.
    pub fn apply_protocol_handlers(&self, path: Option<std::path::PathBuf>, handlers: ProtocolHandlers) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.page_permissions.protocol_handlers_path = path;
            state.model.protocol_handlers = handlers.clone();
        }
        self.bus.publish(Event::ProtocolHandlersChanged { handlers });
        self.push_page_permissions_to_engine();
    }

    /// Tells the engine what the user chose for schemes sites handle and which sites may use their cookies where.
    pub fn push_page_permissions_to_engine(&self) {
        let (handlers, grants) = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let mut grants = Vec::new();
            for info in state.model.site_info.values() {
                for embedded in &info.storage_access {
                    grants.push(serde_json::json!({ "top": info.origin, "embedded": embedded, "private": false }));
                }
            }
            for (top, embedded) in &state.page_permissions.private_storage_access {
                grants.push(serde_json::json!({ "top": top, "embedded": embedded, "private": true }));
            }
            (
                state.model.protocol_handlers.engine_json(),
                serde_json::json!({ "grants": grants }).to_string(),
            )
        };
        if let Some(source) = self.current_tab_source() {
            source.set_protocol_handlers(&handlers);
            source.set_storage_access_grants(&grants);
        }
    }

    /// A page asks for a protocol handler or for storage access (`zendia_page_request`). Returns the engine's answer
    /// when it is known at once; otherwise the tab's permission prompt asks.
    pub fn feed_page_permission_request(
        &self,
        tab_id: TabId,
        view_id: u64,
        answer_id: u64,
        kind: &str,
        details_json: &str,
    ) -> Option<String> {
        let Some(document) = RequestingDocument::from_json(details_json) else {
            return Some(granted(false));
        };
        match kind {
            "registerProtocolHandler" => self.feed_register_protocol_handler(tab_id, view_id, answer_id, details_json),
            "unregisterProtocolHandler" => {
                if let Some(request) = ProtocolHandlerRequest::from_engine_json(details_json) {
                    let _ = self.change_protocol_handlers(|handlers| {
                        handlers.unregister(&request.scheme, &request.url_template, Some(&request.origin))
                    });
                }
                Some("{}".to_string())
            }
            "storageAccess.has" => Some(granted(self.has_storage_access(tab_id, &document))),
            "storageAccess.request" => self.feed_storage_access_request(tab_id, view_id, answer_id, document),
            "displayMedia" => self.feed_display_media_request(tab_id, view_id, answer_id, document),
            "persistentStorage.query" => {
                Some(serde_json::json!({ "persisted": self.has_persistent_storage(tab_id, &document) }).to_string())
            }
            "persistentStorage.request" => self.feed_persistent_storage_request(tab_id, view_id, answer_id, document),
            _ => Some(r#"{"error":"unavailable"}"#.to_string()),
        }
    }

    fn is_private_tab(&self, tab_id: TabId) -> bool {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.model.private_tabs.contains(&tab_id)
    }

    fn feed_register_protocol_handler(
        &self,
        tab_id: TabId,
        view_id: u64,
        answer_id: u64,
        details_json: &str,
    ) -> Option<String> {
        let request = ProtocolHandlerRequest::from_engine_json(details_json)?;
        // NB: Private windows never add handlers, as Firefox's registrar ignores them there.
        if self.is_private_tab(tab_id) {
            return Some("{}".to_string());
        }
        let origin = origin_for_url(&request.origin);
        {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let blocked = state.model.site_info.get(&origin).is_some_and(|info| {
                info.permission_state(crate::site_info::SitePermissionKind::RegisterProtocolHandler)
                    == crate::site_info::PermissionState::Block
            });
            let asked = state.model.permission_prompts.iter().any(|p| {
                p.kind == PermissionPromptKind::ProtocolHandler
                    && p.origin == origin
                    && p.detail.as_deref() == Some(request.scheme.as_str())
            });
            if blocked
                || asked
                || state
                    .model
                    .protocol_handlers
                    .is_registered(&request.scheme, &request.url_template)
            {
                return Some("{}".to_string());
            }
        }
        self.ask_page_permission(
            tab_id,
            view_id,
            answer_id,
            PermissionPromptKind::ProtocolHandler,
            &origin,
            Some(request.scheme.clone()),
            PendingPagePermission::ProtocolHandler(request),
        );
        None
    }

    /// Whether the document has its unpartitioned cookies by a grant (the engine answers first-party contexts itself).
    fn has_storage_access(&self, tab_id: TabId, document: &RequestingDocument) -> bool {
        let top = origin_for_url(&document.top_level_origin);
        let embedded = origin_for_url(&document.origin);
        if self.is_private_tab(tab_id) {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            return state.page_permissions.private_storage_access.contains(&(top, embedded));
        }
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state
            .model
            .site_info
            .get(&top)
            .is_some_and(|info| info.storage_access.contains(&embedded))
    }

    fn feed_storage_access_request(
        &self,
        tab_id: TabId,
        view_id: u64,
        answer_id: u64,
        document: RequestingDocument,
    ) -> Option<String> {
        if !document.secure {
            return Some(granted(false));
        }
        if self.has_storage_access(tab_id, &document) {
            return Some(granted(true));
        }
        let top = origin_for_url(&document.top_level_origin);
        let embedded = origin_for_url(&document.origin);
        let private = self.is_private_tab(tab_id);
        {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let blocked = !private
                && state
                    .model
                    .site_info
                    .get(&top)
                    .is_some_and(|info| info.storage_access_blocked.contains(&embedded));
            if blocked {
                return Some(granted(false));
            }
        }
        // The user is asked only from a gesture in the embedded document.
        if !document.activation {
            return Some(granted(false));
        }
        let embedded_host = crate::site_info::host_for_url(&embedded);
        self.ask_page_permission(
            tab_id,
            view_id,
            answer_id,
            PermissionPromptKind::StorageAccess,
            &top.clone(),
            Some(embedded_host),
            PendingPagePermission::StorageAccess { top, embedded, private },
        );
        None
    }

    /// A page asks to share a screen or window (`getDisplayMedia()`): the site's prompt, as for the camera; a site the
    /// user blocked from screen sharing is refused at once. Sharing is never remembered as allowed (Firefox's rule).
    fn feed_display_media_request(
        &self,
        tab_id: TabId,
        view_id: u64,
        answer_id: u64,
        document: RequestingDocument,
    ) -> Option<String> {
        if !document.secure {
            return Some(granted(false));
        }
        let top = origin_for_url(&document.top_level_origin);
        {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let blocked = state.model.site_info.get(&top).is_some_and(|info| {
                info.permission_state(crate::site_info::SitePermissionKind::ScreenShare)
                    == crate::site_info::PermissionState::Block
            });
            if blocked {
                return Some(granted(false));
            }
        }
        self.ask_page_permission(
            tab_id,
            view_id,
            answer_id,
            PermissionPromptKind::ScreenShare,
            &top,
            None,
            PendingPagePermission::DisplayMedia { tab_id },
        );
        None
    }

    /// Whether `document`'s origin currently has persistent storage granted (`navigator.storage.persisted()`).
    fn has_persistent_storage(&self, tab_id: TabId, document: &RequestingDocument) -> bool {
        if !document.secure || self.is_private_tab(tab_id) {
            return false;
        }
        let origin = origin_for_url(&document.origin);
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.model.site_info.get(&origin).is_some_and(|info| {
            info.permission_state(crate::site_info::SitePermissionKind::PersistentStorage)
                == crate::site_info::PermissionState::Allow
        })
    }

    /// A page asks for persistent storage (`navigator.storage.persist()`): private tabs and insecure contexts are
    /// always denied; prior Allow/Block decisions answer immediately; otherwise a permission prompt asks the user.
    fn feed_persistent_storage_request(
        &self,
        tab_id: TabId,
        view_id: u64,
        answer_id: u64,
        document: RequestingDocument,
    ) -> Option<String> {
        if !document.secure || self.is_private_tab(tab_id) {
            return Some(granted(false));
        }
        let origin = origin_for_url(&document.origin);
        {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(info) = state.model.site_info.get(&origin) {
                match info.permission_state(crate::site_info::SitePermissionKind::PersistentStorage) {
                    crate::site_info::PermissionState::Allow => return Some(granted(true)),
                    crate::site_info::PermissionState::Block => return Some(granted(false)),
                    _ => {}
                }
            }
        }
        self.ask_page_permission(
            tab_id,
            view_id,
            answer_id,
            PermissionPromptKind::PersistentStorage,
            &origin,
            None,
            PendingPagePermission::PersistentStorage { origin: origin.clone() },
        );
        None
    }

    #[allow(clippy::too_many_arguments)]
    fn ask_page_permission(
        &self,
        tab_id: TabId,
        view_id: u64,
        answer_id: u64,
        kind: PermissionPromptKind,
        origin: &str,
        detail: Option<String>,
        pending: PendingPagePermission,
    ) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.page_permissions.pending.insert((view_id, answer_id), pending);
        }
        let (screen_sources, selected_screen_source) = if kind == PermissionPromptKind::ScreenShare {
            let sources = crate::screen_capture::enumerate_windows_display_sources();
            let first = sources.first().map(|s| s.id.clone());
            (sources, first)
        } else {
            (Vec::new(), None)
        };
        self.feed_permission_prompt(PermissionPrompt {
            answer_id,
            view_id,
            tab_id: Some(tab_id),
            origin: origin.to_string(),
            host_label: crate::site_info::host_for_url(origin),
            kind,
            style: PermissionPromptStyle::Question,
            is_file: false,
            is_private: false,
            show_os_hint: false,
            is_dictation: false,
            open: true,
            quiet_post_prompt: false,
            remember: false,
            audio_devices: Vec::new(),
            selected_audio_device: None,
            video_devices: Vec::new(),
            selected_video_device: None,
            screen_sources,
            selected_screen_source,
            shown_reported: false,
            detail,
        });
    }

    /// The user answered a prompt for a page's request (`PermissionPromptAnswer`): the handler is added or the grant
    /// kept, and the page hears the answer.
    pub(super) fn answer_page_permission_prompt(&self, prompt: &PermissionPrompt, outcome: PermissionAnswerOutcome) {
        let pending = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state
                .page_permissions
                .pending
                .remove(&(prompt.view_id, prompt.answer_id))
        };
        let allowed = matches!(
            outcome,
            PermissionAnswerOutcome::AllowAlways | PermissionAnswerOutcome::AllowOnce
        );
        let answer = match pending {
            Some(PendingPagePermission::ProtocolHandler(request)) => {
                if allowed {
                    let _ = self.change_protocol_handlers(|handlers| {
                        handlers.register(WebProtocolHandler {
                            scheme: request.scheme.clone(),
                            url_template: request.url_template.clone(),
                            origin: request.origin.clone(),
                            name: request.name.clone(),
                        })
                    });
                }
                "{}".to_string()
            }
            Some(PendingPagePermission::StorageAccess { top, embedded, private }) => {
                let blocked = outcome == PermissionAnswerOutcome::Block;
                if private {
                    if allowed {
                        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                        state
                            .page_permissions
                            .private_storage_access
                            .insert((top.clone(), embedded.clone()));
                    }
                } else if allowed || blocked {
                    self.change_storage_access(&top, &embedded, Some(allowed));
                }
                if allowed {
                    self.push_page_permissions_to_engine();
                }
                granted(allowed)
            }
            Some(PendingPagePermission::Push {
                answer_id,
                details_json,
            }) => {
                // As Firefox's notification prompt does, the answer is kept for the site.
                let state = match outcome {
                    PermissionAnswerOutcome::AllowAlways | PermissionAnswerOutcome::AllowOnce => {
                        Some(crate::site_info::PermissionState::Allow)
                    }
                    PermissionAnswerOutcome::Block => Some(crate::site_info::PermissionState::Block),
                    _ => None,
                };
                if let Some(state) = state {
                    let _ = self.invoke(Command::SitePermissionSet {
                        origin: Some(prompt.origin.clone()),
                        permission: crate::site_info::SitePermissionKind::Notifications,
                        state,
                    });
                }
                if let Some(source) = self.current_tab_source() {
                    source.continue_push_subscribe(answer_id, &details_json, allowed);
                }
                return;
            }
            Some(PendingPagePermission::DisplayMedia { tab_id }) => {
                if outcome == PermissionAnswerOutcome::Block {
                    let _ = self.invoke(Command::SitePermissionSet {
                        origin: Some(prompt.origin.clone()),
                        permission: crate::site_info::SitePermissionKind::ScreenShare,
                        state: crate::site_info::PermissionState::Block,
                    });
                }
                if allowed && let Some(source) = self.current_tab_source() {
                    // NB: On Linux the desktop portal picker comes next; on Windows the chosen source starts now.
                    source.start_display_capture(
                        tab_id,
                        prompt.view_id,
                        prompt.answer_id,
                        prompt.selected_screen_source.as_deref(),
                    );
                    return;
                }
                granted(false)
            }
            Some(PendingPagePermission::PersistentStorage { origin }) => {
                let state = match outcome {
                    PermissionAnswerOutcome::AllowAlways | PermissionAnswerOutcome::AllowOnce => {
                        Some(crate::site_info::PermissionState::Allow)
                    }
                    PermissionAnswerOutcome::Block => Some(crate::site_info::PermissionState::Block),
                    _ => None,
                };
                if let Some(state) = state {
                    let _ = self.invoke(Command::SitePermissionSet {
                        origin: Some(origin),
                        permission: crate::site_info::SitePermissionKind::PersistentStorage,
                        state,
                    });
                }
                granted(allowed)
            }
            None => return,
        };
        if let Some(source) = self.current_tab_source() {
            source.answer_page_request(prompt.view_id, prompt.answer_id, &answer);
        }
    }

    /// The permission of the site to show notifications, which is also its permission to push (as in Firefox).
    pub fn notification_permission_of(&self, origin: &str) -> crate::site_info::PermissionState {
        self.site_permission_of(origin, crate::site_info::SitePermissionKind::Notifications)
    }

    pub fn site_permission_of(
        &self,
        origin: &str,
        kind: crate::site_info::SitePermissionKind,
    ) -> crate::site_info::PermissionState {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state
            .model
            .site_info
            .get(&origin_for_url(origin))
            .map_or(crate::site_info::PermissionState::Prompt, |info| {
                info.permission_state(kind)
            })
    }

    /// Asks the user whether the site may show notifications, for its `PushManager.subscribe()`; the answer goes to
    /// `TabSource::continue_push_subscribe()`.
    pub fn feed_push_permission_request(
        &self,
        tab_id: TabId,
        view_id: u64,
        answer_id: u64,
        origin: &str,
        details_json: &str,
    ) {
        self.ask_page_permission(
            tab_id,
            view_id,
            PUSH_PROMPT_ANSWER_BASE + answer_id,
            PermissionPromptKind::Notifications,
            &origin_for_url(origin),
            None,
            PendingPagePermission::Push {
                answer_id,
                details_json: details_json.to_string(),
            },
        );
    }

    /// Forgets the prompts of the view's page (it went away); their pages wait for nothing.
    pub fn feed_page_permissions_view_gone(&self, view_id: u64) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.page_permissions.pending.retain(|(view, _), _| *view != view_id);
        }
        self.feed_permission_prompt_cancelled(view_id, Some(PermissionPromptKind::ProtocolHandler), None);
        self.feed_permission_prompt_cancelled(view_id, Some(PermissionPromptKind::StorageAccess), None);
        self.feed_permission_prompt_cancelled(view_id, Some(PermissionPromptKind::ScreenShare), None);
        self.feed_permission_prompt_cancelled(view_id, Some(PermissionPromptKind::PersistentStorage), None);
    }

    /// Keeps (`Some(true)`), refuses (`Some(false)`) or forgets (`None`) `embedded`'s access to its cookies under
    /// `top`, saves the site settings and tells the engine.
    pub fn change_storage_access(&self, top: &str, embedded: &str, allowed: Option<bool>) {
        let (info, store) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let top = origin_for_url(top);
            let entry = state
                .model
                .site_info
                .entry(top.clone())
                .or_insert_with(|| SiteInfo::for_url(&top));
            entry.storage_access.retain(|site| site != embedded);
            entry.storage_access_blocked.retain(|site| site != embedded);
            match allowed {
                Some(true) => entry.storage_access.push(embedded.to_string()),
                Some(false) => entry.storage_access_blocked.push(embedded.to_string()),
                None => {}
            }
            let info = entry.clone();
            let store = (
                state.site_store_path.clone(),
                crate::site_store::record_from_sites(state.model.site_info.values(), &state.model.extension_order),
            );
            (info, store)
        };
        if let (Some(path), record) = store
            && let Err(error) = crate::site_store::save_site_store_to(&path, &record)
        {
            eprintln!("zendia: failed to save site-settings.json: {error}");
        }
        self.bus.publish(Event::SiteInfoUpdated { info });
        self.push_page_permissions_to_engine();
    }

    /// Changes the handlers with `change`; when it changed them, saves them and tells the UI and the engine.
    fn change_protocol_handlers(&self, change: impl FnOnce(&mut ProtocolHandlers) -> bool) -> bool {
        let (changed, handlers, path) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let changed = change(&mut state.model.protocol_handlers);
            (
                changed,
                state.model.protocol_handlers.clone(),
                state.page_permissions.protocol_handlers_path.clone(),
            )
        };
        if !changed {
            return false;
        }
        if let Some(path) = path
            && let Err(error) = handlers.save(&path)
        {
            eprintln!("zendia: failed to save protocol-handlers.json: {error}");
        }
        self.bus.publish(Event::ProtocolHandlersChanged { handlers });
        self.push_page_permissions_to_engine();
        true
    }

    pub(super) fn handle_protocol_handler_command(&self, command: Command) -> CommandResult {
        match command {
            Command::ProtocolHandlerSetAction { scheme, action } => {
                let scheme = scheme.to_ascii_lowercase();
                let action = match action.as_str() {
                    "ask" => SchemeAction::Ask,
                    "system" => SchemeAction::System,
                    template => {
                        let known = {
                            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                            state.model.protocol_handlers.is_registered(&scheme, template)
                        };
                        if !known {
                            return Err(CommandError::InvalidArgument {
                                command: "protocol_handler.set_action".to_string(),
                                message: format!("no site handles {scheme} links with {template}"),
                            });
                        }
                        SchemeAction::Web(template.to_string())
                    }
                };
                self.change_protocol_handlers(|handlers| {
                    let changed = handlers.actions.get(&scheme) != Some(&action);
                    handlers.actions.insert(scheme.clone(), action);
                    changed
                });
                Ok(())
            }
            Command::ProtocolHandlerRemove { scheme, url_template } => {
                if !self.change_protocol_handlers(|handlers| {
                    handlers.unregister(&scheme.to_ascii_lowercase(), &url_template, None)
                }) {
                    return Err(CommandError::TargetNotFound {
                        command: "protocol_handler.remove".to_string(),
                        target: format!("{scheme} handler {url_template}"),
                    });
                }
                Ok(())
            }
            Command::StorageAccessForget { top, embedded } => {
                self.change_storage_access(&top, &embedded, None);
                Ok(())
            }
            other => Err(CommandError::BackendUnavailable(other.name().to_string())),
        }
    }

    /// The page in the tab opens a link of `scheme`: the web handlers it may open with (the external-link dialog
    /// offers them besides the system's application).
    pub fn web_handlers_for_scheme(&self, scheme: &str) -> Vec<WebProtocolHandler> {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state
            .model
            .protocol_handlers
            .handlers_for(&scheme.to_ascii_lowercase())
            .into_iter()
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::StubBackend;
    use crate::BrowserCore;
    use crate::commands::{Command, CommandResult};
    use crate::model::TabId;
    use crate::permissions::{PermissionDecisionAction, PermissionPromptKind};
    use crate::tab_source::TabSource;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Engine {
        answers: Mutex<Vec<(u64, u64, String)>>,
        handlers: Mutex<Vec<String>>,
        grants: Mutex<Vec<String>>,
    }

    impl TabSource for Engine {
        fn new_tab(&self, _: Option<&str>, _: Option<TabId>, _: bool) -> CommandResult {
            Ok(())
        }
        fn close_tab(&self, _: TabId, _: bool) -> CommandResult {
            Ok(())
        }
        fn activate_tab(&self, _: TabId) -> CommandResult {
            Ok(())
        }
        fn navigate_back(&self, _: TabId) -> CommandResult {
            Ok(())
        }
        fn navigate_forward(&self, _: TabId) -> CommandResult {
            Ok(())
        }
        fn reload(&self, _: TabId, _: bool) -> CommandResult {
            Ok(())
        }
        fn stop_loading(&self, _: TabId) -> CommandResult {
            Ok(())
        }
        fn load_url(&self, _: TabId, _: &str) -> CommandResult {
            Ok(())
        }
        fn answer_page_request(&self, view_id: u64, answer_id: u64, answer: &str) {
            self.answers
                .lock()
                .unwrap()
                .push((view_id, answer_id, answer.to_string()));
        }
        fn set_protocol_handlers(&self, json: &str) {
            self.handlers.lock().unwrap().push(json.to_string());
        }
        fn set_storage_access_grants(&self, json: &str) {
            self.grants.lock().unwrap().push(json.to_string());
        }
    }

    fn core() -> (StubBackend, Arc<Engine>, TabId) {
        let core = StubBackend::new();
        let engine = Arc::new(Engine::default());
        core.attach_tab_source(engine.clone());
        let tab = core.model().active_tab.expect("an active tab");
        (core, engine, tab)
    }

    fn answer(core: &StubBackend, kind: PermissionPromptKind, action: PermissionDecisionAction) {
        let prompt = core
            .model()
            .permission_prompts
            .iter()
            .find(|p| p.kind == kind)
            .cloned()
            .expect("a prompt");
        core.invoke(Command::PermissionPromptAnswer {
            view_id: prompt.view_id,
            answer_id: prompt.answer_id,
            action,
        })
        .unwrap();
    }

    const REGISTER: &str = r#"{"scheme":"mailto","url":"https://mail.example/compose?to=%s","origin":"https://mail.example","topLevelOrigin":"https://mail.example","secure":true}"#;

    #[test]
    fn a_site_is_added_as_a_handler_after_the_user_agrees() {
        let (core, engine, tab) = core();
        assert_eq!(
            core.feed_page_permission_request(tab, 7, 1, "registerProtocolHandler", REGISTER),
            None
        );
        let prompt = core.model().permission_prompts[0].clone();
        assert_eq!(prompt.message(), "Add mail.example as an application for email links?");
        assert_eq!(prompt.allow_label(), "Add Application");
        assert_eq!(prompt.block_label(), "Not Now");
        answer(
            &core,
            PermissionPromptKind::ProtocolHandler,
            PermissionDecisionAction::Allow,
        );
        assert!(
            core.model()
                .protocol_handlers
                .is_registered("mailto", "https://mail.example/compose?to=%s")
        );
        assert_eq!(engine.answers.lock().unwrap().last().unwrap().2, "{}");
        assert_eq!(
            engine.handlers.lock().unwrap().last().unwrap(),
            r#"{"schemes":{"mailto":{"action":"ask"}}}"#
        );
        // Asking again changes nothing and shows no prompt.
        assert!(
            core.feed_page_permission_request(tab, 7, 2, "registerProtocolHandler", REGISTER)
                .is_some()
        );
        assert!(core.model().permission_prompts.is_empty());
        // The user picks the site; then removes it.
        core.invoke(Command::ProtocolHandlerSetAction {
            scheme: "mailto".to_string(),
            action: "https://mail.example/compose?to=%s".to_string(),
        })
        .unwrap();
        assert!(
            engine
                .handlers
                .lock()
                .unwrap()
                .last()
                .unwrap()
                .contains(r#""action":"web""#)
        );
        core.invoke(Command::ProtocolHandlerRemove {
            scheme: "mailto".to_string(),
            url_template: "https://mail.example/compose?to=%s".to_string(),
        })
        .unwrap();
        assert_eq!(engine.handlers.lock().unwrap().last().unwrap(), r#"{"schemes":{}}"#);
    }

    #[test]
    fn not_now_adds_nothing_and_private_windows_never_ask() {
        let (core, engine, tab) = core();
        core.feed_page_permission_request(tab, 7, 1, "registerProtocolHandler", REGISTER);
        answer(
            &core,
            PermissionPromptKind::ProtocolHandler,
            PermissionDecisionAction::Block,
        );
        assert!(core.model().protocol_handlers.handlers.is_empty());
        assert_eq!(engine.answers.lock().unwrap().len(), 1);
        core.state.lock().unwrap().model.private_tabs.insert(tab);
        assert!(
            core.feed_page_permission_request(tab, 7, 2, "registerProtocolHandler", REGISTER)
                .is_some()
        );
        assert!(core.model().permission_prompts.is_empty());
    }

    const EMBEDDED: &str = r#"{"origin":"https://widgets.example","topLevelOrigin":"https://news.example","secure":true,"activation":true}"#;

    #[test]
    fn storage_access_is_asked_once_then_kept() {
        let (core, engine, tab) = core();
        assert_eq!(
            core.feed_page_permission_request(tab, 7, 1, "storageAccess.has", EMBEDDED)
                .as_deref(),
            Some(r#"{"granted":false}"#)
        );
        assert_eq!(
            core.feed_page_permission_request(tab, 7, 2, "storageAccess.request", EMBEDDED),
            None
        );
        let prompt = core.model().permission_prompts[0].clone();
        assert_eq!(
            prompt.message(),
            "Allow widgets.example to use its cookies on news.example?"
        );
        answer(
            &core,
            PermissionPromptKind::StorageAccess,
            PermissionDecisionAction::Allow,
        );
        assert_eq!(engine.answers.lock().unwrap().last().unwrap().2, r#"{"granted":true}"#);
        let last_grants: serde_json::Value =
            serde_json::from_str(engine.grants.lock().unwrap().last().unwrap()).unwrap();
        assert_eq!(
            last_grants,
            serde_json::json!({"grants": [{"embedded": "https://widgets.example", "private": false, "top": "https://news.example"}]})
        );
        // Kept: no prompt, no gesture needed.
        let no_gesture = EMBEDDED.replace(r#""activation":true"#, r#""activation":false"#);
        assert_eq!(
            core.feed_page_permission_request(tab, 7, 3, "storageAccess.request", &no_gesture)
                .as_deref(),
            Some(r#"{"granted":true}"#)
        );
        assert_eq!(
            core.feed_page_permission_request(tab, 7, 4, "storageAccess.has", EMBEDDED)
                .as_deref(),
            Some(r#"{"granted":true}"#)
        );
        core.invoke(Command::StorageAccessForget {
            top: "https://news.example".to_string(),
            embedded: "https://widgets.example".to_string(),
        })
        .unwrap();
        assert_eq!(engine.grants.lock().unwrap().last().unwrap(), r#"{"grants":[]}"#);
    }

    #[test]
    fn storage_access_needs_a_gesture_and_remembers_a_block() {
        let (core, _engine, tab) = core();
        let no_gesture = EMBEDDED.replace(r#""activation":true"#, r#""activation":false"#);
        assert_eq!(
            core.feed_page_permission_request(tab, 7, 1, "storageAccess.request", &no_gesture)
                .as_deref(),
            Some(r#"{"granted":false}"#)
        );
        assert!(core.model().permission_prompts.is_empty());
        core.feed_page_permission_request(tab, 7, 2, "storageAccess.request", EMBEDDED);
        answer(
            &core,
            PermissionPromptKind::StorageAccess,
            PermissionDecisionAction::Block,
        );
        assert_eq!(
            core.feed_page_permission_request(tab, 7, 3, "storageAccess.request", EMBEDDED)
                .as_deref(),
            Some(r#"{"granted":false}"#)
        );
        assert!(core.model().permission_prompts.is_empty());
    }

    #[test]
    fn private_grants_stay_out_of_the_profile() {
        let (core, engine, tab) = core();
        core.state.lock().unwrap().model.private_tabs.insert(tab);
        core.feed_page_permission_request(tab, 7, 1, "storageAccess.request", EMBEDDED);
        answer(
            &core,
            PermissionPromptKind::StorageAccess,
            PermissionDecisionAction::Allow,
        );
        assert!(
            core.model()
                .site_info
                .get("https://news.example")
                .is_none_or(|info| info.storage_access.is_empty())
        );
        assert!(
            engine
                .grants
                .lock()
                .unwrap()
                .last()
                .unwrap()
                .contains(r#""private":true"#)
        );
    }

    #[test]
    fn persistent_storage_prompts_and_persists_per_site() {
        let (core, engine, tab) = core();
        let req = r#"{"origin":"https://notes.example","topLevelOrigin":"https://notes.example","secure":true,"activation":true}"#;
        assert_eq!(
            core.feed_page_permission_request(tab, 7, 1, "persistentStorage.query", req)
                .as_deref(),
            Some(r#"{"persisted":false}"#)
        );
        assert_eq!(
            core.feed_page_permission_request(tab, 7, 2, "persistentStorage.request", req),
            None
        );
        let prompt = core.model().permission_prompts[0].clone();
        assert_eq!(
            prompt.message(),
            "Allow notes.example to store data in persistent storage?"
        );
        answer(
            &core,
            PermissionPromptKind::PersistentStorage,
            PermissionDecisionAction::Allow,
        );
        assert_eq!(engine.answers.lock().unwrap().last().unwrap().2, r#"{"granted":true}"#);
        assert_eq!(
            core.feed_page_permission_request(tab, 7, 3, "persistentStorage.query", req)
                .as_deref(),
            Some(r#"{"persisted":true}"#)
        );
        assert_eq!(
            core.feed_page_permission_request(tab, 7, 4, "persistentStorage.request", req)
                .as_deref(),
            Some(r#"{"granted":true}"#)
        );
        // Private tabs always report false and never prompt.
        core.state.lock().unwrap().model.private_tabs.insert(tab);
        assert_eq!(
            core.feed_page_permission_request(tab, 7, 5, "persistentStorage.query", req)
                .as_deref(),
            Some(r#"{"persisted":false}"#)
        );
        assert_eq!(
            core.feed_page_permission_request(tab, 7, 6, "persistentStorage.request", req)
                .as_deref(),
            Some(r#"{"granted":false}"#)
        );
    }
}
