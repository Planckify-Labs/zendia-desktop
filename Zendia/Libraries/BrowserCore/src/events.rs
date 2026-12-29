/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Event bus for notifying views and services when browser state changes.

use crate::address_bar::{SearchEngine, SearchSuggestionsState};
use crate::agent::{AgentInstruction, AgentSelection, SidePanelPrefs, WorkSummary};
use crate::contributions::{Contributions, SidePanelId};
use crate::crash_reports::{CrashReportSummary, TabCrashOverlay, WebCompatReportDraft};
use crate::default_browser::DefaultBrowserState;
use crate::devtools::{CompositorLayersSnapshot, DevToolsState, ProcessSnapshot, TabPerformanceStats};
use crate::focus::FocusState;
use crate::ime::ImeCompositionState;
use crate::import::{ImportDialogState, ImportSummary};
use crate::input_state::{StatuslineAnnouncement, StatuslineSettings};
use crate::library::LibrarySection;
use crate::library_media::LibraryMediaItem;
use crate::model::{
    Agent, AgentId, Bookmark, ChatSite, ChatSiteId, Conversation, ConversationId, Download, DownloadId, Essential,
    Folder, FolderId, HistoryEntry, InputMode, LayoutSettings, LibraryMediaId, MediaSession, ModelInfo, NotificationId,
    PinnedTab, ServiceState, SidebarNotification, Space, SpaceId, SplitGroup, SplitGroupId, Tab, TabId, ThemeSettings,
    WhichKeyState, WindowId,
};
use crate::modules::{ExtensionCommand, ExtensionId, ExtensionInfo, ExtensionInstall, ExtensionPrompt};
use crate::onboarding::OnboardingState;
use crate::picker::{PickerRequest, PickerRequestId};
use crate::region::RegionCapture;
use crate::settings::{BrowserSettings, SettingsGroupId};
use crate::share::{SharePayload, ShareSettings};
use crate::site_info::{SiteInfo, TabContentBlocking};
use crate::space_appearance::SpaceAppearance;
use crate::space_routing::{SpaceRouteId, SpaceRoutingSettings};
use crate::spellcheck::SpellCheckState;
use crate::split::{Glance, GlanceTransition};
use crate::toasts::{Toast, ToastId};
use crate::translation::{TabTranslationState, TranslationState};
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Mutex;

