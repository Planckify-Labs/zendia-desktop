/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Reactive Freya view over [`BrowserCore`]: one subscription turning core events into Freya state, fine-grained
//! domain revision slices so chrome components only re-render on relevant changes, and one hook for components to
//! read the model and invoke commands.

use freya::prelude::*;
use std::ops::{BitOr, BitOrAssign};
use std::sync::Arc;
use zendia_browser_core::BrowserCore;
use zendia_browser_core::commands::{Command, CommandDescriptor, CommandResult};
use zendia_browser_core::events::Event;
use zendia_browser_core::model::{BrowserModel, WindowId};

/// Bitmask selecting which reactive [`BrowserModel`] domains a component subscribes to via [`CoreView::read_slices`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct SliceMask(u16);

impl SliceMask {
    pub const NONE: Self = Self(0);
    pub const TABS: Self = Self(1 << 0);
    pub const SPACES: Self = Self(1 << 1);
    pub const LAYOUT: Self = Self(1 << 2);
    pub const THEME: Self = Self(1 << 3);
    pub const SETTINGS: Self = Self(1 << 4);
    pub const VIM: Self = Self(1 << 5);
    pub const MEDIA: Self = Self(1 << 6);
    pub const DOWNLOADS: Self = Self(1 << 7);
    pub const OVERLAYS: Self = Self(1 << 8);
    pub const DEVTOOLS: Self = Self(1 << 9);
    pub const PANELS: Self = Self(1 << 10);
    pub const PROFILES: Self = Self(1 << 11);
    pub const PAGE: Self = Self(1 << 12);
    pub const EXTENSIONS: Self = Self(1 << 13);
    pub const SUGGESTIONS: Self = Self(1 << 14);
    pub const LIBRARY: Self = Self(1 << 15);
    pub const ALL: Self = Self(u16::MAX);

    #[inline]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl BitOr for SliceMask {
    type Output = Self;

