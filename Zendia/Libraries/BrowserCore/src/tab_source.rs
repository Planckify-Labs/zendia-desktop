/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Adapter boundary between the browser core and a real tab engine (such as Ladybird's Hub).

use crate::commands::{CommandError, CommandResult, MediaAction};
use crate::model::TabId;
use crate::vim_keys::FieldEdit;

/// Kind of mouse event emitted by the keyboard cursor (`PointerPad`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerEventKind {
    Move,
    Down,
    Up,
}

/// Touch gesture stage emitted alongside drag mouse events (`CAP-05`, `CAP-06`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TouchStage {
    Start,
    Move,
    End,
}

/// Single step of a hover, click, or drag path dispatched to a tab's viewport (`CAP-05`, `CAP-06`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerStep {
    pub kind: PointerEventKind,
    pub x: f64,
    pub y: f64,
    pub buttons: u8,
    pub touch: Option<TouchStage>,
    pub pause_ms: u64,
}

impl PointerStep {
    pub const fn move_to(x: f64, y: f64) -> Self {
        Self {
            kind: PointerEventKind::Move,
            x,
            y,
            buttons: 0,
            touch: None,
            pause_ms: 0,
        }
    }

    pub const fn press(x: f64, y: f64) -> Self {
        Self {
            kind: PointerEventKind::Down,
            x,
            y,
            buttons: 1,
            touch: None,
            pause_ms: 0,
        }
    }

    pub const fn release(x: f64, y: f64) -> Self {
        Self {
            kind: PointerEventKind::Up,
            x,
            y,
            buttons: 0,
            touch: None,
            pause_ms: 0,
        }
    }
}

/// Receives tab and navigation commands from the core and forwards them to the engine.
pub trait TabSource: Send + Sync {
    fn new_tab(&self, url: Option<&str>, after: Option<TabId>, activate: bool) -> CommandResult;
    fn close_tab(&self, tab_id: TabId, force: bool) -> CommandResult;
    fn activate_tab(&self, tab_id: TabId) -> CommandResult;
    fn navigate_back(&self, tab_id: TabId) -> CommandResult;
    fn navigate_forward(&self, tab_id: TabId) -> CommandResult;
    fn navigate_history(&self, tab_id: TabId, delta: i32) -> CommandResult {
        if delta < 0 {
            for _ in 0..delta.unsigned_abs() {
                self.navigate_back(tab_id)?;
            }
        } else if delta > 0 {
            for _ in 0..delta {
                self.navigate_forward(tab_id)?;
            }
        }
        Ok(())
    }
    fn navigate_history_to_step(&self, _tab_id: TabId, _step: i32) -> CommandResult {
        Ok(())
    }
    fn reload(&self, tab_id: TabId, bypass_cache: bool) -> CommandResult;
    fn stop_loading(&self, tab_id: TabId) -> CommandResult;
    fn load_url(&self, tab_id: TabId, input: &str) -> CommandResult;
    fn set_tab_muted(&self, _tab_id: TabId, _muted: bool) -> CommandResult {
        Ok(())
    }
    fn unload_tab(&self, _tab_id: TabId) -> CommandResult {
        Ok(())
    }