/// Events published by the browser core to every active subscriber.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    TabOpened {
        tab: Tab,
        index: usize,
    },
    TabUpdated {
        tab: Tab,
    },
    TabClosed {
        tab_id: TabId,
    },
    TabActivated {
        tab_id: Option<TabId>,
    },
    SpaceSwitched {
        space_id: SpaceId,
    },
    SpacesUpdated {
        spaces: Vec<Space>,
    },
    SpaceAppearanceChanged {
        space_id: SpaceId,
        appearance: SpaceAppearance,
    },
    ShareSettingsChanged {
        settings: ShareSettings,
    },
    SpaceRoutingChanged {
        settings: SpaceRoutingSettings,
    },
    TabsReordered {
        tabs: Vec<Tab>,
        essentials: Vec<Essential>,
        pinned_tabs: Vec<PinnedTab>,
        folders: Vec<Folder>,
    },
    EssentialsChanged {
        essentials: Vec<Essential>,
    },
    PinnedTabsChanged {
        pinned_tabs: Vec<PinnedTab>,
    },
    TabPinnedUrlsChanged {
        pinned_urls: std::collections::BTreeMap<TabId, String>,
    },
    TabUnloadedChanged {
        unloaded_tabs: std::collections::BTreeSet<TabId>,
        /// The unloaded tabs the user unloaded (see `BrowserModel::discarded_tabs`).
        discarded_tabs: std::collections::BTreeSet<TabId>,
    },
    PinnedCollapsedChanged {
        collapsed_pinned_spaces: std::collections::BTreeSet<SpaceId>,
    },
    FolderCreated {
        folder: Folder,
    },
    FolderUpdated {
        folder: Folder,
    },
    FolderDeleted {
        folder_id: FolderId,
    },
    FolderHierarchyChanged {
        folders: Vec<Folder>,
        folder_parents: std::collections::BTreeMap<FolderId, FolderId>,
    },
    SidebarNotificationAdded {
        notification: SidebarNotification,
    },
    SidebarNotificationDismissed {
        notification_id: NotificationId,
    },
    EssentialsPromoChanged {
        visible: bool,
    },
    SplitGroupUpdated {
        group: SplitGroup,
    },
    SplitGroupRemoved {
        group_id: SplitGroupId,
    },
    /// The Glances changed: `glance` is the one shown over the active tab, `glances` every open one (the hidden ones
    /// belong to other tabs), and `transition` says why.
    GlanceChanged {
        glance: Option<Glance>,
        glances: Vec<Glance>,
        transition: GlanceTransition,
        /// The core's count of these changes, the number `glance_transition` holds in every copy of the model.
        seq: u64,
    },
    ToastShown {
        toast: Toast,
    },
    ToastDismissed {
        toast_id: ToastId,
    },
    MediaSessionsChanged {
        sessions: Vec<MediaSession>,
    },
    /// A download began; views play the download animation.
    DownloadStarted {
        download: Download,
    },
    /// A download's progress or lifecycle state changed.
    DownloadUpdated {
        download: Download,
    },
    /// A download entry was removed from the list.
    DownloadRemoved {
        download_id: DownloadId,
    },
    /// All completed, failed, and cancelled downloads were cleared from the list.
    DownloadsClearedFinished,
    /// Settings -> Downloads preferences changed (network, capture, site rules, site logins).
    DownloadPrefsChanged {
        prefs: crate::download_prefs::DownloadPrefs,
    },
    /// DownloadServer reported adapters, learned host limits or a network test result.
    DownloadNetworkStatusChanged {
        status: crate::download_prefs::DownloadNetworkStatus,
    },
    /// The torrent add dialog opened, loaded its metadata, failed, or closed (`None`).
    TorrentAddChanged {
        state: Option<crate::downloads::torrents::TorrentAddState>,
    },
    /// Live peers, trackers and pieces of the torrent whose details are open (`None` when closed).
    TorrentDetailsChanged {
        details: Option<crate::downloads::torrents::TorrentDetailsView>,
    },
    /// The torrent session started, stopped, or reported its port and blocklist size.
    TorrentSessionChanged {
        session: crate::downloads::torrents::TorrentSessionView,
    },
    /// The add download dialog opened, probed, or closed (`None`).
    DownloadAddChanged {
        state: Option<crate::downloads::add::AddDialogState>,
    },
    /// The link grabber changed.
    GrabberChanged {
        grabber: crate::downloads::grabber::GrabberState,
    },
    /// The aria2 RPC started (its port and secret) or stopped.
    Aria2Changed {
        state: Option<(u16, String)>,
    },
    /// The add-account sheet changed.
    DebridSignInChanged {
        state: Option<crate::downloads::debrid::SignInState>,
    },
    /// The button's look-up or its feedback changed.
    MediaLookupChanged {
        lookup: Option<crate::downloads::video::ButtonLookup>,
        feedback: Option<String>,
    },
    /// The pointer moved onto a video, or off it (`None`).
    MediaHoverChanged {
        hover: Option<crate::downloads::video::MediaHover>,
    },
    /// The video panel opened, changed or closed.
    VideoPanelChanged {
        panel: Option<Box<crate::downloads::video::VideoPanel>>,
    },
    /// The helper programs' state changed.
    HelpersChanged {
        helpers: crate::downloads::video::HelpersView,
    },
    /// Queues, schedules, quota usage or retries changed.
    DownloadQueuesChanged {
        queues: crate::downloads::queues::QueueState,
    },
    /// Held notifications, a counting-down power action, full screen, or a clipboard offer changed.
    DownloadAttentionChanged {
        held: Vec<crate::downloads::add::HeldNotification>,
        pending_power: Option<crate::downloads::add::PendingPowerAction>,
        fullscreen: bool,
        clipboard_offer: Option<String>,
    },
    /// RSS feeds, items, rules or history changed.
    RssChanged {
        rss: crate::downloads::rss::RssState,
    },
    /// The library's Media opt-in flag, scanned items, or scanned folders changed.
    LibraryMediaChanged {
        enabled: bool,
        items: Vec<LibraryMediaItem>,
        folders: Vec<String>,
    },
    /// The Media section wants `folders` looked through. Done off this thread by whoever hosts the core, which answers
    /// with `StubBackend::feed_library_media`.
    LibraryMediaScanRequested {
        folders: Vec<std::path::PathBuf>,
    },
    /// These files were copied, as a file manager copies them.
    ClipboardFilesCopyRequested {
        paths: Vec<std::path::PathBuf>,
    },
    /// Profile settings for a side panel changed (layout, side, width, or fallback).
    PanelPrefsChanged {
        panel_id: SidePanelId,
        prefs: SidePanelPrefs,
    },
    /// Default agent or per-agent model/effort/context selection changed.
    AgentSettingsChanged {
        default_agent_id: Option<AgentId>,
        selections: BTreeMap<AgentId, AgentSelection>,
    },
    /// Detected agent CLI catalog, per-agent models, versions, and selections updated from `AgentServer`.
    AgentsCatalogChanged {
        agents: Vec<Agent>,
        models_by_agent: BTreeMap<AgentId, Vec<ModelInfo>>,
        agent_versions: BTreeMap<AgentId, String>,
        agent_install_cmds: BTreeMap<AgentId, String>,
        default_agent_id: Option<AgentId>,
        selections: BTreeMap<AgentId, AgentSelection>,
    },
    /// The saved logins or the never-save list changed, or a primary password was set, given or removed.
    LoginsChanged {
        logins: Vec<crate::passwords::Login>,
        never_save: std::collections::BTreeSet<String>,
        has_primary_password: bool,
        locked: bool,
        /// Logins of sites that leaked passwords since they last changed: GUID → the breach's name.
        breached: BTreeMap<String, String>,
    },
    /// The saved addresses or cards changed.
    AutofillChanged {
        addresses: Vec<crate::autofill::Address>,
        cards: Vec<crate::autofill::CreditCard>,
    },
    /// A tab's save address or card prompt appeared, changed or went away.
    AutofillPromptChanged {
        tab_id: TabId,
        prompt: Option<crate::autofill::AutofillPrompt>,
    },
    /// The print dialog opened, changed or closed (`None`).
    PrintDialogChanged {
        dialog: Option<crate::print::PrintDialog>,
    },
    /// Customize Toolbar opened or closed.
    ToolbarCustomizerChanged {
        open: bool,
    },
    /// Sites were added or removed as handlers of link schemes, or the user chose another for a scheme.
    ProtocolHandlersChanged {
        handlers: crate::protocol_handlers::ProtocolHandlers,
    },
    /// A tab's share sheet (`navigator.share`) appeared, changed or went away (`None`).
    WebSharePromptChanged {
        tab_id: TabId,
        prompt: Option<crate::web_share::WebSharePrompt>,
    },
    /// A tab's HTTP login prompt appeared or went away (`None`).
    HttpAuthPromptChanged {
        tab_id: TabId,
        prompt: Option<crate::http_auth::HttpAuthPrompt>,
    },
    /// The engine listed the passkeys it keeps (Settings asked, or one was removed).
    StoredPasskeysChanged {
        passkeys: crate::passkeys::StoredPasskeys,
    },
    /// A tab's passkey prompt appeared, took its next step, folded or went away (`None`).
    PasskeyPromptChanged {
        tab_id: TabId,
        prompt: Option<crate::passkeys::PasskeyPrompt>,
    },
    /// A tab's password prompt appeared, changed (folded, edited) or went away (`None`).
    PasswordPromptChanged {
        tab_id: TabId,
        prompt: Option<crate::passwords::PasswordPrompt>,
    },
    /// The list under a login field opened, moved its selection, or closed.
    LoginDropdownChanged {
        dropdown: Option<crate::passwords::LoginDropdown>,
    },
    /// The focused or right-clicked login field for a tab changed (`None` when cleared).
    FocusedLoginFieldChanged {
        tab_id: TabId,
        field: Option<crate::passwords::FocusedLoginField>,
    },
    /// A tab's page dialog opened, changed (a prompt's text, a picker's value) or closed (`None`).
    PageDialogChanged {
        tab_id: TabId,
        dialog: Option<crate::page_dialog::PageDialog>,
    },
    /// A tab's page load moved on: started, the site answered, or it ended (`page_load.rs`).
    PageLoadChanged {
        tab_id: TabId,
        load: crate::page_load::PageLoad,
    },
    /// Set of tabs currently driven by an active AI agent changed.
    AgentDrivingTabsChanged {
        driving_tabs: BTreeMap<TabId, AgentId>,
    },
    /// Auxiliary metadata for a conversation changed (touched tabs, restored unsent prompt, log path, work progress, timestamp).
    ConversationMetaChanged {
        conversation_id: ConversationId,
        tabs: Vec<TabId>,
        unsent: Option<String>,
        log_path: Option<String>,
        work: Option<WorkSummary>,
        updated_at_ms: Option<u64>,
    },
    /// Saved agent instruction guidelines changed.
    AgentInstructionsChanged {
        instructions: Vec<AgentInstruction>,
    },
    /// Active conversation selection per tab changed.
    ActiveConversationChanged {
        tab_id: TabId,
        conversation_id: Option<ConversationId>,
    },
    /// A conversation was removed or reset.
    ConversationRemoved {
        conversation_id: ConversationId,
    },
    /// Published whenever the cross-window agents roster changes (status, confirmation, or dismissal).
    AgentRosterChanged,
    /// Published when the web chat site list, active site, pending prompt, or dictation state changes.
    WebChatChanged {
        sites: Vec<ChatSite>,
        active_site_id: Option<ChatSiteId>,
        pending_prompt: Option<(ChatSiteId, String)>,
        dictating: bool,
    },
    /// Published when any Web Chat site's replying or unseen-reply status changes.
    WebChatStatusChanged {
        status: BTreeMap<ChatSiteId, crate::webchat::WebChatSiteStatus>,
    },
    /// Published when the remembered editable-field put-back target changes.
    WebChatPutBackChanged {
        target: Option<crate::webchat::WebChatPutBackTarget>,
    },
    /// Published when the ordered list of recent Web Chat Ask languages changes.
    WebChatLanguagesChanged {
        languages: Vec<String>,
    },
    /// Published when the Web Chat account roster, active account, or `same_as_browser` mode changes.
    WebChatAccountsChanged {
        accounts: Vec<crate::webchat::WebChatAccount>,
        active_account_id: String,
        same_as_browser: bool,
    },
    SearchEngineChanged {
        engine: SearchEngine,
    },
    BookmarksChanged {
        bookmarks: Vec<Bookmark>,
    },
    HistoryChanged {
        history: Vec<HistoryEntry>,
    },
    ClosedTabsChanged {
        closed_tabs: Vec<HistoryEntry>,
    },
    SiteInfoUpdated {
        info: SiteInfo,
    },
    BookmarkFoldersChanged {
        folders: Vec<crate::model::BookmarkFolder>,
    },
    SiteDataCleared {
        origin: String,
    },
    /// The order of the site panel's extension tiles changed (Move Up / Move Down).
    ExtensionOrderChanged {
        order: Vec<crate::modules::ExtensionId>,
    },
    /// The hosts whose pages the content blocker leaves alone (Tracking Protection turned off for the site).
    ContentBlockerExceptionsChanged {
        hosts: Vec<String>,
    },
    /// Whether the tab's page can be shown in reader view, and whether it is.
    TabReaderStateChanged {
        tab_id: TabId,
        available: bool,
        active: bool,
    },
    /// Active Reader View session for `tab_id` updated or closed (`None`).
    TabReaderSessionChanged {
        tab_id: TabId,
        session: Option<crate::reader::ReaderTabSession>,
    },
    /// Available system text-to-speech voices for Reader View Read Aloud changed.
    ReaderVoicesChanged {
        voices: Vec<crate::tts::TtsVoice>,
    },
    /// Whether the tab is capturing from the microphone (the site panel lists it as in use).
    TabMicrophoneInUseChanged {
        tab_id: TabId,
        in_use: bool,
    },
    ModeChanged {
        mode: InputMode,
    },
    PendingKeysChanged {
        keys: Vec<String>,
    },
    PendingCountChanged {
        count: Option<u32>,
    },
    WhichKeyChanged {
        state: Option<WhichKeyState>,
    },
    StatuslineSettingsChanged {
        settings: StatuslineSettings,
    },
    StatuslineAnnouncementChanged {
        announcement: Option<StatuslineAnnouncement>,
    },
    FocusChanged {
        focus: FocusState,
    },
    ConversationUpdated {
        conversation: Conversation,
    },
    ServiceStateChanged {
        state: ServiceState,
    },
    ContributionsChanged {
        contributions: Contributions,
    },
    SettingsChanged {
        theme: ThemeSettings,
    },
    BrowserSettingsChanged {
        settings: BrowserSettings,
    },
    ExtensionsChanged {
        extensions: Vec<ExtensionInfo>,
    },
    ExtensionCommandsChanged {
        commands: Vec<ExtensionCommand>,
    },
    ExtensionPromptChanged {
        prompt: Option<ExtensionPrompt>,
    },
    ExtensionInstallChanged {
        install: Option<ExtensionInstall>,
    },
    LayoutSettingsChanged {
        layout: LayoutSettings,
    },
    VimModeChanged {
        enabled: bool,
    },
    /// First-run onboarding state or staged choices changed.
    OnboardingChanged {
        state: OnboardingState,
    },
    /// Built-in uBlock Origin ad shield was enabled or disabled.
    ShieldChanged {
        enabled: bool,
    },
    /// A browser data import was requested (stub-logged until migrators land).
    ImportStarted {
        source_key: String,
        profile_id: Option<String>,
    },
    ZoomChanged {
        zoom_level: f32,
    },
    TabZoomChanged {
        tab_id: TabId,
        zoom_level: f32,
    },
    VimPageStateChanged {
        keyed_page: Option<TabId>,
        page_editing: bool,
        page_canvas_focused: bool,
        explicit_insert: bool,
        mode_transition_pending: bool,
    },
    PageMoved {
        tab_id: TabId,
        scrolled: bool,
    },
    AboutUpdateStatusChanged {
        status: crate::menus::AboutUpdateStatus,
    },
    /// Application updater state (available version, prompt banner, OS-managed flag, last check time) changed.
    UpdaterStateChanged {
        state: crate::updater::UpdaterState,
    },
    /// The user or schedule asked to check the configured update feed.
    UpdateCheckRequested,
    /// The user or auto-install asked to download and stage the available update.
    UpdateDownloadRequested,
    /// The user asked to apply the staged update and restart the browser.
    UpdateRestartRequested,
    /// Widevine CDM state (version, installation status, activation, auto-update) changed.
    DrmStateChanged {
        widevine: crate::drm::WidevineState,
    },
    /// Tab-level DRM notification bar changed (`None` when dismissed or cleared).
    DrmBarChanged {
        tab_id: TabId,
        bar: Option<crate::drm::DrmBarKind>,
    },
    /// The user asked to check for Widevine CDM updates.
    DrmCheckUpdatesRequested,
    /// The user clicked "Enable DRM" on a tab's Enable DRM bar.
    DrmEnableFromBarRequested {
        tab_id: TabId,
    },
    /// The profiles, or whether their panel is open, changed.
    ProfileManagerChanged {
        state: crate::profiles::ProfileManagerState,
    },
    /// The browser that has a profile must close, so the profile can be deleted (`StubBackend::finish_profile_delete`).
    ProfileCloseRequested {
        profile_id: String,
        zendia_dir: std::path::PathBuf,
        delete_files: bool,
    },
    /// Something is to be copied from another profile, which takes a moment (`StubBackend::run_profile_copy`).
    ProfileCopyRequested {
        item: crate::profiles::copy::ProfileItem,
    },
    QuitRequested,
    ClipboardCopyRequested {
        text: String,
    },
    /// Published when a user or caller chooses an item in an open picker.
    PickerChosen {
        request_id: PickerRequestId,
        item_id: String,
    },
    /// Published when a page region (or the whole page) is captured for an agent or caller.
    RegionCaptured {
        capture: RegionCapture,
    },
    /// Active native page-DOM hint overlay session changed (`None` when closed).
    PageHintsChanged {
        hints: Option<crate::page_actions::PageHintSession>,
    },
    /// Visual-mode caret rectangle reported by the Automation World changed.
    VisualCaretChanged {
        caret: Option<zendia_automation::ViewportRect>,
    },
    /// Focused scroll region reported by the Automation World changed (`zs`, `zz`, `zl`, `[z`, `]z`).
    ScrollFocusChanged {
        focus: Option<crate::model::PageScrollFocus>,
    },
    /// Find in page searched, moved or counted its matches.
    PageFindChanged {
        find: crate::model::PageFind,
    },
    /// A yank or a put took part of a page, which the UI flashes for a moment.
    PageFlashed {
        flash: crate::model::PageFlash,
    },
    /// Opens a split pane's top chip for `1.2 s` after a keyboard split mutation outside Window mode (`WIN-11`).
    PaneChipFlashed {
        tab_id: TabId,
        seq: u64,
    },
    /// Live challenge detection finding for `tab_id` changed (`None` when cleared or gone).
    TabCaptchaFindingChanged {
        tab_id: TabId,
        finding: Option<String>,
    },
    /// Developer tools, debug switches, and page behaviour overrides changed.
    DevToolsStateChanged {
        state: DevToolsState,
    },
    /// Latest process list snapshot for the Task Manager.
    ProcessSnapshotsChanged {
        snapshots: Vec<ProcessSnapshot>,
    },
    /// Latest per-tab performance stats for the toolbar performance monitor.
    TabPerformanceStatsChanged {
        tab_id: TabId,
        stats: Option<TabPerformanceStats>,
    },
    /// Latest compositor layer tree snapshot for a tab.
    CompositorLayersChanged {
        tab_id: TabId,
        snapshot: Option<CompositorLayersSnapshot>,
    },
    /// Per-tab crash overlay state changed (crashed, OOM, report saved, sending/sent).
    TabCrashOverlayChanged {
        tab_id: TabId,
        overlay: Option<TabCrashOverlay>,
    },
    /// Pending unreviewed crash reports on disk changed.
    PendingCrashReportsChanged {
        reports: Vec<CrashReportSummary>,
        directory: Option<std::path::PathBuf>,
    },
    /// Active "Report Website Issue" draft changed (`None` when closed).
    WebCompatDraftChanged {
        draft: Option<WebCompatReportDraft>,
    },
    /// Engine produced (or cleared) a `#:~:text=` link-to-highlight URL for `tab_id`'s open context menu.
    TabLinkToHighlightChanged {
        tab_id: TabId,
        url: Option<String>,
    },
    /// Engine pushed live content blocking status and blocked resources for `tab_id`.
    TabContentBlockingChanged {
        tab_id: TabId,
        blocking: Option<TabContentBlocking>,
    },
    /// Remote search suggestions for the address bar changed.
    SearchSuggestionsChanged {
        suggestions: SearchSuggestionsState,
    },
    /// What the address bar learned of the actions you use changed.
    ResultsLearnerChanged {
        learner: crate::results_learner::ResultsLearner,
    },
    /// Custom search engines list changed.
    CustomSearchEnginesChanged {
        engines: Vec<SearchEngine>,
    },
    /// A requested page debug dump finished and returned its formatted output.
    PageDumpReceived {
        title: String,
        body: String,
    },
    /// Top-document jump targets scanned for an extension popup's automatic keyboard hints (`EXT-01`).
    PopupTargetsUpdated {
        tab_id: TabId,
        targets: Vec<zendia_automation::PageTarget>,
    },
    /// The yank ring changed and should be saved to `<profile>/zendia-yank.json` after a 2 s debounce (`YNK-01`).
    YankRingChanged,
    /// Active web notifications or held-notification count changed.
    WebNotificationsChanged {
        active: Vec<crate::notifications::WebNotification>,
        held_count: usize,
    },
    /// Pending or waiting site permission prompts changed.
    PermissionPromptsChanged {
        prompts: Vec<crate::permissions::PermissionPrompt>,
    },
    /// Global default policies for new permission requests changed.
    PermissionDefaultsChanged {
        defaults: crate::permissions::PermissionDefaults,
    },
    /// Privacy & Security runtime state (engine privacy settings, browsing data estimate, Clear Recent History dialog,
    /// certificates viewer) changed.
    PrivacyStateChanged {
        state: Box<crate::privacy::PrivacyRuntimeState>,
    },
    /// Live camera/microphone/screen/location sharing state for `tab_id` changed.
    TabSharingChanged {
        tab_id: TabId,
        sharing: Option<crate::permissions::TabSharingState>,
    },
    /// Active Picture-in-Picture window state changed.
    PipChanged {
        pip: Option<crate::pip::PipSession>,
    },
    /// Per-tab video playback and PiP eligibility summary changed.
    TabVideosChanged {
        tab_videos: std::collections::BTreeMap<TabId, crate::pip::TabVideoInfo>,
    },
    /// The floating PiP toggle hovering over a video `>= 45 s` changed.
    PipHoverToggleChanged {
        hover: Option<crate::pip::PipHoverToggle>,
    },
    /// Aggregate screen wake lock state changed.
    WakeLockChanged {
        active: bool,
    },
    /// Default browser status or startup prompt visibility changed.
    DefaultBrowserChanged {
        state: DefaultBrowserState,
    },
    /// Spell checking state, active languages, or personal dictionary changed.
    SpellCheckChanged {
        state: SpellCheckState,
    },
    /// Global translation settings, automatic lists, or offline language pack state changed.
    TranslationChanged {
        state: TranslationState,
    },
    /// Per-tab page translation detection, active language pair, or progress status changed (`None` on reset/close).
    TabTranslationChanged {
        tab_id: TabId,
        state: Option<TabTranslationState>,
    },
    /// Active page IME preedit composition state changed.
    ImeCompositionChanged {
        state: ImeCompositionState,
    },
    /// Whether an assistive technology / screen reader is connected to the accessibility tree changed.
    ScreenReaderActiveChanged {
        active: bool,
    },
    /// Browser data import dialog state or discovered sources changed.
    ImportDialogChanged {
        state: ImportDialogState,
    },
    /// A browser profile or file import finished and applied data to Zendia's real stores.
    ImportFinished {
        summary: ImportSummary,
    },
    /// The user's keyboard shortcut overrides changed (save them and rebuild the standard key table).
    ShortcutsChanged {
        overrides: crate::shortcuts::ShortcutOverrides,
    },
    /// Browser/DOM fullscreen, pointer lock, or keyboard lock state changed.
    FullscreenChanged {
        state: crate::fullscreen::FullscreenState,
    },
    /// Signals subscribers to reload a fresh snapshot from `BrowserCore::model`.
    ModelReplaced,
    /// A command asked one window's view to do something that only changes view state, such as opening a panel or
    /// the palette. `window` is the window whose view invoked the command. It is `None` when the caller has no window
    /// (a key from InputServer, an agent), and then the focused window takes the request. Every other
    /// window ignores it.
    ViewRequested {
        window: Option<WindowId>,
        request: ViewRequest,
    },
    /// A new top-level browser window was created in the core; the UI opens an OS window for it.
    WindowOpened {
        window: crate::model::Window,
    },
    /// A top-level browser window finished closing; the UI closes its OS window.
    WindowClosed {
        window_id: WindowId,
    },
    /// The window list, focused window, per-window active tabs/spaces, or window ownership maps changed.
    WindowsChanged {
        windows: Vec<crate::model::Window>,
        focused_window: Option<WindowId>,
        tab_windows: std::collections::BTreeMap<TabId, WindowId>,
        space_owners: std::collections::BTreeMap<SpaceId, WindowId>,
        window_space_last_active: std::collections::BTreeMap<(WindowId, SpaceId), TabId>,
        private_tabs: std::collections::BTreeSet<TabId>,
    },
    /// Recently closed normal windows list changed (for the History → Recently Closed Windows menu).
    ClosedWindowsChanged {
        closed_windows: Vec<crate::windows::ClosedWindowEntry>,
    },
    /// The close-tabs / quit confirmation modal opened or closed.
    CloseWarningChanged {
        warning: Option<crate::windows::CloseWarningPrompt>,
    },
    /// A window close passed its warning check and now needs asynchronous Hub `beforeunload` preflight across `tab_ids`.
    WindowClosePreflightRequested {
        window_id: WindowId,
        tab_ids: Vec<TabId>,
    },
    /// Application quit passed its warning check and now needs asynchronous Hub `beforeunload` preflight across `tab_ids`.
    QuitPreflightRequested {
        tab_ids: Vec<TabId>,
    },
    /// The last private browsing window closed; the UI asks Hub to clear the private browsing session.
    ResetPrivateBrowsingSessionRequested,
    /// Firefox account and Sync state changed (sign-in status, devices, synced tabs, engines, or sync progress).
    SyncStateChanged {
        sync: Box<crate::sync::SyncState>,
    },
    /// Ownership map (`User` vs `Agent`) and pinned set for `TabKind::Background` tabs changed.
    BackgroundTabsChanged {
        owners: std::collections::BTreeMap<TabId, crate::background_tabs::BackgroundTabOwner>,
        pinned: std::collections::BTreeSet<TabId>,
    },
}