    #[inline]
    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for SliceMask {
    #[inline]
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

/// Snapshot of the revision counters for the domains subscribed via [`CoreView::read_slices_with_rev`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct SliceRevs([u64; 16]);

/// Per-domain revision counters updated alongside `BrowserModel` so components can subscribe narrowly.
#[derive(Clone, Copy, PartialEq)]
struct CoreSlices {
    tabs: State<u64>,
    spaces: State<u64>,
    layout: State<u64>,
    theme: State<u64>,
    settings: State<u64>,
    vim: State<u64>,
    media: State<u64>,
    downloads: State<u64>,
    overlays: State<u64>,
    devtools: State<u64>,
    panels: State<u64>,
    profiles: State<u64>,
    page: State<u64>,
    extensions: State<u64>,
    suggestions: State<u64>,
    library: State<u64>,
}

impl CoreSlices {
    fn use_init() -> Self {
        Self {
            tabs: use_state(|| 0u64),
            spaces: use_state(|| 0u64),
            layout: use_state(|| 0u64),
            theme: use_state(|| 0u64),
            settings: use_state(|| 0u64),
            vim: use_state(|| 0u64),
            media: use_state(|| 0u64),
            downloads: use_state(|| 0u64),
            overlays: use_state(|| 0u64),
            devtools: use_state(|| 0u64),
            panels: use_state(|| 0u64),
            profiles: use_state(|| 0u64),
            page: use_state(|| 0u64),
            extensions: use_state(|| 0u64),
            suggestions: use_state(|| 0u64),
            library: use_state(|| 0u64),
        }
    }

    #[inline]
    fn subscribe(&self, mask: SliceMask) {
        let _ = self.subscribe_revs(mask);
    }

    #[inline]
    fn subscribe_revs(&self, mask: SliceMask) -> SliceRevs {
        let mut revs = [0u64; 16];
        if mask.contains(SliceMask::TABS) {
            revs[0] = *self.tabs.read();
        }
        if mask.contains(SliceMask::SPACES) {
            revs[1] = *self.spaces.read();
        }
        if mask.contains(SliceMask::LAYOUT) {
            revs[2] = *self.layout.read();
        }
        if mask.contains(SliceMask::THEME) {
            revs[3] = *self.theme.read();
        }
        if mask.contains(SliceMask::SETTINGS) {
            revs[4] = *self.settings.read();
        }
        if mask.contains(SliceMask::VIM) {
            revs[5] = *self.vim.read();
        }
        if mask.contains(SliceMask::MEDIA) {
            revs[6] = *self.media.read();
        }
        if mask.contains(SliceMask::DOWNLOADS) {
            revs[7] = *self.downloads.read();
        }
        if mask.contains(SliceMask::OVERLAYS) {
            revs[8] = *self.overlays.read();
        }
        if mask.contains(SliceMask::DEVTOOLS) {
            revs[9] = *self.devtools.read();
        }
        if mask.contains(SliceMask::PANELS) {
            revs[10] = *self.panels.read();
        }
        if mask.contains(SliceMask::PROFILES) {
            revs[11] = *self.profiles.read();
        }
        if mask.contains(SliceMask::PAGE) {
            revs[12] = *self.page.read();
        }
        if mask.contains(SliceMask::EXTENSIONS) {
            revs[13] = *self.extensions.read();
        }
        if mask.contains(SliceMask::SUGGESTIONS) {
            revs[14] = *self.suggestions.read();
        }
        if mask.contains(SliceMask::LIBRARY) {
            revs[15] = *self.library.read();
        }
        SliceRevs(revs)
    }

    fn bump(&mut self, mask: SliceMask) {
        if mask.is_empty() {
            return;
        }
        const BACKDROP_MASK: u16 = SliceMask::TABS.0
            | SliceMask::SPACES.0
            | SliceMask::LAYOUT.0
            | SliceMask::THEME.0
            | SliceMask::PAGE.0
            | SliceMask::OVERLAYS.0
            | SliceMask::PANELS.0;
        if (mask.0 & BACKDROP_MASK) != 0 {
            crate::ui::liquid_glass::adapt::notify_backdrop_changed();
        }
        let inc = |state: &mut State<u64>| {
            let next = state.peek().wrapping_add(1);
            state.set(next);
        };
        if mask.contains(SliceMask::TABS) {
            inc(&mut self.tabs);
        }
        if mask.contains(SliceMask::SPACES) {
            inc(&mut self.spaces);
        }
        if mask.contains(SliceMask::LAYOUT) {
            inc(&mut self.layout);
        }
        if mask.contains(SliceMask::THEME) {
            inc(&mut self.theme);
        }
        if mask.contains(SliceMask::SETTINGS) {
            inc(&mut self.settings);
        }
        if mask.contains(SliceMask::VIM) {
            inc(&mut self.vim);
        }
        if mask.contains(SliceMask::MEDIA) {
            inc(&mut self.media);
        }
        if mask.contains(SliceMask::DOWNLOADS) {
            inc(&mut self.downloads);
        }
        if mask.contains(SliceMask::OVERLAYS) {
            inc(&mut self.overlays);
        }
        if mask.contains(SliceMask::DEVTOOLS) {
            inc(&mut self.devtools);
        }
        if mask.contains(SliceMask::PANELS) {
            inc(&mut self.panels);
        }
        if mask.contains(SliceMask::PROFILES) {
            inc(&mut self.profiles);
        }
        if mask.contains(SliceMask::PAGE) {
            inc(&mut self.page);
        }
        if mask.contains(SliceMask::EXTENSIONS) {
            inc(&mut self.extensions);
        }
        if mask.contains(SliceMask::SUGGESTIONS) {
            inc(&mut self.suggestions);
        }
        if mask.contains(SliceMask::LIBRARY) {
            inc(&mut self.library);
        }
    }
}

/// Exhaustively classifies which [`SliceMask`] domains an incoming [`Event`] mutates.
fn event_slices(event: &Event) -> SliceMask {
    match event {
        Event::TabOpened { .. }
        | Event::TabUpdated { .. }
        | Event::TabClosed { .. }
        | Event::TabActivated { .. }
        | Event::TabsReordered { .. }
        | Event::EssentialsChanged { .. }
        | Event::PinnedTabsChanged { .. }
        | Event::TabPinnedUrlsChanged { .. }
        | Event::TabUnloadedChanged { .. }
        | Event::PinnedCollapsedChanged { .. }
        | Event::FolderCreated { .. }
        | Event::FolderUpdated { .. }
        | Event::FolderDeleted { .. }
        | Event::FolderHierarchyChanged { .. }
        | Event::SplitGroupUpdated { .. }
        | Event::SplitGroupRemoved { .. }
        | Event::GlanceChanged { .. }
        | Event::PaneChipFlashed { .. } => SliceMask::TABS,

        Event::SpaceSwitched { .. }
        | Event::SpacesUpdated { .. }
        | Event::SpaceAppearanceChanged { .. }
        | Event::SpaceRoutingChanged { .. } => SliceMask::SPACES | SliceMask::TABS,

        Event::LayoutSettingsChanged { .. }
        | Event::FullscreenChanged { .. }
        | Event::ToolbarCustomizerChanged { .. }
        | Event::EssentialsPromoChanged { .. } => SliceMask::LAYOUT,

        Event::SettingsChanged { .. } => SliceMask::THEME,

        Event::BrowserSettingsChanged { .. }
        | Event::ShareSettingsChanged { .. }
        | Event::SearchEngineChanged { .. }
        | Event::CustomSearchEnginesChanged { .. }
        | Event::ContentBlockerExceptionsChanged { .. }
        | Event::PermissionDefaultsChanged { .. }
        | Event::PrivacyStateChanged { .. }
        | Event::ProtocolHandlersChanged { .. }
        | Event::DefaultBrowserChanged { .. }
        | Event::SpellCheckChanged { .. }
        | Event::TranslationChanged { .. }
        | Event::ShortcutsChanged { .. }
        | Event::ScreenReaderActiveChanged { .. }
        | Event::ShieldChanged { .. }
        | Event::OnboardingChanged { .. }
        | Event::UpdaterStateChanged { .. }
        | Event::AboutUpdateStatusChanged { .. }
        | Event::DrmStateChanged { .. }
        | Event::SyncStateChanged { .. }
        | Event::ImportDialogChanged { .. }
        | Event::ImportFinished { .. }
        | Event::LoginsChanged { .. }
        | Event::AutofillChanged { .. }
        | Event::StoredPasskeysChanged { .. }
        | Event::ReaderVoicesChanged { .. } => SliceMask::SETTINGS,

        Event::ModeChanged { .. }
        | Event::PendingKeysChanged { .. }
        | Event::PendingCountChanged { .. }
        | Event::WhichKeyChanged { .. }
        | Event::StatuslineSettingsChanged { .. }
        | Event::StatuslineAnnouncementChanged { .. }
        | Event::FocusChanged { .. }
        | Event::VimModeChanged { .. }
        | Event::VimPageStateChanged { .. } => SliceMask::VIM,

        Event::MediaSessionsChanged { .. }
        | Event::PipChanged { .. }
        | Event::TabVideosChanged { .. }
        | Event::PipHoverToggleChanged { .. }
        | Event::WakeLockChanged { .. } => SliceMask::MEDIA,

        Event::DownloadStarted { .. }
        | Event::DownloadUpdated { .. }
        | Event::DownloadRemoved { .. }
        | Event::DownloadsClearedFinished
        | Event::DownloadPrefsChanged { .. }
        | Event::DownloadNetworkStatusChanged { .. }
        | Event::TorrentAddChanged { .. }
        | Event::TorrentDetailsChanged { .. }
        | Event::TorrentSessionChanged { .. }
        | Event::DownloadAddChanged { .. }
        | Event::GrabberChanged { .. }
        | Event::Aria2Changed { .. }
        | Event::DebridSignInChanged { .. }
        | Event::MediaLookupChanged { .. }
        | Event::MediaHoverChanged { .. }
        | Event::VideoPanelChanged { .. }
        | Event::HelpersChanged { .. }
        | Event::DownloadQueuesChanged { .. }
        | Event::DownloadAttentionChanged { .. }
        | Event::RssChanged { .. }
        | Event::LibraryMediaChanged { .. } => SliceMask::DOWNLOADS,

        Event::ToastShown { .. }
        | Event::ToastDismissed { .. }
        | Event::SidebarNotificationAdded { .. }
        | Event::SidebarNotificationDismissed { .. }
        | Event::WebNotificationsChanged { .. }
        | Event::PermissionPromptsChanged { .. }
        | Event::ExtensionPromptChanged { .. }
        | Event::ExtensionInstallChanged { .. }
        | Event::AutofillPromptChanged { .. }
        | Event::PrintDialogChanged { .. }
        | Event::WebSharePromptChanged { .. }
        | Event::HttpAuthPromptChanged { .. }
        | Event::PasskeyPromptChanged { .. }
        | Event::PasswordPromptChanged { .. }
        | Event::LoginDropdownChanged { .. }
        | Event::FocusedLoginFieldChanged { .. }
        | Event::PageDialogChanged { .. }
        | Event::CloseWarningChanged { .. } => SliceMask::OVERLAYS,

        Event::DevToolsStateChanged { .. }
        | Event::ProcessSnapshotsChanged { .. }
        | Event::CompositorLayersChanged { .. }
        | Event::PendingCrashReportsChanged { .. }
        | Event::WebCompatDraftChanged { .. }
        | Event::PageDumpReceived { .. } => SliceMask::DEVTOOLS,

        Event::PanelPrefsChanged { .. }
        | Event::AgentSettingsChanged { .. }
        | Event::AgentsCatalogChanged { .. }
        | Event::AgentDrivingTabsChanged { .. }
        | Event::ConversationMetaChanged { .. }
        | Event::AgentInstructionsChanged { .. }
        | Event::ActiveConversationChanged { .. }
        | Event::ConversationRemoved { .. }
        | Event::AgentRosterChanged
        | Event::ConversationUpdated { .. }
        | Event::ServiceStateChanged { .. }
        | Event::ContributionsChanged { .. }
        | Event::WebChatChanged { .. }
        | Event::WebChatStatusChanged { .. }
        | Event::WebChatPutBackChanged { .. }
        | Event::WebChatLanguagesChanged { .. }
        | Event::WebChatAccountsChanged { .. } => SliceMask::PANELS,

        Event::BackgroundTabsChanged { .. } => SliceMask::TABS | SliceMask::PANELS,

        Event::ProfileManagerChanged { .. } => SliceMask::PROFILES,

        Event::PageLoadChanged { .. }
        | Event::SiteInfoUpdated { .. }
        | Event::TabReaderStateChanged { .. }
        | Event::TabReaderSessionChanged { .. }
        | Event::TabMicrophoneInUseChanged { .. }
        | Event::ZoomChanged { .. }
        | Event::TabZoomChanged { .. }
        | Event::PageMoved { .. }
        | Event::DrmBarChanged { .. }
        | Event::PageHintsChanged { .. }
        | Event::VisualCaretChanged { .. }
        | Event::ScrollFocusChanged { .. }
        | Event::PageFindChanged { .. }
        | Event::PageFlashed { .. }
        | Event::TabPerformanceStatsChanged { .. }
        | Event::TabLinkToHighlightChanged { .. }
        | Event::TabContentBlockingChanged { .. }
        | Event::TabSharingChanged { .. }
        | Event::TabTranslationChanged { .. }
        | Event::ImeCompositionChanged { .. }
        | Event::PopupTargetsUpdated { .. } => SliceMask::PAGE,

        Event::TabCrashOverlayChanged { .. } => SliceMask::PAGE | SliceMask::TABS,
        Event::TabCaptchaFindingChanged { .. } => SliceMask::PAGE | SliceMask::PANELS,

        Event::ExtensionsChanged { .. }
        | Event::ExtensionCommandsChanged { .. }
        | Event::ExtensionOrderChanged { .. } => SliceMask::EXTENSIONS | SliceMask::LAYOUT,

        Event::WindowOpened { .. }
        | Event::WindowClosed { .. }
        | Event::WindowsChanged { .. }
        | Event::ClosedWindowsChanged { .. } => {
            SliceMask::TABS | SliceMask::SPACES | SliceMask::LAYOUT | SliceMask::OVERLAYS | SliceMask::PAGE
        }

        Event::SearchSuggestionsChanged { .. } => SliceMask::SUGGESTIONS,

        Event::BookmarksChanged { .. }
        | Event::BookmarkFoldersChanged { .. }
        | Event::HistoryChanged { .. }
        | Event::ClosedTabsChanged { .. }
        | Event::ResultsLearnerChanged { .. }
        | Event::SiteDataCleared { .. } => SliceMask::LIBRARY,

        Event::ModelReplaced => SliceMask::ALL,

        // Action/request/notification-only events that do not mutate `BrowserModel`.
        Event::ViewRequested { .. }
        | Event::LibraryMediaScanRequested { .. }
        | Event::ClipboardFilesCopyRequested { .. }
        | Event::ClipboardCopyRequested { .. }
        | Event::ImportStarted { .. }
        | Event::UpdateCheckRequested
        | Event::UpdateDownloadRequested
        | Event::UpdateRestartRequested
        | Event::DrmCheckUpdatesRequested
        | Event::DrmEnableFromBarRequested { .. }
        | Event::ProfileCloseRequested { .. }
        | Event::ProfileCopyRequested { .. }
        | Event::QuitRequested
        | Event::PickerChosen { .. }
        | Event::RegionCaptured { .. }
        | Event::YankRingChanged
        | Event::WindowClosePreflightRequested { .. }
        | Event::QuitPreflightRequested { .. }
        | Event::ResetPrivateBrowsingSessionRequested => SliceMask::NONE,
    }
}

fn event_requires_window_reproject(event: &Event) -> bool {
    matches!(
        event,
        Event::ModelReplaced
            | Event::WindowOpened { .. }
            | Event::WindowClosed { .. }
            | Event::WindowsChanged { .. }
            | Event::TabOpened { .. }
            | Event::TabClosed { .. }
            | Event::TabActivated { .. }
            | Event::TabsReordered { .. }
            | Event::SpaceSwitched { .. }
            | Event::SpacesUpdated { .. }
            | Event::PinnedTabsChanged { .. }
            | Event::EssentialsChanged { .. }
            | Event::FolderCreated { .. }
            | Event::FolderUpdated { .. }
            | Event::FolderDeleted { .. }
            | Event::FolderHierarchyChanged { .. }
            | Event::ClosedWindowsChanged { .. }
            | Event::CloseWarningChanged { .. }
            | Event::BackgroundTabsChanged { .. }
    )
}

/// Context handle shared with every UI component to read reactive core state and invoke commands.
#[derive(Clone)]
pub struct CoreView {
    core: Arc<dyn BrowserCore>,
    model: State<BrowserModel>,
    slices: CoreSlices,
    window: Option<WindowId>,
}

impl PartialEq for CoreView {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.core, &other.core) && self.model == other.model && self.window == other.window
    }
}