    /// Clicks the page at a point of its viewport, in CSS pixels, as the user's mouse would: a jump label's pick.
    fn click_at(&self, _tab_id: TabId, _x: f64, _y: f64) -> CommandResult {
        Err(CommandError::BackendUnavailable("click_at".to_string()))
    }
    /// Clicks the page at `(x, y)` in CSS pixels, holding `Ctrl` when `ctrl` is `true` (`JMP-03`).
    fn click_at_with_modifiers(&self, tab_id: TabId, x: f64, y: f64, _ctrl: bool) -> CommandResult {
        self.click_at(tab_id, x, y)
    }
    /// Dispatches a sequence of hover, press, drag, or release steps from the keyboard cursor (`CAP-05`, `CAP-06`).
    fn dispatch_pointer_steps(&self, _tab_id: TabId, _steps: &[PointerStep]) -> CommandResult {
        Ok(())
    }
    /// Edits the page's focused field for an insert mode key (`<C-w>`, `<C-u>`, `<C-h>`).
    fn edit_field(&self, _tab_id: TabId, _edit: FieldEdit) -> CommandResult {
        Err(CommandError::BackendUnavailable("edit_field".to_string()))
    }
    /// Runs a request inside the page's Automation World over the generic embedder channel.
    fn run_automation(&self, _tab_id: TabId, _request: zendia_automation::AutomationRequest) -> CommandResult {
        Ok(())
    }
    /// Propagates a site permission change from the Site Data Panel into the underlying browser engine.
    fn set_site_permission(
        &self,
        _origin: &str,
        _permission: crate::site_info::SitePermissionKind,
        _state: crate::site_info::PermissionState,
    ) -> CommandResult {
        Ok(())
    }
    /// Replaces the engine's list of hosts the content blocker skips (Tracking Protection exceptions).
    fn set_content_blocker_disabled_sites(&self, _hosts: &[String]) -> CommandResult {
        Ok(())
    }
    /// Replaces the engine's per-site autoplay rules: `(origin, policy)` with the engine's policy names
    /// (`allow-audio-and-video`, `block-audio`, `block-audio-and-video`).
    fn set_autoplay_site_filters(&self, _filters: &[(String, String)]) -> CommandResult {
        Ok(())
    }
    /// The base domain (eTLD+1) of `url`'s site and what it stores.
    fn site_data_info(&self, _url: &str) -> Option<crate::site_info::SiteDataUsage> {
        None
    }
    /// Removes the cookies and web storage of `base_domain` and its subdomains.
    /// Hands cookies imported from another browser to the engine (`zendia_import_cookies`, a JSON array of
    /// [`crate::import::ImportedCookie`]); returns how many it stored.
    /// Releases the pointer lock of the tab's page (Escape, or the window lost focus).
    fn exit_pointer_lock_for_tab(&self, _tab_id: TabId) -> CommandResult {
        Ok(())
    }

    fn import_cookies(&self, _cookies_json: &str) -> Result<usize, CommandError> {
        Ok(0)
    }

