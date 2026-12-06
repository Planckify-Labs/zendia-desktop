/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Event bus for notifying views and services when browser state changes.

use crate::address_bar::SearchEngine;
use crate::agent::{AgentInstruction, AgentSelection, SidePanelPrefs, WorkSummary};
use crate::contributions::{Contributions, SidePanelId};
use crate::focus::FocusState;
use crate::input_state::{StatuslineAnnouncement, StatuslineSettings};
use crate::library::LibrarySection;
use crate::library_media::LibraryMediaItem;
use crate::model::{
    Agent, AgentId, Bookmark, ChatSite, ChatSiteId, Conversation, ConversationId, Download, DownloadId, Essential,
    Folder, FolderId, HistoryEntry, InputMode, LayoutSettings, LibraryMediaId, MediaSession, ModelInfo, NotificationId,
    PinnedTab, ServiceState, SidebarNotification, Space, SpaceId, SplitGroup, SplitGroupId, Tab, TabId, ThemeSettings,
    WhichKeyState, WindowId,
};
use crate::modules::{ExtensionCommand, ExtensionId, ExtensionInfo, ExtensionInstall, ExtensionPrompt, PluginInfo};
use crate::onboarding::OnboardingState;
use crate::picker::{PickerRequest, PickerRequestId};
use crate::region::RegionCapture;
use crate::settings::{BrowserSettings, SettingsGroupId};
use crate::share::{SharePayload, ShareSettings};
use crate::site_info::SiteInfo;
use crate::space_appearance::SpaceAppearance;
use crate::space_routing::{SpaceRouteId, SpaceRoutingSettings};
use crate::split::{Glance, GlanceTransition};
use crate::toasts::{Toast, ToastId};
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
    PluginsChanged {
        enabled: bool,
        plugins: Vec<PluginInfo>,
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
    /// Live CAPTCHA detection finding for `tab_id` changed (`None` when cleared or gone).
    TabCaptchaFindingChanged {
        tab_id: TabId,
        finding: Option<String>,
    },
    /// Top-document jump targets scanned for an extension popup's automatic keyboard hints (`EXT-01`).
    PopupTargetsUpdated {
        tab_id: TabId,
        targets: Vec<zendia_automation::PageTarget>,
    },
    /// The yank ring changed and should be saved to `<profile>/zendia-yank.json` after a 2 s debounce (`YNK-01`).
    YankRingChanged,
    /// Signals subscribers to reload a fresh snapshot from `BrowserCore::model`.
    ModelReplaced,
    /// A command asked one window's view to do something that only changes view state, such as opening a panel or
    /// the palette. `window` is the window whose view invoked the command. It is `None` when the caller has no window
    /// (a key from InputServer, an agent, a plugin), and then the focused window takes the request. Every other
    /// window ignores it.
    ViewRequested {
        window: Option<WindowId>,
        request: ViewRequest,
    },
}