impl CoreView {
    /// Reactive snapshot of the browser model owned by the core (subscribes to every model change).
    pub fn model(&self) -> &State<BrowserModel> {
        &self.model
    }

    /// Reads the browser model while subscribing ONLY to the domains specified in `mask`.
    ///
    /// Prefer this over `core.model().read()` in always-mounted chrome components so unrelated events
    /// (downloads, page loads, history, notifications, background updates) do not re-render the component.
    #[inline]
    pub fn read_slices(&self, mask: SliceMask) -> impl std::ops::Deref<Target = BrowserModel> + '_ {
        self.slices.subscribe(mask);
        self.model.peek()
    }

    /// Reads the browser model while subscribing ONLY to `mask` and returning the exact per-slice revisions,
    /// allowing heavy derived computations (such as address bar / palette queries) to memoize cleanly across
    /// unrelated local UI state changes (caret blink, hover, highlight navigation).
    #[inline]
    pub fn read_slices_with_rev(
        &self,
        mask: SliceMask,
    ) -> (SliceRevs, impl std::ops::Deref<Target = BrowserModel> + '_) {
        let revs = self.slices.subscribe_revs(mask);
        (revs, self.model.peek())
    }

    /// The core window id this view is bound to, if any.
    pub fn window_id(&self) -> Option<WindowId> {
        self.window
    }

    /// Invokes a named, typed command through the browser core on behalf of this window.
    #[allow(dead_code)]
    pub fn invoke(&self, command: Command) -> CommandResult {
        match self.window {
            Some(window) => self.core.invoke_in(window, command),
            None => self.core.invoke(command),
        }
    }

    /// Invokes a command and logs any error without surfacing it to the caller.
    pub fn invoke_or_log(&self, command: Command) -> bool {
        let name = command.name().to_string();
        match self.invoke(command) {
            Ok(()) => true,
            Err(error) => {
                eprintln!("zendia: command `{name}` failed: {error}");
                false
            }
        }
    }

    /// Invokes a potentially blocking command (such as browser profile import or `xdg-settings`) on a worker thread.
    pub fn invoke_in_background(&self, command: Command) {
        let core = Arc::clone(&self.core);
        let window = self.window;
        let _ = std::thread::Builder::new()
            .name(format!("zendia-cmd-{}", command.name()))
            .spawn(move || {
                let name = command.name().to_string();
                let res = match window {
                    Some(w) => core.invoke_in(w, command),
                    None => core.invoke(command),
                };
                if let Err(error) = res {
                    eprintln!("zendia: background command `{name}` failed: {error}");
                }
            });
    }

    /// The extension's button menu items and site access on the active page (asks the extension over IPC).
    pub fn extension_action_menu(
        &self,
        extension_id: &zendia_browser_core::modules::ExtensionId,
    ) -> zendia_browser_core::modules::ExtensionActionMenu {
        self.core.extension_action_menu(extension_id)
    }

    /// The core, for questions asked off the UI thread (see [`BrowserCore::site_data_usage`]).
    pub fn backend(&self) -> std::sync::Arc<dyn zendia_browser_core::BrowserCore> {
        std::sync::Arc::clone(&self.core)
    }

    /// Lists descriptors for all commands registered in the core.
    #[allow(dead_code)]
    pub fn commands(&self) -> Vec<CommandDescriptor> {
        self.core.commands()
    }
}