    fn clear_site_data(&self, _base_domain: &str) -> CommandResult {
        Ok(())
    }
    /// Starts or updates find-in-page on `tab_id`.
    fn find_in_page(&self, _tab_id: TabId, _query: &str) -> CommandResult {
        Ok(())
    }
    /// Starts or updates find-in-page with case-sensitivity and highlight-all options (`NAV-09`).
    fn find_in_page_with_options(
        &self,
        tab_id: TabId,
        query: &str,
        _case_sensitive: bool,
        _highlight_all: bool,
        _whole_words: bool,
    ) -> CommandResult {
        self.find_in_page(tab_id, query)
    }
    /// Steps to the next or previous find-in-page match (`n` / `N`).
    fn find_in_page_step(&self, _tab_id: TabId, _backwards: bool) -> CommandResult {
        Ok(())
    }
    /// Ends find-in-page highlighting on `tab_id`.
    fn find_in_page_end(&self, _tab_id: TabId) -> CommandResult {
        Ok(())
    }
    // Context menu, select dropdown, and zoom actions routed to the engine when supported.
    fn inspect_element(&self, _tab_id: TabId) -> CommandResult {
        Err(CommandError::BackendUnavailable("inspect_element".to_string()))
    }
    /// Copies the image the page's context menu was opened on: the page puts its pixels on the clipboard.
    fn copy_context_menu_image(&self, _tab_id: TabId) -> CommandResult {
        Err(CommandError::BackendUnavailable("copy_context_menu_image".to_string()))
    }
    fn cut_selection(&self, _tab_id: TabId) -> CommandResult {
        Err(CommandError::BackendUnavailable("cut_selection".to_string()))
    }
    fn copy_selection(&self, _tab_id: TabId) -> CommandResult {
        Err(CommandError::BackendUnavailable("copy_selection".to_string()))
    }
    fn paste(&self, _tab_id: TabId, _match_style: bool) -> CommandResult {
        Err(CommandError::BackendUnavailable("paste".to_string()))
    }
    fn select_all(&self, _tab_id: TabId) -> CommandResult {
        Err(CommandError::BackendUnavailable("select_all".to_string()))
    }
    fn view_source(&self, _tab_id: TabId) -> CommandResult {
        Err(CommandError::BackendUnavailable("view_source".to_string()))
    }
    fn replace_misspelling(&self, _tab_id: TabId, _replacement: &str) -> CommandResult {
        Err(CommandError::BackendUnavailable("replace_misspelling".to_string()))
    }
    fn ignore_misspelling(&self, _tab_id: TabId, _word: &str) -> CommandResult {
        Err(CommandError::BackendUnavailable("ignore_misspelling".to_string()))
    }
    fn learn_misspelling(&self, _tab_id: TabId, _word: &str) -> CommandResult {
        Err(CommandError::BackendUnavailable("learn_misspelling".to_string()))
    }
    fn media_action(&self, _tab_id: TabId, _action: MediaAction) -> CommandResult {
        Err(CommandError::BackendUnavailable("media_action".to_string()))
    }
    fn select_dropdown_choose(&self, _tab_id: TabId, _item_id: Option<u32>) -> CommandResult {
        Err(CommandError::BackendUnavailable("select_dropdown_choose".to_string()))
    }
    fn zoom_in(&self, _tab_id: TabId) -> CommandResult {
        Err(CommandError::BackendUnavailable("zoom_in".to_string()))
    }
    fn zoom_out(&self, _tab_id: TabId) -> CommandResult {
        Err(CommandError::BackendUnavailable("zoom_out".to_string()))
    }
    fn zoom_reset(&self, _tab_id: TabId) -> CommandResult {
        Err(CommandError::BackendUnavailable("zoom_reset".to_string()))
    }
    /// The registrable domain of `host` by the public suffix list (`news.bbc.co.uk` → `bbc.co.uk`), when known.
    fn base_domain(&self, _host: &str) -> Option<String> {
        None
    }
    /// Sends the page the user's answer to `dialog` (`page_dialog.rs`).
    fn answer_page_dialog(
        &self,
        _dialog: &crate::page_dialog::PageDialog,
        _answer: &crate::page_dialog::PageDialogAnswer,
    ) -> CommandResult {
        Ok(())
    }
    /// Gives the engine the answer to an HTTP login it asked for (`http_auth::engine_answer`).
    fn answer_http_auth(&self, _view_id: u64, _answer_id: u64, _answer: &str) {}
    /// Gives the engine the answer to what a document asked the browser for (`zendia_page_request`: a share, a
    /// protocol handler, storage access, ...), as JSON.
    fn answer_page_request(&self, _view_id: u64, _answer_id: u64, _answer: &str) {}
    /// Tells the engine what links of schemes sites handle open with (`ProtocolHandlers::engine_json`).
    fn set_protocol_handlers(&self, _json: &str) {}
    /// Tells the engine which embedded sites may use their own cookies under which top-level sites.
    fn set_storage_access_grants(&self, _json: &str) {}
    /// The user allowed a page to share a screen or window (`getDisplayMedia()`): ask the desktop what to share (or
    /// open the already-chosen `target_id` on Windows), hand it to the engine for the tab, and answer the page's
    /// request (`answer_page_request`).
    fn start_display_capture(&self, _tab_id: TabId, view_id: u64, answer_id: u64, _target_id: Option<&str>) {
        self.answer_page_request(view_id, answer_id, r#"{"granted":false}"#);
    }
    /// Stops every plugin, reads the plugins folder again and starts the plugins that are on (Reload Plugins).
    fn reload_plugins(&self) {}
    /// Runs a command a plugin registered (`plugin.run`), in the plugin's host.
    fn run_plugin_command(&self, _plugin_id: &str, _name: &str, _args: &[(String, String)]) {}
    /// The plugins changed (enabled, disabled, removed, restarted): the UI process starts and stops their hosts.
    fn plugins_changed(&self, _plugins_enabled: bool, _plugins: &[crate::modules::PluginInfo], _restart: Option<&str>) {
    }
    /// The user allowed a camera or microphone prompt with this device chosen (`PermissionPromptDevice::id`): the engine
    /// opens it for the page. Called before `answer_permission_prompt`.
    fn choose_permission_prompt_device(&self, _view_id: u64, _answer_id: u64, _device_id: &str) {}
    /// The user answered whether a site that subscribes to push (`PushManager.subscribe()`) may show notifications:
    /// subscribe, or refuse the Hub's request `answer_id`.
    fn continue_push_subscribe(&self, _answer_id: u64, _details_json: &str, _allowed: bool) {}
    /// Asks the engine for the passkeys it keeps; it answers with `feed_stored_passkeys`.
    fn load_passkeys(&self) {}
    /// Asks the engine to remove a passkey it keeps (by credential id); it answers with the list after it.
    fn remove_passkey(&self, _id: &str) {}
    /// Gives the engine the user's answer in a passkey ceremony (`passkeys.rs`).
    fn answer_passkey(&self, _view_id: u64, _answer: crate::passkeys::PasskeyEngineAnswer) {}
    /// Tells the page the open colour picker's colour is now `rgba`.
    fn update_color_picker(&self, _tab_id: TabId, _rgba: [u8; 4]) -> CommandResult {
        Ok(())
    }
    fn open_url_in_new_tab(&self, tab_id: TabId, url: &str, activate: bool) -> CommandResult {
        self.new_tab(Some(url), Some(tab_id), activate)
    }
    /// Reports to the engine that web notification `id` is now shown on screen.
    fn notification_shown(&self, _id: u64) {}
    /// Reports to the engine that web notification `id` could not be displayed.
    fn notification_failed(&self, _id: u64) {}
    /// Reports to the engine that the user clicked web notification `id`.
    fn notification_clicked(&self, _id: u64) {}
    /// Reports to the engine that web notification `id` closed (`by_user` = user dismissed it).
    fn notification_closed(&self, _id: u64, _by_user: bool) {}
    /// Sends the user's answer to a pending permission prompt (`ViewAnswerPermissionRequest`).
    fn answer_permission_prompt(
        &self,
        _view_id: u64,
        _answer_id: u64,
        _outcome: crate::permissions::PermissionAnswerOutcome,
    ) {
    }
    /// Reports to the engine that a pending permission prompt was displayed on screen (`ViewDidShowPermissionPrompt`).
    fn did_show_permission_prompt(&self, _view_id: u64, _answer_id: u64) {}
    /// Updates the engine's global policy ("block" vs "ask") for new requests of `permission`.
    fn set_permission_policy(
        &self,
        _permission: crate::site_info::SitePermissionKind,
        _block_new: bool,
    ) -> CommandResult {
        Ok(())
    }
    /// Stops active device capture or location watching on `tab_id` (for the sharing card / address bar stop button).
    fn stop_tab_device_sharing(&self, _tab_id: TabId) {}
    /// Mutes or unmutes the live microphone (`is_camera == false`) or camera (`is_camera == true`) capture stream on
    /// `tab_id` without ending the MediaStreamTrack.
    fn set_tab_capture_muted(&self, _tab_id: TabId, _is_camera: bool, _muted: bool) {}

    // Developer tools, Task Manager, debug switches, page behaviour overrides, undo/redo, crash reports, and suggestions.
    fn toggle_devtools_enabled(&self) -> CommandResult {
        Ok(())
    }
    fn launch_devtools_client(&self, _active_tab_id: Option<TabId>) -> CommandResult {
        Ok(())
    }
    fn request_process_snapshots(&self) -> CommandResult {
        Ok(())
    }
    fn terminate_process(&self, _pid: i64) -> CommandResult {
        Ok(())
    }
    fn set_shows_line_box_borders(&self, _enabled: bool) -> CommandResult {
        Ok(())
    }
    fn set_shows_caret_hit_test_debug_overlay(&self, _enabled: bool) -> CommandResult {
        Ok(())
    }
    fn set_shows_compositor_layers(&self, _enabled: bool) -> CommandResult {
        Ok(())
    }
    fn set_shows_tab_performance_monitor(&self, _enabled: bool) -> CommandResult {
        Ok(())
    }
    fn compositor_layer_set_hidden(&self, _tab_id: TabId, _layer_id: u64, _hidden: bool) -> CommandResult {
        Ok(())
    }
    fn compositor_layer_set_selected(&self, _tab_id: TabId, _layer_ids: &[u64]) -> CommandResult {
        Ok(())
    }
    fn compositor_layer_set_hovered(&self, _tab_id: TabId, _layer_id: Option<u64>) -> CommandResult {
        Ok(())
    }
    fn compositor_layer_show_only(&self, _tab_id: TabId, _layer_ids: &[u64]) -> CommandResult {
        Ok(())
    }
    fn compositor_layer_show_all(&self, _tab_id: TabId) -> CommandResult {
        Ok(())
    }
    fn compositor_layer_reset_raster_counts(&self, _tab_id: TabId) -> CommandResult {
        Ok(())
    }
    fn debug_dump(&self, _tab_id: Option<TabId>, _kind: crate::devtools::DebugDumpKind) -> CommandResult {
        Ok(())
    }
    fn debug_collect_garbage(&self, _tab_id: TabId) -> CommandResult {
        Ok(())
    }
    fn debug_report_leaked_documents(&self, _tab_id: TabId) -> CommandResult {
        Ok(())
    }
    fn debug_crash_current_page(&self, _tab_id: TabId) -> CommandResult {
        Ok(())
    }
    fn debug_crash_compositor(&self) -> CommandResult {
        Ok(())
    }
    fn set_user_agent(&self, _user_agent: &str) -> CommandResult {
        Ok(())
    }
    fn set_navigator_compatibility_mode(&self, _mode: crate::devtools::NavigatorCompatMode) -> CommandResult {
        Ok(())
    }
    fn set_scripting_enabled(&self, _enabled: bool) -> CommandResult {
        Ok(())
    }
    fn set_blocks_pop_ups(&self, _enabled: bool) -> CommandResult {
        Ok(())
    }
    fn set_preferred_contrast(&self, _contrast: crate::devtools::PreferredContrast) -> CommandResult {
        Ok(())
    }
    fn set_preferred_motion(&self, _motion: crate::devtools::PreferredMotion) -> CommandResult {
        Ok(())
    }
    fn undo(&self, _tab_id: TabId) -> CommandResult {
        Ok(())
    }
    fn redo(&self, _tab_id: TabId) -> CommandResult {
        Ok(())
    }
    fn request_search_suggestions(&self, _engine_name: &str, _query: &str) -> Option<u64> {
        None
    }
    fn cancel_search_suggestions(&self, _request_id: u64) -> CommandResult {
        Ok(())
    }
    fn sync_search_engine_settings(
        &self,
        _engine: &crate::address_bar::SearchEngine,
        _custom_engines: &[crate::address_bar::SearchEngine],
        _suggestions_enabled: bool,
    ) -> CommandResult {
        Ok(())
    }
    fn submit_crash_report(
        &self,
        _tab_id: Option<TabId>,
        _file_path: &std::path::Path,
        _description: &str,
        _website: Option<&str>,
    ) -> CommandResult {
        Ok(())
    }
    fn cancel_report_submission(&self, _tab_id: Option<TabId>) -> CommandResult {
        Ok(())
    }
    fn request_website_issue_report(&self, _tab_id: TabId) -> CommandResult {
        Ok(())
    }
    fn submit_webcompat_report(
        &self,
        _tab_id: TabId,
        _website: &str,
        _description: &str,
        _diagnostics: &str,
    ) -> CommandResult {
        Ok(())
    }
    /// Dispatches a media session control (`play/pause`, `seek`, `previous`, `next`, `dismiss`, `mute`, `pip`)
    /// to `tab_id` via Hub `media_session_action` (when it owns the global session) or the Automation World.
    fn media_session_control(&self, _tab_id: TabId, _control: crate::media::MediaControl) -> CommandResult {
        Ok(())
    }
    /// Enters or exits Picture-in-Picture on `tab_id` (optionally targeting `video_ref`).
    fn pip_toggle_for_tab(&self, _tab_id: TabId, _video_ref: Option<u64>, _auto_pip: bool) -> CommandResult {
        Ok(())
    }
    /// Tells the Hub that the Picture-in-Picture window closed.
    fn pip_close(&self, _pip_view_id: u64, _video_keeps_playing: bool) -> CommandResult {
        Ok(())
    }
    /// Opens a new tab targeted at a specific browser window (normal, blank, or private).
    fn new_tab_in_window(
        &self,
        _window_id: crate::model::WindowId,
        url: Option<&str>,
        after: Option<TabId>,
        activate: bool,
        _is_private: bool,
    ) -> CommandResult {
        self.new_tab(url, after, activate)
    }
    /// Immediately closes a tab's backing view without prompting `beforeunload` (used after window/quit preflight passed).
    fn close_tab_immediately(&self, tab_id: TabId) -> CommandResult {
        self.close_tab(tab_id, true)
    }
    /// Starts an async `beforeunload` close preflight on `tab_id` for `request_id`; returns `false` if the tab has no
    /// live view and may close immediately.
    fn request_close_preflight(&self, _tab_id: TabId, _request_id: u64) -> bool {
        false
    }
    /// Resets the engine's private browsing session (cookies, storage, cache) when the last private window closes.
    fn reset_private_browsing_session(&self) {}
    /// Synchronously captures a hex-encoded `WebView::SessionHistorySnapshot` for `tab_id`, if backed by a live view.
    fn session_history_snapshot_hex(&self, _tab_id: TabId) -> Option<String> {
        None
    }
    /// Registers a persisted hex-encoded `WebView::SessionHistorySnapshot` to be restored when `tab_id` next loads.
    fn set_restored_session_history_hex(&self, _tab_id: TabId, _snapshot_hex: String) {}
    /// Applies a Picture-in-Picture player control (`play/pause`, `seek`, `volume`, `speed`, `subtitles`) to the source video.
    fn pip_control(
        &self,
        _owner_tab_id: TabId,
        _pip_view_id: u64,
        _action: crate::pip::PipControlAction,
    ) -> CommandResult {
        Ok(())
    }
    /// Tells the engine whether `view_id`'s viewport is now fullscreen (`view_set_is_fullscreen`).
    fn set_view_is_fullscreen(&self, _view_id: u64, _is_fullscreen: bool) {}
    /// Tells the engine to exit DOM fullscreen for `view_id` (`view_exit_fullscreen`).
    fn exit_view_fullscreen(&self, _view_id: u64) {}
    /// Denies a page's fullscreen request for `view_id` (`view_deny_fullscreen_window`).
    fn deny_view_fullscreen_window(&self, _view_id: u64) {}
    /// Reads the engine's current settings JSON synchronously (`zendia_engine_settings`).
    fn read_engine_settings(&self) -> Option<String> {
        None
    }
    /// Updates one engine setting (`dnsSettings`, `globalPrivacyControl`, `contentBlockerEnabled`,
    /// `contentBlockerEnabledForSite`) via `zendia_set_engine_setting`.
    fn set_engine_setting(&self, _name: &str, _value_json: &str) -> CommandResult {
        Ok(())
    }
    /// Requests browsing data disk usage estimate since `since_ms` (`<= 0` for everything) via
    /// `zendia_estimate_browsing_data`.
    fn estimate_browsing_data(&self, _request_id: u64, _since_ms: i64) -> CommandResult {
        Ok(())
    }
    /// Requests engine browsing data clearing via `zendia_clear_browsing_data`.
    fn clear_browsing_data(&self, _request_id: u64, _options_json: &str) -> CommandResult {
        Ok(())
    }
}

/// Incremental field updates pushed into the core by a [`TabSource`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TabUpdate {
    pub title: Option<String>,
    pub url: Option<String>,
    pub is_loading: Option<bool>,
    pub can_navigate_back: Option<bool>,
    pub can_navigate_forward: Option<bool>,
    pub can_undo: Option<bool>,
    pub can_redo: Option<bool>,
    pub is_node_picker_active: Option<bool>,
    pub is_audible: Option<bool>,
    pub is_muted: Option<bool>,
    pub closing: Option<bool>,
    /// `Some(None)` clears the favicon, as a new document does.
    pub favicon_image: Option<Option<crate::model::FaviconImage>>,
}