/// A question to put to the user before `command` runs, for what cannot be undone.
#[derive(Clone, Debug, PartialEq)]
pub struct ConfirmPrompt {
    pub title: String,
    pub body: String,
    /// The label of the button that runs `command`.
    pub accept: String,
    pub command: crate::commands::Command,
}

/// A request from a command to one window's view. It changes only that view's state, never the model.
#[derive(Clone, Debug, PartialEq)]
pub enum ViewRequest {
    /// Start renaming a tab inline in the sidebar.
    TabRename {
        tab_id: TabId,
    },
    /// Start renaming a folder inline in the sidebar.
    FolderRename {
        folder_id: FolderId,
    },
    /// Slide the compact mode sidebar out or back (Zen's `toggleSidebar`).
    CompactSidebarReveal,
    /// Write `@name` tokens for these tabs into the agent composer.
    AgentMention {
        tab_ids: Vec<TabId>,
    },
    /// Open a side panel if it is closed, close it if it is the one in front.
    PanelToggle {
        panel_id: SidePanelId,
    },
    /// Open a side panel, focusing its primary input when `focus` is set.
    PanelOpen {
        panel_id: SidePanelId,
        focus: bool,
    },
    /// Close a side panel.
    PanelClose {
        panel_id: SidePanelId,
    },
    /// Move keyboard focus to `panel_id` (`Some`) or back to the active page (`None`) along the panel row (`WIN-06`).
    PanelFocusChanged {
        panel_id: Option<SidePanelId>,
    },
    /// Toggle the model card on the agent panel's model chip.
    AgentModelCard,
    /// Open the instructions page inside the agent panel.
    AgentInstructions,
    /// Reload the Hub view of a web chat site.
    WebChatReload {
        site_id: ChatSiteId,
    },
    /// Load a web chat site's home URL in its Hub view, for a fresh chat.
    WebChatNavigateHome {
        site_id: ChatSiteId,
    },
    /// Start a fresh chat on every open Web Chat site view and clear per-page topic memory.
    WebChatNewChatAll,
    /// Clear unseen-reply badge state for `site_id` inside the Web Chat controller.
    WebChatMarkSeen {
        site_id: ChatSiteId,
    },
    /// Run a Web Chat Ask workflow (gather page/selection/image/link/tabs, render template, send or stage in box).
    WebChatAskRun {
        request: Box<crate::webchat::WebChatAskRequest>,
    },
    /// Resolve a pending prepared Web Chat Ask prompt chosen from the prompt picker.
    WebChatAskPrepared {
        token: String,
        prompt_id: String,
        send: bool,
    },
    /// Put the latest finished Web Chat reply back into the remembered editable field on `tab_id`.
    WebChatPutReply {
        tab_id: Option<TabId>,
    },
    /// Label visible images on `tab_id` for keyboard Web Chat image picking.
    WebChatPickImage {
        tab_id: Option<TabId>,
        site_id: Option<ChatSiteId>,
        all: bool,
    },
    /// Attach dropped local file(s) or an image payload to a Web Chat site's message box.
    WebChatAttach {
        site_id: Option<ChatSiteId>,
        paths: Vec<std::path::PathBuf>,
        image: Option<Box<crate::webchat::WebChatImageAttachment>>,
    },
    /// Something dropped on the agent or web chat that asks about itself: `prompt_id` (a web chat prompt) sends it at
    /// once; without one it is added to the message (a page's or link's content, an image, a video frame).
    DndAsk {
        payload: crate::dnd::DragPayload,
        target: crate::dnd::DropAskTarget,
        prompt_id: Option<String>,
    },
    /// Deliver dropped plain text or link(s) to a Web Chat site's page.
    WebChatDropData {
        site_id: Option<ChatSiteId>,
        text: Option<String>,
        urls: Vec<String>,
        title: Option<String>,
        local_x: Option<f32>,
        local_y: Option<f32>,
    },
    /// Focus the location field.
    LocationFocus,
    /// Open the floating address bar.
    AddressBarOpen {
        new_tab: bool,
        initial_query: Option<String>,
        filter: crate::address_bar::AddressBarFilter,
    },
    /// Open the command palette.
    PaletteOpen {
        initial_query: Option<String>,
    },
    /// Toggle the site data panel.
    SitePanelToggle,
    /// Open the identity popup ("Site information for <host>") from the site panel's security pill.
    IdentityPopupOpen,
    /// Open (or focus) Page Info for `tab_id`'s page on `section`.
    PageInfoOpen {
        tab_id: TabId,
        section: crate::site_info::PageInfoSection,
    },
    /// Ask "Removing cookies and site data may log you out of websites…" for `base_domain`.
    ClearSiteDataConfirm {
        base_domain: String,
    },
    /// Start the screenshot tool on `tab_id`'s page (the old fork's Firefox Screenshots).
    ScreenshotOpen {
        tab_id: TabId,
    },
    /// Open the bookmark panel for `bookmark_id` under the site button: "Add bookmark" when `is_new`, otherwise
    /// "Edit bookmark".
    BookmarkEditorOpen {
        bookmark_id: crate::model::BookmarkId,
        is_new: bool,
    },
    /// Open the all-keymaps which-key popup (`<leader>?`).
    WhichKeyAll {
        mode: InputMode,
    },
    /// Toggle the app menu.
    AppMenuToggle,
    /// Show the about dialog.
    AboutDialog,
    /// Show a picker modal.
    PickerOpen {
        request: PickerRequest,
    },
    /// A picker modal closed.
    PickerClosed {
        request_id: Option<PickerRequestId>,
    },
    /// Enter the page region picker overlay.
    RegionPick {
        tab_id: Option<TabId>,
    },
    /// Region picking was cancelled.
    RegionPickCancelled,
    /// Open the library, or close it when it already shows `section` (any section when `None`).
    LibraryToggle {
        section: Option<LibrarySection>,
    },
    /// Open the library on `section`, or on the section it last showed.
    LibraryOpen {
        section: Option<LibrarySection>,
    },
    /// Close the library.
    LibraryClose,
    /// Open the extensions menu, or close it if it is open.
    ExtensionsMenuToggle,
    /// Open a WebExtension's HTML popup view anchored near its toolbar/site button (`from_keyboard` enables `EXT-01` popup labels).
    ExtensionPopupOpen {
        extension_id: ExtensionId,
        popup_url: String,
        from_keyboard: bool,
    },
    /// Close any open WebExtension HTML popup view.
    ExtensionPopupClose,
    /// Start renaming a space inline in the library's Spaces section.
    SpaceRename {
        space_id: SpaceId,
    },
    /// Open the icon picker for a space in the library's Spaces section.
    SpaceIconPicker {
        space_id: SpaceId,
    },
    /// Open the edit form for a routing rule in the library's Space routing section.
    SpaceRoutingEdit {
        rule_id: SpaceRouteId,
    },
    /// Open the library's full-size media preview on `media_id`.
    LibraryMediaPreviewOpen {
        media_id: LibraryMediaId,
    },
    /// Close the library's media preview overlay.
    LibraryMediaPreviewClose,
    /// Move the open media preview by `delta` items (`-1` previous, `+1` next).
    LibraryMediaPreviewStep {
        delta: i32,
    },
    /// Open the full-window onboarding overlay in this window.
    OnboardingOpen,
    /// Close the onboarding overlay in this window.
    OnboardingClose,
    /// Open the sidebar space creation form.
    SpaceCreateFormOpen,
    /// Close the sidebar space creation form.
    SpaceCreateFormClose,
    /// Open the gradient generator theme picker for `space_id` (or the active space when `None`).
    ThemePickerOpen {
        space_id: Option<SpaceId>,
    },
    /// Close the gradient generator theme picker.
    ThemePickerClose,
    /// Open the share link confirmation modal for `payload`.
    ShareConfirmOpen {
        payload: SharePayload,
    },
    /// Close the share link confirmation modal.
    ShareConfirmClose,
    /// Open Zendia's native settings window, optionally focused on a specific group.
    SettingsOpen {
        group: Option<SettingsGroupId>,
    },
    /// Close Zendia's native settings window.
    SettingsClose,
    /// Open the context menu for `tab_id` (`tab.menu`).
    TabMenu {
        tab_id: TabId,
    },
    /// Select these tabs in the sidebar (`tab.select_all`).
    TabSelect {
        tab_ids: Vec<TabId>,
    },
    /// Open the context menu for `folder_id` (`explorer.menu`).
    FolderMenu {
        folder_id: FolderId,
    },
    /// Open the `+` create-new menu anchored to the sidebar footer (`explorer.create`).
    CreateNewMenu,
    /// Open the context or history menu for a toolbar item (`toolbar.menu`).
    ToolbarItemMenu {
        item_id: crate::contributions::ContributionId,
    },
    /// Ask before running a command that cannot be undone: deleting a space with tabs (`<leader><Tab>d`, `NAV-13`),
    /// clearing history, forgetting a site.
    Confirm {
        prompt: Box<ConfirmPrompt>,
    },
    /// Read the clipboard and open its URL or search in the current tab (`p`) or a new tab (`P`).
    UrlPaste {
        new_tab: bool,
    },
    /// Open find in page (`/`).
    PageFind,
    /// Minimize the current browser window (`<leader>qm`).
    WindowMinimize,
    /// Toggle maximize/restore on the current browser window (`<leader>qM`).
    WindowToggleMaximize,
    /// Toggle full screen on the current browser window (`F11`).
    WindowToggleFullscreen,
    /// Explicitly set the OS window's borderless fullscreen state.
    WindowSetFullscreen {
        fullscreen: bool,
    },
    /// Close the current browser window (`<leader>qw`).
    WindowClose,
    /// Immediately close the OS window after preflight and warnings have already succeeded.
    WindowForceClose,
    /// Keyboard navigation or action inside the open library panel.
    LibraryVimAction {
        action: crate::chrome_actions::LibraryVimAction,
        count: u32,
    },
    /// Toggle the accounts dropdown menu inside the Web Chat panel (`webchat.accounts`).
    WebChatAccountsToggle,
    /// Destroy any live Web Chat auxiliary views belonging to a removed account container.
    WebChatAccountRemoved {
        container: String,
    },
    /// Open the floating URL prompt to start a new download (`download.prompt_url` / `"Download URL..."`).
    DownloadUrlPromptOpen,
    /// Open the Download Details popover anchored to `download_id` (`download.open_details`).
    OpenDownloadDetails {
        download_id: DownloadId,
    },
    /// Close the Download Details popover (`download.close_details`).
    CloseDownloadDetails,
    /// Open the properties sheet of a download (`download.properties.open`).
    OpenDownloadProperties {
        download_id: DownloadId,
    },
    /// Ask for the password of a download's archive.
    OpenArchivePassword {
        download_id: DownloadId,
    },
    /// Show the sheet with the websites an extension may run on.
    OpenExtensionSites {
        extension_id: crate::modules::ExtensionId,
    },
    /// Show the link grabber.
    OpenGrabber,
    /// Gather links from the current page into the grabber (`page`, `selection`, `images`, `media`).
    GrabberCollect {
        scope: String,
    },
    /// Bring the browser window to the foreground (e.g. after clicking a desktop notification).
    FocusWindow,
    /// Open (or focus) the Task Manager window.
    TaskManagerOpen,
    /// Close the Task Manager window.
    TaskManagerClose,
    /// Open (or focus) the Compositor Layers inspector window for `tab_id` (or the active tab).
    CompositorLayersOpen {
        tab_id: Option<TabId>,
    },
    /// Close the Compositor Layers inspector window.
    CompositorLayersClose,
    /// Open the Crash Reports viewer/review modal.
    CrashReportsOpen,
    /// Open the Report Website Issue (WebCompat) review modal.
    WebCompatReportOpen,
    /// Open the Keyboard Shortcuts reference modal.
    ShortcutsOpen,
    /// "Save Page As…" for `tab_id`: the UI asks where, serializes the page and saves it with its files.
    SavePage {
        tab_id: TabId,
    },
    /// Render `tab_id`'s page for the print dialog's `settings` (its preview and sheets), as job `job`.
    PrintRender {
        tab_id: TabId,
        job: u64,
        settings: crate::print::PrintSettings,
    },
    /// Save job `job`'s sheets as a PDF, or send them to the printer, as `settings` say.
    PrintOutput {
        job: u64,
        settings: crate::print::PrintSettings,
        title: String,
        url: String,
    },
    /// Open (or reuse) the frameless always-on-top Picture-in-Picture window for `pip_view_id`.
    PipWindowOpen {
        pip_view_id: u64,
        owner_view_id: u64,
        video_size: (i32, i32),
        /// A document Picture-in-Picture window: `video_size` is the window size its page asked for.
        is_document: bool,
    },
    /// Update the Picture-in-Picture window's aspect ratio and size for a new `video_size`.
    PipWindowResize {
        pip_view_id: u64,
        video_size: (i32, i32),
    },
    /// Hide the Picture-in-Picture window while its page finishes closing.
    PipWindowHide {
        pip_view_id: u64,
    },
    /// Destroy the Picture-in-Picture window.
    PipWindowClose {
        pip_view_id: u64,
    },
    /// Bring the main browser window forward (used by PiP "Back to tab" and MPRIS `Raise`).
    FocusMainWindow,
    /// Open the browser data import glass dialog.
    ImportDialogOpen,
    /// Close the browser data import glass dialog.
    ImportDialogClose,
    /// Show the "Make Zendia your default browser?" startup prompt.
    DefaultBrowserPromptOpen,
    /// Dismiss the "Make Zendia your default browser?" prompt.
    DefaultBrowserPromptClose,
    /// Toggle the toolbar Account & Sync popover menu.
    AccountMenuToggle,
    /// Show the "Sign out of your account?" dialog with optional local-data deletion checkbox.
    SyncSignOutPrompt,
    /// Show the "Disconnect?" sync-only confirmation dialog.
    SyncDisconnectPrompt,
    /// Show Firefox's "Merge Warning" dialog for `fxaccounts:can_link_account`.
    SyncMergeWarningPrompt,
    /// Show Zen's "Delete Synced Space?" confirmation dialog.
    SyncRemoteSpaceDeletePrompt,
    /// Open the Profiles panel.
    ProfileManagerOpen,
    ProfileManagerClose,
    /// Open the card a new profile is named in.
    ProfileNameNew,
    /// Launch another profile in a separate Zendia process.
    ProfileLaunchRequested {
        profile_id: String,
        root_dir: String,
    },
    /// Save a clean print-ready simplified HTML version of an article (`Print → Simplify page` / Save Simplified Page).
    ReaderSaveSimplified {
        tab_id: TabId,
        html: String,
        suggested_name: String,
    },
    /// Open the Clear Recent History / Clear Browsing Data glass dialog.
    ClearDataDialogOpen,
    /// Close the Clear Recent History / Clear Browsing Data glass dialog.
    ClearDataDialogClose,
    /// Open the address-bar full-page translation panel for `tab_id` (`auto_opened` when triggered by auto-popup).
    TranslationPanelOpen {
        tab_id: TabId,
        auto_opened: bool,
    },
    /// Close the address-bar full-page translation panel.
    TranslationPanelClose,
    /// Search the tabs of one folder, in the list that opens beside its header.
    FolderSearch {
        folder_id: FolderId,
    },
    /// Toggle the floating Background Tabs regular-view overlay.
    BackgroundTabsToggle,
    /// Open the floating Background Tabs overlay, optionally selecting a tab or scope.
    BackgroundTabsOpen {
        select_tab: Option<TabId>,
        scope: Option<crate::background_tabs::BackgroundTabsScope>,
        collapse_rail: bool,
    },
    /// Close the floating Background Tabs overlay.
    BackgroundTabsClose,
}

