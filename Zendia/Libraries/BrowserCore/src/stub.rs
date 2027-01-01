/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! In-memory stub backend implementing [`BrowserCore`] with sample data and an optional [`TabSource`] hook.
//!
//! When attached to Ladybird's Hub, real tabs and navigation commands pass through the [`TabSource`] adapter while
//! spaces, library entries, agents, web chat sites, service states, and built-in contributions come from sample data.
//! Without a [`TabSource`] (such as in the UI gallery or headless tests), tabs also come from sample data.

use crate::BrowserCore;
use crate::address_bar::{SearchEngine, builtin_palette_entries, resolve_navigation_url};
use crate::agent_source::AgentSource;
use crate::commands::{Command, CommandDescriptor, CommandError, CommandResult, builtin_command_descriptors};
use crate::contributions::{
    ContributionId, ContributionSource, Contributions, SidePanelEntry, SidePanelId, SidePanelLayout, SidePanelSide,
    ToolbarArea, ToolbarItem, ToolbarItemKind, ToolbarPlacement, ToolbarPlacementRules,
};
use crate::download_source::DownloadSource;
use crate::events::{Event, EventBus, Subscription, ViewRequest};
use crate::extension_source::ExtensionSource;
use crate::input_state::StatuslineSettings;
use crate::menus::builtin_menu_entries;
use crate::model::{
    Agent, AgentId, Bookmark, BookmarkId, BrowserModel, ChatSiteId, Conversation, ConversationId, ConversationStatus,
    ConversationStep, Download, DownloadId, DownloadStatus, Essential, Folder, FolderId, HistoryEntry, HistoryEntryId,
    InputMode, LayoutSettings, MAX_FOLDER_DEPTH, MediaSession, ModelEffort, ModelId, ModelInfo, NotificationId,
    PinnedTab, ServiceId, ServiceState, ServiceStatus, SidebarNotification, SidebarNotificationLink, SidebarSide,
    Space, SpaceGradient, SpaceId, SplitDirection, SplitGroup, SplitGroupId, StepId, StepKind, StepStatus, Tab, TabId,
    TabKind, TabMoveTarget, ThemeOverrides, ThemeScheme, ThemeSettings, ToolbarLayout, WhichKeyState, Window, WindowId,
};
use crate::page_load::{LoadOutcome, LoadPhase, PageLoad};
use crate::picker::{PickerRequest, PickerRequestId};
use crate::region::RegionCapture;
use crate::site_info::{
    PermissionState, SiteDataSummary, SiteInfo, SitePermission, SitePermissionKind, origin_for_url,
};
use crate::sync_source::SyncSource;
use crate::tab_source::{TabSource, TabUpdate};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

mod agent;
mod archives;
mod background_tabs;
mod bookmark_changes;
mod chrome_actions;
mod debrid;
mod default_browser;
mod devtools;
mod dnd;
mod drm;
mod import;
mod outside;
pub use outside::{HANDOVER_SCHEME, handover_address, parse_handover, parse_show, show_address};
mod autofill;
mod download_prefs;
mod focus;
mod fullscreen;
mod grabber;
mod input_state;
mod library_media;
mod managing;
mod media;
mod notifications;
pub use media::MediaPlaybackUpdate;
mod confirm;
mod http_auth;
mod onboarding;
mod page_actions;
mod page_dialogs;
mod page_layouts;
mod page_permissions;
mod passkeys;
mod passwords;
mod permissions;
mod pickers;
mod print;
mod privacy;
mod profiles;
mod reader;
mod search_engines;
pub mod settings_modules;
mod shortcuts;
mod spellcheck;
mod split_actions;
mod sync;
mod tab_actions;
mod tab_selection;
mod torrents;
mod translation;
mod web_share;
pub use translation::TranslationHubSink;
mod updater;
pub use updater::UpdateRestartHook;
mod video;
mod video_button;
mod vim;
mod windows;
mod yank_webchat_actions;

pub use agent::{AGENT_PANEL_ID, AGENTS_PANEL_ID, build_rich_sample_conversation, sample_declared_agent_page};

const MAX_ESSENTIALS: usize = 12;

thread_local! {
    /// The window whose view invoked the command running on this thread, if any.
    static INVOKING_WINDOW: Cell<Option<WindowId>> = const { Cell::new(None) };
}

/// Sets [`INVOKING_WINDOW`] for one command and restores the previous value when dropped, so nested commands keep
/// their caller's window and a panic does not leak it into the next command.
struct InvokingWindowScope(Option<WindowId>);

impl InvokingWindowScope {
    fn enter(window: WindowId) -> Self {
        Self(INVOKING_WINDOW.replace(Some(window)))
    }
}

impl Drop for InvokingWindowScope {
    fn drop(&mut self) {
        INVOKING_WINDOW.set(self.0);
    }
}

/// One removal the bookmark manager can undo: the folders and bookmarks it took, each with the place it held.
#[derive(Clone, Debug)]
struct RemovedBookmarks {
    folders: Vec<(usize, crate::model::BookmarkFolder)>,
    bookmarks: Vec<(usize, Bookmark)>,
}

/// How many removals `bookmark.restore` can still undo.
const REMOVED_BOOKMARKS_KEPT: usize = 16;

/// The first id of restored tabs, above any Hub view id.
const RESTORED_TAB_IDS: u64 = 1 << 40;

struct StubState {
    model: BrowserModel,
    next_tab_id: u64,
    next_folder_id: u64,
    next_split_id: u64,
    next_conversation_id: u64,
    next_step_id: u64,
    next_download_id: u64,
    downloads_loaded_from_store: bool,
    startup_resume_downloads: Vec<Download>,
    debug_input_step: usize,
    /// The last tab opened, so a command that opens a tab through the engine can find it.
    last_opened_tab: Option<TabId>,
    suppress_bg_tab_toast: bool,
    /// The box of the last link (or element) pressed on each page, which a Glance opened from its menu grows out of
    /// (Zen's `lastLinkClickData`).
    glance_link_boxes: BTreeMap<TabId, crate::split::GlanceOrigin>,
    /// Tabs a pinned tab or Essential opened, waiting for their address to decide whether they are a Glance:
    /// `(opener, activate)`.
    glance_candidates: BTreeMap<TabId, (TabId, bool)>,
    last_toast_id: u64,
    registered_pickers: BTreeMap<PickerRequestId, PickerRequest>,
    active_picker: Option<PickerRequest>,
    last_region_capture: Option<RegionCapture>,
    pending_region_target: crate::region::RegionCaptureTarget,
    live_mode: bool,
    last_session: Option<crate::session::SessionSnapshot>,
    /// The previous run's session file, deflate-compressed JSON for `session.restore` when the start didn't restore it.
    last_session_file: Option<Vec<u8>>,
    /// The spaces that the start made of those in `last_session_file`, in their order; `None` once deleted.
    last_session_spaces: Vec<Option<SpaceId>>,
    session_restored: bool,
    is_private: bool,
    user_customized_compact: bool,
    popup_keyboard_until_ms: Option<u64>,
    user_keymap_json: Option<String>,
    vim: vim::VimState,
    captcha_watch: crate::captcha::CaptchaWatchService,
    /// Where the core's own site permission decisions persist (`site-settings.json`); `None` keeps them in memory.
    site_store_path: Option<std::path::PathBuf>,
    /// The rules page dialogs follow per tab (blocking, suppression while closing).
    page_dialog_rules: crate::page_dialog::PageDialogs,
    /// Numbers the passkey prompts' steps (`passkeys.rs`).
    passkey_seq: u64,
    /// The session's HTTP logins and the requests waiting for one (`http_auth.rs`).
    http_auth: http_auth::HttpAuthState,
    web_share: web_share::WebShareState,
    page_permissions: page_permissions::PagePermissionState,
    /// The Picture-in-Picture view about to open that shows a document (`feed_document_pip_pending`).
    document_pip_pending: Option<u64>,
    /// The keys each view's page locked (`navigator.keyboard.lock()`), held while the page is fullscreen.
    keyboard_lock_requests: std::collections::HashMap<u64, Vec<String>>,
    /// Counts the print dialog's renders; the settings it closed with, for the next one; its last sheet count.
    print_job: u64,
    print_settings: Option<crate::print::PrintSettings>,
    print_last_sheets: Option<usize>,
    /// The password manager's store and what pages' login forms reported.
    logins_runtime: passwords::LoginsRuntime,
    /// The browsing history in the profile; `None` keeps the model's history in memory only (gallery, tests).
    history_store: Option<crate::history_store::HistoryStore>,
    /// Addresses, cards, form history and the focused form field.
    autofill_runtime: autofill::AutofillRuntime,
    /// Active `chrome.privacy.services.*` overrides set by enabled WebExtensions (never persisted to settings.json).
    extension_privacy_overrides: crate::modules::ExtensionPrivacyOverrides,
    /// Where bookmarks persist (`bookmarks.json`); `None` keeps them in memory.
    bookmark_store_path: Option<std::path::PathBuf>,
    /// What `bookmark.remove` and `bookmark.folder.remove` took away, newest last, for `bookmark.restore`.
    removed_bookmarks: Vec<RemovedBookmarks>,
    /// Autoplay site rules from the engine that name no origin the core can key (set in `about:settings` as a bare
    /// host, for instance). They are sent back untouched with every change.
    autoplay_passthrough: Vec<(String, String)>,
    /// Where the download preferences persist (`downloads/download-prefs.json`); `None` keeps them in memory.
    download_prefs_path: Option<std::path::PathBuf>,
    next_network_test_id: u64,
    /// Engine downloads handed to Ladybird after a bot check, waiting for the Hub to report the browser's download of
    /// the same URL so that it continues the same row.
    browser_handoffs: Vec<(String, DownloadId)>,
    /// Request ids of the torrent add dialog's metadata reads.
    next_torrent_request_id: u64,
    /// `<profile>/downloads/rss.json`.
    rss_path: Option<std::path::PathBuf>,
    /// `<profile>/downloads/queues.json`.
    queues_path: Option<std::path::PathBuf>,
    /// Request ids of the add dialog's probes.
    next_add_request_id: u64,
    /// A web page from the add dialog handed to yt-dlp: the panel's request, and the dialog to bring back when
    /// yt-dlp finds no video there.
    /// The last video under the pointer: its button stays up while the pointer is on it, after the page has
    /// reported the pointer gone from the video.
    last_media_hover: Option<crate::downloads::video::MediaHover>,
    /// Video panels that already looked for a newer yt-dlp after a failure, and the one waiting for it.
    update_retried: std::collections::HashSet<u64>,
    retry_after_update: Option<u64>,
    /// The button's look-ups: request metadata, targets already looked up, and a press waiting for its look-up
    /// (target URL, and the pick: none for the best).
    button_requests: std::collections::HashMap<u64, video_button::ButtonRequest>,
    button_cache: std::collections::HashMap<String, crate::downloads::video::ButtonLookup>,
    button_pending: Option<(String, Option<String>)>,
    /// Why a page's last look-up failed (kept for the agents' tools, which ask again later).
    button_failed: std::collections::HashMap<String, String>,
    /// Helpers installed by themselves this session (each is tried once at startup).
    auto_install_tried: std::collections::HashSet<String>,
    /// Debrid account checks waiting for their answer.
    debrid_checks: std::collections::HashMap<u64, debrid::DebridCheck>,
    /// Panels whose yt-dlp failure waits for gallery-dl's answer: request, and yt-dlp's message.
    gallery_checks: std::collections::HashMap<u64, String>,
    /// Many rows are being added at once (a playlist): the queues are looked at when they are all in.
    adding_batch: bool,
    /// Videos whose download button was hidden: tab, and the file or page it plays.
    video_button_hidden: Vec<(crate::model::TabId, String)>,
    video_fallback: Option<(
        u64,
        Box<crate::downloads::add::AddDialogState>,
        Box<crate::downloads::add::ProbeInfo>,
    )>,
    /// What each of the grabber's server requests is for.
    grabber_requests: std::collections::HashMap<u64, crate::downloads::grabber_requests::GrabRequest>,
    /// When the scheduler last looked (Unix seconds).
    scheduler_checked_at: u64,
    /// The library is open (the view says so); toasts about downloads then stay quiet.
    library_open: bool,
    /// Queue of active and held web notifications (Web Notifications API).
    notification_queue: crate::notifications::NotificationQueue,
    /// Last user interaction (click or key press) per tab for Firefox's notification prompt user-activation rule.
    tab_last_interaction: BTreeMap<TabId, std::time::Instant>,
    /// Deferred DevTools launch / inspect requested while DevTools was starting up.
    pending_devtools_action: Option<devtools::PendingDevToolsAction>,
    /// Active remote search suggestion request in flight through Hub.
    in_flight_suggestions: Option<devtools::InFlightSuggestions>,
    /// Tabs where the user deliberately closed a PiP window, suppressing auto-PiP on tab switch.
    pip_auto_suppressed_tabs: std::collections::HashSet<TabId>,
    /// Next unique [`MediaSessionId`] assigned to a live playing tab.
    next_media_session_id: u64,
    /// Per-tab generation counter for Zen's 1 s media-card confirmation timer.
    media_confirm_gen: std::collections::HashMap<TabId, u64>,
    /// In-flight window-close or app-quit `beforeunload` preflight state machine.
    pending_close_preflight: Option<windows::PendingClosePreflight>,
    /// Monotonic request id passed to Hub's `view_request_close_preflight`.
    next_close_preflight_id: u64,
    /// Order in which undoable tabs and windows were closed (for `Ctrl+Shift+T` restore-last-closed).
    closed_kind_stack: Vec<crate::windows::ClosedItemKind>,
    /// Persistent local Sync GUIDs, change counters, and tombstones (`<profile>/sync-ids.json`).
    sync_ids: crate::sync::SyncIdIndex,
    sync_ids_path: Option<std::path::PathBuf>,
    /// Optional `(config_root, data_root)` override for profile registry commands (used by isolated tests).
    profile_registry_roots: Option<(std::path::PathBuf, std::path::PathBuf)>,
    /// Whether some window of this browser came to the front before.
    was_window_used: bool,
    /// Whether the last session is back, or there was none: until then it would take the place of a colour set here.
    has_its_spaces: bool,
    /// Release metadata from the most recent update check, awaiting download.
    available_release: Option<crate::updater::AvailableRelease>,
    /// Verified, staged update waiting for restart-and-apply.
    prepared_update: Option<crate::updater::PreparedInstall>,
    /// Memory-only Reader View scroll offsets keyed by article URL (never written to disk; skipped for private tabs).
    reader_scroll_positions: std::collections::HashMap<String, f64>,
    /// Timestamp when the active Narrate paragraph began speaking on each tab (for Firefox's 2000ms Back threshold).
    narrate_started_at: std::collections::HashMap<TabId, std::time::Instant>,
    /// Monotonic counter for TTS utterance correlation.
    next_utterance_id: u64,
    /// In-flight shutdown clear request id (used to remove `pending_clear_on_exit.json` once Hub confirms completion).
    pending_shutdown_clear_request_id: Option<u64>,
    /// Hosts for which the translation auto-popup has already opened once during this session.
    translation_offered_hosts: std::collections::HashSet<String>,
    /// Memory-only "Never translate this site" origins added from private tabs (never written to disk).
    private_never_translate_sites: std::collections::HashSet<String>,
    /// Optional profile directory where `translations.json` is persisted.
    translation_profile_dir: Option<std::path::PathBuf>,
    /// Pending re-translation after reloading an already-translated tab to switch target language.
    translation_pending_retranslate: std::collections::HashMap<TabId, (Option<String>, String, String)>,
}

impl StubState {
    pub(super) fn effective_passwords_remember(&self) -> bool {
        self.model.settings.passwords_remember
            && self.extension_privacy_overrides.password_saving_enabled.unwrap_or(true)
    }

    pub(super) fn effective_passwords_autofill(&self) -> bool {
        self.model.settings.passwords_autofill
            && self.extension_privacy_overrides.password_saving_enabled.unwrap_or(true)
    }

    pub(super) fn effective_passwords_generate(&self) -> bool {
        self.model.settings.passwords_generate
            && self.extension_privacy_overrides.password_saving_enabled.unwrap_or(true)
    }

    pub(super) fn effective_autofill_addresses(&self) -> bool {
        self.model.settings.autofill_addresses
            && self.extension_privacy_overrides.autofill_enabled.unwrap_or(true)
            && self
                .extension_privacy_overrides
                .autofill_address_enabled
                .unwrap_or(true)
    }

    pub(super) fn effective_autofill_cards(&self) -> bool {
        self.model.settings.autofill_cards
            && self.extension_privacy_overrides.autofill_enabled.unwrap_or(true)
            && self.extension_privacy_overrides.autofill_card_enabled.unwrap_or(true)
    }

    pub(super) fn effective_form_history(&self) -> bool {
        self.model.settings.history_mode != crate::privacy::HistoryMode::NeverRemember
            && self.model.settings.form_history
            && self.extension_privacy_overrides.autofill_enabled.unwrap_or(true)
    }
}

type ClipboardReader = Arc<dyn Fn() -> Option<String> + Send + Sync>;

/// Stub [`BrowserCore`] backend used during the Freya UI port until the real command registry lands.
pub struct StubBackend {
    state: Mutex<StubState>,
    tab_source: Mutex<Option<Arc<dyn TabSource>>>,
    extension_source: Mutex<Option<Arc<dyn ExtensionSource>>>,
    agent_source: Mutex<Option<Arc<dyn AgentSource>>>,
    download_source: Mutex<Option<Arc<dyn DownloadSource>>>,
    sync_source: Mutex<Option<Arc<dyn SyncSource>>>,
    secret_store: Mutex<Option<Arc<dyn crate::download_prefs::SecretStore>>>,
    clipboard_reader: Mutex<Option<ClipboardReader>>,
    notification_backend: Mutex<Option<Arc<dyn crate::notifications::NotificationBackend>>>,
    devtools_launcher: Mutex<Option<crate::devtools::DevToolsClientLauncher>>,
    wake_lock: Arc<crate::wake_lock::WakeLockCoordinator>,
    mpris: Arc<crate::mpris::MprisCoordinator>,
    default_browser_backend: Mutex<Arc<dyn crate::default_browser::DefaultBrowserBackend>>,
    default_browser_status_sink: Mutex<Option<default_browser::DefaultBrowserStatusSink>>,
    spellcheck_backend: Mutex<Arc<dyn crate::spellcheck::SpellCheckBackend>>,
    translator_backend: Mutex<Arc<dyn crate::translation::TranslatorBackend>>,
    translation_hub_sink: Mutex<Option<Arc<dyn translation::TranslationHubSink>>>,
    import_environment: Mutex<Option<crate::import::ImportEnvironment>>,
    update_backend: Mutex<Arc<dyn crate::updater::UpdateBackend>>,
    update_restart_hook: Mutex<Option<updater::UpdateRestartHook>>,
    tts_backend: Mutex<Arc<dyn crate::tts::TtsBackend>>,
    bus: EventBus,
}

impl Default for StubBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl StubState {
    /// A space was deleted. Another one can get its id, and the last session's tabs don't belong there.
    fn forget_last_session_space(&mut self, space_id: SpaceId) {
        for space in &mut self.last_session_spaces {
            if *space == Some(space_id) {
                *space = None;
            }
        }
    }

    /// Allocates an id for an unloaded tab (restored, imported, or synced) above any sequential Hub view id.
    pub(super) fn alloc_unloaded_tab_id(&mut self) -> TabId {
        let mut id = self.next_tab_id.max(RESTORED_TAB_IDS);
        while self.model.tabs.iter().any(|t| t.id.0 == id) || self.model.unloaded_tabs.contains(&TabId(id)) {
            id += 1;
        }
        self.next_tab_id = id + 1;
        TabId(id)
    }
}

impl StubBackend {
    /// Allocates a guaranteed-unique `TabId` for a tab that does not yet have a Hub view
    /// (such as a lazy empty `about:newtab` tab).
    pub fn allocate_lazy_tab_id(&self) -> TabId {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .alloc_unloaded_tab_id()
    }

    /// Returns `TabId(view_id)` when it does not collide with any existing or unloaded tab, otherwise allocates a
    /// guaranteed-unique id above `RESTORED_TAB_IDS`.
    pub fn allocate_tab_id_for_view(&self, view_id: u64) -> TabId {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let candidate = TabId(view_id);
        let collides =
            state.model.tabs.iter().any(|t| t.id == candidate) || state.model.unloaded_tabs.contains(&candidate);
        if collides {
            state.alloc_unloaded_tab_id()
        } else {
            state.next_tab_id = state.next_tab_id.max(view_id.saturating_add(1));
            candidate
        }
    }

    /// Creates a standalone stub pre-populated with sample tabs and sample data for every surface.
    pub fn new() -> Self {
        Self::from_model(sample_model(true))
    }

    /// Creates a stub whose tabs will be fed in by an external [`TabSource`] (such as Ladybird's Hub).
    ///
    /// Non-tab data (spaces, downloads, history, agents, conversations, models, chat sites, services, and built-in
    /// contributions) is still populated from sample data.
    pub fn new_for_external_tabs() -> Self {
        let backend = Self::from_model(sample_model(false));
        backend.enable_live_modules();
        backend
    }

    fn from_model(model: BrowserModel) -> Self {
        let next_tab_id = model.tabs.iter().map(|tab| tab.id.0).max().unwrap_or(0) + 1;
        let next_folder_id = model.folders.iter().map(|folder| folder.id.0).max().unwrap_or(0) + 1;
        let next_split_id = model.split_groups.iter().map(|group| group.id.0).max().unwrap_or(0) + 1;
        let next_conversation_id = model.conversations.iter().map(|conv| conv.id.0).max().unwrap_or(0) + 1;
        let next_step_id = model
            .conversations
            .iter()
            .flat_map(|conv| conv.steps.iter().map(|step| step.id.0))
            .max()
            .unwrap_or(0)
            + 1;
        let next_download_id = model.downloads.iter().map(|d| d.id.0).max().unwrap_or(0) + 1;

        Self {
            state: Mutex::new(StubState {
                model,
                next_tab_id,
                next_folder_id,
                next_split_id,
                next_conversation_id,
                next_step_id,
                next_download_id,
                downloads_loaded_from_store: false,
                startup_resume_downloads: Vec::new(),
                debug_input_step: 0,
                last_opened_tab: None,
                suppress_bg_tab_toast: false,
                glance_link_boxes: BTreeMap::new(),
                glance_candidates: BTreeMap::new(),
                last_toast_id: 0,
                registered_pickers: BTreeMap::new(),
                active_picker: None,
                last_region_capture: None,
                pending_region_target: crate::region::RegionCaptureTarget::Agent,
                live_mode: false,
                last_session: None,
                last_session_file: None,
                last_session_spaces: Vec::new(),
                session_restored: false,
                is_private: false,
                user_customized_compact: false,
                popup_keyboard_until_ms: None,
                user_keymap_json: None,
                vim: vim::VimState::default(),
                captcha_watch: crate::captcha::CaptchaWatchService::default(),
                site_store_path: None,
                page_dialog_rules: Default::default(),
                passkey_seq: 0,
                http_auth: Default::default(),
                web_share: Default::default(),
                page_permissions: Default::default(),
                document_pip_pending: None,
                keyboard_lock_requests: Default::default(),
                print_job: 0,
                print_settings: None,
                print_last_sheets: None,
                logins_runtime: Default::default(),
                history_store: None,
                autofill_runtime: Default::default(),
                extension_privacy_overrides: Default::default(),
                bookmark_store_path: None,
                removed_bookmarks: Vec::new(),
                autoplay_passthrough: Vec::new(),
                download_prefs_path: None,
                next_network_test_id: 1,
                browser_handoffs: Vec::new(),
                next_torrent_request_id: 0,
                rss_path: None,
                queues_path: None,
                next_add_request_id: 0,
                video_fallback: None,
                adding_batch: false,
                video_button_hidden: Vec::new(),
                last_media_hover: None,
                gallery_checks: std::collections::HashMap::new(),
                debrid_checks: std::collections::HashMap::new(),
                auto_install_tried: std::collections::HashSet::new(),
                button_requests: std::collections::HashMap::new(),
                button_cache: std::collections::HashMap::new(),
                button_pending: None,
                button_failed: std::collections::HashMap::new(),
                update_retried: std::collections::HashSet::new(),
                retry_after_update: None,
                grabber_requests: Default::default(),
                scheduler_checked_at: 0,
                library_open: false,
                notification_queue: crate::notifications::NotificationQueue::default(),
                tab_last_interaction: BTreeMap::new(),
                pending_devtools_action: None,
                in_flight_suggestions: None,
                pip_auto_suppressed_tabs: std::collections::HashSet::new(),
                next_media_session_id: 1,
                media_confirm_gen: std::collections::HashMap::new(),
                pending_close_preflight: None,
                next_close_preflight_id: 0,
                closed_kind_stack: Vec::new(),
                sync_ids: crate::sync::SyncIdIndex::default(),
                sync_ids_path: None,
                profile_registry_roots: None,
                was_window_used: false,
                has_its_spaces: false,
                available_release: None,
                prepared_update: None,
                reader_scroll_positions: std::collections::HashMap::new(),
                narrate_started_at: std::collections::HashMap::new(),
                next_utterance_id: 0,
                pending_shutdown_clear_request_id: None,
                translation_offered_hosts: std::collections::HashSet::new(),
                private_never_translate_sites: std::collections::HashSet::new(),
                translation_profile_dir: None,
                translation_pending_retranslate: std::collections::HashMap::new(),
            }),
            tab_source: Mutex::new(None),
            extension_source: Mutex::new(None),
            agent_source: Mutex::new(None),
            download_source: Mutex::new(None),
            sync_source: Mutex::new(None),
            secret_store: Mutex::new(None),
            clipboard_reader: Mutex::new(None),
            notification_backend: Mutex::new(None),
            devtools_launcher: Mutex::new(None),
            wake_lock: Arc::new(crate::wake_lock::WakeLockCoordinator::default()),
            mpris: Arc::new(crate::mpris::MprisCoordinator::default()),
            default_browser_backend: Mutex::new(Arc::new(crate::default_browser::NoopDefaultBrowserBackend::default())),
            default_browser_status_sink: Mutex::new(None),
            spellcheck_backend: Mutex::new(Arc::new(crate::spellcheck::NoopSpellCheckBackend::default())),
            translator_backend: Mutex::new(Arc::new(crate::translation::StubTranslatorBackend::default())),
            translation_hub_sink: Mutex::new(None),
            import_environment: Mutex::new(None),
            update_backend: Mutex::new(Arc::new(crate::updater::NoopUpdateBackend)),
            update_restart_hook: Mutex::new(None),
            tts_backend: Mutex::new(Arc::new(crate::tts::NoopTtsBackend)),
            bus: EventBus::new(),
        }
    }

    /// Applies a persisted shell layout and side-panel preference record on startup.
    pub fn apply_shell_layout_profile(&self, record: Option<crate::shell_layout::ShellLayoutRecord>) {
        let Some(mut record) = record else {
            return;
        };
        record.layout.normalize_compact_state();
        let (layout, panel_prefs) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.user_customized_compact = record.user_customized_compact;
            state.model.layout = record.layout.clone();
            for (panel_id, prefs) in record.panel_prefs {
                state.model.side_panel_prefs.insert(panel_id, prefs);
            }
            (state.model.layout.clone(), state.model.side_panel_prefs.clone())
        };
        self.bus.publish(Event::LayoutSettingsChanged { layout });
        for (panel_id, prefs) in panel_prefs {
            self.bus.publish(Event::PanelPrefsChanged { panel_id, prefs });
        }
    }

    /// Returns whether the user has explicitly customized compact mode (`CFG-03`).
    pub fn user_customized_compact(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .user_customized_compact
    }

    /// Attaches a system clipboard reader so `<leader>fy` syncs external clipboard contents (`YNK-03`).
    pub fn attach_clipboard_reader(&self, reader: ClipboardReader) {
        *self.clipboard_reader.lock().unwrap_or_else(|error| error.into_inner()) = Some(reader);
    }

    /// Marks the next extension popup opened within `4 s` as keyboard-initiated (`EXT-01`, `TB-05`, `EXT-06`).
    pub fn mark_extension_popup_from_keyboard(&self) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.popup_keyboard_until_ms = Some(crate::yank_webchat_actions::now_unix_ms().saturating_add(4000));
    }

    /// Clears any pending keyboard-open extension popup mark.
    pub fn clear_extension_popup_keyboard_mark(&self) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.popup_keyboard_until_ms = None;
    }

    /// Replaces the raw user `zendia.json` keymap overlay and rebuilds the active vim [`zendia_keymap::Profile`] (`CFG-04`).
    pub fn set_user_keymap_json(&self, json: Option<String>) -> zendia_keymap::UserConfigMeta {
        let (leader, user_json) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.user_keymap_json = json;
            (state.model.settings.vim_leader.clone(), state.user_keymap_json.clone())
        };
        crate::input_state::rebuild_active_vim_profile(Some(&leader), user_json.as_deref()).1
    }

    /// Rebuilds the active vim [`zendia_keymap::Profile`] from current `vim_leader` and `user_keymap_json` (`CFG-04`, `CFG-05`).
    pub fn refresh_active_vim_profile(&self) {
        let (vim_enabled, leader, user_json) = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            (
                state.model.vim_mode_enabled,
                state.model.settings.vim_leader.clone(),
                state.user_keymap_json.clone(),
            )
        };
        if vim_enabled {
            let _ = crate::input_state::rebuild_active_vim_profile(Some(&leader), user_json.as_deref());
        } else {
            // Defer parsing 63 KB `vim.toml` until Vim mode is actually enabled or queried.
            crate::input_state::configure_active_vim_profile_lazy(Some(&leader), user_json.as_deref());
        }
    }

    /// Applies persisted vim/statusline/leader/timeoutlen/dictation settings on startup (`CFG-01`, `CFG-02`, `CFG-05`, `AGK-03`).
    /// Puts the saved multi-window session in place of the start-up spaces, windows, and tabs. Returns a
    /// [`RestoredSession`](crate::session_store::RestoredSession) describing every restored window and its active tab
    /// to load; every other tab waits, unloaded, until chosen.
    pub fn restore_session_file(
        &self,
        file: &crate::session_store::SessionFile,
    ) -> crate::session_store::RestoredSession {
        self.restore_session(file, true)
    }

    /// The restore of a fresh start: every window opens on the empty tab, and no tab loads until it is chosen.
    pub fn restore_session_at_startup(
        &self,
        file: &crate::session_store::SessionFile,
    ) -> crate::session_store::RestoredSession {
        self.restore_session(file, false)
    }

    /// The start of somebody who doesn't continue where they left off: the spaces, essentials, pinned tabs, folders and
    /// pinned background tabs of `file` are there, unloaded, and its open tabs wait for `session.restore`.
    pub fn restore_lasting_tabs_at_startup(&self, file: &crate::session_store::SessionFile) {
        let Some(space_count) = file
            .windows
            .first()
            .map(|window| window.spaces.len())
            .filter(|n| *n > 0)
        else {
            return;
        };
        self.restore_session(&crate::session_store::lasting_part(file), false);
        let compressed = Self::compress_session_file(file);
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.last_session_spaces = state
            .model
            .spaces
            .iter()
            .take(space_count)
            .map(|space| Some(space.id))
            .collect();
        state.last_session_file = compressed;
        // NB: This is the same session, and would bring what is here already a second time.
        state.last_session = None;
        state.session_restored = false;
    }

    /// Brings back the open tabs that [`Self::restore_lasting_tabs_at_startup`] left out, next to what is open now.
    /// Returns the tabs to switch to, the one that ends up in front last, or `None` if there were no open tabs.
    fn reopen_last_session_tabs(&self, file: &crate::session_store::SessionFile) -> Option<Vec<TabId>> {
        let (reopened, histories, unloaded_event) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let state = &mut *state;
            state.session_restored = true;
            let spaces = std::mem::take(&mut state.last_session_spaces);
            let next_tab = state.next_tab_id.max(RESTORED_TAB_IDS);
            let (reopened, next_tab, next_split) =
                crate::session_store::reopen_tabs(&mut state.model, file, &spaces, next_tab, state.next_split_id)?;
            state.next_tab_id = next_tab;
            state.next_split_id = next_split;
            let histories: Vec<(TabId, crate::model::SessionHistoryBlob)> = reopened
                .tab_ids
                .iter()
                .filter_map(|id| Some((*id, state.model.tab_session_history.get(id)?.clone())))
                .collect();
            let unloaded_event = Event::TabUnloadedChanged {
                unloaded_tabs: state.model.unloaded_tabs.clone(),
                discarded_tabs: state.model.discarded_tabs.clone(),
            };
            (reopened, histories, unloaded_event)
        };
        if let Some(source) = self.current_tab_source() {
            for (tab_id, blob) in histories {
                source.set_restored_session_history(tab_id, blob);
            }
        }
        for window in reopened.windows {
            self.bus.publish(Event::WindowOpened { window });
        }
        self.bus.publish(Event::ModelReplaced);
        // NB: This saves the session and tells extensions, which `ModelReplaced` doesn't.
        self.bus.publish(unloaded_event);
        Some(reopened.active_tabs)
    }

    fn restore_session(
        &self,
        file: &crate::session_store::SessionFile,
        load_front: bool,
    ) -> crate::session_store::RestoredSession {
        let (summary, restored_histories, extra_windows) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            // NB: Tabs with live views are named by their view ids (1, 2, ...); restored tabs have none yet, so they
            //     take ids from a range views never reach.
            let next_tab = state.next_tab_id.max(RESTORED_TAB_IDS);
            let (next_folder, next_split) = (state.next_folder_id, state.next_split_id);
            let (mut summary, next_tab, next_folder, next_split) =
                crate::session_store::restore(&mut state.model, file, next_tab, next_folder, next_split);
            if !load_front {
                let model = &mut state.model;
                model.active_tab = None;
                for window in &mut model.windows {
                    window.active_tab = None;
                }
                model.unloaded_tabs = model.tabs.iter().map(|tab| tab.id).collect();
                summary.primary_active_tab = None;
                for (_, active_tab) in &mut summary.windows {
                    *active_tab = None;
                }
            }
            state.next_tab_id = next_tab;
            state.next_folder_id = next_folder;
            state.next_split_id = next_split;
            state.session_restored = true;
            let histories: Vec<(TabId, crate::model::SessionHistoryBlob)> = state
                .model
                .tab_session_history
                .iter()
                .map(|(k, v)| (*k, v.clone()))
                .collect();
            let extra_windows: Vec<Window> = state.model.windows.iter().skip(1).cloned().collect();
            (summary, histories, extra_windows)
        };
        if let Some(source) = self.current_tab_source() {
            for (tab_id, blob) in restored_histories {
                source.set_restored_session_history(tab_id, blob);
            }
        }
        for window in extra_windows {
            self.bus.publish(Event::WindowOpened { window });
        }
        self.bus.publish(Event::ModelReplaced);
        summary
    }

    /// A session file as it waits for `session.restore`.
    fn compress_session_file(file: &crate::session_store::SessionFile) -> Option<Vec<u8>> {
        use std::io::Write as _;
        let json = serde_json::to_vec(file).ok()?;
        let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
        enc.write_all(&json).ok()?;
        enc.finish().ok()
    }

    /// The session as it stands, for writing to the profile.
    pub fn session_file(&self) -> crate::session_store::SessionFile {
        crate::session_store::snapshot(&self.model(), crate::history::current_unix_secs())
    }

    /// Opens the browsing history at `path`; it replaces the model's history (the sample's, in the real window).
    pub fn attach_history(&self, path: Option<std::path::PathBuf>) {
        let history = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let store = crate::history_store::HistoryStore::open(path);
            state.model.history = store.entries();
            state.history_store = Some(store);
            state.model.history.clone()
        };
        self.bus.publish(Event::HistoryChanged { history });
    }

    /// The engine reports a visit to `url` in `tab_id` (`reload` when the page was reloaded).
    pub fn feed_visit(&self, tab_id: TabId, url: &str, title: Option<&str>, reload: bool) {
        if !self.should_record_history() {
            return;
        }
        let history = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let private = state.model.private_tabs.contains(&tab_id);
            let Some(store) = state.history_store.as_mut() else {
                return;
            };
            if private || !store.visit(url, title, crate::history::current_unix_secs(), reload) {
                return;
            }
            state.model.history = store.entries();
            state.sync_ids.mark_history_changed(url);
            Self::save_sync_ids_locked(&state);
            state.model.history.clone()
        };
        self.bus.publish(Event::HistoryChanged { history });
        self.notify_sync_local_change("history");
    }

    /// A visited page's title became known.
    pub fn feed_visit_title(&self, tab_id: TabId, url: &str, title: &str) {
        if !self.should_record_history() {
            return;
        }
        let history = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let private = state.model.private_tabs.contains(&tab_id);
            let Some(store) = state.history_store.as_mut() else {
                return;
            };
            if private || !store.retitle(url, title) {
                return;
            }
            state.model.history = store.entries();
            state.sync_ids.mark_history_changed(url);
            Self::save_sync_ids_locked(&state);
            state.model.history.clone()
        };
        self.bus.publish(Event::HistoryChanged { history });
        self.notify_sync_local_change("history");
    }

    /// Takes the settings saved in the profile (`settings.json`) at startup.
    pub fn apply_browser_settings(&self, settings: crate::settings::BrowserSettings) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.import_dialog.bookmarks_as_pinned_folders = settings.migration_bookmarks_as_pinned_folders;
            if !settings.webchat_recent_languages.is_empty() {
                state.model.webchat_recent_languages = settings.webchat_recent_languages.clone();
            }
            if !settings.webchat_accounts.is_empty() {
                state.model.webchat_accounts = settings.webchat_accounts.clone();
                let active = if settings
                    .webchat_accounts
                    .iter()
                    .any(|a| a.id == settings.webchat_active_account_id)
                {
                    settings.webchat_active_account_id.clone()
                } else {
                    settings.webchat_accounts[0].id.clone()
                };
                state.model.webchat_active_account_id = active;
            }
            state.model.webchat_same_as_browser = settings.webchat_same_as_browser;
            for saved in &settings.webchat_custom_sites {
                if !state.model.chat_sites.iter().any(|site| site.id.0 == saved.id) {
                    state.model.chat_sites.push(saved.clone().into_site());
                }
            }
            if state
                .model
                .chat_sites
                .iter()
                .any(|site| site.id.0 == settings.webchat_site)
            {
                state.model.active_chat_site_id = Some(ChatSiteId::new(settings.webchat_site.clone()));
            }
            if let Some(side) = crate::devtools::DevToolsDockSide::parse(&settings.devtools_dock_side) {
                state.model.devtools.dock_side = side;
            }
            state.model.devtools.dock_size = settings.devtools_dock_size.clamp(
                crate::devtools::MIN_DEVTOOLS_DOCK_SIZE,
                crate::devtools::MAX_DEVTOOLS_DOCK_SIZE,
            );
            state.model.privacy.global_privacy_control = settings.global_privacy_control;
            state.model.theme.scheme = match settings.theme_scheme.trim().to_ascii_lowercase().as_str() {
                "dark" => ThemeScheme::Dark,
                "light" => ThemeScheme::Light,
                _ => ThemeScheme::System,
            };
            state.model.library_media_enabled = settings.library_media_enabled;
            state.model.settings = settings.clone();
        }
        self.sync_spellcheck_state_from_backend(true);
        self.sync_translation_state_from_settings();
        let theme = self.state.lock().unwrap_or_else(|e| e.into_inner()).model.theme.clone();
        self.bus.publish(Event::SettingsChanged { theme });
        self.bus.publish(Event::BrowserSettingsChanged { settings });
    }

    pub fn apply_vim_config_profile(&self, record: Option<crate::settings::VimConfigRecord>) {
        let Some(record) = record else {
            self.refresh_active_vim_profile();
            return;
        };
        let (vim_enabled_changed, statusline, settings, contributions) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let mut enabled_changed = None;
            if let Some(enabled) = record.vim_enabled
                && state.model.vim_mode_enabled != enabled
            {
                state.model.set_vim_mode_enabled(enabled);
                enabled_changed = Some(enabled);
            }
            state.model.statusline.enabled = record.statusline_enabled;
            state.model.statusline.show = record.statusline_show;
            state.model.statusline.mascot = record.mascot;
            state.model.statusline.window_colour = record.window_colour;
            state.model.settings.vim_leader = record.vim_leader;
            state.model.settings.vim_timeoutlen = record.vim_timeoutlen;
            state.model.settings.dictation_hold_key = record.dictation_hold_key;
            state.model.settings.downloads_resume_on_start = record.downloads_resume_on_start;
            state.model.settings.downloads_default_connections = record.downloads_default_connections.clamp(1, 128);
            state.model.settings.downloads_preserve_server_mtime = record.downloads_preserve_server_mtime;
            state.model.settings.global_download_speed_limit = record.global_download_speed_limit;
            if let Some(shield) = record.shield_enabled {
                state.model.shield_enabled = shield;
            }
            (
                enabled_changed,
                state.model.statusline.clone(),
                state.model.settings.clone(),
                state.model.contributions.clone(),
            )
        };
        self.refresh_active_vim_profile();
        if let Some(enabled) = vim_enabled_changed {
            self.bus.publish(Event::VimModeChanged { enabled });
            self.bus.publish(Event::ContributionsChanged { contributions });
        }
        self.bus
            .publish(Event::StatuslineSettingsChanged { settings: statusline });
        self.bus.publish(Event::BrowserSettingsChanged { settings });
    }

    /// Snapshots current vim/statusline/leader/timeoutlen/dictation settings for profile persistence.
    pub fn vim_config_record(&self) -> crate::settings::VimConfigRecord {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        crate::settings::VimConfigRecord {
            vim_enabled: Some(state.model.vim_mode_enabled),
            statusline_enabled: state.model.statusline.enabled,
            statusline_show: state.model.statusline.show,
            mascot: state.model.statusline.mascot,
            window_colour: state.model.statusline.window_colour,
            vim_leader: state.model.settings.vim_leader.clone(),
            vim_timeoutlen: state.model.settings.vim_timeoutlen,
            dictation_hold_key: state.model.settings.dictation_hold_key.clone(),
            shield_enabled: Some(state.model.shield_enabled),
            downloads_resume_on_start: state.model.settings.downloads_resume_on_start,
            downloads_default_connections: state.model.settings.downloads_default_connections,
            downloads_preserve_server_mtime: state.model.settings.downloads_preserve_server_mtime,
            global_download_speed_limit: state.model.settings.global_download_speed_limit,
        }
    }

    /// Seeds the previous session snapshot available to `<leader>qs` (`session.restore`, `NAV-02`).
    pub fn set_last_session(&self, snapshot: Option<crate::session::SessionSnapshot>) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.last_session = snapshot;
        state.session_restored = false;
    }

    /// Replaces the stub model snapshot wholesale (preserving current theme scheme) and publishes
    /// [`Event::ModelReplaced`]. Used by gallery states to reset deterministic fixtures.
    pub fn replace_model(&self, mut model: BrowserModel) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            model.theme = state.model.theme.clone();
            state.next_tab_id = model.tabs.iter().map(|tab| tab.id.0).max().unwrap_or(0) + 1;
            state.next_folder_id = model.folders.iter().map(|folder| folder.id.0).max().unwrap_or(0) + 1;
            state.next_split_id = model.split_groups.iter().map(|group| group.id.0).max().unwrap_or(0) + 1;
            state.next_conversation_id = model.conversations.iter().map(|conv| conv.id.0).max().unwrap_or(0) + 1;
            state.next_step_id = model
                .conversations
                .iter()
                .flat_map(|conv| conv.steps.iter().map(|step| step.id.0))
                .max()
                .unwrap_or(0)
                + 1;
            state.notification_queue = crate::notifications::NotificationQueue {
                active: model.web_notifications.clone(),
                held: Vec::new(),
            };
            state.tab_last_interaction.clear();
            state.model = model;
        }
        self.bus.publish(Event::ModelReplaced);
    }

    /// Resets the stub backend to its default populated sample model (preserving current theme).
    pub fn reset_to_sample(&self) {
        self.replace_model(sample_model(true));
    }

    /// Publishes a sidebar notification card into the model.
    pub fn show_notification(&self, notification: SidebarNotification) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(existing) = state
                .model
                .sidebar_notifications
                .iter_mut()
                .find(|item| item.id == notification.id)
            {
                *existing = notification.clone();
            } else {
                state.model.sidebar_notifications.push(notification.clone());
            }
        }
        self.bus.publish(Event::SidebarNotificationAdded { notification });
    }

    /// Updates the default search engine owned by the core (called by adapters reading profile settings).
    pub fn set_search_engine(&self, engine: SearchEngine) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.model.search_engine == engine {
                return;
            }
            state.model.search_engine = engine.clone();
        }
        self.bus.publish(Event::SearchEngineChanged { engine });
    }

    /// The default search engine's URL, with `%s` where the query goes.
    pub fn search_url(&self) -> String {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.model.search_engine.search_url.clone()
    }

    /// Shows or hides the empty-essentials promo card in the sidebar.
    pub fn set_essentials_promo(&self, visible: bool) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.show_essentials_promo = visible;
        }
        self.bus.publish(Event::EssentialsPromoChanged { visible });
    }

    /// Attaches a real tab source so tab and navigation commands forward to it.
    pub fn attach_tab_source(&self, source: Arc<dyn TabSource>) {
        *self.tab_source.lock().unwrap_or_else(|error| error.into_inner()) = Some(source);
        // The engine hears what the user chose for schemes sites handle, and the storage access grants.
        self.push_page_permissions_to_engine();
    }

    fn current_tab_source(&self) -> Option<Arc<dyn TabSource>> {
        self.tab_source
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    /// Attaches a real [`ExtensionSource`] backed by `ExtensionServer`.
    pub fn attach_extension_source(&self, source: Arc<dyn ExtensionSource>) {
        *self.extension_source.lock().unwrap_or_else(|error| error.into_inner()) = Some(source);
    }

    pub(crate) fn current_extension_source(&self) -> Option<Arc<dyn ExtensionSource>> {
        self.extension_source
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    /// Attaches a real [`AgentSource`] backed by `AgentServer`.
    pub fn attach_agent_source(&self, source: Arc<dyn AgentSource>) {
        *self.agent_source.lock().unwrap_or_else(|error| error.into_inner()) = Some(source);
    }

    pub(crate) fn current_agent_source(&self) -> Option<Arc<dyn AgentSource>> {
        self.agent_source
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    /// Attaches a real [`DownloadSource`] (replacing sample downloads unless persisted downloads were already loaded)
    /// and dispatches any downloads queued for auto-resume at startup.
    pub fn attach_download_source(&self, source: Arc<dyn DownloadSource>) {
        *self.download_source.lock().unwrap_or_else(|error| error.into_inner()) = Some(Arc::clone(&source));
        let (cleared_samples, to_resume) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let mut cleared = false;
            if !state.downloads_loaded_from_store {
                state.model.downloads.clear();
                state.next_download_id = 1;
                state.downloads_loaded_from_store = true;
                cleared = true;
            }
            let queued = std::mem::take(&mut state.startup_resume_downloads);
            (cleared, queued)
        };
        if cleared_samples {
            self.bus.publish(Event::ModelReplaced);
        }
        let default_dir = source.default_download_dir();
        for dl in to_resume {
            let spec = crate::download_source::build_download_spec(&dl, &default_dir, !dl.filename.is_empty());
            let _ = source.resume(&dl, spec);
        }
    }

    pub(crate) fn current_download_source(&self) -> Option<Arc<dyn DownloadSource>> {
        self.download_source
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    /// Loads persisted `<profile>/downloads/downloads.json` records into the core on startup, honoring
    /// `downloads.resume_on_start`.
    pub fn apply_downloads_store_profile(&self, record: Option<crate::downloads_store::DownloadsStoreRecord>) {
        let to_resume = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.downloads_loaded_from_store = true;
            let resume_on_start = state.model.settings.downloads_resume_on_start;
            match record {
                Some(rec) => {
                    let (normalized, resume_list) =
                        crate::downloads_store::prepare_startup_downloads(rec.downloads, resume_on_start);
                    let max_id = normalized.iter().map(|d| d.id.0).max().unwrap_or(0);
                    state.next_download_id = rec.next_download_id.max(max_id + 1);
                    state.model.downloads = normalized;
                    if self.current_download_source().is_some() {
                        resume_list
                    } else {
                        state.startup_resume_downloads = resume_list;
                        Vec::new()
                    }
                }
                None => {
                    state.model.downloads.clear();
                    state.next_download_id = 1;
                    Vec::new()
                }
            }
        };
        self.bus.publish(Event::ModelReplaced);
        if let Some(source) = self.current_download_source() {
            let default_dir = source.default_download_dir();
            for dl in to_resume {
                let spec = crate::download_source::build_download_spec(&dl, &default_dir, !dl.filename.is_empty());
                let _ = source.resume(&dl, spec);
            }
        }
    }

    /// Captures a persistable [`crate::downloads_store::DownloadsStoreRecord`] from the current model.
    pub fn downloads_store_record(&self) -> crate::downloads_store::DownloadsStoreRecord {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let mut rec = crate::downloads_store::record_from_downloads(&state.model.downloads);
        rec.next_download_id = rec.next_download_id.max(state.next_download_id);
        rec
    }

    /// Updates `ServiceId::AgentServer`'s health status.
    pub fn feed_agent_service_status(&self, status: ServiceStatus) {
        self.apply_service_status_pub(ServiceId::AgentServer, status);
    }

    /// Replaces the live detected agent catalog, per-agent models, versions, install commands, and selections pushed
    /// from `AgentServer`.
    pub fn feed_agents_catalog(
        &self,
        agents: Vec<Agent>,
        models_by_agent: BTreeMap<AgentId, Vec<ModelInfo>>,
        agent_versions: BTreeMap<AgentId, String>,
        agent_install_cmds: BTreeMap<AgentId, String>,
        default_agent_id: Option<AgentId>,
        selections: BTreeMap<AgentId, crate::agent::AgentSelection>,
    ) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.agents = agents.clone();
            state.model.models_by_agent = models_by_agent.clone();
            state.model.agent_versions = agent_versions.clone();
            state.model.agent_install_cmds = agent_install_cmds.clone();
            state.model.default_agent_id = default_agent_id.clone();
            state.model.agent_selections = selections.clone();
            if let Some(def_id) = &default_agent_id
                && let Some(list) = models_by_agent.get(def_id)
            {
                state.model.models = list.clone();
            } else if let Some(first) = models_by_agent.values().find(|l| !l.is_empty()) {
                state.model.models = first.clone();
            }
        }
        self.bus.publish(Event::AgentsCatalogChanged {
            agents,
            models_by_agent,
            agent_versions,
            agent_install_cmds,
            default_agent_id,
            selections,
        });
    }

    /// Updates live per-site replying and unseen-reply status for the Web Chat panel strip and toolbar indicator.
    pub fn feed_webchat_site_status(&self, status: BTreeMap<ChatSiteId, crate::webchat::WebChatSiteStatus>) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.model.webchat_site_status == status {
                return;
            }
            state.model.webchat_site_status = status.clone();
        }
        self.bus.publish(Event::WebChatStatusChanged { status });
    }

    /// Updates the remembered editable-field put-back target for Web Chat replies.
    pub fn feed_webchat_put_back(&self, target: Option<crate::webchat::WebChatPutBackTarget>) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.model.webchat_put_back == target {
                return;
            }
            state.model.webchat_put_back = target.clone();
        }
        self.bus.publish(Event::WebChatPutBackChanged { target });
    }

    /// Displays a transient Web Chat status toast (e.g. missing selection, site not ready, attach failure).
    pub fn show_webchat_toast(&self, message: impl Into<String>) {
        self.show_toast(message.into(), None, None);
    }

    /// Updates the default agent and per-agent model/effort/context selections pushed from `AgentServer`.
    pub fn feed_agent_settings(
        &self,
        default_agent_id: Option<AgentId>,
        selections: BTreeMap<AgentId, crate::agent::AgentSelection>,
    ) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.default_agent_id = default_agent_id.clone();
            state.model.agent_selections = selections.clone();
            if let Some(def_id) = &default_agent_id
                && let Some(list) = state.model.models_by_agent.get(def_id).cloned()
                && !list.is_empty()
            {
                state.model.models = list;
            }
        }
        self.bus.publish(Event::AgentSettingsChanged {
            default_agent_id,
            selections,
        });
    }

    /// Replaces the saved agent instructions pushed from `AgentServer`.
    pub fn feed_agent_instructions(&self, instructions: Vec<crate::agent::AgentInstruction>) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.agent_instructions = instructions.clone();
        }
        self.bus.publish(Event::AgentInstructionsChanged { instructions });
    }

    /// Inserts or updates a live conversation pushed from `AgentServer`, preserving any dynamic `ResizeObserver`
    /// height already measured for unchanged finalized `ui_show` HTML pages.
    pub fn feed_conversation_updated(&self, mut conversation: Conversation) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(existing) = state.model.conversations.iter_mut().find(|c| c.id == conversation.id) {
                for step in &mut conversation.steps {
                    if let StepKind::HtmlPage(new_page) = &mut step.kind
                        && !new_page.draft
                        && let Some(old_height) = existing.steps.iter().find_map(|old_step| match &old_step.kind {
                            StepKind::HtmlPage(old_page)
                                if !old_page.draft
                                    && old_page.id == new_page.id
                                    && old_page.revision == new_page.revision =>
                            {
                                Some(old_page.height)
                            }
                            _ => None,
                        })
                    {
                        new_page.height = old_height;
                    }
                }
                *existing = conversation.clone();
            } else {
                state.model.conversations.push(conversation.clone());
            }
        }
        self.bus.publish(Event::ConversationUpdated { conversation });
        self.bus.publish(Event::AgentRosterChanged);
    }

    /// Marks any live (`Working` / `WaitingForUser`) conversations as `Stopped` while preserving their trace when
    /// `AgentServer` exits unexpectedly.
    pub fn mark_agent_conversations_stopped(&self) {
        let stopped_convs = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let mut changed = Vec::new();
            for conv in &mut state.model.conversations {
                if matches!(
                    conv.status,
                    ConversationStatus::Working | ConversationStatus::WaitingForUser
                ) {
                    for step in &mut conv.steps {
                        if step.status == StepStatus::Running {
                            step.status = StepStatus::Completed;
                        }
                        if let StepKind::Confirmation { resolved, .. } = &mut step.kind
                            && resolved.is_none()
                        {
                            *resolved = Some(false);
                            step.status = StepStatus::Failed;
                        }
                        step.streaming = false;
                    }
                    conv.status = ConversationStatus::Stopped;
                    changed.push(conv.clone());
                }
            }
            changed
        };
        if !stopped_convs.is_empty() {
            for conversation in stopped_convs {
                self.bus.publish(Event::ConversationUpdated { conversation });
            }
            self.bus.publish(Event::AgentRosterChanged);
        }
    }

    /// Updates auxiliary conversation metadata (touched tabs, unsent composer text, trace log path, work summary, timestamp).
    pub fn feed_conversation_meta(
        &self,
        conversation_id: ConversationId,
        tabs: Vec<TabId>,
        unsent: Option<String>,
        log_path: Option<String>,
        work: Option<crate::agent::WorkSummary>,
        updated_at_ms: Option<u64>,
    ) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.conversation_tabs.insert(conversation_id, tabs.clone());
            if let Some(text) = &unsent {
                state.model.conversation_unsent.insert(conversation_id, text.clone());
            } else {
                state.model.conversation_unsent.remove(&conversation_id);
            }
            if let Some(path) = &log_path {
                state.model.conversation_log_paths.insert(conversation_id, path.clone());
            } else {
                state.model.conversation_log_paths.remove(&conversation_id);
            }
            if let Some(summary) = &work {
                state.model.conversation_work.insert(conversation_id, summary.clone());
            } else {
                state.model.conversation_work.remove(&conversation_id);
            }
            if let Some(ts) = updated_at_ms {
                state.model.conversation_updated_at.insert(conversation_id, ts);
            }
        }
        self.bus.publish(Event::ConversationMetaChanged {
            conversation_id,
            tabs,
            unsent,
            log_path,
            work,
            updated_at_ms,
        });
    }

    /// Removes a conversation dismissed or reset in `AgentServer`.
    pub fn feed_conversation_removed(&self, conversation_id: ConversationId) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.conversations.retain(|c| c.id != conversation_id);
            state.model.active_conversations.retain(|_, id| *id != conversation_id);
            state.model.conversation_tabs.remove(&conversation_id);
            state.model.conversation_unsent.remove(&conversation_id);
            state.model.conversation_log_paths.remove(&conversation_id);
            state.model.conversation_work.remove(&conversation_id);
            state.model.conversation_updated_at.remove(&conversation_id);
        }
        self.bus.publish(Event::ConversationRemoved { conversation_id });
        self.bus.publish(Event::AgentRosterChanged);
    }

    /// Updates which conversation is active on `tab_id`.
    pub fn feed_active_conversation_changed(&self, tab_id: TabId, conversation_id: Option<ConversationId>) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(id) = conversation_id {
                state.model.active_conversations.insert(tab_id, id);
            } else {
                state.model.active_conversations.remove(&tab_id);
            }
        }
        self.bus.publish(Event::ActiveConversationChanged {
            tab_id,
            conversation_id,
        });
    }

    /// Updates the map of tabs currently being driven by an active AI agent.
    pub fn feed_agent_driving_tabs(&self, driving_tabs: BTreeMap<TabId, AgentId>) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.model.driving_tabs == driving_tabs {
                return;
            }
            state.model.driving_tabs = driving_tabs.clone();
        }
        self.bus.publish(Event::AgentDrivingTabsChanged { driving_tabs });
    }

    /// Synchronously asks the attached [`ExtensionSource`] for page context-menu items matching `target_json`.
    pub fn extension_context_menu_items(&self, target_json: &str) -> Vec<crate::modules::ExtensionContextMenuItem> {
        self.current_extension_source()
            .map(|src| src.context_menu_items(target_json))
            .unwrap_or_default()
    }

    /// Replaces the live extension list and registered shortcuts pushed from `ExtensionServer`.
    pub fn feed_extensions_snapshot(
        &self,
        mut extensions: Vec<crate::modules::ExtensionInfo>,
        commands: Vec<crate::modules::ExtensionCommand>,
    ) {
        self.keep_newer_site_rules(&mut extensions);
        let (extensions_out, commands_out, contributions, amo_changed) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let prev_amo: Vec<(String, bool)> = state
                .model
                .extensions
                .iter()
                .filter(|e| crate::sync::is_amo_syncable_extension(e))
                .map(|e| (e.id.0.clone(), e.enabled))
                .collect();
            let had_prev = !state.model.extensions.is_empty();
            for ext in &extensions {
                if crate::sync::is_amo_syncable_extension(ext) {
                    state.sync_ids.unmark_extension_deleted(&ext.id.0);
                }
            }
            let next_amo: Vec<(String, bool)> = extensions
                .iter()
                .filter(|e| crate::sync::is_amo_syncable_extension(e))
                .map(|e| (e.id.0.clone(), e.enabled))
                .collect();
            let amo_changed = had_prev && prev_amo != next_amo;
            if amo_changed {
                Self::save_sync_ids_locked(&state);
            }
            state.model.extensions = extensions;
            state.model.extension_commands = commands;
            settings_modules::sync_module_contributions(&mut state.model);
            (
                state.model.extensions.clone(),
                state.model.extension_commands.clone(),
                state.model.contributions.clone(),
                amo_changed,
            )
        };
        self.bus.publish(Event::ExtensionsChanged {
            extensions: extensions_out,
        });
        self.bus
            .publish(Event::ExtensionCommandsChanged { commands: commands_out });
        self.bus.publish(Event::ContributionsChanged { contributions });
        if amo_changed {
            self.notify_sync_local_change("addons");
        }
    }

    /// Updates or clears the active modal consent prompt requested by `ExtensionServer`.
    pub fn feed_extension_prompt(&self, prompt: Option<crate::modules::ExtensionPrompt>) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.pending_extension_prompt = prompt.clone();
        }
        self.bus.publish(Event::ExtensionPromptChanged { prompt });
    }

    /// Updates active `chrome.privacy.services.*` overrides pushed from `ExtensionServer`, closing any open
    /// built-in password or autofill dropdown that an extension just disabled.
    pub fn feed_extension_privacy_overrides(&self, overrides: crate::modules::ExtensionPrivacyOverrides) {
        let should_close_dropdown = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.extension_privacy_overrides == overrides {
                return;
            }
            state.extension_privacy_overrides = overrides;
            state.model.login_dropdown.as_ref().is_some_and(|dropdown| {
                dropdown.entries.iter().any(|entry| match entry {
                    crate::passwords::LoginDropdownEntry::Login { .. }
                    | crate::passwords::LoginDropdownEntry::Unlock => !state.effective_passwords_autofill(),
                    crate::passwords::LoginDropdownEntry::Generated { .. } => !state.effective_passwords_generate(),
                    crate::passwords::LoginDropdownEntry::Address { .. } => !state.effective_autofill_addresses(),
                    crate::passwords::LoginDropdownEntry::Card { .. } => !state.effective_autofill_cards(),
                    crate::passwords::LoginDropdownEntry::History { .. } => !state.effective_form_history(),
                })
            })
        };
        if should_close_dropdown {
            self.set_login_dropdown(None);
        }
    }

    /// Gives the open install prompt its extension icon, if `token` still names it.
    pub fn feed_extension_prompt_icon(&self, token: u64, icon: crate::modules::ExtensionIcon) {
        let prompt = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(prompt) = state
                .model
                .pending_extension_prompt
                .as_mut()
                .filter(|p| p.token == token)
            else {
                return;
            };
            let Some(subject) = prompt.subject.as_mut() else {
                return;
            };
            subject.icon = Some(icon);
            prompt.clone()
        };
        self.bus.publish(Event::ExtensionPromptChanged { prompt: Some(prompt) });
    }

    /// Updates or clears the extension install card. An update for another install replaces the card.
    pub fn feed_extension_install(&self, install: Option<crate::modules::ExtensionInstall>) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.extension_install = install.clone();
        }
        self.bus.publish(Event::ExtensionInstallChanged { install });
    }

    /// Updates `ServiceId::ExtensionServer`'s health status and resynchronizes extension toolbar/site contributions.
    pub fn feed_extension_service_status(&self, status: ServiceStatus) {
        self.apply_service_status_pub(ServiceId::ExtensionServer, status);
    }

    /// Requests the active window to open a WebExtension's HTML popup view.
    pub fn open_extension_popup(&self, extension_id: crate::modules::ExtensionId, popup_url: String) {
        let now = crate::yank_webchat_actions::now_unix_ms();
        let from_keyboard = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.popup_keyboard_until_ms.take().is_some_and(|until| now <= until)
        };
        self.request_view(ViewRequest::ExtensionPopupOpen {
            extension_id,
            popup_url,
            from_keyboard,
        });
    }

    /// Requests the active window to close any open WebExtension HTML popup view.
    pub fn close_extension_popup(&self) {
        self.clear_extension_popup_keyboard_mark();
        self.request_view(ViewRequest::ExtensionPopupClose);
    }

    /// Records a tab opened by an attached [`TabSource`] and publishes the corresponding events.
    pub fn feed_tab_opened(&self, tab: Tab, after: Option<TabId>, activate: bool) {
        let wid = self.invoking_or_focused_window();
        self.feed_tab_opened_in_window(wid, tab, after, activate);
    }

    fn show_background_tab_toast(&self, tab_id: TabId) {
        let action = crate::toasts::ToastAction {
            label: "Switch".to_string(),
            command: "tab.activate".to_string(),
            command_args: vec![("tab_id".to_string(), tab_id.0.to_string())],
        };
        self.show_toast(
            crate::toasts::messages::BACKGROUND_TAB_OPENED.to_string(),
            Some(action),
            None,
        );
    }

    /// Updates the attached Hub `view_id` for `tab_id` (used when unloading and restoring discarded tabs, `NAV-14`).
    pub fn set_tab_view_id(&self, tab_id: TabId, view_id: Option<u64>) {
        let (updated, unloaded_changed) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(tab) = state.model.tabs.iter_mut().find(|tab| tab.id == tab_id) else {
                return;
            };
            if tab.view_id == view_id {
                return;
            }
            tab.view_id = view_id;
            let updated = tab.clone();
            // A tab given a view is loaded, also when it loads in the background (an extension navigating it).
            let unloaded_changed = (view_id.is_some() && state.model.unloaded_tabs.remove(&tab_id)).then(|| {
                state.model.discarded_tabs.remove(&tab_id);
                (state.model.unloaded_tabs.clone(), state.model.discarded_tabs.clone())
            });
            (updated, unloaded_changed)
        };
        self.bus.publish(Event::TabUpdated { tab: updated });
        if let Some((unloaded_tabs, discarded_tabs)) = unloaded_changed {
            self.bus.publish(Event::TabUnloadedChanged {
                unloaded_tabs,
                discarded_tabs,
            });
        }
    }

    /// Applies incremental field updates from an attached [`TabSource`] and publishes [`Event::TabUpdated`]
    /// only when at least one tab field actually changed.
    pub fn feed_tab_updated(&self, tab_id: TabId, update: TabUpdate) {
        let new_url = update.url.clone();
        let loading = update.is_loading;
        let document_reset;
        let mut tab_changed = false;
        let mut url_changed = false;
        let needs_initial_nav_sync;
        let updated_tab = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(tab) = state.model.tabs.iter_mut().find(|tab| tab.id == tab_id) else {
                return;
            };
            // View state updates repeat the title, so only a change counts.
            document_reset = update.title.as_ref().is_some_and(|title| *title != tab.title)
                || update
                    .favicon_image
                    .as_ref()
                    .is_some_and(|favicon| *favicon != tab.favicon_image);
            if let Some(title) = update.title
                && tab.title != title
            {
                tab.title = title;
                tab_changed = true;
            }
            if let Some(url) = update.url
                && tab.url != url
            {
                tab.url = url;
                tab_changed = true;
                url_changed = true;
            }
            if let Some(is_loading) = update.is_loading
                && tab.is_loading != is_loading
            {
                tab.is_loading = is_loading;
                tab_changed = true;
            }
            if let Some(can_navigate_back) = update.can_navigate_back
                && tab.can_navigate_back != can_navigate_back
            {
                tab.can_navigate_back = can_navigate_back;
                tab_changed = true;
            }
            if let Some(can_navigate_forward) = update.can_navigate_forward
                && tab.can_navigate_forward != can_navigate_forward
            {
                tab.can_navigate_forward = can_navigate_forward;
                tab_changed = true;
            }
            if let Some(can_undo) = update.can_undo
                && tab.can_undo != can_undo
            {
                tab.can_undo = can_undo;
                tab_changed = true;
            }
            if let Some(can_redo) = update.can_redo
                && tab.can_redo != redo_val(can_redo)
            {
                tab.can_redo = can_redo;
                tab_changed = true;
            }
            if let Some(is_node_picker_active) = update.is_node_picker_active
                && tab.is_node_picker_active != is_node_picker_active
            {
                tab.is_node_picker_active = is_node_picker_active;
                tab_changed = true;
            }
            if let Some(is_audible) = update.is_audible
                && tab.is_audible != is_audible
            {
                tab.is_audible = is_audible;
                tab_changed = true;
            }
            if let Some(is_muted) = update.is_muted
                && tab.is_muted != is_muted
            {
                tab.is_muted = is_muted;
                tab_changed = true;
            }
            if let Some(closing) = update.closing
                && tab.closing != closing
            {
                tab.closing = closing;
                tab_changed = true;
            }
            if let Some(favicon_image) = update.favicon_image
                && tab.favicon_image != favicon_image
            {
                tab.favicon_image = favicon_image;
                tab_changed = true;
            }
            let snapshot = tab_changed.then(|| tab.clone());
            needs_initial_nav_sync = state.vim.pages.get(&tab_id).is_none_or(|p| p.last_url.is_empty());
            snapshot
        };

        #[inline]
        fn redo_val(v: bool) -> bool {
            v
        }

        if let Some(updated_tab) = updated_tab {
            self.bus.publish(Event::TabUpdated { tab: updated_tab });
        }
        // A new document taking over resets the tab's title and favicon: the site answered (`page_load.rs`).
        match loading {
            Some(true) => self.update_page_load(tab_id, |load, seq, now| match load {
                Some(load) if load.is_running() => None,
                _ => Some(PageLoad::new(seq, now)),
            }),
            Some(false) => self.update_page_load(tab_id, |load, _, now| {
                let mut load = load.filter(|load| load.is_running())?;
                load.end(LoadOutcome::Stopped, now).then_some(load)
            }),
            None => {}
        }
        if document_reset {
            self.update_page_load(tab_id, |load, _, now| {
                let mut load = load?;
                load.answer(now).then_some(load)
            });
        }
        if (url_changed || needs_initial_nav_sync)
            && let Some(url) = new_url.as_deref()
        {
            self.settle_glance_candidate(tab_id, url);
        }
        if (url_changed || needs_initial_nav_sync)
            && let Some(url) = new_url
        {
            if !url.is_empty() && url != "about:blank" && url != "about:newtab" {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                if state.vim.empty_split_pane.is_some_and(|e| e.empty_tab == tab_id) {
                    state.vim.empty_split_pane = None;
                }
            }
            self.on_tab_navigated(tab_id, Some(&url));
        }
    }

    /// Changes a tab's page load: `change` gets the current load (if any), the next load number and the time, and
    /// returns the new load, or `None` to leave it as it is. Publishes [`Event::PageLoadChanged`] on a change.
    fn update_page_load(
        &self,
        tab_id: TabId,
        change: impl FnOnce(Option<PageLoad>, u64, std::time::Instant) -> Option<PageLoad>,
    ) {
        static NEXT_LOAD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let load = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if !state.model.tabs.iter().any(|tab| tab.id == tab_id) {
                return;
            }
            let current = state.model.page_loads.get(&tab_id).copied();
            let seq = NEXT_LOAD.load(std::sync::atomic::Ordering::Relaxed);
            let Some(load) = change(current, seq, std::time::Instant::now()) else {
                return;
            };
            if load.seq == seq {
                NEXT_LOAD.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            state.model.page_loads.insert(tab_id, load);
            load
        };
        self.bus.publish(Event::PageLoadChanged { tab_id, load });
    }

    /// The tab began loading a document. A load that was already building gives way to the new one (a link followed
    /// before the page finished); a load still waiting for its answer is this one.
    pub fn feed_tab_load_started(&self, tab_id: TabId) {
        self.on_login_page_change(tab_id);
        self.update_page_load(tab_id, |load, seq, now| match load {
            Some(load) if load.is_running() && load.phase == LoadPhase::Waiting => None,
            _ => Some(PageLoad::new(seq, now)),
        });
    }

    /// The tab's page finished loading.
    pub fn feed_tab_load_finished(&self, tab_id: TabId) {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .page_dialog_rules
            .load_finished(tab_id);
        self.update_page_load(tab_id, |load, _, now| {
            let mut load = load?;
            load.end(LoadOutcome::Finished, now).then_some(load)
        });
    }

    /// The tab's page process crashed; a load in progress ends there.
    pub fn feed_tab_load_crashed(&self, tab_id: TabId) {
        self.update_page_load(tab_id, |load, _, now| {
            let mut load = load.filter(|load| load.is_running())?;
            load.end(LoadOutcome::Crashed, now).then_some(load)
        });
    }

    /// Records the active tab reported by an attached [`TabSource`] and publishes [`Event::TabActivated`].
    pub fn feed_tab_activated(&self, tab_id: Option<TabId>) {
        let prev_active = self
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .model
            .active_tab;
        let prev_effective = self.effective_keyed_tab();
        let mut glance_transition = None;
        let (unloaded_changed, unzoomed_group, switched_space, resolved_tab, windows_event) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            // A Glance page is never the active tab: its parent is, with the Glance shown over it (Zen selects the
            // Glance instead of its parent, `getTabOrGlanceChild`, which comes to the same).
            let tab_id = tab_id.map(|id| state.model.tab_or_glance_parent(id));
            let invoking_wid = Self::resolve_window_locked(&state.model);
            let target_wid = match tab_id {
                Some(id) => {
                    if state
                        .model
                        .tab(id)
                        .is_some_and(|tab| state.model.is_tab_visible_in_window(tab, invoking_wid))
                    {
                        invoking_wid
                    } else {
                        state.model.window_for_tab(id).unwrap_or(invoking_wid)
                    }
                }
                None => invoking_wid,
            };
            let is_focused = state.model.focused_window() == Some(target_wid);
            let shown = tab_id.and_then(|id| state.model.glance_of(id).cloned());
            if is_focused && shown != state.model.glance {
                glance_transition = Some(if shown.is_some() {
                    crate::split::GlanceTransition::Shown
                } else {
                    crate::split::GlanceTransition::Hidden
                });
                state.model.glance = shown;
            }
            if let Some(window) = state.model.window_mut(target_wid) {
                window.active_tab = tab_id;
            }
            if is_focused {
                state.model.active_tab = tab_id;
            }
            let mut unloaded_changed = None;
            let mut unzoomed_group = None;
            let mut switched_space = None;
            if let Some(id) = tab_id {
                if state.model.unloaded_tabs.remove(&id) {
                    state.model.discarded_tabs.remove(&id);
                    unloaded_changed = Some((state.model.unloaded_tabs.clone(), state.model.discarded_tabs.clone()));
                }
                state.vim.tab_recency.retain(|existing| *existing != id);
                state.vim.tab_recency.push(id);
                let tab_space = state
                    .model
                    .tab(id)
                    .filter(|tab| tab.kind != crate::model::TabKind::Essential)
                    .and_then(|tab| tab.space_id);
                if let Some(space_id) = state.model.tab(id).and_then(|tab| tab.space_id) {
                    state.model.window_space_last_active.insert((target_wid, space_id), id);
                    if let Some(space) = state.model.spaces.iter_mut().find(|s| s.id == space_id) {
                        space.last_active_tab = Some(id);
                    }
                }
                if let Some(space_id) = tab_space
                    && state.model.window(target_wid).and_then(|w| w.active_space) != Some(space_id)
                {
                    if let Some(window) = state.model.window_mut(target_wid) {
                        window.active_space = Some(space_id);
                    }
                    if is_focused {
                        state.model.active_space = Some(space_id);
                    }
                    switched_space = Some(space_id);
                }
                // Picking another pane of a zoomed split ends the zoom (`ZenViewSplitter.mjs:206-214`, `WIN-14`).
                if let Some(group) = state.model.split_groups.iter_mut().find(|g| g.tab_ids.contains(&id))
                    && group.zoomed_tab.is_some()
                    && group.zoomed_tab != Some(id)
                {
                    group.zoomed_tab = None;
                    unzoomed_group = Some(group.clone());
                }
            }
            let windows_event = state.model.windows_changed_event();
            (unloaded_changed, unzoomed_group, switched_space, tab_id, windows_event)
        };
        if let Some((unloaded_tabs, discarded_tabs)) = unloaded_changed {
            self.bus.publish(Event::TabUnloadedChanged {
                unloaded_tabs,
                discarded_tabs,
            });
        }
        if let Some(group) = unzoomed_group {
            self.bus.publish(Event::SplitGroupUpdated { group });
        }
        if let Some(space_id) = switched_space {
            self.bus.publish(Event::SpaceSwitched { space_id });
        }
        if let Some(transition) = glance_transition {
            self.publish_glances(transition);
        }
        self.bus.publish(windows_event);
        self.bus.publish(Event::TabActivated { tab_id: resolved_tab });
        self.on_tab_switched_for_media(prev_active, resolved_tab);
        self.on_tab_switched_for_fullscreen(prev_active, resolved_tab);
        self.on_effective_page_changed(prev_effective);
        self.sync_explorer_cursor_on_tab_activated(resolved_tab);
        if let Some(tid) = resolved_tab
            && let Some(source) = self.current_agent_source()
        {
            source.on_tab_activated(tid);
        }
    }

    /// Records a tab closed by an attached [`TabSource`] and returns the suggested next tab to activate if the closed
    /// tab was active.
    pub fn feed_tab_closed(&self, tab_id: TabId) -> Option<TabId> {
        self.forget_tab_logins(tab_id);
        // A Glance closes with its parent tab (Zen's `onTabClose`).
        let orphan_glances: Vec<TabId>;
        let glance_changed: bool;
        let (
            removed,
            was_active,
            next_tab,
            closed_tabs_snapshot,
            split_events,
            closed_view_id,
            window_to_auto_close,
            windows_event,
            bg_owners_event,
        ) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let index = state.model.tabs.iter().position(|tab| tab.id == tab_id)?;
            let owner_window = state.model.window_for_tab(tab_id);
            let is_private_tab = state.model.private_tabs.contains(&tab_id);
            let closed_tab = state.model.tabs.remove(index);
            Self::clear_devtools_state_for_closed_tab(&mut state, tab_id);
            let closed_view_id = closed_tab.view_id;
            let closed_space = closed_tab.space_id;
            if state
                .vim
                .empty_split_pane
                .is_some_and(|e| e.empty_tab == tab_id || e.anchor_tab == tab_id)
            {
                state.vim.empty_split_pane = None;
            }
            if state
                .vim
                .pending_split_url_bar
                .is_some_and(|(anchor, _)| anchor == tab_id)
            {
                state.vim.pending_split_url_bar = None;
            }
            let is_unused_pane = state.vim.last_empty_split_tab == Some(tab_id) && closed_tab.url == "about:newtab";
            let mut closed_tabs_snapshot = None;
            if !is_private_tab && !is_unused_pane && !closed_tab.url.is_empty() && closed_tab.url != "about:blank" {
                let next_closed_id = state.model.closed_tabs.iter().map(|e| e.id.0).max().unwrap_or(100_000) + 1;
                let entry = HistoryEntry {
                    id: HistoryEntryId(next_closed_id),
                    url: closed_tab.url.clone(),
                    title: closed_tab.display_title(),
                    visited_at_unix: crate::history::current_unix_secs(),
                    visit_count: 1,
                };
                state.model.closed_tabs.insert(0, entry);
                // Firefox keeps 25 (`browser.sessionstore.max_tabs_undo`).
                state.model.closed_tabs.truncate(25);
                state.closed_kind_stack.push(crate::windows::ClosedItemKind::Tab);
                closed_tabs_snapshot = Some(state.model.closed_tabs.clone());
            }
            let closed_is_background = closed_tab.kind == TabKind::Background;
            let closed_background_removed = state.model.background_tabs.remove(&tab_id).is_some()
                | state.model.pinned_background_tabs.remove(&tab_id);
            state.model.tab_windows.remove(&tab_id);
            state.model.private_tabs.remove(&tab_id);
            state.model.tab_session_history.remove(&tab_id);
            state.model.window_space_last_active.retain(|_, last| *last != tab_id);
            state.model.essentials.retain(|item| item.tab_id != tab_id);
            normalize_essential_orders(&mut state.model.essentials);
            state.model.pinned_tabs.retain(|item| item.tab_id != tab_id);
            normalize_pinned_orders(&mut state.model.pinned_tabs);
            state.model.tab_zoom.remove(&tab_id);
            state.model.tab_captcha_findings.remove(&tab_id);
            state.model.page_dialogs.remove(&tab_id);
            state.model.tab_sharing.remove(&tab_id);
            state.model.tab_microphone_in_use.remove(&tab_id);
            state
                .model
                .permission_prompts
                .retain(|prompt| prompt.tab_id != Some(tab_id));
            state.tab_last_interaction.remove(&tab_id);
            state.page_dialog_rules.forget(tab_id);
            state.captcha_watch.clear_tab(tab_id);
            for folder in &mut state.model.folders {
                folder.tab_ids.retain(|id| *id != tab_id);
            }
            for space in &mut state.model.spaces {
                if space.last_active_tab == Some(tab_id) {
                    space.last_active_tab = None;
                }
            }
            // Closing a pane's tab stays in the split (`first remaining pane`, `WIN-15`) and keeps sibling shares (`WIN-17`).
            let mut first_remaining_in_split = None;
            let mut split_events = Vec::new();
            let mut dissolved_groups = Vec::new();
            for group in &mut state.model.split_groups {
                if group.tab_ids.contains(&tab_id) {
                    let mut tree = crate::split::effective_group_tree(group);
                    group.tab_ids.retain(|id| *id != tab_id);
                    if first_remaining_in_split.is_none() {
                        first_remaining_in_split = group.tab_ids.first().copied();
                    }
                    if group.tab_ids.len() < 2 {
                        dissolved_groups.push(group.id);
                    } else {
                        if let Some(ref mut t) = tree {
                            crate::split::remove_leaf(t, tab_id);
                        }
                        if let Some(t) = tree {
                            crate::split::sync_group_from_tree(group, t);
                        } else {
                            group.ratios = crate::split::default_ratios(group.direction, group.tab_ids.len());
                        }
                        if group.zoomed_tab == Some(tab_id) {
                            group.zoomed_tab = None;
                        }
                        split_events.push(Event::SplitGroupUpdated { group: group.clone() });
                    }
                }
            }
            for gid in dissolved_groups {
                state.model.split_groups.retain(|g| g.id != gid);
                for t in &mut state.model.tabs {
                    if t.split_group_id == Some(gid) {
                        t.split_group_id = None;
                    }
                }
                split_events.push(Event::SplitGroupRemoved { group_id: gid });
            }
            orphan_glances = state
                .model
                .glances
                .iter()
                .filter(|glance| glance.parent_tab_id == Some(tab_id))
                .map(|glance| glance.tab_id)
                .collect();
            glance_changed = state.model.is_glance_tab(tab_id) || !orphan_glances.is_empty();
            state
                .model
                .glances
                .retain(|glance| glance.tab_id != tab_id && glance.parent_tab_id != Some(tab_id));
            if state
                .model
                .glance
                .as_ref()
                .is_some_and(|glance| glance.tab_id == tab_id || glance.parent_tab_id == Some(tab_id))
            {
                state.model.glance = None;
            }
            state.model.media_sessions.retain(|session| session.tab_id != tab_id);
            let focused_wid = state.model.focused_window();
            let pick_next_for_window = |model: &BrowserModel, recency: &[TabId], wid: WindowId| -> Option<TabId> {
                let space = model.window(wid).and_then(|w| w.active_space).or(closed_space);
                first_remaining_in_split
                    .filter(|id| {
                        !model.is_tab_unloaded(*id)
                            && model.tab(*id).is_some_and(|t| model.is_tab_visible_in_window(t, wid))
                    })
                    .or_else(|| loaded_list_tab(model, recency, wid, space, &orphan_glances))
            };

            let affected_windows: Vec<WindowId> = state
                .model
                .windows
                .iter()
                .filter(|w| w.active_tab == Some(tab_id))
                .map(|w| w.id)
                .collect();
            let was_active = state.model.active_tab == Some(tab_id) || !affected_windows.is_empty();
            let mut next_tab = None;
            for wid in affected_windows {
                let replacement = pick_next_for_window(&state.model, &state.vim.tab_recency, wid);
                if let Some(window) = state.model.window_mut(wid) {
                    window.active_tab = replacement;
                }
                if focused_wid == Some(wid) || owner_window == Some(wid) {
                    next_tab = replacement;
                }
            }
            if state.model.active_tab == Some(tab_id) {
                if let Some(fw) = focused_wid {
                    state.model.active_tab = state.model.window(fw).and_then(|w| w.active_tab);
                    if next_tab.is_none() {
                        next_tab = state.model.active_tab;
                    }
                } else {
                    state.model.active_tab = None;
                }
            }

            // Close window when its last tab closes if `browser.tabs.closeWindowWithLastTab` is true OR it is a Blank window.
            // Closing a background tab never closes a browser window.
            let window_to_auto_close = (!closed_is_background)
                .then_some(owner_window)
                .flatten()
                .filter(|&wid| {
                    let Some(win) = state.model.window(wid) else {
                        return false;
                    };
                    let should_close_with_last =
                        win.kind.closes_with_last_tab() || state.model.settings.close_window_with_last_tab;
                    if !should_close_with_last {
                        return false;
                    }
                    let remaining_tabs = state
                        .model
                        .tabs
                        .iter()
                        .filter(|t| {
                            t.kind != TabKind::Background
                                && state.model.is_tab_visible_in_window(t, wid)
                                && !orphan_glances.contains(&t.id)
                                && !state.model.is_glance_tab(t.id)
                        })
                        .count();
                    remaining_tabs == 0
                });
            let bg_owners_event = closed_background_removed.then(|| Event::BackgroundTabsChanged {
                owners: state.model.background_tabs.clone(),
                pinned: state.model.pinned_background_tabs.clone(),
            });
            let windows_event = state.model.windows_changed_event();
            (
                true,
                was_active,
                next_tab,
                closed_tabs_snapshot,
                split_events,
                closed_view_id,
                window_to_auto_close,
                windows_event,
                bg_owners_event,
            )
        };

        if removed {
            self.on_tab_removed_or_unloaded_for_media(tab_id, closed_view_id);
            self.on_tab_removed_for_fullscreen(tab_id);
            for ev in split_events {
                self.bus.publish(ev);
            }
            self.bus.publish(Event::TabClosed { tab_id });
            if let Some(bg_event) = bg_owners_event {
                self.bus.publish(bg_event);
            }
            self.bus.publish(windows_event);
            if glance_changed {
                self.publish_glances(crate::split::GlanceTransition::Closed);
            }
            for glance_tab in orphan_glances {
                let _ = match self.current_tab_source() {
                    Some(source) => source.close_tab(glance_tab, true),
                    None => self.handle_stub_tab_close(glance_tab),
                };
            }
            if let Some(closed_tabs) = closed_tabs_snapshot {
                self.bus.publish(Event::ClosedTabsChanged { closed_tabs });
            }
            if was_active && next_tab.is_none() {
                self.bus.publish(Event::TabActivated { tab_id: None });
            }
            self.on_tab_closed_vim(tab_id);
            self.on_tab_reader_cleared(tab_id);
            if let Some(source) = self.current_agent_source() {
                source.on_tab_closed(tab_id);
            }
            if let Some(close_wid) = window_to_auto_close {
                let _ = self.complete_window_close(close_wid);
                return None;
            }
            self.sync_explorer_cursor_after_mutation();
        }
        next_tab
    }

    /// Updates the published input mode (routing chrome modes and per-page modes through `VimState`).
    pub fn set_input_mode(&self, mode: InputMode) {
        if matches!(
            mode,
            InputMode::Explorer | InputMode::Toolbar | InputMode::Library | InputMode::Window
        ) {
            self.set_chrome_mode(mode);
            self.bus.publish(Event::ModeChanged { mode });
            return;
        }
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.vim.chrome_mode = None;
            if let Some(eff) = state.model.effective_keyed_tab() {
                state.vim.pages.entry(eff).or_default().mode = mode;
            }
            state.model.input_mode = mode;
        }
        self.sync_published_vim_state();
        self.bus.publish(Event::ModeChanged { mode });
    }

    /// Updates the pending key chord published by InputServer.
    pub fn set_pending_keys(&self, keys: Vec<String>) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.pending_keys = keys.clone();
        }
        self.bus.publish(Event::PendingKeysChanged { keys });
    }

    /// Updates the active which-key popup state published by InputServer.
    pub fn set_which_key(&self, which_key: Option<WhichKeyState>) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.which_key = which_key.clone();
        }
        self.bus.publish(Event::WhichKeyChanged { state: which_key });
    }

    /// Cycles through sample InputServer states (modes, pending keys, and which-key candidates) for UI development
    /// and testing before InputServer is wired in.
    pub fn cycle_sample_input_state(&self) {
        self.cycle_sample_input_state_impl();
    }

    /// The tab `delta` entries away in the sidebar's order, wrapping around. As in the old fork, the panes of a split
    /// view are one entry, reached at the pane used last, and the tabs of a collapsed folder are not in the list (the
    /// active one excepted).
    fn adjacent_tab_id(&self, delta: isize) -> Option<TabId> {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let model = &state.model;
        let active = model.active_tab;
        let hidden = |id: TabId| {
            Some(id) != active
                && model
                    .tab(id)
                    .and_then(|tab| tab.folder_id)
                    .and_then(|folder_id| model.folder(folder_id))
                    .is_some_and(|folder| folder.collapsed)
        };
        let mut entries: Vec<Vec<TabId>> = Vec::new();
        for id in model.tabs_in_active_space_order() {
            if hidden(id) {
                continue;
            }
            let group = model.split_group_for_tab(id).map(|group| group.tab_ids.clone());
            match group {
                Some(panes) => {
                    if let Some(entry) = entries
                        .iter_mut()
                        .find(|entry| entry.iter().any(|tab| panes.contains(tab)))
                    {
                        entry.push(id);
                    } else {
                        entries.push(vec![id]);
                    }
                }
                None => entries.push(vec![id]),
            }
        }
        let index = active.and_then(|active| entries.iter().position(|entry| entry.contains(&active)));
        if entries.is_empty() || (entries.len() < 2 && index.is_some()) {
            return None;
        }
        // From no tab (an empty space), the next is the first and the previous the last.
        let from = match index {
            Some(index) => index as isize,
            None if delta < 0 => 0,
            None => -1,
        };
        let len = entries.len() as isize;
        let next = &entries[(from + delta).rem_euclid(len) as usize];
        let last_used = state
            .vim
            .tab_recency
            .iter()
            .rev()
            .find(|id| next.contains(id))
            .copied()
            .unwrap_or(next[0]);
        Some(last_used)
    }

    /// The loaded tab used before the one on screen, so that going there twice comes back. A tab opened but never shown
    /// has no place in that order; the first one in the list stands in for it.
    fn last_used_tab_id(&self) -> Option<TabId> {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let model = &state.model;
        let ordered = model.tabs_in_active_space_order();
        let on_screen: Vec<TabId> = model
            .active_tab
            .and_then(|id| model.split_group_for_tab(id))
            .map(|group| group.tab_ids.clone())
            .unwrap_or_else(|| model.active_tab.into_iter().collect());
        let is_candidate = |id: &TabId| ordered.contains(id) && !on_screen.contains(id) && !model.is_tab_unloaded(*id);
        state
            .vim
            .tab_recency
            .iter()
            .rev()
            .copied()
            .find(is_candidate)
            .or_else(|| ordered.iter().copied().find(is_candidate))
    }

    /// Updates a child service's reported health state.
    pub fn set_service_state(&self, service_state: ServiceState) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(existing) = state
                .model
                .services
                .iter_mut()
                .find(|entry| entry.service == service_state.service)
            {
                *existing = service_state.clone();
            } else {
                state.model.services.push(service_state.clone());
            }
        }
        self.bus.publish(Event::ServiceStateChanged { state: service_state });
    }

    fn resolve_target_tab(&self, tab_id: Option<TabId>, command_name: &str) -> Result<TabId, CommandError> {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let wid = Self::resolve_window_locked(&state.model);
        let win_active = state.model.window(wid).and_then(|w| w.active_tab);
        let id = tab_id
            .or_else(|| {
                state
                    .model
                    .keyed_page
                    .or_else(|| win_active.and_then(|t| state.model.glance_of(t).map(|g| g.tab_id)))
                    .or(win_active)
                    .or_else(|| state.model.effective_keyed_tab())
            })
            .ok_or_else(|| CommandError::TargetNotFound {
                command: command_name.to_string(),
                target: "active tab".to_string(),
            })?;
        if state.model.tab(id).is_none() && !state.vim.auxiliary_pages.contains(&id) {
            return Err(CommandError::TargetNotFound {
                command: command_name.to_string(),
                target: format!("tab {}", id.0),
            });
        }
        Ok(id)
    }

    fn handle_stub_tab_new(&self, url: Option<String>, after: Option<TabId>, activate: bool) -> CommandResult {
        let wid = self.invoking_or_focused_window();
        let resolved_url = url.unwrap_or_else(|| "about:newtab".to_string());
        self.handle_stub_tab_new_in_window(wid, Some(resolved_url), after, activate)
    }

    fn handle_stub_tab_close(&self, tab_id: TabId) -> CommandResult {
        let next = self.feed_tab_closed(tab_id);
        if let Some(next_id) = next {
            self.feed_tab_activated(Some(next_id));
        }
        Ok(())
    }

    fn handle_stub_load_url(&self, tab_id: TabId, input: String) -> CommandResult {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(CommandError::InvalidArgument {
                command: "navigation.load_url".to_string(),
                message: "input must not be empty".to_string(),
            });
        }
        let (engine, is_private) = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            (
                state.model.search_engine.clone(),
                state.model.private_tabs.contains(&tab_id),
            )
        };
        let Some(url) = resolve_navigation_url(trimmed, &engine) else {
            return Err(CommandError::InvalidArgument {
                command: "navigation.load_url".to_string(),
                message: "location input is empty".to_string(),
            });
        };
        let url = self.apply_https_only_upgrade(&url, is_private);
        self.feed_tab_updated(
            tab_id,
            TabUpdate {
                title: Some(trimmed.to_string()),
                url: Some(url),
                is_loading: Some(false),
                can_navigate_back: Some(true),
                ..TabUpdate::default()
            },
        );
        Ok(())
    }

    fn resolve_site_origin(&self, origin: Option<String>, command: &str) -> Result<(String, String), CommandError> {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(raw) = origin {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(CommandError::InvalidArgument {
                    command: command.to_string(),
                    message: "origin must not be empty".to_string(),
                });
            }
            return Ok((origin_for_url(trimmed), trimmed.to_string()));
        }
        let url = state
            .model
            .active_tab()
            .map(|tab| tab.url.clone())
            .unwrap_or_else(|| "about:blank".to_string());
        Ok((origin_for_url(&url), url))
    }

    /// Applies a Customize Toolbar change: the settings keep it, and the toolbar redraws from them.
    fn change_toolbar(&self, change: impl FnOnce(&mut crate::model::BrowserModel)) -> CommandResult {
        let settings = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            change(&mut state.model);
            state.model.settings.clone()
        };
        self.bus.publish(Event::BrowserSettingsChanged { settings });
        Ok(())
    }

    /// The empty tab `window_id` already has in its space, which a new tab would only repeat. A pane of a split isn't one,
    /// and the empty tabs of private windows can't be told from a blank page a site opened.
    fn unused_empty_tab(&self, window_id: WindowId) -> Option<TabId> {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let model = &state.model;
        let window = model.window(window_id)?;
        let empty: Vec<TabId> = model
            .normal_tabs_in_space(window.active_space.or(model.active_space)?)
            .into_iter()
            .filter(|tab| tab.url == "about:newtab" && !tab.closing)
            .filter(|tab| !model.private_tabs.contains(&tab.id) && model.split_group_for_tab(tab.id).is_none())
            .filter(|tab| model.is_tab_visible_in_window(tab, window_id))
            .map(|tab| tab.id)
            .collect();
        window
            .active_tab
            .filter(|active| empty.contains(active))
            .or(empty.first().copied())
    }

    /// The home page, when new tabs open it (Firefox's "New tabs: Home page") rather than the address bar.
    fn home_page_for_new_tabs(&self) -> Option<String> {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let settings = &state.model.settings;
        (settings.new_tab_opens_home && !settings.home_page.is_empty()).then(|| settings.home_page.clone())
    }

    /// The command that opens Zendia's own view for an `about:` page that it shows itself instead of the engine.
    fn internal_page_command(url: &str) -> Option<Command> {
        if let Some(section) = crate::address_bar::internal_page_library_section(url) {
            return Some(Command::LibraryOpen { section: Some(section) });
        }
        if crate::address_bar::is_about_profiles(url) {
            return Some(Command::ProfileManagerOpen);
        }
        if crate::address_bar::is_about_extensions(url) {
            return Some(Command::SettingsOpen {
                group: Some(crate::settings::SettingsGroupId::Extensions),
            });
        }
        None
    }

    fn handle_address_bar_submit(
        &self,
        input: String,
        new_tab: bool,
        tab_source: Option<Arc<dyn TabSource>>,
    ) -> CommandResult {
        let (wid, is_private, resolved, active_tab, pending_split, empty_pane) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let keyword_url = crate::search_engines::keyword_search_url(&state.model.settings, &input);
            let Some(url) = keyword_url.or_else(|| resolve_navigation_url(&input, &state.model.search_engine)) else {
                return Err(CommandError::InvalidArgument {
                    command: "address_bar.submit".to_string(),
                    message: "address bar input is empty".to_string(),
                });
            };
            let wid = Self::resolve_window_locked(&state.model);
            let is_private = state.model.window(wid).is_some_and(|w| w.is_private);
            let win_active = state.model.window(wid).and_then(|w| w.active_tab);
            let pending_split = state.vim.pending_split_url_bar.take();
            let empty_pane = if state
                .vim
                .empty_split_pane
                .is_some_and(|e| Some(e.empty_tab) == win_active)
            {
                state.vim.empty_split_pane.take()
            } else {
                None
            };
            (wid, is_private, url, win_active, pending_split, empty_pane)
        };
        if let Some(command) = Self::internal_page_command(&resolved) {
            // Nothing loads into the pane that waited for this address, so it closes as if the bar was cancelled.
            if let Some(empty) = empty_pane {
                self.close_empty_split_pane(empty);
            }
            return self.invoke(command);
        }
        let resolved = self.apply_https_only_upgrade(&resolved, is_private);
        if let Some((anchor, side)) = pending_split {
            // Opened for `"Open URL…"` from an existing split (`ZendiaWindows.sys.mjs:136-171`).
            {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                state.last_opened_tab = None;
                state.suppress_bg_tab_toast = true;
            }
            let open_res = if let Some(ref source) = tab_source {
                source.new_tab_in_window(wid, Some(&resolved), Some(anchor), false, is_private)
            } else {
                self.handle_stub_tab_new_in_window(wid, Some(resolved), Some(anchor), false)
            };
            let opened = {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                state.suppress_bg_tab_toast = false;
                open_res?;
                state.last_opened_tab.take()
            };
            if let Some(new_id) = opened
                && self.model().tab(anchor).is_some()
            {
                return self.divide_pane_with_tab(anchor, new_id, side);
            }
            return Ok(());
        }
        // A space with no tabs has no active tab, so the address bar opens the page in a new tab there, as Zen does.
        if new_tab || active_tab.is_none() {
            if let Some(source) = tab_source {
                source.new_tab_in_window(wid, Some(&resolved), active_tab, true, is_private)
            } else {
                self.handle_stub_tab_new_in_window(wid, Some(resolved), active_tab, true)
            }
        } else {
            let target = self.resolve_target_tab(None, "address_bar.submit")?;
            if let Some(source) = tab_source {
                source.load_url(target, &resolved)
            } else {
                self.handle_stub_load_url(target, resolved)
            }
        }
    }

    fn handle_address_bar_switch_to_tab(&self, tab_id: TabId, tab_source: Option<Arc<dyn TabSource>>) -> CommandResult {
        if self.model().is_background_tab(tab_id) {
            return self.reveal_background_tab(tab_id, tab_source);
        }
        let (pending_split, empty_pane) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            (
                state.vim.pending_split_url_bar.take(),
                state.vim.empty_split_pane.take(),
            )
        };
        if let Some((anchor, side)) = pending_split {
            let same_space = {
                let m = self.model();
                m.tab(anchor).and_then(|t| t.space_id) == m.tab(tab_id).and_then(|t| t.space_id)
            };
            if tab_id != anchor && same_space && self.model().tab(anchor).is_some() {
                return self.divide_pane_with_tab(anchor, tab_id, side);
            }
        }
        if let Some(empty) = empty_pane {
            let (same_space, can_join) = {
                let m = self.model();
                let same = m.tab(empty.anchor_tab).and_then(|t| t.space_id) == m.tab(tab_id).and_then(|t| t.space_id);
                let unsplit = m.tab(tab_id).is_some_and(|t| t.split_group_id.is_none());
                (same, unsplit)
            };
            if let Some(ref source) = tab_source {
                let _ = source.close_tab(empty.empty_tab, true);
            } else {
                let _ = self.handle_stub_tab_close(empty.empty_tab);
            }
            if tab_id != empty.empty_tab
                && tab_id != empty.anchor_tab
                && same_space
                && can_join
                && self.model().tab(empty.anchor_tab).is_some()
            {
                return self.divide_pane_with_tab(empty.anchor_tab, tab_id, empty.side);
            }
        }
        let space_switch = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(tab) = state.model.tab(tab_id).cloned() else {
                return Err(CommandError::TargetNotFound {
                    command: "address_bar.switch_to_tab".to_string(),
                    target: format!("tab {}", tab_id.0),
                });
            };
            if let Some(space_id) = tab.space_id
                && state.model.active_space != Some(space_id)
            {
                state.model.active_space = Some(space_id);
                if let Some(window) = state.model.windows.first_mut() {
                    window.active_space = Some(space_id);
                }
                Some(space_id)
            } else {
                None
            }
        };
        if let Some(space_id) = space_switch {
            self.bus.publish(Event::SpaceSwitched { space_id });
        }
        if let Some(source) = tab_source {
            source.activate_tab(tab_id)
        } else {
            self.feed_tab_activated(Some(tab_id));
            Ok(())
        }
    }

    fn handle_site_permission_set(
        &self,
        origin: Option<String>,
        permission: SitePermissionKind,
        perm_state: PermissionState,
    ) -> CommandResult {
        let (origin_key, url) = self.resolve_site_origin(origin, "site.permission.set")?;
        let source = self.current_tab_source();
        if permission.is_engine_permission()
            && let Some(source) = &source
        {
            let _ = source.set_site_permission(&origin_key, permission, perm_state);
        }
        let (updated, autoplay_filters, store) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let bookmarked = state.model.is_url_bookmarked(&url);
            let entry = state
                .model
                .site_info
                .entry(origin_key)
                .or_insert_with(|| SiteInfo::for_url(&url));
            entry.set_permission(permission, perm_state);
            entry.bookmarked = bookmarked;
            let updated = entry.clone();
            let autoplay_filters =
                (permission == SitePermissionKind::Autoplay).then(|| Self::autoplay_filters_locked(&state));
            let store = crate::site_store::is_core_stored(permission).then(|| {
                (
                    state.site_store_path.clone(),
                    crate::site_store::record_from_sites(state.model.site_info.values(), &state.model.extension_order),
                )
            });
            (updated, autoplay_filters, store)
        };
        if let (Some(filters), Some(source)) = (autoplay_filters, &source) {
            let _ = source.set_autoplay_site_filters(&filters);
        }
        if let Some((Some(path), record)) = store
            && let Err(error) = crate::site_store::save_site_store_to(&path, &record)
        {
            eprintln!("zendia: failed to save site-settings.json: {error}");
        }
        self.bus.publish(Event::SiteInfoUpdated { info: updated });
        Ok(())
    }

    /// Every autoplay rule to send the engine: the sites with a decision, then the rules the core cannot key.
    fn autoplay_filters_locked(state: &StubState) -> Vec<(String, String)> {
        let mut filters: Vec<(String, String)> = state
            .model
            .site_info
            .values()
            .filter_map(|info| {
                let policy = match info.permission_state(SitePermissionKind::Autoplay) {
                    PermissionState::Allow => "allow-audio-and-video",
                    PermissionState::Block => "block-audio",
                    PermissionState::BlockAll => "block-audio-and-video",
                    _ => return None,
                };
                Some((info.origin.clone(), policy.to_string()))
            })
            .collect();
        filters.extend(state.autoplay_passthrough.iter().cloned());
        filters
    }

    fn handle_site_tracking_protection_toggle(&self, origin: Option<String>) -> CommandResult {
        let (_origin_key, url) = self.resolve_site_origin(origin, "site.tracking_protection.toggle")?;
        let Some(host) = crate::site_info::content_blocking_host(&url) else {
            return Ok(());
        };
        let (hosts, active_tab, turned_on) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let model = &mut state.model;
            // While the blocker is off for the whole browser, what a site is excepted from shows nowhere: switching it
            // on for this site switches it on.
            let turned_on = model
                .active_tab
                .and_then(|tab| model.tab_content_blocking.get(&tab))
                .is_some_and(|blocking| blocking.status == crate::site_info::ContentBlockingStatus::Disabled);
            if turned_on {
                model.privacy.content_blocker_enabled = true;
                model.content_blocker_disabled_hosts.remove(&host);
            } else if !model.content_blocker_disabled_hosts.remove(&host) {
                model.content_blocker_disabled_hosts.insert(host);
            }
            // The engine says so too, once the page is loaded again.
            for blocking in model.tab_content_blocking.values_mut() {
                blocking.follow_exceptions(&model.content_blocker_disabled_hosts, turned_on);
            }
            let hosts: Vec<String> = model.content_blocker_disabled_hosts.iter().cloned().collect();
            model.privacy.content_blocker_disabled_sites = hosts.clone();
            (hosts, model.active_tab, turned_on)
        };
        self.bus
            .publish(Event::ContentBlockerExceptionsChanged { hosts: hosts.clone() });
        if turned_on {
            self.publish_privacy_state();
        }
        // The fork reloads the page so the change takes effect.
        if let Some(source) = self.current_tab_source() {
            if turned_on {
                let _ = source.set_engine_setting("contentBlockerEnabled", "true");
            }
            let _ = source.set_content_blocker_disabled_sites(&hosts);
            if let Some(tab_id) = active_tab {
                let _ = source.reload(tab_id, false);
            }
        }
        Ok(())
    }

    /// Takes what the address bar learned in an earlier session (`address-bar-learner.json`).
    pub fn apply_results_learner(&self, learner: crate::results_learner::ResultsLearner) {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .model
            .results_learner = learner;
    }

    /// Takes the core's own site decisions from `site-settings.json`, and where to save them from now on.
    pub fn apply_site_store(&self, path: Option<std::path::PathBuf>, record: crate::site_store::SiteStoreRecord) {
        let updated: Vec<SiteInfo> = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.site_store_path = path;
            state.model.extension_order = record
                .extension_order
                .iter()
                .map(|id| crate::modules::ExtensionId::new(id.clone()))
                .collect();
            let order = state.model.extension_order.clone();
            crate::modules::apply_extension_order(&mut state.model.site_extensions, &order);
            let mut updated = Vec::new();
            for origin in record.sites.keys() {
                let permissions = crate::site_store::permissions_for(&record, origin);
                let schemes = crate::site_store::open_schemes_for(&record, origin);
                let (access, refused) = crate::site_store::storage_access_for(&record, origin);
                if permissions.is_empty() && schemes.is_empty() && access.is_empty() && refused.is_empty() {
                    continue;
                }
                let entry = state
                    .model
                    .site_info
                    .entry(origin.clone())
                    .or_insert_with(|| SiteInfo::for_url(origin));
                for perm in permissions {
                    entry.set_permission(perm.kind, perm.state);
                }
                for scheme in schemes {
                    entry.allow_scheme(&scheme);
                }
                let (allowed, blocked) = crate::site_store::storage_access_for(&record, origin);
                entry.storage_access = allowed;
                entry.storage_access_blocked = blocked;
                updated.push(entry.clone());
            }
            updated
        };
        for info in updated {
            self.bus.publish(Event::SiteInfoUpdated { info });
        }
        self.push_page_permissions_to_engine();
    }

    /// Mirrors the engine's site settings: the hosts the content blocker skips, and its per-site autoplay rules as
    /// `(filter, policy)`. Called with the settings the Hub gives at startup and with every change it reports.
    pub fn feed_engine_site_settings(&self, disabled_hosts: Vec<String>, autoplay: Vec<(String, String)>) {
        let mut updated = Vec::new();
        let hosts_changed = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let next: std::collections::BTreeSet<String> =
                disabled_hosts.iter().map(|host| host.to_ascii_lowercase()).collect();
            let hosts_changed = state.model.content_blocker_disabled_hosts != next;
            state.model.content_blocker_disabled_hosts = next;

            let mut keyed: BTreeMap<String, PermissionState> = BTreeMap::new();
            let mut passthrough = Vec::new();
            for (filter, policy) in autoplay {
                let decision = match policy.as_str() {
                    "allow-audio-and-video" => PermissionState::Allow,
                    "block-audio" => PermissionState::Block,
                    "block-audio-and-video" => PermissionState::BlockAll,
                    _ => continue,
                };
                if filter.contains("://") {
                    keyed.insert(origin_for_url(&filter), decision);
                } else {
                    passthrough.push((filter, policy));
                }
            }
            state.autoplay_passthrough = passthrough;
            let origins: Vec<String> = state
                .model
                .site_info
                .keys()
                .cloned()
                .chain(keyed.keys().cloned())
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect();
            for origin in origins {
                let want = keyed.get(&origin).copied().unwrap_or(PermissionState::Prompt);
                let entry = state
                    .model
                    .site_info
                    .entry(origin.clone())
                    .or_insert_with(|| SiteInfo::for_url(&origin));
                if entry.permission_state(SitePermissionKind::Autoplay) != want {
                    entry.set_permission(SitePermissionKind::Autoplay, want);
                    updated.push(entry.clone());
                }
            }
            hosts_changed
        };
        if hosts_changed {
            let hosts = self.model().content_blocker_disabled_hosts.iter().cloned().collect();
            self.bus.publish(Event::ContentBlockerExceptionsChanged { hosts });
        }
        for info in updated {
            self.bus.publish(Event::SiteInfoUpdated { info });
        }
    }

    /// Mirrors the decisions the engine's permission manager holds for the page at `url`: `rows` lists every kind
    /// the engine stores, with `None` for "ask". Prompts the user answered show up in the site panel this way.
    pub fn feed_engine_site_permissions(&self, url: &str, rows: &[(SitePermissionKind, Option<PermissionState>)]) {
        if crate::site_info::content_blocking_host(url).is_none() && !url.starts_with("file:") {
            return;
        }
        let origin = origin_for_url(url);
        let updated = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let bookmarked = state.model.is_url_bookmarked(url);
            let entry = state
                .model
                .site_info
                .entry(origin)
                .or_insert_with(|| SiteInfo::for_url(url));
            let mut changed = false;
            for (kind, decision) in rows {
                let want = decision.unwrap_or(PermissionState::Prompt);
                if entry.permission_state(*kind) != want {
                    entry.set_permission(*kind, want);
                    changed = true;
                }
            }
            entry.bookmarked = bookmarked;
            changed.then(|| entry.clone())
        };
        if let Some(info) = updated {
            self.bus.publish(Event::SiteInfoUpdated { info });
        }
    }

    /// Records whether `tab_id` is capturing from the microphone, for the site panel's in-use row.
    pub fn feed_tab_microphone_in_use(&self, tab_id: TabId, in_use: bool) {
        let changed = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let set = &mut state.model.tab_microphone_in_use;
            if in_use {
                set.insert(tab_id)
            } else {
                set.remove(&tab_id)
            }
        };
        if changed {
            self.bus.publish(Event::TabMicrophoneInUseChanged { tab_id, in_use });
        }
    }

    /// Records whether `tab_id`'s page can be shown in reader view, and whether it is.
    pub fn feed_tab_reader_state(&self, tab_id: TabId, available: Option<bool>, active: Option<bool>) {
        let next = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let current = state.model.tab_reader.get(&tab_id).copied().unwrap_or((false, false));
            let next = (available.unwrap_or(current.0), active.unwrap_or(current.1));
            if next == current {
                return;
            }
            state.model.tab_reader.insert(tab_id, next);
            next
        };
        self.bus.publish(Event::TabReaderStateChanged {
            tab_id,
            available: next.0,
            active: next.1,
        });
    }

    fn handle_site_clear_data(&self, origin: Option<String>) -> CommandResult {
        let (origin_key, url) = self.resolve_site_origin(origin, "site.clear_data")?;
        // With the engine, ask first, for the whole base domain, as the fork's `gIdentityHandler.clearSiteData` does.
        if let Some(source) = self.current_tab_source() {
            if let Some(usage) = source
                .site_data_info(&url)
                .filter(|usage| !usage.base_domain.is_empty())
            {
                self.request_view(ViewRequest::ClearSiteDataConfirm {
                    base_domain: usage.base_domain,
                });
            }
            return Ok(());
        }
        let updated = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let bookmarked = state.model.is_url_bookmarked(&url);
            let entry = state
                .model
                .site_info
                .entry(origin_key.clone())
                .or_insert_with(|| SiteInfo::for_url(&url));
            entry.clear_data();
            entry.bookmarked = bookmarked;
            entry.clone()
        };
        self.bus.publish(Event::SiteDataCleared { origin: origin_key });
        self.bus.publish(Event::SiteInfoUpdated { info: updated });
        Ok(())
    }

    fn handle_site_bookmark_toggle(&self, tab_id: Option<TabId>) -> CommandResult {
        let target = self.resolve_target_tab(tab_id, "site.bookmark.toggle")?;
        let (bookmarks, updated_site) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(tab) = state.model.tab(target).cloned() else {
                return Err(CommandError::TargetNotFound {
                    command: "site.bookmark.toggle".to_string(),
                    target: format!("tab {}", target.0),
                });
            };
            let normalized = tab.url.trim().trim_end_matches('/').to_string();
            if let Some(pos) = state
                .model
                .bookmarks
                .iter()
                .position(|b| b.url.trim().trim_end_matches('/').eq_ignore_ascii_case(&normalized))
            {
                state.model.bookmarks.remove(pos);
            } else {
                let next_id = state.model.bookmarks.iter().map(|b| b.id.0).max().unwrap_or(0) + 1;
                state.model.bookmarks.push(Bookmark {
                    id: BookmarkId(next_id),
                    url: tab.url.clone(),
                    title: tab.display_title(),
                    favicon: tab.favicon.clone(),
                    folder: None,
                    created_at_unix: 1_764_000_000,
                    folder_id: crate::model::BOOKMARKS_TOOLBAR,
                    spaces: Vec::new(),
                });
            }
            let bookmarked = state.model.is_url_bookmarked(&tab.url);
            let origin_key = origin_for_url(&tab.url);
            let updated_site = {
                let entry = state
                    .model
                    .site_info
                    .entry(origin_key)
                    .or_insert_with(|| SiteInfo::for_url(&tab.url));
                entry.bookmarked = bookmarked;
                entry.clone()
            };
            (state.model.bookmarks.clone(), updated_site)
        };
        self.bus.publish(Event::BookmarksChanged { bookmarks });
        self.bus.publish(Event::SiteInfoUpdated { info: updated_site });
        Ok(())
    }

    /// Takes bookmarks from `bookmarks.json` (none yet means none: the sample bookmarks are the gallery's), and where
    /// to save them from now on.
    pub fn apply_bookmark_store(
        &self,
        path: Option<std::path::PathBuf>,
        record: Option<crate::bookmark_store::BookmarkStoreRecord>,
    ) {
        let (folders, bookmarks) = record
            .as_ref()
            .map(crate::bookmark_store::model_from)
            .unwrap_or_else(|| (crate::model::root_bookmark_folders(), Vec::new()));
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.bookmark_store_path = path;
            state.model.bookmark_folders = folders.clone();
            state.model.bookmarks = bookmarks.clone();
        }
        self.bus.publish(Event::BookmarkFoldersChanged { folders });
        self.bus.publish(Event::BookmarksChanged { bookmarks });
    }

    /// Publishes the bookmarks, the site info of the pages whose bookmarked state may have changed, and saves.
    fn publish_bookmarks(&self, urls: &[String], folders_changed: bool) {
        let (bookmarks, folders, sites, path, record) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let mut sites = Vec::new();
            for url in urls {
                let bookmarked = state.model.is_url_bookmarked(url);
                let entry = state
                    .model
                    .site_info
                    .entry(origin_for_url(url))
                    .or_insert_with(|| SiteInfo::for_url(url));
                entry.bookmarked = bookmarked;
                sites.push(entry.clone());
            }
            let record = crate::bookmark_store::record_from(&state.model.bookmark_folders, &state.model.bookmarks);
            (
                state.model.bookmarks.clone(),
                state.model.bookmark_folders.clone(),
                sites,
                state.bookmark_store_path.clone(),
                record,
            )
        };
        if folders_changed {
            self.bus.publish(Event::BookmarkFoldersChanged { folders });
        }
        self.bus.publish(Event::BookmarksChanged { bookmarks });
        for info in sites {
            self.bus.publish(Event::SiteInfoUpdated { info });
        }
        if let Some(path) = path
            && let Err(error) = crate::bookmark_store::save_bookmark_store_to(&path, &record)
        {
            eprintln!("zendia: failed to save bookmarks.json: {error}");
        }
        {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            Self::save_sync_ids_locked(&state);
        }
        self.notify_sync_local_change("bookmarks");
    }

    /// The fork's star: bookmarks the page in the Bookmarks Toolbar if it is not yet ("Add bookmark"), and opens the
    /// bookmark panel on it either way.
    fn handle_site_bookmark_edit(&self, tab_id: Option<TabId>) -> CommandResult {
        let target = self.resolve_target_tab(tab_id, "site.bookmark.edit")?;
        let (bookmark_id, is_new, url) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(tab) = state.model.tab(target).cloned() else {
                return Err(CommandError::TargetNotFound {
                    command: "site.bookmark.edit".to_string(),
                    target: format!("tab {}", target.0),
                });
            };
            let normalized = tab.url.trim().trim_end_matches('/').to_ascii_lowercase();
            let existing = state
                .model
                .bookmarks
                .iter()
                .find(|b| b.url.trim().trim_end_matches('/').to_ascii_lowercase() == normalized)
                .map(|b| b.id);
            match existing {
                Some(id) => (id, false, tab.url.clone()),
                None => {
                    let next_id = state.model.bookmarks.iter().map(|b| b.id.0).max().unwrap_or(0) + 1;
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let new_id = BookmarkId(next_id);
                    state.model.bookmarks.push(Bookmark {
                        id: new_id,
                        url: tab.url.clone(),
                        title: tab.display_title(),
                        favicon: tab.favicon.clone(),
                        folder: Some("Bookmarks Toolbar".to_string()),
                        created_at_unix: now,
                        folder_id: crate::model::BOOKMARKS_TOOLBAR,
                        spaces: Vec::new(),
                    });
                    state.sync_ids.mark_bookmark_changed(new_id);
                    (new_id, true, tab.url.clone())
                }
            }
        };
        if is_new {
            self.publish_bookmarks(&[url], false);
        }
        self.request_view(ViewRequest::BookmarkEditorOpen { bookmark_id, is_new });
        Ok(())
    }

    fn handle_bookmark_update(
        &self,
        bookmark_id: BookmarkId,
        title: String,
        folder_id: u64,
        spaces: Vec<SpaceId>,
        new_url: Option<String>,
    ) -> CommandResult {
        let new_url = new_url.map(|url| url.trim().to_string()).filter(|url| !url.is_empty());
        let (url, old_url) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let folder_title = state
                .model
                .bookmark_folders
                .iter()
                .find(|f| f.id == folder_id)
                .map(|f| f.title.clone());
            let Some(folder_title) = folder_title else {
                return Err(CommandError::InvalidArgument {
                    command: "bookmark.update".to_string(),
                    message: format!("unknown bookmark folder {folder_id}"),
                });
            };
            let Some(bookmark) = state.model.bookmarks.iter_mut().find(|b| b.id == bookmark_id) else {
                return Err(CommandError::TargetNotFound {
                    command: "bookmark.update".to_string(),
                    target: format!("bookmark {}", bookmark_id.0),
                });
            };
            let old_url = bookmark.url.clone();
            let moved = bookmark.folder_id != folder_id;
            bookmark.title = title;
            bookmark.folder_id = folder_id;
            bookmark.folder = Some(folder_title);
            bookmark.spaces = spaces;
            if let Some(url) = new_url {
                bookmark.url = url;
            }
            let url = bookmark.url.clone();
            // A bookmark moved into another folder goes to its end, as a drop on a folder does.
            if moved && let Some(pos) = state.model.bookmarks.iter().position(|b| b.id == bookmark_id) {
                let bookmark = state.model.bookmarks.remove(pos);
                state.model.bookmarks.push(bookmark);
            }
            state.sync_ids.mark_bookmark_changed(bookmark_id);
            (url, old_url)
        };
        if url == old_url {
            self.publish_bookmarks(&[url], false);
        } else {
            self.publish_bookmarks(&[url, old_url], false);
        }
        Ok(())
    }

    fn handle_bookmark_remove(&self, bookmark_id: BookmarkId, undoable: bool) -> CommandResult {
        let (url, title) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(pos) = state.model.bookmarks.iter().position(|b| b.id == bookmark_id) else {
                return Ok(());
            };
            let bookmark = state.model.bookmarks.remove(pos);
            state.sync_ids.mark_bookmark_deleted(bookmark.id);
            let url = bookmark.url.clone();
            let title = crate::bookmarks::display_title(&bookmark);
            Self::remember_removed(
                &mut state,
                RemovedBookmarks {
                    folders: Vec::new(),
                    bookmarks: vec![(pos, bookmark)],
                },
            );
            (url, title)
        };
        self.publish_bookmarks(&[url], false);
        if undoable {
            self.show_undo_toast(format!("Removed \u{201c}{title}\u{201d}"));
        }
        Ok(())
    }

    /// A toast whose Undo puts back what was just removed.
    fn show_undo_toast(&self, message: String) {
        self.show_toast(
            message,
            Some(crate::toasts::ToastAction {
                label: "Undo".to_string(),
                command: "bookmark.restore".to_string(),
                command_args: Vec::new(),
            }),
            None,
        );
    }

    fn remember_removed(state: &mut StubState, removed: RemovedBookmarks) {
        state.removed_bookmarks.push(removed);
        let excess = state.removed_bookmarks.len().saturating_sub(REMOVED_BOOKMARKS_KEPT);
        state.removed_bookmarks.drain(..excess);
    }

    fn handle_bookmark_open(&self, bookmark_id: BookmarkId, new_tab: bool, in_background: bool) -> CommandResult {
        let url = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state
                .model
                .bookmarks
                .iter()
                .find(|b| b.id == bookmark_id)
                .map(|b| b.url.clone())
        };
        let Some(url) = url else {
            return Err(CommandError::TargetNotFound {
                command: "bookmark.open".to_string(),
                target: format!("bookmark {}", bookmark_id.0),
            });
        };
        // The same as opening a page from History: the library makes way, unless the tab opens behind it.
        self.invoke(Command::HistoryOpen {
            entry_id: None,
            url: Some(url),
            new_tab,
            in_background,
        })
    }

    fn handle_bookmark_move(
        &self,
        bookmark_id: BookmarkId,
        folder_id: u64,
        before: Option<BookmarkId>,
    ) -> CommandResult {
        let url = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(folder_title) = state
                .model
                .bookmark_folders
                .iter()
                .find(|f| f.id == folder_id)
                .map(|f| f.title.clone())
            else {
                return Err(CommandError::InvalidArgument {
                    command: "bookmark.move".to_string(),
                    message: format!("unknown bookmark folder {folder_id}"),
                });
            };
            let Some(pos) = state.model.bookmarks.iter().position(|b| b.id == bookmark_id) else {
                return Err(CommandError::TargetNotFound {
                    command: "bookmark.move".to_string(),
                    target: format!("bookmark {}", bookmark_id.0),
                });
            };
            if before == Some(bookmark_id) {
                return Ok(());
            }
            let mut bookmark = state.model.bookmarks.remove(pos);
            bookmark.folder_id = folder_id;
            bookmark.folder = Some(folder_title);
            let url = bookmark.url.clone();
            // Before `before` when it is in that folder; otherwise after the folder's last bookmark (the end of the
            // list when the folder is empty), so a folder's bookmarks keep the order they are shown in.
            let at = before
                .and_then(|before| {
                    state
                        .model
                        .bookmarks
                        .iter()
                        .position(|b| b.id == before && b.folder_id == folder_id)
                })
                .or_else(|| {
                    state
                        .model
                        .bookmarks
                        .iter()
                        .rposition(|b| b.folder_id == folder_id)
                        .map(|last| last + 1)
                })
                .unwrap_or(state.model.bookmarks.len());
            state.model.bookmarks.insert(at, bookmark);
            url
        };
        self.publish_bookmarks(&[url], false);
        Ok(())
    }

    fn handle_bookmark_restore(&self) -> CommandResult {
        let (urls, folders_changed) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(removed) = state.removed_bookmarks.pop() else {
                return Ok(());
            };
            let folders_changed = !removed.folders.is_empty();
            for (pos, folder) in removed.folders {
                if state.model.bookmark_folders.iter().any(|f| f.id == folder.id) {
                    continue;
                }
                let at = pos.min(state.model.bookmark_folders.len());
                state.model.bookmark_folders.insert(at, folder);
            }
            let mut urls = Vec::new();
            for (pos, mut bookmark) in removed.bookmarks {
                if state.model.bookmarks.iter().any(|b| b.id == bookmark.id) {
                    continue;
                }
                // Its folder may have gone since; then it comes back to Other Bookmarks.
                if !state.model.bookmark_folders.iter().any(|f| f.id == bookmark.folder_id) {
                    bookmark.folder_id = crate::model::OTHER_BOOKMARKS;
                    bookmark.folder = Some("Other Bookmarks".to_string());
                }
                urls.push(bookmark.url.clone());
                let at = pos.min(state.model.bookmarks.len());
                state.model.bookmarks.insert(at, bookmark);
            }
            (urls, folders_changed)
        };
        self.publish_bookmarks(&urls, folders_changed);
        Ok(())
    }

    fn handle_bookmark_folder_rename(&self, folder_id: u64, title: String) -> CommandResult {
        let title = title.trim().to_string();
        if title.is_empty() {
            return Err(CommandError::InvalidArgument {
                command: "bookmark.folder.rename".to_string(),
                message: "a folder needs a name".to_string(),
            });
        }
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(folder) = state.model.bookmark_folders.iter_mut().find(|f| f.id == folder_id) else {
                return Err(CommandError::TargetNotFound {
                    command: "bookmark.folder.rename".to_string(),
                    target: format!("bookmark folder {folder_id}"),
                });
            };
            if folder.parent.is_none() {
                return Err(CommandError::InvalidArgument {
                    command: "bookmark.folder.rename".to_string(),
                    message: "the root folders keep their names".to_string(),
                });
            }
            folder.title = title.clone();
            for bookmark in state.model.bookmarks.iter_mut().filter(|b| b.folder_id == folder_id) {
                bookmark.folder = Some(title.clone());
            }
            state.sync_ids.mark_bookmark_folder_changed(folder_id);
            Self::save_sync_ids_locked(&state);
        }
        self.publish_bookmarks(&[], true);
        Ok(())
    }

    /// Removes a folder with all that is in it; `with_toast` offers the user to undo it.
    pub fn remove_bookmark_folder(&self, folder_id: u64, with_toast: bool) -> CommandResult {
        let (urls, title, count) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(folder) = state.model.bookmark_folders.iter().find(|f| f.id == folder_id) else {
                return Ok(());
            };
            if folder.parent.is_none() {
                return Err(CommandError::InvalidArgument {
                    command: "bookmark.folder.remove".to_string(),
                    message: "the root folders can't be removed".to_string(),
                });
            }
            // The folder and every folder under it.
            let mut doomed = vec![folder_id];
            let mut index = 0;
            while index < doomed.len() {
                let parent = doomed[index];
                doomed.extend(
                    state
                        .model
                        .bookmark_folders
                        .iter()
                        .filter(|f| f.parent == Some(parent))
                        .map(|f| f.id),
                );
                index += 1;
            }
            let mut removed = RemovedBookmarks {
                folders: Vec::new(),
                bookmarks: Vec::new(),
            };
            let mut kept_folders = Vec::new();
            for (pos, folder) in std::mem::take(&mut state.model.bookmark_folders)
                .into_iter()
                .enumerate()
            {
                if doomed.contains(&folder.id) {
                    removed.folders.push((pos, folder));
                } else {
                    kept_folders.push(folder);
                }
            }
            state.model.bookmark_folders = kept_folders;
            let mut kept = Vec::new();
            for (pos, bookmark) in std::mem::take(&mut state.model.bookmarks).into_iter().enumerate() {
                if doomed.contains(&bookmark.folder_id) {
                    removed.bookmarks.push((pos, bookmark));
                } else {
                    kept.push(bookmark);
                }
            }
            state.model.bookmarks = kept;
            let urls: Vec<String> = removed.bookmarks.iter().map(|(_, b)| b.url.clone()).collect();
            let title = removed
                .folders
                .iter()
                .find(|(_, f)| f.id == folder_id)
                .map(|(_, f)| f.title.clone())
                .unwrap_or_default();
            let count = urls.len();
            for (_, f) in &removed.folders {
                state.sync_ids.mark_bookmark_folder_deleted(f.id);
            }
            for (_, b) in &removed.bookmarks {
                state.sync_ids.mark_bookmark_deleted(b.id);
            }
            Self::save_sync_ids_locked(&state);
            Self::remember_removed(&mut state, removed);
            (urls, title, count)
        };
        self.publish_bookmarks(&urls, true);
        if !with_toast {
            return Ok(());
        }
        self.show_undo_toast(match count {
            0 => format!("Removed \u{201c}{title}\u{201d}"),
            1 => format!("Removed \u{201c}{title}\u{201d} and its bookmark"),
            n => format!("Removed \u{201c}{title}\u{201d} and its {n} bookmarks"),
        });
        Ok(())
    }

    fn handle_folders_set_all_collapsed(&self, collapsed: bool) -> CommandResult {
        let changed: Vec<Folder> = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let active_space = state.model.active_space;
            let mut updated = Vec::new();
            for folder in &mut state.model.folders {
                if (active_space.is_none() || Some(folder.space_id) == active_space) && folder.collapsed != collapsed {
                    folder.collapsed = collapsed;
                    updated.push(folder.clone());
                }
            }
            updated
        };
        for folder in changed {
            self.bus.publish(Event::FolderUpdated { folder });
        }
        Ok(())
    }

    fn handle_space_switch(&self, space_id: SpaceId) -> CommandResult {
        let (spaces_snapshot, target_tab, should_forward_to_source, windows_event) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let wid = Self::resolve_window_locked(&state.model);
            if !state.model.spaces.iter().any(|space| space.id == space_id) {
                return Err(CommandError::TargetNotFound {
                    command: "space.switch".to_string(),
                    target: format!("space {}", space_id.0),
                });
            }
            if !state.model.is_space_visible_in_window(space_id, wid) {
                return Ok(());
            }
            let is_focused = state.model.focused_window() == Some(wid);

            // Record the leaving space's last active tab for this window.
            let (prev_space_id, prev_tab_id) = state
                .model
                .window(wid)
                .map(|w| (w.active_space, w.active_tab))
                .unwrap_or((state.model.active_space, state.model.active_tab));
            if let (Some(prev_space_id), Some(prev_tab_id)) = (prev_space_id, prev_tab_id)
                && state
                    .model
                    .tab(prev_tab_id)
                    .is_some_and(|tab| tab.space_id == Some(prev_space_id))
            {
                state
                    .model
                    .window_space_last_active
                    .insert((wid, prev_space_id), prev_tab_id);
                if let Some(prev_space) = state.model.spaces.iter_mut().find(|s| s.id == prev_space_id) {
                    prev_space.last_active_tab = Some(prev_tab_id);
                }
            }

            if let Some(window) = state.model.window_mut(wid) {
                window.active_space = Some(space_id);
            }
            if is_focused {
                state.model.active_space = Some(space_id);
            }

            // Restore this window's last active tab in `space_id`, or its first tab, if loaded; else the empty tab.
            let is_visible_in_space = |model: &BrowserModel, tid: TabId| -> bool {
                model
                    .tab(tid)
                    .is_some_and(|tab| tab.space_id == Some(space_id) && model.is_tab_visible_in_window(tab, wid))
                    && !model.is_tab_unloaded(tid)
            };
            let remembered = state
                .model
                .window_space_last_active
                .get(&(wid, space_id))
                .copied()
                .filter(|tid| is_visible_in_space(&state.model, *tid))
                .or_else(|| {
                    state
                        .model
                        .space(space_id)
                        .and_then(|space| space.last_active_tab)
                        .filter(|tid| is_visible_in_space(&state.model, *tid))
                });
            let next_tab = remembered.or_else(|| {
                state
                    .model
                    .pinned_tabs_in_space(space_id)
                    .into_iter()
                    .find(|tab| state.model.is_tab_visible_in_window(tab, wid) && !state.model.is_tab_unloaded(tab.id))
                    .map(|tab| tab.id)
                    .or_else(|| {
                        state
                            .model
                            .folders_in_space(space_id)
                            .into_iter()
                            .flat_map(|folder| state.model.folder_tabs(folder.id))
                            .find(|tab| {
                                state.model.is_tab_visible_in_window(tab, wid) && !state.model.is_tab_unloaded(tab.id)
                            })
                            .map(|tab| tab.id)
                    })
                    .or_else(|| {
                        state
                            .model
                            .normal_tabs_in_space(space_id)
                            .into_iter()
                            .find(|tab| {
                                state.model.is_tab_visible_in_window(tab, wid) && !state.model.is_tab_unloaded(tab.id)
                            })
                            .map(|tab| tab.id)
                    })
            });

            let has_view = next_tab
                .and_then(|id| state.model.tab(id))
                .is_some_and(|tab| tab.view_id.is_some());
            if let Some(window) = state.model.window_mut(wid) {
                window.active_tab = next_tab;
            }
            if is_focused {
                state.model.active_tab = next_tab;
            }
            if let Some(id) = next_tab {
                state.model.window_space_last_active.insert((wid, space_id), id);
                if let Some(space) = state.model.spaces.iter_mut().find(|s| s.id == space_id) {
                    space.last_active_tab = Some(id);
                }
            }
            let windows_event = state.model.windows_changed_event();
            (state.model.spaces.clone(), next_tab, has_view, windows_event)
        };

        self.bus.publish(Event::SpacesUpdated {
            spaces: spaces_snapshot,
        });
        self.bus.publish(windows_event);
        self.bus.publish(Event::SpaceSwitched { space_id });
        if should_forward_to_source && let (Some(source), Some(tab_id)) = (self.current_tab_source(), target_tab) {
            source.activate_tab(tab_id)?;
        } else if let (Some(source), Some(tab_id)) = (self.current_tab_source(), target_tab)
            && self.model().is_tab_unloaded(tab_id)
        {
            source.activate_tab(tab_id)?;
        } else {
            self.bus.publish(Event::TabActivated { tab_id: target_tab });
        }
        self.sync_explorer_cursor_on_tab_activated(target_tab);
        Ok(())
    }

    fn handle_space_step(&self, delta: isize) -> CommandResult {
        let next_space = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let wid = Self::resolve_window_locked(&state.model);
            let visible: Vec<SpaceId> = state
                .model
                .spaces
                .iter()
                .filter(|space| state.model.is_space_visible_in_window(space.id, wid))
                .map(|space| space.id)
                .collect();
            let len = visible.len();
            if len < 2 {
                return Ok(());
            }
            let active = state
                .model
                .window(wid)
                .and_then(|w| w.active_space)
                .or(state.model.active_space);
            let current = active
                .and_then(|id| visible.iter().position(|sid| *sid == id))
                .unwrap_or(0);
            let next = (current as isize + delta).rem_euclid(len as isize) as usize;
            visible[next]
        };
        self.handle_space_switch(next_space)
    }

    fn handle_space_clear_tabs(&self, space_id: Option<SpaceId>) -> CommandResult {
        let normal_ids: Vec<TabId> = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let wid = Self::resolve_window_locked(&state.model);
            let target_space = space_id
                .or_else(|| state.model.window(wid).and_then(|w| w.active_space))
                .or(state.model.active_space)
                .ok_or_else(|| CommandError::TargetNotFound {
                    command: "space.clear_tabs".to_string(),
                    target: "active space".to_string(),
                })?;
            if state.model.space(target_space).is_none() {
                return Err(CommandError::TargetNotFound {
                    command: "space.clear_tabs".to_string(),
                    target: format!("space {}", target_space.0),
                });
            }
            state
                .model
                .normal_tabs_in_space(target_space)
                .into_iter()
                .filter(|tab| state.model.is_tab_visible_in_window(tab, wid))
                .map(|tab| tab.id)
                .collect()
        };

        let tab_source = self.current_tab_source();
        for tab_id in normal_ids {
            if let Some(source) = &tab_source {
                source.close_tab(tab_id, false)?;
            } else {
                self.handle_stub_tab_close(tab_id)?;
            }
        }
        Ok(())
    }

    fn handle_space_or_routing_command(&self, command: Command) -> CommandResult {
        use crate::library::LibrarySection;
        use crate::space_routing;

        match command {
            Command::SpaceCreate { name, icon } => {
                let spaces = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let wid = Self::resolve_window_locked(&state.model);
                    if !state.model.window(wid).is_none_or(|w| w.kind.is_synced()) {
                        return Ok(());
                    }
                    space_routing::create_space(&mut state.model, name, icon);
                    state.model.spaces.clone()
                };
                self.bus.publish(Event::SpacesUpdated { spaces });
                self.notify_sync_local_change("spaces");
                Ok(())
            }
            Command::SpaceRename { space_id, name } => {
                let spaces = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    space_routing::rename_space(&mut state.model, space_id, name)?;
                    state.model.spaces.clone()
                };
                self.bus.publish(Event::SpacesUpdated { spaces });
                self.notify_sync_local_change("spaces");
                Ok(())
            }
            Command::SpaceStartRename { space_id } => {
                let exists = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.space(space_id).is_some()
                };
                if !exists {
                    return Err(CommandError::TargetNotFound {
                        command: "space.start_rename".to_string(),
                        target: format!("space {}", space_id.0),
                    });
                }
                self.request_view(ViewRequest::SpaceRename { space_id });
                Ok(())
            }
            Command::SpaceSetIcon { space_id, icon } => {
                let spaces = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    space_routing::set_space_icon(&mut state.model, space_id, icon)?;
                    state.model.spaces.clone()
                };
                self.bus.publish(Event::SpacesUpdated { spaces });
                self.notify_sync_local_change("spaces");
                Ok(())
            }
            Command::SpaceStartIconPicker { space_id } => {
                let exists = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.space(space_id).is_some()
                };
                if !exists {
                    return Err(CommandError::TargetNotFound {
                        command: "space.start_icon_picker".to_string(),
                        target: format!("space {}", space_id.0),
                    });
                }
                self.request_view(ViewRequest::SpaceIconPicker { space_id });
                Ok(())
            }
            Command::SpaceOpenThemePicker { space_id } => {
                let exists = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.space(space_id).is_some()
                };
                if !exists {
                    return Err(CommandError::TargetNotFound {
                        command: "space.open_theme_picker".to_string(),
                        target: format!("space {}", space_id.0),
                    });
                }
                self.request_view(ViewRequest::ThemePickerOpen {
                    space_id: Some(space_id),
                });
                Ok(())
            }
            Command::SpaceReorder { space_id, index } => {
                let spaces = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    space_routing::reorder_space(&mut state.model, space_id, index)?;
                    state.model.spaces.clone()
                };
                self.bus.publish(Event::SpacesUpdated { spaces });
                self.notify_sync_local_change("spaces");
                Ok(())
            }
            Command::SpaceDelete { space_id } => {
                let (prev_active, new_active, spaces, tabs, essentials, pinned_tabs, folders, windows_event) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let prev_active = state.model.active_space;
                    let new_active = space_routing::delete_space(&mut state.model, space_id)?;
                    state.sync_ids.space_uuids.remove(&space_id.0);
                    state.forget_last_session_space(space_id);
                    let windows_event = state.model.windows_changed_event();
                    (
                        prev_active,
                        new_active,
                        state.model.spaces.clone(),
                        state.model.tabs.clone(),
                        state.model.essentials.clone(),
                        state.model.pinned_tabs.clone(),
                        state.model.folders.clone(),
                        windows_event,
                    )
                };
                self.bus.publish(Event::SpacesUpdated { spaces });
                self.bus.publish(Event::TabsReordered {
                    tabs,
                    essentials,
                    pinned_tabs,
                    folders,
                });
                self.bus.publish(windows_event);
                if prev_active != Some(new_active) {
                    self.bus.publish(Event::SpaceSwitched { space_id: new_active });
                }
                self.notify_sync_local_change("spaces");
                Ok(())
            }
            Command::SpaceUnload { space_id } => {
                let (space_name, newly_unloaded, unloaded_tabs) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let space_name = state.model.space(space_id).map(|s| s.name.clone()).ok_or_else(|| {
                        CommandError::TargetNotFound {
                            command: "space.unload".to_string(),
                            target: format!("space {}", space_id.0),
                        }
                    })?;
                    let active_tab = state.model.active_tab;
                    let ids: Vec<TabId> = state
                        .model
                        .tabs
                        .iter()
                        .filter(|t| {
                            t.space_id == Some(space_id)
                                && Some(t.id) != active_tab
                                && !state.model.is_glance_tab(t.id)
                                && !state.model.unloaded_tabs.contains(&t.id)
                        })
                        .map(|t| t.id)
                        .collect();
                    for &id in &ids {
                        state.model.unloaded_tabs.insert(id);
                        state.model.discarded_tabs.insert(id);
                    }
                    (
                        space_name,
                        ids,
                        (state.model.unloaded_tabs.clone(), state.model.discarded_tabs.clone()),
                    )
                };
                if !newly_unloaded.is_empty() {
                    if let Some(source) = self.current_tab_source() {
                        for id in &newly_unloaded {
                            let _ = source.unload_tab(*id);
                        }
                    }
                    self.bus.publish(Event::TabUnloadedChanged {
                        unloaded_tabs: unloaded_tabs.0,
                        discarded_tabs: unloaded_tabs.1,
                    });
                    for id in &newly_unloaded {
                        let view_id = self.lock().model.tab(*id).and_then(|t| t.view_id);
                        self.on_tab_removed_or_unloaded_for_media(*id, view_id);
                        self.on_tab_removed_for_fullscreen(*id);
                    }
                }
                self.show_toast(format!("Unloaded tabs in {space_name}"), None, None);
                Ok(())
            }
            Command::SpaceUnloadOthers { space_id } => {
                let (newly_unloaded, unloaded_tabs) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    if state.model.space(space_id).is_none() {
                        return Err(CommandError::TargetNotFound {
                            command: "space.unload_others".to_string(),
                            target: format!("space {}", space_id.0),
                        });
                    }
                    let active_tab = state.model.active_tab;
                    let ids: Vec<TabId> = state
                        .model
                        .tabs
                        .iter()
                        .filter(|t| {
                            t.space_id.is_some_and(|sid| sid != space_id)
                                && Some(t.id) != active_tab
                                && !state.model.is_glance_tab(t.id)
                                && !state.model.unloaded_tabs.contains(&t.id)
                        })
                        .map(|t| t.id)
                        .collect();
                    for &id in &ids {
                        state.model.unloaded_tabs.insert(id);
                        state.model.discarded_tabs.insert(id);
                    }
                    (
                        ids,
                        (state.model.unloaded_tabs.clone(), state.model.discarded_tabs.clone()),
                    )
                };
                if !newly_unloaded.is_empty() {
                    if let Some(source) = self.current_tab_source() {
                        for id in &newly_unloaded {
                            let _ = source.unload_tab(*id);
                        }
                    }
                    self.bus.publish(Event::TabUnloadedChanged {
                        unloaded_tabs: unloaded_tabs.0,
                        discarded_tabs: unloaded_tabs.1,
                    });
                    for id in &newly_unloaded {
                        let view_id = self.lock().model.tab(*id).and_then(|t| t.view_id);
                        self.on_tab_removed_or_unloaded_for_media(*id, view_id);
                        self.on_tab_removed_for_fullscreen(*id);
                    }
                }
                self.show_toast("Unloaded all other spaces".to_string(), None, None);
                Ok(())
            }
            Command::SpaceOpenTab { tab_id } => {
                let target_space = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let Some(tab) = state.model.tab(tab_id) else {
                        return Err(CommandError::TargetNotFound {
                            command: "space.open_tab".to_string(),
                            target: format!("tab {}", tab_id.0),
                        });
                    };
                    tab.space_id.filter(|sid| state.model.active_space != Some(*sid))
                };
                if let Some(space_id) = target_space {
                    self.handle_space_switch(space_id)?;
                }
                if let Some(source) = self.current_tab_source() {
                    source.activate_tab(tab_id)?;
                } else {
                    self.feed_tab_activated(Some(tab_id));
                }
                self.request_view(ViewRequest::LibraryClose);
                Ok(())
            }
            Command::SpaceRoutingAdd {
                match_type,
                pattern,
                target,
            } => {
                let settings = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    space_routing::add_rule(&mut state.model.space_routing, match_type, pattern, target)?;
                    state.model.space_routing.clone()
                };
                self.bus.publish(Event::SpaceRoutingChanged { settings });
                Ok(())
            }
            Command::SpaceRoutingUpdate {
                rule_id,
                match_type,
                pattern,
                target,
            } => {
                let settings = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    space_routing::update_rule(&mut state.model.space_routing, rule_id, match_type, pattern, target)?;
                    state.model.space_routing.clone()
                };
                self.bus.publish(Event::SpaceRoutingChanged { settings });
                Ok(())
            }
            Command::SpaceRoutingDelete { rule_id } => {
                let settings = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    space_routing::delete_rule(&mut state.model.space_routing, rule_id)?;
                    state.model.space_routing.clone()
                };
                self.bus.publish(Event::SpaceRoutingChanged { settings });
                Ok(())
            }
            Command::SpaceRoutingReorder { rule_id, index } => {
                let settings = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    space_routing::reorder_rule(&mut state.model.space_routing, rule_id, index)?;
                    state.model.space_routing.clone()
                };
                self.bus.publish(Event::SpaceRoutingChanged { settings });
                Ok(())
            }
            Command::SpaceRoutingSetDefaultExternal { target } => {
                let settings = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.space_routing.default_external = target;
                    state.model.space_routing.clone()
                };
                self.bus.publish(Event::SpaceRoutingChanged { settings });
                Ok(())
            }
            Command::SpaceRoutingStartEdit { rule_id } => {
                let exists = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.space_routing.rules.iter().any(|r| r.id == rule_id)
                };
                if !exists {
                    return Err(CommandError::TargetNotFound {
                        command: "space_routing.start_edit".to_string(),
                        target: format!("route {}", rule_id.0),
                    });
                }
                self.request_view(ViewRequest::SpaceRoutingEdit { rule_id });
                Ok(())
            }
            Command::SpaceRoutingAddDomain { tab_id } => {
                let (settings, rule_id) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let resolved_tab = tab_id.or(state.model.active_tab);
                    let host = resolved_tab
                        .and_then(|id| state.model.tab(id))
                        .and_then(|tab| space_routing::extract_host(&tab.url));
                    let Some(host) = host else {
                        return Err(CommandError::InvalidArgument {
                            command: "space_routing.add_domain".to_string(),
                            message: "tab has no routable host".to_string(),
                        });
                    };
                    let rule = space_routing::add_rule(
                        &mut state.model.space_routing,
                        space_routing::RouteMatchType::Contains,
                        host,
                        space_routing::RouteTarget::MostRecentSpace,
                    )?;
                    (state.model.space_routing.clone(), rule.id)
                };
                self.bus.publish(Event::SpaceRoutingChanged { settings });
                self.request_view(ViewRequest::LibraryOpen {
                    section: Some(LibrarySection::SpaceRouting),
                });
                self.request_view(ViewRequest::SpaceRoutingEdit { rule_id });
                Ok(())
            }
            _ => unreachable!("non space/routing command routed to handle_space_or_routing_command"),
        }
    }

    fn resolve_target_space(&self, space_id: Option<SpaceId>, command_name: &str) -> Result<SpaceId, CommandError> {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let id = space_id
            .or(state.model.active_space)
            .or_else(|| state.model.spaces.first().map(|s| s.id))
            .ok_or_else(|| CommandError::TargetNotFound {
                command: command_name.to_string(),
                target: "active space".to_string(),
            })?;
        if state.model.space(id).is_none() {
            return Err(CommandError::TargetNotFound {
                command: command_name.to_string(),
                target: format!("space {}", id.0),
            });
        }
        Ok(id)
    }

    fn apply_space_appearance(&self, space_id: SpaceId, appearance: crate::space_appearance::SpaceAppearance) {
        let (spaces, stored) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let is_dark = !matches!(state.model.theme.scheme, ThemeScheme::Light);
            let gradient = appearance.to_space_gradient(is_dark);
            if let Some(space) = state.model.spaces.iter_mut().find(|s| s.id == space_id) {
                space.gradient = gradient;
            }
            state.model.space_appearances.insert(space_id, appearance.clone());
            (state.model.spaces.clone(), appearance)
        };
        self.bus.publish(Event::SpaceAppearanceChanged {
            space_id,
            appearance: stored,
        });
        self.bus.publish(Event::SpacesUpdated { spaces });
    }

    fn handle_space_editing_or_share_command(&self, command: Command) -> CommandResult {
        use crate::share;
        use crate::space_appearance::{SpaceAppearance, SpaceColorScheme};

        match command {
            Command::SpaceCreateFormOpen => {
                self.request_view(ViewRequest::LibraryClose);
                self.request_view(ViewRequest::SpaceCreateFormOpen);
                Ok(())
            }
            Command::SpaceCreateFormCancel => {
                self.request_view(ViewRequest::ThemePickerClose);
                self.request_view(ViewRequest::SpaceCreateFormClose);
                Ok(())
            }
            Command::SpaceCreateFormSubmit {
                name,
                icon,
                profile,
                appearance,
            } => {
                let trimmed = name.trim().to_string();
                if trimmed.is_empty() {
                    return Err(CommandError::InvalidArgument {
                        command: "space.create_form.submit".to_string(),
                        message: "space name cannot be empty".to_string(),
                    });
                }
                let (created_id, spaces, stored_appearance) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let mut created = crate::space_routing::create_space(&mut state.model, Some(trimmed), icon);
                    let mut app = appearance.unwrap_or_default();
                    if let Some(profile_name) = profile.filter(|p| !p.trim().is_empty()) {
                        app.profile = profile_name.trim().to_string();
                    }
                    let is_dark = !matches!(state.model.theme.scheme, ThemeScheme::Light);
                    if !app.dots.is_empty() {
                        created.gradient = app.to_space_gradient(is_dark);
                        if let Some(slot) = state.model.spaces.iter_mut().find(|s| s.id == created.id) {
                            slot.gradient = created.gradient.clone();
                        }
                    }
                    state.model.space_appearances.insert(created.id, app.clone());
                    (created.id, state.model.spaces.clone(), app)
                };
                self.bus.publish(Event::SpaceAppearanceChanged {
                    space_id: created_id,
                    appearance: stored_appearance,
                });
                self.bus.publish(Event::SpacesUpdated { spaces });
                self.handle_space_switch(created_id)?;
                self.request_view(ViewRequest::ThemePickerClose);
                self.request_view(ViewRequest::SpaceCreateFormClose);
                Ok(())
            }
            Command::ThemePickerOpen { space_id } => {
                if let Some(id) = space_id {
                    let _ = self.resolve_target_space(Some(id), "theme.picker.open")?;
                }
                self.request_view(ViewRequest::ThemePickerOpen { space_id });
                Ok(())
            }
            Command::ThemePickerClose => {
                self.request_view(ViewRequest::ThemePickerClose);
                Ok(())
            }
            Command::SpaceAppearanceSet { space_id, appearance } => {
                let id = self.resolve_target_space(space_id, "space.appearance.set")?;
                self.apply_space_appearance(id, appearance);
                Ok(())
            }
            Command::SpaceAppearanceApplyPreset { space_id, page, index } => {
                let id = self.resolve_target_space(space_id, "space.appearance.apply_preset")?;
                let mut preset_app =
                    SpaceAppearance::from_preset(page, index).ok_or_else(|| CommandError::InvalidArgument {
                        command: "space.appearance.apply_preset".to_string(),
                        message: format!("preset ({page}, {index}) out of range"),
                    })?;
                {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let existing = state.model.space_appearance(id);
                    preset_app.opacity = existing.opacity;
                    preset_app.texture_kind = existing.texture_kind;
                    preset_app.texture_amount = existing.texture_amount;
                    preset_app.scheme = existing.scheme;
                    preset_app.profile = existing.profile;
                }
                self.apply_space_appearance(id, preset_app);
                Ok(())
            }
            Command::SpaceAppearanceSetScheme { space_id, scheme } => {
                let id = self.resolve_target_space(space_id, "space.appearance.set_scheme")?;
                let mut appearance = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.space_appearance(id)
                };
                appearance.scheme = scheme;
                self.handle_theme_set(Some(scheme.to_theme_scheme()), None)?;
                self.apply_space_appearance(id, appearance);
                Ok(())
            }
            Command::SpaceAppearanceSetOpacity { space_id, opacity } => {
                let id = self.resolve_target_space(space_id, "space.appearance.set_opacity")?;
                let mut appearance = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.space_appearance(id)
                };
                appearance.set_opacity(opacity);
                self.apply_space_appearance(id, appearance);
                Ok(())
            }
            Command::SpaceAppearanceSetTexture { space_id, kind, amount } => {
                let id = self.resolve_target_space(space_id, "space.appearance.set_texture")?;
                let mut appearance = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.space_appearance(id)
                };
                appearance.set_texture(kind, amount);
                self.apply_space_appearance(id, appearance);
                Ok(())
            }
            Command::SpaceAppearanceCycleHarmony { space_id } => {
                let id = self.resolve_target_space(space_id, "space.appearance.cycle_harmony")?;
                let mut appearance = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.space_appearance(id)
                };
                appearance.cycle_harmony();
                self.apply_space_appearance(id, appearance);
                Ok(())
            }
            Command::SpaceAppearanceReset { space_id } => {
                let id = self.resolve_target_space(space_id, "space.appearance.reset")?;
                let existing = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.space_appearance(id)
                };
                let reset = SpaceAppearance {
                    profile: existing.profile,
                    scheme: SpaceColorScheme::Auto,
                    ..SpaceAppearance::default()
                };
                self.apply_space_appearance(id, reset);
                Ok(())
            }
            Command::ShareOpen {
                tab_id,
                space_id,
                folder_id,
            } => {
                let (payload, skip_confirm) = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    (
                        share::build_share_payload(&state.model, tab_id, space_id, folder_id),
                        state.model.share.dont_ask_again,
                    )
                };
                if matches!(payload.target, share::ShareTarget::Page { .. }) && !share::is_shareable_url(&payload.url) {
                    self.show_toast("This page cannot be shared.".to_string(), None, None);
                    return Ok(());
                }
                // There is no share server: the page's address (or a folder's or space's pages) is what is shared,
                // so it is copied at once, with nothing to confirm (Zen's dialog named a link its server kept).
                let _ = skip_confirm;
                let (text, toast) = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    share::shared_text(&state.model, &payload)
                };
                if text.is_empty() {
                    self.show_toast("There is nothing here to share.".to_string(), None, None);
                    return Ok(());
                }
                self.record_yank(&text);
                self.bus.publish(Event::ClipboardCopyRequested { text });
                self.show_toast(toast.to_string(), None, None);
                Ok(())
            }
            Command::ShareConfirm {
                display_name,
                dont_ask_again,
                url,
                title,
            } => {
                let clean_name = share::normalize_display_name(&display_name);
                let (settings, resolved_title, resolved_url) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.share.display_name = clean_name.clone();
                    if dont_ask_again {
                        state.model.share.dont_ask_again = true;
                    }
                    let fallback = share::build_share_payload(&state.model, None, None, None);
                    (
                        state.model.share.clone(),
                        title.filter(|t| !t.trim().is_empty()).unwrap_or(fallback.title),
                        url.filter(|u| !u.trim().is_empty()).unwrap_or(fallback.url),
                    )
                };
                // No share server: the address itself is what is shared.
                let _ = resolved_title;
                self.bus.publish(Event::ShareSettingsChanged { settings });
                self.bus.publish(Event::ClipboardCopyRequested { text: resolved_url });
                self.show_toast("Link copied".to_string(), None, None);
                self.request_view(ViewRequest::ShareConfirmClose);
                Ok(())
            }
            Command::ShareCancel => {
                self.request_view(ViewRequest::ShareConfirmClose);
                Ok(())
            }
            _ => unreachable!("handle_space_editing_or_share_command called with unexpected command"),
        }
    }

    fn handle_tab_pin(&self, tab_id: TabId) -> CommandResult {
        let (updated_tab, pinned_tabs, pinned_urls, essentials_changed, updated_folder, windows_event) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let wid = Self::resolve_window_locked(&state.model);
            if state.model.private_tabs.contains(&tab_id)
                || state.model.window(wid).is_some_and(|w| !w.kind.is_synced())
            {
                return Ok(());
            }
            let active_space = state
                .model
                .window(wid)
                .and_then(|w| w.active_space)
                .or(state.model.active_space)
                .unwrap_or(SpaceId(1));
            let Some(tab) = state.model.tabs.iter_mut().find(|t| t.id == tab_id) else {
                return Err(CommandError::TargetNotFound {
                    command: "tab.pin".to_string(),
                    target: format!("tab {}", tab_id.0),
                });
            };
            let target_space = tab.space_id.unwrap_or(active_space);
            let old_folder = tab.folder_id.take();
            let was_essential = tab.kind == TabKind::Essential;
            tab.kind = TabKind::Pinned;
            tab.space_id = Some(target_space);
            let pinned_origin_url = tab.url.clone();
            let updated_tab = tab.clone();
            // ZenWindowSync: pinned tabs belong to all synced normal windows.
            state.model.tab_windows.remove(&tab_id);
            state.model.pinned_urls.insert(tab_id, pinned_origin_url);

            let mut updated_folder = None;
            if let Some(folder_id) = old_folder
                && let Some(folder) = state.model.folders.iter_mut().find(|f| f.id == folder_id)
            {
                folder.tab_ids.retain(|id| *id != tab_id);
                updated_folder = Some(folder.clone());
            }

            let essentials_changed = if was_essential {
                state.model.essentials.retain(|item| item.tab_id != tab_id);
                normalize_essential_orders(&mut state.model.essentials);
                Some(state.model.essentials.clone())
            } else {
                None
            };

            if !state
                .model
                .pinned_tabs
                .iter()
                .any(|item| item.tab_id == tab_id && item.space_id == target_space)
            {
                state.model.pinned_tabs.retain(|item| item.tab_id != tab_id);
                let order = state
                    .model
                    .pinned_tabs
                    .iter()
                    .filter(|item| item.space_id == target_space)
                    .count();
                state.model.pinned_tabs.push(PinnedTab {
                    tab_id,
                    space_id: target_space,
                    order,
                });
                normalize_pinned_orders(&mut state.model.pinned_tabs);
            }

            let windows_event = state.model.windows_changed_event();
            (
                updated_tab,
                state.model.pinned_tabs.clone(),
                state.model.pinned_urls.clone(),
                essentials_changed,
                updated_folder,
                windows_event,
            )
        };

        self.bus.publish(Event::TabUpdated { tab: updated_tab });
        self.bus.publish(Event::PinnedTabsChanged { pinned_tabs });
        self.bus.publish(Event::TabPinnedUrlsChanged { pinned_urls });
        if let Some(essentials) = essentials_changed {
            self.bus.publish(Event::EssentialsChanged { essentials });
        }
        if let Some(folder) = updated_folder {
            self.bus.publish(Event::FolderUpdated { folder });
        }
        self.bus.publish(windows_event);
        Ok(())
    }

    fn handle_tab_unpin(&self, tab_id: TabId) -> CommandResult {
        let (updated_tab, pinned_tabs, pinned_urls, windows_event) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let wid = Self::resolve_window_locked(&state.model);
            let active_space = state
                .model
                .window(wid)
                .and_then(|w| w.active_space)
                .or(state.model.active_space)
                .unwrap_or(SpaceId(1));
            let mut became_normal = false;
            let updated_tab = {
                let Some(tab) = state.model.tabs.iter_mut().find(|t| t.id == tab_id) else {
                    return Err(CommandError::TargetNotFound {
                        command: "tab.unpin".to_string(),
                        target: format!("tab {}", tab_id.0),
                    });
                };
                if tab.kind == TabKind::Pinned {
                    tab.kind = TabKind::Normal;
                    if tab.space_id.is_none() {
                        tab.space_id = Some(active_space);
                    }
                    became_normal = true;
                }
                tab.clone()
            };
            if became_normal {
                state.model.tab_windows.insert(tab_id, wid);
            }
            state.model.pinned_tabs.retain(|item| item.tab_id != tab_id);
            state.model.pinned_urls.remove(&tab_id);
            normalize_pinned_orders(&mut state.model.pinned_tabs);
            let pinned_urls = state.model.pinned_urls.clone();
            let windows_event = state.model.windows_changed_event();
            (updated_tab, state.model.pinned_tabs.clone(), pinned_urls, windows_event)
        };

        self.bus.publish(Event::TabUpdated { tab: updated_tab });
        self.bus.publish(Event::PinnedTabsChanged { pinned_tabs });
        self.bus.publish(Event::TabPinnedUrlsChanged { pinned_urls });
        self.bus.publish(windows_event);
        Ok(())
    }

    fn handle_tab_toggle_pin(&self, tab_id: TabId) -> CommandResult {
        let is_pinned = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state
                .model
                .tab(tab_id)
                .ok_or_else(|| CommandError::TargetNotFound {
                    command: "tab.toggle_pin".to_string(),
                    target: format!("tab {}", tab_id.0),
                })?
                .kind
                == TabKind::Pinned
        };
        if is_pinned {
            self.handle_tab_unpin(tab_id)
        } else {
            self.handle_tab_pin(tab_id)
        }
    }

    fn handle_tab_add_to_essentials(&self, tab_id: TabId) -> CommandResult {
        let (updated_tab, essentials, pinned_changed, updated_folder, promo_hidden, windows_event) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let wid = Self::resolve_window_locked(&state.model);
            if state.model.private_tabs.contains(&tab_id)
                || state.model.window(wid).is_some_and(|w| !w.kind.is_synced())
            {
                return Ok(());
            }
            let already_essential = state
                .model
                .tab(tab_id)
                .ok_or_else(|| CommandError::TargetNotFound {
                    command: "tab.add_to_essentials".to_string(),
                    target: format!("tab {}", tab_id.0),
                })?
                .kind
                == TabKind::Essential;
            if !already_essential && state.model.essentials.len() >= MAX_ESSENTIALS {
                return Err(CommandError::Failed(format!(
                    "essentials limit ({MAX_ESSENTIALS}) reached"
                )));
            }
            let tab = state.model.tabs.iter_mut().find(|t| t.id == tab_id).unwrap();
            let old_folder = tab.folder_id.take();
            let was_pinned = tab.kind == TabKind::Pinned;
            tab.kind = TabKind::Essential;
            tab.space_id = None;
            let updated_tab = tab.clone();
            // ZenWindowSync: essentials belong to all synced normal windows.
            state.model.tab_windows.remove(&tab_id);

            let mut updated_folder = None;
            if let Some(folder_id) = old_folder
                && let Some(folder) = state.model.folders.iter_mut().find(|f| f.id == folder_id)
            {
                folder.tab_ids.retain(|id| *id != tab_id);
                updated_folder = Some(folder.clone());
            }

            let pinned_changed = if was_pinned {
                state.model.pinned_tabs.retain(|item| item.tab_id != tab_id);
                normalize_pinned_orders(&mut state.model.pinned_tabs);
                Some(state.model.pinned_tabs.clone())
            } else {
                None
            };

            if !state.model.essentials.iter().any(|item| item.tab_id == tab_id) {
                let order = state.model.essentials.len();
                state.model.essentials.push(Essential { tab_id, order });
                normalize_essential_orders(&mut state.model.essentials);
            }

            let promo_hidden = if state.model.show_essentials_promo {
                state.model.show_essentials_promo = false;
                true
            } else {
                false
            };

            let windows_event = state.model.windows_changed_event();
            (
                updated_tab,
                state.model.essentials.clone(),
                pinned_changed,
                updated_folder,
                promo_hidden,
                windows_event,
            )
        };

        self.bus.publish(Event::TabUpdated { tab: updated_tab });
        self.bus.publish(Event::EssentialsChanged { essentials });
        if let Some(pinned_tabs) = pinned_changed {
            self.bus.publish(Event::PinnedTabsChanged { pinned_tabs });
        }
        if let Some(folder) = updated_folder {
            self.bus.publish(Event::FolderUpdated { folder });
        }
        if promo_hidden {
            self.bus.publish(Event::EssentialsPromoChanged { visible: false });
        }
        self.bus.publish(windows_event);
        Ok(())
    }

    fn handle_tab_remove_from_essentials(&self, tab_id: TabId) -> CommandResult {
        let (updated_tab, essentials, windows_event) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let wid = Self::resolve_window_locked(&state.model);
            let active_space = state
                .model
                .window(wid)
                .and_then(|w| w.active_space)
                .or(state.model.active_space)
                .unwrap_or(SpaceId(1));
            let mut became_normal = false;
            let updated_tab = {
                let Some(tab) = state.model.tabs.iter_mut().find(|t| t.id == tab_id) else {
                    return Err(CommandError::TargetNotFound {
                        command: "tab.remove_from_essentials".to_string(),
                        target: format!("tab {}", tab_id.0),
                    });
                };
                if tab.kind == TabKind::Essential {
                    tab.kind = TabKind::Normal;
                    tab.space_id = Some(active_space);
                    became_normal = true;
                }
                tab.clone()
            };
            if became_normal {
                state.model.tab_windows.insert(tab_id, wid);
            }
            state.model.essentials.retain(|item| item.tab_id != tab_id);
            normalize_essential_orders(&mut state.model.essentials);
            let windows_event = state.model.windows_changed_event();
            (updated_tab, state.model.essentials.clone(), windows_event)
        };

        self.bus.publish(Event::TabUpdated { tab: updated_tab });
        self.bus.publish(Event::EssentialsChanged { essentials });
        self.bus.publish(windows_event);
        Ok(())
    }

    fn handle_tab_toggle_essential(&self, tab_id: TabId) -> CommandResult {
        let is_essential = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state
                .model
                .tab(tab_id)
                .ok_or_else(|| CommandError::TargetNotFound {
                    command: "tab.toggle_essential".to_string(),
                    target: format!("tab {}", tab_id.0),
                })?
                .kind
                == TabKind::Essential
        };
        if is_essential {
            self.handle_tab_remove_from_essentials(tab_id)
        } else {
            self.handle_tab_add_to_essentials(tab_id)
        }
    }

    fn handle_tab_toggle_mute(&self, tab_id: TabId) -> CommandResult {
        let updated_tab = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(tab) = state.model.tabs.iter_mut().find(|t| t.id == tab_id) else {
                return Err(CommandError::TargetNotFound {
                    command: "tab.toggle_mute".to_string(),
                    target: format!("tab {}", tab_id.0),
                });
            };
            tab.is_muted = !tab.is_muted;
            tab.clone()
        };
        if let Some(source) = self.current_tab_source() {
            let _ = source.set_tab_muted(tab_id, updated_tab.is_muted);
        }
        self.bus.publish(Event::TabUpdated { tab: updated_tab });
        Ok(())
    }

    fn handle_tab_duplicate(&self, tab_id: TabId) -> CommandResult {
        let url = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state
                .model
                .tab(tab_id)
                .ok_or_else(|| CommandError::TargetNotFound {
                    command: "tab.duplicate".to_string(),
                    target: format!("tab {}", tab_id.0),
                })?
                .url
                .clone()
        };
        if let Some(source) = self.current_tab_source() {
            source.new_tab(Some(&url), Some(tab_id), true)
        } else {
            self.handle_stub_tab_new(Some(url), Some(tab_id), true)
        }
    }

    fn handle_tab_rename(&self, tab_id: TabId, title: String) -> CommandResult {
        let trimmed = title.split_whitespace().collect::<Vec<_>>().join(" ");
        let updated_tab = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(tab) = state.model.tabs.iter_mut().find(|t| t.id == tab_id) else {
                return Err(CommandError::TargetNotFound {
                    command: "tab.rename".to_string(),
                    target: format!("tab {}", tab_id.0),
                });
            };
            tab.custom_title = if trimmed.is_empty() { None } else { Some(trimmed) };
            tab.clone()
        };
        self.bus.publish(Event::TabUpdated { tab: updated_tab });
        self.show_toast("Tab renamed".to_string(), None, None);
        Ok(())
    }

    fn handle_tab_unload(&self, tab_id: TabId) -> CommandResult {
        let prev_effective = self.effective_keyed_tab();
        let prev_active = self.model().active_tab;
        let (
            unloaded_view_id,
            unloaded_tabs,
            next_active_for_focused,
            focused_active_changed,
            any_window_changed,
            split_events,
            glance_hidden,
            windows_event,
        ) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(tab_snapshot) = state.model.tab(tab_id).cloned() else {
                return Err(CommandError::TargetNotFound {
                    command: "tab.unload".to_string(),
                    target: format!("tab {}", tab_id.0),
                });
            };
            let unloaded_view_id = tab_snapshot.view_id;
            let unloaded_space = tab_snapshot.space_id;
            state.model.unloaded_tabs.insert(tab_id);
            state.model.discarded_tabs.insert(tab_id);

            // Detach an unloaded tab from any split group so sibling panes do not keep a blank unloaded slot.
            let mut first_remaining_in_split = None;
            let mut split_events = Vec::new();
            let mut dissolved_groups = Vec::new();
            let model = &mut state.model;
            for group in &mut model.split_groups {
                if group.tab_ids.contains(&tab_id) {
                    let mut tree = crate::split::effective_group_tree(group);
                    group.tab_ids.retain(|id| *id != tab_id);
                    if first_remaining_in_split.is_none() {
                        first_remaining_in_split = group
                            .tab_ids
                            .iter()
                            .copied()
                            .find(|id| !model.unloaded_tabs.contains(id));
                    }
                    if group.tab_ids.len() < 2 {
                        dissolved_groups.push(group.id);
                    } else {
                        if let Some(ref mut t) = tree {
                            crate::split::remove_leaf(t, tab_id);
                        }
                        if let Some(t) = tree {
                            crate::split::sync_group_from_tree(group, t);
                        } else {
                            group.ratios = crate::split::default_ratios(group.direction, group.tab_ids.len());
                        }
                        if group.zoomed_tab == Some(tab_id) {
                            group.zoomed_tab = None;
                        }
                        split_events.push(Event::SplitGroupUpdated { group: group.clone() });
                    }
                }
            }
            if (!dissolved_groups.is_empty() || !split_events.is_empty())
                && let Some(tab) = state.model.tabs.iter_mut().find(|t| t.id == tab_id)
            {
                tab.split_group_id = None;
            }
            for gid in dissolved_groups {
                state.model.split_groups.retain(|g| g.id != gid);
                for t in &mut state.model.tabs {
                    if t.split_group_id == Some(gid) {
                        t.split_group_id = None;
                    }
                }
                split_events.push(Event::SplitGroupRemoved { group_id: gid });
            }

            let focused_wid = state.model.focused_window();
            let pick_next_loaded_for_window =
                |model: &BrowserModel, recency: &[TabId], wid: WindowId| -> Option<TabId> {
                    let space = model.window(wid).and_then(|w| w.active_space).or(unloaded_space);
                    first_remaining_in_split
                        .filter(|id| {
                            !model.unloaded_tabs.contains(id)
                                && model.tab(*id).is_some_and(|t| model.is_tab_visible_in_window(t, wid))
                        })
                        .or_else(|| loaded_list_tab(model, recency, wid, space, &[tab_id]))
                };

            let affected_windows: Vec<WindowId> = state
                .model
                .windows
                .iter()
                .filter(|w| w.active_tab == Some(tab_id))
                .map(|w| w.id)
                .collect();
            let any_window_changed = !affected_windows.is_empty();
            let focused_active_changed = state.model.active_tab == Some(tab_id);
            for wid in affected_windows {
                let replacement = pick_next_loaded_for_window(&state.model, &state.vim.tab_recency, wid);
                if let Some(window) = state.model.window_mut(wid) {
                    window.active_tab = replacement;
                }
            }
            if focused_active_changed {
                state.model.active_tab = if let Some(fw) = focused_wid {
                    state.model.window(fw).and_then(|w| w.active_tab)
                } else {
                    let space_id = state.model.active_space.or(unloaded_space);
                    state
                        .model
                        .tabs
                        .iter()
                        .find(|t| {
                            t.id != tab_id
                                && !state.model.unloaded_tabs.contains(&t.id)
                                && !state.model.is_glance_tab(t.id)
                                && t.space_id == space_id
                                && t.kind != TabKind::Essential
                        })
                        .map(|t| t.id)
                };
            }
            let next_active_for_focused = state.model.active_tab;
            let glance_hidden = if (focused_active_changed || any_window_changed)
                && state
                    .model
                    .glance
                    .as_ref()
                    .is_some_and(|g| g.parent_tab_id == Some(tab_id) || g.tab_id == tab_id)
            {
                state.model.glance = None;
                true
            } else {
                false
            };
            let windows_event = state.model.windows_changed_event();
            (
                unloaded_view_id,
                (state.model.unloaded_tabs.clone(), state.model.discarded_tabs.clone()),
                next_active_for_focused,
                focused_active_changed,
                any_window_changed,
                split_events,
                glance_hidden,
                windows_event,
            )
        };

        for ev in split_events {
            self.bus.publish(ev);
        }
        if glance_hidden {
            self.publish_glances(crate::split::GlanceTransition::Hidden);
        }
        if let Some(source) = self.current_tab_source() {
            if focused_active_changed {
                if let Some(next_id) = next_active_for_focused {
                    let _ = source.activate_tab(next_id);
                } else {
                    self.bus.publish(windows_event);
                    self.bus.publish(Event::TabActivated { tab_id: None });
                    self.on_tab_switched_for_media(prev_active, None);
                    self.on_tab_switched_for_fullscreen(prev_active, None);
                    self.on_effective_page_changed(prev_effective);
                    self.sync_explorer_cursor_on_tab_activated(None);
                }
            } else if any_window_changed {
                self.bus.publish(windows_event);
            }
            let _ = source.unload_tab(tab_id);
        } else if focused_active_changed {
            self.bus.publish(windows_event);
            self.bus.publish(Event::TabActivated {
                tab_id: next_active_for_focused,
            });
            self.on_tab_switched_for_media(prev_active, next_active_for_focused);
            self.on_tab_switched_for_fullscreen(prev_active, next_active_for_focused);
            self.on_effective_page_changed(prev_effective);
            self.sync_explorer_cursor_on_tab_activated(next_active_for_focused);
        } else if any_window_changed {
            self.bus.publish(windows_event);
        }
        self.bus.publish(Event::TabUnloadedChanged {
            unloaded_tabs: unloaded_tabs.0,
            discarded_tabs: unloaded_tabs.1,
        });
        self.on_tab_removed_or_unloaded_for_media(tab_id, unloaded_view_id);
        self.on_tab_removed_for_fullscreen(tab_id);
        Ok(())
    }

    fn handle_tab_reset_pin(&self, tab_id: TabId, tab_source: Option<&Arc<dyn TabSource>>) -> CommandResult {
        let (updated_tab, reset_url) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(pinned_url) = state.model.pinned_urls.get(&tab_id).cloned() else {
                return Ok(());
            };
            let Some(tab) = state.model.tabs.iter_mut().find(|t| t.id == tab_id) else {
                return Err(CommandError::TargetNotFound {
                    command: "tab.reset_pin".to_string(),
                    target: format!("tab {}", tab_id.0),
                });
            };
            tab.url = pinned_url.clone();
            (tab.clone(), pinned_url)
        };
        if let Some(source) = tab_source {
            let _ = source.load_url(tab_id, &reset_url);
        }
        self.bus.publish(Event::TabUpdated { tab: updated_tab });
        Ok(())
    }

    /// Leaves `tab_id` for another loaded tab of the list, or for the empty tab when there is none.
    fn switch_away_from(&self, tab_id: TabId, tab_source: Option<&Arc<dyn TabSource>>) -> CommandResult {
        let next = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.model.active_tab != Some(tab_id) {
                return Ok(());
            }
            let wid = Self::resolve_window_locked(&state.model);
            let space = state.model.active_space;
            loaded_list_tab(&state.model, &state.vim.tab_recency, wid, space, &[tab_id])
        };
        match (next, tab_source) {
            (Some(next_id), Some(source)) => source.activate_tab(next_id),
            _ => {
                self.feed_tab_activated(next);
                Ok(())
            }
        }
    }

    fn handle_tab_pinned_close_action(&self, tab_id: TabId, tab_source: Option<&Arc<dyn TabSource>>) -> CommandResult {
        use crate::settings::PinnedTabCloseBehavior;
        let (behavior, already_unloaded) = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            (
                state.model.settings.pinned_tab_close_behavior,
                state.model.is_tab_unloaded(tab_id),
            )
        };
        if already_unloaded || behavior == PinnedTabCloseBehavior::Close {
            return if let Some(source) = tab_source {
                source.close_tab(tab_id, false)
            } else {
                self.handle_stub_tab_close(tab_id)
            };
        }
        match behavior {
            PinnedTabCloseBehavior::ResetUnloadSwitch => {
                self.handle_tab_reset_pin(tab_id, tab_source)?;
                self.handle_tab_unload(tab_id)
            }
            PinnedTabCloseBehavior::UnloadSwitch => self.handle_tab_unload(tab_id),
            PinnedTabCloseBehavior::ResetSwitch => {
                self.handle_tab_reset_pin(tab_id, tab_source)?;
                self.switch_away_from(tab_id, tab_source)
            }
            PinnedTabCloseBehavior::Switch => self.switch_away_from(tab_id, tab_source),
            PinnedTabCloseBehavior::Reset => self.handle_tab_reset_pin(tab_id, tab_source),
            PinnedTabCloseBehavior::Close => Ok(()),
        }
    }

    fn handle_tab_close_multiple(&self, tab_ids: Vec<TabId>, tab_source: Option<&Arc<dyn TabSource>>) -> CommandResult {
        if tab_ids.len() > 1 {
            self.show_a_tab_that_stays(&tab_ids, tab_source);
        }
        for tab_id in tab_ids {
            let tab_kind = {
                let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                state.model.tab(tab_id).map(|tab| tab.kind)
            };
            let Some(kind) = tab_kind else {
                continue;
            };
            if matches!(kind, TabKind::Pinned | TabKind::Essential) {
                let _ = self.handle_tab_unload(tab_id);
                continue;
            }
            if let Some(source) = tab_source {
                let _ = source.close_tab(tab_id, false);
            } else {
                let _ = self.handle_stub_tab_close(tab_id);
            }
        }
        Ok(())
    }

    fn handle_folder_unload_tabs(&self, folder_id: FolderId) -> CommandResult {
        let tab_ids: Vec<TabId> = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.model.folder(folder_id).is_none() {
                return Err(CommandError::TargetNotFound {
                    command: "folder.unload_tabs".to_string(),
                    target: format!("folder {}", folder_id.0),
                });
            }
            state
                .model
                .folder_tabs_deep(folder_id)
                .iter()
                .map(|tab| tab.id)
                .collect()
        };
        for tab_id in tab_ids {
            let _ = self.handle_tab_unload(tab_id);
        }
        Ok(())
    }

    /// Moves `folder_id` (with everything inside it) to position `target_index` among the folders of
    /// `parent_folder_id`, or among the space's top-level folders for `None`.
    fn handle_folder_reorder(
        &self,
        folder_id: FolderId,
        target_index: usize,
        parent_folder_id: Option<FolderId>,
    ) -> CommandResult {
        let (folders, folder_parents, expanded_parent) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(space_id) = state.model.folder(folder_id).map(|folder| folder.space_id) else {
                return Err(CommandError::TargetNotFound {
                    command: "folder.reorder".to_string(),
                    target: format!("folder {}", folder_id.0),
                });
            };
            if let Some(parent_id) = parent_folder_id {
                let Some(parent) = state.model.folder(parent_id) else {
                    return Err(CommandError::TargetNotFound {
                        command: "folder.reorder".to_string(),
                        target: format!("folder {}", parent_id.0),
                    });
                };
                if parent.space_id != space_id {
                    return Err(CommandError::InvalidArgument {
                        command: "folder.reorder".to_string(),
                        message: "a folder can only move into a folder of its own space".to_string(),
                    });
                }
                if state.model.folder_is_within(parent_id, folder_id) {
                    return Err(CommandError::InvalidArgument {
                        command: "folder.reorder".to_string(),
                        message: "a folder cannot move into itself".to_string(),
                    });
                }
                if !state.model.can_nest_folder(folder_id, Some(parent_id)) {
                    return Err(CommandError::Failed(format!(
                        "folders nest at most {MAX_FOLDER_DEPTH} levels deep"
                    )));
                }
            }

            let from_idx = state
                .model
                .folders
                .iter()
                .position(|f| f.id == folder_id)
                .expect("folder found above");
            let folder = state.model.folders.remove(from_idx);
            match parent_folder_id {
                Some(parent_id) => {
                    state.model.folder_parents.insert(folder_id, parent_id);
                }
                None => {
                    state.model.folder_parents.remove(&folder_id);
                }
            }
            // Siblings are the destination's other child folders; the moved folder goes before the sibling now at
            // `target_index`, or after the last one.
            let sibling_ids: Vec<FolderId> = state
                .model
                .child_folders(space_id, parent_folder_id)
                .into_iter()
                .map(|f| f.id)
                .collect();
            let insert_at = match sibling_ids.get(target_index) {
                Some(before) => state
                    .model
                    .folders
                    .iter()
                    .position(|f| f.id == *before)
                    .unwrap_or(state.model.folders.len()),
                None => match sibling_ids.last() {
                    Some(last) => {
                        let last_pos = state.model.folders.iter().position(|f| f.id == *last).unwrap_or(0);
                        last_pos + 1
                    }
                    None => match parent_folder_id.and_then(|p| state.model.folders.iter().position(|f| f.id == p)) {
                        Some(parent_pos) => parent_pos + 1,
                        None => state.model.folders.len(),
                    },
                },
            };
            let insert_at = insert_at.min(state.model.folders.len());
            state.model.folders.insert(insert_at, folder);

            // Dropping into a collapsed folder opens it, so the folder stays in sight.
            let mut expanded_parent = None;
            if let Some(parent_id) = parent_folder_id
                && let Some(parent) = state.model.folders.iter_mut().find(|f| f.id == parent_id)
                && parent.collapsed
            {
                parent.collapsed = false;
                expanded_parent = Some(parent.clone());
            }
            (
                state.model.folders.clone(),
                state.model.folder_parents.clone(),
                expanded_parent,
            )
        };
        self.bus.publish(Event::FolderHierarchyChanged {
            folders,
            folder_parents,
        });
        if let Some(folder) = expanded_parent {
            self.bus.publish(Event::FolderUpdated { folder });
        }
        self.sync_explorer_cursor_after_mutation();
        Ok(())
    }

    fn publish_folder_hierarchy(&self) {
        let (folders, folder_parents) = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            (state.model.folders.clone(), state.model.folder_parents.clone())
        };
        self.bus.publish(Event::FolderHierarchyChanged {
            folders,
            folder_parents,
        });
    }

    fn handle_tab_start_rename(&self, tab_id: TabId) -> CommandResult {
        self.request_view(ViewRequest::TabRename { tab_id });
        Ok(())
    }

    fn handle_tab_move(&self, tab_id: TabId, target: TabMoveTarget) -> CommandResult {
        let (tabs, essentials, pinned_tabs, folders, split_events) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(tab_pos) = state.model.tabs.iter().position(|t| t.id == tab_id) else {
                return Err(CommandError::TargetNotFound {
                    command: "tab.move".to_string(),
                    target: format!("tab {}", tab_id.0),
                });
            };

            let active_space = state.model.active_space.unwrap_or(SpaceId(1));
            let old_space = state.model.tabs[tab_pos].space_id;
            let old_folder = state.model.tabs[tab_pos].folder_id;
            let old_kind = state.model.tabs[tab_pos].kind;

            // Validate destination space/folder before mutating state. A split view stays whole while its tabs move
            // within the section they are in.
            let leaves_its_section = match target {
                TabMoveTarget::Normal { space_id, .. } => {
                    let resolved = space_id.unwrap_or(active_space);
                    if state.model.space(resolved).is_none() {
                        return Err(CommandError::TargetNotFound {
                            command: "tab.move".to_string(),
                            target: format!("space {}", resolved.0),
                        });
                    }
                    old_space != Some(resolved)
                }
                TabMoveTarget::Pinned { space_id, .. } => {
                    let resolved = space_id.unwrap_or(active_space);
                    if state.model.space(resolved).is_none() {
                        return Err(CommandError::TargetNotFound {
                            command: "tab.move".to_string(),
                            target: format!("space {}", resolved.0),
                        });
                    }
                    old_kind != TabKind::Pinned || old_space != Some(resolved)
                }
                TabMoveTarget::Folder { folder_id, .. } => {
                    if state.model.folder(folder_id).is_none() {
                        return Err(CommandError::TargetNotFound {
                            command: "tab.move".to_string(),
                            target: format!("folder {}", folder_id.0),
                        });
                    }
                    old_folder != Some(folder_id)
                }
                TabMoveTarget::Essential { .. } => {
                    let already_essential = state.model.essentials.iter().any(|e| e.tab_id == tab_id);
                    if !already_essential && state.model.essentials.len() >= MAX_ESSENTIALS {
                        return Err(CommandError::Failed(format!(
                            "essentials limit ({MAX_ESSENTIALS}) reached"
                        )));
                    }
                    !already_essential
                }
            };

            let split_events = if leaves_its_section {
                page_layouts::detach_from_groups(&mut state, &[tab_id], None)
            } else {
                Vec::new()
            };

            // Strip old section memberships.
            state.model.essentials.retain(|item| item.tab_id != tab_id);
            state.model.pinned_tabs.retain(|item| item.tab_id != tab_id);
            for folder in &mut state.model.folders {
                folder.tab_ids.retain(|id| *id != tab_id);
            }

            let mut tab = state.model.tabs.remove(tab_pos);

            match target {
                TabMoveTarget::Normal { space_id, index } => {
                    let dest_space = space_id.unwrap_or(active_space);
                    tab.kind = TabKind::Normal;
                    tab.space_id = Some(dest_space);
                    tab.folder_id = None;

                    let normal_positions: Vec<usize> = state
                        .model
                        .tabs
                        .iter()
                        .enumerate()
                        .filter(|(_, t)| {
                            t.kind == TabKind::Normal && t.space_id == Some(dest_space) && t.folder_id.is_none()
                        })
                        .map(|(idx, _)| idx)
                        .collect();
                    let insert_pos = if normal_positions.is_empty() {
                        state.model.tabs.len()
                    } else if index >= normal_positions.len() {
                        normal_positions[normal_positions.len() - 1] + 1
                    } else {
                        normal_positions[index]
                    };
                    state.model.tabs.insert(insert_pos, tab);
                }
                TabMoveTarget::Pinned { space_id, index } => {
                    let dest_space = space_id.unwrap_or(active_space);
                    tab.kind = TabKind::Pinned;
                    tab.space_id = Some(dest_space);
                    tab.folder_id = None;
                    let insert_idx = tab_pos.min(state.model.tabs.len());
                    state.model.tabs.insert(insert_idx, tab);

                    let mut space_pinned: Vec<TabId> = state
                        .model
                        .pinned_tabs
                        .iter()
                        .filter(|item| item.space_id == dest_space)
                        .map(|item| item.tab_id)
                        .collect();
                    let clamped = index.min(space_pinned.len());
                    space_pinned.insert(clamped, tab_id);
                    state.model.pinned_tabs.retain(|item| item.space_id != dest_space);
                    for (order, id) in space_pinned.into_iter().enumerate() {
                        state.model.pinned_tabs.push(PinnedTab {
                            tab_id: id,
                            space_id: dest_space,
                            order,
                        });
                    }
                }
                TabMoveTarget::Folder { folder_id, index } => {
                    let folder_space = state.model.folder(folder_id).unwrap().space_id;
                    tab.kind = TabKind::Normal;
                    tab.space_id = Some(folder_space);
                    tab.folder_id = Some(folder_id);
                    let insert_idx = tab_pos.min(state.model.tabs.len());
                    state.model.tabs.insert(insert_idx, tab);
                    if let Some(folder) = state.model.folders.iter_mut().find(|f| f.id == folder_id) {
                        let clamped = index.min(folder.tab_ids.len());
                        folder.tab_ids.insert(clamped, tab_id);
                    }
                }
                TabMoveTarget::Essential { index } => {
                    tab.kind = TabKind::Essential;
                    tab.space_id = None;
                    tab.folder_id = None;
                    let insert_idx = tab_pos.min(state.model.tabs.len());
                    state.model.tabs.insert(insert_idx, tab);

                    let mut ordered: Vec<TabId> = state.model.essentials.iter().map(|item| item.tab_id).collect();
                    let clamped = index.min(ordered.len());
                    ordered.insert(clamped, tab_id);
                    state.model.essentials = ordered
                        .into_iter()
                        .enumerate()
                        .map(|(order, id)| Essential { tab_id: id, order })
                        .collect();
                }
            }

            normalize_essential_orders(&mut state.model.essentials);
            normalize_pinned_orders(&mut state.model.pinned_tabs);

            (
                state.model.tabs.clone(),
                state.model.essentials.clone(),
                state.model.pinned_tabs.clone(),
                state.model.folders.clone(),
                split_events,
            )
        };

        for event in split_events {
            self.bus.publish(event);
        }
        self.bus.publish(Event::TabsReordered {
            tabs,
            essentials,
            pinned_tabs,
            folders,
        });
        Ok(())
    }

    fn handle_tab_move_to_folder(&self, tab_id: TabId, folder_id: Option<FolderId>) -> CommandResult {
        let target = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(tab) = state.model.tab(tab_id) else {
                return Err(CommandError::TargetNotFound {
                    command: "tab.move_to_folder".to_string(),
                    target: format!("tab {}", tab_id.0),
                });
            };
            match folder_id {
                Some(folder_id) => {
                    let Some(folder) = state.model.folder(folder_id) else {
                        return Err(CommandError::TargetNotFound {
                            command: "tab.move_to_folder".to_string(),
                            target: format!("folder {}", folder_id.0),
                        });
                    };
                    TabMoveTarget::Folder {
                        folder_id,
                        index: folder.tab_ids.len(),
                    }
                }
                None => {
                    let space_id = tab.space_id.or(state.model.active_space);
                    let count = space_id
                        .map(|sid| state.model.normal_tabs_in_space(sid).len())
                        .unwrap_or(0);
                    TabMoveTarget::Normal { space_id, index: count }
                }
            }
        };
        self.handle_tab_move(tab_id, target)
    }

    fn handle_tabs_move_to_folder(&self, tab_ids: Vec<TabId>, folder_id: Option<FolderId>) -> CommandResult {
        let mut unique = Vec::with_capacity(tab_ids.len());
        for id in tab_ids {
            if !unique.contains(&id) {
                unique.push(id);
            }
        }
        if unique.is_empty() {
            return Err(CommandError::InvalidArgument {
                command: "tabs.move_to_folder".to_string(),
                message: "at least one tab_id is required".to_string(),
            });
        }
        {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(fid) = folder_id
                && state.model.folder(fid).is_none()
            {
                return Err(CommandError::TargetNotFound {
                    command: "tabs.move_to_folder".to_string(),
                    target: format!("folder {}", fid.0),
                });
            }
            for &id in &unique {
                if state.model.tab(id).is_none() {
                    return Err(CommandError::TargetNotFound {
                        command: "tabs.move_to_folder".to_string(),
                        target: format!("tab {}", id.0),
                    });
                }
            }
        }
        for id in unique {
            self.handle_tab_move_to_folder(id, folder_id)?;
        }
        Ok(())
    }

    fn handle_tab_move_to_space(&self, tab_id: TabId, space_id: SpaceId) -> CommandResult {
        let (target, was_active_in_old_space) = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(tab) = state.model.tab(tab_id) else {
                return Err(CommandError::TargetNotFound {
                    command: "tab.move_to_space".to_string(),
                    target: format!("tab {}", tab_id.0),
                });
            };
            if state.model.space(space_id).is_none() {
                return Err(CommandError::TargetNotFound {
                    command: "tab.move_to_space".to_string(),
                    target: format!("space {}", space_id.0),
                });
            }
            let target = match tab.kind {
                TabKind::Pinned => TabMoveTarget::Pinned {
                    space_id: Some(space_id),
                    index: state.model.pinned_tabs_in_space(space_id).len(),
                },
                TabKind::Normal | TabKind::Essential | TabKind::Background => TabMoveTarget::Normal {
                    space_id: Some(space_id),
                    index: state.model.normal_tabs_in_space(space_id).len(),
                },
            };
            let was_active = state.model.active_tab == Some(tab_id) && state.model.active_space != Some(space_id);
            (target, was_active)
        };

        self.handle_tab_move(tab_id, target)?;

        if was_active_in_old_space {
            let replacement = {
                let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                state.model.tabs_in_active_space_order().first().copied()
            };
            if let (Some(source), Some(next_id)) = (self.current_tab_source(), replacement) {
                let _ = source.activate_tab(next_id);
            } else {
                self.feed_tab_activated(replacement);
            }
        }
        Ok(())
    }

    fn handle_folder_create(
        &self,
        name: Option<String>,
        space_id: Option<SpaceId>,
        tab_id: Option<TabId>,
        parent_folder_id: Option<FolderId>,
    ) -> CommandResult {
        let unnamed = name.as_deref().is_none_or(|n| n.trim().is_empty());
        let folder_id = self.create_folder(name, space_id, tab_id, parent_folder_id)?;
        // An unnamed folder opens straight into its inline rename, as "New Folder…" promises.
        if unnamed {
            self.request_view(ViewRequest::FolderRename { folder_id });
        }
        Ok(())
    }

    fn handle_folder_group_tabs(
        &self,
        name: Option<String>,
        tab_ids: Vec<TabId>,
        force_new: bool,
        parent_folder_id: Option<FolderId>,
    ) -> CommandResult {
        let mut unique: Vec<TabId> = Vec::with_capacity(tab_ids.len());
        for id in tab_ids {
            if !unique.contains(&id) {
                unique.push(id);
            }
        }
        if unique.is_empty() {
            return Err(CommandError::InvalidArgument {
                command: "folder.group_tabs".to_string(),
                message: "at least one tab_id is required".to_string(),
            });
        }
        let (anchor_tab, existing_folder, target_space) = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let mut valid = Vec::with_capacity(unique.len());
            for id in unique {
                if state.model.tab(id).is_some() {
                    valid.push(id);
                } else {
                    return Err(CommandError::TargetNotFound {
                        command: "folder.group_tabs".to_string(),
                        target: format!("tab {}", id.0),
                    });
                }
            }
            let first = valid[0];
            let anchor = state.model.tab(first).expect("validated");
            let space = parent_folder_id
                .and_then(|pid| state.model.folder(pid))
                .map(|f| f.space_id)
                .or(anchor.space_id)
                .or(state.model.active_space);
            (valid, anchor.folder_id, space)
        };

        if !force_new
            && parent_folder_id.is_none()
            && let Some(folder_id) = existing_folder
        {
            let start_idx = {
                let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                state.model.folder(folder_id).map_or(0, |f| f.tab_ids.len())
            };
            for (offset, &tab_id) in anchor_tab[1..].iter().enumerate() {
                self.handle_tab_move(
                    tab_id,
                    TabMoveTarget::Folder {
                        folder_id,
                        index: start_idx + offset,
                    },
                )?;
            }
            return Ok(());
        }

        let unnamed = name.as_deref().is_none_or(|n| n.trim().is_empty());
        let folder_id = self.create_folder(name, target_space, Some(anchor_tab[0]), parent_folder_id)?;
        for (offset, &tab_id) in anchor_tab[1..].iter().enumerate() {
            self.handle_tab_move(
                tab_id,
                TabMoveTarget::Folder {
                    folder_id,
                    index: offset + 1,
                },
            )?;
        }
        if unnamed {
            self.request_view(ViewRequest::FolderRename { folder_id });
        }
        Ok(())
    }

    /// Creates a folder (inside `parent_folder_id` if given) and returns its id.
    pub(crate) fn create_folder(
        &self,
        name: Option<String>,
        space_id: Option<SpaceId>,
        tab_id: Option<TabId>,
        parent_folder_id: Option<FolderId>,
    ) -> Result<FolderId, CommandError> {
        let (folder, moved_tab_id, parent, uncollapsed_pinned) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(parent_id) = parent_folder_id
                && state.model.folder(parent_id).is_none()
            {
                return Err(CommandError::TargetNotFound {
                    command: "folder.create".to_string(),
                    target: format!("folder {}", parent_id.0),
                });
            }
            let target_space = parent_folder_id
                .and_then(|id| state.model.folder(id))
                .map(|folder| folder.space_id)
                .or(space_id)
                .or_else(|| tab_id.and_then(|id| state.model.tab(id)).and_then(|t| t.space_id))
                .or(state.model.active_space)
                .ok_or_else(|| CommandError::TargetNotFound {
                    command: "folder.create".to_string(),
                    target: "active space".to_string(),
                })?;
            if state.model.space(target_space).is_none() {
                return Err(CommandError::TargetNotFound {
                    command: "folder.create".to_string(),
                    target: format!("space {}", target_space.0),
                });
            }
            if let Some(id) = tab_id
                && state.model.tab(id).is_none()
            {
                return Err(CommandError::TargetNotFound {
                    command: "folder.create".to_string(),
                    target: format!("tab {}", id.0),
                });
            }
            // A folder made from a tab that already sits in a folder goes inside that folder, where the tab was.
            let parent = parent_folder_id.or_else(|| {
                tab_id
                    .and_then(|id| state.model.tab(id))
                    .and_then(|tab| tab.folder_id)
                    .filter(|folder_id| {
                        state
                            .model
                            .folder(*folder_id)
                            .is_some_and(|f| f.space_id == target_space)
                    })
            });
            if let Some(parent_id) = parent
                && state.model.folder_depth(parent_id) + 1 >= MAX_FOLDER_DEPTH
            {
                return Err(CommandError::Failed(format!(
                    "folders nest at most {MAX_FOLDER_DEPTH} levels deep"
                )));
            }

            let folder_id = FolderId(state.next_folder_id);
            state.next_folder_id += 1;
            let folder_name = name
                .as_ref()
                .map(|n| n.trim().to_string())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "New Folder".to_string());
            let folder = Folder {
                id: folder_id,
                space_id: target_space,
                name: folder_name,
                icon: "folder".to_string(),
                collapsed: false,
                tab_ids: Vec::new(),
            };
            // A new subfolder goes after its parent's other subfolders.
            let insert_at = match parent {
                Some(parent_id) => {
                    let mut subtree = state.model.folder_subtree(parent_id);
                    subtree.retain(|id| *id != folder_id);
                    subtree
                        .last()
                        .and_then(|last| state.model.folders.iter().position(|f| f.id == *last))
                        .map(|pos| pos + 1)
                        .unwrap_or(state.model.folders.len())
                }
                None => state.model.folders.len(),
            };
            state.model.folders.insert(insert_at, folder.clone());
            if let Some(parent_id) = parent {
                state.model.folder_parents.insert(folder_id, parent_id);
                if let Some(parent_folder) = state.model.folders.iter_mut().find(|f| f.id == parent_id) {
                    parent_folder.collapsed = false;
                }
            }
            let uncollapsed_pinned = state
                .model
                .collapsed_pinned_spaces
                .remove(&target_space)
                .then(|| state.model.collapsed_pinned_spaces.clone());
            (folder, tab_id, parent, uncollapsed_pinned)
        };

        let folder_id = folder.id;
        self.bus.publish(Event::FolderCreated { folder });
        if parent.is_some() {
            self.publish_folder_hierarchy();
        }
        if let Some(collapsed_pinned_spaces) = uncollapsed_pinned {
            self.bus.publish(Event::PinnedCollapsedChanged {
                collapsed_pinned_spaces,
            });
        }
        if let Some(tab_id) = moved_tab_id {
            self.handle_tab_move(tab_id, TabMoveTarget::Folder { folder_id, index: 0 })?;
        }
        Ok(folder_id)
    }

    fn handle_folder_rename(&self, folder_id: FolderId, name: String) -> CommandResult {
        let trimmed = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if trimmed.is_empty() {
            return Err(CommandError::InvalidArgument {
                command: "folder.rename".to_string(),
                message: "folder name must not be empty".to_string(),
            });
        }
        let updated = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(folder) = state.model.folders.iter_mut().find(|f| f.id == folder_id) else {
                return Err(CommandError::TargetNotFound {
                    command: "folder.rename".to_string(),
                    target: format!("folder {}", folder_id.0),
                });
            };
            folder.name = trimmed;
            folder.clone()
        };
        self.bus.publish(Event::FolderUpdated { folder: updated });
        Ok(())
    }

    fn handle_folder_start_rename(&self, folder_id: FolderId) -> CommandResult {
        let exists = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.folder(folder_id).is_some()
        };
        if !exists {
            return Err(CommandError::TargetNotFound {
                command: "folder.start_rename".to_string(),
                target: format!("folder {}", folder_id.0),
            });
        }
        self.request_view(ViewRequest::FolderRename { folder_id });
        Ok(())
    }

    fn handle_folder_toggle_collapsed(&self, folder_id: FolderId) -> CommandResult {
        let updated = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(folder) = state.model.folders.iter_mut().find(|f| f.id == folder_id) else {
                return Err(CommandError::TargetNotFound {
                    command: "folder.toggle_collapsed".to_string(),
                    target: format!("folder {}", folder_id.0),
                });
            };
            folder.collapsed = !folder.collapsed;
            folder.clone()
        };
        self.bus.publish(Event::FolderUpdated { folder: updated });
        Ok(())
    }

    /// Removes the folder and puts what was inside it, tabs and subfolders, where the folder was.
    fn handle_folder_unpack(&self, folder_id: FolderId) -> CommandResult {
        let (updated_tabs, updated_parent) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(pos) = state.model.folders.iter().position(|f| f.id == folder_id) else {
                return Err(CommandError::TargetNotFound {
                    command: "folder.unpack".to_string(),
                    target: format!("folder {}", folder_id.0),
                });
            };
            let parent = state.model.folder_parent(folder_id);
            let child_ids: Vec<FolderId> = {
                let space_id = state.model.folders[pos].space_id;
                state
                    .model
                    .child_folders(space_id, Some(folder_id))
                    .into_iter()
                    .map(|f| f.id)
                    .collect()
            };
            let folder = state.model.folders.remove(pos);
            state.model.folder_parents.remove(&folder_id);
            for child in child_ids {
                match parent {
                    Some(parent_id) => {
                        state.model.folder_parents.insert(child, parent_id);
                    }
                    None => {
                        state.model.folder_parents.remove(&child);
                    }
                }
            }
            let mut changed = Vec::new();
            for tab in &mut state.model.tabs {
                if tab.folder_id == Some(folder_id) || folder.tab_ids.contains(&tab.id) {
                    tab.folder_id = parent;
                    tab.space_id = Some(folder.space_id);
                    changed.push(tab.clone());
                }
            }
            let mut updated_parent = None;
            if let Some(parent_id) = parent
                && let Some(parent_folder) = state.model.folders.iter_mut().find(|f| f.id == parent_id)
            {
                let at = parent_folder.tab_ids.len();
                for (offset, tab) in changed.iter().enumerate() {
                    if !parent_folder.tab_ids.contains(&tab.id) {
                        parent_folder.tab_ids.insert(at + offset, tab.id);
                    }
                }
                updated_parent = Some(parent_folder.clone());
            }
            (changed, updated_parent)
        };
        for tab in updated_tabs {
            self.bus.publish(Event::TabUpdated { tab });
        }
        self.bus.publish(Event::FolderDeleted { folder_id });
        if let Some(folder) = updated_parent {
            self.bus.publish(Event::FolderUpdated { folder });
        }
        self.publish_folder_hierarchy();
        Ok(())
    }

    /// Deletes the folder, every folder inside it, and closes all their tabs.
    fn handle_folder_delete(&self, folder_id: FolderId) -> CommandResult {
        let (removed_folders, child_tabs) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.model.folder(folder_id).is_none() {
                return Err(CommandError::TargetNotFound {
                    command: "folder.delete".to_string(),
                    target: format!("folder {}", folder_id.0),
                });
            }
            let subtree = state.model.folder_subtree(folder_id);
            let mut ids: Vec<TabId> = Vec::new();
            for id in &subtree {
                if let Some(folder) = state.model.folder(*id) {
                    ids.extend(folder.tab_ids.iter().copied());
                }
            }
            for tab in &state.model.tabs {
                if tab.folder_id.is_some_and(|f| subtree.contains(&f)) && !ids.contains(&tab.id) {
                    ids.push(tab.id);
                }
            }
            state.model.folders.retain(|f| !subtree.contains(&f.id));
            state.model.folder_parents.retain(|child, _| !subtree.contains(child));
            (subtree, ids)
        };

        for id in removed_folders {
            self.bus.publish(Event::FolderDeleted { folder_id: id });
        }
        self.publish_folder_hierarchy();
        let tab_source = self.current_tab_source();
        for tab_id in child_tabs {
            if let Some(source) = &tab_source {
                source.close_tab(tab_id, false)?;
            } else {
                self.handle_stub_tab_close(tab_id)?;
            }
        }
        self.sync_explorer_cursor_after_mutation();
        Ok(())
    }

    fn handle_notification_dismiss(&self, notification_id: NotificationId) -> CommandResult {
        let removed = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let before = state.model.sidebar_notifications.len();
            state
                .model
                .sidebar_notifications
                .retain(|item| item.id != notification_id);
            state.model.sidebar_notifications.len() != before
        };
        if !removed {
            return Err(CommandError::TargetNotFound {
                command: "notification.dismiss".to_string(),
                target: format!("notification {}", notification_id.0),
            });
        }
        self.bus
            .publish(Event::SidebarNotificationDismissed { notification_id });
        Ok(())
    }

    fn handle_split_add(&self, tab_id: TabId, direction: SplitDirection) -> CommandResult {
        let group = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(active_tab_id) = state.model.active_tab else {
                return Err(CommandError::TargetNotFound {
                    command: "split.add".to_string(),
                    target: "active tab".to_string(),
                });
            };
            if state.model.tab(tab_id).is_none() {
                return Err(CommandError::TargetNotFound {
                    command: "split.add".to_string(),
                    target: format!("tab {}", tab_id.0),
                });
            }
            if active_tab_id == tab_id {
                return Err(CommandError::InvalidArgument {
                    command: "split.add".to_string(),
                    message: "cannot split a tab with itself".to_string(),
                });
            }
            let space_id = state.model.active_space.unwrap_or(SpaceId(1));
            if let Some(existing) = state
                .model
                .split_groups
                .iter_mut()
                .find(|group| group.tab_ids.contains(&active_tab_id))
            {
                if !existing.tab_ids.contains(&tab_id) {
                    let mut tree = crate::split::effective_group_tree(existing).unwrap_or_else(|| {
                        crate::split::build_tree(existing.direction, &existing.tab_ids, &existing.ratios).unwrap()
                    });
                    let zone = match direction {
                        SplitDirection::Vertical => crate::split::DropZone::Bottom,
                        SplitDirection::Horizontal | SplitDirection::Grid => crate::split::DropZone::Right,
                    };
                    crate::split::split_into_leaf(&mut tree, active_tab_id, tab_id, zone, 0.5);
                    crate::split::sync_group_from_tree(existing, tree);
                } else {
                    existing.direction = direction;
                    existing.ratios = crate::split::default_ratios(direction, existing.tab_ids.len());
                    existing.tree = crate::split::build_tree(direction, &existing.tab_ids, &existing.ratios);
                }
                existing.zoomed_tab = None;
                let group_id = existing.id;
                let updated = existing.clone();
                if let Some(tab) = state.model.tabs.iter_mut().find(|tab| tab.id == tab_id) {
                    tab.split_group_id = Some(group_id);
                }
                updated
            } else {
                let id = SplitGroupId(state.next_split_id);
                state.next_split_id += 1;
                let tab_ids = vec![active_tab_id, tab_id];
                let ratios = vec![0.5, 0.5];
                let tree = crate::split::build_tree(direction, &tab_ids, &ratios);
                let group = SplitGroup {
                    id,
                    space_id,
                    direction,
                    tab_ids,
                    ratios,
                    tree,
                    zoomed_tab: None,
                };
                for member_id in [active_tab_id, tab_id] {
                    if let Some(tab) = state.model.tabs.iter_mut().find(|tab| tab.id == member_id) {
                        tab.split_group_id = Some(id);
                    }
                }
                state.model.split_groups.push(group.clone());
                group
            }
        };

        self.bus.publish(Event::SplitGroupUpdated { group });
        Ok(())
    }

    fn handle_panel_toggle(&self, panel_id: SidePanelId) -> CommandResult {
        let (known, will_open, ai_enabled) = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let known = state
                .model
                .contributions
                .side_panels
                .iter()
                .any(|panel| panel.id == panel_id);
            let will_open = !state.vim.open_panels.contains(&panel_id);
            (known, will_open, state.model.settings.ai_enabled)
        };
        if !known {
            return Err(CommandError::TargetNotFound {
                command: "panel.toggle".to_string(),
                target: format!("panel {}", panel_id.as_str()),
            });
        }
        if will_open && !ai_enabled && Self::is_ai_panel(&panel_id) {
            return Ok(());
        }
        if will_open {
            self.enforce_panel_open_rules(&panel_id);
        }
        self.request_view(ViewRequest::PanelToggle { panel_id });
        Ok(())
    }

    fn publish_webchat_state(&self) {
        let (sites, active_site_id, pending_prompt, dictating, contributions, settings) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let active_site = state.model.active_chat_site().cloned();
            let settings = Self::remember_chat_sites(&mut state.model);
            let site_id_str = active_site
                .as_ref()
                .map(|s| s.id.0.clone())
                .unwrap_or_else(|| "chatgpt".to_string());
            let site_name = active_site
                .as_ref()
                .map(|s| s.name.clone())
                .unwrap_or_else(|| "ChatGPT".to_string());
            let essentials_count = state.model.essentials.len();
            let vim_enabled = state.model.vim_mode_enabled;
            state.model.contributions.menu_entries = crate::menus::builtin_menu_entries_for_site(
                vim_enabled,
                &state.model.chat_sites,
                &site_id_str,
                &site_name,
                essentials_count,
            );
            (
                state.model.chat_sites.clone(),
                state.model.active_chat_site_id.clone(),
                state.model.webchat_pending_prompt.clone(),
                state.model.webchat_dictating,
                state.model.contributions.clone(),
                settings,
            )
        };
        self.bus.publish(Event::WebChatChanged {
            sites,
            active_site_id,
            pending_prompt,
            dictating,
        });
        self.bus.publish(Event::ContributionsChanged { contributions });
        if let Some(settings) = settings {
            self.bus.publish(Event::BrowserSettingsChanged { settings });
        }
    }

    /// Writes the chosen chat site and the added ones into the settings, and returns them if that changed them. No
    /// site chosen yet leaves the saved one alone.
    fn remember_chat_sites(model: &mut BrowserModel) -> Option<crate::settings::BrowserSettings> {
        let custom: Vec<_> = model
            .chat_sites
            .iter()
            .filter(|site| site.is_custom)
            .map(crate::webchat::WebChatCustomSite::of)
            .collect();
        let chosen = model
            .active_chat_site_id
            .as_ref()
            .map_or_else(|| model.settings.webchat_site.clone(), |id| id.0.clone());
        if model.settings.webchat_site == chosen && model.settings.webchat_custom_sites == custom {
            return None;
        }
        model.settings.webchat_site = chosen;
        model.settings.webchat_custom_sites = custom;
        Some(model.settings.clone())
    }

    fn handle_webchat_toggle(&self) -> CommandResult {
        self.handle_panel_toggle(SidePanelId::new(crate::webchat::WEBCHAT_PANEL_ID))
    }

    fn handle_webchat_select_site(&self, site_id: ChatSiteId) -> CommandResult {
        let (known, status_update) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.model.chat_sites.iter().any(|site| site.id == site_id) {
                state.model.active_chat_site_id = Some(site_id.clone());
                let mut status_changed = false;
                if let Some(entry) = state.model.webchat_site_status.get_mut(&site_id)
                    && entry.unseen
                {
                    entry.unseen = false;
                    status_changed = true;
                }
                (true, status_changed.then(|| state.model.webchat_site_status.clone()))
            } else {
                (false, None)
            }
        };
        if !known {
            return Err(CommandError::TargetNotFound {
                command: "webchat.select_site".to_string(),
                target: format!("chat site {}", site_id.0),
            });
        }
        self.request_view(ViewRequest::WebChatMarkSeen { site_id });
        if let Some(status) = status_update {
            self.bus.publish(Event::WebChatStatusChanged { status });
        }
        self.publish_webchat_state();
        Ok(())
    }

    fn handle_webchat_add_site(&self, name: Option<String>, url: String) -> CommandResult {
        let normalized =
            crate::webchat::normalize_chat_site_url(&url).ok_or_else(|| CommandError::InvalidArgument {
                command: "webchat.add_site".to_string(),
                message: format!("invalid web chat URL `{url}`"),
            })?;
        let (mut id, display_name) = crate::webchat::derive_custom_site_identity(&normalized, name.as_deref());
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let base = id.0.clone();
            let mut suffix = 2usize;
            while state.model.chat_sites.iter().any(|site| site.id == id) {
                id = ChatSiteId::new(format!("{base}-{suffix}"));
                suffix += 1;
            }
            let added = crate::webchat::WebChatCustomSite {
                id: id.0.clone(),
                name: display_name,
                url: normalized,
            };
            state.model.chat_sites.push(added.into_site());
            state.model.active_chat_site_id = Some(id);
        }
        self.publish_webchat_state();
        Ok(())
    }

    fn handle_webchat_remove_site(&self, site_id: ChatSiteId) -> CommandResult {
        let removed = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let before = state.model.chat_sites.len();
            state.model.chat_sites.retain(|site| site.id != site_id);
            if state.model.active_chat_site_id.as_ref() == Some(&site_id) {
                state.model.active_chat_site_id = state.model.chat_sites.first().map(|s| s.id.clone());
            }
            state.model.chat_sites.len() != before
        };
        if !removed {
            return Err(CommandError::TargetNotFound {
                command: "webchat.remove_site".to_string(),
                target: format!("chat site {}", site_id.0),
            });
        }
        self.publish_webchat_state();
        Ok(())
    }

    fn resolve_chat_site_id(&self, site_id: Option<ChatSiteId>, command: &str) -> Result<ChatSiteId, CommandError> {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let target = site_id
            .or_else(|| state.model.active_chat_site().map(|s| s.id.clone()))
            .ok_or_else(|| CommandError::TargetNotFound {
                command: command.to_string(),
                target: "active chat site".to_string(),
            })?;
        if !state.model.chat_sites.iter().any(|s| s.id == target) {
            return Err(CommandError::TargetNotFound {
                command: command.to_string(),
                target: format!("chat site {}", target.0),
            });
        }
        Ok(target)
    }

    fn handle_webchat_reload(&self, site_id: Option<ChatSiteId>) -> CommandResult {
        let target = self.resolve_chat_site_id(site_id, "webchat.reload")?;
        self.request_view(ViewRequest::WebChatReload { site_id: target });
        Ok(())
    }

    fn handle_webchat_new_chat(&self, site_id: Option<ChatSiteId>) -> CommandResult {
        let target = self.resolve_chat_site_id(site_id, "webchat.new_chat")?;
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.webchat_pending_prompt = None;
        }
        self.request_view(ViewRequest::WebChatNavigateHome { site_id: target });
        self.publish_webchat_state();
        Ok(())
    }

    fn handle_webchat_open_in_tab(&self, site_id: Option<ChatSiteId>) -> CommandResult {
        let target = self.resolve_chat_site_id(site_id, "webchat.open_in_tab")?;
        let url = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state
                .model
                .chat_sites
                .iter()
                .find(|s| s.id == target)
                .map(|s| s.url.clone())
        };
        if let Some(url) = url {
            self.invoke(Command::TabNew {
                url: Some(url),
                after: None,
                activate: true,
            })?;
        }
        Ok(())
    }

    fn handle_webchat_set_dictating(&self, listening: bool) -> CommandResult {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.webchat_dictating = listening;
        }
        self.publish_webchat_state();
        Ok(())
    }

    fn handle_webchat_ask(&self, site_id: ChatSiteId, prompt: String) -> CommandResult {
        let active_tab = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if !state.model.chat_sites.iter().any(|site| site.id == site_id) {
                return Err(CommandError::TargetNotFound {
                    command: "webchat.ask".to_string(),
                    target: format!("chat site {}", site_id.0),
                });
            }
            state.model.active_chat_site_id = Some(site_id.clone());
            state.model.webchat_pending_prompt = Some((site_id.clone(), prompt.clone()));
            state.model.active_tab
        };
        self.publish_webchat_state();
        self.request_view(ViewRequest::PanelOpen {
            panel_id: SidePanelId::new(crate::webchat::WEBCHAT_PANEL_ID),
            focus: true,
        });
        self.request_view(ViewRequest::WebChatAskRun {
            request: Box::new(crate::webchat::WebChatAskRequest {
                target: crate::webchat::WebChatAskTarget::Site(Some(site_id)),
                tab_id: active_tab,
                literal_prompt: Some(prompt),
                send: true,
                ..Default::default()
            }),
        });
        Ok(())
    }

    fn handle_webchat_ask_run(&self, mut request: crate::webchat::WebChatAskRequest) -> CommandResult {
        if let Some(ref lang) = request.lang {
            let code = crate::webchat::language_code_from_label_or_code(lang);
            let _ = self.handle_webchat_set_language(code.clone());
            request.lang = Some(code);
        }
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if request.tab_id.is_none() {
                request.tab_id = state.model.active_tab;
            }
            if let crate::webchat::WebChatAskTarget::Site(Some(ref site_id)) = request.target {
                if !state.model.chat_sites.iter().any(|site| site.id == *site_id) {
                    return Err(CommandError::TargetNotFound {
                        command: "webchat.ask".to_string(),
                        target: format!("chat site {}", site_id.0),
                    });
                }
                state.model.active_chat_site_id = Some(site_id.clone());
            }
        }
        self.publish_webchat_state();
        self.request_view(ViewRequest::WebChatAskRun {
            request: Box::new(request),
        });
        Ok(())
    }

    fn handle_webchat_set_language(&self, code: String) -> CommandResult {
        let trimmed = code.trim();
        if trimmed.is_empty() {
            return Err(CommandError::InvalidArgument {
                command: "webchat.set_language".to_string(),
                message: "language code must not be empty".to_string(),
            });
        }
        let normalized = crate::webchat::language_code_from_label_or_code(trimmed);
        let (languages, settings) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let next = crate::webchat::with_recent_language(&state.model.webchat_recent_languages, &normalized);
            state.model.webchat_recent_languages = next.clone();
            state.model.settings.webchat_recent_languages = next.clone();
            (next, state.model.settings.clone())
        };
        self.bus.publish(Event::WebChatLanguagesChanged { languages });
        self.bus.publish(Event::BrowserSettingsChanged { settings });
        Ok(())
    }

    fn handle_webchat_ask_prepared(&self, token: String, prompt_id: String, send: bool) -> CommandResult {
        self.request_view(ViewRequest::WebChatAskPrepared { token, prompt_id, send });
        Ok(())
    }

    fn handle_webchat_pick_image_chosen(
        &self,
        tab_id: Option<TabId>,
        mark: String,
        site_id: Option<ChatSiteId>,
        all: bool,
    ) -> CommandResult {
        let resolved_tab = tab_id.or_else(|| {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.active_tab
        });
        let target = if all {
            crate::webchat::WebChatAskTarget::All
        } else {
            crate::webchat::WebChatAskTarget::Site(site_id)
        };
        self.request_view(ViewRequest::WebChatAskRun {
            request: Box::new(crate::webchat::WebChatAskRequest {
                target,
                tab_id: resolved_tab,
                kind: Some(crate::webchat::AskKind::Image),
                image_mark: Some(mark),
                ..Default::default()
            }),
        });
        Ok(())
    }

    fn handle_webchat_attach(
        &self,
        site_id: Option<ChatSiteId>,
        paths: Vec<std::path::PathBuf>,
        image: Option<Box<crate::webchat::WebChatImageAttachment>>,
    ) -> CommandResult {
        if let Some(ref sid) = site_id {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if !state.model.chat_sites.iter().any(|site| &site.id == sid) {
                return Err(CommandError::TargetNotFound {
                    command: "webchat.attach".to_string(),
                    target: format!("chat site {}", sid.0),
                });
            }
        }
        self.request_view(ViewRequest::WebChatAttach { site_id, paths, image });
        Ok(())
    }

    fn handle_webchat_drop_data(
        &self,
        site_id: Option<ChatSiteId>,
        text: Option<String>,
        urls: Vec<String>,
        title: Option<String>,
        local_x: Option<f32>,
        local_y: Option<f32>,
    ) -> CommandResult {
        if let Some(ref sid) = site_id {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if !state.model.chat_sites.iter().any(|site| &site.id == sid) {
                return Err(CommandError::TargetNotFound {
                    command: "webchat.drop_data".to_string(),
                    target: format!("chat site {}", sid.0),
                });
            }
        }
        self.request_view(ViewRequest::WebChatDropData {
            site_id,
            text,
            urls,
            title,
            local_x,
            local_y,
        });
        Ok(())
    }

    fn handle_webchat_account_select(&self, account_id: String) -> CommandResult {
        let trimmed = account_id.trim();
        let (accounts, active_account_id, same_as_browser, settings) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if !state.model.webchat_accounts.iter().any(|a| a.id == trimmed) {
                return Err(CommandError::TargetNotFound {
                    command: "webchat.account_select".to_string(),
                    target: format!("webchat account {trimmed}"),
                });
            }
            state.model.webchat_active_account_id = trimmed.to_string();
            state.model.webchat_same_as_browser = false;
            state.model.settings.webchat_active_account_id = trimmed.to_string();
            state.model.settings.webchat_same_as_browser = false;
            (
                state.model.webchat_accounts.clone(),
                state.model.webchat_active_account_id.clone(),
                state.model.webchat_same_as_browser,
                state.model.settings.clone(),
            )
        };
        self.bus.publish(Event::WebChatAccountsChanged {
            accounts,
            active_account_id,
            same_as_browser,
        });
        self.bus.publish(Event::BrowserSettingsChanged { settings });
        Ok(())
    }

    fn handle_webchat_account_add(&self, name: Option<String>) -> CommandResult {
        let (accounts, active_account_id, same_as_browser, settings) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let mut num = state.model.webchat_accounts.len() + 1;
            let id = loop {
                let candidate = format!("account-{num}");
                if !state.model.webchat_accounts.iter().any(|a| a.id == candidate) {
                    break candidate;
                }
                num += 1;
            };
            let label = name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("Account {num}"));
            state.model.webchat_accounts.push(crate::webchat::WebChatAccount {
                id: id.clone(),
                name: label,
            });
            state.model.webchat_active_account_id = id.clone();
            state.model.webchat_same_as_browser = false;
            state.model.settings.webchat_accounts = state.model.webchat_accounts.clone();
            state.model.settings.webchat_active_account_id = id;
            state.model.settings.webchat_same_as_browser = false;
            (
                state.model.webchat_accounts.clone(),
                state.model.webchat_active_account_id.clone(),
                state.model.webchat_same_as_browser,
                state.model.settings.clone(),
            )
        };
        self.bus.publish(Event::WebChatAccountsChanged {
            accounts,
            active_account_id,
            same_as_browser,
        });
        self.bus.publish(Event::BrowserSettingsChanged { settings });
        Ok(())
    }

    fn handle_webchat_account_remove(&self, account_id: String) -> CommandResult {
        let trimmed = account_id.trim();
        let (accounts, active_account_id, same_as_browser, settings, removed_container) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.model.webchat_accounts.len() <= 1 {
                return Err(CommandError::InvalidArgument {
                    command: "webchat.account_remove".to_string(),
                    message: "cannot remove the last webchat account".to_string(),
                });
            }
            let Some(pos) = state.model.webchat_accounts.iter().position(|a| a.id == trimmed) else {
                return Err(CommandError::TargetNotFound {
                    command: "webchat.account_remove".to_string(),
                    target: format!("webchat account {trimmed}"),
                });
            };
            let removed = state.model.webchat_accounts.remove(pos);
            if state.model.webchat_active_account_id == removed.id {
                state.model.webchat_active_account_id = state.model.webchat_accounts[0].id.clone();
            }
            state.model.settings.webchat_accounts = state.model.webchat_accounts.clone();
            state.model.settings.webchat_active_account_id = state.model.webchat_active_account_id.clone();
            let container = crate::webchat::webchat_container_name(&removed.id, false).unwrap_or_default();
            (
                state.model.webchat_accounts.clone(),
                state.model.webchat_active_account_id.clone(),
                state.model.webchat_same_as_browser,
                state.model.settings.clone(),
                container,
            )
        };
        if !removed_container.is_empty() {
            self.request_view(ViewRequest::WebChatAccountRemoved {
                container: removed_container,
            });
        }
        self.bus.publish(Event::WebChatAccountsChanged {
            accounts,
            active_account_id,
            same_as_browser,
        });
        self.bus.publish(Event::BrowserSettingsChanged { settings });
        Ok(())
    }

    fn handle_webchat_account_set_same_as_browser(&self, enabled: bool) -> CommandResult {
        let (accounts, active_account_id, same_as_browser, settings) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.webchat_same_as_browser = enabled;
            state.model.settings.webchat_same_as_browser = enabled;
            (
                state.model.webchat_accounts.clone(),
                state.model.webchat_active_account_id.clone(),
                state.model.webchat_same_as_browser,
                state.model.settings.clone(),
            )
        };
        self.bus.publish(Event::WebChatAccountsChanged {
            accounts,
            active_account_id,
            same_as_browser,
        });
        self.bus.publish(Event::BrowserSettingsChanged { settings });
        Ok(())
    }

    fn handle_theme_set(&self, scheme: Option<ThemeScheme>, overrides: Option<ThemeOverrides>) -> CommandResult {
        if let Some(overrides) = &overrides {
            if let Some(opacity) = overrides.glass.opacity
                && (!(0.0..=1.0).contains(&opacity) || opacity.is_nan())
            {
                return Err(CommandError::InvalidArgument {
                    command: "theme.set".to_string(),
                    message: "glass opacity must be between 0.0 and 1.0".to_string(),
                });
            }
            if let Some(blur) = overrides.glass.blur
                && (blur < 0.0 || blur.is_nan())
            {
                return Err(CommandError::InvalidArgument {
                    command: "theme.set".to_string(),
                    message: "glass blur radius must be non-negative".to_string(),
                });
            }
        }

        // Choosing a theme chooses it for websites too, in what the profile's engine saves as well. Another scheme for
        // them only, chosen before, would otherwise win over it.
        let websites = self
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .model
            .theme
            .websites;
        if scheme.is_some() && websites != ThemeScheme::System {
            self.handle_theme_set_websites(ThemeScheme::System)?;
        }

        let (updated, settings_update) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let mut settings_changed = false;
            if let Some(scheme) = scheme {
                state.model.theme.scheme = scheme;
                if state.model.settings.theme_scheme != scheme.as_str() {
                    state.model.settings.theme_scheme = scheme.as_str().to_string();
                    settings_changed = true;
                }
            }
            if let Some(overrides) = overrides {
                state.model.theme.overrides = overrides;
            }
            (
                state.model.theme.clone(),
                settings_changed.then(|| state.model.settings.clone()),
            )
        };

        self.bus.publish(Event::SettingsChanged { theme: updated });
        if let Some(settings) = settings_update {
            self.bus.publish(Event::BrowserSettingsChanged { settings });
        }
        Ok(())
    }

    fn handle_theme_set_websites(&self, scheme: ThemeScheme) -> CommandResult {
        if let Some(source) = self.current_tab_source() {
            source.change_engine_settings(serde_json::json!({
                "appearance": { "websiteColorScheme": scheme.as_str() }
            }))?;
        }
        self.feed_engine_website_scheme(scheme);
        Ok(())
    }

    /// Makes websites follow the theme, once in a profile, and says whether to save the settings. The scheme of websites
    /// used to be on `about:settings` only, so a profile could ask websites for a light design forever while Zendia was
    /// dark, and nothing in Zendia said so. What the user chooses since then stays.
    pub fn follow_theme_on_websites_once(&self) -> bool {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.model.settings.websites_follow_theme_done {
                return false;
            }
            if state.model.theme.websites == ThemeScheme::System {
                state.model.settings.websites_follow_theme_done = true;
                return true;
            }
        }
        if let Err(error) = self.handle_theme_set_websites(ThemeScheme::System) {
            eprintln!("zendia: could not make websites follow the theme: {error}");
            return false;
        }
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.model.settings.websites_follow_theme_done = true;
        true
    }

    /// Mirrors what the engine says websites are asked to show, which `about:settings` can change as well.
    pub fn feed_engine_website_scheme(&self, scheme: ThemeScheme) {
        let theme = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.model.theme.websites == scheme {
                return;
            }
            state.model.theme.websites = scheme;
            state.model.theme.clone()
        };
        self.bus.publish(Event::SettingsChanged { theme });
    }

    fn handle_layout_set_toolbar_layout(&self, layout: ToolbarLayout) -> CommandResult {
        let updated = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let prev_expanded = state.model.layout.sidebar_expanded;
            state.model.layout.toolbar_layout = layout;
            state.model.layout.sidebar_expanded = !matches!(layout, ToolbarLayout::Collapsed);
            if state.model.layout.sidebar_expanded != prev_expanded {
                state.model.focus.essentials_popover_open = false;
            }
            state.model.layout.normalize_compact_state();
            state.model.layout.clone()
        };
        self.bus.publish(Event::LayoutSettingsChanged { layout: updated });
        self.sync_explorer_cursor_after_mutation();
        Ok(())
    }

    fn handle_layout_set_compact_mode(&self, enabled: bool) -> CommandResult {
        let updated = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.user_customized_compact = true;
            state.model.layout.compact_mode = enabled;
            state.model.layout.normalize_compact_state();
            state.model.layout.clone()
        };
        self.bus.publish(Event::LayoutSettingsChanged { layout: updated });
        Ok(())
    }

    fn handle_sidebar_toggle_expanded(&self) -> CommandResult {
        let updated = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let next_expanded = !state.model.layout.sidebar_expanded;
            state.model.layout.sidebar_expanded = next_expanded;
            state.model.focus.essentials_popover_open = false;
            if next_expanded && state.model.layout.toolbar_layout == ToolbarLayout::Collapsed {
                state.model.layout.toolbar_layout = ToolbarLayout::Multiple;
            }
            state.model.layout.normalize_compact_state();
            state.model.layout.clone()
        };
        self.bus.publish(Event::LayoutSettingsChanged { layout: updated });
        self.sync_explorer_cursor_after_mutation();
        Ok(())
    }

    fn handle_sidebar_set_expanded(&self, expanded: bool) -> CommandResult {
        let updated = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.model.layout.sidebar_expanded != expanded {
                state.model.focus.essentials_popover_open = false;
            }
            state.model.layout.sidebar_expanded = expanded;
            if !expanded {
                state.model.layout.toolbar_layout = ToolbarLayout::Collapsed;
            } else if state.model.layout.toolbar_layout == ToolbarLayout::Collapsed {
                state.model.layout.toolbar_layout = ToolbarLayout::Multiple;
            }
            state.model.layout.normalize_compact_state();
            state.model.layout.clone()
        };
        self.bus.publish(Event::LayoutSettingsChanged { layout: updated });
        self.sync_explorer_cursor_after_mutation();
        Ok(())
    }

    fn handle_sidebar_set_side(&self, side: SidebarSide) -> CommandResult {
        let updated = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.layout.sidebar_side = side;
            state.model.layout.normalize_compact_state();
            state.model.layout.clone()
        };
        self.bus.publish(Event::LayoutSettingsChanged { layout: updated });
        Ok(())
    }

    fn handle_sidebar_set_width(&self, width: f32) -> CommandResult {
        if !width.is_finite() {
            return Err(CommandError::InvalidArgument {
                command: "sidebar.set_width".to_string(),
                message: "sidebar width must be a finite number".to_string(),
            });
        }
        let updated = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let clamped = crate::shell_layout::clamp_sidebar_width_for_layout(&state.model.layout, width);
            state.model.layout.sidebar_width = clamped;
            state.model.layout.clone()
        };
        self.bus.publish(Event::LayoutSettingsChanged { layout: updated });
        Ok(())
    }

    fn handle_vim_set_enabled(&self, enabled: bool) -> CommandResult {
        let (updated_contributions, updated_layout) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.set_vim_mode_enabled(enabled);
            let layout_change = if !state.user_customized_compact {
                state.model.layout.compact_mode = enabled;
                if enabled {
                    state.model.layout.compact_hide = crate::model::CompactHide::Both;
                }
                state.model.layout.normalize_compact_state();
                Some(state.model.layout.clone())
            } else {
                None
            };
            (state.model.contributions.clone(), layout_change)
        };
        self.bus.publish(Event::VimModeChanged { enabled });
        self.bus.publish(Event::ContributionsChanged {
            contributions: updated_contributions,
        });
        if let Some(layout) = updated_layout {
            self.bus.publish(Event::LayoutSettingsChanged { layout });
        }
        if !enabled {
            self.clear_focus_on_vim_disabled();
            self.on_vim_mode_disabled();
            self.reset_vim_page_mode();
            self.clear_page_hints_on_vim_disabled();
        } else {
            self.sync_published_vim_state();
        }
        Ok(())
    }

    fn handle_stub_zoom(&self, next_zoom: impl FnOnce(f32) -> f32) -> CommandResult {
        let (tab_id, zoom_level) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let eff = state.model.effective_keyed_tab();
            let current = eff
                .map(|id| state.model.zoom_for_tab(id))
                .unwrap_or(state.model.zoom_level);
            let updated = next_zoom(current).clamp(0.3, 3.0);
            let rounded = (updated * 100.0).round() / 100.0;
            state.model.zoom_level = rounded;
            if let Some(id) = eff {
                state.model.tab_zoom.insert(id, rounded);
            }
            (eff, rounded)
        };
        if let Some(tab_id) = tab_id {
            self.bus.publish(Event::TabZoomChanged { tab_id, zoom_level });
        }
        self.bus.publish(Event::ZoomChanged { zoom_level });
        Ok(())
    }

    /// Updates the reported zoom level for `tab_id` from an external [`TabSource`] (`JMP-01`, `SL-03`).
    pub fn feed_zoom_level_for_tab(&self, tab_id: TabId, zoom_level: f32) {
        let rounded = (zoom_level.clamp(0.3, 3.0) * 100.0).round() / 100.0;
        let (tab_changed, active_changed) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let prev_tab = state.model.tab_zoom.get(&tab_id).copied();
            let tab_changed = prev_tab.is_none_or(|prev| (prev - rounded).abs() >= 0.001);
            if tab_changed {
                state.model.tab_zoom.insert(tab_id, rounded);
            }
            let is_effective = state.model.effective_keyed_tab() == Some(tab_id);
            let active_changed = is_effective && (state.model.zoom_level - rounded).abs() >= 0.001;
            if active_changed {
                state.model.zoom_level = rounded;
            }
            (tab_changed, active_changed)
        };
        if tab_changed {
            self.bus.publish(Event::TabZoomChanged {
                tab_id,
                zoom_level: rounded,
            });
        }
        if active_changed {
            self.bus.publish(Event::ZoomChanged { zoom_level: rounded });
        }
    }

    /// Updates the reported zoom level from an external [`TabSource`] (such as Ladybird's Hub).
    pub fn feed_zoom_level(&self, zoom_level: f32) {
        if let Some(tab_id) = self.effective_keyed_tab() {
            self.feed_zoom_level_for_tab(tab_id, zoom_level);
            return;
        }
        let rounded = (zoom_level.clamp(0.3, 3.0) * 100.0).round() / 100.0;
        let changed = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if (state.model.zoom_level - rounded).abs() < 0.001 {
                false
            } else {
                state.model.zoom_level = rounded;
                true
            }
        };
        if changed {
            self.bus.publish(Event::ZoomChanged { zoom_level: rounded });
        }
    }
}

impl StubBackend {
    /// Sends `request` to the view of the window that invoked the running command, or to the focused window when the
    /// caller has none.
    fn request_view(&self, request: ViewRequest) {
        self.track_panel_view_request(&request);
        self.bus.publish(Event::ViewRequested {
            window: INVOKING_WINDOW.get(),
            request,
        });
    }
}

impl BrowserCore for StubBackend {
    fn model(&self) -> BrowserModel {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .model
            .clone()
    }

    fn model_for_window(&self, window_id: WindowId) -> BrowserModel {
        StubBackend::model_for_window(self, window_id)
    }

    fn subscribe(&self) -> Subscription {
        self.bus.subscribe()
    }

    fn invoke(&self, command: Command) -> CommandResult {
        let name = command.name().to_string();
        let tab_source = self.current_tab_source();

        match command {
            Command::TabNew { url, after, activate } => {
                let wid = self.invoking_or_focused_window();
                let is_private = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.window(wid).is_some_and(|w| w.is_private)
                };
                if url.is_none()
                    && after.is_none()
                    && activate
                    && let Some(tab_id) = self.unused_empty_tab(wid)
                {
                    return self.invoke(Command::TabActivate { tab_id });
                }
                let url = url.map(|u| self.apply_https_only_upgrade(&u, is_private));
                if let Some(source) = tab_source {
                    source.new_tab_in_window(wid, url.as_deref(), after, activate, is_private)
                } else {
                    self.handle_stub_tab_new_in_window(wid, url, after, activate)
                }
            }
            command @ (Command::TabNewAt { .. }
            | Command::SpaceOpenUrl { .. }
            | Command::DndDrop { .. }
            | Command::DndAsk { .. }) => self.handle_dnd_command(command, tab_source),
            command @ (Command::PageDialogAnswer { .. } | Command::PageDialogColor { .. }) => {
                self.handle_page_dialog_command(command)
            }
            command @ (Command::PasskeyPromptShow { .. }
            | Command::PasskeyPromptAnswer { .. }
            | Command::PasskeysLoad
            | Command::PasskeyRemove { .. }) => self.handle_passkey_command(command),
            command @ Command::HttpAuthAnswer { .. } => self.handle_http_auth_command(command),
            command @ (Command::WebShareChoose { .. } | Command::WebShareCancel { .. }) => {
                self.handle_web_share_command(command)
            }
            command @ (Command::ProtocolHandlerSetAction { .. }
            | Command::ProtocolHandlerRemove { .. }
            | Command::StorageAccessForget { .. }) => self.handle_protocol_handler_command(command),
            command @ (Command::PrintSet { .. } | Command::PrintRun | Command::PrintCancel) => {
                self.handle_print_command(command)
            }
            command @ (Command::PasswordsOpen
            | Command::PasswordPromptAnswer { .. }
            | Command::PasswordPromptShow { .. }
            | Command::LoginSave { .. }
            | Command::LoginRemove { .. }
            | Command::LoginsRemoveAll
            | Command::LoginNeverSaveRemove { .. }
            | Command::LoginsImport { .. }
            | Command::LoginsExport { .. }
            | Command::LoginDropdownMove { .. }
            | Command::LoginDropdownPick { .. }
            | Command::LoginDropdownClose
            | Command::LoginGeneratePassword { .. }
            | Command::LoginFillSaved { .. }
            | Command::PasswordsSetPrimary { .. }
            | Command::PasswordsUnlock { .. }) => self.handle_passwords_command(command),
            command @ (Command::AutofillPromptAnswer { .. }
            | Command::AutofillPromptShow { .. }
            | Command::AutofillAddressSave { .. }
            | Command::AutofillCardSave { .. }
            | Command::AutofillRemove { .. }
            | Command::FormHistoryRemove { .. }
            | Command::FormHistoryClear) => self.handle_autofill_command(command),
            command @ (Command::AccountSignIn { .. }
            | Command::AccountSignOut { .. }
            | Command::AccountReconnect
            | Command::AccountManage
            | Command::AccountOpenMenu
            | Command::AccountConfirmLink { .. }
            | Command::SyncNow
            | Command::SyncDisconnect
            | Command::SyncTurnOn
            | Command::SyncPromptSignOut
            | Command::SyncPromptDisconnect
            | Command::SyncSetEngines { .. }
            | Command::SyncSetDeviceName { .. }
            | Command::SyncManageDevices
            | Command::SyncRefreshDevices
            | Command::SyncConfirmRemoteSpaceDelete { .. }
            | Command::SyncRestartService
            | Command::TabSendToDevice { .. }
            | Command::TabCloseOnDevice { .. }
            | Command::SyncedTabsOpen) => self.handle_sync_command(command),
            Command::BackgroundTabsToggle
            | Command::BackgroundTabsOpen { .. }
            | Command::BackgroundTabsClose
            | Command::BackgroundTabNew { .. }
            | Command::BackgroundTabPromote { .. }
            | Command::BackgroundTabDemote { .. }
            | Command::BackgroundTabTogglePin { .. }
            | Command::BackgroundTabSleep { .. }
            | Command::BackgroundTabWake { .. }
            | Command::BackgroundTabClose { .. }
            | Command::BackgroundTabsCloseAgentRun { .. }
            | Command::BackgroundTabsCloseFinishedAgents => self.handle_background_tabs_command(command, tab_source),
            Command::TabClose { tab_id, force } => {
                // The shown Glance is the page in front, so closing the tab closes it, with its animation (Zen's
                // `manageTabClose`).
                let shown_glance = self
                    .state
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .model
                    .glance
                    .as_ref()
                    .map(|glance| glance.tab_id);
                if let Some(glance_tab) = shown_glance
                    && (tab_id.is_none() || tab_id == Some(glance_tab))
                {
                    return self.handle_page_layout_command(Command::GlanceClose { has_focused: false }, tab_source);
                }
                if tab_id.is_none() {
                    let (wid, has_active_tab, has_list_tabs) = {
                        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                        let model = &state.model;
                        let wid = Self::resolve_window_locked(model);
                        let window = model.window(wid);
                        let has_active_tab = window.and_then(|w| w.active_tab).is_some();
                        let space = window.and_then(|w| w.active_space);
                        let has_list_tabs = model.tabs.iter().any(|tab| {
                            !matches!(tab.kind, TabKind::Essential | TabKind::Background)
                                && space.zip(tab.space_id).is_none_or(|(wanted, own)| wanted == own)
                                && model.is_tab_visible_in_window(tab, wid)
                                && !model.is_glance_tab(tab.id)
                        });
                        (wid, has_active_tab, has_list_tabs)
                    };
                    if !has_active_tab {
                        // Zen `zen.tabs.close-window-with-empty = true`: pressing Ctrl+W on an empty space closes the
                        // window. On the empty tab of a space that still lists tabs, there is nothing to close.
                        if has_list_tabs {
                            return Ok(());
                        }
                        return self.request_window_close(Some(wid));
                    }
                }
                let target = self.resolve_target_tab(tab_id, &name)?;
                let is_pinned_or_essential = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state
                        .model
                        .tab(target)
                        .is_some_and(|tab| matches!(tab.kind, TabKind::Pinned | TabKind::Essential))
                };
                // Pressing Ctrl+W / <leader>bd on an Essential or Pinned tab unloads it in place instead of
                // removing it, preserving its entry and page URL so reopening it reloads cleanly.
                if !force && is_pinned_or_essential {
                    return self.handle_tab_unload(target);
                }
                if let Some(source) = tab_source {
                    source.close_tab(target, force)
                } else {
                    self.handle_stub_tab_close(target)
                }
            }
            Command::TabActivate { tab_id } => {
                let target = self.resolve_target_tab(Some(tab_id), &name)?;
                if self.model().is_background_tab(target) {
                    return self.reveal_background_tab(target, tab_source);
                }
                if let Some(source) = tab_source {
                    source.activate_tab(target)
                } else {
                    self.feed_tab_activated(Some(target));
                    Ok(())
                }
            }
            Command::TabNext | Command::TabPrevious => {
                let delta = if matches!(command, Command::TabNext) { 1 } else { -1 };
                let Some(next_id) = self.adjacent_tab_id(delta) else {
                    return Ok(());
                };
                if let Some(source) = tab_source {
                    source.activate_tab(next_id)
                } else {
                    self.feed_tab_activated(Some(next_id));
                    Ok(())
                }
            }
            Command::TabSwitchRecent => {
                let recent = self.model().settings.ctrl_tab_switches_recent;
                let next = if recent {
                    self.last_used_tab_id()
                } else {
                    self.adjacent_tab_id(1)
                };
                let Some(next_id) = next else {
                    return Ok(());
                };
                if let Some(source) = tab_source {
                    source.activate_tab(next_id)
                } else {
                    self.feed_tab_activated(Some(next_id));
                    Ok(())
                }
            }
            Command::LocationFocus => {
                self.request_view(ViewRequest::LocationFocus);
                Ok(())
            }
            Command::AddressBarOpen {
                new_tab: true,
                initial_query: None,
                ..
            } if self.home_page_for_new_tabs().is_some() => self.invoke(Command::TabNew {
                url: self.home_page_for_new_tabs(),
                after: None,
                activate: true,
            }),
            Command::AddressBarRecordChoice { used, seen } => {
                let learner = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.results_learner.record(used.as_deref(), &seen);
                    state.model.results_learner.clone()
                };
                if let Some(path) = crate::results_learner::learner_profile_path()
                    && let Err(error) = crate::results_learner::save_learner(&path, &learner)
                {
                    eprintln!("zendia: failed to save address-bar-learner.json: {error}");
                }
                self.bus.publish(Event::ResultsLearnerChanged { learner });
                Ok(())
            }
            Command::ToolbarCustomize => {
                self.state
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .model
                    .toolbar_customizer_open = true;
                self.bus.publish(Event::ToolbarCustomizerChanged { open: true });
                Ok(())
            }
            Command::ToolbarCustomizeClose => {
                self.state
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .model
                    .toolbar_customizer_open = false;
                self.bus.publish(Event::ToolbarCustomizerChanged { open: false });
                Ok(())
            }
            Command::ToolbarItemSetVisible { item_id, visible } => self.change_toolbar(|model| {
                let hidden = &mut model.settings.toolbar_hidden;
                hidden.retain(|id| *id != item_id);
                if !visible && !crate::model::toolbar_item_is_fixed(&item_id) {
                    hidden.push(item_id.clone());
                }
            }),
            Command::ToolbarItemMove { item_id, delta } => self.change_toolbar(|model| {
                let items = model.customized_toolbar_items();
                let Some(item) = items.iter().find(|item| item.id.as_str() == item_id) else {
                    return;
                };
                let Some(area) = model.layout.toolbar_area_of(item) else {
                    return;
                };
                let mut in_area: Vec<&crate::contributions::ToolbarItem> = items
                    .iter()
                    .filter(|other| model.layout.toolbar_area_of(other) == Some(area))
                    .collect();
                in_area.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.id.cmp(&b.id)));
                let mut ids: Vec<String> = in_area.iter().map(|other| other.id.as_str().to_string()).collect();
                let Some(from) = ids.iter().position(|id| *id == item_id) else {
                    return;
                };
                let to = (from as i64 + delta as i64).clamp(0, ids.len() as i64 - 1) as usize;
                let moved = ids.remove(from);
                ids.insert(to, moved);
                let order = &mut model.settings.toolbar_order;
                order.retain(|id| !ids.contains(id));
                order.extend(ids);
            }),
            Command::ToolbarReset => self.change_toolbar(|model| {
                model.settings.toolbar_hidden.clear();
                model.settings.toolbar_order.clear();
            }),
            Command::NavigationHome => {
                let home = self
                    .state
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .model
                    .settings
                    .home_page
                    .clone();
                if home.is_empty() {
                    self.invoke(Command::AddressBarOpen {
                        new_tab: false,
                        initial_query: None,
                        filter: Default::default(),
                    })
                } else {
                    self.invoke(Command::NavigationLoadUrl {
                        tab_id: None,
                        input: home,
                    })
                }
            }
            Command::AddressBarOpen {
                new_tab,
                initial_query,
                filter,
            } => {
                self.request_view(ViewRequest::AddressBarOpen {
                    new_tab,
                    initial_query,
                    filter,
                });
                Ok(())
            }
            Command::AddressBarSubmit { input, new_tab } => self.handle_address_bar_submit(input, new_tab, tab_source),
            Command::AddressBarSwitchToTab { tab_id } => self.handle_address_bar_switch_to_tab(tab_id, tab_source),
            Command::AddressBarCopyCurrentUrl => {
                let url = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.active_tab().map(|tab| tab.url.clone()).unwrap_or_default()
                };
                if !url.is_empty() {
                    self.record_yank(&url);
                    self.bus.publish(Event::ClipboardCopyRequested { text: url });
                    self.show_toast(crate::toasts::messages::COPIED_CURRENT_URL.to_string(), None, None);
                }
                Ok(())
            }
            Command::PaletteOpen { initial_query } => {
                self.request_view(ViewRequest::PaletteOpen { initial_query });
                Ok(())
            }
            Command::SitePanelToggle => {
                self.request_view(ViewRequest::SitePanelToggle);
                Ok(())
            }
            Command::LibraryToggle { section } => {
                self.request_view(ViewRequest::LibraryToggle { section });
                Ok(())
            }
            Command::LibraryOpen { section } => {
                let in_library_mode = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.input_mode == InputMode::Library
                };
                if section.is_none() && in_library_mode {
                    self.request_view(ViewRequest::LibraryVimAction {
                        action: crate::chrome_actions::LibraryVimAction::Activate,
                        count: 1,
                    });
                } else {
                    self.request_view(ViewRequest::LibraryOpen { section });
                }
                Ok(())
            }
            Command::LibraryClose => {
                self.request_view(ViewRequest::LibraryClose);
                Ok(())
            }
            Command::LibraryFocusSet { focused } => {
                let (vim_enabled, current_mode) = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    (state.model.vim_mode_enabled, state.model.input_mode)
                };
                if vim_enabled {
                    if focused && current_mode != InputMode::Library {
                        self.set_chrome_mode(InputMode::Library);
                    } else if !focused && current_mode == InputMode::Library {
                        self.leave_chrome_mode();
                    }
                }
                Ok(())
            }
            Command::HistoryOpen {
                entry_id,
                url,
                new_tab,
                in_background,
            } => {
                let (resolved_url, updated_closed_tabs) = if let Some(u) = url {
                    (Some(u), None)
                } else if let Some(id) = entry_id {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    if let Some(found) = state.model.history.iter().find(|entry| entry.id == id) {
                        (Some(found.url.clone()), None)
                    } else if let Some(pos) = state.model.closed_tabs.iter().position(|entry| entry.id == id) {
                        let entry = state.model.closed_tabs.remove(pos);
                        (Some(entry.url), Some(state.model.closed_tabs.clone()))
                    } else {
                        (None, None)
                    }
                } else {
                    (None, None)
                };
                if let Some(closed_tabs) = updated_closed_tabs {
                    self.bus.publish(Event::ClosedTabsChanged { closed_tabs });
                }
                let Some(target_url) = resolved_url else {
                    return Err(CommandError::TargetNotFound {
                        command: name,
                        target: "history entry".to_string(),
                    });
                };
                if new_tab {
                    let activate = !in_background;
                    let result = self.invoke(Command::TabNew {
                        url: Some(target_url),
                        after: None,
                        activate,
                    });
                    if result.is_ok() {
                        if in_background {
                            self.show_toast("Opened tab in a new tab".to_string(), None, None);
                        } else {
                            self.request_view(ViewRequest::LibraryClose);
                        }
                    }
                    result
                } else {
                    let has_active = {
                        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                        state.model.active_tab.is_some()
                    };
                    let result = if has_active {
                        self.invoke(Command::NavigationLoadUrl {
                            tab_id: None,
                            input: target_url,
                        })
                    } else {
                        self.invoke(Command::TabNew {
                            url: Some(target_url),
                            after: None,
                            activate: true,
                        })
                    };
                    if result.is_ok() {
                        self.request_view(ViewRequest::LibraryClose);
                    }
                    result
                }
            }
            Command::HistoryDelete { entry_id } => {
                let (history_update, closed_update) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let url = state
                        .model
                        .history
                        .iter()
                        .find(|e| e.id == entry_id)
                        .map(|e| e.url.clone());
                    if let (Some(url), Some(store)) = (url.as_ref(), state.history_store.as_mut()) {
                        store.remove(url);
                    }
                    if let Some(url) = url {
                        state.sync_ids.mark_history_deleted(&url);
                        Self::save_sync_ids_locked(&state);
                    }
                    let before = state.model.history.len();
                    state.model.history.retain(|entry| entry.id != entry_id);
                    if state.model.history.len() != before {
                        (Some(state.model.history.clone()), None)
                    } else {
                        let before_closed = state.model.closed_tabs.len();
                        state.model.closed_tabs.retain(|entry| entry.id != entry_id);
                        if state.model.closed_tabs.len() != before_closed {
                            (None, Some(state.model.closed_tabs.clone()))
                        } else {
                            return Err(CommandError::TargetNotFound {
                                command: name,
                                target: format!("history entry {}", entry_id.0),
                            });
                        }
                    }
                };
                if let Some(history) = history_update {
                    self.bus.publish(Event::HistoryChanged { history });
                    self.notify_sync_local_change("history");
                }
                if let Some(closed_tabs) = closed_update {
                    self.bus.publish(Event::ClosedTabsChanged { closed_tabs });
                }
                Ok(())
            }
            Command::HistoryForgetSite { host } => self.handle_history_forget_site(&host),
            Command::HistoryForgetSiteAsk { host } => self.ask_to_forget_site(&host),
            Command::HistoryClearAsk { range } => {
                self.ask_to_clear_history(range);
                Ok(())
            }
            Command::HistoryClear { range } => {
                let now = crate::history::current_unix_secs();
                let cutoff = crate::history::cutoff_for_clear_range(range, now);
                let history = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    if let Some(store) = state.history_store.as_mut() {
                        store.clear(cutoff);
                        state.model.history = state.history_store.as_ref().map(|s| s.entries()).unwrap_or_default();
                    } else {
                        match cutoff {
                            None => state.model.history.clear(),
                            Some(min_ts) => state.model.history.retain(|entry| entry.visited_at_unix < min_ts),
                        }
                    }
                    state.model.history.clone()
                };
                self.bus.publish(Event::HistoryChanged { history });
                Ok(())
            }
            Command::HistoryClearBetween { since_unix, until_unix } => {
                let history = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    if let Some(store) = state.history_store.as_mut() {
                        let gone = store.clear_range(since_unix, until_unix);
                        state.model.history = state.history_store.as_ref().map(|s| s.entries()).unwrap_or_default();
                        for url in &gone {
                            state.sync_ids.mark_history_deleted(url);
                        }
                        Self::save_sync_ids_locked(&state);
                    } else {
                        state
                            .model
                            .history
                            .retain(|entry| !(since_unix..=until_unix).contains(&entry.visited_at_unix));
                    }
                    state.model.history.clone()
                };
                self.bus.publish(Event::HistoryChanged { history });
                self.notify_sync_local_change("history");
                Ok(())
            }
            Command::HistoryClearDay { day_index } => {
                let history = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    if let Some(store) = state.history_store.as_mut() {
                        store.clear_day(day_index);
                    }
                    state
                        .model
                        .history
                        .retain(|entry| crate::history::day_index(entry.visited_at_unix) != day_index);
                    state.model.history.clone()
                };
                self.bus.publish(Event::HistoryChanged { history });
                Ok(())
            }
            Command::HistoryCopyUrl { entry_id } => {
                let url = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state
                        .model
                        .history
                        .iter()
                        .chain(state.model.closed_tabs.iter())
                        .find(|entry| entry.id == entry_id)
                        .map(|entry| entry.url.clone())
                };
                let Some(url) = url else {
                    return Err(CommandError::TargetNotFound {
                        command: name,
                        target: format!("history entry {}", entry_id.0),
                    });
                };
                self.record_yank(&url);
                self.bus.publish(Event::ClipboardCopyRequested { text: url });
                self.show_toast(crate::toasts::messages::YANK_COPIED.to_string(), None, None);
                Ok(())
            }
            command @ (Command::SpaceCreate { .. }
            | Command::SpaceRename { .. }
            | Command::SpaceStartRename { .. }
            | Command::SpaceSetIcon { .. }
            | Command::SpaceStartIconPicker { .. }
            | Command::SpaceOpenThemePicker { .. }
            | Command::SpaceReorder { .. }
            | Command::SpaceDelete { .. }
            | Command::SpaceUnload { .. }
            | Command::SpaceUnloadOthers { .. }
            | Command::SpaceOpenTab { .. }
            | Command::SpaceRoutingAdd { .. }
            | Command::SpaceRoutingUpdate { .. }
            | Command::SpaceRoutingDelete { .. }
            | Command::SpaceRoutingReorder { .. }
            | Command::SpaceRoutingSetDefaultExternal { .. }
            | Command::SpaceRoutingStartEdit { .. }
            | Command::SpaceRoutingAddDomain { .. }) => self.handle_space_or_routing_command(command),
            command @ (Command::SpaceCreateFormOpen
            | Command::SpaceCreateFormSubmit { .. }
            | Command::SpaceCreateFormCancel
            | Command::ThemePickerOpen { .. }
            | Command::ThemePickerClose
            | Command::SpaceAppearanceSet { .. }
            | Command::SpaceAppearanceApplyPreset { .. }
            | Command::SpaceAppearanceSetScheme { .. }
            | Command::SpaceAppearanceSetOpacity { .. }
            | Command::SpaceAppearanceSetTexture { .. }
            | Command::SpaceAppearanceCycleHarmony { .. }
            | Command::SpaceAppearanceReset { .. }
            | Command::ShareOpen { .. }
            | Command::ShareConfirm { .. }
            | Command::ShareCancel) => self.handle_space_editing_or_share_command(command),
            command @ (Command::DownloadAdd { .. }
            | Command::DownloadAddFromPage { .. }
            | Command::DownloadPromptUrl
            | Command::DownloadOpen { .. }
            | Command::DownloadShowInFolder { .. }
            | Command::DownloadPause { .. }
            | Command::DownloadResume { .. }
            | Command::DownloadRetry { .. }
            | Command::DownloadCancel { .. }
            | Command::DownloadRemove { .. }
            | Command::DownloadClearFinished
            | Command::DownloadCopyLink { .. }
            | Command::DownloadToggleOpenWhenDone { .. }
            | Command::DownloadStopKeep { .. }
            | Command::DownloadVerify { .. }
            | Command::DownloadSetConnections { .. }
            | Command::DownloadSetSpeedLimit { .. }
            | Command::DownloadSetGlobalSpeedLimit { .. }
            | Command::DownloadStartOver { .. }
            | Command::DownloadOpenDetails { .. }
            | Command::DownloadCloseDetails
            | Command::DownloadTick
            | Command::LibraryMediaSetEnabled { .. }
            | Command::LibraryMediaRefresh
            | Command::LibraryMediaPreviewOpen { .. }
            | Command::LibraryMediaPreviewClose
            | Command::LibraryMediaPreviewStep { .. }
            | Command::LibraryMediaOpen { .. }
            | Command::LibraryMediaShowInFolder { .. }
            | Command::LibraryMediaCopy { .. }) => self.handle_library_media_command(command),
            command @ (Command::DownloadPrefsSetNetwork { .. }
            | Command::DownloadPrefsSetProxyPassword { .. }
            | Command::DownloadPrefsSetCapture { .. }
            | Command::DownloadSiteRuleSave { .. }
            | Command::DownloadSiteRuleRemove { .. }
            | Command::DownloadSiteLoginSave { .. }
            | Command::DownloadSiteLoginRemove { .. }
            | Command::DownloadNetworkRefresh
            | Command::DownloadNetworkTest { .. }
            | Command::DownloadHostLimitClear { .. }) => self.handle_download_prefs_command(command),
            command @ (Command::DownloadAddDialogOpen { .. }
            | Command::DownloadAddDialogProbe { .. }
            | Command::DownloadAddDialogConfirm { .. }
            | Command::DownloadAddDialogDuplicate { .. }
            | Command::DownloadAddDialogClose
            | Command::DownloadAddBatch { .. }
            | Command::DownloadAddList { .. }
            | Command::DownloadImportList { .. }
            | Command::DownloadExportList { .. }
            | Command::DownloadPropertiesOpen { .. }
            | Command::DownloadPropertiesSave { .. }
            | Command::DownloadDelete { .. }
            | Command::DownloadDeleteCompleted { .. }
            | Command::DownloadRedownload { .. }
            | Command::DownloadArchiveTest { .. }
            | Command::DownloadArchiveExtract { .. }
            | Command::DownloadArchiveCancel { .. }
            | Command::DownloadArchiveRepair { .. }
            | Command::DownloadArchiveDismiss { .. }
            | Command::DownloadArchiveAskPassword { .. }
            | Command::DownloadGrabberAdd { .. }
            | Command::DownloadGrabberCollect { .. }
            | Command::DownloadGrabberToggle { .. }
            | Command::DownloadGrabberExpandPackage { .. }
            | Command::DownloadGrabberRename { .. }
            | Command::DownloadGrabberRemove { .. }
            | Command::DownloadGrabberClear
            | Command::DownloadGrabberLookUp
            | Command::DownloadGrabberStart { .. }
            | Command::DownloadGrabberZipOpen { .. }
            | Command::DownloadGrabberZipToggle { .. }
            | Command::DownloadGrabberZipFetch
            | Command::DownloadGrabberZipClose
            | Command::DownloadClickNLoadAnswer { .. }
            | Command::DownloadPrefsSetClickNLoad { .. }
            | Command::DownloadGrabberSetFilters { .. }
            | Command::DownloadPrefsSetOutside { .. }
            | Command::DownloadAria2NewSecret
            | Command::DownloadAccountsChoose { .. }
            | Command::DownloadAccountsSignIn { .. }
            | Command::DownloadAccountsAddToken { .. }
            | Command::DownloadAccountsSignInPassword { .. }
            | Command::DownloadAccountsCancelSignIn
            | Command::DownloadAccountsRemove { .. }
            | Command::DownloadAccountsMove { .. }
            | Command::DownloadAccountsRefresh
            | Command::DownloadPrefsSetAccounts { .. }
            | Command::DownloadSetDirect { .. }
            | Command::DownloadVideoButton
            | Command::DownloadVideoGalleryLimit { .. }
            | Command::DownloadVideoButtonHide
            | Command::DownloadVideoButtonPick { .. }
            | Command::DownloadVideoOpen { .. }
            | Command::DownloadVideoOpenMedia { .. }
            | Command::DownloadVideoPick { .. }
            | Command::DownloadVideoFormat { .. }
            | Command::DownloadVideoToggleEntry { .. }
            | Command::DownloadVideoTickAll { .. }
            | Command::DownloadVideoWholePlaylist { .. }
            | Command::DownloadVideoStart { .. }
            | Command::DownloadVideoClose
            | Command::DownloadHelpersRefresh
            | Command::DownloadHelpersInstall { .. }
            | Command::DownloadHelpersRollBack { .. }
            | Command::DownloadHelpersCheckUpdates
            | Command::DownloadHelpersSetOwn { .. }
            | Command::DownloadVideoSetOptions { .. }
            | Command::DownloadPrefsSetVideo { .. }
            | Command::DownloadArchivePassword { .. }
            | Command::DownloadArchiveAddPassword { .. }
            | Command::DownloadArchiveForgetPasswords
            | Command::DownloadPrefsSetArchives { .. }
            | Command::DownloadQueueSave { .. }
            | Command::DownloadQueueRemove { .. }
            | Command::DownloadQueueStart { .. }
            | Command::DownloadQueueStop { .. }
            | Command::DownloadQueueMoveItem { .. }
            | Command::DownloadQueueAssign { .. }
            | Command::DownloadPowerCancel
            | Command::DownloadPrefsSetGeneral { .. }
            | Command::DownloadClipboardAnswer { .. }) => self.handle_managing_command(command),
            command @ (Command::DownloadTorrentOpen { .. }
            | Command::DownloadTorrentConfirm { .. }
            | Command::DownloadTorrentDismiss
            | Command::DownloadTorrentSetFiles { .. }
            | Command::DownloadTorrentSetLimits { .. }
            | Command::DownloadTorrentRecheck { .. }
            | Command::DownloadTorrentAnnounce { .. }
            | Command::DownloadTorrentWatch { .. }
            | Command::DownloadPrefsSetTorrents { .. }
            | Command::DownloadTorrentRefreshLists
            | Command::DownloadRssFeedSave { .. }
            | Command::DownloadRssFeedRemove { .. }
            | Command::DownloadRssFeedRefresh { .. }
            | Command::DownloadRssRuleSave { .. }
            | Command::DownloadRssRuleRemove { .. }
            | Command::DownloadRssTake { .. }) => self.handle_torrent_command(command),
            command @ (Command::OnboardingOpen
            | Command::OnboardingRestart
            | Command::OnboardingGoto { .. }
            | Command::OnboardingSetSites { .. }
            | Command::OnboardingSetAgent { .. }
            | Command::OnboardingFinish
            | Command::OnboardingClose
            | Command::ShieldSetEnabled { .. }
            | Command::ImportStart { .. }
            | Command::ImportSetDefaultBrowser { .. }) => self.handle_onboarding_command(command),
            command @ (Command::ImportOpen { .. }
            | Command::ImportClose
            | Command::ImportRefresh
            | Command::ImportSelectSource { .. }
            | Command::ImportToggleResource { .. }
            | Command::ImportFile { .. }) => self.handle_import_command(command),
            command @ (Command::DefaultBrowserCheck
            | Command::DefaultBrowserSet
            | Command::DefaultBrowserDismissPrompt { .. }
            | Command::DefaultBrowserShowPrompt) => self.handle_default_browser_command(command),
            command @ (Command::SearchEngineAdd { .. }
            | Command::SearchEngineRemove { .. }
            | Command::SearchEngineSetKeyword { .. }
            | Command::SearchEnginesRestoreDefaults) => self.handle_search_engine_command(command),
            command @ (Command::ShortcutSet { .. } | Command::ShortcutsRestoreAll) => {
                self.handle_shortcut_command(command)
            }
            command @ (Command::SpellCheckSetEnabled { .. }
            | Command::SpellCheckToggleLanguage { .. }
            | Command::SpellCheckLearn { .. }
            | Command::SpellCheckUnlearn { .. }
            | Command::SpellCheckRefreshDictionaries) => self.handle_spellcheck_command(command),
            command @ (Command::DrmSetEnabled { .. }
            | Command::DrmSetActivation { .. }
            | Command::DrmSetAutoUpdate { .. }
            | Command::DrmCheckUpdates
            | Command::DrmEnableFromBar { .. }
            | Command::DrmDismissBar { .. }
            | Command::DrmReloadAfterCrash { .. }
            | Command::DrmOpenLearnMore) => self.handle_drm_command(command),
            Command::Translation(action) => self.handle_translation_action(INVOKING_WINDOW.get(), action),
            Command::SitePermissionSet {
                origin,
                permission,
                state,
            } => self.handle_site_permission_set(origin, permission, state),
            command @ (Command::NotificationClick { .. }
            | Command::NotificationButtonClick { .. }
            | Command::WebNotificationDismiss { .. }
            | Command::NotificationFocusTab { .. }
            | Command::NotificationOpenUrl { .. }
            | Command::NotificationsToggleDoNotDisturb
            | Command::NotificationsFlushHeld) => self.handle_notifications_command(command),
            command @ (Command::PermissionPromptShow { .. }
            | Command::PermissionPromptSetRemember { .. }
            | Command::PermissionPromptSelectDevice { .. }
            | Command::PermissionPromptAnswer { .. }
            | Command::SitePermissionClearAll { .. }
            | Command::SitePermissionPolicySet { .. }
            | Command::SharingToggleMic { .. }
            | Command::SharingToggleCamera { .. }
            | Command::SharingStop { .. }
            | Command::SharingFocusTab { .. }) => self.handle_permissions_command(command),
            Command::SiteTrackingProtectionToggle { origin } => self.handle_site_tracking_protection_toggle(origin),
            Command::SiteClearData { origin } => self.handle_site_clear_data(origin),
            Command::SiteClearDataConfirm { base_domain } => self.clear_data_of_site(&base_domain),
            Command::SiteBookmarkToggle { tab_id } => self.handle_site_bookmark_toggle(tab_id),
            Command::SiteScreenshot { tab_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                self.request_view(ViewRequest::ScreenshotOpen { tab_id: target });
                Ok(())
            }
            Command::SiteShare { tab_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                let url = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.tab(target).map(|tab| tab.url.clone()).unwrap_or_default()
                };
                if !url.is_empty() {
                    self.bus.publish(Event::ClipboardCopyRequested { text: url.clone() });
                    self.record_yank(&url);
                }
                Ok(())
            }
            Command::SiteReaderModeToggle { tab_id } => self.handle_reader_toggle(tab_id),
            Command::SiteBookmarkEdit { tab_id } => self.handle_site_bookmark_edit(tab_id),
            Command::SiteIdentityOpen => {
                self.request_view(ViewRequest::IdentityPopupOpen);
                Ok(())
            }
            Command::PageInfoOpen { tab_id, section } => {
                let target = self.resolve_target_tab(tab_id, "page_info.open")?;
                self.request_view(ViewRequest::PageInfoOpen {
                    tab_id: target,
                    section,
                });
                Ok(())
            }
            Command::DownloadRecordFile { path, url } => {
                static NEXT_LOCAL_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1 << 62);
                let size = std::fs::metadata(&path).map(|m| m.len()).ok();
                let filename = std::path::Path::new(&path)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.feed_page_download_upsert(
                    NEXT_LOCAL_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                    url,
                    filename,
                    Some(path),
                    size.unwrap_or(0),
                    size,
                    None,
                    crate::model::DownloadStatus::Completed,
                    false,
                    0,
                    true,
                );
                Ok(())
            }
            Command::BookmarkUpdate {
                bookmark_id,
                title,
                folder_id,
                spaces,
                url,
            } => self.handle_bookmark_update(bookmark_id, title, folder_id, spaces, url),
            Command::BookmarkRemove { bookmark_id, undoable } => self.handle_bookmark_remove(bookmark_id, undoable),
            Command::BookmarkOpen {
                bookmark_id,
                new_tab,
                in_background,
            } => self.handle_bookmark_open(bookmark_id, new_tab, in_background),
            Command::BookmarkMove {
                bookmark_id,
                folder_id,
                before,
            } => self.handle_bookmark_move(bookmark_id, folder_id, before),
            Command::BookmarkRestore => self.handle_bookmark_restore(),
            Command::BookmarkFolderRename { folder_id, title } => self.handle_bookmark_folder_rename(folder_id, title),
            Command::BookmarkFolderRemove { folder_id } => self.remove_bookmark_folder(folder_id, true),
            Command::BookmarkFolderCreate { parent, title } => {
                self.add_bookmark_folder(parent, None, title).map(|_| ())
            }
            Command::SiteGetExtensions { store } => {
                let url = store.url();
                let open_tab = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state
                        .model
                        .tabs
                        .iter()
                        .find(|tab| tab.url.trim_end_matches('/') == url.trim_end_matches('/'))
                        .map(|tab| tab.id)
                };
                match open_tab {
                    Some(tab_id) => self.invoke(Command::TabActivate { tab_id }),
                    None => self.invoke(Command::TabNew {
                        url: Some(url.to_string()),
                        after: None,
                        activate: true,
                    }),
                }
            }
            Command::SettingsSetSearchEngine {
                name: engine_name,
                search_url,
            } => {
                if engine_name.trim().is_empty() || search_url.trim().is_empty() {
                    return Err(CommandError::InvalidArgument {
                        command: name,
                        message: "search engine name and search_url must not be empty".to_string(),
                    });
                }
                self.choose_search_engine(SearchEngine::new(engine_name.trim(), search_url.trim()))
            }
            Command::LayoutToggleCompactMode => {
                let current = self.model().layout.compact_mode;
                self.handle_layout_set_compact_mode(!current)
            }
            Command::SidebarToggleSide => {
                let next = match self.model().layout.sidebar_side {
                    SidebarSide::Left => SidebarSide::Right,
                    SidebarSide::Right => SidebarSide::Left,
                };
                self.handle_sidebar_set_side(next)
            }
            Command::FolderCollapseAll => self.handle_folders_set_all_collapsed(true),
            Command::FolderExpandAll => self.handle_folders_set_all_collapsed(false),
            Command::NavigationBack { tab_id, count } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                let steps = count.unwrap_or(1).clamp(1, 1000) as i32;
                self.on_tab_navigated(target, None);
                if let Some(source) = tab_source {
                    if steps == 1 {
                        source.navigate_back(target)
                    } else {
                        source.navigate_history(target, -steps)
                    }
                } else {
                    self.feed_tab_updated(
                        target,
                        TabUpdate {
                            can_navigate_forward: Some(true),
                            ..TabUpdate::default()
                        },
                    );
                    Ok(())
                }
            }
            Command::NavigationForward { tab_id, count } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                let steps = count.unwrap_or(1).clamp(1, 1000) as i32;
                self.on_tab_navigated(target, None);
                if let Some(source) = tab_source {
                    if steps == 1 {
                        source.navigate_forward(target)
                    } else {
                        source.navigate_history(target, steps)
                    }
                } else {
                    self.feed_tab_updated(
                        target,
                        TabUpdate {
                            can_navigate_back: Some(true),
                            ..TabUpdate::default()
                        },
                    );
                    Ok(())
                }
            }
            Command::NavigationHistoryStep { tab_id, step } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                self.on_tab_navigated(target, None);
                if let Some(source) = tab_source {
                    source.navigate_history_to_step(target, step)
                } else {
                    Ok(())
                }
            }
            Command::NavigationReload { tab_id, bypass_cache } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                self.on_tab_navigated(target, None);
                if let Some(source) = tab_source {
                    source.reload(target, bypass_cache)
                } else {
                    self.feed_tab_updated(
                        target,
                        TabUpdate {
                            is_loading: Some(false),
                            ..TabUpdate::default()
                        },
                    );
                    Ok(())
                }
            }
            Command::NavigationStop { tab_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                if let Some(source) = tab_source {
                    source.stop_loading(target)
                } else {
                    self.feed_tab_updated(
                        target,
                        TabUpdate {
                            is_loading: Some(false),
                            ..TabUpdate::default()
                        },
                    );
                    Ok(())
                }
            }
            Command::NavigationLoadUrl { tab_id, input } => {
                if let Some(command) = Self::internal_page_command(&input) {
                    return self.invoke(command);
                }
                let target = self.resolve_target_tab(tab_id, &name)?;
                let is_private = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.private_tabs.contains(&target)
                };
                let input = self.apply_https_only_upgrade(&input, is_private);
                if let Some(source) = tab_source {
                    source.load_url(target, &input)
                } else {
                    self.handle_stub_load_url(target, input)
                }
            }
            Command::SpaceSwitch { space_id } => self.handle_space_switch(space_id),
            Command::SpaceNext => self.handle_space_step(1),
            Command::SpacePrevious => self.handle_space_step(-1),
            Command::SpaceClearTabs { space_id } => self.handle_space_clear_tabs(space_id),
            Command::TabPin { tab_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                self.handle_tab_pin(target)
            }
            Command::TabUnpin { tab_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                self.handle_tab_unpin(target)
            }
            Command::TabTogglePin { tab_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                self.handle_tab_toggle_pin(target)
            }
            Command::TabUnload { tab_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                self.handle_tab_unload(target)
            }
            Command::TabResetPin { tab_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                self.handle_tab_reset_pin(target, tab_source.as_ref())
            }
            Command::TabPinnedCloseAction { tab_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                self.handle_tab_pinned_close_action(target, tab_source.as_ref())
            }
            Command::TabCloseMultiple { tab_ids } => self.handle_tab_close_multiple(tab_ids, tab_source.as_ref()),
            Command::TabDetachToNewWindow { tab_id } => {
                self.handle_tabs_move_to_new_window(&name, vec![tab_id], tab_source.as_ref())
            }
            Command::TabAddToEssentials { tab_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                self.handle_tab_add_to_essentials(target)
            }
            Command::TabRemoveFromEssentials { tab_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                self.handle_tab_remove_from_essentials(target)
            }
            Command::TabToggleEssential { tab_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                self.handle_tab_toggle_essential(target)
            }
            Command::TabToggleMute { tab_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                self.handle_tab_toggle_mute(target)
            }
            Command::TabDuplicate { tab_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                self.handle_tab_duplicate(target)
            }
            Command::TabRename { tab_id, title } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                self.handle_tab_rename(target, title)
            }
            Command::TabStartRename { tab_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                self.handle_tab_start_rename(target)
            }
            Command::TabMove { tab_id, target } => self.handle_tab_move(tab_id, target),
            Command::TabMoveToFolder { tab_id, folder_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                self.handle_tab_move_to_folder(target, folder_id)
            }
            Command::TabsMoveToFolder { tab_ids, folder_id } => self.handle_tabs_move_to_folder(tab_ids, folder_id),
            Command::TabMoveToSpace { tab_id, space_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                self.handle_tab_move_to_space(target, space_id)
            }
            Command::FolderCreate {
                name,
                space_id,
                tab_id,
                parent_folder_id,
            } => self.handle_folder_create(name, space_id, tab_id, parent_folder_id),
            Command::FolderGroupTabs {
                name,
                tab_ids,
                force_new,
                parent_folder_id,
            } => self.handle_folder_group_tabs(name, tab_ids, force_new, parent_folder_id),
            Command::FolderRename { folder_id, name } => self.handle_folder_rename(folder_id, name),
            Command::FolderStartRename { folder_id } => self.handle_folder_start_rename(folder_id),
            Command::FolderDelete { folder_id } => self.handle_folder_delete(folder_id),
            Command::FolderUnpack { folder_id } => self.handle_folder_unpack(folder_id),
            Command::FolderToggleCollapsed { folder_id } => self.handle_folder_toggle_collapsed(folder_id),
            Command::FolderUnloadTabs { folder_id } => self.handle_folder_unload_tabs(folder_id),
            Command::FolderReorder {
                folder_id,
                target_index,
                parent_folder_id,
            } => self.handle_folder_reorder(folder_id, target_index, parent_folder_id),
            Command::NotificationDismiss { notification_id } => self.handle_notification_dismiss(notification_id),
            Command::SplitAdd { tab_id, direction } => self.handle_split_add(tab_id, direction),
            Command::PanelToggle { panel_id } => self.handle_panel_toggle(panel_id),
            // They'd open the chat, or show something in it, which isn't there while AI features are off.
            Command::AgentSend { .. }
            | Command::WebChatAsk { .. }
            | Command::WebChatAskRun { .. }
            | Command::WebChatAskPrepared { .. }
            | Command::WebChatPickImageChosen { .. }
            | Command::WebChatAttach { .. }
            | Command::WebChatDropData { .. }
            | Command::WebChatNewChat { .. }
                if !self.ai_features_enabled() =>
            {
                Ok(())
            }
            Command::AgentSend {
                conversation_id,
                agent_id,
                prompt,
            } => self.handle_agent_send_with_files(conversation_id, agent_id, prompt, Vec::new()),
            command @ (Command::PanelOpen { .. }
            | Command::PanelClose { .. }
            | Command::PanelSetLayout { .. }
            | Command::PanelSetSide { .. }
            | Command::PanelSetWidth { .. }
            | Command::PanelResetWidth { .. }
            | Command::AgentToggle
            | Command::AgentAsk
            | Command::AgentSendWithFiles { .. }
            | Command::AgentStop { .. }
            | Command::AgentNew { .. }
            | Command::AgentSelect { .. }
            | Command::AgentSelectAndOpen { .. }
            | Command::AgentCycle { .. }
            | Command::AgentModel { .. }
            | Command::AgentSetEffort { .. }
            | Command::AgentSetContext { .. }
            | Command::AgentConfirm { .. }
            | Command::AgentSwitchConversation { .. }
            | Command::AgentMarkSeen { .. }
            | Command::AgentOpenInstructions
            | Command::AgentInstructionAdd
            | Command::AgentInstructionUpdate { .. }
            | Command::AgentInstructionRemove { .. }
            | Command::AgentInstructionSetFile { .. }
            | Command::AgentSummarizeCaptcha { .. }
            | Command::AgentResumeCaptcha { .. }
            | Command::AgentLog { .. }
            | Command::AgentList
            | Command::AgentRefresh
            | Command::AgentDismiss { .. }
            | Command::AgentObserve { .. }
            | Command::AgentAct { .. }
            | Command::AgentExtract { .. }
            | Command::AgentFetch { .. }
            | Command::AgentVersion
            | Command::AgentMention { .. }
            | Command::AgentCaptureRegion { .. }
            | Command::DebugSampleAgent
            | Command::DebugToggleAgentService) => self.handle_panel_or_agent_command(command),
            Command::WebChatToggle => self.handle_webchat_toggle(),
            Command::WebChatSelectSite { site_id } => self.handle_webchat_select_site(site_id),
            Command::WebChatAddSite { name, url } => self.handle_webchat_add_site(name, url),
            Command::WebChatRemoveSite { site_id } => self.handle_webchat_remove_site(site_id),
            Command::WebChatReload { site_id } => self.handle_webchat_reload(site_id),
            Command::WebChatNewChat { site_id } => self.handle_webchat_new_chat(site_id),
            Command::WebChatOpenInTab { site_id } => self.handle_webchat_open_in_tab(site_id),
            Command::WebChatSetDictating { listening } => self.handle_webchat_set_dictating(listening),
            Command::WebChatAsk { site_id, prompt } => self.handle_webchat_ask(site_id, prompt),
            Command::WebChatAskRun { request } => self.handle_webchat_ask_run(*request),
            Command::WebChatSetLanguage { code } => self.handle_webchat_set_language(code),
            Command::WebChatAskPrepared { token, prompt_id, send } => {
                self.handle_webchat_ask_prepared(token, prompt_id, send)
            }
            Command::WebChatPickImageChosen {
                tab_id,
                mark,
                site_id,
                all,
            } => self.handle_webchat_pick_image_chosen(tab_id, mark, site_id, all),
            Command::WebChatAttach { site_id, paths, image } => self.handle_webchat_attach(site_id, paths, image),
            Command::WebChatDropData {
                site_id,
                text,
                urls,
                title,
                local_x,
                local_y,
            } => self.handle_webchat_drop_data(site_id, text, urls, title, local_x, local_y),
            Command::WebChatAccountSelect { account_id } => self.handle_webchat_account_select(account_id),
            Command::WebChatAccountAdd { name } => self.handle_webchat_account_add(name),
            Command::WebChatAccountRemove { account_id } => self.handle_webchat_account_remove(account_id),
            Command::WebChatAccountSetSameAsBrowser { enabled } => {
                self.handle_webchat_account_set_same_as_browser(enabled)
            }
            Command::ThemeSet { scheme, overrides } => self.handle_theme_set(scheme, overrides),
            Command::ThemeSetSystemDark { prefers_dark } => {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                state.model.system_prefers_dark = Some(prefers_dark);
                Ok(())
            }
            Command::ThemeSetWebsites { scheme } => self.handle_theme_set_websites(scheme),
            Command::LayoutSetToolbarLayout { layout } => self.handle_layout_set_toolbar_layout(layout),
            Command::LayoutSetCompactMode { enabled } => self.handle_layout_set_compact_mode(enabled),
            Command::SidebarToggleExpanded => self.handle_sidebar_toggle_expanded(),
            Command::SidebarSetExpanded { expanded } => self.handle_sidebar_set_expanded(expanded),
            Command::SidebarSetPinnedCollapsed { space_id, collapsed } => {
                let updated = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let next = collapsed.unwrap_or(!state.model.collapsed_pinned_spaces.contains(&space_id));
                    if next {
                        state.model.collapsed_pinned_spaces.insert(space_id);
                    } else {
                        state.model.collapsed_pinned_spaces.remove(&space_id);
                    }
                    state.model.collapsed_pinned_spaces.clone()
                };
                self.bus.publish(Event::PinnedCollapsedChanged {
                    collapsed_pinned_spaces: updated,
                });
                self.sync_explorer_cursor_after_mutation();
                Ok(())
            }
            Command::SidebarSetSide { side } => self.handle_sidebar_set_side(side),
            Command::SidebarSetWidth { width } => self.handle_sidebar_set_width(width),
            Command::DebugCycleInputState => {
                self.cycle_sample_input_state();
                Ok(())
            }
            command @ (Command::StatuslineSetShow { .. }
            | Command::StatuslineSetMascot { .. }
            | Command::VimSetWindowColour { .. }
            | Command::StatuslineSetEnabled { .. }
            | Command::StatuslineAnnounce { .. }
            | Command::StatuslineClearAnnouncement
            | Command::WhichKeyShowAll
            | Command::WhichKeyBack
            | Command::WhichKeyHide) => self.handle_input_state_command(command),
            Command::VimSetEnabled { enabled } => self.handle_vim_set_enabled(enabled),
            Command::Vim(command) => self.handle_vim_command(command),
            Command::Tabs(action) => self.handle_tab_actions(action),
            Command::Splits(action) => self.handle_split_actions(action),
            Command::Chrome(action) => self.handle_chrome_actions(action),
            Command::YankWebChat(action) => self.handle_yank_webchat_actions(action),
            Command::Page(action) => self.handle_page_actions(action),
            Command::DevTools(action) => self.handle_devtools_action(action),
            Command::Reader(action) => self.handle_reader_action(action),
            Command::ZoomIn { tab_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                if self.is_reader_active(target) {
                    return self.handle_reader_action(crate::reader::ReaderAction::ChangeFontSize { delta: 1 });
                }
                if let Some(source) = tab_source {
                    source.zoom_in(target)
                } else {
                    self.handle_stub_zoom(|z| z + 0.1)
                }
            }
            Command::ZoomOut { tab_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                if self.is_reader_active(target) {
                    return self.handle_reader_action(crate::reader::ReaderAction::ChangeFontSize { delta: -1 });
                }
                if let Some(source) = tab_source {
                    source.zoom_out(target)
                } else {
                    self.handle_stub_zoom(|z| z - 0.1)
                }
            }
            Command::ZoomReset { tab_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                if self.is_reader_active(target) {
                    return self.handle_reader_action(crate::reader::ReaderAction::ResetFontSize);
                }
                if let Some(source) = tab_source {
                    source.zoom_reset(target)
                } else {
                    self.handle_stub_zoom(|_| 1.0)
                }
            }
            Command::MenuAppToggle => {
                self.request_view(ViewRequest::AppMenuToggle);
                Ok(())
            }
            Command::AppAbout => {
                self.request_view(ViewRequest::AboutDialog);
                Ok(())
            }
            Command::AppCheckUpdates => self.handle_app_check_updates(),
            Command::AppDownloadUpdate => self.handle_app_download_update(),
            Command::AppRestartToUpdate => self.handle_app_restart_to_update(),
            Command::AppDismissUpdatePrompt => self.handle_app_dismiss_update_prompt(),
            Command::ProfileManagerOpen => self.handle_profile_manager_open(),
            Command::ProfileManagerClose => self.handle_profile_manager_close(),
            Command::ProfileNameNew => self.handle_profile_name_new(),
            Command::ProfileCreate {
                name,
                symbol,
                colour,
                directory,
            } => self.handle_profile_create(&name, symbol, colour, directory),
            Command::ProfileEdit {
                profile_id,
                name,
                symbol,
                colour,
            } => self.handle_profile_edit(&profile_id, name.as_deref(), symbol, colour),
            Command::ProfileDelete {
                profile_id,
                delete_files,
            } => self.handle_profile_delete(&profile_id, delete_files),
            Command::ProfileSetDefault { profile_id } => self.handle_profile_set_default(&profile_id),
            Command::ProfileSetAskAtStartup { enabled } => self.handle_profile_set_ask_at_startup(enabled),
            Command::ProfileCopy { item } => self.handle_profile_copy(item),
            Command::ProfileLaunch { profile_id } => self.handle_profile_launch(&profile_id),
            Command::AppSetUpdateStatus { status } => {
                self.state
                    .lock()
                    .expect("stub state poisoned")
                    .model
                    .about_update_status = status.clone();
                self.bus.publish(Event::AboutUpdateStatusChanged { status });
                Ok(())
            }
            Command::AppQuit => self.request_app_quit(crate::windows::QuitSource::MenuOrOs, None),
            Command::AppQuitShortcut => self.request_app_quit(crate::windows::QuitSource::Shortcut, None),
            Command::WindowFocus { window_id } => self.handle_window_focus(window_id),
            Command::WindowReopenClosed { index } => self.handle_window_reopen_closed(index, tab_source.as_ref()),
            Command::WindowReopenAllClosed => self.handle_window_reopen_all_closed(tab_source.as_ref()),
            Command::CloseWarningAnswer { action, ask_again } => self.handle_close_warning_answer(action, ask_again),
            Command::PageOpenLinkInNewWindow { url } => {
                self.handle_page_open_link_in_window(url, false, tab_source.as_ref())
            }
            Command::PageOpenLinkInPrivateWindow { url } => {
                self.handle_page_open_link_in_window(url, true, tab_source.as_ref())
            }
            Command::PageInspectElement { tab_id } => self.handle_inspect_element(tab_id, true),
            Command::PageCopyImage { tab_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                match self.current_tab_source() {
                    Some(source) => source.copy_context_menu_image(target),
                    None => Err(CommandError::BackendUnavailable(name)),
                }
            }
            Command::PageUndo { tab_id } => self.handle_page_undo(tab_id),
            Command::PageRedo { tab_id } => self.handle_page_redo(tab_id),
            Command::PageCopyLinkToHighlight { tab_id } => self.handle_copy_link_to_highlight(tab_id),
            Command::PageLookUp { tab_id, text } => self.handle_page_look_up(tab_id, text),
            Command::PageSearchSelectedText { tab_id, query } => self.handle_search_selected_text(tab_id, query),
            Command::PageReportIssue { tab_id } => self.handle_report_issue(tab_id),
            Command::PageReportIssueSubmit {
                tab_id,
                website,
                description,
            } => self.handle_report_issue_submit(tab_id, website, description),
            Command::PageReportIssueClose => self.handle_report_issue_close(),
            Command::SearchSuggestionsFetch { query, filter } => self.handle_search_suggestions_fetch(query, filter),
            Command::SearchSuggestionsClear => self.handle_search_suggestions_clear(),
            Command::SearchEngineAddCustom {
                name,
                search_url,
                suggestions_url,
                make_default,
            } => self.handle_add_custom_search_engine(name, search_url, suggestions_url, make_default),
            Command::HelpShortcuts => self.handle_help_shortcuts(),
            Command::HelpReleaseNotes => self.handle_help_release_notes(),
            Command::PageCut { tab_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                if let Some(source) = tab_source {
                    source.cut_selection(target)
                } else {
                    Ok(())
                }
            }
            Command::PageCopy { tab_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                if let Some(source) = tab_source {
                    source.copy_selection(target)
                } else {
                    Ok(())
                }
            }
            Command::PagePaste { tab_id, match_style } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                if let Some(source) = tab_source {
                    source.paste(target, match_style)
                } else {
                    Ok(())
                }
            }
            Command::PageSelectAll { tab_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                if let Some(source) = tab_source {
                    source.select_all(target)
                } else {
                    Ok(())
                }
            }
            Command::PageCopyLink { url } => {
                self.bus.publish(Event::ClipboardCopyRequested { text: url });
                Ok(())
            }
            Command::PageOpenLinkInNewTab { tab_id, url, activate } => {
                if let Some(source) = tab_source {
                    let target = self.resolve_target_tab(tab_id, &name)?;
                    source.open_url_in_new_tab(target, &url, activate)
                } else {
                    self.handle_stub_tab_new(Some(url), tab_id, activate)
                }
            }
            Command::PageViewSource { tab_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                if let Some(source) = tab_source {
                    source.view_source(target)
                } else {
                    Ok(())
                }
            }
            Command::PageReplaceMisspelling { tab_id, replacement } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                if let Some(source) = tab_source {
                    source.replace_misspelling(target, &replacement)
                } else {
                    Ok(())
                }
            }
            Command::PageIgnoreMisspelling { tab_id, word } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                if let Some(source) = tab_source {
                    source.ignore_misspelling(target, &word)
                } else {
                    self.spell_check_ignore(target.0 as i64, &word);
                    Ok(())
                }
            }
            Command::PageLearnMisspelling { tab_id, word } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                if let Some(source) = tab_source {
                    source.learn_misspelling(target, &word)
                } else {
                    self.spell_check_learn(&word);
                    Ok(())
                }
            }
            Command::MediaContextAction { tab_id, action } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                if let Some(source) = tab_source {
                    source.media_action(target, action)
                } else {
                    Ok(())
                }
            }
            Command::PageSelectDropdownChoose { tab_id, item_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                if let Some(source) = tab_source {
                    source.select_dropdown_choose(target, item_id)
                } else {
                    Ok(())
                }
            }
            command @ (Command::SplitTabs { .. }
            | Command::SplitNewEmpty
            | Command::SplitOpenUrl { .. }
            | Command::SplitDrop { .. }
            | Command::SplitRemoveTab { .. }
            | Command::SplitUnsplit { .. }
            | Command::SplitSetLayout { .. }
            | Command::SplitResize { .. }
            | Command::GlanceOpen { .. }
            | Command::GlanceClose { .. }
            | Command::GlanceCancelConfirm
            | Command::GlanceExpand
            | Command::GlanceSplit
            | Command::ToastShow { .. }
            | Command::ToastDismiss { .. }
            | Command::MediaSessionControl { .. }
            | Command::LayoutSetCompactHide { .. }
            | Command::LayoutCompactRevealSidebar
            | Command::LayoutSetTabSwitchMotion { .. }
            | Command::DebugSampleDownload
            | Command::DebugSampleMedia) => self.handle_page_layout_command(command, tab_source),
            command @ (Command::PipToggle { .. }
            | Command::PipBackToTab
            | Command::PipClose { .. }
            | Command::PipControl { .. }) => self.handle_pip_command(command, tab_source.as_ref()),
            command @ (Command::FullscreenExit | Command::FullscreenExitDom | Command::PointerLockExit) => {
                self.handle_fullscreen_command(command)
            }
            command @ (Command::ExplorerOpen
            | Command::ExplorerClose
            | Command::ExplorerMove { .. }
            | Command::ExplorerSelect { .. }
            | Command::ExplorerActivate
            | Command::ExplorerPick
            | Command::FocusHintInput { .. }
            | Command::FocusHintCancel
            | Command::ToolbarFocusOpen
            | Command::ToolbarFocusClose
            | Command::ToolbarFocusMove { .. }
            | Command::ToolbarFocusActivate
            | Command::WindowModeOpen
            | Command::WindowModeClose
            | Command::WindowModeFocusPane { .. }
            | Command::WindowModeMovePane { .. }
            | Command::WindowModeCarryToggle
            | Command::WindowModeDrop) => self.handle_focus_command(command, tab_source),
            command @ (Command::PickerOpen { .. }
            | Command::PickerChoose { .. }
            | Command::PickerClose { .. }
            | Command::RegionPick { .. }
            | Command::RegionCapture { .. }
            | Command::RegionCancel) => self.handle_picker_or_region_command(command),
            command @ (Command::SettingsOpen { .. }
            | Command::SettingsClose
            | Command::SettingsSet { .. }
            | Command::SettingsResetGroup { .. }
            | Command::ExtensionToggle { .. }
            | Command::ExtensionSetEnabled { .. }
            | Command::ExtensionSetPrivateAllowed { .. }
            | Command::ExtensionSetToolbarPinned { .. }
            | Command::ExtensionInvokeAction { .. }
            | Command::ExtensionInvokeActionFromKeyboard { .. }
            | Command::ExtensionRemove { .. }
            | Command::ExtensionUninstall { .. }
            | Command::ExtensionMove { .. }
            | Command::ExtensionReport { .. }
            | Command::ExtensionSetSiteAccess { .. }
            | Command::ExtensionSetSiteRule { .. }
            | Command::ExtensionRemoveSiteRule { .. }
            | Command::ExtensionSetOnlyListed { .. }
            | Command::ExtensionChooseSites { .. }
            | Command::ExtensionReload { .. }
            | Command::ExtensionInstallPath { .. }
            | Command::ExtensionOpenOptions { .. }
            | Command::ExtensionPromptAnswer { .. }
            | Command::ExtensionInstallCancel { .. }
            | Command::ExtensionInstallRetry { .. }
            | Command::ExtensionInstallDismiss { .. }
            | Command::ExtensionContextMenuClick { .. }
            | Command::ExtensionInvokeCommand { .. }
            | Command::ExtensionsMenuToggle
            | Command::UblockInvoke { .. }
            | Command::ServiceSetState { .. }
            | Command::ServiceCycleState { .. }
            | Command::ServiceRestart { .. }) => self.handle_settings_or_module_command(command),
            command @ (Command::ClearDataDialogOpen { .. }
            | Command::ClearDataDialogClose
            | Command::ClearDataSetTimeSpan { .. }
            | Command::ClearDataToggleItem { .. }
            | Command::ClearDataConfirm
            | Command::PrivacyRefreshEngineSettings
            | Command::PrivacySetGlobalPrivacyControl { .. }
            | Command::PrivacySetContentBlockerEnabled { .. }
            | Command::PrivacySetContentBlockerForSite { .. }
            | Command::PrivacyContentBlockerClearExceptions
            | Command::PrivacySetDoh { .. }
            | Command::PrivacyDohExceptionAdd { .. }
            | Command::PrivacyDohExceptionRemove { .. }
            | Command::PrivacyCookieExceptionSet { .. }
            | Command::PrivacyCookieExceptionRemove { .. }
            | Command::PrivacyCookieExceptionsClear
            | Command::PrivacySetHttpsOnly { .. }
            | Command::PrivacyHttpsOnlyExceptionAdd { .. }
            | Command::PrivacyHttpsOnlyExceptionRemove { .. }
            | Command::PrivacyCertificatesOpen
            | Command::PrivacyCertificatesClose) => self.handle_privacy_command(command),
            Command::Custom { name, args } => {
                eprintln!("zendia: stub backend does not handle command `{name}` (args: {args:?})");
                Err(CommandError::UnknownCommand(name))
            }
        }
    }

    fn invoke_in(&self, window: WindowId, command: Command) -> CommandResult {
        let _scope = InvokingWindowScope::enter(window);
        self.invoke(command)
    }

    fn site_data_usage(&self, url: &str) -> Option<crate::site_info::SiteDataUsage> {
        self.current_tab_source()?.site_data_info(url)
    }

    fn extension_action_menu(&self, extension_id: &crate::modules::ExtensionId) -> crate::modules::ExtensionActionMenu {
        let (tab, url) = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            match state.model.active_tab() {
                Some(tab) => (tab.view_id, tab.url.clone()),
                None => (None, String::new()),
            }
        };
        let target_json = serde_json::json!({
            "tabId": tab,
            "pageUrl": url,
            "contexts": ["action"],
        })
        .to_string();
        let items = self
            .extension_context_menu_items(&target_json)
            .into_iter()
            .filter(|group| group.extension_id == *extension_id)
            .flat_map(|group| {
                if group.kind == "group" {
                    group.children
                } else {
                    vec![group]
                }
            })
            .collect();
        crate::modules::ExtensionActionMenu { items, target_json }
    }

    fn commands(&self) -> Vec<CommandDescriptor> {
        builtin_command_descriptors()
    }
}

/// The tab `wid` shows once the one in front leaves the screen: a loaded tab of `space`'s list (pinned, foldered or
/// normal, never an Essential), the one used last or else the first. `None` is the empty tab.
fn loaded_list_tab(
    model: &BrowserModel,
    recency: &[TabId],
    wid: WindowId,
    space: Option<SpaceId>,
    skip: &[TabId],
) -> Option<TabId> {
    let is_candidate = |tab: &Tab| {
        !matches!(tab.kind, TabKind::Essential | TabKind::Background)
            && space.zip(tab.space_id).is_none_or(|(wanted, own)| wanted == own)
            && !model.unloaded_tabs.contains(&tab.id)
            && !skip.contains(&tab.id)
            && !model.is_glance_tab(tab.id)
            && model.is_tab_visible_in_window(tab, wid)
    };
    let last_used = model
        .settings
        .select_recently_used_on_close
        .then(|| {
            recency
                .iter()
                .rev()
                .copied()
                .find(|id| model.tab(*id).is_some_and(&is_candidate))
        })
        .flatten();
    last_used.or_else(|| model.tabs.iter().find(|tab| is_candidate(tab)).map(|tab| tab.id))
}

fn normalize_essential_orders(essentials: &mut [Essential]) {
    essentials.sort_by_key(|item| item.order);
    for (idx, item) in essentials.iter_mut().enumerate() {
        item.order = idx;
    }
}

fn normalize_pinned_orders(pinned_tabs: &mut [PinnedTab]) {
    pinned_tabs.sort_by(|a, b| a.space_id.cmp(&b.space_id).then_with(|| a.order.cmp(&b.order)));
    let mut current_space: Option<SpaceId> = None;
    let mut next_order = 0usize;
    for item in pinned_tabs.iter_mut() {
        if current_space != Some(item.space_id) {
            current_space = Some(item.space_id);
            next_order = 0;
        }
        item.order = next_order;
        next_order += 1;
    }
}

/// Sample sidebar update notification matching Zen's "Update Complete!" card.
pub fn sample_update_notification() -> SidebarNotification {
    SidebarNotification {
        id: NotificationId(1),
        heading: "Update Complete!".to_string(),
        links: vec![
            SidebarNotificationLink {
                label: "What's new in Zendia".to_string(),
                icon: "whats-new".to_string(),
                url: Some("https://github.com/Planckify-Labs/zendia-desktop/releases".to_string()),
                command: None,
                special: true,
            },
            SidebarNotificationLink {
                label: "Support Zendia".to_string(),
                icon: "donate".to_string(),
                url: Some("https://github.com/sponsors/Planckify-Labs".to_string()),
                command: None,
                special: false,
            },
            SidebarNotificationLink {
                label: "Something broke?".to_string(),
                icon: "warning".to_string(),
                url: Some("https://github.com/Planckify-Labs/zendia-desktop/issues".to_string()),
                command: None,
                special: false,
            },
        ],
        auto_hide_ms: None,
    }
}

fn sample_contributions() -> Contributions {
    Contributions {
        toolbar_items: vec![
            ToolbarItem {
                id: ContributionId::new("builtin.library"),
                title: "Library".to_string(),
                tooltip: Some("Open Library".to_string()),
                icon: "library".to_string(),
                command: "library.toggle".to_string(),
                command_args: Vec::new(),
                kind: ToolbarItemKind::Button,
                placement: ToolbarPlacement::SidebarBottom,
                placement_rules: ToolbarPlacementRules {
                    single_toolbar: Some(ToolbarArea::SidebarBottom),
                    single_toolbar_compact: Some(ToolbarArea::SidebarBottom),
                    multiple_toolbars: Some(ToolbarArea::SidebarBottom),
                    collapsed_toolbar: Some(ToolbarArea::SidebarBottom),
                },
                order: -50,
                badge: None,
                visible: true,
                enabled: true,
                source: ContributionSource::BuiltIn,
            },
            ToolbarItem {
                id: ContributionId::new("builtin.account"),
                title: "Account".to_string(),
                tooltip: Some("Account and Sync".to_string()),
                icon: "account".to_string(),
                command: "account.open_menu".to_string(),
                command_args: Vec::new(),
                kind: ToolbarItemKind::Button,
                placement: ToolbarPlacement::SidebarBottom,
                // Not in the sidebar's foot: at its default width that leaves the space switcher too little room. With
                // the single toolbar the account is in the app menu and Settings → Sync; the other layouts have a top bar.
                placement_rules: ToolbarPlacementRules {
                    single_toolbar: None,
                    single_toolbar_compact: Some(ToolbarArea::TopBarEnd),
                    multiple_toolbars: Some(ToolbarArea::TopBarEnd),
                    collapsed_toolbar: Some(ToolbarArea::TopBarEnd),
                },
                order: 0, // just before the app menu, as in Firefox
                badge: None,
                visible: true,
                enabled: true,
                source: ContributionSource::BuiltIn,
            },
            ToolbarItem {
                id: ContributionId::new("zendia.agents"),
                title: "Agents".to_string(),
                tooltip: Some("Show All Agent Runs".to_string()),
                icon: "agents".to_string(),
                command: "zendia.agents.toggle".to_string(),
                command_args: Vec::new(),
                kind: ToolbarItemKind::Button,
                placement: ToolbarPlacement::NavigationEnd,
                placement_rules: ToolbarPlacementRules {
                    single_toolbar: Some(ToolbarArea::SidebarBottom),
                    single_toolbar_compact: Some(ToolbarArea::TopBarEnd),
                    multiple_toolbars: Some(ToolbarArea::TopBarEnd),
                    collapsed_toolbar: Some(ToolbarArea::TopBarEnd),
                },
                order: -30,
                badge: None,
                visible: true,
                enabled: true,
                source: ContributionSource::BuiltIn,
            },
            ToolbarItem {
                id: ContributionId::new("zendia.chat"),
                title: "Chat".to_string(),
                tooltip: Some("Open Agent Chat".to_string()),
                icon: "agent".to_string(),
                command: "zendia.chat.toggle".to_string(),
                command_args: Vec::new(),
                kind: ToolbarItemKind::PillButton,
                placement: ToolbarPlacement::NavigationEnd,
                placement_rules: ToolbarPlacementRules {
                    single_toolbar: Some(ToolbarArea::SidebarBottom),
                    single_toolbar_compact: Some(ToolbarArea::TopBarEnd),
                    multiple_toolbars: Some(ToolbarArea::TopBarEnd),
                    collapsed_toolbar: Some(ToolbarArea::TopBarEnd),
                },
                order: -20,
                badge: None,
                visible: true,
                enabled: true,
                source: ContributionSource::BuiltIn,
            },
            ToolbarItem {
                id: ContributionId::new("zendia.webchat"),
                title: "Web chat".to_string(),
                tooltip: Some("Open Web Chat Panel".to_string()),
                icon: "web-chat".to_string(),
                command: "zendia.webchat.toggle".to_string(),
                command_args: Vec::new(),
                kind: ToolbarItemKind::Button,
                placement: ToolbarPlacement::NavigationEnd,
                placement_rules: ToolbarPlacementRules {
                    single_toolbar: None,
                    single_toolbar_compact: None,
                    multiple_toolbars: Some(ToolbarArea::TopBarEnd),
                    collapsed_toolbar: Some(ToolbarArea::TopBarEnd),
                },
                order: -10,
                badge: None,
                visible: true,
                enabled: true,
                source: ContributionSource::BuiltIn,
            },
            ToolbarItem {
                id: ContributionId::new("builtin.app_menu"),
                title: "Application Menu".to_string(),
                tooltip: Some("Open Application Menu".to_string()),
                icon: "more".to_string(),
                command: "menu.app.toggle".to_string(),
                command_args: Vec::new(),
                kind: ToolbarItemKind::AppMenu,
                placement: ToolbarPlacement::SidebarTop,
                placement_rules: ToolbarPlacementRules {
                    single_toolbar: Some(ToolbarArea::SidebarTopStart),
                    single_toolbar_compact: Some(ToolbarArea::SidebarTopStart),
                    multiple_toolbars: Some(ToolbarArea::TopBarEnd),
                    collapsed_toolbar: Some(ToolbarArea::TopBarEnd),
                },
                order: 5,
                badge: None,
                visible: true,
                enabled: true,
                source: ContributionSource::BuiltIn,
            },
            ToolbarItem {
                id: ContributionId::new("builtin.sidebar_toggle"),
                title: "Compact Mode".to_string(),
                tooltip: Some("Toggle Compact Mode".to_string()),
                icon: "sidebar".to_string(),
                command: "layout.toggle_compact_mode".to_string(),
                command_args: Vec::new(),
                kind: ToolbarItemKind::Button,
                placement: ToolbarPlacement::SidebarTop,
                placement_rules: ToolbarPlacementRules {
                    single_toolbar: Some(ToolbarArea::SidebarTopStart),
                    single_toolbar_compact: Some(ToolbarArea::SidebarTopStart),
                    multiple_toolbars: Some(ToolbarArea::TopBarStart),
                    collapsed_toolbar: Some(ToolbarArea::TopBarStart),
                },
                order: 10,
                badge: None,
                visible: true,
                enabled: true,
                source: ContributionSource::BuiltIn,
            },
            ToolbarItem {
                id: ContributionId::new(crate::profiles::MARK_ITEM_ID),
                title: "Profiles".to_string(),
                tooltip: Some("Profiles".to_string()),
                icon: "account".to_string(),
                command: "profiles.open".to_string(),
                command_args: Vec::new(),
                kind: ToolbarItemKind::Button,
                placement: ToolbarPlacement::SidebarTop,
                placement_rules: ToolbarPlacementRules {
                    single_toolbar: Some(ToolbarArea::SidebarTopStart),
                    single_toolbar_compact: Some(ToolbarArea::SidebarTopStart),
                    multiple_toolbars: Some(ToolbarArea::TopBarStart),
                    collapsed_toolbar: Some(ToolbarArea::TopBarStart),
                },
                order: 12,
                badge: None,
                visible: false,
                enabled: true,
                source: ContributionSource::BuiltIn,
            },
            ToolbarItem {
                id: ContributionId::new("builtin.back"),
                title: "Back".to_string(),
                tooltip: Some("Go Back".to_string()),
                icon: "back".to_string(),
                command: "navigation.back".to_string(),
                command_args: Vec::new(),
                kind: ToolbarItemKind::Button,
                placement: ToolbarPlacement::NavigationStart,
                placement_rules: ToolbarPlacementRules {
                    single_toolbar: Some(ToolbarArea::SidebarTopEnd),
                    single_toolbar_compact: Some(ToolbarArea::SidebarTopEnd),
                    multiple_toolbars: Some(ToolbarArea::TopBarStart),
                    collapsed_toolbar: Some(ToolbarArea::TopBarStart),
                },
                order: 20,
                badge: None,
                visible: true,
                enabled: true,
                source: ContributionSource::BuiltIn,
            },
            ToolbarItem {
                id: ContributionId::new("builtin.forward"),
                title: "Forward".to_string(),
                tooltip: Some("Go Forward".to_string()),
                icon: "forward".to_string(),
                command: "navigation.forward".to_string(),
                command_args: Vec::new(),
                kind: ToolbarItemKind::Button,
                placement: ToolbarPlacement::NavigationStart,
                placement_rules: ToolbarPlacementRules {
                    single_toolbar: Some(ToolbarArea::SidebarTopEnd),
                    single_toolbar_compact: Some(ToolbarArea::SidebarTopEnd),
                    multiple_toolbars: Some(ToolbarArea::TopBarStart),
                    collapsed_toolbar: Some(ToolbarArea::TopBarStart),
                },
                order: 30,
                badge: None,
                visible: true,
                enabled: true,
                source: ContributionSource::BuiltIn,
            },
            ToolbarItem {
                id: ContributionId::new("builtin.reload"),
                title: "Reload".to_string(),
                tooltip: Some("Reload Page".to_string()),
                icon: "reload".to_string(),
                command: "navigation.reload".to_string(),
                command_args: Vec::new(),
                kind: ToolbarItemKind::Button,
                placement: ToolbarPlacement::NavigationStart,
                placement_rules: ToolbarPlacementRules {
                    single_toolbar: Some(ToolbarArea::SidebarTopEnd),
                    single_toolbar_compact: Some(ToolbarArea::SidebarTopEnd),
                    multiple_toolbars: Some(ToolbarArea::TopBarStart),
                    collapsed_toolbar: Some(ToolbarArea::TopBarStart),
                },
                order: 40,
                badge: None,
                visible: true,
                enabled: true,
                source: ContributionSource::BuiltIn,
            },
            ToolbarItem {
                id: ContributionId::new("builtin.url_bar"),
                title: "Address Bar".to_string(),
                tooltip: Some("Search or Enter Address".to_string()),
                icon: "search".to_string(),
                command: "location.focus".to_string(),
                command_args: Vec::new(),
                kind: ToolbarItemKind::UrlBar,
                placement: ToolbarPlacement::AddressBarEnd,
                placement_rules: ToolbarPlacementRules {
                    single_toolbar: Some(ToolbarArea::SidebarUrlBar),
                    single_toolbar_compact: Some(ToolbarArea::SidebarUrlBar),
                    multiple_toolbars: Some(ToolbarArea::TopBarCenter),
                    collapsed_toolbar: Some(ToolbarArea::TopBarCenter),
                },
                order: 50,
                badge: None,
                visible: true,
                enabled: true,
                source: ContributionSource::BuiltIn,
            },
            ToolbarItem {
                id: ContributionId::new("builtin.new_tab"),
                title: "New Tab".to_string(),
                tooltip: Some("Open a New Tab".to_string()),
                icon: "add".to_string(),
                command: "tab.new".to_string(),
                command_args: Vec::new(),
                kind: ToolbarItemKind::Button,
                placement: ToolbarPlacement::SidebarBottom,
                placement_rules: ToolbarPlacementRules {
                    single_toolbar: Some(ToolbarArea::SidebarBottom),
                    single_toolbar_compact: Some(ToolbarArea::SidebarBottom),
                    multiple_toolbars: Some(ToolbarArea::SidebarBottom),
                    collapsed_toolbar: Some(ToolbarArea::SidebarBottom),
                },
                order: 90,
                badge: None,
                visible: true,
                enabled: true,
                source: ContributionSource::BuiltIn,
            },
        ],
        menu_entries: builtin_menu_entries(false, "ChatGPT", 0),
        palette_entries: builtin_palette_entries(),
        side_panels: vec![
            SidePanelEntry {
                id: SidePanelId::new("zendia.agent"),
                title: "Agent".to_string(),
                icon: "agent".to_string(),
                default_layout: SidePanelLayout::Float,
                default_side: SidePanelSide::Right,
                default_width: 420.0,
                source: ContributionSource::BuiltIn,
            },
            SidePanelEntry {
                id: SidePanelId::new("zendia.agents"),
                title: "Agents".to_string(),
                icon: "agents".to_string(),
                default_layout: SidePanelLayout::Float,
                default_side: SidePanelSide::Left,
                default_width: 340.0,
                source: ContributionSource::BuiltIn,
            },
            SidePanelEntry {
                id: SidePanelId::new("zendia.webchat"),
                title: "Web chat".to_string(),
                icon: "web-chat".to_string(),
                default_layout: SidePanelLayout::Float,
                default_side: SidePanelSide::Right,
                default_width: 480.0,
                source: ContributionSource::BuiltIn,
            },
        ],
    }
}

pub fn sample_model(include_sample_tabs: bool) -> BrowserModel {
    let default_space = SpaceId(1);
    let work_space = SpaceId(2);

    let (
        tabs,
        active_tab,
        default_last_tab,
        work_last_tab,
        essentials,
        pinned_tabs,
        folders,
        split_groups,
        media_sessions,
    ) = if include_sample_tabs {
        let ess_mail = TabId(1);
        let ess_arch = TabId(2);
        let ess_tokens = TabId(3);
        let pinned_arch = TabId(4);
        let pinned_releases = TabId(5);
        let folder_docs = TabId(6);
        let folder_tokens = TabId(7);
        let folder_engine_hub = TabId(8);
        let normal_releases = TabId(9);
        let normal_tokens = TabId(10);
        let normal_arch = TabId(11);
        let normal_docs = TabId(12);
        let work_arch = TabId(13);
        let work_spec = TabId(14);
        let ui_spec_folder = FolderId(1);
        let engine_folder = FolderId(2);
        let design_folder = FolderId(3);

        let tabs = vec![
            Tab {
                id: ess_mail,
                view_id: None,
                space_id: None,
                folder_id: None,
                split_group_id: None,
                kind: TabKind::Essential,
                title: "Mail".to_string(),
                custom_title: None,
                url: "https://mail.example.org/".to_string(),
                favicon: Some("mail".to_string()),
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
            },
            Tab {
                id: ess_arch,
                view_id: None,
                space_id: None,
                folder_id: None,
                split_group_id: None,
                kind: TabKind::Essential,
                title: "Architecture".to_string(),
                custom_title: None,
                url: "https://zendia.local/architecture".to_string(),
                favicon: Some("code".to_string()),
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
            },
            Tab {
                id: ess_tokens,
                view_id: None,
                space_id: None,
                folder_id: None,
                split_group_id: None,
                kind: TabKind::Essential,
                title: "Design System".to_string(),
                custom_title: None,
                url: "https://zendia.local/design-system".to_string(),
                favicon: Some("sparkles".to_string()),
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
            },
            Tab {
                id: pinned_arch,
                view_id: None,
                space_id: Some(default_space),
                folder_id: None,
                split_group_id: None,
                kind: TabKind::Pinned,
                title: "Architecture — Zendia".to_string(),
                custom_title: None,
                url: "https://zendia.local/architecture".to_string(),
                favicon: Some("code".to_string()),
                favicon_image: None,
                is_loading: false,
                can_navigate_back: true,
                can_navigate_forward: false,
                can_undo: false,
                can_redo: false,
                is_node_picker_active: false,
                is_audible: false,
                is_muted: false,
                closing: false,
            },
            Tab {
                id: pinned_releases,
                view_id: None,
                space_id: Some(default_space),
                folder_id: None,
                split_group_id: None,
                kind: TabKind::Pinned,
                title: "Releases — Zendia".to_string(),
                custom_title: None,
                url: "https://zendia.local/releases".to_string(),
                favicon: Some("flame".to_string()),
                favicon_image: None,
                is_loading: false,
                can_navigate_back: true,
                can_navigate_forward: false,
                can_undo: false,
                can_redo: false,
                is_node_picker_active: false,
                is_audible: false,
                is_muted: false,
                closing: false,
            },
            Tab {
                id: folder_docs,
                view_id: None,
                space_id: Some(default_space),
                folder_id: Some(ui_spec_folder),
                split_group_id: None,
                kind: TabKind::Normal,
                title: "Zendia Documentation".to_string(),
                custom_title: None,
                url: "https://zendia.local/docs".to_string(),
                favicon: Some("book".to_string()),
                favicon_image: None,
                is_loading: false,
                can_navigate_back: true,
                can_navigate_forward: false,
                can_undo: false,
                can_redo: false,
                is_node_picker_active: false,
                is_audible: false,
                is_muted: false,
                closing: false,
            },
            Tab {
                id: folder_tokens,
                view_id: None,
                space_id: Some(default_space),
                folder_id: Some(design_folder),
                split_group_id: None,
                kind: TabKind::Normal,
                title: "Design Tokens — Zendia".to_string(),
                custom_title: None,
                url: "https://zendia.local/tokens".to_string(),
                favicon: Some("palette".to_string()),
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
            },
            Tab {
                id: folder_engine_hub,
                view_id: None,
                space_id: Some(default_space),
                folder_id: Some(engine_folder),
                split_group_id: None,
                kind: TabKind::Normal,
                title: "Hub Protocol Spec".to_string(),
                custom_title: None,
                url: "https://zendia.local/engine/hub".to_string(),
                favicon: Some("terminal".to_string()),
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
            },
            Tab {
                id: normal_releases,
                view_id: None,
                space_id: Some(default_space),
                folder_id: None,
                split_group_id: None,
                kind: TabKind::Normal,
                title: "Releases — Zendia".to_string(),
                custom_title: None,
                url: "https://zendia.local/releases".to_string(),
                favicon: Some("flame".to_string()),
                favicon_image: None,
                is_loading: false,
                can_navigate_back: true,
                can_navigate_forward: false,
                can_undo: false,
                can_redo: false,
                is_node_picker_active: false,
                is_audible: true,
                is_muted: false,
                closing: false,
            },
            Tab {
                id: normal_tokens,
                view_id: None,
                space_id: Some(default_space),
                folder_id: None,
                split_group_id: None,
                kind: TabKind::Normal,
                title: "Design Tokens — Zendia".to_string(),
                custom_title: None,
                url: "https://zendia.local/tokens".to_string(),
                favicon: Some("palette".to_string()),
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
            },
            Tab {
                id: normal_arch,
                view_id: None,
                space_id: Some(default_space),
                folder_id: None,
                split_group_id: None,
                kind: TabKind::Normal,
                title: "Architecture — Zendia".to_string(),
                custom_title: None,
                url: "https://zendia.local/architecture".to_string(),
                favicon: Some("code".to_string()),
                favicon_image: None,
                is_loading: false,
                can_navigate_back: true,
                can_navigate_forward: true,
                can_undo: false,
                can_redo: false,
                is_node_picker_active: false,
                is_audible: false,
                is_muted: false,
                closing: false,
            },
            Tab {
                id: normal_docs,
                view_id: None,
                space_id: Some(default_space),
                folder_id: None,
                split_group_id: None,
                kind: TabKind::Normal,
                title: "Zendia Documentation".to_string(),
                custom_title: None,
                url: "https://zendia.local/docs".to_string(),
                favicon: Some("book".to_string()),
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
            },
            Tab {
                id: work_arch,
                view_id: None,
                space_id: Some(work_space),
                folder_id: None,
                split_group_id: None,
                kind: TabKind::Normal,
                title: "Architecture — Zendia".to_string(),
                custom_title: None,
                url: "https://zendia.local/architecture".to_string(),
                favicon: Some("code".to_string()),
                favicon_image: None,
                is_loading: false,
                can_navigate_back: true,
                can_navigate_forward: false,
                can_undo: false,
                can_redo: false,
                is_node_picker_active: false,
                is_audible: false,
                is_muted: false,
                closing: false,
            },
            Tab {
                id: work_spec,
                view_id: None,
                space_id: Some(work_space),
                folder_id: None,
                split_group_id: None,
                kind: TabKind::Normal,
                title: "HTML Living Standard".to_string(),
                custom_title: None,
                url: "https://html.spec.whatwg.org/".to_string(),
                favicon: Some("book".to_string()),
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
            },
        ];

        let essentials = vec![
            Essential {
                tab_id: ess_mail,
                order: 0,
            },
            Essential {
                tab_id: ess_arch,
                order: 1,
            },
            Essential {
                tab_id: ess_tokens,
                order: 2,
            },
        ];
        let pinned_tabs = vec![
            PinnedTab {
                tab_id: pinned_arch,
                space_id: default_space,
                order: 0,
            },
            PinnedTab {
                tab_id: pinned_releases,
                space_id: default_space,
                order: 1,
            },
        ];
        let folders = vec![
            Folder {
                id: ui_spec_folder,
                space_id: default_space,
                name: "UI Spec".to_string(),
                icon: "folder".to_string(),
                collapsed: false,
                tab_ids: vec![folder_docs],
            },
            // Nested inside "UI Spec" through `folder_parents` below.
            Folder {
                id: design_folder,
                space_id: default_space,
                name: "Design".to_string(),
                icon: "folder".to_string(),
                collapsed: false,
                tab_ids: vec![folder_tokens],
            },
            Folder {
                id: engine_folder,
                space_id: default_space,
                name: "Engine".to_string(),
                icon: "folder".to_string(),
                collapsed: true,
                tab_ids: vec![folder_engine_hub],
            },
        ];
        // Split groups and media start empty so every earlier gallery state keeps its look; the phase 4 gallery
        // states add their own.
        let split_groups: Vec<SplitGroup> = Vec::new();
        let media_sessions: Vec<MediaSession> = Vec::new();

        (
            tabs,
            Some(folder_docs),
            Some(folder_docs),
            Some(work_arch),
            essentials,
            pinned_tabs,
            folders,
            split_groups,
            media_sessions,
        )
    } else {
        (
            Vec::new(),
            None,
            None,
            None,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        )
    };

    let spaces = vec![
        Space {
            id: default_space,
            name: "Space".to_string(),
            icon: String::new(),
            gradient: SpaceGradient {
                stops: vec![(62, 54, 102), (96, 64, 118)],
                angle_deg: 135.0,
                opacity: 0.9,
            },
            last_active_tab: default_last_tab,
        },
        Space {
            id: work_space,
            name: "Work".to_string(),
            icon: "briefcase".to_string(),
            gradient: SpaceGradient {
                stops: vec![(20, 74, 92), (32, 118, 138)],
                angle_deg: 150.0,
                opacity: 0.9,
            },
            last_active_tab: work_last_tab,
        },
    ];

    let downloads = vec![
        Download {
            id: DownloadId(1),
            filename: "ladybird-architecture.pdf".to_string(),
            url: "https://ladybird.org/docs/architecture.pdf".to_string(),
            bytes_received: 2_450_000,
            total_bytes: Some(2_450_000),
            status: DownloadStatus::Completed,
            target_path: Some("/home/user/Downloads/ladybird-architecture.pdf".to_string()),
            speed_bytes_per_sec: None,
            updated_at_unix: 1_763_990_400,
            file_exists: true,
            open_when_done: false,
            simulated: false,
            ..Download::default()
        },
        Download {
            id: DownloadId(2),
            filename: "freya-0.5.4.tar.gz".to_string(),
            url: "https://crates.io/api/v1/crates/freya/0.5.4/download".to_string(),
            bytes_received: 640_000,
            total_bytes: Some(1_280_000),
            status: DownloadStatus::InProgress,
            target_path: Some("/home/user/Downloads/freya-0.5.4.tar.gz".to_string()),
            speed_bytes_per_sec: Some(1_600_000),
            updated_at_unix: 1_763_991_000,
            file_exists: true,
            open_when_done: false,
            simulated: false,
            ..Download::default()
        },
    ];

    let history = vec![
        HistoryEntry {
            id: HistoryEntryId(1),
            url: "https://ladybird.org/".to_string(),
            title: "Ladybird Browser".to_string(),
            visited_at_unix: 1_763_990_400,
            visit_count: 12,
        },
        HistoryEntry {
            id: HistoryEntryId(2),
            url: "https://book.freyaui.dev/".to_string(),
            title: "Freya GUI Book".to_string(),
            visited_at_unix: 1_763_986_800,
            visit_count: 5,
        },
        HistoryEntry {
            id: HistoryEntryId(3),
            url: "https://doc.rust-lang.org/std/".to_string(),
            title: "Rust Standard Library".to_string(),
            visited_at_unix: 1_763_982_000,
            visit_count: 9,
        },
        HistoryEntry {
            id: HistoryEntryId(4),
            url: "https://zendia.local/changelog".to_string(),
            title: "Zendia Changelog".to_string(),
            visited_at_unix: 1_763_978_400,
            visit_count: 7,
        },
    ];

    let bookmarks = vec![
        Bookmark {
            id: BookmarkId(1),
            url: "https://wikipedia.org/".to_string(),
            title: "Wikipedia".to_string(),
            favicon: Some("book".to_string()),
            folder: Some("Top Sites".to_string()),
            created_at_unix: 1_763_900_000,
            folder_id: crate::model::BOOKMARKS_TOOLBAR,
            spaces: Vec::new(),
        },
        Bookmark {
            id: BookmarkId(2),
            url: "https://youtube.com/".to_string(),
            title: "YouTube".to_string(),
            favicon: Some("play".to_string()),
            folder: Some("Top Sites".to_string()),
            created_at_unix: 1_763_900_100,
            folder_id: crate::model::BOOKMARKS_TOOLBAR,
            spaces: Vec::new(),
        },
        Bookmark {
            id: BookmarkId(3),
            url: "https://reddit.com/".to_string(),
            title: "Reddit".to_string(),
            favicon: Some("flame".to_string()),
            folder: Some("Top Sites".to_string()),
            created_at_unix: 1_763_900_200,
            folder_id: crate::model::BOOKMARKS_TOOLBAR,
            spaces: Vec::new(),
        },
        Bookmark {
            id: BookmarkId(4),
            url: "https://addons.zendia.org/".to_string(),
            title: "Add-ons for Zendia".to_string(),
            favicon: Some("extension".to_string()),
            folder: Some("Top Sites".to_string()),
            created_at_unix: 1_763_900_300,
            folder_id: crate::model::BOOKMARKS_TOOLBAR,
            spaces: Vec::new(),
        },
        Bookmark {
            id: BookmarkId(5),
            url: "https://zendia.local/docs".to_string(),
            title: "Zendia Documentation".to_string(),
            favicon: Some("book".to_string()),
            folder: Some("Engineering".to_string()),
            created_at_unix: 1_763_910_000,
            folder_id: crate::model::BOOKMARKS_TOOLBAR,
            spaces: Vec::new(),
        },
    ];

    let mut site_info = BTreeMap::new();
    let mut zendia_site = SiteInfo::for_url("https://zendia.local/docs");
    zendia_site.bookmarked = true;
    zendia_site.data = SiteDataSummary {
        cookie_count: 4,
        storage_bytes: 128 * 1024,
    };
    zendia_site.permissions = vec![
        SitePermission {
            kind: SitePermissionKind::Camera,
            state: PermissionState::Allow,
        },
        SitePermission {
            kind: SitePermissionKind::Location,
            state: PermissionState::Block,
        },
        SitePermission {
            kind: SitePermissionKind::Notifications,
            state: PermissionState::Allow,
        },
    ];
    // Sample decisions belong to the sample tabs only: the real window starts with none, and must never save them.
    if include_sample_tabs {
        site_info.insert(zendia_site.origin.clone(), zendia_site);
    }

    let site_extensions = crate::modules::unpinned_site_extensions(&crate::modules::sample_extensions());

    let claude_agent = AgentId::new("claude-code");
    let codex_agent = AgentId::new("codex");
    let agents = vec![
        Agent {
            id: claude_agent.clone(),
            name: "Claude".to_string(),
            description: "General browsing and coding agent".to_string(),
            icon: "agent-claude".to_string(),
            accent_rgb: (217, 119, 87),
            available: true,
        },
        Agent {
            id: codex_agent,
            name: "Codex".to_string(),
            description: "Fast page inspection and automation".to_string(),
            icon: "agent-codex".to_string(),
            accent_rgb: (130, 170, 255),
            available: true,
        },
    ];

    let primary_model = ModelId::new("claude-sonnet-4");
    let models = vec![
        ModelInfo {
            id: primary_model.clone(),
            name: "Claude Sonnet 4.6".to_string(),
            provider: "Anthropic".to_string(),
            context_window: 200_000,
            effort: ModelEffort::High,
            section: Some("Recommended".to_string()),
            detail: Some("Balanced speed & reasoning".to_string()),
            efforts: vec![
                ModelEffort::None,
                ModelEffort::Low,
                ModelEffort::Medium,
                ModelEffort::High,
                ModelEffort::Max,
            ],
            context_choices: vec![
                crate::agent::ContextChoice {
                    id: "200k".to_string(),
                    label: "200K".to_string(),
                    tokens: 200_000,
                    is_default: true,
                },
                crate::agent::ContextChoice {
                    id: "1m".to_string(),
                    label: "1M".to_string(),
                    tokens: 1_000_000,
                    is_default: false,
                },
            ],
            supports_images: true,
            supports_video: false,
            supports_audio: false,
            supports_pdf: true,
            inputs_known: true,
        },
        ModelInfo {
            id: ModelId::new("claude-opus-4-6"),
            name: "Claude Opus 4.6".to_string(),
            provider: "Anthropic".to_string(),
            context_window: 200_000,
            effort: ModelEffort::High,
            section: Some("Recommended".to_string()),
            detail: Some("Deepest reasoning for complex tasks".to_string()),
            efforts: vec![
                ModelEffort::None,
                ModelEffort::Low,
                ModelEffort::Medium,
                ModelEffort::High,
                ModelEffort::Max,
            ],
            context_choices: vec![
                crate::agent::ContextChoice {
                    id: "200k".to_string(),
                    label: "200K".to_string(),
                    tokens: 200_000,
                    is_default: true,
                },
                crate::agent::ContextChoice {
                    id: "1m".to_string(),
                    label: "1M".to_string(),
                    tokens: 1_000_000,
                    is_default: false,
                },
            ],
            supports_images: true,
            supports_video: false,
            supports_audio: false,
            supports_pdf: true,
            inputs_known: true,
        },
        ModelInfo {
            id: ModelId::new("claude-haiku-4-5"),
            name: "Claude Haiku 4.5".to_string(),
            provider: "Anthropic".to_string(),
            context_window: 200_000,
            effort: ModelEffort::Low,
            section: Some("Fast".to_string()),
            detail: Some("Fast, lightweight answers".to_string()),
            efforts: vec![ModelEffort::Low, ModelEffort::Medium],
            context_choices: Vec::new(),
            supports_images: false,
            supports_video: false,
            supports_audio: false,
            supports_pdf: false,
            inputs_known: true,
        },
        ModelInfo {
            id: ModelId::new("gpt-5"),
            name: "GPT-5".to_string(),
            provider: "OpenAI".to_string(),
            context_window: 256_000,
            effort: ModelEffort::High,
            section: Some("Other".to_string()),
            detail: Some("General-purpose coding & browsing".to_string()),
            efforts: vec![ModelEffort::Low, ModelEffort::Medium, ModelEffort::High],
            context_choices: Vec::new(),
            supports_images: true,
            supports_video: false,
            supports_audio: false,
            supports_pdf: true,
            inputs_known: true,
        },
        ModelInfo {
            id: ModelId::new("gemini-2.5-pro"),
            name: "Gemini 2.5 Pro".to_string(),
            provider: "Google".to_string(),
            context_window: 1_000_000,
            effort: ModelEffort::Medium,
            section: Some("Other".to_string()),
            detail: Some("Multimodal with 1M context".to_string()),
            efforts: vec![ModelEffort::Low, ModelEffort::Medium, ModelEffort::High],
            context_choices: Vec::new(),
            supports_images: true,
            supports_video: true,
            supports_audio: true,
            supports_pdf: true,
            inputs_known: true,
        },
    ];

    let conversations = vec![Conversation {
        id: ConversationId(1),
        agent_id: claude_agent.clone(),
        tab_id: active_tab,
        title: "Summarize release notes".to_string(),
        model_id: primary_model,
        status: ConversationStatus::WaitingForUser,
        steps: vec![
            ConversationStep::simple(
                StepId(1),
                StepKind::UserPrompt,
                "Summarize the main changes on this page",
                StepStatus::Completed,
            ),
            ConversationStep {
                detail: Some("Captured 42 landmarks and headings".to_string()),
                ..ConversationStep::simple(
                    StepId(2),
                    StepKind::ToolCall {
                        tool: "page.snapshot".to_string(),
                    },
                    "Read accessibility tree",
                    StepStatus::Completed,
                )
            },
            ConversationStep::simple(
                StepId(3),
                StepKind::Confirmation {
                    prompt: "Open three linked RFC tabs in the background?".to_string(),
                    resolved: None,
                },
                "Waiting for permission to open tabs",
                StepStatus::WaitingForUser,
            ),
        ],
        unseen: false,
        elapsed_secs: 0,
    }];

    let chat_sites = crate::webchat::builtin_chat_sites();
    let active_chat_site_id = chat_sites.first().map(|site| site.id.clone());
    let mut contributions = sample_contributions();
    if let Some(active_site) = chat_sites.first() {
        contributions.menu_entries = crate::menus::builtin_menu_entries_for_site(
            false,
            &chat_sites,
            &active_site.id.0,
            &active_site.name,
            essentials.len(),
        );
    }

    let services = vec![
        ServiceState {
            service: ServiceId::Hub,
            status: ServiceStatus::Running,
        },
        // Keymaps, counts, macros and the command line run inside the browser itself (the `Keymap` crate), so the
        // keyboard service is up whenever the browser is; a separate InputServer process doesn't exist yet.
        ServiceState {
            service: ServiceId::InputServer,
            status: ServiceStatus::Running,
        },
        // Running, so the agent surfaces show their sample conversations. `debug.toggle_agent_service` stops it.
        ServiceState {
            service: ServiceId::AgentServer,
            status: ServiceStatus::Running,
        },
        ServiceState {
            service: ServiceId::ExtensionServer,
            status: ServiceStatus::not_started(),
        },
        ServiceState {
            service: ServiceId::SyncServer,
            status: ServiceStatus::not_started(),
        },
    ];

    let windows = vec![Window::new_normal(WindowId(1), Some(default_space), active_tab)];

    let mut pinned_urls = BTreeMap::new();
    for item in &pinned_tabs {
        if let Some(tab) = tabs.iter().find(|t| t.id == item.tab_id) {
            pinned_urls.insert(tab.id, tab.url.clone());
        }
    }

    BrowserModel {
        windows,
        spaces,
        active_space: Some(default_space),
        space_appearances: BTreeMap::new(),
        space_routing: crate::space_routing::SpaceRoutingSettings::default(),
        share: crate::share::ShareSettings::default(),
        tabs,
        active_tab,
        essentials,
        pinned_tabs,
        folders,
        split_groups,
        downloads,
        download_prefs: crate::download_prefs::DownloadPrefs::default(),
        download_network: crate::download_prefs::DownloadNetworkStatus::default(),
        torrent_add: None,
        torrent_details: None,
        torrent_session: crate::downloads::torrents::TorrentSessionView::default(),
        rss: crate::downloads::rss::RssState::default(),
        download_add: None,
        grabber: Default::default(),
        video_panel: None,
        debrid_sign_in: None,
        aria2: None,
        media_hover: None,
        media_lookup: None,
        media_feedback: None,
        helpers: Default::default(),
        download_queues: crate::downloads::queues::QueueState::default(),
        held_notifications: Vec::new(),
        pending_power: None,
        window_fullscreen: false,
        fullscreen: crate::fullscreen::FullscreenState::default(),
        shortcut_overrides: crate::shortcuts::ShortcutOverrides::new(),
        clipboard_offer: None,
        library_media_enabled: false,
        library_media: Vec::new(),
        library_media_folders: Vec::new(),
        history,
        closed_tabs: Vec::new(),
        bookmarks,
        search_engine: SearchEngine::default(),
        site_info,
        site_extensions,
        media_sessions,
        pip: None,
        tab_videos: BTreeMap::new(),
        pip_hover_toggle: None,
        wake_lock_active: false,
        sidebar_notifications: Vec::new(),
        show_essentials_promo: false,
        glance: None,
        glances: Vec::new(),
        glance_transition: None,
        toasts: Vec::new(),
        contributions,
        side_panel_prefs: BTreeMap::new(),
        agents,
        default_agent_id: Some(claude_agent),
        agent_selections: BTreeMap::new(),
        conversations,
        active_conversations: BTreeMap::new(),
        agent_instructions: Vec::new(),
        tab_captcha_findings: BTreeMap::new(),
        models,
        models_by_agent: BTreeMap::new(),
        agent_versions: BTreeMap::new(),
        agent_install_cmds: BTreeMap::new(),
        driving_tabs: BTreeMap::new(),
        conversation_tabs: BTreeMap::new(),
        conversation_unsent: BTreeMap::new(),
        conversation_log_paths: BTreeMap::new(),
        conversation_work: BTreeMap::new(),
        conversation_updated_at: BTreeMap::new(),
        chat_sites,
        active_chat_site_id,
        webchat_pending_prompt: None,
        webchat_dictating: false,
        webchat_site_status: BTreeMap::new(),
        webchat_put_back: None,
        webchat_recent_languages: vec!["en".to_string()],
        webchat_accounts: crate::webchat::default_webchat_accounts(),
        webchat_active_account_id: crate::webchat::default_webchat_active_account_id(),
        webchat_same_as_browser: crate::webchat::default_webchat_same_as_browser(),
        services,
        input_mode: InputMode::Normal,
        pending_keys: Vec::new(),
        pending_count: None,
        which_key: None,
        statusline: StatuslineSettings::default(),
        statusline_announcement: None,
        focus: crate::focus::FocusState::default(),
        theme: ThemeSettings::default(),
        layout: LayoutSettings::default(),
        settings: crate::settings::BrowserSettings::default(),
        extensions: crate::modules::sample_extensions(),
        extension_commands: Vec::new(),
        pending_extension_prompt: None,
        extension_install: None,
        vim_mode_enabled: false,
        keyed_page: None,
        page_editing: false,
        page_canvas_focused: false,
        explicit_insert: false,
        mode_transition_pending: false,
        shield_enabled: true,
        onboarding: crate::onboarding::OnboardingState::default_seen(),
        import_dialog: crate::import::ImportDialogState::default(),
        default_browser: crate::default_browser::DefaultBrowserState::default(),
        spellcheck: crate::spellcheck::SpellCheckState::default(),
        translation: crate::translation::TranslationState::default(),
        tab_translations: BTreeMap::new(),
        ime: crate::ime::ImeCompositionState::default(),
        screen_reader_active: false,
        zoom_level: 1.0,
        tab_zoom: BTreeMap::new(),
        about_update_status: crate::menus::AboutUpdateStatus::UpToDate,
        updater: crate::updater::UpdaterState::default(),
        drm: crate::drm::DrmState::default(),
        profile_manager: crate::profiles::ProfileManagerState::default(),
        pinned_urls,
        unloaded_tabs: std::collections::BTreeSet::new(),
        discarded_tabs: std::collections::BTreeSet::new(),
        collapsed_pinned_spaces: std::collections::BTreeSet::new(),
        folder_parents: if include_sample_tabs {
            BTreeMap::from([(FolderId(3), FolderId(1))])
        } else {
            BTreeMap::new()
        },
        system_prefers_dark: None,
        page_hints: None,
        visual_caret: None,
        scroll_focus: None,
        page_flash: None,
        chip_flash: None,
        page_find: crate::model::PageFind::default(),
        extension_order: Vec::new(),
        bookmark_folders: crate::model::root_bookmark_folders(),
        content_blocker_disabled_hosts: std::collections::BTreeSet::new(),
        tab_reader: BTreeMap::new(),
        reader_sessions: BTreeMap::new(),
        reader_voices: Vec::new(),
        tab_microphone_in_use: std::collections::BTreeSet::new(),
        page_loads: BTreeMap::new(),
        page_dialogs: BTreeMap::new(),
        logins: Vec::new(),
        logins_never_save: Default::default(),
        logins_have_primary_password: false,
        logins_locked: false,
        logins_breached: BTreeMap::new(),
        password_prompts: BTreeMap::new(),
        passkey_prompts: BTreeMap::new(),
        stored_passkeys: None,
        http_auth_prompts: BTreeMap::new(),
        web_share_prompts: BTreeMap::new(),
        protocol_handlers: Default::default(),
        print_dialog: None,
        toolbar_customizer_open: false,
        login_dropdown: None,
        focused_login_fields: BTreeMap::new(),
        private_tabs: Default::default(),
        autofill_addresses: Vec::new(),
        autofill_cards: Vec::new(),
        autofill_prompts: BTreeMap::new(),
        web_notifications: Vec::new(),
        held_web_notifications_count: 0,
        permission_prompts: Vec::new(),
        permission_defaults: crate::permissions::PermissionDefaults::default(),
        tab_sharing: BTreeMap::new(),
        devtools: crate::devtools::DevToolsState::default(),
        process_snapshots: Vec::new(),
        tab_performance_stats: BTreeMap::new(),
        compositor_layers: BTreeMap::new(),
        tab_crash_overlays: BTreeMap::new(),
        pending_crash_reports: Vec::new(),
        crash_report_directory: None,
        webcompat_draft: None,
        tab_link_to_highlight: BTreeMap::new(),
        tab_content_blocking: BTreeMap::new(),
        search_suggestions: crate::address_bar::SearchSuggestionsState::default(),
        results_learner: Default::default(),
        custom_search_engines: Vec::new(),
        last_page_dump: None,
        focused_window: Some(WindowId(1)),
        current_window: None,
        tab_windows: BTreeMap::new(),
        space_owners: BTreeMap::new(),
        window_space_last_active: BTreeMap::new(),
        closed_windows: Vec::new(),
        close_warning: None,
        tab_session_history: BTreeMap::new(),
        background_tabs: BTreeMap::new(),
        pinned_background_tabs: std::collections::BTreeSet::new(),
        privacy: crate::privacy::PrivacyRuntimeState::default(),
        sync: crate::sync::SyncState::default(),
    }
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
    use super::*;
    use crate::events::TryRecvError;

    #[test]
    fn a_new_tab_goes_to_the_empty_one_that_is_there() {
        let core = StubBackend::new();
        let new_tab = |url: Option<&str>, after| {
            core.invoke(Command::TabNew {
                url: url.map(str::to_string),
                after,
                activate: true,
            })
            .unwrap();
            core.model().active_tab.unwrap()
        };
        let empty = new_tab(None, None);
        assert_eq!(new_tab(None, None), empty, "from the empty tab itself");
        let page = new_tab(Some("https://page.example/"), None);
        assert_ne!(page, empty);
        assert_eq!(new_tab(None, None), empty, "from another tab");

        let below = new_tab(None, Some(page));
        assert_ne!(below, empty, "asked for in one place, it opens there");
        core.invoke(Command::TabClose {
            tab_id: Some(below),
            force: true,
        })
        .unwrap();

        core.feed_tab_updated(
            empty,
            TabUpdate {
                url: Some("https://used.example/".into()),
                ..TabUpdate::default()
            },
        );
        assert_ne!(new_tab(None, None), empty, "one that went somewhere isn't empty");
    }

    #[test]
    fn view_requests_go_to_the_invoking_window_or_the_focused_one() {
        let core = StubBackend::new();
        let sub = core.subscribe();

        core.invoke_in(WindowId(2), Command::PaletteOpen { initial_query: None })
            .unwrap();
        assert_eq!(
            sub.try_recv(),
            Ok(Event::ViewRequested {
                window: Some(WindowId(2)),
                request: ViewRequest::PaletteOpen { initial_query: None },
            })
        );

        // A caller with no window, such as an agent, leaves the request to the focused window.
        core.invoke(Command::SitePanelToggle).unwrap();
        assert_eq!(
            sub.try_recv(),
            Ok(Event::ViewRequested {
                window: None,
                request: ViewRequest::SitePanelToggle,
            })
        );

        let model = core.model();
        assert_eq!(model.focused_window(), Some(WindowId(1)));
        assert!(model.view_request_is_for(None, WindowId(1)));
        assert!(!model.view_request_is_for(None, WindowId(2)));
        assert!(model.view_request_is_for(Some(WindowId(2)), WindowId(2)));
        assert!(!model.view_request_is_for(Some(WindowId(2)), WindowId(1)));
    }

    struct RecordingTabSource {
        core: Arc<StubBackend>,
        calls: Mutex<Vec<String>>,
        next_view_id: Mutex<u64>,
    }

    impl RecordingTabSource {
        fn new(core: Arc<StubBackend>) -> Self {
            Self {
                core,
                calls: Mutex::new(Vec::new()),
                next_view_id: Mutex::new(100),
            }
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl TabSource for RecordingTabSource {
        fn new_tab(&self, url: Option<&str>, after: Option<TabId>, activate: bool) -> CommandResult {
            self.calls
                .lock()
                .unwrap()
                .push(format!("new_tab:{}:{activate}", url.unwrap_or("")));
            let mut next = self.next_view_id.lock().unwrap();
            let view_id = *next;
            *next += 1;
            let tab = Tab {
                id: TabId(view_id),
                view_id: Some(view_id),
                space_id: None,
                folder_id: None,
                split_group_id: None,
                kind: TabKind::Normal,
                title: "Hub Page".to_string(),
                custom_title: None,
                url: url.unwrap_or("about:newtab").to_string(),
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
            self.core.feed_tab_opened(tab, after, activate);
            Ok(())
        }

        fn close_tab(&self, tab_id: TabId, force: bool) -> CommandResult {
            self.calls
                .lock()
                .unwrap()
                .push(format!("close_tab:{}:{force}", tab_id.0));
            let next = self.core.feed_tab_closed(tab_id);
            if let Some(next_id) = next {
                self.core.feed_tab_activated(Some(next_id));
            }
            Ok(())
        }

        fn activate_tab(&self, tab_id: TabId) -> CommandResult {
            self.calls.lock().unwrap().push(format!("activate_tab:{}", tab_id.0));
            self.core.feed_tab_activated(Some(tab_id));
            Ok(())
        }

        fn navigate_back(&self, tab_id: TabId) -> CommandResult {
            self.calls.lock().unwrap().push(format!("back:{}", tab_id.0));
            Ok(())
        }

        fn navigate_forward(&self, tab_id: TabId) -> CommandResult {
            self.calls.lock().unwrap().push(format!("forward:{}", tab_id.0));
            Ok(())
        }

        fn reload(&self, tab_id: TabId, bypass_cache: bool) -> CommandResult {
            self.calls
                .lock()
                .unwrap()
                .push(format!("reload:{}:{bypass_cache}", tab_id.0));
            Ok(())
        }

        fn stop_loading(&self, tab_id: TabId) -> CommandResult {
            self.calls.lock().unwrap().push(format!("stop:{}", tab_id.0));
            Ok(())
        }

        fn unload_tab(&self, tab_id: TabId) -> CommandResult {
            self.calls.lock().unwrap().push(format!("unload_tab:{}", tab_id.0));
            self.core.set_tab_view_id(tab_id, None);
            Ok(())
        }

        fn load_url(&self, tab_id: TabId, input: &str) -> CommandResult {
            self.calls
                .lock()
                .unwrap()
                .push(format!("load_url:{}:{input}", tab_id.0));
            self.core.feed_tab_updated(
                tab_id,
                TabUpdate {
                    url: Some(input.to_string()),
                    ..TabUpdate::default()
                },
            );
            Ok(())
        }
    }

    #[test]
    fn sample_model_contains_all_expected_sections() {
        let core = StubBackend::new();
        let model = core.model();

        assert!(!model.windows.is_empty());
        assert!(model.spaces.len() >= 2);
        assert!(!model.tabs.is_empty());
        assert!(!model.essentials.is_empty());
        assert!(!model.pinned_tabs.is_empty());
        assert!(!model.folders.is_empty());
        assert!(!model.downloads.is_empty());
        assert!(!model.history.is_empty());
        assert!(!model.agents.is_empty());
        assert!(!model.conversations.is_empty());
        assert!(!model.conversations[0].steps.is_empty());
        assert!(!model.models.is_empty());
        assert!(model.chat_sites.iter().any(|site| site.url.contains("chatgpt.com")));
        assert!(
            model
                .chat_sites
                .iter()
                .any(|site| site.url.contains("gemini.google.com"))
        );
        assert!(!model.services.is_empty());

        let toolbar_ids: Vec<&str> = model
            .contributions
            .toolbar_items
            .iter()
            .map(|item| item.id.as_str())
            .collect();
        assert!(toolbar_ids.contains(&"zendia.chat"));
        assert!(toolbar_ids.contains(&"zendia.agents"));
        assert!(toolbar_ids.contains(&"zendia.webchat"));
        assert!(!model.contributions.menu_entries.is_empty());
        assert!(!model.contributions.palette_entries.is_empty());
        assert!(!model.contributions.side_panels.is_empty());
    }

    #[test]
    fn address_bar_submit_in_an_empty_space_opens_a_new_tab_there() {
        let core = StubBackend::new();
        core.invoke(Command::SpaceCreate {
            name: Some("Empty".to_string()),
            icon: None,
        })
        .unwrap();
        let empty_space = core.model().spaces.last().unwrap().id;
        core.invoke(Command::SpaceSwitch { space_id: empty_space }).unwrap();
        assert_eq!(core.model().active_tab, None);

        core.invoke(Command::AddressBarSubmit {
            input: "https://example.org/".to_string(),
            new_tab: false,
        })
        .unwrap();
        let active = core.model().active_tab().cloned().unwrap();
        assert_eq!(active.url, "https://example.org/");
        assert_eq!(active.space_id, Some(empty_space));
    }

    #[test]
    fn command_descriptors_enumerate_core_commands() {
        let core = StubBackend::new();
        let names: Vec<String> = core.commands().into_iter().map(|desc| desc.name).collect();
        for required in [
            "tab.new",
            "tab.close",
            "tab.activate",
            "navigation.back",
            "navigation.forward",
            "navigation.reload",
            "navigation.stop",
            "navigation.load_url",
            "space.switch",
            "split.add",
            "panel.toggle",
            "agent.send",
            "webchat.ask",
            "theme.set",
        ] {
            assert!(
                names.iter().any(|name| name == required),
                "missing descriptor {required}"
            );
        }
    }

    #[test]
    fn standalone_commands_publish_events_that_keep_snapshot_in_sync() {
        let core = StubBackend::new();
        let mut view_model = core.model();
        let sub = core.subscribe();

        core.invoke(Command::TabNew {
            url: Some("https://example.org/".to_string()),
            after: None,
            activate: true,
        })
        .unwrap();
        core.invoke(Command::NavigationLoadUrl {
            tab_id: None,
            input: "ladybird.org".to_string(),
        })
        .unwrap();
        assert_eq!(core.model().active_tab().unwrap().url, "https://ladybird.org");
        core.invoke(Command::SpaceSwitch { space_id: SpaceId(2) }).unwrap();
        core.invoke(Command::AgentSend {
            conversation_id: Some(ConversationId(1)),
            agent_id: None,
            prompt: "Continue".to_string(),
        })
        .unwrap();
        core.invoke(Command::PanelToggle {
            panel_id: SidePanelId::new("zendia.agent"),
        })
        .unwrap();

        let mut saw_panel_toggle = false;
        while let Ok(event) = sub.try_recv() {
            if matches!(
                event,
                Event::ViewRequested {
                    request: ViewRequest::PanelToggle { .. },
                    ..
                }
            ) {
                saw_panel_toggle = true;
            }
            view_model.apply_event(&event);
        }

        assert!(saw_panel_toggle);
        assert_eq!(view_model, core.model());
        assert_eq!(view_model.active_space, Some(SpaceId(2)));
        assert_eq!(view_model.active_tab().unwrap().space_id, Some(SpaceId(2)));

        // Switching back to Space 1 restores the tab that was last active there.
        core.invoke(Command::SpaceSwitch { space_id: SpaceId(1) }).unwrap();
        while let Ok(event) = sub.try_recv() {
            view_model.apply_event(&event);
        }
        assert_eq!(view_model, core.model());
        assert_eq!(view_model.active_tab().unwrap().url, "https://ladybird.org");
    }

    #[test]
    fn tab_close_activates_adjacent_tab_and_cleans_references() {
        let core = StubBackend::new();
        let sub = core.subscribe();
        let active_before = core.model().active_tab.unwrap();
        let count_before = core.model().tabs.len();

        core.invoke(Command::TabClose {
            tab_id: Some(active_before),
            force: false,
        })
        .unwrap();

        let after = core.model();
        assert_eq!(after.tabs.len(), count_before - 1);
        assert!(after.tab(active_before).is_none());
        assert!(after.active_tab.is_some());
        assert_ne!(after.active_tab, Some(active_before));

        let mut saw_closed = false;
        let mut saw_activated = false;
        while let Ok(event) = sub.try_recv() {
            match event {
                Event::TabClosed { tab_id } if tab_id == active_before => saw_closed = true,
                Event::TabActivated { tab_id: Some(_) } => saw_activated = true,
                _ => {}
            }
        }
        assert!(saw_closed);
        assert!(saw_activated);
    }

    #[test]
    fn unhandled_custom_command_returns_unknown_error() {
        let core = StubBackend::new();
        let result = core.invoke(Command::Custom {
            name: "future.feature".to_string(),
            args: vec![("k".to_string(), "v".to_string())],
        });
        assert_eq!(result, Err(CommandError::UnknownCommand("future.feature".to_string())));
    }

    #[test]
    fn external_tab_source_receives_commands_and_feeds_tabs_without_deadlock() {
        let core = Arc::new(StubBackend::new_for_external_tabs());
        assert!(core.model().tabs.is_empty());

        let source = Arc::new(RecordingTabSource::new(Arc::clone(&core)));
        core.attach_tab_source(Arc::clone(&source) as Arc<dyn TabSource>);

        let sub = core.subscribe();
        core.invoke(Command::TabNew {
            url: Some("https://ladybird.org/".to_string()),
            after: None,
            activate: true,
        })
        .unwrap();
        core.invoke(Command::NavigationLoadUrl {
            tab_id: None,
            input: "https://zendia.dev/".to_string(),
        })
        .unwrap();
        core.invoke(Command::NavigationReload {
            tab_id: None,
            bypass_cache: true,
        })
        .unwrap();
        core.invoke(Command::TabClose {
            tab_id: None,
            force: true,
        })
        .unwrap();

        assert_eq!(
            source.calls(),
            vec![
                "new_tab:https://ladybird.org/:true",
                "load_url:100:https://zendia.dev/",
                "reload:100:true",
                "close_tab:100:true",
            ]
        );
        assert!(core.model().tabs.is_empty());
        assert_eq!(core.model().active_tab, None);

        let mut events = Vec::new();
        while let Ok(event) = sub.try_recv() {
            events.push(event);
        }
        assert!(events.iter().any(|e| matches!(e, Event::TabOpened { .. })));
        assert!(events.iter().any(|e| matches!(e, Event::TabUpdated { .. })));
        assert!(events.iter().any(|e| matches!(e, Event::TabClosed { .. })));
        assert_eq!(sub.try_recv(), Err(TryRecvError::Empty));
    }

    #[test]
    fn event_bus_fans_out_to_multiple_subscribers() {
        let core = StubBackend::new();
        let sub_a = core.subscribe();
        let sub_b = core.subscribe();

        core.set_input_mode(InputMode::Explorer);

        assert_eq!(
            sub_a.try_recv(),
            Ok(Event::ModeChanged {
                mode: InputMode::Explorer
            })
        );
        assert_eq!(
            sub_b.try_recv(),
            Ok(Event::ModeChanged {
                mode: InputMode::Explorer
            })
        );
    }

    #[test]
    fn theme_set_updates_model_and_publishes_settings_changed() {
        use crate::model::{ThemeColorOverride, ThemeGlassOverrides, ThemeRoleOverride};

        let core = StubBackend::new();
        let mut view_model = core.model();
        let sub = core.subscribe();

        assert_eq!(view_model.theme.scheme, ThemeScheme::System);

        let mut overrides = ThemeOverrides {
            glass: ThemeGlassOverrides {
                opacity: Some(0.65),
                blur: Some(32.0),
            },
            ..ThemeOverrides::default()
        };
        overrides
            .palette
            .insert("pink".to_string(), ThemeColorOverride::Single("#ff79c6".to_string()));
        overrides
            .roles
            .insert("accent".to_string(), ThemeRoleOverride::Single("teal".to_string()));
        overrides.agents.insert("claude".to_string(), "#e07a5f".to_string());

        core.invoke(Command::ThemeSet {
            scheme: Some(ThemeScheme::Light),
            overrides: Some(overrides.clone()),
        })
        .unwrap();

        let event = sub.try_recv().unwrap();
        assert_eq!(
            event,
            Event::SettingsChanged {
                theme: ThemeSettings {
                    scheme: ThemeScheme::Light,
                    overrides: overrides.clone(),
                    ..ThemeSettings::default()
                }
            }
        );
        assert!(view_model.apply_event(&event));
        assert_eq!(view_model.theme, core.model().theme);

        // Partial update changes only scheme while preserving existing overrides.
        core.invoke(Command::ThemeSet {
            scheme: Some(ThemeScheme::Dark),
            overrides: None,
        })
        .unwrap();
        assert_eq!(core.model().theme.scheme, ThemeScheme::Dark);
        assert_eq!(core.model().theme.overrides, overrides);
    }

    #[test]
    fn theme_set_rejects_out_of_range_glass_values() {
        use crate::model::ThemeGlassOverrides;

        let core = StubBackend::new();
        let bad_opacity = core.invoke(Command::ThemeSet {
            scheme: None,
            overrides: Some(ThemeOverrides {
                glass: ThemeGlassOverrides {
                    opacity: Some(1.5),
                    blur: None,
                },
                ..ThemeOverrides::default()
            }),
        });
        assert!(matches!(bad_opacity, Err(CommandError::InvalidArgument { .. })));

        let bad_blur = core.invoke(Command::ThemeSet {
            scheme: None,
            overrides: Some(ThemeOverrides {
                glass: ThemeGlassOverrides {
                    opacity: None,
                    blur: Some(-4.0),
                },
                ..ThemeOverrides::default()
            }),
        });
        assert!(matches!(bad_blur, Err(CommandError::InvalidArgument { .. })));
    }

    #[test]
    fn tab_next_and_previous_wrap_around() {
        let core = StubBackend::new();
        let initial_tabs = core.model().tabs_in_active_space_order();
        assert!(initial_tabs.len() >= 2);
        let first = initial_tabs[0];
        let last = *initial_tabs.last().unwrap();

        core.invoke(Command::TabActivate { tab_id: first }).unwrap();
        assert_eq!(core.model().active_tab, Some(first));

        core.invoke(Command::TabPrevious).unwrap();
        assert_eq!(core.model().active_tab, Some(last));

        core.invoke(Command::TabNext).unwrap();
        assert_eq!(core.model().active_tab, Some(first));
    }

    #[test]
    fn location_focus_and_debug_cycle_publish_input_events() {
        let core = StubBackend::new();
        let mut view_model = core.model();
        let sub = core.subscribe();

        core.invoke(Command::LocationFocus).unwrap();
        assert_eq!(
            sub.try_recv(),
            Ok(Event::ViewRequested {
                window: None,
                request: ViewRequest::LocationFocus
            })
        );

        core.invoke(Command::DebugCycleInputState).unwrap();
        let mut events = Vec::new();
        while let Ok(event) = sub.try_recv() {
            view_model.apply_event(&event);
            events.push(event);
        }
        assert!(events.iter().any(|e| matches!(e, Event::ModeChanged { .. })));
        assert!(events.iter().any(|e| matches!(e, Event::PendingKeysChanged { .. })));
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::WhichKeyChanged { state: Some(_) }))
        );
        assert_eq!(view_model.pending_keys, vec!["<Space>".to_string()]);
        assert!(view_model.which_key.is_some());
        assert_eq!(view_model, core.model());

        // Cycle until Insert mode appears.
        core.invoke(Command::DebugCycleInputState).unwrap();
        core.invoke(Command::DebugCycleInputState).unwrap();
        assert_eq!(core.model().input_mode, InputMode::Insert);
        assert!(core.model().pending_keys.is_empty());
        assert!(core.model().which_key.is_none());
    }

    #[test]
    fn command_from_name_and_args_parses_typed_commands() {
        assert_eq!(
            Command::from_name_and_args("tab.new", &[("activate".to_string(), "false".to_string())]).unwrap(),
            Command::TabNew {
                url: None,
                after: None,
                activate: false,
            }
        );
        assert_eq!(
            Command::from_name_and_args("navigation.reload", &[("bypass_cache".to_string(), "true".to_string())])
                .unwrap(),
            Command::NavigationReload {
                tab_id: None,
                bypass_cache: true,
            }
        );
        assert_eq!(Command::from_name_and_args("tab.next", &[]).unwrap(), Command::TabNext);
        assert_eq!(
            Command::from_name_and_args("tab.previous", &[]).unwrap(),
            Command::TabPrevious
        );
        assert_eq!(
            Command::from_name_and_args("location.focus", &[]).unwrap(),
            Command::LocationFocus
        );
        assert_eq!(
            Command::from_name_and_args("debug.cycle_input_state", &[]).unwrap(),
            Command::DebugCycleInputState
        );
        assert!(matches!(
            Command::from_name_and_args(
                "navigation.reload",
                &[("bypass_cache".to_string(), "maybe".to_string())]
            ),
            Err(CommandError::InvalidArgument { .. })
        ));
        assert_eq!(
            Command::from_name_and_args("vim.set_enabled", &[("enabled".to_string(), "true".to_string())]).unwrap(),
            Command::VimSetEnabled { enabled: true }
        );
        assert_eq!(
            Command::from_name_and_args("menu.app.toggle", &[]).unwrap(),
            Command::MenuAppToggle
        );
        assert_eq!(
            Command::from_name_and_args("app.about", &[]).unwrap(),
            Command::AppAbout
        );
        assert_eq!(
            Command::from_name_and_args("page.paste_and_match_style", &[]).unwrap(),
            Command::PagePaste {
                tab_id: None,
                match_style: true,
            }
        );
        assert_eq!(
            Command::from_name_and_args("media.toggle_loop", &[("tab_id".to_string(), "7".to_string())]).unwrap(),
            Command::MediaContextAction {
                tab_id: Some(TabId(7)),
                action: crate::commands::MediaAction::ToggleLoop,
            }
        );
        assert_eq!(
            Command::from_name_and_args(
                "page.select_dropdown_choose",
                &[
                    ("tab_id".to_string(), "3".to_string()),
                    ("item_id".to_string(), "2".to_string())
                ]
            )
            .unwrap(),
            Command::PageSelectDropdownChoose {
                tab_id: Some(TabId(3)),
                item_id: Some(2),
            }
        );
    }

    #[test]
    fn vim_mode_and_zoom_commands_update_model_and_publish_events() {
        let core = StubBackend::new();
        let mut view_model = core.model();
        let sub = core.subscribe();

        assert!(!view_model.vim_mode_enabled);
        assert!((view_model.zoom_level - 1.0).abs() < 1e-5);

        core.invoke(Command::VimSetEnabled { enabled: true }).unwrap();
        core.invoke(Command::ZoomIn { tab_id: None }).unwrap();
        core.invoke(Command::ZoomReset { tab_id: None }).unwrap();

        let mut saw_vim = false;
        let mut saw_zoom = false;
        while let Ok(event) = sub.try_recv() {
            match event {
                Event::VimModeChanged { enabled: true } => saw_vim = true,
                Event::ZoomChanged { .. } => saw_zoom = true,
                _ => {}
            }
            view_model.apply_event(&event);
        }
        assert!(saw_vim);
        assert!(saw_zoom);
        assert!(view_model.vim_mode_enabled);
        assert!((view_model.zoom_level - 1.0).abs() < 1e-5);
        assert_eq!(view_model, core.model());
    }

    #[test]
    fn layout_settings_defaults_and_commands_publish_events() {
        use crate::model::{SIDEBAR_COLLAPSED_WIDTH, SIDEBAR_DEFAULT_WIDTH, SIDEBAR_MAX_WIDTH, SIDEBAR_MIN_WIDTH};

        let core = StubBackend::new();
        let mut view_model = core.model();
        let sub = core.subscribe();

        assert_eq!(view_model.layout.toolbar_layout, ToolbarLayout::Single);
        assert_eq!(view_model.layout.sidebar_side, SidebarSide::Right);
        assert!(view_model.layout.sidebar_expanded);
        assert_eq!(view_model.layout.sidebar_width, SIDEBAR_DEFAULT_WIDTH);
        assert!(!view_model.layout.compact_mode);
        assert_eq!(view_model.layout.compact_hide, crate::model::CompactHide::Sidebar);
        assert!(!view_model.layout.has_top_toolbar());
        // A single toolbar with the sidebar on the right also holds the window buttons, so it is wider.
        assert_eq!(
            view_model.layout.effective_sidebar_width(),
            crate::shell_layout::SIDEBAR_RIGHT_SINGLE_MIN_WIDTH
        );

        core.invoke(Command::LayoutSetToolbarLayout {
            layout: ToolbarLayout::Multiple,
        })
        .unwrap();
        core.invoke(Command::SidebarSetSide {
            side: SidebarSide::Right,
        })
        .unwrap();
        core.invoke(Command::SidebarSetWidth { width: 260.0 }).unwrap();
        core.invoke(Command::LayoutSetCompactMode { enabled: true }).unwrap();

        while let Ok(event) = sub.try_recv() {
            view_model.apply_event(&event);
        }
        assert_eq!(view_model.layout, core.model().layout);
        assert_eq!(view_model.layout.toolbar_layout, ToolbarLayout::Multiple);
        assert_eq!(view_model.layout.sidebar_side, SidebarSide::Right);
        assert!(view_model.layout.sidebar_expanded);
        assert!(view_model.layout.has_top_toolbar());
        assert_eq!(view_model.layout.sidebar_width, 260.0);
        assert!(view_model.layout.compact_mode);

        // Collapsing sidebar preserves Multiple layout while reporting collapsed width and top bar (`NAV-12`).
        core.invoke(Command::SidebarToggleExpanded).unwrap();
        let collapsed = core.model().layout;
        assert!(!collapsed.sidebar_expanded);
        assert_eq!(collapsed.toolbar_layout, ToolbarLayout::Multiple);
        assert!(collapsed.has_top_toolbar());
        assert_eq!(collapsed.effective_sidebar_width(), SIDEBAR_COLLAPSED_WIDTH);
        assert_eq!(collapsed.sidebar_width, 260.0);

        // Expanding again restores Multiple toolbars and expanded width.
        core.invoke(Command::SidebarToggleExpanded).unwrap();
        let expanded = core.model().layout;
        assert!(expanded.sidebar_expanded);
        assert_eq!(expanded.toolbar_layout, ToolbarLayout::Multiple);
        assert_eq!(expanded.effective_sidebar_width(), 260.0);

        // In Single Toolbar layout, `<leader>E` (`SidebarToggleExpanded`) collapses the sidebar and shows the top
        // toolbar without overwriting `ToolbarLayout::Single`, so expanding again restores Single Toolbar (`NAV-12`).
        core.invoke(Command::LayoutSetToolbarLayout {
            layout: ToolbarLayout::Single,
        })
        .unwrap();
        assert!(core.model().layout.sidebar_expanded);
        assert!(!core.model().layout.has_top_toolbar());
        core.invoke(Command::SidebarToggleExpanded).unwrap();
        let single_collapsed = core.model().layout;
        assert!(!single_collapsed.sidebar_expanded);
        assert_eq!(single_collapsed.toolbar_layout, ToolbarLayout::Single);
        assert!(single_collapsed.has_top_toolbar());
        core.invoke(Command::SidebarToggleExpanded).unwrap();
        let single_restored = core.model().layout;
        assert!(single_restored.sidebar_expanded);
        assert_eq!(single_restored.toolbar_layout, ToolbarLayout::Single);
        assert!(!single_restored.has_top_toolbar());

        // Width clamps to Zen's min/max bounds (231.5 in Single+Right, 163.0 in Multiple) and rejects non-finite values.
        core.invoke(Command::SidebarSetWidth { width: 20.0 }).unwrap();
        assert_eq!(
            core.model().layout.sidebar_width,
            crate::shell_layout::SIDEBAR_RIGHT_SINGLE_MIN_WIDTH
        );
        core.invoke(Command::LayoutSetToolbarLayout {
            layout: ToolbarLayout::Multiple,
        })
        .unwrap();
        core.invoke(Command::SidebarSetWidth { width: 20.0 }).unwrap();
        assert_eq!(core.model().layout.sidebar_width, SIDEBAR_MIN_WIDTH);
        core.invoke(Command::SidebarSetWidth { width: 900.0 }).unwrap();
        assert_eq!(core.model().layout.sidebar_width, SIDEBAR_MAX_WIDTH);
        assert!(matches!(
            core.invoke(Command::SidebarSetWidth { width: f32::NAN }),
            Err(CommandError::InvalidArgument { .. })
        ));
    }

    #[test]
    fn layout_commands_parse_from_name_and_args() {
        assert_eq!(
            Command::from_name_and_args(
                "layout.set_toolbar_layout",
                &[("layout".to_string(), "multiple".to_string())]
            )
            .unwrap(),
            Command::LayoutSetToolbarLayout {
                layout: ToolbarLayout::Multiple,
            }
        );
        assert_eq!(
            Command::from_name_and_args("sidebar.set_side", &[("side".to_string(), "right".to_string())]).unwrap(),
            Command::SidebarSetSide {
                side: SidebarSide::Right,
            }
        );
        assert_eq!(
            Command::from_name_and_args("sidebar.set_width", &[("width".to_string(), "220".to_string())]).unwrap(),
            Command::SidebarSetWidth { width: 220.0 }
        );
        assert_eq!(
            Command::from_name_and_args("sidebar.toggle_expanded", &[]).unwrap(),
            Command::SidebarToggleExpanded
        );
        assert!(matches!(
            Command::from_name_and_args(
                "layout.set_toolbar_layout",
                &[("layout".to_string(), "bogus".to_string())]
            ),
            Err(CommandError::InvalidArgument { .. })
        ));
    }

    #[test]
    fn customize_toolbar_hides_and_orders_buttons_and_restores_them() {
        let core = StubBackend::new();
        core.invoke(Command::from_name_and_args("toolbar.customize", &[]).unwrap())
            .unwrap();
        assert!(core.model().toolbar_customizer_open);
        let area_ids = |core: &StubBackend, of: &str| -> Vec<String> {
            let model = core.model();
            let items = model.customized_toolbar_items();
            let area = model
                .layout
                .toolbar_area_of(items.iter().find(|i| i.id.as_str() == of).unwrap());
            let mut list: Vec<_> = items
                .iter()
                .filter(|i| i.visible && model.layout.toolbar_area_of(i) == area)
                .collect();
            list.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.id.cmp(&b.id)));
            list.iter().map(|i| i.id.as_str().to_string()).collect()
        };
        let before = area_ids(&core, "builtin.back");
        let back = before.iter().position(|id| id == "builtin.back").unwrap();
        core.invoke(Command::ToolbarItemMove {
            item_id: "builtin.back".into(),
            delta: 1,
        })
        .unwrap();
        let after = area_ids(&core, "builtin.back");
        assert_eq!(after.len(), before.len());
        if back + 1 < before.len() {
            assert_eq!(after[back + 1], "builtin.back", "{before:?} -> {after:?}");
        }
        core.invoke(Command::ToolbarItemSetVisible {
            item_id: "builtin.reload".into(),
            visible: false,
        })
        .unwrap();
        assert!(
            !core
                .model()
                .customized_toolbar_items()
                .iter()
                .any(|i| i.id.as_str() == "builtin.reload" && i.visible)
        );
        core.invoke(Command::ToolbarItemSetVisible {
            item_id: "builtin.url_bar".into(),
            visible: false,
        })
        .unwrap();
        assert!(
            core.model()
                .customized_toolbar_items()
                .iter()
                .any(|i| i.id.as_str() == "builtin.url_bar" && i.visible),
            "the address bar stays"
        );
        core.invoke(Command::ToolbarReset).unwrap();
        assert_eq!(area_ids(&core, "builtin.back"), before);
        assert!(core.model().settings.toolbar_hidden.is_empty());
        core.invoke(Command::ToolbarCustomizeClose).unwrap();
        assert!(!core.model().toolbar_customizer_open);
    }

    #[test]
    fn builtin_toolbar_contributions_follow_layout_placement_rules() {
        let core = StubBackend::new();
        let model = core.model();
        let items = &model.contributions.toolbar_items;

        for expected in [
            "builtin.back",
            "builtin.forward",
            "builtin.reload",
            "builtin.url_bar",
            "builtin.sidebar_toggle",
            "builtin.new_tab",
            "builtin.app_menu",
            "builtin.library",
            "zendia.chat",
            "zendia.agents",
            "zendia.webchat",
        ] {
            assert!(
                items.iter().any(|item| item.id.as_str() == expected),
                "missing built-in toolbar contribution `{expected}`"
            );
        }

        assert!(
            !items.iter().any(|item| item.id.as_str() == "builtin.extensions"),
            "builtin.extensions must not be placed on toolbars (extensions live in the site panel)"
        );

        let item = |id: &str| items.iter().find(|i| i.id.as_str() == id).unwrap();
        let single = LayoutSettings {
            toolbar_layout: ToolbarLayout::Single,
            ..LayoutSettings::default()
        };
        let single_compact = LayoutSettings {
            toolbar_layout: ToolbarLayout::Single,
            compact_mode: true,
            ..LayoutSettings::default()
        };
        let multiple = LayoutSettings {
            toolbar_layout: ToolbarLayout::Multiple,
            ..LayoutSettings::default()
        };
        let collapsed = LayoutSettings {
            toolbar_layout: ToolbarLayout::Collapsed,
            sidebar_expanded: false,
            ..LayoutSettings::default()
        };

        assert_eq!(
            single.resolve_toolbar_area(item("builtin.url_bar").placement_rules),
            Some(ToolbarArea::SidebarUrlBar)
        );
        assert_eq!(
            multiple.resolve_toolbar_area(item("builtin.url_bar").placement_rules),
            Some(ToolbarArea::TopBarCenter)
        );
        assert_eq!(
            single.resolve_toolbar_area(item("zendia.agents").placement_rules),
            Some(ToolbarArea::SidebarBottom)
        );
        assert_eq!(
            single.resolve_toolbar_area(item("zendia.chat").placement_rules),
            Some(ToolbarArea::SidebarBottom)
        );
        // Single-toolbar compact mode moves Agents and Chat out of the sidebar bottom row into the compact top bar.
        assert_eq!(
            single_compact.resolve_toolbar_area(item("zendia.agents").placement_rules),
            Some(ToolbarArea::TopBarEnd)
        );
        assert_eq!(
            single_compact.resolve_toolbar_area(item("zendia.chat").placement_rules),
            Some(ToolbarArea::TopBarEnd)
        );
        assert_eq!(
            single_compact.resolve_toolbar_area(item("builtin.library").placement_rules),
            Some(ToolbarArea::SidebarBottom)
        );
        assert_eq!(
            single_compact.resolve_toolbar_area(item("builtin.new_tab").placement_rules),
            Some(ToolbarArea::SidebarBottom)
        );
        assert_eq!(
            multiple.resolve_toolbar_area(item("zendia.chat").placement_rules),
            Some(ToolbarArea::TopBarEnd)
        );
        assert_eq!(
            single.resolve_toolbar_area(item("zendia.webchat").placement_rules),
            None
        );
        assert_eq!(
            collapsed.resolve_toolbar_area(item("zendia.webchat").placement_rules),
            Some(ToolbarArea::TopBarEnd)
        );
        assert_eq!(
            single.resolve_toolbar_area(item("builtin.app_menu").placement_rules),
            Some(ToolbarArea::SidebarTopStart)
        );
        assert_eq!(
            multiple.resolve_toolbar_area(item("builtin.app_menu").placement_rules),
            Some(ToolbarArea::TopBarEnd)
        );
    }

    #[test]
    fn space_switching_filters_tabs_and_restores_last_active_tab() {
        let core = StubBackend::new();
        let mut view_model = core.model();
        let sub = core.subscribe();

        assert_eq!(view_model.active_space, Some(SpaceId(1)));
        assert_eq!(view_model.spaces.len(), 2);
        assert_eq!(view_model.spaces[0].name, "Space");
        assert_eq!(view_model.spaces[1].name, "Work");

        // Activate a specific normal tab in Space 1.
        let space1_normal = view_model.normal_tabs_in_space(SpaceId(1))[0].id;
        core.invoke(Command::TabActivate { tab_id: space1_normal }).unwrap();

        // Switch to next space ("Work"): activates Work's last active tab.
        core.invoke(Command::SpaceNext).unwrap();
        while let Ok(event) = sub.try_recv() {
            view_model.apply_event(&event);
        }
        assert_eq!(view_model, core.model());
        assert_eq!(view_model.active_space, Some(SpaceId(2)));
        assert_eq!(view_model.active_tab().unwrap().space_id, Some(SpaceId(2)));

        // New tabs belong to the active space ("Work").
        core.invoke(Command::TabNew {
            url: Some("https://work.example/".to_string()),
            after: None,
            activate: true,
        })
        .unwrap();
        let new_work_tab = core.model().active_tab.unwrap();
        assert_eq!(core.model().tab(new_work_tab).unwrap().space_id, Some(SpaceId(2)));

        // Essentials are shared across spaces; Space 1's folders/pinned tabs do not show in Space 2.
        assert_eq!(core.model().essential_tabs().len(), 3);
        assert!(core.model().folders_in_space(SpaceId(2)).is_empty());
        assert!(core.model().pinned_tabs_in_space(SpaceId(2)).is_empty());

        // Switching back to Space 1 via SpacePrevious restores Space 1's last active tab.
        core.invoke(Command::SpacePrevious).unwrap();
        while let Ok(event) = sub.try_recv() {
            view_model.apply_event(&event);
        }
        assert_eq!(view_model, core.model());
        assert_eq!(view_model.active_space, Some(SpaceId(1)));
        assert_eq!(view_model.active_tab, Some(space1_normal));

        // Switching back to Work restores the newly opened Work tab.
        core.invoke(Command::SpaceSwitch { space_id: SpaceId(2) }).unwrap();
        assert_eq!(core.model().active_tab, Some(new_work_tab));
    }

    #[test]
    fn essentials_pin_unpin_and_clear_tabs_enforce_section_rules() {
        let core = StubBackend::new();
        let mut view_model = core.model();
        let sub = core.subscribe();

        let normal_tab = view_model.normal_tabs_in_space(SpaceId(1))[0].id;
        let pinned_before = view_model.pinned_tabs_in_space(SpaceId(1)).len();
        let essentials_before = view_model.essential_tabs().len();

        // Pin normal tab.
        core.invoke(Command::TabPin {
            tab_id: Some(normal_tab),
        })
        .unwrap();
        assert_eq!(core.model().tab(normal_tab).unwrap().kind, TabKind::Pinned);
        assert_eq!(core.model().pinned_tabs_in_space(SpaceId(1)).len(), pinned_before + 1);

        // Unpin back to normal.
        core.invoke(Command::TabUnpin {
            tab_id: Some(normal_tab),
        })
        .unwrap();
        assert_eq!(core.model().tab(normal_tab).unwrap().kind, TabKind::Normal);
        assert_eq!(core.model().pinned_tabs_in_space(SpaceId(1)).len(), pinned_before);

        // Promote to essentials (shared across spaces: space_id becomes None).
        core.invoke(Command::TabAddToEssentials {
            tab_id: Some(normal_tab),
        })
        .unwrap();
        assert_eq!(core.model().tab(normal_tab).unwrap().kind, TabKind::Essential);
        assert_eq!(core.model().tab(normal_tab).unwrap().space_id, None);
        assert_eq!(core.model().essential_tabs().len(), essentials_before + 1);

        // Remove from essentials while in Space 2 -> lands in Space 2.
        core.invoke(Command::SpaceSwitch { space_id: SpaceId(2) }).unwrap();
        core.invoke(Command::TabRemoveFromEssentials {
            tab_id: Some(normal_tab),
        })
        .unwrap();
        assert_eq!(core.model().tab(normal_tab).unwrap().kind, TabKind::Normal);
        assert_eq!(core.model().tab(normal_tab).unwrap().space_id, Some(SpaceId(2)));
        assert_eq!(core.model().essential_tabs().len(), essentials_before);

        // Switch back to Space 1 and clear normal tabs: pinned, folders, and essentials remain intact.
        core.invoke(Command::SpaceSwitch { space_id: SpaceId(1) }).unwrap();
        let pinned_count = core.model().pinned_tabs_in_space(SpaceId(1)).len();
        let folder_count = core.model().folders_in_space(SpaceId(1)).len();
        core.invoke(Command::SpaceClearTabs { space_id: None }).unwrap();

        while let Ok(event) = sub.try_recv() {
            view_model.apply_event(&event);
        }
        assert_eq!(view_model, core.model());
        assert!(view_model.normal_tabs_in_space(SpaceId(1)).is_empty());
        assert_eq!(view_model.pinned_tabs_in_space(SpaceId(1)).len(), pinned_count);
        assert_eq!(view_model.folders_in_space(SpaceId(1)).len(), folder_count);
        assert_eq!(view_model.essential_tabs().len(), essentials_before);
    }

    #[test]
    fn folders_collapse_with_active_child_and_support_crud_commands() {
        let core = StubBackend::new();
        let mut view_model = core.model();
        let sub = core.subscribe();

        // Collapsed folder "Engine" (FolderId(2)) hides its inactive child tab.
        let engine_folder = FolderId(2);
        assert!(view_model.folder(engine_folder).unwrap().collapsed);
        assert!(view_model.visible_folder_tabs(engine_folder).is_empty());

        // Activating the child inside the collapsed folder keeps that active child visible.
        let engine_child = view_model.folder_tabs(engine_folder)[0].id;
        core.invoke(Command::TabActivate { tab_id: engine_child }).unwrap();
        assert_eq!(
            core.model()
                .visible_folder_tabs(engine_folder)
                .iter()
                .map(|t| t.id)
                .collect::<Vec<_>>(),
            vec![engine_child]
        );

        // Toggle collapsed expands it, then rename and create/unpack/delete folders.
        core.invoke(Command::FolderToggleCollapsed {
            folder_id: engine_folder,
        })
        .unwrap();
        assert!(!core.model().folder(engine_folder).unwrap().collapsed);

        core.invoke(Command::FolderRename {
            folder_id: engine_folder,
            name: "Core Engine".to_string(),
        })
        .unwrap();
        assert_eq!(core.model().folder(engine_folder).unwrap().name, "Core Engine");

        let normal_tab = core.model().normal_tabs_in_space(SpaceId(1))[0].id;
        core.invoke(Command::FolderCreate {
            name: Some("Reading".to_string()),
            space_id: Some(SpaceId(1)),
            tab_id: Some(normal_tab),
            parent_folder_id: None,
        })
        .unwrap();
        let created_id = core.model().folders.iter().find(|f| f.name == "Reading").unwrap().id;
        assert_eq!(core.model().tab(normal_tab).unwrap().folder_id, Some(created_id));

        // Unpack keeps the tab and deletes the folder.
        core.invoke(Command::FolderUnpack { folder_id: created_id }).unwrap();
        assert!(core.model().folder(created_id).is_none());
        assert!(core.model().tab(normal_tab).is_some());
        assert_eq!(core.model().tab(normal_tab).unwrap().folder_id, None);

        // Delete removes the folder and closes its tabs.
        core.invoke(Command::FolderDelete {
            folder_id: engine_folder,
        })
        .unwrap();
        assert!(core.model().folder(engine_folder).is_none());
        assert!(core.model().tab(engine_child).is_none());

        while let Ok(event) = sub.try_recv() {
            view_model.apply_event(&event);
        }
        assert_eq!(view_model, core.model());
    }

    #[test]
    fn folders_nest_move_and_unpack_into_their_parent() {
        let core = StubBackend::new();
        let mut view_model = core.model();
        let sub = core.subscribe();
        let ui_spec = FolderId(1);
        let engine = FolderId(2);
        let design = FolderId(3);
        let space = SpaceId(1);
        let ids = |folders: Vec<&Folder>| folders.into_iter().map(|f| f.id).collect::<Vec<_>>();

        // The sample nests "Design" in "UI Spec"; the drawn order puts a folder's subfolders right after it.
        assert_eq!(core.model().folder_parent(design), Some(ui_spec));
        assert_eq!(ids(core.model().child_folders(space, None)), vec![ui_spec, engine]);
        assert_eq!(
            ids(core.model().folders_in_drawn_order(space)),
            vec![ui_spec, design, engine]
        );
        assert_eq!(core.model().folder_path(design), "UI Spec / Design");

        // A new subfolder lands inside its parent, after the parent's other subfolders, and opens its rename.
        core.invoke(Command::FolderCreate {
            name: None,
            space_id: None,
            tab_id: None,
            parent_folder_id: Some(ui_spec),
        })
        .unwrap();
        let research = core.model().child_folders(space, Some(ui_spec))[1].id;
        assert_eq!(core.model().folder(research).unwrap().name, "New Folder");
        assert_eq!(
            ids(core.model().folders_in_drawn_order(space)),
            vec![ui_spec, design, research, engine]
        );

        // Moving "Engine" into "Design", then before "Design" among UI Spec's subfolders.
        core.invoke(Command::FolderReorder {
            folder_id: engine,
            target_index: usize::MAX,
            parent_folder_id: Some(design),
        })
        .unwrap();
        assert_eq!(core.model().folder_parent(engine), Some(design));
        assert_eq!(core.model().folder_depth(engine), 2);
        core.invoke(Command::FolderReorder {
            folder_id: engine,
            target_index: 0,
            parent_folder_id: Some(ui_spec),
        })
        .unwrap();
        assert_eq!(
            ids(core.model().child_folders(space, Some(ui_spec))),
            vec![engine, design, research]
        );

        // A folder cannot move into itself or anything inside it.
        assert!(
            core.invoke(Command::FolderReorder {
                folder_id: ui_spec,
                target_index: 0,
                parent_folder_id: Some(design),
            })
            .is_err()
        );
        assert_eq!(core.model().folder_parent(ui_spec), None);

        // Unpacking "UI Spec" hands its tabs and subfolders to the top level, where it was.
        let docs_tab = core.model().folder_tabs(ui_spec)[0].id;
        core.invoke(Command::FolderUnpack { folder_id: ui_spec }).unwrap();
        assert_eq!(core.model().tab(docs_tab).unwrap().folder_id, None);
        assert_eq!(
            ids(core.model().child_folders(space, None)),
            vec![engine, design, research]
        );

        // Unpacking a subfolder hands its tabs to its parent.
        core.invoke(Command::FolderReorder {
            folder_id: design,
            target_index: 0,
            parent_folder_id: Some(research),
        })
        .unwrap();
        let tokens_tab = core.model().folder_tabs(design)[0].id;
        core.invoke(Command::FolderUnpack { folder_id: design }).unwrap();
        assert_eq!(core.model().tab(tokens_tab).unwrap().folder_id, Some(research));
        assert!(core.model().folder(research).unwrap().tab_ids.contains(&tokens_tab));

        while let Ok(event) = sub.try_recv() {
            view_model.apply_event(&event);
        }
        assert_eq!(view_model, core.model());
    }

    #[test]
    fn folders_refuse_nesting_past_the_depth_limit() {
        let core = StubBackend::new();
        let space = SpaceId(1);
        let mut parent = FolderId(1);
        // "UI Spec" is level 1; add levels until the limit.
        for level in 2..=MAX_FOLDER_DEPTH {
            core.invoke(Command::FolderCreate {
                name: Some(format!("Level {level}")),
                space_id: None,
                tab_id: None,
                parent_folder_id: Some(parent),
            })
            .unwrap();
            parent = core
                .model()
                .child_folders(space, Some(parent))
                .last()
                .map(|f| f.id)
                .unwrap();
        }
        assert_eq!(core.model().folder_depth(parent), MAX_FOLDER_DEPTH - 1);
        assert!(
            core.invoke(Command::FolderCreate {
                name: Some("Too deep".to_string()),
                space_id: None,
                tab_id: None,
                parent_folder_id: Some(parent),
            })
            .is_err()
        );
        // "Design" holds no subfolders, so it fits in the deepest folder's parent but not in the deepest folder.
        let deepest_parent = core.model().folder_parent(parent).unwrap();
        assert!(!core.model().can_nest_folder(FolderId(2), Some(parent)));
        assert!(core.model().can_nest_folder(FolderId(2), Some(deepest_parent)));
        // "UI Spec"'s whole chain cannot go under "Engine": it would be MAX + 1 levels deep.
        assert!(!core.model().can_nest_folder(FolderId(1), Some(FolderId(2))));
    }

    #[test]
    fn folder_delete_removes_subfolders_and_closes_their_tabs() {
        let core = StubBackend::new();
        let mut view_model = core.model();
        let sub = core.subscribe();
        let tokens_tab = core.model().folder_tabs(FolderId(3))[0].id;
        core.invoke(Command::FolderDelete { folder_id: FolderId(1) }).unwrap();
        assert!(core.model().folder(FolderId(1)).is_none());
        assert!(core.model().folder(FolderId(3)).is_none());
        assert!(core.model().tab(tokens_tab).is_none());
        assert!(!core.model().folder_parents.contains_key(&FolderId(3)));
        while let Ok(event) = sub.try_recv() {
            view_model.apply_event(&event);
        }
        assert_eq!(view_model, core.model());
    }

    #[test]
    fn collapsed_folders_hide_subfolders_but_keep_the_active_tab_on_the_outermost() {
        let core = StubBackend::new();
        let tokens_tab = core.model().folder_tabs(FolderId(3))[0].id;
        core.invoke(Command::TabActivate { tab_id: tokens_tab }).unwrap();
        core.invoke(Command::FolderToggleCollapsed { folder_id: FolderId(1) })
            .unwrap();
        let model = core.model();
        assert!(model.folder_hidden_by_ancestor(FolderId(3)));
        assert_eq!(model.outermost_collapsed_folder(FolderId(3)), Some(FolderId(1)));
        assert_eq!(
            model
                .visible_folder_tabs(FolderId(1))
                .iter()
                .map(|t| t.id)
                .collect::<Vec<_>>(),
            vec![tokens_tab]
        );
        assert!(model.visible_folder_tabs(FolderId(3)).is_empty());
        let rows = crate::focus::explorer_targets(&model);
        assert!(rows.contains(&crate::focus::FocusTarget::Folder(FolderId(1))));
        assert!(!rows.contains(&crate::focus::FocusTarget::Folder(FolderId(3))));
        assert!(rows.contains(&crate::focus::FocusTarget::Tab(tokens_tab)));
    }

    #[test]
    fn tab_move_reorders_within_and_across_sections() {
        let core = StubBackend::new();
        let mut view_model = core.model();
        let sub = core.subscribe();

        let normals: Vec<TabId> = view_model
            .normal_tabs_in_space(SpaceId(1))
            .iter()
            .map(|t| t.id)
            .collect();
        assert!(normals.len() >= 3);
        let moved = normals[2];

        // Move third normal tab to index 0.
        core.invoke(Command::TabMove {
            tab_id: moved,
            target: TabMoveTarget::Normal {
                space_id: Some(SpaceId(1)),
                index: 0,
            },
        })
        .unwrap();
        assert_eq!(core.model().normal_tabs_in_space(SpaceId(1))[0].id, moved);

        // Move into folder UI Spec at index 0.
        core.invoke(Command::TabMove {
            tab_id: moved,
            target: TabMoveTarget::Folder {
                folder_id: FolderId(1),
                index: 0,
            },
        })
        .unwrap();
        assert_eq!(core.model().folder_tabs(FolderId(1))[0].id, moved);

        // Move into pinned tabs at index 0.
        core.invoke(Command::TabMove {
            tab_id: moved,
            target: TabMoveTarget::Pinned {
                space_id: Some(SpaceId(1)),
                index: 0,
            },
        })
        .unwrap();
        assert_eq!(core.model().pinned_tabs_in_space(SpaceId(1))[0].id, moved);

        // Move to Space 2 via tab.move_to_space.
        core.invoke(Command::TabMoveToSpace {
            tab_id: Some(moved),
            space_id: SpaceId(2),
        })
        .unwrap();
        assert_eq!(core.model().tab(moved).unwrap().space_id, Some(SpaceId(2)));

        while let Ok(event) = sub.try_recv() {
            view_model.apply_event(&event);
        }
        assert_eq!(view_model, core.model());
    }

    #[test]
    fn tab_rename_and_sidebar_notification_commands_publish_events() {
        let core = StubBackend::new();
        let mut view_model = core.model();
        let sub = core.subscribe();

        let target = view_model.normal_tabs_in_space(SpaceId(1))[0].id;
        core.invoke(Command::TabRename {
            tab_id: Some(target),
            title: "  Sprint   Notes  ".to_string(),
        })
        .unwrap();
        assert_eq!(core.model().tab(target).unwrap().display_title(), "Sprint Notes");

        // Page title updates preserve custom_title.
        core.feed_tab_updated(
            target,
            TabUpdate {
                title: Some("Original Page Title".to_string()),
                ..TabUpdate::default()
            },
        );
        assert_eq!(core.model().tab(target).unwrap().display_title(), "Sprint Notes");

        // Empty rename clears the custom title back to the page title.
        core.invoke(Command::TabRename {
            tab_id: Some(target),
            title: "   ".to_string(),
        })
        .unwrap();
        assert_eq!(core.model().tab(target).unwrap().display_title(), "Original Page Title");

        // Sidebar notification add and dismiss.
        let notif = sample_update_notification();
        let notif_id = notif.id;
        core.show_notification(notif);
        assert_eq!(core.model().sidebar_notifications.len(), 1);
        core.invoke(Command::NotificationDismiss {
            notification_id: notif_id,
        })
        .unwrap();
        assert!(core.model().sidebar_notifications.is_empty());

        while let Ok(event) = sub.try_recv() {
            view_model.apply_event(&event);
        }
        assert_eq!(view_model, core.model());
    }

    #[test]
    fn phase2_commands_parse_and_have_descriptors() {
        let core = StubBackend::new();
        let names: Vec<String> = core.commands().into_iter().map(|d| d.name).collect();
        for required in [
            "space.switch",
            "space.next",
            "space.previous",
            "space.clear_tabs",
            "tab.pin",
            "tab.unpin",
            "tab.toggle_pin",
            "tab.add_to_essentials",
            "tab.remove_from_essentials",
            "tab.toggle_essential",
            "tab.toggle_mute",
            "tab.duplicate",
            "tab.rename",
            "tab.start_rename",
            "tab.move",
            "tab.move_to_folder",
            "tab.move_to_space",
            "folder.create",
            "folder.rename",
            "folder.start_rename",
            "folder.delete",
            "folder.unpack",
            "folder.toggle_collapsed",
            "notification.dismiss",
        ] {
            assert!(names.iter().any(|n| n == required), "missing descriptor `{required}`");
        }

        assert_eq!(
            Command::from_name_and_args("space.next", &[]).unwrap(),
            Command::SpaceNext
        );
        assert_eq!(
            Command::from_name_and_args("space.previous", &[]).unwrap(),
            Command::SpacePrevious
        );
        assert_eq!(
            Command::from_name_and_args(
                "tab.move",
                &[
                    ("tab_id".to_string(), "9".to_string()),
                    ("section".to_string(), "folder".to_string()),
                    ("folder_id".to_string(), "1".to_string()),
                    ("index".to_string(), "2".to_string()),
                ]
            )
            .unwrap(),
            Command::TabMove {
                tab_id: TabId(9),
                target: TabMoveTarget::Folder {
                    folder_id: FolderId(1),
                    index: 2,
                },
            }
        );
        assert_eq!(
            Command::from_name_and_args(
                "notification.dismiss",
                &[("notification_id".to_string(), "1".to_string())]
            )
            .unwrap(),
            Command::NotificationDismiss {
                notification_id: NotificationId(1),
            }
        );
    }

    #[test]
    fn tracking_protection_shows_what_a_click_did() {
        use crate::site_info::{ContentBlockingStatus, TabContentBlocking};
        let core = StubBackend::new();
        let tab = core.model().active_tab().cloned().unwrap();
        let Some(host) = crate::site_info::content_blocking_host(&tab.url) else {
            panic!("the first tab shows a website");
        };
        let status = || core.model().active_site_info().content_blocking.unwrap().status;
        let click = || {
            core.invoke(Command::SiteTrackingProtectionToggle { origin: None })
                .unwrap()
        };
        // The blocker is off for the whole browser, as it is at first.
        core.state.lock().unwrap().model.tab_content_blocking.insert(
            tab.id,
            TabContentBlocking {
                site: Some(host.clone()),
                status: ContentBlockingStatus::Disabled,
                blocked_resources: Vec::new(),
            },
        );
        click();
        assert_eq!(status(), ContentBlockingStatus::Enabled);
        assert!(core.model().privacy.content_blocker_enabled);
        assert!(!core.model().content_blocker_disabled_hosts.contains(&host));
        click();
        assert_eq!(status(), ContentBlockingStatus::SiteDisabled);
        assert!(core.model().privacy.content_blocker_enabled);
        assert!(core.model().content_blocker_disabled_hosts.contains(&host));
        click();
        assert_eq!(status(), ContentBlockingStatus::Enabled);
    }

    #[test]
    fn site_controls_mirror_the_engine_and_store_the_rest() {
        let core = StubBackend::new();
        let url = core.model().active_tab().map(|tab| tab.url.clone()).unwrap();
        let host = crate::site_info::content_blocking_host(&url);

        // Tracking Protection follows the engine's blocker exceptions, and toggling writes them.
        if let Some(host) = host.clone() {
            core.feed_engine_site_settings(vec![host.clone()], Vec::new());
            assert!(!core.model().active_site_info().tracking_protection_enabled);
            core.invoke(Command::SiteTrackingProtectionToggle { origin: None })
                .unwrap();
            assert!(core.model().active_site_info().tracking_protection_enabled);
            assert!(!core.model().content_blocker_disabled_hosts.contains(&host));
        }

        // Autoplay rules from the engine become the site's autoplay row; bare hosts pass through untouched.
        let origin = crate::site_info::origin_for_url(&url);
        core.feed_engine_site_settings(
            Vec::new(),
            vec![
                (origin.clone(), "block-audio-and-video".to_string()),
                ("bare.example".to_string(), "allow-audio-and-video".to_string()),
            ],
        );
        assert_eq!(
            core.model()
                .active_site_info()
                .permission_state(SitePermissionKind::Autoplay),
            PermissionState::BlockAll
        );
        assert_eq!(
            StubBackend::autoplay_filters_locked(&core.state.lock().unwrap()),
            vec![
                (origin.clone(), "block-audio-and-video".to_string()),
                ("bare.example".to_string(), "allow-audio-and-video".to_string()),
            ]
        );

        // The engine's own permission rows appear, and "ask" removes them.
        core.feed_engine_site_permissions(&url, &[(SitePermissionKind::Location, Some(PermissionState::Block))]);
        assert_eq!(
            core.model()
                .active_site_info()
                .permission_state(SitePermissionKind::Location),
            PermissionState::Block
        );
        core.feed_engine_site_permissions(&url, &[(SitePermissionKind::Location, None)]);
        assert_eq!(
            core.model()
                .active_site_info()
                .permission_state(SitePermissionKind::Location),
            PermissionState::Prompt
        );

        // A microphone in use shows as an allowed row until the capture stops.
        let tab = core.model().active_tab.unwrap();
        core.feed_tab_microphone_in_use(tab, true);
        assert!(
            core.model()
                .active_site_info()
                .visible_permissions()
                .iter()
                .any(|row| row.kind == SitePermissionKind::Microphone && row.state == PermissionState::Allow)
        );
        core.feed_tab_microphone_in_use(tab, false);
        assert!(core.model().active_site_info().in_use.is_empty());

        // Kinds the engine does not store are saved to site-settings.json and come back.
        let dir = std::env::temp_dir().join(format!("zendia-site-controls-{}", std::process::id()));
        let path = dir.join("site-settings.json");
        core.apply_site_store(Some(path.clone()), Default::default());
        core.invoke(Command::SitePermissionSet {
            origin: None,
            permission: SitePermissionKind::Xr,
            state: PermissionState::Allow,
        })
        .unwrap();
        let record = crate::site_store::load_site_store_from(&path).unwrap();
        let fresh = StubBackend::new();
        fresh.apply_site_store(None, record);
        assert_eq!(
            fresh
                .model()
                .site_info_for_url(&url)
                .permission_state(SitePermissionKind::Xr),
            PermissionState::Allow
        );
        let _ = std::fs::remove_dir_all(dir);

        // Reader view: a new document resets it.
        core.feed_tab_reader_state(tab, Some(true), Some(true));
        assert!(core.model().active_site_info().reader_mode_active);
        core.on_tab_navigated(tab, Some("https://other.example/"));
        assert!(!core.model().active_site_info().reader_mode_active);
    }

    #[test]
    fn page_load_follows_the_engine_messages_in_their_order() {
        use crate::page_load::{LoadOutcome, LoadPhase};
        let core = StubBackend::new();
        let tab = core.model().active_tab.expect("sample tab");
        let title = core.model().tab(tab).unwrap().title.clone();
        let load = |core: &StubBackend| core.model().page_loads.get(&tab).copied().expect("a load");
        let loading = |is_loading| TabUpdate {
            is_loading: Some(is_loading),
            ..TabUpdate::default()
        };

        core.feed_tab_updated(tab, loading(true));
        core.feed_tab_load_started(tab);
        let first = load(&core);
        assert_eq!(first.phase, LoadPhase::Waiting);
        // A view state update repeats the old title: not an answer.
        core.feed_tab_updated(
            tab,
            TabUpdate {
                title: Some(title),
                is_loading: Some(true),
                ..TabUpdate::default()
            },
        );
        assert_eq!(load(&core).phase, LoadPhase::Waiting);
        // The new document resets the title: the site answered.
        core.feed_tab_updated(
            tab,
            TabUpdate {
                title: Some("https://example.com/".to_string()),
                ..TabUpdate::default()
            },
        );
        assert_eq!(load(&core).phase, LoadPhase::Building);
        // The engine says "not loading" just before "finished".
        core.feed_tab_updated(tab, loading(false));
        assert_eq!(load(&core).ended.map(|(o, _)| o), Some(LoadOutcome::Stopped));
        core.feed_tab_load_finished(tab);
        assert_eq!(load(&core).ended.map(|(o, _)| o), Some(LoadOutcome::Finished));
        assert_eq!(load(&core).seq, first.seq);

        // A link followed while the next page builds starts a new load.
        core.feed_tab_updated(tab, loading(true));
        core.feed_tab_updated(
            tab,
            TabUpdate {
                title: Some("Second".to_string()),
                ..TabUpdate::default()
            },
        );
        let second = load(&core);
        assert!(second.seq > first.seq);
        core.feed_tab_load_started(tab);
        assert!(load(&core).seq > second.seq);
        assert_eq!(load(&core).phase, LoadPhase::Waiting);
        core.feed_tab_load_crashed(tab);
        assert_eq!(load(&core).ended.map(|(o, _)| o), Some(LoadOutcome::Crashed));
    }

    #[test]
    fn bookmark_editor_adds_edits_moves_and_saves_bookmarks() {
        let core = StubBackend::new();
        let dir = std::env::temp_dir().join(format!("zendia-bookmark-flow-{}", std::process::id()));
        let path = dir.join("bookmarks.json");
        core.apply_bookmark_store(Some(path.clone()), None);
        assert!(
            core.model().bookmarks.is_empty(),
            "the real window starts with no sample bookmarks"
        );
        let sub = core.subscribe();

        core.invoke(Command::SiteBookmarkEdit { tab_id: None }).unwrap();
        let bookmark = core.model().bookmarks[0].clone();
        assert_eq!(bookmark.folder_id, crate::model::BOOKMARKS_TOOLBAR);
        assert!(core.model().active_site_info().bookmarked);
        let mut opened = None;
        while let Ok(event) = sub.try_recv() {
            if let Event::ViewRequested {
                request: ViewRequest::BookmarkEditorOpen { bookmark_id, is_new },
                ..
            } = event
            {
                opened = Some((bookmark_id, is_new));
            }
        }
        assert_eq!(opened, Some((bookmark.id, true)));

        core.invoke(Command::BookmarkFolderCreate {
            parent: crate::model::OTHER_BOOKMARKS,
            title: "New Folder".to_string(),
        })
        .unwrap();
        let folder = core.model().bookmark_folders.last().unwrap().clone();
        assert_eq!(folder.parent, Some(crate::model::OTHER_BOOKMARKS));
        core.invoke(Command::BookmarkUpdate {
            bookmark_id: bookmark.id,
            title: "Renamed".to_string(),
            folder_id: folder.id,
            spaces: vec![SpaceId(1)],
            url: None,
        })
        .unwrap();

        // A second click on a bookmarked page edits it rather than adding another.
        core.invoke(Command::SiteBookmarkEdit { tab_id: None }).unwrap();
        assert_eq!(core.model().bookmarks.len(), 1);

        let fresh = StubBackend::new();
        fresh.apply_bookmark_store(None, crate::bookmark_store::load_bookmark_store_from(&path).unwrap());
        let saved = fresh.model().bookmarks[0].clone();
        assert_eq!(
            (saved.title.as_str(), saved.folder_id, saved.spaces.clone()),
            ("Renamed", folder.id, vec![SpaceId(1)])
        );
        assert_eq!(saved.folder.as_deref(), Some("New Folder"));

        core.invoke(Command::BookmarkRemove {
            bookmark_id: bookmark.id,
            undoable: false,
        })
        .unwrap();
        assert!(!core.model().active_site_info().bookmarked);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_bookmark_manager_moves_renames_removes_and_restores() {
        use crate::model::{BOOKMARKS_TOOLBAR, OTHER_BOOKMARKS};
        let core = StubBackend::new();
        let ids = |core: &StubBackend, folder: u64| -> Vec<u64> {
            core.model()
                .bookmarks
                .iter()
                .filter(|b| b.folder_id == folder)
                .map(|b| b.id.0)
                .collect()
        };
        let toolbar = ids(&core, BOOKMARKS_TOOLBAR);
        assert!(toolbar.len() >= 3, "the sample has bookmarks in the toolbar");

        // Reorder inside a folder: the last one goes first.
        let last = *toolbar.last().unwrap();
        core.invoke(Command::BookmarkMove {
            bookmark_id: BookmarkId(last),
            folder_id: BOOKMARKS_TOOLBAR,
            before: Some(BookmarkId(toolbar[0])),
        })
        .unwrap();
        assert_eq!(ids(&core, BOOKMARKS_TOOLBAR)[0], last);

        // Into a new folder, at its end.
        core.invoke(Command::BookmarkFolderCreate {
            parent: OTHER_BOOKMARKS,
            title: "Reading".to_string(),
        })
        .unwrap();
        let folder = core.model().bookmark_folders.last().unwrap().id;
        core.invoke(Command::BookmarkMove {
            bookmark_id: BookmarkId(toolbar[0]),
            folder_id: folder,
            before: None,
        })
        .unwrap();
        core.invoke(Command::BookmarkMove {
            bookmark_id: BookmarkId(toolbar[1]),
            folder_id: folder,
            before: None,
        })
        .unwrap();
        assert_eq!(ids(&core, folder), vec![toolbar[0], toolbar[1]]);
        let moved = core
            .model()
            .bookmarks
            .iter()
            .find(|b| b.id.0 == toolbar[0])
            .cloned()
            .unwrap();
        assert_eq!(moved.folder.as_deref(), Some("Reading"));

        // A new address through bookmark.update.
        core.invoke(Command::BookmarkUpdate {
            bookmark_id: BookmarkId(toolbar[0]),
            title: "Renamed".to_string(),
            folder_id: folder,
            spaces: Vec::new(),
            url: Some(" https://example.org/new ".to_string()),
        })
        .unwrap();
        let updated = core
            .model()
            .bookmarks
            .iter()
            .find(|b| b.id.0 == toolbar[0])
            .cloned()
            .unwrap();
        assert_eq!(updated.url, "https://example.org/new");

        // Folder names: roots keep theirs, the user's change everywhere.
        assert!(
            core.invoke(Command::BookmarkFolderRename {
                folder_id: BOOKMARKS_TOOLBAR,
                title: "Bar".to_string(),
            })
            .is_err()
        );
        core.invoke(Command::BookmarkFolderRename {
            folder_id: folder,
            title: "Later".to_string(),
        })
        .unwrap();
        assert!(
            core.model()
                .bookmarks
                .iter()
                .filter(|b| b.folder_id == folder)
                .all(|b| b.folder.as_deref() == Some("Later"))
        );

        // Removing a bookmark, then the folder with a subfolder, and undoing both in turn.
        let before_all: Vec<u64> = core.model().bookmarks.iter().map(|b| b.id.0).collect();
        core.invoke(Command::BookmarkFolderCreate {
            parent: folder,
            title: "Inner".to_string(),
        })
        .unwrap();
        let inner = core.model().bookmark_folders.last().unwrap().id;
        core.invoke(Command::BookmarkMove {
            bookmark_id: BookmarkId(toolbar[1]),
            folder_id: inner,
            before: None,
        })
        .unwrap();
        let with_inner: Vec<u64> = core.model().bookmarks.iter().map(|b| b.id.0).collect();
        let lone = ids(&core, BOOKMARKS_TOOLBAR)[0];
        core.invoke(Command::BookmarkRemove {
            bookmark_id: BookmarkId(lone),
            undoable: true,
        })
        .unwrap();
        core.invoke(Command::BookmarkFolderRemove { folder_id: folder })
            .unwrap();
        assert!(
            !core
                .model()
                .bookmark_folders
                .iter()
                .any(|f| f.id == folder || f.id == inner)
        );
        assert!(ids(&core, folder).is_empty() && ids(&core, inner).is_empty());
        core.invoke(Command::BookmarkRestore).unwrap();
        assert!(core.model().bookmark_folders.iter().any(|f| f.id == inner));
        assert_eq!(ids(&core, inner), vec![toolbar[1]]);
        core.invoke(Command::BookmarkRestore).unwrap();
        let restored: Vec<u64> = core.model().bookmarks.iter().map(|b| b.id.0).collect();
        assert_eq!(restored, with_inner);
        assert_eq!(restored.len(), before_all.len());
        // Nothing left to undo.
        core.invoke(Command::BookmarkRestore).unwrap();

        // The roots stay.
        assert!(
            core.invoke(Command::BookmarkFolderRemove {
                folder_id: OTHER_BOOKMARKS
            })
            .is_err()
        );
    }

    #[test]
    fn bookmark_commands_parse_from_names() {
        let args = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
            pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
        };
        assert_eq!(
            Command::from_name_and_args("bookmark.open", &args(&[("bookmark_id", "4")])).unwrap(),
            Command::BookmarkOpen {
                bookmark_id: BookmarkId(4),
                new_tab: true,
                in_background: false,
            }
        );
        assert_eq!(
            Command::from_name_and_args(
                "bookmark.move",
                &args(&[("bookmark_id", "4"), ("folder_id", "3"), ("before", "2")])
            )
            .unwrap(),
            Command::BookmarkMove {
                bookmark_id: BookmarkId(4),
                folder_id: 3,
                before: Some(BookmarkId(2)),
            }
        );
        assert_eq!(
            Command::from_name_and_args("bookmark.restore", &[]).unwrap(),
            Command::BookmarkRestore
        );
        for command in [
            "bookmark.open",
            "bookmark.move",
            "bookmark.restore",
            "bookmark.folder.rename",
            "bookmark.folder.remove",
        ] {
            assert!(
                crate::commands::builtin_command_descriptors()
                    .iter()
                    .any(|d| d.name == command),
                "{command} is in the catalogue"
            );
        }
    }

    #[test]
    fn site_get_extensions_opens_the_store_once_then_switches_to_it() {
        let core = StubBackend::new();
        let store = crate::site_info::GET_EXTENSIONS_URL;
        let before = core.model().tabs.len();

        core.invoke(Command::SiteGetExtensions {
            store: Default::default(),
        })
        .unwrap();
        let store_tab = {
            let model = core.model();
            assert_eq!(model.tabs.len(), before + 1);
            let active = model.active_tab().expect("the store tab is active");
            assert_eq!(active.url, store);
            active.id
        };

        let other = core
            .model()
            .tabs
            .iter()
            .find(|tab| tab.id != store_tab)
            .map(|tab| tab.id)
            .unwrap();
        core.invoke(Command::TabActivate { tab_id: other }).unwrap();
        core.invoke(Command::SiteGetExtensions {
            store: Default::default(),
        })
        .unwrap();
        let model = core.model();
        assert_eq!(
            model.tabs.len(),
            before + 1,
            "a second click switches to the open store tab"
        );
        assert_eq!(model.active_tab().map(|tab| tab.id), Some(store_tab));
    }

    #[test]
    fn site_get_extensions_opens_the_chosen_store() {
        use crate::site_info::ExtensionStore;
        let parse = |args: &[(&str, &str)]| {
            let args: Vec<(String, String)> = args.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            Command::from_name_and_args("site.get_extensions", &args)
        };
        assert_eq!(
            parse(&[]).unwrap(),
            Command::SiteGetExtensions {
                store: ExtensionStore::Firefox
            }
        );
        assert_eq!(
            parse(&[("store", "chrome")]).unwrap(),
            Command::SiteGetExtensions {
                store: ExtensionStore::Chrome
            }
        );
        assert!(parse(&[("store", "opera")]).is_err());

        let core = StubBackend::new();
        core.invoke(Command::SiteGetExtensions {
            store: ExtensionStore::Chrome,
        })
        .unwrap();
        assert_eq!(
            core.model().active_tab().map(|tab| tab.url.clone()),
            Some(crate::site_info::CHROME_WEB_STORE_URL.to_string())
        );
    }

    #[test]
    fn address_bar_palette_and_site_commands_handle_stub_state_and_events() {
        let core = StubBackend::new();
        let sub = core.subscribe();

        // View-level open requests emit their events.
        core.invoke(Command::AddressBarOpen {
            new_tab: true,
            initial_query: None,
            filter: crate::address_bar::AddressBarFilter::All,
        })
        .unwrap();
        assert_eq!(
            sub.try_recv().unwrap(),
            Event::ViewRequested {
                window: None,
                request: ViewRequest::AddressBarOpen {
                    new_tab: true,
                    initial_query: None,
                    filter: crate::address_bar::AddressBarFilter::All,
                }
            }
        );

        core.invoke(Command::PaletteOpen {
            initial_query: Some("theme".to_string()),
        })
        .unwrap();
        assert_eq!(
            sub.try_recv().unwrap(),
            Event::ViewRequested {
                window: None,
                request: ViewRequest::PaletteOpen {
                    initial_query: Some("theme".to_string())
                }
            }
        );

        core.invoke(Command::SitePanelToggle).unwrap();
        assert_eq!(
            sub.try_recv().unwrap(),
            Event::ViewRequested {
                window: None,
                request: ViewRequest::SitePanelToggle
            }
        );

        // Search engine setting updates core state and governs address_bar.submit.
        core.invoke(Command::SettingsSetSearchEngine {
            name: "DuckDuckGo".to_string(),
            search_url: "https://duckduckgo.com/?q=%s".to_string(),
        })
        .unwrap();
        assert_eq!(core.model().search_engine.name, "DuckDuckGo");
        assert!(matches!(sub.try_recv().unwrap(), Event::SearchEngineChanged { .. }));

        let before_tabs = core.model().tabs.len();
        core.invoke(Command::AddressBarSubmit {
            input: "rust language".to_string(),
            new_tab: true,
        })
        .unwrap();
        assert_eq!(core.model().tabs.len(), before_tabs + 1);
        assert_eq!(
            core.model().active_tab().unwrap().url,
            "https://duckduckgo.com/?q=rust+language"
        );
        // Drain tab opened & activated events.
        while sub.try_recv().is_ok() {}

        // Switch to tab across spaces switches space and activates target tab.
        let work_tab_id = TabId(14);
        core.invoke(Command::AddressBarSwitchToTab { tab_id: work_tab_id })
            .unwrap();
        assert_eq!(core.model().active_space, Some(SpaceId(2)));
        assert_eq!(core.model().active_tab, Some(work_tab_id));
        while sub.try_recv().is_ok() {}

        // Site permissions, tracking protection, clear data, and bookmarks.
        core.invoke(Command::SitePermissionSet {
            origin: None,
            permission: SitePermissionKind::Microphone,
            state: PermissionState::Allow,
        })
        .unwrap();
        assert_eq!(
            core.model()
                .active_site_info()
                .permission_state(SitePermissionKind::Microphone),
            PermissionState::Allow
        );
        assert!(matches!(sub.try_recv().unwrap(), Event::SiteInfoUpdated { .. }));

        let tp_before = core.model().active_site_info().tracking_protection_enabled;
        core.invoke(Command::SiteTrackingProtectionToggle { origin: None })
            .unwrap();
        assert_eq!(core.model().active_site_info().tracking_protection_enabled, !tp_before);
        assert!(matches!(
            sub.try_recv().unwrap(),
            Event::ContentBlockerExceptionsChanged { .. }
        ));

        core.invoke(Command::SiteClearData { origin: None }).unwrap();
        assert!(core.model().active_site_info().data.is_empty());
        assert!(matches!(sub.try_recv().unwrap(), Event::SiteDataCleared { .. }));
        assert!(matches!(sub.try_recv().unwrap(), Event::SiteInfoUpdated { .. }));

        let was_bookmarked = core.model().active_site_info().bookmarked;
        core.invoke(Command::SiteBookmarkToggle { tab_id: None }).unwrap();
        assert_eq!(core.model().active_site_info().bookmarked, !was_bookmarked);
        while sub.try_recv().is_ok() {}

        // Action row commands and global action helpers.
        core.invoke(Command::SiteShare { tab_id: None }).unwrap();
        assert!(matches!(sub.try_recv().unwrap(), Event::ClipboardCopyRequested { .. }));
        core.invoke(Command::SiteScreenshot { tab_id: None }).unwrap();
        core.invoke(Command::SiteReaderModeToggle { tab_id: None }).unwrap();

        let compact_before = core.model().layout.compact_mode;
        core.invoke(Command::LayoutToggleCompactMode).unwrap();
        assert_eq!(core.model().layout.compact_mode, !compact_before);

        let side_before = core.model().layout.sidebar_side;
        core.invoke(Command::SidebarToggleSide).unwrap();
        assert_ne!(core.model().layout.sidebar_side, side_before);

        // Command descriptors and parsing round-trip.
        let names: Vec<String> = core.commands().into_iter().map(|d| d.name).collect();
        for required in [
            "address_bar.open",
            "address_bar.submit",
            "address_bar.switch_to_tab",
            "address_bar.copy_current_url",
            "palette.open",
            "site.panel.toggle",
            "site.permission.set",
            "site.tracking_protection.toggle",
            "site.clear_data",
            "site.bookmark.toggle",
            "site.screenshot",
            "site.share",
            "site.reader_mode.toggle",
            "site.get_extensions",
            "settings.set_search_engine",
            "layout.toggle_compact_mode",
            "sidebar.toggle_side",
            "folder.collapse_all",
            "folder.expand_all",
        ] {
            assert!(names.iter().any(|n| n == required), "missing descriptor `{required}`");
        }
        assert_eq!(
            Command::from_name_and_args(
                "site.permission.set",
                &[
                    ("permission".to_string(), "camera".to_string()),
                    ("state".to_string(), "block".to_string()),
                ]
            )
            .unwrap(),
            Command::SitePermissionSet {
                origin: None,
                permission: SitePermissionKind::Camera,
                state: PermissionState::Block,
            }
        );
    }

    #[test]
    fn only_tabs_the_user_unloaded_look_faded() {
        let core = StubBackend::new();
        let active = core.model().active_tab.unwrap();
        let other = core
            .model()
            .tabs
            .iter()
            .find(|t| t.kind == TabKind::Normal && t.id != active)
            .map(|t| t.id)
            .unwrap();

        // A tab restored from the last session and not loaded yet is unloaded but not faded.
        core.lock().model.unloaded_tabs.insert(other);
        assert!(core.model().is_tab_unloaded(other));
        assert!(!core.model().is_tab_discarded(other));

        core.invoke(Command::TabUnload { tab_id: Some(other) }).unwrap();
        assert!(core.model().is_tab_discarded(other));

        // Showing it loads it again: no longer unloaded or faded.
        core.invoke(Command::TabActivate { tab_id: other }).unwrap();
        assert!(!core.model().is_tab_unloaded(other));
        assert!(!core.model().is_tab_discarded(other));
        assert!(!core.model().discarded_tabs.contains(&other));
    }

    #[test]
    fn pinned_reset_unload_and_multi_close_commands_work() {
        let core = StubBackend::new();
        let pinned_id = core.model().pinned_tabs[0].tab_id;
        let orig_url = core.model().pinned_url_for(pinned_id).unwrap().to_string();

        // Navigate the pinned tab away to trigger URL drift (`PIN-02`).
        core.invoke(Command::NavigationLoadUrl {
            tab_id: Some(pinned_id),
            input: "https://zendia.local/drifted".to_string(),
        })
        .unwrap();
        assert!(core.model().has_pinned_url_drift(pinned_id));

        // Reset restores the original pinned URL.
        core.invoke(Command::TabResetPin {
            tab_id: Some(pinned_id),
        })
        .unwrap();
        assert_eq!(core.model().tab(pinned_id).unwrap().url, orig_url);
        assert!(!core.model().has_pinned_url_drift(pinned_id));

        // Pinned close action unloads first, then closes when already unloaded (`PIN-01`).
        core.invoke(Command::TabPinnedCloseAction {
            tab_id: Some(pinned_id),
        })
        .unwrap();
        assert!(core.model().is_tab_unloaded(pinned_id));
        assert!(core.model().tab(pinned_id).is_some());

        // Rename emits "Tab renamed" toast (`REN-03`).
        let normal_tabs: Vec<TabId> = core
            .model()
            .tabs
            .iter()
            .filter(|t| t.kind == TabKind::Normal)
            .map(|t| t.id)
            .collect();
        core.invoke(Command::TabRename {
            tab_id: Some(normal_tabs[0]),
            title: "Custom Name".to_string(),
        })
        .unwrap();
        assert!(core.model().toasts.iter().any(|t| t.message == "Tab renamed"));

        // Multi-close removes every listed tab (`TAB-04`).
        let to_close = normal_tabs[..2].to_vec();
        core.invoke(Command::TabCloseMultiple {
            tab_ids: to_close.clone(),
        })
        .unwrap();
        for id in to_close {
            assert!(core.model().tab(id).is_none());
        }

        // Space reorder moves Work space before default space (`SPC-01`).
        let work_id = core.model().spaces[1].id;
        core.invoke(Command::SpaceReorder {
            space_id: work_id,
            index: 0,
        })
        .unwrap();
        assert_eq!(core.model().spaces[0].id, work_id);
    }

    #[test]
    fn internal_pages_open_the_library_instead_of_an_empty_page() {
        use crate::library::LibrarySection;
        for (input, section) in [
            ("about:history", LibrarySection::History),
            ("about:downloads", LibrarySection::Downloads),
            ("about:bookmarks", LibrarySection::Bookmarks),
        ] {
            let core = StubBackend::new();
            let url_before = core.model().active_tab().map(|tab| tab.url.clone());
            let sub = core.subscribe();
            core.invoke(Command::AddressBarSubmit {
                input: input.to_string(),
                new_tab: false,
            })
            .unwrap();
            let mut opened = None;
            while let Ok(event) = sub.try_recv() {
                if let Event::ViewRequested {
                    request: ViewRequest::LibraryOpen { section },
                    ..
                } = event
                {
                    opened = section;
                }
            }
            assert_eq!(opened, Some(section), "{input}");
            assert_eq!(
                core.model().active_tab().map(|tab| tab.url.clone()),
                url_before,
                "{input}"
            );
        }
    }

    #[test]
    fn about_extensions_opens_the_extensions_settings() {
        let input = "ABOUT:extensions".to_string();
        for command in [
            Command::AddressBarSubmit {
                input: input.clone(),
                new_tab: true,
            },
            Command::NavigationLoadUrl {
                tab_id: None,
                input: input.clone(),
            },
            Command::BackgroundTabNew {
                url: Some(input.clone()),
                open_ui: true,
            },
        ] {
            let core = StubBackend::new();
            let tab_count = core.model().tabs.len();
            let sub = core.subscribe();
            core.invoke(command.clone()).unwrap();
            let opened = std::iter::from_fn(|| sub.try_recv().ok()).any(|event| {
                matches!(
                    event,
                    Event::ViewRequested {
                        request: ViewRequest::SettingsOpen {
                            group: Some(crate::settings::SettingsGroupId::Extensions)
                        },
                        ..
                    }
                )
            });
            assert!(opened, "{command:?}");
            assert_eq!(core.model().tabs.len(), tab_count, "{command:?}");
        }
    }

    #[test]
    fn search_settings_pick_the_engine_and_reset_suggestions() {
        let core = StubBackend::new();
        core.invoke(crate::settings::command_for_setting_change("search.default_engine", "DuckDuckGo").unwrap())
            .unwrap();
        assert_eq!(core.model().search_engine.name, "DuckDuckGo");
        assert!(crate::settings::command_for_setting_change("search.default_engine", "No Such Engine").is_none());
        assert_eq!(
            crate::settings::setting_choice_value(&core.model(), "search.default_engine").as_deref(),
            Some("DuckDuckGo")
        );

        core.invoke(Command::SettingsSet {
            key: "search.suggestions_enabled".to_string(),
            value: "false".to_string(),
        })
        .unwrap();
        assert!(!core.model().settings.search_suggestions_enabled);
        core.invoke(Command::SettingsResetGroup {
            group: crate::settings::SettingsGroupId::Search,
        })
        .unwrap();
        assert!(core.model().settings.search_suggestions_enabled);
        assert!(!core.model().settings.search_suggestions_in_private);
    }

    #[test]
    fn address_bar_keywords_search_their_engine() {
        let core = StubBackend::new();
        core.invoke(Command::AddressBarSubmit {
            input: "@duckduckgo rust lang".to_string(),
            new_tab: false,
        })
        .unwrap();
        let url = core.model().active_tab().map(|tab| tab.url.clone()).unwrap_or_default();
        assert!(url.starts_with("https://duckduckgo.com/?q=rust"), "{url}");

        core.invoke(Command::SearchEngineAdd {
            name: "Docs".to_string(),
            search_url: "https://docs.test/?q=%s".to_string(),
            keyword: "d".to_string(),
        })
        .unwrap();
        core.invoke(Command::AddressBarSubmit {
            input: "d tokio".to_string(),
            new_tab: false,
        })
        .unwrap();
        let url = core.model().active_tab().map(|tab| tab.url.clone()).unwrap_or_default();
        assert_eq!(url, "https://docs.test/?q=tokio");
    }

    #[test]
    fn tab_close_unloads_essential_and_pinned_tabs_and_reloads_on_reopen() {
        let core = StubBackend::new();
        let essential_id = core.model().essentials[0].tab_id;
        let pinned_id = core.model().pinned_tabs[0].tab_id;
        let essential_url = "https://zendia.local/essential-current".to_string();
        let pinned_url = "https://zendia.local/pinned-current".to_string();

        // Navigate both away from their initial URLs to ensure closing keeps them as-is.
        core.invoke(Command::NavigationLoadUrl {
            tab_id: Some(essential_id),
            input: essential_url.clone(),
        })
        .unwrap();
        core.invoke(Command::NavigationLoadUrl {
            tab_id: Some(pinned_id),
            input: pinned_url.clone(),
        })
        .unwrap();

        // Activate the Essential tab and close it via Ctrl+W / <leader>bd (`tab.close`, `force: false`).
        core.invoke(Command::TabActivate { tab_id: essential_id }).unwrap();
        core.invoke(Command::TabClose {
            tab_id: None,
            force: false,
        })
        .unwrap();

        let model = core.model();
        assert!(
            model.essentials.iter().any(|e| e.tab_id == essential_id),
            "closing an Essential tab must not remove it from essentials"
        );
        assert_eq!(
            model.tab(essential_id).map(|t| t.url.as_str()),
            Some(essential_url.as_str()),
            "closing an Essential tab must keep its current page URL as-is"
        );
        assert!(model.is_tab_unloaded(essential_id));
        assert_ne!(model.active_tab, Some(essential_id));

        // Closing an already-unloaded Essential tab explicitly must still keep it intact.
        core.invoke(Command::TabClose {
            tab_id: Some(essential_id),
            force: false,
        })
        .unwrap();
        assert!(core.model().essentials.iter().any(|e| e.tab_id == essential_id));
        assert!(core.model().tab(essential_id).is_some());

        // Reopening the Essential tab reloads/restores it with the exact URL preserved.
        core.invoke(Command::TabActivate { tab_id: essential_id }).unwrap();
        assert!(!core.model().is_tab_unloaded(essential_id));
        assert_eq!(core.model().active_tab, Some(essential_id));
        assert_eq!(
            core.model().tab(essential_id).map(|t| t.url.as_str()),
            Some(essential_url.as_str())
        );

        // Activate the Pinned tab and close it via Ctrl+W / <leader>bd (`tab.close`, `force: false`).
        core.invoke(Command::TabActivate { tab_id: pinned_id }).unwrap();
        core.invoke(Command::TabClose {
            tab_id: None,
            force: false,
        })
        .unwrap();

        let model = core.model();
        assert!(
            model.pinned_tabs.iter().any(|p| p.tab_id == pinned_id),
            "closing a Pinned tab must not remove it from pinned tabs"
        );
        assert_eq!(
            model.tab(pinned_id).map(|t| t.url.as_str()),
            Some(pinned_url.as_str()),
            "closing a Pinned tab must keep its current page URL as-is"
        );
        assert!(model.is_tab_unloaded(pinned_id));
        assert_ne!(model.active_tab, Some(pinned_id));

        // Reopening the Pinned tab reloads/restores it with the exact URL preserved.
        core.invoke(Command::TabActivate { tab_id: pinned_id }).unwrap();
        assert!(!core.model().is_tab_unloaded(pinned_id));
        assert_eq!(core.model().active_tab, Some(pinned_id));
        assert_eq!(
            core.model().tab(pinned_id).map(|t| t.url.as_str()),
            Some(pinned_url.as_str())
        );
    }

    #[test]
    fn tab_close_on_last_loaded_essential_clears_active_tab_and_reloads_via_source() {
        let core = Arc::new(StubBackend::new_for_external_tabs());
        let source = Arc::new(RecordingTabSource::new(Arc::clone(&core)));
        core.attach_tab_source(Arc::clone(&source) as Arc<dyn TabSource>);

        core.invoke(Command::TabNew {
            url: Some("https://mail.example.org/inbox".to_string()),
            after: None,
            activate: true,
        })
        .unwrap();
        let tab_id = core.model().active_tab.unwrap();
        core.invoke(Command::TabAddToEssentials { tab_id: Some(tab_id) })
            .unwrap();

        // Closing the only loaded tab (an Essential) unloads it and clears active_tab instead of removing it.
        core.invoke(Command::TabClose {
            tab_id: None,
            force: false,
        })
        .unwrap();
        assert!(core.model().essentials.iter().any(|e| e.tab_id == tab_id));
        assert!(core.model().is_tab_unloaded(tab_id));
        assert_eq!(core.model().active_tab, None);
        assert_eq!(core.model().tab(tab_id).and_then(|t| t.view_id), None);
        assert!(source.calls().iter().any(|c| c == &format!("unload_tab:{}", tab_id.0)));
        assert!(!source.calls().iter().any(|c| c.starts_with("close_tab:")));

        // Reopening it activates and reloads it via the TabSource.
        core.invoke(Command::TabActivate { tab_id }).unwrap();
        assert!(!core.model().is_tab_unloaded(tab_id));
        assert_eq!(core.model().active_tab, Some(tab_id));
        assert_eq!(
            core.model().tab(tab_id).map(|t| t.url.as_str()),
            Some("https://mail.example.org/inbox")
        );
        assert!(
            source
                .calls()
                .iter()
                .any(|c| c == &format!("activate_tab:{}", tab_id.0))
        );
    }

    fn open_tab(core: &StubBackend, url: &str) -> TabId {
        core.invoke(Command::TabNew {
            url: Some(url.to_string()),
            after: None,
            activate: true,
        })
        .unwrap();
        core.model().active_tab.unwrap()
    }

    fn close_active_tab(core: &StubBackend) {
        core.invoke(Command::TabClose {
            tab_id: None,
            force: false,
        })
        .unwrap();
    }

    #[test]
    fn closing_a_tab_shows_only_a_loaded_list_tab_or_the_empty_tab() {
        let core = StubBackend::new_for_external_tabs();
        let essential = open_tab(&core, "https://essential.example/");
        core.invoke(Command::TabAddToEssentials {
            tab_id: Some(essential),
        })
        .unwrap();
        let unloaded = open_tab(&core, "https://unloaded.example/");
        let older = open_tab(&core, "https://older.example/");
        let newer = open_tab(&core, "https://newer.example/");
        let current = open_tab(&core, "https://current.example/");
        core.invoke(Command::TabUnload { tab_id: Some(unloaded) }).unwrap();

        // The tab used last wins over the first in the list.
        core.invoke(Command::TabActivate { tab_id: newer }).unwrap();
        core.invoke(Command::TabActivate { tab_id: current }).unwrap();
        close_active_tab(&core);
        assert_eq!(core.model().active_tab, Some(newer));
        close_active_tab(&core);
        assert_eq!(core.model().active_tab, Some(older));

        // Neither the loaded Essential nor the unloaded tab takes over.
        close_active_tab(&core);
        assert_eq!(core.model().active_tab, None);
        assert!(!core.model().is_tab_unloaded(essential));
        assert!(core.model().is_tab_unloaded(unloaded));

        // Closing again on the empty tab keeps the window, as the list still holds a tab.
        let windows = core.model().windows.len();
        close_active_tab(&core);
        assert_eq!(core.model().windows.len(), windows);
        assert_eq!(core.model().active_tab, None);
        assert!(core.model().tab(unloaded).is_some());
    }

    #[test]
    fn ctrl_tab_returns_to_the_last_used_tab_unless_turned_off() {
        let core = StubBackend::new_for_external_tabs();
        let first = open_tab(&core, "https://first.example/");
        let second = open_tab(&core, "https://second.example/");
        let third = open_tab(&core, "https://third.example/");
        core.invoke(Command::TabActivate { tab_id: first }).unwrap();

        core.invoke(Command::TabSwitchRecent).unwrap();
        assert_eq!(core.model().active_tab, Some(third));
        core.invoke(Command::TabSwitchRecent).unwrap();
        assert_eq!(core.model().active_tab, Some(first));

        // An unloaded tab is not loaded again just to go back to it.
        core.invoke(Command::TabUnload { tab_id: Some(third) }).unwrap();
        core.invoke(Command::TabSwitchRecent).unwrap();
        assert_eq!(core.model().active_tab, Some(second));

        core.invoke(Command::SettingsSet {
            key: "tabs.ctrl_tab_switches_recent".to_string(),
            value: "false".to_string(),
        })
        .unwrap();
        core.invoke(Command::TabActivate { tab_id: first }).unwrap();
        core.invoke(Command::TabSwitchRecent).unwrap();
        assert_eq!(core.model().active_tab, Some(second));
        core.invoke(Command::TabSwitchRecent).unwrap();
        assert_eq!(core.model().active_tab, Some(third));
    }

    #[test]
    fn startup_restore_opens_on_the_empty_tab_with_nothing_loaded() {
        let previous = StubBackend::new_for_external_tabs();
        open_tab(&previous, "https://one.example/");
        open_tab(&previous, "https://two.example/");
        let file = previous.session_file();

        let core = StubBackend::new_for_external_tabs();
        let restored = core.restore_session_at_startup(&file);

        let model = core.model();
        assert_eq!(model.tabs.len(), 2);
        assert_eq!(model.active_tab, None);
        assert!(model.windows.iter().all(|window| window.active_tab.is_none()));
        assert!(model.tabs.iter().all(|tab| model.is_tab_unloaded(tab.id)));
        assert_eq!(restored.primary_active_tab, None);
        assert!(restored.windows.iter().all(|(_, active)| active.is_none()));
    }

    /// The sample session with a renamed space, a split view of two open tabs, a second window with a tab of its own and
    /// a split view of two folder tabs, and a blank window.
    fn session_to_start_from() -> (StubBackend, crate::session_store::SessionFile) {
        let previous = StubBackend::new();
        for (kind, url) in [
            (crate::windows::WindowKind::Normal, "https://second-window.example/"),
            (crate::windows::WindowKind::Blank, "https://blank-window.example/"),
        ] {
            previous.open_window(kind, Some(url.to_string()), None).unwrap();
        }
        {
            let mut state = previous.state.lock().unwrap();
            let model = &mut state.model;
            model.spaces[0].name = "Renamed".to_string();
            // Some sample tabs show the same page.
            for tab in &mut model.tabs {
                tab.url = format!("{}#{}", tab.url, tab.id.0);
            }
            let (first, second, space) = (model.windows[0].id, model.windows[1].id, model.spaces[0].id);
            for (id, in_folder) in [(1, false), (2, true)] {
                let tab_ids: Vec<TabId> = model
                    .tabs
                    .iter()
                    .filter(|tab| tab.kind == TabKind::Normal && tab.space_id == Some(space))
                    .filter(|tab| tab.folder_id.is_some() == in_folder && model.is_tab_visible_in_window(tab, first))
                    .map(|tab| tab.id)
                    .take(2)
                    .collect();
                assert_eq!(tab_ids.len(), 2);
                for tab in model.tabs.iter_mut().filter(|tab| tab_ids.contains(&tab.id)) {
                    tab.split_group_id = Some(SplitGroupId(id));
                    if in_folder {
                        model.tab_windows.insert(tab.id, second);
                    }
                }
                model.split_groups.push(SplitGroup {
                    id: SplitGroupId(id),
                    space_id: space,
                    direction: SplitDirection::Vertical,
                    tab_ids,
                    ratios: vec![0.3, 0.7],
                    tree: None,
                    zoomed_tab: None,
                });
            }
            // The tab in front is an open one, and not the first.
            let front = model.split_groups[0].tab_ids[1];
            model.windows[0].active_tab = Some(front);
            model.windows[0].active_space = Some(space);
        }
        let file = previous.session_file();
        assert_eq!(file.windows.len(), 3);
        (previous, file)
    }

    /// The addresses in each split view, with their shares.
    fn splits(model: &BrowserModel) -> Vec<(Vec<String>, Vec<f32>)> {
        let mut splits: Vec<(Vec<String>, Vec<f32>)> = model
            .split_groups
            .iter()
            .map(|group| {
                let tabs = group.tab_ids.iter().map(|id| model.tab(*id).unwrap());
                let urls = tabs.map(|tab| {
                    assert_eq!(tab.split_group_id, Some(group.id));
                    tab.url.clone()
                });
                (urls.collect(), group.ratios.clone())
            })
            .collect();
        splits.sort_by(|a, b| a.0.cmp(&b.0));
        splits
    }

    fn restore_last_session(core: &StubBackend) {
        core.invoke(Command::from_name_and_args("session.restore", &[]).unwrap())
            .unwrap();
    }

    /// What is there at every start: the addresses of the essentials, of the pinned tabs, and of the tabs in each folder.
    fn lasting_tabs(model: &BrowserModel) -> Vec<(String, Vec<String>)> {
        let url = |id: TabId| model.tab(id).unwrap().url.clone();
        let essentials = model.essentials.iter().map(|item| url(item.tab_id)).collect();
        let pinned = model.pinned_tabs.iter().map(|item| url(item.tab_id)).collect();
        let mut tabs = vec![("Essentials".to_string(), essentials), ("Pinned".to_string(), pinned)];
        for folder in &model.folders {
            tabs.push((folder.name.clone(), folder.tab_ids.iter().copied().map(url).collect()));
        }
        tabs
    }

    fn open_tab_urls(model: &BrowserModel) -> Vec<String> {
        let mut urls: Vec<String> = model
            .tabs
            .iter()
            .filter(|tab| tab.kind == TabKind::Normal && tab.folder_id.is_none())
            .map(|tab| tab.url.clone())
            .collect();
        urls.sort();
        urls
    }

    #[test]
    fn a_start_without_the_last_session_keeps_all_but_the_open_tabs() {
        let (previous, file) = session_to_start_from();
        let before = previous.model();
        assert!(before.folders.iter().any(|folder| !folder.tab_ids.is_empty()));

        // Also the start after the next one, from what the first one saved.
        let mut saved = file;
        for _ in 0..2 {
            let core = StubBackend::new_for_external_tabs();
            core.restore_lasting_tabs_at_startup(&saved);
            let model = core.model();
            assert_eq!(lasting_tabs(&model), lasting_tabs(&before));
            assert_eq!(open_tab_urls(&model), Vec::<String>::new());
            let folder_split = splits(&before).into_iter().filter(|(urls, _)| {
                let tab = before.tabs.iter().find(|tab| tab.url == urls[0]).unwrap();
                tab.folder_id.is_some()
            });
            assert_eq!(splits(&model), folder_split.collect::<Vec<_>>());
            let shared_spaces = before
                .spaces
                .iter()
                .filter(|space| !before.space_owners.contains_key(&space.id));
            assert_eq!(
                model.spaces.iter().map(|space| &space.name).collect::<Vec<_>>(),
                shared_spaces.map(|space| &space.name).collect::<Vec<_>>()
            );
            assert_eq!(model.windows.len(), 1);
            assert_eq!(model.active_tab, None);
            assert!(model.tabs.iter().all(|tab| model.is_tab_unloaded(tab.id)));
            saved = core.session_file();
        }
    }

    #[test]
    fn restoring_the_last_session_adds_its_open_tabs_to_what_is_there() {
        let (previous, file) = session_to_start_from();
        let before = previous.model();
        let core = StubBackend::new_for_external_tabs();
        core.set_last_session(Some(crate::session::snapshot_from_model(&before)));
        core.restore_lasting_tabs_at_startup(&file);
        // The same session in the older file, which would bring everything a second time.
        assert!(core.state.lock().unwrap().last_session.is_none());
        let own = open_tab(&core, "https://since-startup.example/");
        let pinned = open_tab(&core, "https://pinned-since-startup.example/");
        core.invoke(Command::TabPin { tab_id: Some(pinned) }).unwrap();
        let started = core.model();
        let events = core.subscribe();

        restore_last_session(&core);
        let model = core.model();
        assert_eq!(lasting_tabs(&model), lasting_tabs(&started));
        let mut expected = open_tab_urls(&before);
        expected.push(model.tab(own).unwrap().url.clone());
        expected.sort();
        assert_eq!(open_tab_urls(&model), expected);

        // Each is in the space and the window it was in.
        assert_eq!(
            model
                .spaces
                .iter()
                .map(|space| space.id)
                .take(started.spaces.len())
                .collect::<Vec<_>>(),
            started.spaces.iter().map(|space| space.id).collect::<Vec<_>>()
        );
        assert_eq!(model.windows.len(), 3);
        for (window, saved) in model.windows.iter().zip(&before.windows) {
            assert_eq!(window.kind, saved.kind);
            assert_eq!(
                window.active_tab.and_then(|id| model.tab(id)).map(|tab| &tab.url),
                saved.active_tab.and_then(|id| before.tab(id)).map(|tab| &tab.url)
            );
        }
        // What saves the session and tells extensions.
        assert!(
            std::iter::from_fn(|| events.try_recv().ok())
                .any(|event| matches!(event, Event::TabUnloadedChanged { .. }))
        );
        let place = |model: &BrowserModel, url: &str| {
            let tab = model.tabs.iter().find(|tab| tab.url == url).unwrap();
            let space = model.space(tab.space_id.unwrap()).unwrap().name.clone();
            let window = model
                .windows
                .iter()
                .position(|window| model.is_tab_visible_in_window(tab, window.id));
            (space, window)
        };
        for url in open_tab_urls(&before) {
            assert_eq!(place(&model, &url), place(&before, &url), "{url}");
        }
        let ids: std::collections::BTreeSet<TabId> = model.tabs.iter().map(|tab| tab.id).collect();
        assert_eq!(ids.len(), model.tabs.len());
        assert_eq!(splits(&model), splits(&before));

        // Once is enough.
        restore_last_session(&core);
        assert_eq!(core.model().tabs.len(), model.tabs.len());
    }

    #[test]
    fn restored_tabs_of_a_space_deleted_since_go_to_the_one_in_front() {
        let (previous, file) = session_to_start_from();
        let core = StubBackend::new_for_external_tabs();
        core.restore_lasting_tabs_at_startup(&file);
        let (front, gone) = (core.model().spaces[0].id, core.model().spaces[1].id);
        core.invoke(Command::SpaceDelete { space_id: gone }).unwrap();
        core.invoke(Command::SpaceCreate {
            name: Some("Another".to_string()),
            icon: None,
        })
        .unwrap();
        // It has the id of the deleted one.
        assert!(core.model().space(gone).is_some_and(|space| space.name == "Another"));
        core.invoke(Command::SpaceSwitch { space_id: front }).unwrap();

        restore_last_session(&core);
        let model = core.model();
        assert_eq!(open_tab_urls(&model), open_tab_urls(&previous.model()));
        assert!(model.tabs.iter().all(|tab| tab.space_id != Some(gone)));
    }

    #[test]
    fn a_private_window_does_not_get_the_restored_tabs() {
        let (previous, file) = session_to_start_from();
        let core = StubBackend::new_for_external_tabs();
        core.restore_lasting_tabs_at_startup(&file);
        let private = core
            .open_window(crate::windows::WindowKind::Private, None, None)
            .unwrap();
        let own = core.model().tab_windows.values().filter(|id| **id == private).count();
        core.invoke_in(private, Command::from_name_and_args("session.restore", &[]).unwrap())
            .unwrap();
        let model = core.model();
        for url in open_tab_urls(&previous.model()) {
            assert!(model.tabs.iter().any(|tab| tab.url == url), "{url}");
        }
        assert_eq!(model.tab_windows.values().filter(|id| **id == private).count(), own);
    }

    #[test]
    fn restoring_a_session_without_open_tabs_changes_nothing() {
        let (_, file) = session_to_start_from();
        let core = StubBackend::new_for_external_tabs();
        core.restore_lasting_tabs_at_startup(&crate::session_store::lasting_part(&file));
        let before = core.model();
        restore_last_session(&core);
        assert_eq!(core.model().tabs, before.tabs);
        assert_eq!(core.model().windows, before.windows);
    }

    #[test]
    fn a_session_restored_at_startup_is_not_restored_again() {
        let (previous, file) = session_to_start_from();
        let core = StubBackend::new_for_external_tabs();
        core.set_last_session(Some(crate::session::snapshot_from_model(&previous.model())));
        core.restore_session_at_startup(&file);
        let before = core.model();
        restore_last_session(&core);
        assert_eq!(core.model().tabs, before.tabs);
    }

    #[test]
    fn feed_tab_updated_deduplicates_unchanged_view_state_updates() {
        let core = StubBackend::new_for_external_tabs();
        core.invoke(Command::TabNew {
            url: Some("https://www.youtube.com/watch?v=test".to_string()),
            after: None,
            activate: true,
        })
        .unwrap();
        let tab_id = core.model().active_tab.unwrap();
        let sub = core.subscribe();

        let update = TabUpdate {
            title: Some("Test Video - YouTube".to_string()),
            url: Some("https://www.youtube.com/watch?v=test".to_string()),
            is_loading: Some(false),
            can_navigate_back: Some(true),
            can_navigate_forward: Some(false),
            ..TabUpdate::default()
        };

        // First update modifies title and can_navigate_back, publishing one Event::TabUpdated.
        core.feed_tab_updated(tab_id, update.clone());
        let mut tab_updated_count = 0;
        while let Ok(ev) = sub.try_recv() {
            if matches!(ev, Event::TabUpdated { ref tab } if tab.id == tab_id) {
                tab_updated_count += 1;
            }
        }
        assert_eq!(tab_updated_count, 1);

        // Identical ViewStateChanged IPC updates (e.g. triggered on every click/keypress by
        // WebContent's update_input_method_state) must not republish Event::TabUpdated.
        core.feed_tab_updated(tab_id, update.clone());
        core.feed_tab_updated(tab_id, update);
        while let Ok(ev) = sub.try_recv() {
            if matches!(ev, Event::TabUpdated { ref tab } if tab.id == tab_id) {
                panic!("redundant Event::TabUpdated published for unchanged tab fields");
            }
        }
    }
}

/// A path as Linux writes it, for tests whose folders are made up: Windows joins paths with its own separator.
#[cfg(test)]
fn with_slashes(path: &str) -> String {
    path.replace('\\', "/")
}