/// Installs [`CoreView`] into Freya context and starts the single event subscription for this window.
#[allow(dead_code)]
pub fn use_provide_core(core: Arc<dyn BrowserCore>) -> CoreView {
    use_provide_core_with_observer(core, |_| {})
}

/// Installs [`CoreView`] into Freya context with an optional window-level event observer (used by the window shell to
/// clean up per-view resources on tab close) while keeping a single core subscription.
///
/// This view shows the core's focused window, the only one until Freya opens more. View requests addressed to any
/// other window are dropped here, so neither the model nor the observer sees them.
pub fn use_provide_core_with_observer(
    core: Arc<dyn BrowserCore>,
    mut on_event: impl FnMut(&Event) + 'static,
) -> CoreView {
    let mut model = use_state(|| {
        let mut m = core.model();
        m.tab_session_history.clear();
        m
    });
    let mut slices = CoreSlices::use_init();
    let window = use_hook(|| model.peek().focused_window());

    use_hook({
        let core = Arc::clone(&core);
        move || {
            let subscription = core.subscribe();
            let mut writable = Writable::from(model);
            spawn_in_window(async move {
                let mut batch = Vec::with_capacity(8);
                while let Ok(first) = subscription.recv().await {
                    batch.clear();
                    batch.push(first);
                    while let Ok(next) = subscription.try_recv() {
                        batch.push(next);
                    }
                    let mut dirty = SliceMask::NONE;
                    let mut replaced = false;
                    let mut observed = Vec::with_capacity(batch.len());
                    for event in batch.drain(..) {
                        match &event {
                            Event::ViewRequested { window: target, .. } => {
                                let for_this_window = match window {
                                    Some(window) => model.peek().view_request_is_for(*target, window),
                                    None => target.is_none(),
                                };
                                if !for_this_window {
                                    continue;
                                }
                            }
                            Event::ModelReplaced => {
                                replaced = true;
                                dirty = SliceMask::ALL;
                            }
                            _ => {
                                if !replaced {
                                    let changed = writable.write_if(|mut m| m.apply_event(&event));
                                    if changed {
                                        dirty |= event_slices(&event);
                                    }
                                } else {
                                    dirty |= event_slices(&event);
                                }
                            }
                        }
                        observed.push(event);
                    }
                    if replaced {
                        let mut m = core.model();
                        m.tab_session_history.clear();
                        model.set(m);
                    }
                    slices.bump(dirty);
                    for event in &observed {
                        on_event(event);
                    }
                }
            });
        }
    });

    use_provide_context(|| CoreView {
        core,
        model,
        slices,
        window,
    })
}