/// Returned when the core's event bus has been dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubscriptionClosed;

impl fmt::Display for SubscriptionClosed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "event subscription closed")
    }
}

impl std::error::Error for SubscriptionClosed {}

/// Error returned by [`Subscription::try_recv`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TryRecvError {
    Empty,
    Closed,
}

/// Receiving end of a subscription to the core's event bus.
///
/// Works in async UI tasks (`recv`), synchronous polling (`try_recv`), and blocking threads (`recv_blocking`) without
/// tying the core to any specific async runtime.
#[derive(Clone)]
pub struct Subscription {
    receiver: async_channel::Receiver<Event>,
}

impl Subscription {
    pub async fn recv(&self) -> Result<Event, SubscriptionClosed> {
        self.receiver.recv().await.map_err(|_| SubscriptionClosed)
    }

    pub fn try_recv(&self) -> Result<Event, TryRecvError> {
        match self.receiver.try_recv() {
            Ok(event) => Ok(event),
            Err(async_channel::TryRecvError::Empty) => Err(TryRecvError::Empty),
            Err(async_channel::TryRecvError::Closed) => Err(TryRecvError::Closed),
        }
    }

    pub fn recv_blocking(&self) -> Result<Event, SubscriptionClosed> {
        self.receiver.recv_blocking().map_err(|_| SubscriptionClosed)
    }
}

/// Multi-subscriber fan-out event bus backed by unbounded channels.
#[derive(Default)]
pub struct EventBus {
    subscribers: Mutex<Vec<async_channel::Sender<Event>>>,
}

impl EventBus {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn subscribe(&self) -> Subscription {
        let (sender, receiver) = async_channel::unbounded();
        self.subscribers
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(sender);
        Subscription { receiver }
    }

    pub fn publish(&self, event: Event) {
        let mut subscribers = self.subscribers.lock().unwrap_or_else(|error| error.into_inner());
        subscribers.retain(|sender| sender.try_send(event.clone()).is_ok());
    }
}