/// A request from a command to one window's view. It changes only that view's state, never the model.
#[derive(Clone, Debug, PartialEq)]
pub enum ViewRequest {
    /// Start renaming a tab inline in the sidebar.
    TabRename { tab_id: TabId },
    /// Start renaming a folder inline in the sidebar.
    FolderRename { folder_id: FolderId },
    /// Slide the compact mode sidebar out or back (Zen's `toggleSidebar`).
    CompactSidebarReveal,
    /// Open a side panel if it is closed, close it if it is the one in front.
    PanelToggle { panel_id: SidePanelId },
    /// Open a side panel, focusing its primary input when `focus` is set.
    PanelOpen { panel_id: SidePanelId, focus: bool },
    /// Close a side panel.
    PanelClose { panel_id: SidePanelId },
    /// Move keyboard focus to `panel_id` (`Some`) or back to the active page (`None`) along the panel row (`WIN-06`).
    PanelFocusChanged { panel_id: Option<SidePanelId> },
    /// Toggle the model card on the agent panel's model chip.
    AgentModelCard,
    /// Open the instructions page inside the agent panel.
    AgentInstructions,
    /// Reload the Hub view of a web chat site.
    WebChatReload { site_id: ChatSiteId },
    /// Load a web chat site's home URL in its Hub view, for a fresh chat.
    WebChatNavigateHome { site_id: ChatSiteId },
    /// Focus the location field.
    LocationFocus,
    /// Open the floating address bar.
    AddressBarOpen {
        new_tab: bool,
        initial_query: Option<String>,
        filter: crate::address_bar::AddressBarFilter,
    },
    /// Open the command palette.
    PaletteOpen { initial_query: Option<String> },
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
    ClearSiteDataConfirm { base_domain: String },
    /// Start the screenshot tool on `tab_id`'s page (the old fork's Firefox Screenshots).
    ScreenshotOpen { tab_id: TabId },
    /// Open the bookmark panel for `bookmark_id` under the site button: "Add bookmark" when `is_new`, otherwise
    /// "Edit bookmark".
    BookmarkEditorOpen {
        bookmark_id: crate::model::BookmarkId,
        is_new: bool,
    },
    /// Open the all-keymaps which-key popup (`<leader>?`).
    WhichKeyAll { mode: InputMode },
    /// Toggle the app menu.
    AppMenuToggle,
    /// Show the about dialog.
    AboutDialog,
    /// Show a picker modal.
    PickerOpen { request: PickerRequest },
    /// A picker modal closed.
    PickerClosed { request_id: Option<PickerRequestId> },
    /// Enter the page region picker overlay.
    RegionPick { tab_id: Option<TabId> },
    /// Region picking was cancelled.
    RegionPickCancelled,
    /// Open the library, or close it when it already shows `section` (any section when `None`).
    LibraryToggle { section: Option<LibrarySection> },
    /// Open the library on `section`, or on the section it last showed.
    LibraryOpen { section: Option<LibrarySection> },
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
    SpaceRename { space_id: SpaceId },
    /// Open the icon picker for a space in the library's Spaces section.
    SpaceIconPicker { space_id: SpaceId },
    /// Open the edit form for a routing rule in the library's Space routing section.
    SpaceRoutingEdit { rule_id: SpaceRouteId },
    /// Open the library's full-size media preview on `media_id`.
    LibraryMediaPreviewOpen { media_id: LibraryMediaId },
    /// Close the library's media preview overlay.
    LibraryMediaPreviewClose,
    /// Move the open media preview by `delta` items (`-1` previous, `+1` next).
    LibraryMediaPreviewStep { delta: i32 },
    /// Open the full-window onboarding overlay in this window.
    OnboardingOpen,
    /// Close the onboarding overlay in this window.
    OnboardingClose,
    /// Open the sidebar space creation form.
    SpaceCreateFormOpen,
    /// Close the sidebar space creation form.
    SpaceCreateFormClose,
    /// Open the gradient generator theme picker for `space_id` (or the active space when `None`).
    ThemePickerOpen { space_id: Option<SpaceId> },
    /// Close the gradient generator theme picker.
    ThemePickerClose,
    /// Open the share link confirmation modal for `payload`.
    ShareConfirmOpen { payload: SharePayload },
    /// Close the share link confirmation modal.
    ShareConfirmClose,
    /// Open Zendia's native settings window, optionally focused on a specific group.
    SettingsOpen { group: Option<SettingsGroupId> },
    /// Close Zendia's native settings window.
    SettingsClose,
    /// Open the context menu for `tab_id` (`tab.menu`).
    TabMenu { tab_id: TabId },
    /// Open the context menu for `folder_id` (`explorer.menu`).
    FolderMenu { folder_id: FolderId },
    /// Open the `+` create-new menu anchored to the sidebar footer (`explorer.create`).
    CreateNewMenu,
    /// Open the context or history menu for a toolbar item (`toolbar.menu`).
    ToolbarItemMenu {
        item_id: crate::contributions::ContributionId,
    },
    /// Prompt before closing/deleting a non-empty space (`<leader><Tab>d`, `NAV-13`).
    SpaceDeleteConfirm {
        space_id: SpaceId,
        space_name: String,
        tab_count: usize,
    },
    /// Read the clipboard and open its URL or search in the current tab (`p`) or a new tab (`P`).
    UrlPaste { new_tab: bool },
    /// Open find in page (`/`).
    PageFind,
    /// Minimize the current browser window (`<leader>qm`).
    WindowMinimize,
    /// Toggle maximize/restore on the current browser window (`<leader>qM`).
    WindowToggleMaximize,
    /// Toggle full screen on the current browser window (`F11`).
    WindowToggleFullscreen,
    /// Close the current browser window (`<leader>qw`).
    WindowClose,
    /// Keyboard navigation or action inside the open library panel.
    LibraryVimAction {
        action: crate::chrome_actions::LibraryVimAction,
        count: u32,
    },
    /// Toggle the accounts dropdown menu inside the Web Chat panel (`webchat.accounts`).
    WebChatAccountsToggle,
    /// Open the floating URL prompt to start a new download (`download.prompt_url` / `"Download URL..."`).
    DownloadUrlPromptOpen,
    /// Open the Download Details popover anchored to `download_id` (`download.open_details`).
    OpenDownloadDetails { download_id: DownloadId },
    /// Close the Download Details popover (`download.close_details`).
    CloseDownloadDetails,
    /// Open the properties sheet of a download (`download.properties.open`).
    OpenDownloadProperties { download_id: DownloadId },
    /// Ask for the password of a download's archive.
    OpenArchivePassword { download_id: DownloadId },
    /// Show the link grabber.
    OpenGrabber,
    /// Gather links from the current page into the grabber (`page`, `selection`, `images`, `media`).
    GrabberCollect { scope: String },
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