/// Installs [`CoreView`] for a specific top-level browser `window_id`, projecting the core's global model into that
/// window's spaces, tabs, active space, and active tab.
pub fn use_provide_core_for_window(
    core: Arc<dyn BrowserCore>,
    window_id: WindowId,
    mut on_event: impl FnMut(&Event) + 'static,
) -> CoreView {
    let mut model = use_state(|| core.model_for_window(window_id));
    let mut slices = CoreSlices::use_init();

    use_hook({
        let core = Arc::clone(&core);
        move || {
            let subscription = core.subscribe();
            let mut writable = Writable::from(model);
            spawn_in_window(async move {
                let mut batch = Vec::with_capacity(8);
                while let Ok(first) = subscription.recv().await {
                    batch.clear();
                    batch.push(first);
                    while let Ok(next) = subscription.try_recv() {
                        batch.push(next);
                    }
                    let mut dirty = SliceMask::NONE;
                    let mut needs_reproject = false;
                    let mut observed = Vec::with_capacity(batch.len());
                    for event in batch.drain(..) {
                        match &event {
                            Event::ViewRequested { window: target, .. } => {
                                if !model.peek().view_request_is_for(*target, window_id) {
                                    continue;
                                }
                            }
                            ev if event_requires_window_reproject(ev) => {
                                needs_reproject = true;
                                dirty |= event_slices(ev);
                            }
                            _ => {
                                if !needs_reproject {
                                    let changed = writable.write_if(|mut m| m.apply_event(&event));
                                    if changed {
                                        dirty |= event_slices(&event);
                                    }
                                } else {
                                    dirty |= event_slices(&event);
                                }
                            }
                        }
                        observed.push(event);
                    }
                    if needs_reproject {
                        model.set(core.model_for_window(window_id));
                    }
                    slices.bump(dirty);
                    for event in &observed {
                        on_event(event);
                    }
                }
            });
        }
    });

    use_provide_context(|| CoreView {
        core,
        model,
        slices,
        window: Some(window_id),
    })
}

/// Accesses the window's [`CoreView`] from any descendant component.
pub fn use_core() -> CoreView {
    use_consume::<CoreView>()
}

/// Accesses the window's [`CoreView`] when installed in Freya context.
pub fn try_use_core() -> Option<CoreView> {
    try_consume_context::<CoreView>()
}
