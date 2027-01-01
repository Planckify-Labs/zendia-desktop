/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Named, typed browser commands and their descriptors for keymaps and the command palette.

use crate::agent::{InstructionAttachment, InstructionId};
use crate::contributions::{SidePanelId, SidePanelLayout, SidePanelSide};
use crate::focus::{FocusDirection, PaneDirection};
use crate::history::HistoryClearRange;
use crate::input_state::{Mascot, StatuslineShow, VimWindowColour};
use crate::library::LibrarySection;
use crate::media::MediaControl;
use crate::model::{
    AgentId, ChatSiteId, ChecksumAlgorithm, CompactHide, ConversationId, DownloadId, FolderId, HistoryEntryId,
    LibraryMediaId, MediaSessionId, ModelEffort, ModelId, NotificationId, ServiceId, ServiceStatus, SidebarSide,
    SpaceId, SplitDirection, SplitGroupId, StepId, TabId, TabMoveTarget, ThemeOverrides, ThemeScheme, ToolbarLayout,
    WindowId,
};
use crate::modules::ExtensionId;
use crate::picker::PickerRequestId;
use crate::region::RegionRect;
use crate::settings::SettingsGroupId;
use crate::site_info::{PermissionState, SitePermissionKind};
use crate::space_appearance::{SpaceAppearance, SpaceColorScheme, TextureKind};
use crate::space_routing::{RouteMatchType, RouteTarget, SpaceRouteId};
use crate::split::{DropZone, parse_direction};
use crate::toasts::ToastId;
use std::fmt;

/// Built-in uBlock Origin keyboard commands (`ZendiaUblockSpec.sys.mjs`, `EXT-06`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UblockAction {
    Popup,
    Zapper,
    Picker,
    Logger,
    Dashboard,
    Relax,
    ToggleCosmetic,
    ToggleJavascript,
}

impl UblockAction {
    pub fn command_name(self) -> &'static str {
        match self {
            Self::Popup => "ublock.popup",
            Self::Zapper => "ublock.zapper",
            Self::Picker => "ublock.picker",
            Self::Logger => "ublock.logger",
            Self::Dashboard => "ublock.dashboard",
            Self::Relax => "ublock.relax",
            Self::ToggleCosmetic => "ublock.toggle_cosmetic",
            Self::ToggleJavascript => "ublock.toggle_javascript",
        }
    }

    pub fn manifest_command(self) -> Option<&'static str> {
        match self {
            Self::Popup => None,
            Self::Zapper => Some("launch-element-zapper"),
            Self::Picker => Some("launch-element-picker"),
            Self::Logger => Some("launch-logger"),
            Self::Dashboard => Some("open-dashboard"),
            Self::Relax => Some("relax-blocking-mode"),
            Self::ToggleCosmetic => Some("toggle-cosmetic-filtering"),
            Self::ToggleJavascript => Some("toggle-javascript"),
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "ublock.popup" => Some(Self::Popup),
            "ublock.zapper" => Some(Self::Zapper),
            "ublock.picker" => Some(Self::Picker),
            "ublock.logger" => Some(Self::Logger),
            "ublock.dashboard" => Some(Self::Dashboard),
            "ublock.relax" => Some(Self::Relax),
            "ublock.toggle_cosmetic" | "ublock.toggleCosmetic" => Some(Self::ToggleCosmetic),
            "ublock.toggle_javascript" | "ublock.toggleJavascript" => Some(Self::ToggleJavascript),
            _ => None,
        }
    }
}

/// Context-menu action applied to an HTML audio or video element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaAction {
    TogglePlay,
    ToggleMute,
    ToggleControls,
    ToggleLoop,
    TogglePictureInPicture,
    ToggleFullscreen,
}

impl MediaAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TogglePlay => "toggle_play",
            Self::ToggleMute => "toggle_mute",
            Self::ToggleControls => "toggle_controls",
            Self::ToggleLoop => "toggle_loop",
            Self::TogglePictureInPicture => "toggle_pip",
            Self::ToggleFullscreen => "toggle_fullscreen",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "toggle_play" => Some(Self::TogglePlay),
            "toggle_mute" => Some(Self::ToggleMute),
            "toggle_controls" => Some(Self::ToggleControls),
            "toggle_loop" => Some(Self::ToggleLoop),
            "toggle_pip" => Some(Self::TogglePictureInPicture),
            "toggle_fullscreen" => Some(Self::ToggleFullscreen),
            _ => None,
        }
    }
}

/// Every action a view, keymap, palette, extension, or agent asks the browser core to perform.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    TabNew {
        url: Option<String>,
        after: Option<TabId>,
        activate: bool,
    },
    /// Opens a new tab placed directly at `target` (normal, pinned, folder, or essential).
    TabNewAt {
        url: Option<String>,
        target: TabMoveTarget,
        activate: bool,
    },
    /// Opens `url` as a new tab inside `space_id`, optionally switching to that space.
    SpaceOpenUrl {
        space_id: SpaceId,
        url: String,
        activate: bool,
    },
    /// Executes a drag-and-drop operation through the unified core drag model (`dnd.drop`).
    DndDrop {
        target: crate::dnd::DropTarget,
        payload: crate::dnd::DragPayload,
        in_background: bool,
    },
    /// Asks the agent or web chat about something dropped on them (`dnd.ask`): with `prompt_id` (a web chat prompt
    /// such as `summarize`) it is sent at once, without one it is added to the message.
    DndAsk {
        payload: crate::dnd::DragPayload,
        target: crate::dnd::DropAskTarget,
        prompt_id: Option<String>,
    },
    /// Answers the dialog a tab is waiting on (`alert`, "Leave page?", a picker): `accepted` is OK, Leave page, Open
    /// Link or Done; `text` is a prompt's text or a picked date; `color` a picked `#rrggbb`; `checked` the dialog's
    /// checkbox.
    PageDialogAnswer {
        tab_id: Option<TabId>,
        accepted: bool,
        text: Option<String>,
        color: Option<String>,
        checked: bool,
    },
    /// The colour of an open colour picker changed; the page sees it at once (`input` events).
    PageDialogColor {
        tab_id: Option<TabId>,
        color: String,
    },
    /// Signs in to the tab's HTTP login prompt with `login` (username, password), or cancels it (`None`); `remember`
    /// saves the login with the passwords.
    HttpAuthAnswer {
        tab_id: Option<TabId>,
        login: Option<(String, String)>,
        remember: bool,
    },
    /// Sends the share a page opened (`navigator.share`) to a target of the tab's share sheet: `copy`, `email`,
    /// `webchat:<site>`, `qr` (shows the link's QR code), or `done` (closes the QR code as shared).
    WebShareChoose {
        tab_id: Option<TabId>,
        target: String,
    },
    /// Closes the tab's share sheet without sharing; the page hears `AbortError`.
    WebShareCancel {
        tab_id: Option<TabId>,
    },
    /// Chooses what links of `scheme` open with: `ask`, `system`, or the URL template of a site that handles them.
    ProtocolHandlerSetAction {
        scheme: String,
        action: String,
    },
    /// Removes a site as a handler of `scheme` links.
    ProtocolHandlerRemove {
        scheme: String,
        url_template: String,
    },
    /// Forgets the decision on `embedded`'s cookies under `top` (the Storage Access API).
    StorageAccessForget {
        top: String,
        embedded: String,
    },
    /// Changes a setting of the print dialog: destination, copies, paper, orientation, pages, scale, margins,
    /// backgrounds, headers_footers, simplify.
    PrintSet {
        key: String,
        value: String,
    },
    /// Prints (or saves as PDF) what the print dialog shows.
    PrintRun,
    /// Closes the print dialog.
    PrintCancel,
    /// Lists the passkeys the browser keeps (Settings → Passwords).
    PasskeysLoad,
    /// Removes a passkey the browser keeps, by its credential id.
    PasskeyRemove {
        id: String,
    },
    /// Opens (or folds) a tab's passkey prompt.
    PasskeyPromptShow {
        tab_id: Option<TabId>,
        open: bool,
    },
    /// Answers a tab's passkey prompt: picks an option, gives the PIN, or leaves it (Cancel, Escape, OK).
    PasskeyPromptAnswer {
        tab_id: Option<TabId>,
        action: crate::passkeys::PasskeyPromptAction,
    },
    /// Opens the saved logins (Library → Passwords).
    PasswordsOpen,
    /// Answers a tab's save address or card prompt.
    AutofillPromptAnswer {
        tab_id: Option<TabId>,
        action: crate::autofill::AutofillPromptAction,
    },
    /// Opens (or folds) a tab's save address or card prompt.
    AutofillPromptShow {
        tab_id: Option<TabId>,
        open: bool,
    },
    /// Adds an address, or changes the one with `guid` (Library → Passwords → Addresses).
    AutofillAddressSave {
        address: Box<crate::autofill::Address>,
    },
    /// Adds a card, or changes the one with `guid`.
    AutofillCardSave {
        guid: Option<String>,
        name: String,
        number: String,
        exp_month: u32,
        exp_year: i32,
    },
    /// Removes a saved address or card.
    AutofillRemove {
        guid: String,
    },
    /// Forgets one value typed in a field (Shift+Delete on its row).
    FormHistoryRemove {
        field: String,
        value: String,
    },
    /// Forgets all form history.
    FormHistoryClear,
    /// Answers a tab's password prompt; `username` and `password` are what the prompt's fields hold.
    PasswordPromptAnswer {
        tab_id: Option<TabId>,
        action: crate::passwords::PasswordPromptAction,
        username: Option<String>,
        password: Option<String>,
    },
    /// Opens a tab's folded password prompt again (the address bar's key), or folds it (`open` false).
    PasswordPromptShow {
        tab_id: Option<TabId>,
        open: bool,
    },
    /// Adds a login, or changes the one with `guid` (the manager's editor).
    LoginSave {
        guid: Option<String>,
        origin: String,
        username: String,
        password: String,
    },
    LoginRemove {
        guid: String,
    },
    LoginsRemoveAll,
    /// Takes a site off the Never save list.
    LoginNeverSaveRemove {
        origin: String,
    },
    /// Imports logins from a CSV file (Firefox, Chrome, Edge, Safari, Bitwarden, 1Password exports).
    LoginsImport {
        path: String,
    },
    /// Exports every login to a CSV file, as Firefox does.
    LoginsExport {
        path: String,
    },
    /// Moves the selection in the list under a login field.
    LoginDropdownMove {
        delta: i32,
    },
    /// Uses a row of the list under a login field (`index`, or the selected one).
    LoginDropdownPick {
        index: Option<usize>,
    },
    LoginDropdownClose,
    /// Generates and fills a strong password into the tab's focused/right-clicked password form.
    LoginGeneratePassword {
        tab_id: Option<TabId>,
    },
    /// Fills a saved login chosen from the context menu into the tab's focused/right-clicked form.
    LoginFillSaved {
        tab_id: Option<TabId>,
        guid: String,
    },
    /// Sets, changes or removes the primary password (`current` is needed when one is set).
    PasswordsSetPrimary {
        current: Option<String>,
        new: Option<String>,
    },
    /// Gives the primary password so logins fill and save again.
    PasswordsUnlock {
        password: String,
    },
    /// User clicked an active web notification (activates the tab and its space or notifies the engine).
    NotificationClick {
        id: u64,
    },
    /// User pressed a button of an extension's notification (`button` counts from 0).
    NotificationButtonClick {
        id: u64,
        button: u32,
    },
    /// Dismisses a web notification (fallback toast or active desktop notification).
    WebNotificationDismiss {
        id: u64,
        by_user: bool,
    },
    /// Brings `tab_id` and its space to the front after a notification click (`app_focus_view_from_notification`).
    NotificationFocusTab {
        tab_id: TabId,
    },
    /// Opens a URL in a new tab after clicking a notification whose original page was closed.
    NotificationOpenUrl {
        url: String,
        after: Option<TabId>,
    },
    /// Toggles Do Not Disturb for website notifications (flushes held notifications when turned off).
    NotificationsToggleDoNotDisturb,
    /// Immediately delivers any website notifications currently held while fullscreen or Do Not Disturb.
    NotificationsFlushHeld,
    /// Opens a quiet/folded site permission prompt from the address bar icon, or folds it back (`open` false).
    PermissionPromptShow {
        view_id: u64,
        answer_id: u64,
        open: bool,
    },
    /// Toggles the "Remember this decision" checkbox on a pending permission prompt.
    PermissionPromptSetRemember {
        view_id: u64,
        answer_id: u64,
        remember: bool,
    },
    /// Selects a camera, microphone, or screen source in a pending permission prompt.
    PermissionPromptSelectDevice {
        view_id: u64,
        answer_id: u64,
        kind: String,
        device_id: String,
    },
    /// Answers a pending site permission prompt (Allow, Block, or Dismiss).
    PermissionPromptAnswer {
        view_id: u64,
        answer_id: u64,
        action: crate::permissions::PermissionDecisionAction,
    },
    /// Removes all per-site overrides for `permission` (Settings → Permissions "Remove all websites").
    SitePermissionClearAll {
        permission: SitePermissionKind,
    },
    /// Sets whether new permission requests for `permission` are automatically blocked (`block` vs `ask`).
    SitePermissionPolicySet {
        permission: SitePermissionKind,
        block_new: bool,
    },
    /// Toggles microphone mute on a tab's active sharing card.
    SharingToggleMic {
        tab_id: Option<TabId>,
    },
    /// Toggles camera off/on on a tab's active sharing card.
    SharingToggleCamera {
        tab_id: Option<TabId>,
    },
    /// Stops active device sharing (camera, microphone, screen, location) on `tab_id`.
    SharingStop {
        tab_id: Option<TabId>,
    },
    /// Switches to the sharing tab and its space.
    SharingFocusTab {
        tab_id: TabId,
    },
    TabClose {
        tab_id: Option<TabId>,
        /// When true, close immediately without waiting for page confirmation.
        force: bool,
    },
    TabActivate {
        tab_id: TabId,
    },
    TabNext,
    TabPrevious,
    TabSwitchRecent,
    LocationFocus,
    AddressBarOpen {
        new_tab: bool,
        initial_query: Option<String>,
        filter: crate::address_bar::AddressBarFilter,
    },
    AddressBarSubmit {
        input: String,
        new_tab: bool,
    },
    AddressBarSwitchToTab {
        tab_id: TabId,
    },
    AddressBarCopyCurrentUrl,
    PaletteOpen {
        initial_query: Option<String>,
    },
    SitePanelToggle,
    SitePermissionSet {
        origin: Option<String>,
        permission: SitePermissionKind,
        state: PermissionState,
    },
    SiteTrackingProtectionToggle {
        origin: Option<String>,
    },
    SiteClearData {
        origin: Option<String>,
    },
    /// Removes the cookies and site data of `base_domain`, after the user confirmed it.
    SiteClearDataConfirm {
        base_domain: String,
    },
    SiteBookmarkToggle {
        tab_id: Option<TabId>,
    },
    SiteScreenshot {
        tab_id: Option<TabId>,
    },
    SiteShare {
        tab_id: Option<TabId>,
    },
    SiteReaderModeToggle {
        tab_id: Option<TabId>,
    },
    /// Switches to a tab on `store`, opening one when none is open (the site panel's `+`).
    SiteGetExtensions {
        store: crate::site_info::ExtensionStore,
    },
    /// Opens the identity popup for the active page (the site panel's security pill).
    SiteIdentityOpen,
    /// Opens Page Info on `section` (the site panel's "More" and "All Site Settings" open Permissions).
    PageInfoOpen {
        tab_id: Option<TabId>,
        section: crate::site_info::PageInfoSection,
    },
    /// The site panel's Bookmark button and Ctrl+D: bookmarks the page if it is not yet, then opens the bookmark
    /// panel on it.
    SiteBookmarkEdit {
        tab_id: Option<TabId>,
    },
    /// Changes a bookmark's name, folder and spaces, and its address when `url` is given.
    BookmarkUpdate {
        bookmark_id: crate::model::BookmarkId,
        title: String,
        folder_id: u64,
        spaces: Vec<crate::model::SpaceId>,
        url: Option<String>,
    },
    /// Removes a bookmark; when `undoable`, a toast offers to put it back (`bookmark.restore`).
    BookmarkRemove {
        bookmark_id: crate::model::BookmarkId,
        undoable: bool,
    },
    /// Opens a bookmark: in the active tab, or in a new one (in the background when `in_background`).
    BookmarkOpen {
        bookmark_id: crate::model::BookmarkId,
        new_tab: bool,
        in_background: bool,
    },
    /// Moves a bookmark into `folder_id`, before `before` (another bookmark of that folder), or to the folder's end.
    BookmarkMove {
        bookmark_id: crate::model::BookmarkId,
        folder_id: u64,
        before: Option<crate::model::BookmarkId>,
    },
    /// Puts back what the last `bookmark.remove` or `bookmark.folder.remove` took away (the manager's Undo).
    BookmarkRestore,
    /// Renames one of the user's bookmark folders (the three roots keep their names).
    BookmarkFolderRename {
        folder_id: u64,
        title: String,
    },
    /// Removes one of the user's bookmark folders with everything in it.
    BookmarkFolderRemove {
        folder_id: u64,
    },
    /// Lists a file the browser saved itself (a screenshot) as a finished download.
    DownloadRecordFile {
        path: String,
        url: String,
    },
    /// Creates a bookmark folder ("New Folder" in the bookmark panel's folder tree).
    BookmarkFolderCreate {
        parent: u64,
        title: String,
    },
    SettingsSetSearchEngine {
        name: String,
        search_url: String,
    },
    LayoutToggleCompactMode,
    SidebarToggleSide,
    FolderCollapseAll,
    FolderExpandAll,
    NavigationBack {
        tab_id: Option<TabId>,
        count: Option<u32>,
    },
    NavigationForward {
        tab_id: Option<TabId>,
        count: Option<u32>,
    },
    NavigationHistoryStep {
        tab_id: Option<TabId>,
        step: i32,
    },
    NavigationReload {
        tab_id: Option<TabId>,
        bypass_cache: bool,
    },
    NavigationStop {
        tab_id: Option<TabId>,
    },
    /// Goes to the home page in the active tab (Alt+Home), or opens the address bar when there is none.
    NavigationHome,
    /// Opens Customize Toolbar (the app menu's More Tools).
    ToolbarCustomize,
    /// Closes Customize Toolbar.
    ToolbarCustomizeClose,
    /// Puts a toolbar button on or takes it off.
    ToolbarItemSetVisible {
        item_id: String,
        visible: bool,
    },
    /// Moves a toolbar button `delta` places within its area (negative: towards the start).
    ToolbarItemMove {
        item_id: String,
        delta: i32,
    },
    /// Puts every toolbar button back where it was.
    ToolbarReset,
    /// An address bar session ended with a result picked: `used` is the action picked, if the result was one, and
    /// `seen` every action the bar showed meanwhile (Zen's results learner).
    AddressBarRecordChoice {
        used: Option<String>,
        seen: Vec<String>,
    },
    NavigationLoadUrl {
        tab_id: Option<TabId>,
        input: String,
    },
    SpaceSwitch {
        space_id: SpaceId,
    },
    SpaceNext,
    SpacePrevious,
    SpaceClearTabs {
        space_id: Option<SpaceId>,
    },
    TabPin {
        tab_id: Option<TabId>,
    },
    TabUnpin {
        tab_id: Option<TabId>,
    },
    TabTogglePin {
        tab_id: Option<TabId>,
    },
    TabUnload {
        tab_id: Option<TabId>,
    },
    TabResetPin {
        tab_id: Option<TabId>,
    },
    TabPinnedCloseAction {
        tab_id: Option<TabId>,
    },
    TabCloseMultiple {
        tab_ids: Vec<TabId>,
    },
    TabDetachToNewWindow {
        tab_id: TabId,
    },
    TabAddToEssentials {
        tab_id: Option<TabId>,
    },
    TabRemoveFromEssentials {
        tab_id: Option<TabId>,
    },
    TabToggleEssential {
        tab_id: Option<TabId>,
    },
    TabToggleMute {
        tab_id: Option<TabId>,
    },
    TabDuplicate {
        tab_id: Option<TabId>,
    },
    TabRename {
        tab_id: Option<TabId>,
        title: String,
    },
    TabStartRename {
        tab_id: Option<TabId>,
    },
    TabMove {
        tab_id: TabId,
        target: TabMoveTarget,
    },
    TabMoveToFolder {
        tab_id: Option<TabId>,
        folder_id: Option<FolderId>,
    },
    /// Moves multiple tabs into `folder_id` (or removes them from their folders when `folder_id` is `None`).
    TabsMoveToFolder {
        tab_ids: Vec<TabId>,
        folder_id: Option<FolderId>,
    },
    TabMoveToSpace {
        tab_id: Option<TabId>,
        space_id: SpaceId,
    },
    FolderCreate {
        name: Option<String>,
        space_id: Option<SpaceId>,
        tab_id: Option<TabId>,
        /// Create the folder inside this one.
        parent_folder_id: Option<FolderId>,
    },
    /// Groups multiple tabs into a folder. When `force_new` is true, always creates a new folder (nesting inside
    /// `parent_folder_id` or the anchor tab's existing folder); when false, joins the first tab's existing folder.
    FolderGroupTabs {
        name: Option<String>,
        tab_ids: Vec<TabId>,
        force_new: bool,
        parent_folder_id: Option<FolderId>,
    },
    FolderRename {
        folder_id: FolderId,
        name: String,
    },
    FolderStartRename {
        folder_id: FolderId,
    },
    FolderDelete {
        folder_id: FolderId,
    },
    FolderUnpack {
        folder_id: FolderId,
    },
    FolderToggleCollapsed {
        folder_id: FolderId,
    },
    FolderUnloadTabs {
        folder_id: FolderId,
    },
    FolderReorder {
        folder_id: FolderId,
        target_index: usize,
        parent_folder_id: Option<FolderId>,
    },
    NotificationDismiss {
        notification_id: NotificationId,
    },
    SplitAdd {
        tab_id: TabId,
        direction: SplitDirection,
    },
    PanelToggle {
        panel_id: SidePanelId,
    },
    PanelOpen {
        panel_id: SidePanelId,
        focus: bool,
    },
    PanelClose {
        panel_id: SidePanelId,
    },
    PanelSetLayout {
        panel_id: SidePanelId,
        layout: SidePanelLayout,
    },
    PanelSetSide {
        panel_id: SidePanelId,
        side: SidePanelSide,
    },
    PanelSetWidth {
        panel_id: SidePanelId,
        width: f32,
    },
    PanelResetWidth {
        panel_id: SidePanelId,
    },
    AgentToggle,
    AgentAsk,
    AgentSend {
        conversation_id: Option<ConversationId>,
        agent_id: Option<AgentId>,
        prompt: String,
    },
    AgentSendWithFiles {
        conversation_id: Option<ConversationId>,
        agent_id: Option<AgentId>,
        prompt: String,
        files: Vec<String>,
    },
    AgentStop {
        conversation_id: Option<ConversationId>,
    },
    AgentNew {
        tab_id: Option<TabId>,
        agent_id: Option<AgentId>,
    },
    AgentSelect {
        agent_id: Option<AgentId>,
    },
    AgentSelectAndOpen {
        agent_id: AgentId,
    },
    AgentCycle {
        direction: i8,
    },
    AgentModel {
        agent_id: Option<AgentId>,
        model_id: Option<ModelId>,
    },
    AgentSetEffort {
        agent_id: Option<AgentId>,
        effort: Option<ModelEffort>,
    },
    AgentSetContext {
        agent_id: Option<AgentId>,
        context_id: String,
    },
    AgentConfirm {
        conversation_id: ConversationId,
        step_id: StepId,
        allow: bool,
    },
    AgentSwitchConversation {
        conversation_id: ConversationId,
    },
    AgentMarkSeen {
        conversation_id: ConversationId,
    },
    AgentOpenInstructions,
    AgentInstructionAdd,
    AgentInstructionUpdate {
        id: InstructionId,
        enabled: Option<bool>,
        title: Option<String>,
        text: Option<String>,
    },
    AgentInstructionRemove {
        id: InstructionId,
    },
    AgentInstructionSetFile {
        id: InstructionId,
        file: Option<InstructionAttachment>,
    },
    AgentSummarizeCaptcha {
        tab_id: Option<TabId>,
    },
    AgentResumeCaptcha {
        tab_id: Option<TabId>,
    },
    AgentLog {
        tab_id: Option<TabId>,
    },
    AgentList,
    /// Re-scans installed coding agent CLIs and refreshes model catalogs.
    AgentRefresh,
    /// Dismisses a conversation from the cross-window Agents roster.
    AgentDismiss {
        conversation_id: ConversationId,
    },
    /// Writes `@name` tokens for `tab_ids` (the active tab when empty) into the agent composer
    /// (`Documentation/TabMentions.md`).
    AgentMention {
        tab_ids: Vec<TabId>,
    },
    /// Starts the screen region picker to capture and attach a cropped screenshot to the Agent composer.
    AgentCaptureRegion {
        tab_id: Option<TabId>,
    },
    /// Populates a rich sample agent conversation on the active tab for UI inspection.
    DebugSampleAgent,
    /// Toggles AgentServer between Running and Stopped so the service-down state can be inspected.
    DebugToggleAgentService,
    WebChatToggle,
    WebChatSelectSite {
        site_id: ChatSiteId,
    },
    WebChatAddSite {
        name: Option<String>,
        url: String,
    },
    WebChatRemoveSite {
        site_id: ChatSiteId,
    },
    WebChatReload {
        site_id: Option<ChatSiteId>,
    },
    WebChatNewChat {
        site_id: Option<ChatSiteId>,
    },
    WebChatOpenInTab {
        site_id: Option<ChatSiteId>,
    },
    WebChatSetDictating {
        listening: bool,
    },
    WebChatAsk {
        site_id: ChatSiteId,
        prompt: String,
    },
    WebChatAskRun {
        request: Box<crate::webchat::WebChatAskRequest>,
    },
    WebChatSetLanguage {
        code: String,
    },
    WebChatAskPrepared {
        token: String,
        prompt_id: String,
        send: bool,
    },
    WebChatPickImageChosen {
        tab_id: Option<TabId>,
        mark: String,
        site_id: Option<ChatSiteId>,
        all: bool,
    },
    /// Attach dropped local file(s) or an image payload to a Web Chat site's message box.
    WebChatAttach {
        site_id: Option<ChatSiteId>,
        paths: Vec<std::path::PathBuf>,
        image: Option<Box<crate::webchat::WebChatImageAttachment>>,
    },
    /// Deliver dropped plain text or link(s) to a Web Chat site's page (falling through to the page / composer).
    WebChatDropData {
        site_id: Option<ChatSiteId>,
        text: Option<String>,
        urls: Vec<String>,
        title: Option<String>,
        local_x: Option<f32>,
        local_y: Option<f32>,
    },
    /// Switch the active Web Chat account (enables container isolation for that account).
    WebChatAccountSelect {
        account_id: String,
    },
    /// Add a new isolated Web Chat account and switch to it.
    WebChatAccountAdd {
        name: Option<String>,
    },
    /// Remove a Web Chat account (must leave at least one account).
    WebChatAccountRemove {
        account_id: String,
    },
    /// Toggle whether Web Chat shares regular browsing cookies instead of using an account container.
    WebChatAccountSetSameAsBrowser {
        enabled: bool,
    },
    ThemeSet {
        scheme: Option<ThemeScheme>,
        overrides: Option<ThemeOverrides>,
    },
    ThemeSetSystemDark {
        prefers_dark: bool,
    },
    /// Whether websites are asked for their light or their dark design, or for the one Zendia has (`System`).
    ThemeSetWebsites {
        scheme: ThemeScheme,
    },
    LayoutSetToolbarLayout {
        layout: ToolbarLayout,
    },
    LayoutSetCompactMode {
        enabled: bool,
    },
    SidebarToggleExpanded,
    SidebarSetExpanded {
        expanded: bool,
    },
    SidebarSetPinnedCollapsed {
        space_id: SpaceId,
        collapsed: Option<bool>,
    },
    SidebarSetSide {
        side: SidebarSide,
    },
    SidebarSetWidth {
        width: f32,
    },
    /// Cycles sample InputServer events (mode, pending keys, which-key) in the stub backend.
    DebugCycleInputState,
    // Menu, vim mode, zoom, dialog, and page context menu commands.
    VimSetEnabled {
        enabled: bool,
    },
    ZoomIn {
        tab_id: Option<TabId>,
    },
    ZoomOut {
        tab_id: Option<TabId>,
    },
    ZoomReset {
        tab_id: Option<TabId>,
    },
    MenuAppToggle,
    AppAbout,
    AppCheckUpdates,
    AppDownloadUpdate,
    AppRestartToUpdate,
    AppDismissUpdatePrompt,
    AppSetUpdateStatus {
        status: crate::menus::AboutUpdateStatus,
    },
    ProfileManagerOpen,
    ProfileManagerClose,
    /// Opens the card a new profile is named in.
    ProfileNameNew,
    /// Makes a profile and opens it, or opens the one that has this name already.
    ProfileCreate {
        /// Empty for a numbered one.
        name: String,
        symbol: Option<crate::profiles::look::ProfileSymbol>,
        colour: Option<crate::profiles::look::ProfileColour>,
        directory: Option<String>,
    },
    ProfileEdit {
        profile_id: String,
        name: Option<String>,
        symbol: Option<crate::profiles::look::ProfileSymbol>,
        colour: Option<crate::profiles::look::ProfileColour>,
    },
    ProfileDelete {
        profile_id: String,
        delete_files: bool,
    },
    ProfileSetDefault {
        profile_id: String,
    },
    ProfileSetAskAtStartup {
        enabled: bool,
    },
    /// Copies something from the profile this new one was made from.
    ProfileCopy {
        item: crate::profiles::copy::ProfileItem,
    },
    ProfileLaunch {
        profile_id: String,
    },
    ClearDataDialogOpen {
        mode: crate::privacy::ClearDataDialogMode,
        from_settings: bool,
    },
    ClearDataDialogClose,
    ClearDataSetTimeSpan {
        time_span: crate::privacy::ClearTimeSpan,
    },
    ClearDataToggleItem {
        item: crate::privacy::ClearDataItem,
        checked: bool,
    },
    ClearDataConfirm,
    PrivacyRefreshEngineSettings,
    PrivacySetGlobalPrivacyControl {
        enabled: bool,
    },
    PrivacySetContentBlockerEnabled {
        enabled: bool,
    },
    PrivacySetContentBlockerForSite {
        site: String,
        enabled: bool,
    },
    PrivacyContentBlockerClearExceptions,
    PrivacySetDoh {
        mode: Option<crate::privacy::DohMode>,
        provider: Option<crate::privacy::DohProvider>,
        custom_uri: Option<String>,
        custom_type: Option<crate::privacy::EngineDnsType>,
        dnssec: Option<bool>,
    },
    PrivacyDohExceptionAdd {
        host: String,
    },
    PrivacyDohExceptionRemove {
        host: String,
    },
    PrivacyCookieExceptionSet {
        host: String,
        policy: crate::privacy::CookieExceptionPolicy,
    },
    PrivacyCookieExceptionRemove {
        host: String,
    },
    PrivacyCookieExceptionsClear,
    PrivacySetHttpsOnly {
        mode: crate::privacy::HttpsOnlyMode,
    },
    PrivacyHttpsOnlyExceptionAdd {
        host: String,
    },
    PrivacyHttpsOnlyExceptionRemove {
        host: String,
    },
    PrivacyCertificatesOpen,
    PrivacyCertificatesClose,
    AppQuit,
    /// Quit invoked from the keyboard shortcut (`Ctrl+Q` / `Cmd+Q`), subject to `browser.warnOnQuitShortcut`.
    AppQuitShortcut,
    /// Records that `window_id` gained OS focus.
    WindowFocus {
        window_id: WindowId,
    },
    /// Reopens a recently closed normal window (`index` defaults to the most recent, `0`).
    WindowReopenClosed {
        index: Option<usize>,
    },
    /// Reopens all recently closed normal windows.
    WindowReopenAllClosed,
    /// Answers an open close-tabs / quit confirmation dialog.
    CloseWarningAnswer {
        action: crate::windows::CloseWarningAction,
        ask_again: bool,
    },
    /// Opens a link URL in a new browser window (blank/unsynced by default, matching Zen).
    PageOpenLinkInNewWindow {
        url: String,
    },
    /// Opens a link URL in a new Private browsing window.
    PageOpenLinkInPrivateWindow {
        url: String,
    },
    PageInspectElement {
        tab_id: Option<TabId>,
    },
    /// Copies the right-clicked image's pixels to the clipboard.
    PageCopyImage {
        tab_id: Option<TabId>,
    },
    PageUndo {
        tab_id: Option<TabId>,
    },
    PageRedo {
        tab_id: Option<TabId>,
    },
    PageCopyLinkToHighlight {
        tab_id: Option<TabId>,
    },
    PageLookUp {
        tab_id: Option<TabId>,
        text: Option<String>,
    },
    PageSearchSelectedText {
        tab_id: Option<TabId>,
        query: String,
    },
    PageReportIssue {
        tab_id: Option<TabId>,
    },
    PageReportIssueSubmit {
        tab_id: Option<TabId>,
        website: String,
        description: String,
    },
    PageReportIssueClose,
    SearchSuggestionsFetch {
        query: String,
        filter: crate::address_bar::AddressBarFilter,
    },
    SearchSuggestionsClear,
    SearchEngineAddCustom {
        name: String,
        search_url: String,
        suggestions_url: Option<String>,
        make_default: bool,
    },
    HelpShortcuts,
    HelpReleaseNotes,
    PageCut {
        tab_id: Option<TabId>,
    },
    PageCopy {
        tab_id: Option<TabId>,
    },
    PagePaste {
        tab_id: Option<TabId>,
        match_style: bool,
    },
    PageSelectAll {
        tab_id: Option<TabId>,
    },
    PageCopyLink {
        url: String,
    },
    PageOpenLinkInNewTab {
        tab_id: Option<TabId>,
        url: String,
        activate: bool,
    },
    PageViewSource {
        tab_id: Option<TabId>,
    },
    PageReplaceMisspelling {
        tab_id: Option<TabId>,
        replacement: String,
    },
    PageIgnoreMisspelling {
        tab_id: Option<TabId>,
        word: String,
    },
    PageLearnMisspelling {
        tab_id: Option<TabId>,
        word: String,
    },
    MediaContextAction {
        tab_id: Option<TabId>,
        action: MediaAction,
    },
    PageSelectDropdownChoose {
        tab_id: Option<TabId>,
        item_id: Option<u32>,
    },
    /// Shows the given tabs side by side in one split group, taking them out of any other group.
    SplitTabs {
        tab_ids: Vec<TabId>,
        direction: SplitDirection,
    },
    /// Opens a new tab and splits it with the active tab.
    SplitNewEmpty,
    /// Opens `url` in a new tab split with `tab_id` (the active tab by default) on `zone`'s edge (`Right` by default).
    SplitOpenUrl {
        tab_id: Option<TabId>,
        url: String,
        zone: Option<DropZone>,
    },
    /// Drops `tab_id` on one side of the pane showing `target_tab_id`.
    SplitDrop {
        tab_id: TabId,
        target_tab_id: TabId,
        zone: DropZone,
    },
    SplitRemoveTab {
        tab_id: TabId,
    },
    /// Dissolves a group (the active one by default); its tabs become separate tabs again.
    SplitUnsplit {
        group_id: Option<SplitGroupId>,
    },
    SplitSetLayout {
        group_id: Option<SplitGroupId>,
        direction: SplitDirection,
    },
    SplitResize {
        group_id: SplitGroupId,
        ratios: Vec<f32>,
    },
    GlanceOpen {
        url: String,
        parent_tab_id: Option<TabId>,
        /// The link the card grows out of, as fractions of the parent's page; the last link pressed on it when unset.
        origin: Option<crate::split::GlanceOrigin>,
    },
    /// Closes the shown Glance. `has_focused` is set for an `<Esc>` typed while a field of the page had the focus: the
    /// first one only asks for confirmation.
    GlanceClose {
        has_focused: bool,
    },
    /// Ends the close button's confirmation, three seconds after it started.
    GlanceCancelConfirm,
    /// Turns the Glance page into a normal tab next to its parent and shows it.
    GlanceExpand,
    /// Splits the Glance page with its parent.
    GlanceSplit,
    ToastShow {
        message: String,
        timeout_ms: Option<u64>,
        action_label: Option<String>,
        action_command: Option<String>,
    },
    ToastDismiss {
        toast_id: ToastId,
    },
    MediaSessionControl {
        session_id: MediaSessionId,
        control: MediaControl,
    },
    /// Toggle Picture-in-Picture for the active tab (or `tab_id` when given), optionally targeting `video_ref`.
    PipToggle {
        tab_id: Option<TabId>,
        video_ref: Option<u64>,
    },
    /// Return the active Picture-in-Picture video to its tab (switching space and focusing the window).
    PipBackToTab,
    /// Exit active DOM/page fullscreen, pointer lock, or browser fullscreen (`F11`).
    FullscreenExit,
    /// Exit active DOM/page fullscreen, returning to F11 browser fullscreen if it was previously active.
    FullscreenExitDom,
    /// Exit active pointer lock (`Esc`).
    PointerLockExit,
    /// Close the active Picture-in-Picture window (`keep_playing: false` pauses the video).
    PipClose {
        keep_playing: bool,
    },
    /// Control playback, seek, volume, speed, captions or fullscreen inside the Picture-in-Picture window.
    PipControl {
        action: crate::pip::PipControlAction,
    },
    LayoutSetCompactHide {
        hide: CompactHide,
    },
    LayoutCompactRevealSidebar,
    LayoutSetTabSwitchMotion {
        enabled: bool,
    },
    /// Starts a sample download so the download animation can be seen without the engine reporting downloads.
    DebugSampleDownload,
    /// Starts sample media in a background tab so the media controls can be seen without the engine reporting media.
    DebugSampleMedia,
    /// Configures how the vim statusline rests after activity settles (`always`, `shrink`, `never`).
    StatuslineSetShow {
        show: StatuslineShow,
    },
    /// Chooses the character that shows the vim mode.
    StatuslineSetMascot {
        mascot: Mascot,
    },
    /// Sets what the window's colour goes by while vim mode is on.
    VimSetWindowColour {
        colour: VimWindowColour,
    },
    /// Enables or disables showing the vim mode indicator (`zendia.statusline.enabled`).
    StatuslineSetEnabled {
        enabled: bool,
    },
    /// Shows a short transient announcement beside the vim mode indicator.
    StatuslineAnnounce {
        message: String,
        timeout_ms: Option<u64>,
    },
    /// Clears any active statusline announcement immediately.
    StatuslineClearAnnouncement,
    /// Opens the all-keymaps which-key popup for the active vim mode (`<leader>?`).
    WhichKeyShowAll,
    /// Steps back one prefix token in the active which-key popup (`BS back`), hiding it when empty.
    WhichKeyBack,
    /// Dismisses the active which-key popup.
    WhichKeyHide,
    /// Focuses the sidebar explorer in vim mode.
    ExplorerOpen,
    ExplorerClose,
    ExplorerMove {
        direction: FocusDirection,
        count: Option<u32>,
    },
    ExplorerSelect {
        range: bool,
    },
    ExplorerActivate,
    ExplorerPick,
    FocusHintInput {
        key: String,
    },
    FocusHintCancel,
    /// Focuses toolbar buttons and the address bar in vim mode.
    ToolbarFocusOpen,
    ToolbarFocusClose,
    ToolbarFocusMove {
        direction: FocusDirection,
        count: Option<u32>,
    },
    ToolbarFocusActivate,
    /// Enters window mode over split panes in vim mode.
    WindowModeOpen,
    WindowModeClose,
    WindowModeFocusPane {
        pane: usize,
    },
    WindowModeMovePane {
        direction: PaneDirection,
    },
    WindowModeCarryToggle,
    WindowModeDrop,
    /// Opens a Zendia picker modal by built-in name (e.g. `"tabs"`, `"agents"`) or registered request id.
    PickerOpen {
        name: Option<String>,
        request_id: Option<PickerRequestId>,
    },
    /// Chooses an item in the active picker and runs its associated command.
    PickerChoose {
        request_id: Option<PickerRequestId>,
        item_id: String,
    },
    /// Dismisses the active picker modal without choosing an item.
    PickerClose {
        request_id: Option<PickerRequestId>,
    },
    /// Opens the library, or closes it when it is open on `section` (or on any section when `section` is `None`).
    LibraryToggle {
        section: Option<LibrarySection>,
    },
    /// Opens the library on `section`, or on the section it last showed.
    LibraryOpen {
        section: Option<LibrarySection>,
    },
    /// Closes the library.
    LibraryClose,
    /// Reports whether the library panel holds keyboard focus, switching Vim mode between LIBRARY and NORMAL.
    LibraryFocusSet {
        focused: bool,
    },
    /// Opens a history visit in the current tab or a new (foreground or background) tab.
    HistoryOpen {
        entry_id: Option<HistoryEntryId>,
        url: Option<String>,
        new_tab: bool,
        in_background: bool,
    },
    /// Removes a single entry from browsing history.
    HistoryDelete {
        entry_id: HistoryEntryId,
    },
    /// Forgets all history entries and site data for a host.
    HistoryForgetSite {
        host: String,
    },
    /// Asks before `HistoryForgetSite`.
    HistoryForgetSiteAsk {
        host: String,
    },
    /// Clears browsing history entries within `range` (defaults to all history).
    HistoryClear {
        range: HistoryClearRange,
    },
    /// Asks before `HistoryClear`.
    HistoryClearAsk {
        range: HistoryClearRange,
    },
    /// Clears the visits from `since_unix` to `until_unix`, both included, and nothing else.
    HistoryClearBetween {
        since_unix: u64,
        until_unix: u64,
    },
    /// Clears browsing history entries recorded on a single local day, counted in days since 1970-01-01.
    HistoryClearDay {
        day_index: i64,
    },
    /// Copies a history entry's URL to the clipboard.
    HistoryCopyUrl {
        entry_id: HistoryEntryId,
    },
    /// Creates a new workspace with an optional name and icon.
    SpaceCreate {
        name: Option<String>,
        icon: Option<String>,
    },
    /// Renames a workspace.
    SpaceRename {
        space_id: SpaceId,
        name: String,
    },
    /// Starts inline renaming of a workspace card in the library.
    SpaceStartRename {
        space_id: SpaceId,
    },
    /// Updates or clears a workspace's icon.
    SpaceSetIcon {
        space_id: SpaceId,
        icon: String,
    },
    /// Opens the icon picker for a workspace in the library.
    SpaceStartIconPicker {
        space_id: SpaceId,
    },
    /// Opens the theme picker for a workspace (placeholder until Phase 11).
    SpaceOpenThemePicker {
        space_id: SpaceId,
    },
    /// Reorders a workspace to another index.
    SpaceReorder {
        space_id: SpaceId,
        index: usize,
    },
    /// Deletes a workspace and moves its tabs to another space.
    SpaceDelete {
        space_id: SpaceId,
    },
    /// Unloads tabs in a workspace.
    SpaceUnload {
        space_id: SpaceId,
    },
    /// Unloads tabs in every other workspace.
    SpaceUnloadOthers {
        space_id: SpaceId,
    },
    /// Switches to a tab's workspace, activates the tab, and closes the library.
    SpaceOpenTab {
        tab_id: TabId,
    },
    /// Adds a URL space routing rule.
    SpaceRoutingAdd {
        match_type: RouteMatchType,
        pattern: String,
        target: RouteTarget,
    },
    /// Updates an existing URL space routing rule.
    SpaceRoutingUpdate {
        rule_id: SpaceRouteId,
        match_type: RouteMatchType,
        pattern: String,
        target: RouteTarget,
    },
    /// Deletes a URL space routing rule.
    SpaceRoutingDelete {
        rule_id: SpaceRouteId,
    },
    /// Reorders a URL space routing rule to another priority index.
    SpaceRoutingReorder {
        rule_id: SpaceRouteId,
        index: usize,
    },
    /// Sets the default destination for externally opened links.
    SpaceRoutingSetDefaultExternal {
        target: RouteTarget,
    },
    /// Opens the edit form for a space routing rule in the library.
    SpaceRoutingStartEdit {
        rule_id: SpaceRouteId,
    },
    /// Creates a space routing rule for a tab's domain and opens Space routing.
    SpaceRoutingAddDomain {
        tab_id: Option<TabId>,
    },
    /// Adds a download by URL, optionally specifying target folder, filename, and whether to start immediately.
    DownloadAdd {
        url: String,
        folder: Option<String>,
        filename: Option<String>,
        start: bool,
    },
    /// Adds a download initiated from a page link, image, or Hub offer.
    DownloadAddFromPage {
        tab_id: Option<TabId>,
        url: String,
        referrer: Option<String>,
        suggested_filename: Option<String>,
        cookie_header: Option<String>,
        user_agent: Option<String>,
        is_private: bool,
        save_as: bool,
    },
    /// Opens the floating "Download URL..." prompt in the active window.
    DownloadPromptUrl,
    /// Opens a completed download (or toggles open-when-done if still in progress).
    DownloadOpen {
        download_id: DownloadId,
    },
    /// Reveals a completed download in its containing folder.
    DownloadShowInFolder {
        download_id: DownloadId,
    },
    /// Pauses an in-progress download.
    DownloadPause {
        download_id: DownloadId,
    },
    /// Resumes a paused download.
    DownloadResume {
        download_id: DownloadId,
    },
    /// Retries a failed or cancelled download.
    DownloadRetry {
        download_id: DownloadId,
    },
    /// Cancels an active or paused download.
    DownloadCancel {
        download_id: DownloadId,
    },
    /// Removes one download entry from the library list.
    DownloadRemove {
        download_id: DownloadId,
    },
    /// Clears all finished (completed, failed, and cancelled) downloads from the library list.
    DownloadClearFinished,
    /// Copies a download's source URL to the clipboard.
    DownloadCopyLink {
        download_id: DownloadId,
    },
    /// Toggles opening an in-progress download as soon as it finishes.
    DownloadToggleOpenWhenDone {
        download_id: DownloadId,
    },
    /// Stops an endless/unknown-length stream and keeps all bytes received so far as a completed file.
    DownloadStopKeep {
        download_id: DownloadId,
    },
    /// Verifies a download's checksum (`MD5`, `SHA-1`, `SHA-256`, `SHA-512`, `CRC32`).
    DownloadVerify {
        download_id: DownloadId,
        algorithm: ChecksumAlgorithm,
        expected: Option<String>,
    },
    /// Sets the requested connection count (`1..=128`) for a download.
    DownloadSetConnections {
        download_id: DownloadId,
        connections: u32,
    },
    /// Sets or clears (`None`) the per-download bandwidth cap in bytes/sec.
    DownloadSetSpeedLimit {
        download_id: DownloadId,
        bytes_per_sec: Option<u64>,
    },
    /// Sets or clears (`None`) the global bandwidth cap across all downloads in bytes/sec.
    DownloadSetGlobalSpeedLimit {
        bytes_per_sec: Option<u64>,
    },
    /// Discards any stale partial `.zdl.part`/`.zdl.json` state and restarts the download cleanly from byte 0.
    DownloadStartOver {
        download_id: DownloadId,
    },
    /// Opens the Download Details popover anchored to `download_id`.
    DownloadOpenDetails {
        download_id: DownloadId,
    },
    /// Closes the Download Details popover.
    DownloadCloseDetails,
    /// Advances simulated stub downloads by one tick.
    DownloadTick,
    /// Open the add download dialog, optionally with an address, pattern or list.
    DownloadAddDialogOpen {
        input: Option<String>,
        mode: Option<String>,
    },
    /// Ask the server about the address in the add dialog, or expand its pattern or list.
    DownloadAddDialogProbe {
        input: String,
    },
    /// Add the download (or every download) shown in the add dialog.
    DownloadAddDialogConfirm {
        filename: Option<String>,
        folder: Option<String>,
        category: Option<String>,
        description: Option<String>,
        start: crate::downloads::add::StartWhen,
    },
    /// Answer the add dialog's duplicate question: number, resume, open or cancel.
    DownloadAddDialogDuplicate {
        choice: String,
    },
    /// Close the add download dialog.
    DownloadAddDialogClose,
    /// Add every address a pattern such as https://x/img[001-120].jpg makes.
    DownloadAddBatch {
        pattern: String,
        folder: Option<String>,
        start: crate::downloads::add::StartWhen,
    },
    /// Add every address found in a piece of text.
    DownloadAddList {
        text: String,
        folder: Option<String>,
        start: crate::downloads::add::StartWhen,
    },
    /// Import addresses from a text file or another download manager's export (.ef2).
    DownloadImportList {
        path: String,
    },
    /// Export every address in the list to a text file.
    DownloadExportList {
        path: String,
    },
    /// Opens the properties sheet of a download.
    DownloadPropertiesOpen {
        download_id: DownloadId,
    },
    /// Rename, move, describe, categorise a download or set its finish actions.
    DownloadPropertiesSave {
        download_id: DownloadId,
        properties: Box<crate::downloads::add::DownloadProperties>,
    },
    /// Remove a download from the list, and its file to the Trash if asked.
    DownloadDelete {
        download_id: DownloadId,
        with_file: bool,
    },
    /// Remove every finished download, and their files to the Trash if asked.
    DownloadDeleteCompleted {
        with_files: bool,
    },
    /// Add the same address again as a new download.
    DownloadRedownload {
        download_id: DownloadId,
    },
    /// Test a finished archive for errors.
    DownloadArchiveTest {
        download_id: DownloadId,
    },
    /// Extract a finished archive next to it.
    DownloadArchiveExtract {
        download_id: DownloadId,
    },
    /// Stop testing, repairing or extracting an archive.
    DownloadArchiveCancel {
        download_id: DownloadId,
    },
    /// Download the damaged parts of an archive again.
    DownloadArchiveRepair {
        download_id: DownloadId,
    },
    /// Clear an archive's status line.
    DownloadArchiveDismiss {
        download_id: DownloadId,
    },
    /// Open the sheet that asks for an archive's password.
    DownloadArchiveAskPassword {
        download_id: DownloadId,
    },
    /// Add the links in a text to the link grabber.
    DownloadGrabberAdd {
        text: String,
        source: Option<String>,
        /// List folders and site sets (an address the person gave); links gathered from a page are taken as they are.
        expand: bool,
    },
    /// Gather the links of the current page (or its selection, or its images) into the grabber.
    DownloadGrabberCollect {
        scope: Option<String>,
    },
    /// Tick or untick a link or a whole package.
    DownloadGrabberToggle {
        id: u64,
        checked: bool,
    },
    /// Show or hide a package's links.
    DownloadGrabberExpandPackage {
        id: u64,
        expanded: bool,
    },
    /// Rename a package (and its folder).
    DownloadGrabberRename {
        id: u64,
        name: String,
    },
    /// Remove a link or a package from the grabber.
    DownloadGrabberRemove {
        id: u64,
    },
    /// Remove everything from the link grabber.
    DownloadGrabberClear,
    /// Check the grabber's links again: name, size, online.
    DownloadGrabberLookUp,
    /// Download the ticked links, each package into its folder.
    DownloadGrabberStart {
        later: bool,
    },
    /// List the files inside a ZIP on a server.
    DownloadGrabberZipOpen {
        url: String,
    },
    /// Choose or unchoose a file inside the ZIP.
    DownloadGrabberZipToggle {
        index: u64,
    },
    /// Download only the chosen files from inside the ZIP.
    DownloadGrabberZipFetch,
    /// Close the list of files inside the ZIP.
    DownloadGrabberZipClose,
    /// Take or refuse a package a page sent with Click'n'Load.
    DownloadClickNLoadAnswer {
        id: u64,
        accept: bool,
    },
    /// Listen for Click'n'Load packages on 127.0.0.1:9666.
    DownloadPrefsSetClickNLoad {
        enabled: bool,
    },
    /// Set the link grabber's filters.
    DownloadGrabberSetFilters {
        filters: Box<crate::downloads::grabber::GrabFilters>,
    },
    /// Settings -> Downloads -> Automation: agents, and the aria2 RPC (its port and the web pages allowed to call it).
    DownloadPrefsSetOutside {
        prefs: Box<crate::download_prefs::OutsidePrefs>,
    },
    /// Make a new secret token for the aria2 RPC (the old one stops working).
    DownloadAria2NewSecret,
    /// Open the add-account sheet for a service.
    DownloadAccountsChoose {
        service: String,
    },
    /// Sign in by a code typed on the service's page.
    DownloadAccountsSignIn {
        service: String,
    },
    /// Add an account by its API token or key.
    DownloadAccountsAddToken {
        service: String,
        token: String,
    },
    /// Add a Mega-Debrid account by user name and password.
    DownloadAccountsSignInPassword {
        service: String,
        login: String,
        password: String,
    },
    /// Close the add-account sheet.
    DownloadAccountsCancelSignIn,
    /// Remove a debrid account (its sign-in leaves the keychain).
    DownloadAccountsRemove {
        id: u64,
    },
    /// Move an account up or down the order links go through.
    DownloadAccountsMove {
        id: u64,
        up: bool,
    },
    /// Check every account and its supported hosts again.
    DownloadAccountsRefresh,
    /// Turn debrid accounts and sending torrents to them on or off.
    DownloadPrefsSetAccounts {
        enabled: bool,
        torrents: bool,
    },
    /// Download a link from its host directly, not through a debrid account (or through it again).
    DownloadSetDirect {
        download_id: u64,
        direct: bool,
    },
    /// A gallery in the video panel: download only the first `limit` files (empty: all).
    DownloadVideoGalleryLimit {
        limit: Option<u64>,
    },
    /// Download the video under the pointer: the file it plays, else the page through yt-dlp.
    DownloadVideoButton,
    /// From the button's menu: download this quality of the video under the pointer (`all`: open the panel).
    DownloadVideoButtonPick {
        pick: String,
    },
    /// Hide the download button on the video under the pointer.
    DownloadVideoButtonHide,
    /// Open the video panel for an address: resolve it and pick a quality.
    DownloadVideoOpen {
        url: String,
    },
    /// Open the video panel from a video/audio element (skipping picture-gallery fallback, with optional page/referer).
    DownloadVideoOpenMedia {
        url: String,
        page_url: Option<String>,
        referer: Option<String>,
    },
    /// Pick a quality in the video panel.
    DownloadVideoPick {
        pick: String,
    },
    /// Choose one format from the table (empty: back to the pick).
    DownloadVideoFormat {
        format: Option<String>,
    },
    /// Tick or untick a playlist entry.
    DownloadVideoToggleEntry {
        index: u64,
    },
    /// Tick every playlist entry, or none.
    DownloadVideoTickAll {
        on: bool,
    },
    /// Show the whole playlist an address also names, or only its video.
    DownloadVideoWholePlaylist {
        on: bool,
    },
    /// Download what the video panel shows.
    DownloadVideoStart {
        later: bool,
    },
    /// Close the video panel.
    DownloadVideoClose,
    /// Look again for yt-dlp, ffmpeg, a JavaScript runtime, gallery-dl and 7-Zip.
    DownloadHelpersRefresh,
    /// Install or update a helper program.
    DownloadHelpersInstall {
        name: String,
        version: Option<String>,
    },
    /// Go back to the helper's previous version.
    DownloadHelpersRollBack {
        name: String,
    },
    /// Look for a newer yt-dlp.
    DownloadHelpersCheckUpdates,
    /// Use your own copy of a helper program (empty: Zendia's or the system's).
    DownloadHelpersSetOwn {
        name: String,
        path: Option<String>,
    },
    /// Change this video download's yt-dlp options.
    DownloadVideoSetOptions {
        options: Box<crate::downloads::video::VideoPanelOptions>,
    },
    /// Save the video defaults and helper choices.
    DownloadPrefsSetVideo {
        prefs: Box<crate::downloads::video::VideoPrefs>,
    },
    /// Try a password on an archive, and remember it if asked.
    DownloadArchivePassword {
        download_id: DownloadId,
        password: String,
        remember: bool,
    },
    /// Add a password to try on archives.
    DownloadArchiveAddPassword {
        password: String,
    },
    /// Remove every saved archive password.
    DownloadArchiveForgetPasswords,
    /// Save Settings -> Downloads -> Archives.
    DownloadPrefsSetArchives {
        prefs: Box<crate::downloads::archives::ArchivePrefs>,
    },
    /// Add (empty id) or update a queue, its schedule, quota and when-done action.
    DownloadQueueSave {
        queue: Box<crate::downloads::queues::Queue>,
    },
    /// Remove a queue; its downloads go to the main queue.
    DownloadQueueRemove {
        id: String,
    },
    /// Start a queue now.
    DownloadQueueStart {
        id: String,
    },
    /// Stop a queue and pause what it is downloading.
    DownloadQueueStop {
        id: String,
    },
    /// Move a download up (-1) or down (1) in its queue.
    DownloadQueueMoveItem {
        download_id: DownloadId,
        delta: i32,
    },
    /// Put downloads in a queue.
    DownloadQueueAssign {
        download_ids: Vec<u64>,
        queue_id: String,
    },
    /// Cancel the sleep, hibernate, shut down or quit counting down after a queue finished.
    DownloadPowerCancel,
    /// Replace duplicates, finish actions, categories and notification settings.
    DownloadPrefsSetGeneral {
        general: Box<crate::downloads::add::GeneralPrefs>,
    },
    /// Add (take) or dismiss the link the clipboard watcher offers.
    DownloadClipboardAnswer {
        take: bool,
    },
    /// Opens the torrent add dialog for a magnet link, a `.torrent` URL or a `.torrent` path, reading its metadata.
    DownloadTorrentOpen {
        source: String,
    },
    /// Adds the torrent in the add dialog: `files` to download (all when `None`), its `folder`, start `paused`,
    /// fetch in order (`sequential`), and new file names.
    DownloadTorrentConfirm {
        files: Option<Vec<usize>>,
        folder: Option<String>,
        paused: bool,
        sequential: bool,
        renames: Vec<(usize, String)>,
    },
    /// Closes the torrent add dialog without adding.
    DownloadTorrentDismiss,
    /// Changes which files of a torrent are downloaded.
    DownloadTorrentSetFiles {
        download_id: DownloadId,
        files: Vec<usize>,
    },
    /// Sets a torrent's own download and upload limits (bytes per second) and seeding ratio (thousandths).
    DownloadTorrentSetLimits {
        download_id: DownloadId,
        download_bps: Option<u32>,
        upload_bps: Option<u32>,
        ratio_limit_milli: Option<u32>,
    },
    /// Checks every piece of a torrent on disk again.
    DownloadTorrentRecheck {
        download_id: DownloadId,
    },
    /// Asks a torrent's trackers for peers now.
    DownloadTorrentAnnounce {
        download_id: DownloadId,
    },
    /// Shows live peers, trackers and pieces for a torrent (`None` stops).
    DownloadTorrentWatch {
        download_id: Option<DownloadId>,
    },
    /// Replaces the torrent session settings.
    DownloadPrefsSetTorrents {
        settings: Box<zendia_download_protocol::torrent::TorrentSettings>,
    },
    /// Fetches the blocklist and public tracker list again.
    DownloadTorrentRefreshLists,
    /// Adds (`id` 0) or updates an RSS feed.
    DownloadRssFeedSave {
        feed: Box<crate::downloads::rss::RssFeed>,
    },
    DownloadRssFeedRemove {
        id: u64,
    },
    /// Fetches one feed now, or every feed.
    DownloadRssFeedRefresh {
        id: Option<u64>,
    },
    /// Adds (`id` 0) or updates an RSS rule.
    DownloadRssRuleSave {
        rule: Box<crate::downloads::rss::RssRule>,
    },
    DownloadRssRuleRemove {
        id: u64,
    },
    /// Downloads one feed item by hand.
    DownloadRssTake {
        feed_id: u64,
        item_id: String,
    },
    /// Replaces the network preferences (proxy, DNS, adapter, kill switch, connection defaults).
    DownloadPrefsSetNetwork {
        network: Box<zendia_download_protocol::NetworkConfigSpec>,
    },
    /// Stores (or with `None` forgets) the manual proxy's password in the keychain.
    DownloadPrefsSetProxyPassword {
        password: Option<String>,
    },
    /// Replaces the rules for which page downloads the engine takes.
    DownloadPrefsSetCapture {
        capture: Box<crate::download_prefs::CaptureRules>,
    },
    /// Adds (`id` 0) or updates a site rule.
    DownloadSiteRuleSave {
        rule: Box<crate::download_prefs::SiteRule>,
    },
    DownloadSiteRuleRemove {
        id: u64,
    },
    /// Adds (`id` 0) or updates a site login; a `password` is stored in the keychain, `None` keeps the stored one.
    DownloadSiteLoginSave {
        login: Box<crate::download_prefs::SiteLogin>,
        password: Option<String>,
    },
    DownloadSiteLoginRemove {
        id: u64,
    },
    /// Asks DownloadServer for the network adapters and learned host limits.
    DownloadNetworkRefresh,
    /// Tests the saved DNS (`dns`) or proxy settings against `target` (a host name, or an address for the proxy).
    DownloadNetworkTest {
        dns: bool,
        target: Option<String>,
    },
    /// Forgets the learned connection limit of `host`, or of every host.
    DownloadHostLimitClear {
        host: Option<String>,
    },

    /// Turns the library's Media scan on or off (Zen's media opt-in).
    LibraryMediaSetEnabled {
        enabled: bool,
    },
    /// Rescans the library's Media items from folders and completed downloads.
    LibraryMediaRefresh,
    /// Opens the full-size media preview overlay on `media_id`.
    LibraryMediaPreviewOpen {
        media_id: LibraryMediaId,
    },
    /// Closes the full-size media preview overlay.
    LibraryMediaPreviewClose,
    /// Moves the open media preview by `delta` (`-1` previous, `+1` next).
    LibraryMediaPreviewStep {
        delta: i32,
    },
    /// Opens a media item in its external viewer.
    LibraryMediaOpen {
        media_id: LibraryMediaId,
    },
    /// Reveals a media item in its containing folder.
    LibraryMediaShowInFolder {
        media_id: LibraryMediaId,
    },
    /// Copies a media item to the clipboard.
    LibraryMediaCopy {
        media_id: LibraryMediaId,
    },
    /// Starts the page region picker overlay on the active or specified tab.
    RegionPick {
        tab_id: Option<TabId>,
    },
    /// Captures a chosen rectangle in page coordinates or the whole page.
    RegionCapture {
        tab_id: Option<TabId>,
        rect: Option<RegionRect>,
        whole_page: bool,
    },
    /// Cancels an active region pick without capturing.
    RegionCancel,
    /// Opens onboarding in the invoking window, where it was left.
    OnboardingOpen,
    /// Opens onboarding from the beginning.
    OnboardingRestart,
    /// Goes to a moment of onboarding.
    OnboardingGoto {
        moment: crate::onboarding::OnboardingMoment,
    },
    /// Sets the sites to pin when onboarding is over.
    OnboardingSetSites {
        urls: Vec<String>,
    },
    /// Uses a coding agent from now on, and gets it ready.
    OnboardingSetAgent {
        agent_id: String,
    },
    /// Everything's answered: pins the sites, and the browser is there behind the last moment.
    OnboardingFinish,
    /// Leaves onboarding, wherever it is.
    OnboardingClose,
    /// Adds a search engine (Settings → Search → Search Shortcuts): a name, a URL with `%s` for the terms, a keyword.
    SearchEngineAdd {
        name: String,
        search_url: String,
        keyword: String,
    },
    /// Removes a search engine (a built-in one comes back with `search.engines_restore_defaults`).
    SearchEngineRemove {
        name: String,
    },
    /// Sets an engine's keyword (empty: none). A keyword another engine uses is refused.
    SearchEngineSetKeyword {
        name: String,
        keyword: String,
    },
    /// Brings back removed built-in engines and their `@name` keywords.
    SearchEnginesRestoreDefaults,
    /// Changes one keyboard shortcut of the standard keymap (Settings → Keyboard Shortcuts): `keys` replaces its keys,
    /// an empty list clears it, `None` restores the default.
    ShortcutSet {
        id: String,
        keys: Option<Vec<String>>,
    },
    /// Restores every keyboard shortcut to its default.
    ShortcutsRestoreAll,
    /// Turns the Shield (uBlock Origin) on or off: off removes it, on installs it from addons.mozilla.org.
    ShieldSetEnabled {
        enabled: bool,
    },
    /// Starts importing bookmarks, history, and passwords from another browser (stub-logged).
    ImportStart {
        source_key: String,
        profile_id: Option<String>,
    },
    /// Requests the OS to make Zendia the default browser (stub-logged).
    ImportSetDefaultBrowser {
        enabled: bool,
    },
    /// Opens the sidebar space creation form.
    SpaceCreateFormOpen,
    /// Submits the sidebar space creation form with name, optional icon, profile, and appearance.
    SpaceCreateFormSubmit {
        name: String,
        icon: Option<String>,
        profile: Option<String>,
        appearance: Option<SpaceAppearance>,
    },
    /// Cancels and closes the sidebar space creation form.
    SpaceCreateFormCancel,
    /// Opens the gradient generator theme picker for `space_id` (or the active space).
    ThemePickerOpen {
        space_id: Option<SpaceId>,
    },
    /// Closes the gradient generator theme picker.
    ThemePickerClose,
    /// Updates a space's full gradient appearance configuration.
    SpaceAppearanceSet {
        space_id: Option<SpaceId>,
        appearance: SpaceAppearance,
    },
    /// Applies a predefined swatch preset `(page, index)` to a space.
    SpaceAppearanceApplyPreset {
        space_id: Option<SpaceId>,
        page: usize,
        index: usize,
    },
    /// Sets auto, light, or dark appearance scheme on a space and updates window scheme.
    SpaceAppearanceSetScheme {
        space_id: Option<SpaceId>,
        scheme: SpaceColorScheme,
    },
    /// Sets a space's gradient opacity intensity.
    SpaceAppearanceSetOpacity {
        space_id: Option<SpaceId>,
        opacity: f32,
    },
    /// Sets a space's texture kind and dial intensity.
    SpaceAppearanceSetTexture {
        space_id: Option<SpaceId>,
        kind: TextureKind,
        amount: f32,
    },
    /// Cycles the color harmony of a multi-dot space gradient.
    SpaceAppearanceCycleHarmony {
        space_id: Option<SpaceId>,
    },
    /// Resets a space's custom gradient dots back to the default theme.
    SpaceAppearanceReset {
        space_id: Option<SpaceId>,
    },
    /// Opens the share confirmation dialog for the current page, space, or folder.
    ShareOpen {
        tab_id: Option<TabId>,
        space_id: Option<SpaceId>,
        folder_id: Option<FolderId>,
    },
    /// Confirms sharing and copies the stub share link.
    ShareConfirm {
        display_name: String,
        dont_ask_again: bool,
        url: Option<String>,
        title: Option<String>,
    },
    /// Cancels and dismisses the share confirmation dialog.
    ShareCancel,
    /// Opens Zendia's native settings window, optionally on a specific group.
    SettingsOpen {
        group: Option<SettingsGroupId>,
    },
    /// Closes Zendia's native settings window.
    SettingsClose,
    /// Updates a Phase 13 profile setting by dotted key and string value.
    SettingsSet {
        key: String,
        value: String,
    },
    /// Resets settings in `group` back to defaults.
    SettingsResetGroup {
        group: SettingsGroupId,
    },
    /// Toggles an installed WebExtension between enabled and disabled.
    ExtensionToggle {
        extension_id: ExtensionId,
    },
    /// Explicitly enables or disables an installed WebExtension.
    ExtensionSetEnabled {
        extension_id: ExtensionId,
        enabled: bool,
    },
    /// Allows or forbids an extension in private windows (Firefox's "Run in Private Windows").
    ExtensionSetPrivateAllowed {
        extension_id: ExtensionId,
        allowed: bool,
    },
    /// Pins or unpins an extension's contributed toolbar button.
    ExtensionSetToolbarPinned {
        extension_id: ExtensionId,
        pinned: bool,
    },
    /// Triggers an installed WebExtension's toolbar action.
    ExtensionInvokeAction {
        extension_id: ExtensionId,
    },
    /// Triggers an installed WebExtension's toolbar action from the keyboard (enabling popup hint labels, `EXT-01`).
    ExtensionInvokeActionFromKeyboard {
        extension_id: ExtensionId,
    },
    /// Invokes a built-in uBlock Origin action (`EXT-06`).
    UblockInvoke {
        action: UblockAction,
    },
    /// Removes an installed WebExtension.
    ExtensionRemove {
        extension_id: ExtensionId,
    },
    /// Removes an extension the user already confirmed in the site panel's dialog, then opens its report page when
    /// `report` (the dialog's "Report this extension" box).
    ExtensionUninstall {
        extension_id: ExtensionId,
        report: bool,
    },
    /// Moves an extension's tile in the site panel one place up (`-1`) or down (`1`).
    ExtensionMove {
        extension_id: ExtensionId,
        delta: i32,
    },
    /// Opens the page that reports an extension to its store.
    ExtensionReport {
        extension_id: ExtensionId,
    },
    /// Sets whether an extension runs on the active page's site: always, only when its button is clicked, or never.
    ExtensionSetSiteAccess {
        extension_id: ExtensionId,
        choice: crate::site_rules::SiteChoice,
    },
    /// Sets whether an extension runs on `sites`, named as `site_rules::parse_sites` does. Without a `choice` they join
    /// its list: the sites it is kept off, or the only ones it runs on.
    ExtensionSetSiteRule {
        extension_id: ExtensionId,
        sites: Vec<String>,
        choice: Option<crate::site_rules::SiteChoice>,
    },
    /// Takes a site out of an extension's list.
    ExtensionRemoveSiteRule {
        extension_id: ExtensionId,
        site: String,
    },
    /// Runs an extension only on the sites in its list, or on every site but those.
    ExtensionSetOnlyListed {
        extension_id: ExtensionId,
        only_listed: bool,
    },
    /// Opens the sheet with the websites an extension may run on.
    ExtensionChooseSites {
        extension_id: ExtensionId,
    },
    /// Reloads an installed WebExtension.
    ExtensionReload {
        extension_id: ExtensionId,
    },
    /// Installs an unpacked directory or `.crx`/`.xpi`/`.zip` package from disk.
    ExtensionInstallPath {
        path: String,
    },
    /// Opens an installed WebExtension's options page in a new tab.
    ExtensionOpenOptions {
        extension_id: ExtensionId,
    },
    /// Answers a pending WebExtension install, permission, or removal prompt.
    ExtensionPromptAnswer {
        token: u64,
        accepted: bool,
    },
    /// Stops a running extension install.
    ExtensionInstallCancel {
        install_id: u64,
    },
    /// Tries a failed extension install again.
    ExtensionInstallRetry {
        install_id: u64,
    },
    /// Closes the install card. A failed install is given up.
    ExtensionInstallDismiss {
        install_id: u64,
    },
    /// Invokes an extension-registered page context menu item.
    ExtensionContextMenuClick {
        extension_id: ExtensionId,
        item_id: String,
        target_json: String,
    },
    /// Invokes a manifest-declared extension keyboard command.
    ExtensionInvokeCommand {
        extension_id: ExtensionId,
        name: String,
    },
    /// Opens or closes the extensions menu, which lists every installed extension.
    ExtensionsMenuToggle,
    /// Sets a background service's health state.
    ServiceSetState {
        service: ServiceId,
        status: ServiceStatus,
    },
    /// Cycles a background service through Running -> Restarting -> Stopped -> Running.
    ServiceCycleState {
        service: ServiceId,
    },
    /// Restarts a background service back to Running.
    ServiceRestart {
        service: ServiceId,
    },
    /// Agent page-access action: inspects visible controls and document state (`agent.observe`).
    AgentObserve {
        tab_id: Option<TabId>,
    },
    /// Agent page-access action: performs an element interaction (`agent.act`).
    AgentAct {
        tab_id: Option<TabId>,
        action: Option<String>,
    },
    /// Agent page-access action: extracts structured text from the page (`agent.extract`).
    AgentExtract {
        tab_id: Option<TabId>,
        selector: Option<String>,
    },
    /// Agent page-access action: fetches a resource in page context (`agent.fetch`).
    AgentFetch {
        url: Option<String>,
    },
    /// Agent harness version query (`agent.version`).
    AgentVersion,
    /// The vim key engine's own commands: modes, pending keys, scrolling and field edits.
    Vim(crate::vim_keys::VimCommand),
    /// Tab, space and page actions of the vim profile.
    Tabs(crate::tab_actions::TabAction),
    /// Split view and window mode actions of the vim profile.
    Splits(crate::split_actions::SplitAction),
    /// Explorer, toolbar and library chrome-mode actions of the vim profile.
    Chrome(crate::chrome_actions::ChromeAction),
    /// Yank ring and WebChat vim actions.
    YankWebChat(crate::yank_webchat_actions::YankWebChatAction),
    /// Page-DOM vim actions routed through the Automation World (visual, hints, inputs, challenges).
    Page(crate::page_actions::PageAction),
    /// Developer tools, Task Manager, compositor layers, and crash report actions.
    DevTools(crate::devtools::DevToolsAction),
    /// Reader View typography, colour schemes, Read Aloud (Narrate), and Simplify Page actions.
    Reader(crate::reader::ReaderAction),
    /// Open the browser data import dialog (optionally preselecting a browser key).
    ImportOpen {
        source_key: Option<String>,
    },
    /// Close the browser data import dialog.
    ImportClose,
    /// Rescan installed browser profiles available for import.
    ImportRefresh,
    /// Select a source browser and optional profile in the import dialog.
    ImportSelectSource {
        source_key: String,
        profile_id: Option<String>,
    },
    /// Toggle a resource category (bookmarks, history, passwords, spaces) in the import dialog.
    ImportToggleResource {
        resource: crate::import::ImportResourceKind,
        enabled: bool,
    },
    /// Import bookmarks from an HTML/JSON file or passwords from a CSV file.
    ImportFile {
        kind: crate::import::ImportFileKind,
        path: String,
    },
    /// Query whether Zendia is currently the operating system's default web browser.
    DefaultBrowserCheck,
    /// Register Zendia as the operating system's default web browser.
    DefaultBrowserSet,
    /// Close the startup default browser prompt, optionally disabling future startup checks.
    DefaultBrowserDismissPrompt {
        dont_ask_again: bool,
    },
    /// Open the "Make Zendia your default browser?" glass prompt.
    DefaultBrowserShowPrompt,
    /// Enable or disable checking spelling as you type (`layout.spellcheckDefault`).
    SpellCheckSetEnabled {
        enabled: bool,
    },
    /// Toggle or set a spell-checking dictionary language (BCP-47 tag such as `en-US`).
    SpellCheckToggleLanguage {
        language: String,
        enabled: Option<bool>,
    },
    /// Add a word to the profile's personal spell-checking dictionary (`persdict.dat`).
    SpellCheckLearn {
        word: String,
    },
    /// Remove a word from the profile's personal spell-checking dictionary (`persdict.dat`).
    SpellCheckUnlearn {
        word: String,
    },
    /// Rescan system and profile directories for Hunspell dictionaries.
    SpellCheckRefreshDictionaries,
    /// Enable or disable playback of DRM-controlled content (`media.eme.enabled`).
    DrmSetEnabled {
        enabled: bool,
    },
    /// Set Widevine CDM activation mode (`Always Activate` / `Never Activate`).
    DrmSetActivation {
        activation: crate::drm::WidevineActivation,
    },
    /// Enable or disable automatic Widevine CDM updates.
    DrmSetAutoUpdate {
        enabled: bool,
    },
    /// Manually check Google's component updater for a newer Widevine CDM package.
    DrmCheckUpdates,
    /// User clicked "Enable DRM" on a tab's DRM notification bar.
    DrmEnableFromBar {
        tab_id: TabId,
    },
    /// Dismiss a tab's DRM notification bar.
    DrmDismissBar {
        tab_id: TabId,
    },
    /// Reload a tab after the Widevine CDM crashed.
    DrmReloadAfterCrash {
        tab_id: TabId,
    },
    /// Open the "Learn more" documentation page for DRM content.
    DrmOpenLearnMore,
    /// Full-page translation action (panel open/close, translate, show original, automatic lists, offline packs).
    Translation(crate::translation::TranslationAction),
    /// Sign in with a Firefox (Mozilla) account via Phase 1 OAuth WebChannel.
    AccountSignIn {
        entrypoint: Option<String>,
    },
    /// Sign out of the connected Firefox account and optionally delete local synced data.
    AccountSignOut {
        delete_local_data: bool,
    },
    /// Re-authenticate an expired Firefox account session.
    AccountReconnect,
    /// Open Mozilla account management settings in a tab.
    AccountManage,
    /// Toggle the Account & Sync toolbar popover.
    AccountOpenMenu,
    /// Confirm or cancel linking/merging a different Firefox account (`fxaccounts:can_link_account`).
    AccountConfirmLink {
        request_id: u64,
        allow: bool,
    },
    /// Run a full Sync cycle immediately.
    SyncNow,
    /// Stop syncing this device while keeping the Mozilla account signed in.
    SyncDisconnect,
    /// Turn on Sync for the signed-in account (or start sign-in).
    SyncTurnOn,
    /// Open the sign-out confirmation dialog.
    SyncPromptSignOut,
    /// Open the disconnect confirmation dialog.
    SyncPromptDisconnect,
    /// Update enabled Sync engines (omitted fields keep their current value).
    SyncSetEngines {
        bookmarks: Option<bool>,
        history: Option<bool>,
        passwords: Option<bool>,
        addons: Option<bool>,
        prefs: Option<bool>,
        tabs: Option<bool>,
        spaces: Option<bool>,
        spaces_normal_tabs: Option<bool>,
        addresses: Option<bool>,
        creditcards: Option<bool>,
    },
    /// Rename this computer on the Firefox account.
    SyncSetDeviceName {
        name: String,
    },
    /// Open connected devices management on the Mozilla account.
    SyncManageDevices,
    /// Refresh connected devices from FxA.
    SyncRefreshDevices,
    /// Confirm or decline deleting a space that was deleted remotely on another device.
    SyncConfirmRemoteSpaceDelete {
        space_uuid: String,
        delete: bool,
    },
    /// Restart the sandboxed `zendia-sync-server` process.
    SyncRestartService,
    /// Send a tab or link to another device (`device_id: None` sends to all devices).
    TabSendToDevice {
        tab_id: Option<TabId>,
        url: Option<String>,
        title: Option<String>,
        device_id: Option<String>,
    },
    /// Request closing an open tab on another connected device (`close-uri/v1`).
    TabCloseOnDevice {
        device_id: String,
        url: String,
    },
    /// Open the Library on the Synced Tabs section.
    SyncedTabsOpen,
    /// Toggle the floating Background Tabs view (`Ctrl+Shift+B`).
    BackgroundTabsToggle,
    /// Open the floating Background Tabs view, optionally focused on one tab or lane.
    BackgroundTabsOpen {
        select_tab: Option<TabId>,
        scope: Option<crate::background_tabs::BackgroundTabsScope>,
        collapse_rail: bool,
    },
    /// Dismiss the floating Background Tabs view.
    BackgroundTabsClose,
    /// Create a user-owned Background Tab outside the main tab list.
    BackgroundTabNew {
        url: Option<String>,
        open_ui: bool,
    },
    /// Promote a Background Tab into the current Space's main tab list and activate it.
    BackgroundTabPromote {
        tab_id: TabId,
    },
    /// Move a main tab (or active tab) off the sidebar into `My Background Tabs`.
    BackgroundTabDemote {
        tab_id: Option<TabId>,
    },
    /// Toggle whether a Background Tab is explicitly pinned to persist across window closes and restarts.
    BackgroundTabTogglePin {
        tab_id: TabId,
    },
    /// Unload a Background Tab to free RAM while keeping it parked in Background Tabs.
    BackgroundTabSleep {
        tab_id: TabId,
    },
    /// Wake a sleeping Background Tab in place without activating it in the main viewport.
    BackgroundTabWake {
        tab_id: TabId,
    },
    /// Close a specific Background Tab without disturbing the main tab strip.
    BackgroundTabClose {
        tab_id: TabId,
    },
    /// Close all Background Tabs belonging to one agent conversation.
    BackgroundTabsCloseAgentRun {
        conversation_id: ConversationId,
    },
    /// Close all Background Tabs belonging to finished or ended agent runs.
    BackgroundTabsCloseFinishedAgents,
    /// Extension point for commands registered by modules or not yet promoted to a typed variant.
    Custom {
        name: String,
        args: Vec<(String, String)>,
    },
}

/// Parses a JSON-valued argument (structured settings such as a site rule).
/// Reads `now`, `later` or `queue:<id>` (anything else is now).
fn parse_start_when(raw: Option<&str>) -> crate::downloads::add::StartWhen {
    use crate::downloads::add::StartWhen;
    match raw.map(str::trim) {
        Some("later") => StartWhen::Later,
        Some(q) if q.starts_with("queue:") && q.len() > 6 => StartWhen::Queue { id: q[6..].to_string() },
        _ => StartWhen::Now,
    }
}

fn parse_json_arg<T: serde::de::DeserializeOwned>(
    command: &str,
    args: &[(String, String)],
    key: &str,
) -> Result<T, CommandError> {
    let raw = find_arg(args, key).ok_or_else(|| CommandError::InvalidArgument {
        command: command.to_string(),
        message: format!("missing required argument `{key}`"),
    })?;
    serde_json::from_str(raw).map_err(|e| CommandError::InvalidArgument {
        command: command.to_string(),
        message: format!("argument `{key}` is not valid JSON for this command: {e}"),
    })
}

fn find_arg<'a>(args: &'a [(String, String)], key: &str) -> Option<&'a str> {
    args.iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.as_str())
}

fn parse_bool_arg(command: &str, args: &[(String, String)], key: &str, default: bool) -> Result<bool, CommandError> {
    match find_arg(args, key) {
        None => Ok(default),
        Some("true") => Ok(true),
        Some("false") => Ok(false),
        Some(other) => Err(CommandError::InvalidArgument {
            command: command.to_string(),
            message: format!("argument `{key}` expected bool, got `{other}`"),
        }),
    }
}

fn parse_optional_u64_arg(command: &str, args: &[(String, String)], key: &str) -> Result<Option<u64>, CommandError> {
    match find_arg(args, key) {
        None => Ok(None),
        Some(value) => value
            .parse::<u64>()
            .map(Some)
            .map_err(|_| CommandError::InvalidArgument {
                command: command.to_string(),
                message: format!("argument `{key}` expected integer id, got `{value}`"),
            }),
    }
}

fn parse_required_u64_arg(command: &str, args: &[(String, String)], key: &str) -> Result<u64, CommandError> {
    parse_optional_u64_arg(command, args, key)?.ok_or_else(|| CommandError::InvalidArgument {
        command: command.to_string(),
        message: format!("missing required argument `{key}`"),
    })
}

fn parse_optional_library_section_arg(
    command: &str,
    args: &[(String, String)],
) -> Result<Option<LibrarySection>, CommandError> {
    find_arg(args, "section")
        .map(|id| {
            LibrarySection::from_id(id).ok_or_else(|| CommandError::InvalidArgument {
                command: command.to_string(),
                message: format!("unknown library section `{id}`"),
            })
        })
        .transpose()
}

const PROFILE_SYMBOL_HELP: &str = "an avatar such as cat or frog-winking, or first-letter, briefcase, graduation, home, people, heart, gamepad, \
     coin, cart, flask, airplane or music";
const PROFILE_COLOUR_HELP: &str = "blue, violet, pink, coral, amber or teal";

fn parse_profile_look(
    command: &str,
    args: &[(String, String)],
) -> Result<
    (
        Option<crate::profiles::look::ProfileSymbol>,
        Option<crate::profiles::look::ProfileColour>,
    ),
    CommandError,
> {
    use crate::profiles::look::{ProfileColour, ProfileSymbol};
    let unknown = |what: &str, raw: &str| CommandError::InvalidArgument {
        command: command.to_string(),
        message: format!("a profile has no {what} `{raw}`"),
    };
    let symbol = find_arg(args, "symbol")
        .map(|raw| ProfileSymbol::parse(raw).ok_or_else(|| unknown("symbol", raw)))
        .transpose()?;
    let colour = find_arg(args, "colour")
        .map(|raw| ProfileColour::parse(raw).ok_or_else(|| unknown("colour", raw)))
        .transpose()?;
    Ok((symbol, colour))
}

fn parse_required_string_arg(command: &str, args: &[(String, String)], key: &str) -> Result<String, CommandError> {
    find_arg(args, key)
        .map(str::to_string)
        .ok_or_else(|| CommandError::InvalidArgument {
            command: command.to_string(),
            message: format!("missing required argument `{key}`"),
        })
}

impl Command {
    /// Dotted command name used by keymaps, the palette, and audit traces.
    pub fn name(&self) -> &str {
        match self {
            Self::TabNew { .. } => "tab.new",
            Self::TabNewAt { .. } => "tab.new_at",
            Self::SpaceOpenUrl { .. } => "space.open_url",
            Self::DndDrop { .. } => "dnd.drop",
            Self::DndAsk { .. } => "dnd.ask",
            Self::TabClose { .. } => "tab.close",
            Self::PageDialogAnswer { .. } => "page.dialog.answer",
            Self::HttpAuthAnswer { .. } => "http_auth.answer",
            Self::WebShareChoose { .. } => "webshare.choose",
            Self::WebShareCancel { .. } => "webshare.cancel",
            Self::ProtocolHandlerSetAction { .. } => "protocol_handler.set_action",
            Self::ProtocolHandlerRemove { .. } => "protocol_handler.remove",
            Self::StorageAccessForget { .. } => "storage_access.forget",
            Self::PrintSet { .. } => "print.set",
            Self::PrintRun => "print.run",
            Self::PrintCancel => "print.cancel",
            Self::PasskeysLoad => "passkeys.load",
            Self::PasskeyRemove { .. } => "passkey.remove",
            Self::PasskeyPromptShow { .. } => "passkey.prompt.show",
            Self::PasskeyPromptAnswer { .. } => "passkey.prompt.answer",
            Self::PasswordsOpen => "passwords.open",
            Self::AutofillPromptAnswer { .. } => "autofill.prompt.answer",
            Self::AutofillPromptShow { .. } => "autofill.prompt.show",
            Self::AutofillAddressSave { .. } => "autofill.address.save",
            Self::AutofillCardSave { .. } => "autofill.card.save",
            Self::AutofillRemove { .. } => "autofill.remove",
            Self::FormHistoryRemove { .. } => "form_history.remove",
            Self::FormHistoryClear => "form_history.clear",
            Self::PasswordPromptAnswer { .. } => "password.prompt.answer",
            Self::PasswordPromptShow { .. } => "password.prompt.show",
            Self::LoginSave { .. } => "login.save",
            Self::LoginRemove { .. } => "login.remove",
            Self::LoginsRemoveAll => "logins.remove_all",
            Self::LoginNeverSaveRemove { .. } => "login.never_save.remove",
            Self::LoginsImport { .. } => "logins.import",
            Self::LoginsExport { .. } => "logins.export",
            Self::LoginDropdownMove { .. } => "login.dropdown.move",
            Self::LoginDropdownPick { .. } => "login.dropdown.pick",
            Self::LoginDropdownClose => "login.dropdown.close",
            Self::LoginGeneratePassword { .. } => "login.generate_password",
            Self::LoginFillSaved { .. } => "login.fill_saved",
            Self::PasswordsSetPrimary { .. } => "passwords.set_primary",
            Self::PasswordsUnlock { .. } => "passwords.unlock",
            Self::NotificationClick { .. } => "notification.click",
            Self::NotificationButtonClick { .. } => "notification.button_click",
            Self::WebNotificationDismiss { .. } => "web_notification.dismiss",
            Self::NotificationFocusTab { .. } => "notification.focus_tab",
            Self::NotificationOpenUrl { .. } => "notification.open_url",
            Self::NotificationsToggleDoNotDisturb => "notifications.toggle_dnd",
            Self::NotificationsFlushHeld => "notifications.flush_held",
            Self::PermissionPromptShow { .. } => "permission.prompt.show",
            Self::PermissionPromptSetRemember { .. } => "permission.prompt.set_remember",
            Self::PermissionPromptSelectDevice { .. } => "permission.prompt.select_device",
            Self::PermissionPromptAnswer { .. } => "permission.prompt.answer",
            Self::SitePermissionClearAll { .. } => "site.permission.clear_all",
            Self::SitePermissionPolicySet { .. } => "site.permission.policy.set",
            Self::SharingToggleMic { .. } => "sharing.toggle_mic",
            Self::SharingToggleCamera { .. } => "sharing.toggle_camera",
            Self::SharingStop { .. } => "sharing.stop",
            Self::SharingFocusTab { .. } => "sharing.focus_tab",
            Self::PageDialogColor { .. } => "page.dialog.color",
            Self::TabActivate { .. } => "tab.activate",
            Self::TabNext => "tab.next",
            Self::TabPrevious => "tab.previous",
            Self::TabSwitchRecent => "tab.switch_recent",
            Self::LocationFocus => "location.focus",
            Self::AddressBarOpen { .. } => "address_bar.open",
            Self::AddressBarSubmit { .. } => "address_bar.submit",
            Self::AddressBarSwitchToTab { .. } => "address_bar.switch_to_tab",
            Self::AddressBarCopyCurrentUrl => "address_bar.copy_current_url",
            Self::PaletteOpen { .. } => "palette.open",
            Self::SitePanelToggle => "site.panel.toggle",
            Self::SitePermissionSet { .. } => "site.permission.set",
            Self::SiteTrackingProtectionToggle { .. } => "site.tracking_protection.toggle",
            Self::SiteClearData { .. } => "site.clear_data",
            Self::SiteClearDataConfirm { .. } => "site.clear_data.confirm",
            Self::SiteBookmarkToggle { .. } => "site.bookmark.toggle",
            Self::SiteScreenshot { .. } => "site.screenshot",
            Self::SiteShare { .. } => "site.share",
            Self::SiteReaderModeToggle { .. } => "site.reader_mode.toggle",
            Self::SiteGetExtensions { .. } => "site.get_extensions",
            Self::PageInfoOpen { .. } => "page_info.open",
            Self::SiteIdentityOpen => "site.identity.open",
            Self::SiteBookmarkEdit { .. } => "site.bookmark.edit",
            Self::BookmarkUpdate { .. } => "bookmark.update",
            Self::BookmarkRemove { .. } => "bookmark.remove",
            Self::BookmarkOpen { .. } => "bookmark.open",
            Self::BookmarkMove { .. } => "bookmark.move",
            Self::BookmarkRestore => "bookmark.restore",
            Self::BookmarkFolderRename { .. } => "bookmark.folder.rename",
            Self::BookmarkFolderRemove { .. } => "bookmark.folder.remove",
            Self::BookmarkFolderCreate { .. } => "bookmark.folder.create",
            Self::DownloadRecordFile { .. } => "download.record_file",
            Self::SettingsSetSearchEngine { .. } => "settings.set_search_engine",
            Self::LayoutToggleCompactMode => "layout.toggle_compact_mode",
            Self::SidebarToggleSide => "sidebar.toggle_side",
            Self::FolderCollapseAll => "folder.collapse_all",
            Self::FolderExpandAll => "folder.expand_all",
            Self::NavigationBack { .. } => "navigation.back",
            Self::NavigationForward { .. } => "navigation.forward",
            Self::NavigationHistoryStep { .. } => "navigation.history_step",
            Self::NavigationReload { .. } => "navigation.reload",
            Self::NavigationHome => "navigation.home",
            Self::ToolbarCustomize => "toolbar.customize",
            Self::ToolbarCustomizeClose => "toolbar.customize_close",
            Self::ToolbarItemSetVisible { .. } => "toolbar.item.set_visible",
            Self::ToolbarItemMove { .. } => "toolbar.item.move",
            Self::ToolbarReset => "toolbar.reset",
            Self::AddressBarRecordChoice { .. } => "address_bar.record_choice",
            Self::NavigationStop { .. } => "navigation.stop",
            Self::NavigationLoadUrl { .. } => "navigation.load_url",
            Self::SpaceSwitch { .. } => "space.switch",
            Self::SpaceNext => "space.next",
            Self::SpacePrevious => "space.previous",
            Self::SpaceClearTabs { .. } => "space.clear_tabs",
            Self::TabPin { .. } => "tab.pin",
            Self::TabUnpin { .. } => "tab.unpin",
            Self::TabTogglePin { .. } => "tab.toggle_pin",
            Self::TabUnload { .. } => "tab.unload",
            Self::TabResetPin { .. } => "tab.reset_pin",
            Self::TabPinnedCloseAction { .. } => "tab.pinned_close_action",
            Self::TabCloseMultiple { .. } => "tab.close_multiple",
            Self::TabDetachToNewWindow { .. } => "tab.detach_to_new_window",
            Self::TabAddToEssentials { .. } => "tab.add_to_essentials",
            Self::TabRemoveFromEssentials { .. } => "tab.remove_from_essentials",
            Self::TabToggleEssential { .. } => "tab.toggle_essential",
            Self::TabToggleMute { .. } => "tab.toggle_mute",
            Self::TabDuplicate { .. } => "tab.duplicate",
            Self::TabRename { .. } => "tab.rename",
            Self::TabStartRename { .. } => "tab.start_rename",
            Self::TabMove { .. } => "tab.move",
            Self::TabMoveToFolder { .. } => "tab.move_to_folder",
            Self::TabsMoveToFolder { .. } => "tabs.move_to_folder",
            Self::TabMoveToSpace { .. } => "tab.move_to_space",
            Self::FolderCreate { .. } => "folder.create",
            Self::FolderGroupTabs { .. } => "folder.group_tabs",
            Self::FolderRename { .. } => "folder.rename",
            Self::FolderStartRename { .. } => "folder.start_rename",
            Self::FolderDelete { .. } => "folder.delete",
            Self::FolderUnpack { .. } => "folder.unpack",
            Self::FolderToggleCollapsed { .. } => "folder.toggle_collapsed",
            Self::FolderUnloadTabs { .. } => "folder.unload_tabs",
            Self::FolderReorder { .. } => "folder.reorder",
            Self::NotificationDismiss { .. } => "notification.dismiss",
            Self::SplitAdd { .. } => "split.add",
            Self::PanelToggle { .. } => "panel.toggle",
            Self::PanelOpen { .. } => "panel.open",
            Self::PanelClose { .. } => "panel.close",
            Self::PanelSetLayout { .. } => "panel.set_layout",
            Self::PanelSetSide { .. } => "panel.set_side",
            Self::PanelSetWidth { .. } => "panel.set_width",
            Self::PanelResetWidth { .. } => "panel.reset_width",
            Self::AgentToggle => "agent.toggle",
            Self::AgentAsk => "agent.ask",
            Self::AgentSend { .. } => "agent.send",
            Self::AgentSendWithFiles { .. } => "agent.send_with_files",
            Self::AgentStop { .. } => "agent.stop",
            Self::AgentNew { .. } => "agent.new",
            Self::AgentSelect { .. } => "agent.select",
            Self::AgentSelectAndOpen { .. } => "agent.select_and_open",
            Self::AgentCycle { .. } => "agent.cycle",
            Self::AgentModel { .. } => "agent.model",
            Self::AgentSetEffort { .. } => "agent.set_effort",
            Self::AgentSetContext { .. } => "agent.set_context",
            Self::AgentConfirm { .. } => "agent.confirm",
            Self::AgentSwitchConversation { .. } => "agent.switch_conversation",
            Self::AgentMarkSeen { .. } => "agent.mark_seen",
            Self::AgentOpenInstructions => "agent.instructions.open",
            Self::AgentInstructionAdd => "agent.instructions.add",
            Self::AgentInstructionUpdate { .. } => "agent.instructions.update",
            Self::AgentInstructionRemove { .. } => "agent.instructions.remove",
            Self::AgentInstructionSetFile { .. } => "agent.instructions.set_file",
            Self::AgentSummarizeCaptcha { .. } => "agent.summarize_captcha",
            Self::AgentResumeCaptcha { .. } => "agent.resume_captcha",
            Self::AgentLog { .. } => "agent.log",
            Self::AgentList => "agent.list",
            Self::AgentRefresh => "agent.refresh",
            Self::AgentDismiss { .. } => "agent.dismiss",
            Self::AgentObserve { .. } => "agent.observe",
            Self::AgentAct { .. } => "agent.act",
            Self::AgentExtract { .. } => "agent.extract",
            Self::AgentFetch { .. } => "agent.fetch",
            Self::AgentVersion => "agent.version",
            Self::AgentMention { .. } => "agent.mention",
            Self::AgentCaptureRegion { .. } => "agent.capture_region",
            Self::DebugSampleAgent => "debug.sample_agent",
            Self::DebugToggleAgentService => "debug.toggle_agent_service",
            Self::WebChatToggle => "webchat.toggle",
            Self::WebChatSelectSite { .. } => "webchat.select_site",
            Self::WebChatAddSite { .. } => "webchat.add_site",
            Self::WebChatRemoveSite { .. } => "webchat.remove_site",
            Self::WebChatReload { .. } => "webchat.reload",
            Self::WebChatNewChat { .. } => "webchat.new_chat",
            Self::WebChatOpenInTab { .. } => "webchat.open_in_tab",
            Self::WebChatSetDictating { .. } => "webchat.set_dictating",
            Self::WebChatAsk { .. } => "webchat.ask",
            Self::WebChatAskRun { request } => match request.target {
                crate::webchat::WebChatAskTarget::All => "webchat.ask_all",
                crate::webchat::WebChatAskTarget::Site(_) => "webchat.ask",
            },
            Self::WebChatSetLanguage { .. } => "webchat.set_language",
            Self::WebChatAskPrepared { .. } => "webchat.ask_prepared",
            Self::WebChatPickImageChosen { .. } => "webchat.pick_image_chosen",
            Self::WebChatAttach { .. } => "webchat.attach",
            Self::WebChatDropData { .. } => "webchat.drop_data",
            Self::WebChatAccountSelect { .. } => "webchat.account_select",
            Self::WebChatAccountAdd { .. } => "webchat.account_add",
            Self::WebChatAccountRemove { .. } => "webchat.account_remove",
            Self::WebChatAccountSetSameAsBrowser { .. } => "webchat.account_same_as_browser",
            Self::ThemeSet { .. } => "theme.set",
            Self::ThemeSetSystemDark { .. } => "theme.set_system_dark",
            Self::ThemeSetWebsites { .. } => "theme.set_websites",
            Self::LayoutSetToolbarLayout { .. } => "layout.set_toolbar_layout",
            Self::LayoutSetCompactMode { .. } => "layout.set_compact_mode",
            Self::SidebarToggleExpanded => "sidebar.toggle_expanded",
            Self::SidebarSetExpanded { .. } => "sidebar.set_expanded",
            Self::SidebarSetPinnedCollapsed { .. } => "sidebar.set_pinned_collapsed",
            Self::SidebarSetSide { .. } => "sidebar.set_side",
            Self::SidebarSetWidth { .. } => "sidebar.set_width",
            Self::DebugCycleInputState => "debug.cycle_input_state",
            Self::VimSetEnabled { .. } => "vim.set_enabled",
            Self::ZoomIn { .. } => "zoom.in",
            Self::ZoomOut { .. } => "zoom.out",
            Self::ZoomReset { .. } => "zoom.reset",
            Self::MenuAppToggle => "menu.app.toggle",
            Self::AppAbout => "app.about",
            Self::AppCheckUpdates => "app.check_updates",
            Self::AppDownloadUpdate => "app.download_update",
            Self::AppRestartToUpdate => "app.restart_to_update",
            Self::AppDismissUpdatePrompt => "app.dismiss_update_prompt",
            Self::AppSetUpdateStatus { .. } => "app.set_update_status",
            Self::ProfileManagerOpen => "profiles.open",
            Self::ProfileManagerClose => "profiles.close",
            Self::ProfileNameNew => "profiles.new",
            Self::ProfileCreate { .. } => "profiles.create",
            Self::ProfileEdit { .. } => "profiles.edit",
            Self::ProfileDelete { .. } => "profiles.delete",
            Self::ProfileSetDefault { .. } => "profiles.set_default",
            Self::ProfileSetAskAtStartup { .. } => "profiles.set_ask_at_startup",
            Self::ProfileCopy { .. } => "profiles.copy",
            Self::ProfileLaunch { .. } => "profiles.launch",
            Self::ClearDataDialogOpen { .. } => "privacy.clear_history.open",
            Self::ClearDataDialogClose => "privacy.clear_data.close",
            Self::ClearDataSetTimeSpan { .. } => "privacy.clear_data.set_time_span",
            Self::ClearDataToggleItem { .. } => "privacy.clear_data.toggle_item",
            Self::ClearDataConfirm => "privacy.clear_data.confirm",
            Self::PrivacyRefreshEngineSettings => "privacy.refresh_engine",
            Self::PrivacySetGlobalPrivacyControl { .. } => "privacy.set_gpc",
            Self::PrivacySetContentBlockerEnabled { .. } => "privacy.set_content_blocker",
            Self::PrivacySetContentBlockerForSite { .. } => "privacy.set_content_blocker_for_site",
            Self::PrivacyContentBlockerClearExceptions => "privacy.content_blocker.clear_exceptions",
            Self::PrivacySetDoh { .. } => "privacy.set_doh",
            Self::PrivacyDohExceptionAdd { .. } => "privacy.doh.exception_add",
            Self::PrivacyDohExceptionRemove { .. } => "privacy.doh.exception_remove",
            Self::PrivacyCookieExceptionSet { .. } => "privacy.cookie_exception.set",
            Self::PrivacyCookieExceptionRemove { .. } => "privacy.cookie_exception.remove",
            Self::PrivacyCookieExceptionsClear => "privacy.cookie_exceptions.clear",
            Self::PrivacySetHttpsOnly { .. } => "privacy.set_https_only",
            Self::PrivacyHttpsOnlyExceptionAdd { .. } => "privacy.https_only.exception_add",
            Self::PrivacyHttpsOnlyExceptionRemove { .. } => "privacy.https_only.exception_remove",
            Self::PrivacyCertificatesOpen => "privacy.certificates.open",
            Self::PrivacyCertificatesClose => "privacy.certificates.close",
            Self::AppQuit => "app.quit",
            Self::AppQuitShortcut => "app.quit_shortcut",
            Self::WindowFocus { .. } => "window.focus",
            Self::WindowReopenClosed { .. } => "window.reopen_closed",
            Self::WindowReopenAllClosed => "window.reopen_all_closed",
            Self::CloseWarningAnswer { .. } => "window.close_warning_answer",
            Self::PageOpenLinkInNewWindow { .. } => "page.open_link_in_new_window",
            Self::PageOpenLinkInPrivateWindow { .. } => "page.open_link_in_private_window",
            Self::PageInspectElement { .. } => "page.inspect_element",
            Self::PageCopyImage { .. } => "page.copy_image",
            Self::PageUndo { .. } => "page.undo",
            Self::PageRedo { .. } => "page.redo",
            Self::PageCopyLinkToHighlight { .. } => "page.copy_link_to_highlight",
            Self::PageLookUp { .. } => "page.look_up",
            Self::PageSearchSelectedText { .. } => "page.search_selected_text",
            Self::PageReportIssue { .. } => "page.report_issue",
            Self::PageReportIssueSubmit { .. } => "page.report_issue.send",
            Self::PageReportIssueClose => "page.report_issue.close",
            Self::SearchSuggestionsFetch { .. } => "search_suggestions.fetch",
            Self::SearchSuggestionsClear => "search_suggestions.clear",
            Self::SearchEngineAddCustom { .. } => "search_engine.add_custom",
            Self::HelpShortcuts => "help.shortcuts",
            Self::HelpReleaseNotes => "help.release_notes",
            Self::PageCut { .. } => "page.cut",
            Self::PageCopy { .. } => "page.copy",
            Self::PagePaste { match_style, .. } => {
                if *match_style {
                    "page.paste_and_match_style"
                } else {
                    "page.paste"
                }
            }
            Self::PageSelectAll { .. } => "page.select_all",
            Self::PageCopyLink { .. } => "page.copy_link",
            Self::PageOpenLinkInNewTab { .. } => "page.open_link_in_new_tab",
            Self::PageViewSource { .. } => "page.view_source",
            Self::PageReplaceMisspelling { .. } => "page.replace_misspelling",
            Self::PageIgnoreMisspelling { .. } => "page.ignore_misspelling",
            Self::PageLearnMisspelling { .. } => "page.learn_misspelling",
            Self::MediaContextAction { action, .. } => match action {
                MediaAction::TogglePlay => "media.toggle_play",
                MediaAction::ToggleMute => "media.toggle_mute",
                MediaAction::ToggleControls => "media.toggle_controls",
                MediaAction::ToggleLoop => "media.toggle_loop",
                MediaAction::TogglePictureInPicture => "media.toggle_pip",
                MediaAction::ToggleFullscreen => "media.toggle_fullscreen",
            },
            Self::PageSelectDropdownChoose { .. } => "page.select_dropdown_choose",
            Self::SplitTabs { .. } => "split.tabs",
            Self::SplitNewEmpty => "split.new_empty",
            Self::SplitOpenUrl { .. } => "split.open_url",
            Self::SplitDrop { .. } => "split.drop",
            Self::SplitRemoveTab { .. } => "split.remove_tab",
            Self::SplitUnsplit { .. } => "split.unsplit",
            Self::SplitSetLayout { .. } => "split.set_layout",
            Self::SplitResize { .. } => "split.resize",
            Self::GlanceOpen { .. } => "glance.open",
            Self::GlanceClose { .. } => "glance.close",
            Self::GlanceCancelConfirm => "glance.cancel_confirm",
            Self::GlanceExpand => "glance.expand",
            Self::GlanceSplit => "glance.split",
            Self::ToastShow { .. } => "toast.show",
            Self::ToastDismiss { .. } => "toast.dismiss",
            Self::MediaSessionControl { control, .. } => control.command_name(),
            Self::PipToggle { .. } => "pip.toggle",
            Self::PipBackToTab => "pip.back_to_tab",
            Self::FullscreenExit => "fullscreen.exit",
            Self::FullscreenExitDom => "fullscreen.exit_dom",
            Self::PointerLockExit => "pointer_lock.exit",
            Self::PipClose { .. } => "pip.close",
            Self::PipControl { action } => action.command_name(),
            Self::LayoutSetCompactHide { .. } => "layout.set_compact_hide",
            Self::LayoutCompactRevealSidebar => "layout.compact_reveal_sidebar",
            Self::LayoutSetTabSwitchMotion { .. } => "layout.set_tab_switch_motion",
            Self::DebugSampleDownload => "debug.sample_download",
            Self::DebugSampleMedia => "debug.sample_media",
            Self::StatuslineSetShow { .. } => "statusline.set_show",
            Self::StatuslineSetMascot { .. } => "statusline.set_mascot",
            Self::VimSetWindowColour { .. } => "vim.set_window_colour",
            Self::StatuslineSetEnabled { .. } => "statusline.set_enabled",
            Self::StatuslineAnnounce { .. } => "statusline.announce",
            Self::StatuslineClearAnnouncement => "statusline.clear_announcement",
            Self::WhichKeyShowAll => "which_key.show_all",
            Self::WhichKeyBack => "which_key.back",
            Self::WhichKeyHide => "which_key.hide",
            Self::ExplorerOpen => "explorer.toggle",
            Self::ExplorerClose => "explorer.close",
            Self::ExplorerMove { .. } => "explorer.move",
            Self::ExplorerSelect { .. } => "explorer.select",
            Self::ExplorerActivate => "explorer.activate",
            Self::ExplorerPick => "explorer.pick",
            Self::FocusHintInput { .. } => "focus.hint_input",
            Self::FocusHintCancel => "focus.hint_cancel",
            Self::ToolbarFocusOpen => "toolbar.open",
            Self::ToolbarFocusClose => "toolbar.focus_close",
            Self::ToolbarFocusMove { .. } => "toolbar.focus_move",
            Self::ToolbarFocusActivate => "toolbar.focus_activate",
            Self::WindowModeOpen => "window.mode",
            Self::WindowModeClose => "window_mode.close",
            Self::WindowModeFocusPane { .. } => "window_mode.focus_pane",
            Self::WindowModeMovePane { .. } => "window_mode.move_pane",
            Self::WindowModeCarryToggle => "window_mode.carry_toggle",
            Self::WindowModeDrop => "window_mode.drop",
            Self::PickerOpen { .. } => "picker.open",
            Self::PickerChoose { .. } => "picker.choose",
            Self::PickerClose { .. } => "picker.close",
            Self::LibraryToggle { .. } => "library.toggle",
            Self::LibraryOpen { .. } => "library.open",
            Self::LibraryClose => "library.close",
            Self::LibraryFocusSet { .. } => "library.focus",
            Self::HistoryOpen { .. } => "history.open",
            Self::HistoryDelete { .. } => "history.delete",
            Self::HistoryForgetSite { .. } => "history.forget_site",
            Self::HistoryForgetSiteAsk { .. } => "history.forget_site.ask",
            Self::HistoryClear { .. } => "history.clear",
            Self::HistoryClearAsk { .. } => "history.clear.ask",
            Self::HistoryClearBetween { .. } => "history.clear_between",
            Self::HistoryClearDay { .. } => "history.clear_day",
            Self::HistoryCopyUrl { .. } => "history.copy_url",
            Self::SpaceCreate { .. } => "space.create",
            Self::SpaceRename { .. } => "space.rename",
            Self::SpaceStartRename { .. } => "space.start_rename",
            Self::SpaceSetIcon { .. } => "space.set_icon",
            Self::SpaceStartIconPicker { .. } => "space.start_icon_picker",
            Self::SpaceOpenThemePicker { .. } => "space.open_theme_picker",
            Self::SpaceReorder { .. } => "space.reorder",
            Self::SpaceDelete { .. } => "space.delete",
            Self::SpaceUnload { .. } => "space.unload",
            Self::SpaceUnloadOthers { .. } => "space.unload_others",
            Self::SpaceOpenTab { .. } => "space.open_tab",
            Self::SpaceRoutingAdd { .. } => "space_routing.add",
            Self::SpaceRoutingUpdate { .. } => "space_routing.update",
            Self::SpaceRoutingDelete { .. } => "space_routing.delete",
            Self::SpaceRoutingReorder { .. } => "space_routing.reorder",
            Self::SpaceRoutingSetDefaultExternal { .. } => "space_routing.set_default_external",
            Self::SpaceRoutingStartEdit { .. } => "space_routing.start_edit",
            Self::SpaceRoutingAddDomain { .. } => "space_routing.add_domain",
            Self::DownloadAdd { .. } => "download.add",
            Self::DownloadAddFromPage { .. } => "download.add_from_page",
            Self::DownloadPromptUrl => "download.prompt_url",
            Self::DownloadOpen { .. } => "download.open",
            Self::DownloadShowInFolder { .. } => "download.show_in_folder",
            Self::DownloadPause { .. } => "download.pause",
            Self::DownloadResume { .. } => "download.resume",
            Self::DownloadRetry { .. } => "download.retry",
            Self::DownloadCancel { .. } => "download.cancel",
            Self::DownloadRemove { .. } => "download.remove",
            Self::DownloadClearFinished => "download.clear_finished",
            Self::DownloadCopyLink { .. } => "download.copy_link",
            Self::DownloadToggleOpenWhenDone { .. } => "download.toggle_open_when_done",
            Self::DownloadStopKeep { .. } => "download.stop_keep",
            Self::DownloadVerify { .. } => "download.verify",
            Self::DownloadSetConnections { .. } => "download.set_connections",
            Self::DownloadSetSpeedLimit { .. } => "download.set_speed_limit",
            Self::DownloadSetGlobalSpeedLimit { .. } => "download.set_global_speed_limit",
            Self::DownloadStartOver { .. } => "download.start_over",
            Self::DownloadOpenDetails { .. } => "download.open_details",
            Self::DownloadCloseDetails => "download.close_details",
            Self::DownloadTick => "download.tick",
            Self::DownloadAddDialogOpen { .. } => "download.add_dialog.open",
            Self::DownloadAddDialogProbe { .. } => "download.add_dialog.probe",
            Self::DownloadAddDialogConfirm { .. } => "download.add_dialog.confirm",
            Self::DownloadAddDialogDuplicate { .. } => "download.add_dialog.duplicate",
            Self::DownloadAddDialogClose => "download.add_dialog.close",
            Self::DownloadAddBatch { .. } => "download.add_batch",
            Self::DownloadAddList { .. } => "download.add_list",
            Self::DownloadImportList { .. } => "download.import_list",
            Self::DownloadExportList { .. } => "download.export_list",
            Self::DownloadPropertiesOpen { .. } => "download.properties.open",
            Self::DownloadPropertiesSave { .. } => "download.properties.save",
            Self::DownloadDelete { .. } => "download.delete",
            Self::DownloadDeleteCompleted { .. } => "download.delete_completed",
            Self::DownloadRedownload { .. } => "download.redownload",
            Self::DownloadArchiveTest { .. } => "download.archive.test",
            Self::DownloadArchiveExtract { .. } => "download.archive.extract",
            Self::DownloadArchiveCancel { .. } => "download.archive.cancel",
            Self::DownloadArchiveRepair { .. } => "download.archive.repair",
            Self::DownloadArchiveDismiss { .. } => "download.archive.dismiss",
            Self::DownloadArchiveAskPassword { .. } => "download.archive.ask_password",
            Self::DownloadGrabberAdd { .. } => "download.grabber.add",
            Self::DownloadGrabberCollect { .. } => "download.grabber.collect",
            Self::DownloadGrabberToggle { .. } => "download.grabber.toggle",
            Self::DownloadGrabberExpandPackage { .. } => "download.grabber.expand_package",
            Self::DownloadGrabberRename { .. } => "download.grabber.rename",
            Self::DownloadGrabberRemove { .. } => "download.grabber.remove",
            Self::DownloadGrabberClear => "download.grabber.clear",
            Self::DownloadGrabberLookUp => "download.grabber.look_up",
            Self::DownloadGrabberStart { .. } => "download.grabber.start",
            Self::DownloadGrabberZipOpen { .. } => "download.grabber.zip_open",
            Self::DownloadGrabberZipToggle { .. } => "download.grabber.zip_toggle",
            Self::DownloadGrabberZipFetch => "download.grabber.zip_fetch",
            Self::DownloadGrabberZipClose => "download.grabber.zip_close",
            Self::DownloadClickNLoadAnswer { .. } => "download.cnl.answer",
            Self::DownloadPrefsSetClickNLoad { .. } => "download.prefs.set_click_n_load",
            Self::DownloadGrabberSetFilters { .. } => "download.grabber.set_filters",
            Self::DownloadPrefsSetOutside { .. } => "download.prefs.set_outside",
            Self::DownloadAria2NewSecret => "download.aria2.new_secret",
            Self::DownloadAccountsChoose { .. } => "download.accounts.choose",
            Self::DownloadAccountsSignIn { .. } => "download.accounts.sign_in",
            Self::DownloadAccountsAddToken { .. } => "download.accounts.add_token",
            Self::DownloadAccountsSignInPassword { .. } => "download.accounts.sign_in_password",
            Self::DownloadAccountsCancelSignIn => "download.accounts.cancel_sign_in",
            Self::DownloadAccountsRemove { .. } => "download.accounts.remove",
            Self::DownloadAccountsMove { .. } => "download.accounts.move",
            Self::DownloadAccountsRefresh => "download.accounts.refresh",
            Self::DownloadPrefsSetAccounts { .. } => "download.prefs.set_accounts",
            Self::DownloadSetDirect { .. } => "download.set_direct",
            Self::DownloadVideoGalleryLimit { .. } => "download.video.gallery_limit",
            Self::DownloadVideoButton => "download.video.button",
            Self::DownloadVideoButtonHide => "download.video.button_hide",
            Self::DownloadVideoButtonPick { .. } => "download.video.button_pick",
            Self::DownloadVideoOpen { .. } => "download.video.open",
            Self::DownloadVideoOpenMedia { .. } => "download.video.open_media",
            Self::DownloadVideoPick { .. } => "download.video.pick",
            Self::DownloadVideoFormat { .. } => "download.video.format",
            Self::DownloadVideoToggleEntry { .. } => "download.video.toggle_entry",
            Self::DownloadVideoTickAll { .. } => "download.video.tick_all",
            Self::DownloadVideoWholePlaylist { .. } => "download.video.whole_playlist",
            Self::DownloadVideoStart { .. } => "download.video.start",
            Self::DownloadVideoClose => "download.video.close",
            Self::DownloadHelpersRefresh => "download.helpers.refresh",
            Self::DownloadHelpersInstall { .. } => "download.helpers.install",
            Self::DownloadHelpersRollBack { .. } => "download.helpers.roll_back",
            Self::DownloadHelpersCheckUpdates => "download.helpers.check_updates",
            Self::DownloadHelpersSetOwn { .. } => "download.helpers.set_own",
            Self::DownloadVideoSetOptions { .. } => "download.video.set_options",
            Self::DownloadPrefsSetVideo { .. } => "download.prefs.set_video",
            Self::DownloadArchivePassword { .. } => "download.archive.password",
            Self::DownloadArchiveAddPassword { .. } => "download.archive.add_password",
            Self::DownloadArchiveForgetPasswords => "download.archive.forget_passwords",
            Self::DownloadPrefsSetArchives { .. } => "download.prefs.set_archives",
            Self::DownloadQueueSave { .. } => "download.queue.save",
            Self::DownloadQueueRemove { .. } => "download.queue.remove",
            Self::DownloadQueueStart { .. } => "download.queue.start",
            Self::DownloadQueueStop { .. } => "download.queue.stop",
            Self::DownloadQueueMoveItem { .. } => "download.queue.move_item",
            Self::DownloadQueueAssign { .. } => "download.queue.assign",
            Self::DownloadPowerCancel => "download.power.cancel",
            Self::DownloadPrefsSetGeneral { .. } => "download.prefs.set_general",
            Self::DownloadClipboardAnswer { .. } => "download.clipboard.answer",
            Self::DownloadTorrentOpen { .. } => "download.torrent.open",
            Self::DownloadTorrentConfirm { .. } => "download.torrent.confirm",
            Self::DownloadTorrentDismiss => "download.torrent.dismiss",
            Self::DownloadTorrentSetFiles { .. } => "download.torrent.set_files",
            Self::DownloadTorrentSetLimits { .. } => "download.torrent.set_limits",
            Self::DownloadTorrentRecheck { .. } => "download.torrent.recheck",
            Self::DownloadTorrentAnnounce { .. } => "download.torrent.announce",
            Self::DownloadTorrentWatch { .. } => "download.torrent.watch",
            Self::DownloadPrefsSetTorrents { .. } => "download.prefs.set_torrents",
            Self::DownloadTorrentRefreshLists => "download.torrent.refresh_lists",
            Self::DownloadRssFeedSave { .. } => "download.rss.feed.save",
            Self::DownloadRssFeedRemove { .. } => "download.rss.feed.remove",
            Self::DownloadRssFeedRefresh { .. } => "download.rss.feed.refresh",
            Self::DownloadRssRuleSave { .. } => "download.rss.rule.save",
            Self::DownloadRssRuleRemove { .. } => "download.rss.rule.remove",
            Self::DownloadRssTake { .. } => "download.rss.take",
            Self::DownloadPrefsSetNetwork { .. } => "download.prefs.set_network",
            Self::DownloadPrefsSetProxyPassword { .. } => "download.prefs.set_proxy_password",
            Self::DownloadPrefsSetCapture { .. } => "download.prefs.set_capture",
            Self::DownloadSiteRuleSave { .. } => "download.site_rule.save",
            Self::DownloadSiteRuleRemove { .. } => "download.site_rule.remove",
            Self::DownloadSiteLoginSave { .. } => "download.site_login.save",
            Self::DownloadSiteLoginRemove { .. } => "download.site_login.remove",
            Self::DownloadNetworkRefresh => "download.network.refresh",
            Self::DownloadNetworkTest { .. } => "download.network.test",
            Self::DownloadHostLimitClear { .. } => "download.host_limit.clear",
            Self::LibraryMediaSetEnabled { .. } => "library.media.set_enabled",
            Self::LibraryMediaRefresh => "library.media.refresh",
            Self::LibraryMediaPreviewOpen { .. } => "library.media.preview.open",
            Self::LibraryMediaPreviewClose => "library.media.preview.close",
            Self::LibraryMediaPreviewStep { .. } => "library.media.preview.step",
            Self::LibraryMediaOpen { .. } => "library.media.open",
            Self::LibraryMediaShowInFolder { .. } => "library.media.show_in_folder",
            Self::LibraryMediaCopy { .. } => "library.media.copy",
            Self::RegionPick { .. } => "region.pick",
            Self::RegionCapture { .. } => "region.capture",
            Self::RegionCancel => "region.cancel",
            Self::OnboardingOpen => "onboarding.open",
            Self::OnboardingRestart => "onboarding.restart",
            Self::OnboardingGoto { .. } => "onboarding.goto",
            Self::OnboardingSetSites { .. } => "onboarding.set_sites",
            Self::OnboardingSetAgent { .. } => "onboarding.set_agent",
            Self::OnboardingFinish => "onboarding.finish",
            Self::OnboardingClose => "onboarding.close",
            Self::ShieldSetEnabled { .. } => "shield.set_enabled",
            Self::ShortcutSet { .. } => "shortcut.set",
            Self::SearchEngineAdd { .. } => "search.engine_add",
            Self::SearchEngineRemove { .. } => "search.engine_remove",
            Self::SearchEngineSetKeyword { .. } => "search.engine_set_keyword",
            Self::SearchEnginesRestoreDefaults => "search.engines_restore_defaults",
            Self::ShortcutsRestoreAll => "shortcuts.restore_all",
            Self::ImportStart { .. } => "import.start",
            Self::ImportSetDefaultBrowser { .. } => "import.set_default_browser",
            Self::SpaceCreateFormOpen => "space.create_form.open",
            Self::SpaceCreateFormSubmit { .. } => "space.create_form.submit",
            Self::SpaceCreateFormCancel => "space.create_form.cancel",
            Self::ThemePickerOpen { .. } => "theme.picker.open",
            Self::ThemePickerClose => "theme.picker.close",
            Self::SpaceAppearanceSet { .. } => "space.appearance.set",
            Self::SpaceAppearanceApplyPreset { .. } => "space.appearance.apply_preset",
            Self::SpaceAppearanceSetScheme { .. } => "space.appearance.set_scheme",
            Self::SpaceAppearanceSetOpacity { .. } => "space.appearance.set_opacity",
            Self::SpaceAppearanceSetTexture { .. } => "space.appearance.set_texture",
            Self::SpaceAppearanceCycleHarmony { .. } => "space.appearance.cycle_harmony",
            Self::SpaceAppearanceReset { .. } => "space.appearance.reset",
            Self::ShareOpen { .. } => "share.open",
            Self::ShareConfirm { .. } => "share.confirm",
            Self::ShareCancel => "share.cancel",
            Self::SettingsOpen { .. } => "settings.open",
            Self::SettingsClose => "settings.close",
            Self::SettingsSet { .. } => "settings.set",
            Self::SettingsResetGroup { .. } => "settings.reset_group",
            Self::ExtensionToggle { .. } => "extension.toggle",
            Self::ExtensionSetEnabled { .. } => "extension.set_enabled",
            Self::ExtensionSetPrivateAllowed { .. } => "extension.set_private_allowed",
            Self::ExtensionSetToolbarPinned { .. } => "extension.set_toolbar_pinned",
            Self::ExtensionInvokeAction { .. } | Self::ExtensionInvokeActionFromKeyboard { .. } => {
                "extension.invoke_action"
            }
            Self::UblockInvoke { action } => action.command_name(),
            Self::ExtensionRemove { .. } => "extension.remove",
            Self::ExtensionUninstall { .. } => "extension.uninstall",
            Self::ExtensionMove { .. } => "extension.move",
            Self::ExtensionReport { .. } => "extension.report",
            Self::ExtensionSetSiteAccess { .. } => "extension.set_site_access",
            Self::ExtensionSetSiteRule { .. } => "extension.set_site_rule",
            Self::ExtensionRemoveSiteRule { .. } => "extension.remove_site_rule",
            Self::ExtensionSetOnlyListed { .. } => "extension.set_only_listed",
            Self::ExtensionChooseSites { .. } => "extension.choose_sites",
            Self::ExtensionReload { .. } => "extension.reload",
            Self::ExtensionInstallPath { .. } => "extension.install_path",
            Self::ExtensionOpenOptions { .. } => "extension.open_options",
            Self::ExtensionPromptAnswer { .. } => "extension.prompt_answer",
            Self::ExtensionInstallCancel { .. } => "extension.install_cancel",
            Self::ExtensionInstallRetry { .. } => "extension.install_retry",
            Self::ExtensionInstallDismiss { .. } => "extension.install_dismiss",
            Self::ExtensionContextMenuClick { .. } => "extension.context_menu_click",
            Self::ExtensionInvokeCommand { .. } => "extension.invoke_command",
            Self::ExtensionsMenuToggle => "extensions.menu.toggle",
            Self::ServiceSetState { .. } => "service.set_state",
            Self::ServiceCycleState { .. } => "service.cycle_state",
            Self::ServiceRestart { .. } => "service.restart",
            Self::Vim(command) => command.name(),
            Self::Tabs(action) => action.name(),
            Self::Splits(action) => action.name(),
            Self::Chrome(action) => action.name(),
            Self::YankWebChat(action) => action.name(),
            Self::Page(action) => action.name(),
            Self::DevTools(action) => action.name(),
            Self::Reader(action) => action.name(),
            Self::ImportOpen { .. } => "import.open",
            Self::ImportClose => "import.close",
            Self::ImportRefresh => "import.refresh",
            Self::ImportSelectSource { .. } => "import.select_source",
            Self::ImportToggleResource { .. } => "import.toggle_resource",
            Self::ImportFile { .. } => "import.file",
            Self::DefaultBrowserCheck => "default_browser.check",
            Self::DefaultBrowserSet => "default_browser.set",
            Self::DefaultBrowserDismissPrompt { .. } => "default_browser.dismiss_prompt",
            Self::DefaultBrowserShowPrompt => "default_browser.show_prompt",
            Self::SpellCheckSetEnabled { .. } => "spellcheck.set_enabled",
            Self::SpellCheckToggleLanguage { .. } => "spellcheck.toggle_language",
            Self::SpellCheckLearn { .. } => "spellcheck.learn",
            Self::SpellCheckUnlearn { .. } => "spellcheck.unlearn",
            Self::SpellCheckRefreshDictionaries => "spellcheck.refresh_dictionaries",
            Self::DrmSetEnabled { .. } => "drm.set_enabled",
            Self::DrmSetActivation { .. } => "drm.set_activation",
            Self::DrmSetAutoUpdate { .. } => "drm.set_auto_update",
            Self::DrmCheckUpdates => "drm.check_updates",
            Self::DrmEnableFromBar { .. } => "drm.enable_from_bar",
            Self::DrmDismissBar { .. } => "drm.dismiss_bar",
            Self::DrmReloadAfterCrash { .. } => "drm.reload_after_crash",
            Self::DrmOpenLearnMore => "drm.open_learn_more",
            Self::Translation(action) => action.name(),
            Self::AccountSignIn { .. } => "account.sign_in",
            Self::AccountSignOut { .. } => "account.sign_out",
            Self::AccountReconnect => "account.reconnect",
            Self::AccountManage => "account.manage",
            Self::AccountOpenMenu => "account.open_menu",
            Self::AccountConfirmLink { .. } => "account.confirm_link",
            Self::SyncNow => "sync.now",
            Self::SyncDisconnect => "sync.disconnect",
            Self::SyncTurnOn => "sync.turn_on",
            Self::SyncPromptSignOut => "sync.prompt_sign_out",
            Self::SyncPromptDisconnect => "sync.prompt_disconnect",
            Self::SyncSetEngines { .. } => "sync.set_engines",
            Self::SyncSetDeviceName { .. } => "sync.set_device_name",
            Self::SyncManageDevices => "sync.manage_devices",
            Self::SyncRefreshDevices => "sync.refresh_devices",
            Self::SyncConfirmRemoteSpaceDelete { .. } => "sync.confirm_remote_space_delete",
            Self::SyncRestartService => "sync.restart_service",
            Self::TabSendToDevice { .. } => "tab.send_to_device",
            Self::TabCloseOnDevice { .. } => "tab.close_on_device",
            Self::SyncedTabsOpen => "synced_tabs.open",
            Self::BackgroundTabsToggle => "background_tabs.toggle",
            Self::BackgroundTabsOpen { .. } => "background_tabs.open",
            Self::BackgroundTabsClose => "background_tabs.close",
            Self::BackgroundTabNew { .. } => "background_tabs.new",
            Self::BackgroundTabPromote { .. } => "background_tabs.promote",
            Self::BackgroundTabDemote { .. } => "background_tabs.demote",
            Self::BackgroundTabTogglePin { .. } => "background_tabs.toggle_pin",
            Self::BackgroundTabSleep { .. } => "background_tabs.sleep",
            Self::BackgroundTabWake { .. } => "background_tabs.wake",
            Self::BackgroundTabClose { .. } => "background_tabs.close_tab",
            Self::BackgroundTabsCloseAgentRun { .. } => "background_tabs.close_agent_run",
            Self::BackgroundTabsCloseFinishedAgents => "background_tabs.close_finished",
            Self::Custom { name, .. } => name.as_str(),
        }
    }

    /// Parses a dotted command name and key/value string arguments (from a keymap table, palette, or module) into a
    /// typed [`Command`]. Unknown command names become [`Command::Custom`].
    pub fn from_name_and_args(name: &str, args: &[(String, String)]) -> Result<Self, CommandError> {
        match name {
            "tab.new" => Ok(Self::TabNew {
                url: find_arg(args, "url").map(str::to_string),
                after: parse_optional_u64_arg(name, args, "after")?.map(TabId),
                activate: parse_bool_arg(name, args, "activate", true)?,
            }),
            "tab.new_at" => {
                let target = parse_tab_move_target(name, args)?;
                Ok(Self::TabNewAt {
                    url: find_arg(args, "url").map(str::to_string),
                    target,
                    activate: parse_bool_arg(name, args, "activate", true)?,
                })
            }
            "space.open_url" => Ok(Self::SpaceOpenUrl {
                space_id: SpaceId(parse_required_u64_arg(name, args, "space_id")?),
                url: parse_required_string_arg(name, args, "url")?,
                activate: parse_bool_arg(name, args, "activate", true)?,
            }),
            "dnd.drop" => parse_dnd_drop_command(name, args),
            "dnd.ask" => parse_dnd_ask_command(name, args),
            "page.dialog.answer" => Ok(Self::PageDialogAnswer {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                accepted: parse_bool_arg(name, args, "accepted", true)?,
                text: find_arg(args, "text").map(str::to_string),
                color: find_arg(args, "color").map(str::to_string),
                checked: parse_bool_arg(name, args, "checked", false)?,
            }),
            "passwords.open" => Ok(Self::PasswordsOpen),
            "autofill.prompt.answer" => Ok(Self::AutofillPromptAnswer {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                action: {
                    let raw = parse_required_string_arg(name, args, "action")?;
                    crate::autofill::AutofillPromptAction::parse(&raw).ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: format!("unknown action {raw:?}, expected save, not_now or never"),
                    })?
                },
            }),
            "autofill.prompt.show" => Ok(Self::AutofillPromptShow {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                open: parse_bool_arg(name, args, "open", true)?,
            }),
            "autofill.address.save" => {
                let get = |key: &str| find_arg(args, key).unwrap_or_default().to_string();
                Ok(Self::AutofillAddressSave {
                    address: Box::new(crate::autofill::Address {
                        guid: get("guid"),
                        name: get("name"),
                        organization: get("organization"),
                        street_address: get("street_address"),
                        address_level2: get("city"),
                        address_level1: get("state"),
                        postal_code: get("postal_code"),
                        country: get("country"),
                        tel: get("tel"),
                        email: get("email"),
                        ..Default::default()
                    }),
                })
            }
            "autofill.card.save" => Ok(Self::AutofillCardSave {
                guid: find_arg(args, "guid").map(str::to_string).filter(|g| !g.is_empty()),
                name: find_arg(args, "name").unwrap_or_default().to_string(),
                number: parse_required_string_arg(name, args, "number")?,
                exp_month: parse_optional_u64_arg(name, args, "exp_month")?.unwrap_or(0) as u32,
                exp_year: parse_optional_u64_arg(name, args, "exp_year")?.unwrap_or(0) as i32,
            }),
            "autofill.remove" => Ok(Self::AutofillRemove {
                guid: parse_required_string_arg(name, args, "guid")?,
            }),
            "form_history.remove" => Ok(Self::FormHistoryRemove {
                field: parse_required_string_arg(name, args, "field")?,
                value: parse_required_string_arg(name, args, "value")?,
            }),
            "form_history.clear" => Ok(Self::FormHistoryClear),
            "password.prompt.answer" => Ok(Self::PasswordPromptAnswer {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                action: {
                    let raw = parse_required_string_arg(name, args, "action")?;
                    crate::passwords::PasswordPromptAction::parse(&raw).ok_or_else(|| {
                        CommandError::InvalidArgument {
                            command: name.to_string(),
                            message: format!("unknown action {raw:?}, expected save, update, not_now, never or remove"),
                        }
                    })?
                },
                username: find_arg(args, "username").map(str::to_string),
                password: find_arg(args, "password").map(str::to_string),
            }),
            "print.set" => Ok(Self::PrintSet {
                key: parse_required_string_arg(name, args, "key")?,
                value: find_arg(args, "value").unwrap_or_default().to_string(),
            }),
            "print.run" => Ok(Self::PrintRun),
            "print.cancel" => Ok(Self::PrintCancel),
            "http_auth.answer" => Ok(Self::HttpAuthAnswer {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                login: find_arg(args, "username").map(|username| {
                    (
                        username.to_string(),
                        find_arg(args, "password").unwrap_or_default().to_string(),
                    )
                }),
                remember: parse_bool_arg(name, args, "remember", false)?,
            }),
            "webshare.choose" => Ok(Self::WebShareChoose {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                target: parse_required_string_arg(name, args, "target")?,
            }),
            "protocol_handler.set_action" => Ok(Self::ProtocolHandlerSetAction {
                scheme: parse_required_string_arg(name, args, "scheme")?,
                action: parse_required_string_arg(name, args, "action")?,
            }),
            "protocol_handler.remove" => Ok(Self::ProtocolHandlerRemove {
                scheme: parse_required_string_arg(name, args, "scheme")?,
                url_template: parse_required_string_arg(name, args, "url_template")?,
            }),
            "storage_access.forget" => Ok(Self::StorageAccessForget {
                top: parse_required_string_arg(name, args, "top")?,
                embedded: parse_required_string_arg(name, args, "embedded")?,
            }),
            "webshare.cancel" => Ok(Self::WebShareCancel {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "passkeys.load" => Ok(Self::PasskeysLoad),
            "passkey.remove" => Ok(Self::PasskeyRemove {
                id: parse_required_string_arg(name, args, "id")?,
            }),
            "passkey.prompt.show" => Ok(Self::PasskeyPromptShow {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                open: parse_bool_arg(name, args, "open", true)?,
            }),
            "passkey.prompt.answer" => Ok(Self::PasskeyPromptAnswer {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                action: match (find_arg(args, "choose"), find_arg(args, "pin")) {
                    (Some(_), _) => crate::passkeys::PasskeyPromptAction::Choose(
                        parse_required_u64_arg(name, args, "choose")?.try_into().map_err(|_| {
                            CommandError::InvalidArgument {
                                command: name.to_string(),
                                message: "choose is out of range".to_string(),
                            }
                        })?,
                    ),
                    (None, Some(pin)) => crate::passkeys::PasskeyPromptAction::Pin(pin.to_string()),
                    (None, None) => crate::passkeys::PasskeyPromptAction::Leave,
                },
            }),
            "password.prompt.show" => Ok(Self::PasswordPromptShow {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                open: parse_bool_arg(name, args, "open", true)?,
            }),
            "notification.click" => Ok(Self::NotificationClick {
                id: parse_required_u64_arg(name, args, "id")?,
            }),
            "notification.button_click" => Ok(Self::NotificationButtonClick {
                id: parse_required_u64_arg(name, args, "id")?,
                button: parse_required_u64_arg(name, args, "button")? as u32,
            }),
            "web_notification.dismiss" => Ok(Self::WebNotificationDismiss {
                id: parse_required_u64_arg(name, args, "id")?,
                by_user: parse_bool_arg(name, args, "by_user", true)?,
            }),
            "notification.focus_tab" => Ok(Self::NotificationFocusTab {
                tab_id: TabId(parse_required_u64_arg(name, args, "tab_id")?),
            }),
            "notification.open_url" => Ok(Self::NotificationOpenUrl {
                url: parse_required_string_arg(name, args, "url")?,
                after: parse_optional_u64_arg(name, args, "after")?.map(TabId),
            }),
            "notifications.toggle_dnd" => Ok(Self::NotificationsToggleDoNotDisturb),
            "notifications.flush_held" => Ok(Self::NotificationsFlushHeld),
            "permission.prompt.show" => Ok(Self::PermissionPromptShow {
                view_id: parse_required_u64_arg(name, args, "view_id")?,
                answer_id: parse_required_u64_arg(name, args, "answer_id")?,
                open: parse_bool_arg(name, args, "open", true)?,
            }),
            "permission.prompt.set_remember" => Ok(Self::PermissionPromptSetRemember {
                view_id: parse_required_u64_arg(name, args, "view_id")?,
                answer_id: parse_required_u64_arg(name, args, "answer_id")?,
                remember: parse_bool_arg(name, args, "remember", true)?,
            }),
            "permission.prompt.select_device" => Ok(Self::PermissionPromptSelectDevice {
                view_id: parse_required_u64_arg(name, args, "view_id")?,
                answer_id: parse_required_u64_arg(name, args, "answer_id")?,
                kind: parse_required_string_arg(name, args, "kind")?,
                device_id: parse_required_string_arg(name, args, "device_id")?,
            }),
            "permission.prompt.answer" => Ok(Self::PermissionPromptAnswer {
                view_id: parse_required_u64_arg(name, args, "view_id")?,
                answer_id: parse_required_u64_arg(name, args, "answer_id")?,
                action: {
                    let raw = parse_required_string_arg(name, args, "action")?;
                    crate::permissions::PermissionDecisionAction::parse(&raw).ok_or_else(|| {
                        CommandError::InvalidArgument {
                            command: name.to_string(),
                            message: format!("unknown permission action {raw:?}, expected allow, block or dismiss"),
                        }
                    })?
                },
            }),
            "site.permission.clear_all" => Ok(Self::SitePermissionClearAll {
                permission: {
                    let raw = parse_required_string_arg(name, args, "permission")?;
                    SitePermissionKind::parse(&raw).ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: format!("unknown permission {raw:?}"),
                    })?
                },
            }),
            "site.permission.policy.set" => Ok(Self::SitePermissionPolicySet {
                permission: {
                    let raw = parse_required_string_arg(name, args, "permission")?;
                    SitePermissionKind::parse(&raw).ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: format!("unknown permission {raw:?}"),
                    })?
                },
                block_new: parse_bool_arg(name, args, "block_new", true)?,
            }),
            "sharing.toggle_mic" => Ok(Self::SharingToggleMic {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "sharing.toggle_camera" => Ok(Self::SharingToggleCamera {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "sharing.stop" => Ok(Self::SharingStop {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "sharing.focus_tab" => Ok(Self::SharingFocusTab {
                tab_id: TabId(parse_required_u64_arg(name, args, "tab_id")?),
            }),
            "login.save" => Ok(Self::LoginSave {
                guid: find_arg(args, "guid").map(str::to_string),
                origin: parse_required_string_arg(name, args, "origin")?,
                username: find_arg(args, "username").unwrap_or_default().to_string(),
                password: parse_required_string_arg(name, args, "password")?,
            }),
            "login.remove" => Ok(Self::LoginRemove {
                guid: parse_required_string_arg(name, args, "guid")?,
            }),
            "logins.remove_all" => Ok(Self::LoginsRemoveAll),
            "login.never_save.remove" => Ok(Self::LoginNeverSaveRemove {
                origin: parse_required_string_arg(name, args, "origin")?,
            }),
            "logins.import" => Ok(Self::LoginsImport {
                path: parse_required_string_arg(name, args, "path")?,
            }),
            "logins.export" => Ok(Self::LoginsExport {
                path: parse_required_string_arg(name, args, "path")?,
            }),
            "login.dropdown.move" => Ok(Self::LoginDropdownMove {
                delta: find_arg(args, "delta")
                    .map(|v| v.trim().parse::<i32>())
                    .transpose()
                    .map_err(|_| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: "delta must be a whole number".to_string(),
                    })?
                    .unwrap_or(1),
            }),
            "login.dropdown.pick" => Ok(Self::LoginDropdownPick {
                index: parse_optional_u64_arg(name, args, "index")?.map(|i| i as usize),
            }),
            "login.dropdown.close" => Ok(Self::LoginDropdownClose),
            "login.generate_password" => Ok(Self::LoginGeneratePassword {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "login.fill_saved" => Ok(Self::LoginFillSaved {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                guid: parse_required_string_arg(name, args, "guid")?,
            }),
            "passwords.set_primary" => Ok(Self::PasswordsSetPrimary {
                current: find_arg(args, "current").map(str::to_string),
                new: find_arg(args, "new").map(str::to_string).filter(|v| !v.is_empty()),
            }),
            "passwords.unlock" => Ok(Self::PasswordsUnlock {
                password: parse_required_string_arg(name, args, "password")?,
            }),
            "page.dialog.color" => Ok(Self::PageDialogColor {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                color: parse_required_string_arg(name, args, "color")?,
            }),
            "tab.close" => Ok(Self::TabClose {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                force: parse_bool_arg(name, args, "force", false)?,
            }),
            "tab.activate" => Ok(Self::TabActivate {
                tab_id: TabId(parse_required_u64_arg(name, args, "tab_id")?),
            }),
            "tab.next" => Ok(Self::TabNext),
            "tab.previous" => Ok(Self::TabPrevious),
            "tab.switch_recent" => Ok(Self::TabSwitchRecent),
            "location.focus" => Ok(Self::LocationFocus),
            "address_bar.open" => {
                let filter = match find_arg(args, "filter") {
                    None => crate::address_bar::AddressBarFilter::All,
                    Some(raw) => crate::address_bar::AddressBarFilter::parse(raw).ok_or_else(|| {
                        CommandError::InvalidArgument {
                            command: name.to_string(),
                            message: format!("unknown address bar filter `{raw}`"),
                        }
                    })?,
                };
                Ok(Self::AddressBarOpen {
                    new_tab: parse_bool_arg(name, args, "new_tab", false)?,
                    initial_query: find_arg(args, "initial_query").map(str::to_string),
                    filter,
                })
            }
            "address_bar.submit" => Ok(Self::AddressBarSubmit {
                input: parse_required_string_arg(name, args, "input")?,
                new_tab: parse_bool_arg(name, args, "new_tab", false)?,
            }),
            "address_bar.switch_to_tab" => Ok(Self::AddressBarSwitchToTab {
                tab_id: TabId(parse_required_u64_arg(name, args, "tab_id")?),
            }),
            "address_bar.copy_current_url" => Ok(Self::AddressBarCopyCurrentUrl),
            "palette.open" => Ok(Self::PaletteOpen {
                initial_query: find_arg(args, "initial_query").map(str::to_string),
            }),
            "site.panel.toggle" => Ok(Self::SitePanelToggle),
            "site.permission.set" => {
                let raw_perm = parse_required_string_arg(name, args, "permission")?;
                let permission = SitePermissionKind::parse(&raw_perm).ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("unknown site permission `{raw_perm}`"),
                })?;
                let raw_state = parse_required_string_arg(name, args, "state")?;
                let state = PermissionState::parse(&raw_state).ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("unknown permission state `{raw_state}`"),
                })?;
                Ok(Self::SitePermissionSet {
                    origin: find_arg(args, "origin").map(str::to_string),
                    permission,
                    state,
                })
            }
            "site.tracking_protection.toggle" => Ok(Self::SiteTrackingProtectionToggle {
                origin: find_arg(args, "origin").map(str::to_string),
            }),
            "site.clear_data" => Ok(Self::SiteClearData {
                origin: find_arg(args, "origin").map(str::to_string),
            }),
            "site.bookmark.toggle" => Ok(Self::SiteBookmarkToggle {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "site.screenshot" | "page.take_screenshot" => Ok(Self::SiteScreenshot {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "site.share" => Ok(Self::SiteShare {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "site.reader_mode.toggle" => Ok(Self::SiteReaderModeToggle {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "site.get_extensions" => Ok(Self::SiteGetExtensions {
                store: match find_arg(args, "store") {
                    None => crate::site_info::ExtensionStore::default(),
                    Some(value) => {
                        crate::site_info::ExtensionStore::parse(value).ok_or_else(|| CommandError::InvalidArgument {
                            command: name.to_string(),
                            message: format!("unknown store {value:?}, expected firefox or chrome"),
                        })?
                    }
                },
            }),
            "site.identity.open" => Ok(Self::SiteIdentityOpen),
            "page_info.open" => Ok(Self::PageInfoOpen {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                section: find_arg(args, "section")
                    .and_then(crate::site_info::PageInfoSection::parse)
                    .unwrap_or_default(),
            }),
            "site.clear_data.confirm" => Ok(Self::SiteClearDataConfirm {
                base_domain: parse_required_string_arg(name, args, "base_domain")?,
            }),
            "site.bookmark.edit" => Ok(Self::SiteBookmarkEdit {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "bookmark.update" => Ok(Self::BookmarkUpdate {
                bookmark_id: crate::model::BookmarkId(parse_required_u64_arg(name, args, "bookmark_id")?),
                title: parse_required_string_arg(name, args, "title")?,
                folder_id: parse_optional_u64_arg(name, args, "folder_id")?.unwrap_or(crate::model::BOOKMARKS_TOOLBAR),
                spaces: find_arg(args, "spaces")
                    .unwrap_or("")
                    .split(',')
                    .filter_map(|id| id.trim().parse::<u64>().ok())
                    .map(crate::model::SpaceId)
                    .collect(),
                url: find_arg(args, "url").map(str::to_string),
            }),
            "bookmark.remove" => Ok(Self::BookmarkRemove {
                bookmark_id: crate::model::BookmarkId(parse_required_u64_arg(name, args, "bookmark_id")?),
                undoable: parse_bool_arg(name, args, "undoable", false)?,
            }),
            "bookmark.open" => Ok(Self::BookmarkOpen {
                bookmark_id: crate::model::BookmarkId(parse_required_u64_arg(name, args, "bookmark_id")?),
                new_tab: parse_bool_arg(name, args, "new_tab", true)?,
                in_background: parse_bool_arg(name, args, "in_background", false)?,
            }),
            "bookmark.move" => Ok(Self::BookmarkMove {
                bookmark_id: crate::model::BookmarkId(parse_required_u64_arg(name, args, "bookmark_id")?),
                folder_id: parse_required_u64_arg(name, args, "folder_id")?,
                before: parse_optional_u64_arg(name, args, "before")?.map(crate::model::BookmarkId),
            }),
            "bookmark.restore" => Ok(Self::BookmarkRestore),
            "bookmark.folder.rename" => Ok(Self::BookmarkFolderRename {
                folder_id: parse_required_u64_arg(name, args, "folder_id")?,
                title: parse_required_string_arg(name, args, "title")?,
            }),
            "bookmark.folder.remove" => Ok(Self::BookmarkFolderRemove {
                folder_id: parse_required_u64_arg(name, args, "folder_id")?,
            }),
            "download.record_file" => Ok(Self::DownloadRecordFile {
                path: parse_required_string_arg(name, args, "path")?,
                url: find_arg(args, "url").unwrap_or("").to_string(),
            }),
            "bookmark.folder.create" => Ok(Self::BookmarkFolderCreate {
                parent: parse_optional_u64_arg(name, args, "parent")?.unwrap_or(crate::model::OTHER_BOOKMARKS),
                title: find_arg(args, "title").unwrap_or("New Folder").to_string(),
            }),
            "settings.set_search_engine" => Ok(Self::SettingsSetSearchEngine {
                name: parse_required_string_arg(name, args, "name")?,
                search_url: parse_required_string_arg(name, args, "search_url")?,
            }),
            "layout.toggle_compact_mode" => Ok(Self::LayoutToggleCompactMode),
            "sidebar.toggle_side" => Ok(Self::SidebarToggleSide),
            "folder.collapse_all" => Ok(Self::FolderCollapseAll),
            "folder.expand_all" => Ok(Self::FolderExpandAll),
            "navigation.back" => Ok(Self::NavigationBack {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                count: parse_optional_u64_arg(name, args, "count")?.map(|c| c.min(u64::from(u32::MAX)) as u32),
            }),
            "navigation.forward" => Ok(Self::NavigationForward {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                count: parse_optional_u64_arg(name, args, "count")?.map(|c| c.min(u64::from(u32::MAX)) as u32),
            }),
            "navigation.history_step" => {
                let raw_step = parse_required_string_arg(name, args, "step")?;
                let step = raw_step.parse::<i32>().map_err(|_| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("argument `step` expected i32, got `{raw_step}`"),
                })?;
                Ok(Self::NavigationHistoryStep {
                    tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                    step,
                })
            }
            "navigation.reload" => Ok(Self::NavigationReload {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                bypass_cache: parse_bool_arg(name, args, "bypass_cache", false)?,
            }),
            "navigation.home" => Ok(Self::NavigationHome),
            "toolbar.customize" => Ok(Self::ToolbarCustomize),
            "toolbar.customize_close" => Ok(Self::ToolbarCustomizeClose),
            "toolbar.item.set_visible" => Ok(Self::ToolbarItemSetVisible {
                item_id: parse_required_string_arg(name, args, "item_id")?,
                visible: parse_bool_arg(name, args, "visible", true)?,
            }),
            "toolbar.item.move" => Ok(Self::ToolbarItemMove {
                item_id: parse_required_string_arg(name, args, "item_id")?,
                delta: parse_required_string_arg(name, args, "delta")?.parse().map_err(|_| {
                    CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: "delta must be a whole number".to_string(),
                    }
                })?,
            }),
            "toolbar.reset" => Ok(Self::ToolbarReset),
            "address_bar.record_choice" => Ok(Self::AddressBarRecordChoice {
                used: args
                    .iter()
                    .find(|(key, _)| key == "used")
                    .map(|(_, value)| value.clone())
                    .filter(|value| !value.is_empty()),
                seen: parse_required_string_arg(name, args, "seen")?
                    .split('\n')
                    .filter(|id| !id.is_empty())
                    .map(str::to_string)
                    .collect(),
            }),
            "navigation.stop" => Ok(Self::NavigationStop {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "navigation.load_url" => Ok(Self::NavigationLoadUrl {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                input: parse_required_string_arg(name, args, "input")?,
            }),
            "space.switch" => Ok(Self::SpaceSwitch {
                space_id: SpaceId(parse_required_u64_arg(name, args, "space_id")?),
            }),
            "space.next" => Ok(Self::SpaceNext),
            "space.previous" => Ok(Self::SpacePrevious),
            "space.clear_tabs" => Ok(Self::SpaceClearTabs {
                space_id: parse_optional_u64_arg(name, args, "space_id")?.map(SpaceId),
            }),
            "tab.pin" => Ok(Self::TabPin {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "tab.unpin" => Ok(Self::TabUnpin {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "tab.toggle_pin" => Ok(Self::TabTogglePin {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "tab.unload" => Ok(Self::TabUnload {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "tab.reset_pin" => Ok(Self::TabResetPin {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "tab.pinned_close_action" => Ok(Self::TabPinnedCloseAction {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "tab.close_multiple" => Ok(Self::TabCloseMultiple {
                tab_ids: parse_u64_list_arg(name, args, "tab_ids")?
                    .into_iter()
                    .map(TabId)
                    .collect(),
            }),
            "tab.detach_to_new_window" => Ok(Self::TabDetachToNewWindow {
                tab_id: TabId(parse_required_u64_arg(name, args, "tab_id")?),
            }),
            "folder.unload_tabs" => Ok(Self::FolderUnloadTabs {
                folder_id: FolderId(parse_required_u64_arg(name, args, "folder_id")?),
            }),
            "folder.reorder" | "folder.move" => Ok(Self::FolderReorder {
                folder_id: FolderId(parse_required_u64_arg(name, args, "folder_id")?),
                target_index: parse_required_u64_arg(name, args, "target_index")? as usize,
                parent_folder_id: parse_optional_u64_arg(name, args, "parent_folder_id")?.map(FolderId),
            }),
            "tab.add_to_essentials" => Ok(Self::TabAddToEssentials {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "tab.remove_from_essentials" => Ok(Self::TabRemoveFromEssentials {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "tab.toggle_essential" => Ok(Self::TabToggleEssential {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "tab.toggle_mute" => Ok(Self::TabToggleMute {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "tab.duplicate" => Ok(Self::TabDuplicate {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "tab.rename" => Ok(Self::TabRename {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                title: parse_required_string_arg(name, args, "title")?,
            }),
            "tab.start_rename" => Ok(Self::TabStartRename {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "tab.move" => {
                let tab_id = TabId(parse_required_u64_arg(name, args, "tab_id")?);
                let index = parse_optional_u64_arg(name, args, "index")?.unwrap_or(0) as usize;
                let section = find_arg(args, "section").unwrap_or("normal");
                let target = match section {
                    "normal" => TabMoveTarget::Normal {
                        space_id: parse_optional_u64_arg(name, args, "space_id")?.map(SpaceId),
                        index,
                    },
                    "pinned" => TabMoveTarget::Pinned {
                        space_id: parse_optional_u64_arg(name, args, "space_id")?.map(SpaceId),
                        index,
                    },
                    "folder" => TabMoveTarget::Folder {
                        folder_id: FolderId(parse_required_u64_arg(name, args, "folder_id")?),
                        index,
                    },
                    "essential" => TabMoveTarget::Essential { index },
                    other => {
                        return Err(CommandError::InvalidArgument {
                            command: name.to_string(),
                            message: format!("unknown tab.move section `{other}`"),
                        });
                    }
                };
                Ok(Self::TabMove { tab_id, target })
            }
            "tab.move_to_folder" => {
                if find_arg(args, "tab_ids").is_some() {
                    Ok(Self::TabsMoveToFolder {
                        tab_ids: parse_u64_list_arg(name, args, "tab_ids")?
                            .into_iter()
                            .map(TabId)
                            .collect(),
                        folder_id: parse_optional_u64_arg(name, args, "folder_id")?.map(FolderId),
                    })
                } else {
                    Ok(Self::TabMoveToFolder {
                        tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                        folder_id: parse_optional_u64_arg(name, args, "folder_id")?.map(FolderId),
                    })
                }
            }
            "tabs.move_to_folder" => Ok(Self::TabsMoveToFolder {
                tab_ids: parse_u64_list_arg(name, args, "tab_ids")?
                    .into_iter()
                    .map(TabId)
                    .collect(),
                folder_id: parse_optional_u64_arg(name, args, "folder_id")?.map(FolderId),
            }),
            "tab.move_to_space" => Ok(Self::TabMoveToSpace {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                space_id: SpaceId(parse_required_u64_arg(name, args, "space_id")?),
            }),
            "folder.create" | "folder.new" => Ok(Self::FolderCreate {
                name: find_arg(args, "name").map(str::to_string),
                space_id: parse_optional_u64_arg(name, args, "space_id")?.map(SpaceId),
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                parent_folder_id: parse_optional_u64_arg(name, args, "parent_folder_id")?.map(FolderId),
            }),
            "folder.group_tabs" => Ok(Self::FolderGroupTabs {
                name: find_arg(args, "name").map(str::to_string),
                tab_ids: parse_u64_list_arg(name, args, "tab_ids")?
                    .into_iter()
                    .map(TabId)
                    .collect(),
                force_new: parse_bool_arg(name, args, "force_new", false)?,
                parent_folder_id: parse_optional_u64_arg(name, args, "parent_folder_id")?.map(FolderId),
            }),
            "folder.rename" => Ok(Self::FolderRename {
                folder_id: FolderId(parse_required_u64_arg(name, args, "folder_id")?),
                name: parse_required_string_arg(name, args, "name")?,
            }),
            "folder.start_rename" => Ok(Self::FolderStartRename {
                folder_id: FolderId(parse_required_u64_arg(name, args, "folder_id")?),
            }),
            "folder.delete" => Ok(Self::FolderDelete {
                folder_id: FolderId(parse_required_u64_arg(name, args, "folder_id")?),
            }),
            "folder.unpack" => Ok(Self::FolderUnpack {
                folder_id: FolderId(parse_required_u64_arg(name, args, "folder_id")?),
            }),
            "folder.toggle_collapsed" => Ok(Self::FolderToggleCollapsed {
                folder_id: FolderId(parse_required_u64_arg(name, args, "folder_id")?),
            }),
            "notification.dismiss" => Ok(Self::NotificationDismiss {
                notification_id: NotificationId(parse_required_u64_arg(name, args, "notification_id")?),
            }),
            "split.add" => {
                if find_arg(args, "tab_id").is_none() {
                    return Ok(Self::Splits(crate::split_actions::SplitAction::AddPick));
                }
                let tab_id = TabId(parse_required_u64_arg(name, args, "tab_id")?);
                let direction = match find_arg(args, "direction").unwrap_or("horizontal") {
                    "horizontal" => SplitDirection::Horizontal,
                    "vertical" => SplitDirection::Vertical,
                    "grid" => SplitDirection::Grid,
                    other => {
                        return Err(CommandError::InvalidArgument {
                            command: name.to_string(),
                            message: format!("unknown split direction `{other}`"),
                        });
                    }
                };
                Ok(Self::SplitAdd { tab_id, direction })
            }
            "panel.toggle" => Ok(Self::PanelToggle {
                panel_id: SidePanelId::new(parse_required_string_arg(name, args, "panel_id")?),
            }),
            "panel.open" => Ok(Self::PanelOpen {
                panel_id: SidePanelId::new(parse_required_string_arg(name, args, "panel_id")?),
                focus: parse_bool_arg(name, args, "focus", true)?,
            }),
            "panel.close" => Ok(Self::PanelClose {
                panel_id: SidePanelId::new(parse_required_string_arg(name, args, "panel_id")?),
            }),
            "panel.set_layout" => {
                let raw = parse_required_string_arg(name, args, "layout")?;
                let layout = match raw.trim().to_ascii_lowercase().as_str() {
                    "float" => SidePanelLayout::Float,
                    "slide" => SidePanelLayout::Slide,
                    "split" => SidePanelLayout::Split,
                    other => {
                        return Err(CommandError::InvalidArgument {
                            command: name.to_string(),
                            message: format!("unknown side panel layout `{other}`"),
                        });
                    }
                };
                Ok(Self::PanelSetLayout {
                    panel_id: SidePanelId::new(parse_required_string_arg(name, args, "panel_id")?),
                    layout,
                })
            }
            "panel.set_side" => {
                let raw = parse_required_string_arg(name, args, "side")?;
                let side = match raw.trim().to_ascii_lowercase().as_str() {
                    "left" => SidePanelSide::Left,
                    "right" => SidePanelSide::Right,
                    other => {
                        return Err(CommandError::InvalidArgument {
                            command: name.to_string(),
                            message: format!("unknown side panel side `{other}`"),
                        });
                    }
                };
                Ok(Self::PanelSetSide {
                    panel_id: SidePanelId::new(parse_required_string_arg(name, args, "panel_id")?),
                    side,
                })
            }
            "panel.set_width" => {
                let raw = parse_required_string_arg(name, args, "width")?;
                let width = raw.parse::<f32>().map_err(|_| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("argument `width` expected number, got `{raw}`"),
                })?;
                Ok(Self::PanelSetWidth {
                    panel_id: SidePanelId::new(parse_required_string_arg(name, args, "panel_id")?),
                    width,
                })
            }
            "panel.reset_width" => Ok(Self::PanelResetWidth {
                panel_id: SidePanelId::new(parse_required_string_arg(name, args, "panel_id")?),
            }),
            "agent.toggle" | "zendia.chat.toggle" => Ok(Self::AgentToggle),
            "agent.ask" => Ok(Self::AgentAsk),
            "agent.send" => Ok(Self::AgentSend {
                conversation_id: parse_optional_u64_arg(name, args, "conversation_id")?.map(ConversationId),
                agent_id: find_arg(args, "agent_id").map(AgentId::new),
                prompt: parse_required_string_arg(name, args, "prompt")?,
            }),
            "agent.send_with_files" => {
                let files = find_arg(args, "files")
                    .map(|raw| {
                        raw.split(',')
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                Ok(Self::AgentSendWithFiles {
                    conversation_id: parse_optional_u64_arg(name, args, "conversation_id")?.map(ConversationId),
                    agent_id: find_arg(args, "agent_id").map(AgentId::new),
                    prompt: find_arg(args, "prompt").unwrap_or("").to_string(),
                    files,
                })
            }
            "agent.stop" => Ok(Self::AgentStop {
                conversation_id: parse_optional_u64_arg(name, args, "conversation_id")?.map(ConversationId),
            }),
            "agent.new" => Ok(Self::AgentNew {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                agent_id: find_arg(args, "agent_id").map(AgentId::new),
            }),
            "agent.select" => Ok(Self::AgentSelect {
                agent_id: find_arg(args, "agent_id").map(AgentId::new),
            }),
            "agent.select_and_open" => Ok(Self::AgentSelectAndOpen {
                agent_id: AgentId::new(parse_required_string_arg(name, args, "agent_id")?),
            }),
            "agent.cycle" => {
                let direction = match find_arg(args, "direction") {
                    Some("previous") | Some("-1") => -1,
                    _ => 1,
                };
                Ok(Self::AgentCycle { direction })
            }
            "agent.model" | "agent.set_model" => Ok(Self::AgentModel {
                agent_id: find_arg(args, "agent_id").map(AgentId::new),
                model_id: find_arg(args, "model_id").filter(|s| !s.is_empty()).map(ModelId::new),
            }),
            "agent.set_effort" => {
                let effort = match find_arg(args, "effort") {
                    None | Some("") | Some("default") => None,
                    Some(raw) => Some(ModelEffort::parse(raw).ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: format!("unknown effort level `{raw}`"),
                    })?),
                };
                Ok(Self::AgentSetEffort {
                    agent_id: find_arg(args, "agent_id").map(AgentId::new),
                    effort,
                })
            }
            "agent.set_context" => Ok(Self::AgentSetContext {
                agent_id: find_arg(args, "agent_id").map(AgentId::new),
                context_id: parse_required_string_arg(name, args, "context_id")?,
            }),
            "agent.confirm" => Ok(Self::AgentConfirm {
                conversation_id: ConversationId(parse_required_u64_arg(name, args, "conversation_id")?),
                step_id: StepId(parse_required_u64_arg(name, args, "step_id")?),
                allow: parse_bool_arg(name, args, "allow", false)?,
            }),
            "agent.switch_conversation" => Ok(Self::AgentSwitchConversation {
                conversation_id: ConversationId(parse_required_u64_arg(name, args, "conversation_id")?),
            }),
            "agent.mark_seen" => Ok(Self::AgentMarkSeen {
                conversation_id: ConversationId(parse_required_u64_arg(name, args, "conversation_id")?),
            }),
            "agent.instructions.open" => Ok(Self::AgentOpenInstructions),
            "agent.instructions.add" => Ok(Self::AgentInstructionAdd),
            "agent.instructions.update" => Ok(Self::AgentInstructionUpdate {
                id: InstructionId(parse_required_u64_arg(name, args, "id")?),
                enabled: find_arg(args, "enabled").map(|v| v == "true"),
                title: find_arg(args, "title").map(str::to_string),
                text: find_arg(args, "text").map(str::to_string),
            }),
            "agent.instructions.remove" => Ok(Self::AgentInstructionRemove {
                id: InstructionId(parse_required_u64_arg(name, args, "id")?),
            }),
            "agent.instructions.set_file" => Ok(Self::AgentInstructionSetFile {
                id: InstructionId(parse_required_u64_arg(name, args, "id")?),
                file: find_arg(args, "name").map(|file_name| InstructionAttachment {
                    name: file_name.to_string(),
                    path: find_arg(args, "path").unwrap_or(file_name).to_string(),
                    size_bytes: find_arg(args, "size_bytes")
                        .and_then(|s| s.parse::<u64>().ok())
                        .unwrap_or(0),
                    kind: crate::agent::AttachmentKind::from_filename(file_name),
                }),
            }),
            "agent.summarize_captcha" => Ok(Self::AgentSummarizeCaptcha {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "agent.resume_captcha" => Ok(Self::AgentResumeCaptcha {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "agent.log" => Ok(Self::AgentLog {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "agent.list" | "zendia.agents.toggle" => Ok(Self::AgentList),
            "agent.refresh" => Ok(Self::AgentRefresh),
            "agent.mention" => Ok(Self::AgentMention {
                tab_ids: if find_arg(args, "tab_ids").is_some() {
                    parse_u64_list_arg(name, args, "tab_ids")?
                        .into_iter()
                        .map(TabId)
                        .collect()
                } else {
                    parse_optional_u64_arg(name, args, "tab_id")?
                        .map(TabId)
                        .into_iter()
                        .collect()
                },
            }),
            "agent.dismiss" => Ok(Self::AgentDismiss {
                conversation_id: ConversationId(parse_required_u64_arg(name, args, "conversation_id")?),
            }),
            "agent.observe" => Ok(Self::AgentObserve {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "agent.act" => Ok(Self::AgentAct {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                action: find_arg(args, "action").map(str::to_string),
            }),
            "agent.extract" => Ok(Self::AgentExtract {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                selector: find_arg(args, "selector").map(str::to_string),
            }),
            "agent.fetch" => Ok(Self::AgentFetch {
                url: find_arg(args, "url").map(str::to_string),
            }),
            "agent.version" => Ok(Self::AgentVersion),
            "agent.capture_region" => Ok(Self::AgentCaptureRegion {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "debug.sample_agent" => Ok(Self::DebugSampleAgent),
            "debug.toggle_agent_service" => Ok(Self::DebugToggleAgentService),
            "webchat.toggle" | "zendia.webchat.toggle" => Ok(Self::WebChatToggle),
            "webchat.select_site" => Ok(Self::WebChatSelectSite {
                site_id: ChatSiteId::new(parse_required_string_arg(name, args, "site_id")?),
            }),
            "webchat.add_site" => Ok(Self::WebChatAddSite {
                name: find_arg(args, "name").map(ToOwned::to_owned),
                url: parse_required_string_arg(name, args, "url")?,
            }),
            "webchat.remove_site" => Ok(Self::WebChatRemoveSite {
                site_id: ChatSiteId::new(parse_required_string_arg(name, args, "site_id")?),
            }),
            "webchat.reload" => Ok(Self::WebChatReload {
                site_id: find_arg(args, "site_id").map(ChatSiteId::new),
            }),
            "webchat.new_chat" => Ok(Self::WebChatNewChat {
                site_id: find_arg(args, "site_id").map(ChatSiteId::new),
            }),
            "webchat.open_in_tab" => Ok(Self::WebChatOpenInTab {
                site_id: find_arg(args, "site_id").map(ChatSiteId::new),
            }),
            "webchat.set_dictating" => Ok(Self::WebChatSetDictating {
                listening: find_arg(args, "listening")
                    .is_some_and(|value| matches!(value.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes")),
            }),
            "webchat.ask" | "webchat.ask_all" => {
                let is_all = name == "webchat.ask_all"
                    || find_arg(args, "all")
                        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes"))
                    || find_arg(args, "site_id") == Some("*");
                let has_rich_args = is_all
                    || find_arg(args, "prompt_id").is_some()
                    || find_arg(args, "kind").is_some()
                    || find_arg(args, "send").is_some()
                    || find_arg(args, "lang").is_some()
                    || find_arg(args, "tab_id").is_some()
                    || find_arg(args, "tab_ids").is_some()
                    || find_arg(args, "link_url").is_some()
                    || find_arg(args, "media_url").is_some()
                    || find_arg(args, "click_x").is_some()
                    || find_arg(args, "click_y").is_some()
                    || find_arg(args, "image_mark").is_some();
                if !has_rich_args {
                    match (find_arg(args, "site_id"), find_arg(args, "prompt")) {
                        (None, None) => Ok(Self::YankWebChat(
                            crate::yank_webchat_actions::YankWebChatAction::WebChatAskPrompt,
                        )),
                        _ => Ok(Self::WebChatAsk {
                            site_id: ChatSiteId::new(parse_required_string_arg(name, args, "site_id")?),
                            prompt: parse_required_string_arg(name, args, "prompt")?,
                        }),
                    }
                } else {
                    let target = if is_all {
                        crate::webchat::WebChatAskTarget::All
                    } else {
                        crate::webchat::WebChatAskTarget::Site(
                            find_arg(args, "site_id")
                                .filter(|s| !s.trim().is_empty() && *s != "*")
                                .map(ChatSiteId::new),
                        )
                    };
                    let tab_id = parse_optional_u64_arg(name, args, "tab_id")?.map(TabId);
                    let tab_ids = find_arg(args, "tab_ids")
                        .map(|raw| {
                            raw.split(',')
                                .filter_map(|p| p.trim().parse::<u64>().ok())
                                .map(TabId)
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    let kind = find_arg(args, "kind").and_then(crate::webchat::AskKind::parse);
                    let send = find_arg(args, "send")
                        .map(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "false" | "0" | "no"))
                        .unwrap_or(true);
                    Ok(Self::WebChatAskRun {
                        request: Box::new(crate::webchat::WebChatAskRequest {
                            target,
                            tab_id,
                            tab_ids,
                            prompt_id: find_arg(args, "prompt_id")
                                .filter(|s| !s.trim().is_empty())
                                .map(str::to_string),
                            literal_prompt: find_arg(args, "prompt")
                                .filter(|s| !s.trim().is_empty())
                                .map(str::to_string),
                            kind,
                            lang: find_arg(args, "lang")
                                .filter(|s| !s.trim().is_empty())
                                .map(str::to_string),
                            send,
                            link_url: find_arg(args, "link_url")
                                .filter(|s| !s.trim().is_empty())
                                .map(str::to_string),
                            link_text: find_arg(args, "link_text")
                                .filter(|s| !s.trim().is_empty())
                                .map(str::to_string),
                            media_url: find_arg(args, "media_url")
                                .filter(|s| !s.trim().is_empty())
                                .map(str::to_string),
                            click_x: find_arg(args, "click_x").and_then(|v| v.parse::<f32>().ok()),
                            click_y: find_arg(args, "click_y").and_then(|v| v.parse::<f32>().ok()),
                            image_mark: find_arg(args, "image_mark")
                                .filter(|s| !s.trim().is_empty())
                                .map(str::to_string),
                        }),
                    })
                }
            }
            "webchat.set_language" => Ok(Self::WebChatSetLanguage {
                code: parse_required_string_arg(name, args, "code")?,
            }),
            "webchat.ask_prepared" => Ok(Self::WebChatAskPrepared {
                token: parse_required_string_arg(name, args, "token")?,
                prompt_id: parse_required_string_arg(name, args, "prompt_id")?,
                send: find_arg(args, "send")
                    .map(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "false" | "0" | "no"))
                    .unwrap_or(true),
            }),
            "webchat.pick_image_chosen" => Ok(Self::WebChatPickImageChosen {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                mark: parse_required_string_arg(name, args, "mark")?,
                site_id: find_arg(args, "site_id")
                    .filter(|s| !s.trim().is_empty() && *s != "*")
                    .map(ChatSiteId::new),
                all: find_arg(args, "all")
                    .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes")),
            }),
            "webchat.attach" => {
                let site_id = find_arg(args, "site_id")
                    .filter(|s| !s.trim().is_empty())
                    .map(ChatSiteId::new);
                let mut paths = Vec::new();
                if let Some(single) = find_arg(args, "path").filter(|s| !s.trim().is_empty()) {
                    paths.push(std::path::PathBuf::from(single));
                }
                if let Some(multi) = find_arg(args, "paths") {
                    for part in multi.split('\n').map(str::trim).filter(|s| !s.is_empty()) {
                        paths.push(std::path::PathBuf::from(part));
                    }
                }
                let image_url = find_arg(args, "image_url")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let image_path = find_arg(args, "image_path")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(std::path::PathBuf::from);
                let title = find_arg(args, "title")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let source_tab_id = parse_optional_u64_arg(name, args, "tab_id")?.map(TabId);
                let image = if image_url.is_some() || image_path.is_some() {
                    Some(Box::new(crate::webchat::WebChatImageAttachment {
                        url: image_url,
                        path: image_path,
                        title,
                        source_tab_id,
                        bytes: None,
                        mime: None,
                    }))
                } else {
                    None
                };
                if paths.is_empty() && image.is_none() {
                    return Err(CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: "expected `path`, `paths`, `image_url`, or `image_path`".to_string(),
                    });
                }
                Ok(Self::WebChatAttach { site_id, paths, image })
            }
            "webchat.drop_data" => {
                let site_id = find_arg(args, "site_id")
                    .filter(|s| !s.trim().is_empty())
                    .map(ChatSiteId::new);
                let text = find_arg(args, "text")
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_string);
                let mut urls = Vec::new();
                if let Some(u) = find_arg(args, "url").filter(|s| !s.trim().is_empty()) {
                    urls.push(u.trim().to_string());
                }
                if let Some(raw) = find_arg(args, "urls") {
                    for line in raw.lines().map(str::trim).filter(|s| !s.is_empty()) {
                        urls.push(line.to_string());
                    }
                }
                let title = find_arg(args, "title")
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_string);
                if text.is_none() && urls.is_empty() {
                    return Err(CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: "expected `text`, `url`, or `urls`".to_string(),
                    });
                }
                Ok(Self::WebChatDropData {
                    site_id,
                    text,
                    urls,
                    title,
                    local_x: find_arg(args, "x").and_then(|s| s.parse::<f32>().ok()),
                    local_y: find_arg(args, "y").and_then(|s| s.parse::<f32>().ok()),
                })
            }
            "webchat.account_select" => Ok(Self::WebChatAccountSelect {
                account_id: parse_required_string_arg(name, args, "account_id")?,
            }),
            "webchat.account_add" => Ok(Self::WebChatAccountAdd {
                name: find_arg(args, "name")
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_string),
            }),
            "webchat.account_remove" => Ok(Self::WebChatAccountRemove {
                account_id: parse_required_string_arg(name, args, "account_id")?,
            }),
            "webchat.account_same_as_browser" => Ok(Self::WebChatAccountSetSameAsBrowser {
                enabled: parse_bool_arg(name, args, "enabled", true)?,
            }),
            "theme.set" => {
                let scheme = match find_arg(args, "scheme") {
                    None => None,
                    Some("system") => Some(ThemeScheme::System),
                    Some("light") => Some(ThemeScheme::Light),
                    Some("dark") => Some(ThemeScheme::Dark),
                    Some(other) => {
                        return Err(CommandError::InvalidArgument {
                            command: name.to_string(),
                            message: format!("unknown theme scheme `{other}`"),
                        });
                    }
                };
                Ok(Self::ThemeSet {
                    scheme,
                    overrides: None,
                })
            }
            "layout.set_toolbar_layout" => {
                let raw = parse_required_string_arg(name, args, "layout")?;
                let layout = match raw.as_str() {
                    "single" => ToolbarLayout::Single,
                    "multiple" => ToolbarLayout::Multiple,
                    "collapsed" => ToolbarLayout::Collapsed,
                    other => {
                        return Err(CommandError::InvalidArgument {
                            command: name.to_string(),
                            message: format!("unknown toolbar layout `{other}`"),
                        });
                    }
                };
                Ok(Self::LayoutSetToolbarLayout { layout })
            }
            "layout.set_compact_mode" => Ok(Self::LayoutSetCompactMode {
                enabled: parse_bool_arg(name, args, "enabled", false)?,
            }),
            "sidebar.toggle_expanded" => Ok(Self::SidebarToggleExpanded),
            "sidebar.set_expanded" => Ok(Self::SidebarSetExpanded {
                expanded: parse_bool_arg(name, args, "expanded", true)?,
            }),
            "sidebar.set_side" => {
                let raw = parse_required_string_arg(name, args, "side")?;
                let side = match raw.as_str() {
                    "left" => SidebarSide::Left,
                    "right" => SidebarSide::Right,
                    other => {
                        return Err(CommandError::InvalidArgument {
                            command: name.to_string(),
                            message: format!("unknown sidebar side `{other}`"),
                        });
                    }
                };
                Ok(Self::SidebarSetSide { side })
            }
            "sidebar.set_width" => {
                let raw = parse_required_string_arg(name, args, "width")?;
                let width = raw.parse::<f32>().map_err(|_| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("argument `width` expected number, got `{raw}`"),
                })?;
                Ok(Self::SidebarSetWidth { width })
            }
            "debug.cycle_input_state" => Ok(Self::DebugCycleInputState),
            "vim.set_enabled" => Ok(Self::VimSetEnabled {
                enabled: parse_bool_arg(name, args, "enabled", true)?,
            }),
            "zoom.in" => Ok(Self::ZoomIn {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "zoom.out" => Ok(Self::ZoomOut {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "zoom.reset" => Ok(Self::ZoomReset {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "menu.app.toggle" => Ok(Self::MenuAppToggle),
            "app.about" => Ok(Self::AppAbout),
            "app.check_updates" => Ok(Self::AppCheckUpdates),
            "app.download_update" => Ok(Self::AppDownloadUpdate),
            "app.restart_to_update" => Ok(Self::AppRestartToUpdate),
            "app.dismiss_update_prompt" => Ok(Self::AppDismissUpdatePrompt),
            "app.set_update_status" => {
                let raw = parse_required_string_arg(name, args, "status")?;
                let status = crate::menus::AboutUpdateStatus::from_preset(&raw).ok_or_else(|| {
                    CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: format!("unknown status `{raw}`"),
                    }
                })?;
                Ok(Self::AppSetUpdateStatus { status })
            }
            "profiles.open" => Ok(Self::ProfileManagerOpen),
            "profiles.close" => Ok(Self::ProfileManagerClose),
            "profiles.new" => Ok(Self::ProfileNameNew),
            "profiles.create" => {
                let (symbol, colour) = parse_profile_look(name, args)?;
                Ok(Self::ProfileCreate {
                    name: find_arg(args, "name").unwrap_or_default().to_string(),
                    symbol,
                    colour,
                    directory: find_arg(args, "directory").map(ToString::to_string),
                })
            }
            "profiles.edit" => {
                let (symbol, colour) = parse_profile_look(name, args)?;
                Ok(Self::ProfileEdit {
                    profile_id: parse_required_string_arg(name, args, "profile_id")?,
                    name: find_arg(args, "name").map(ToString::to_string),
                    symbol,
                    colour,
                })
            }
            "profiles.delete" => Ok(Self::ProfileDelete {
                profile_id: parse_required_string_arg(name, args, "profile_id")?,
                delete_files: parse_bool_arg(name, args, "delete_files", false)?,
            }),
            "profiles.set_default" => Ok(Self::ProfileSetDefault {
                profile_id: parse_required_string_arg(name, args, "profile_id")?,
            }),
            "profiles.set_ask_at_startup" => Ok(Self::ProfileSetAskAtStartup {
                enabled: parse_bool_arg(name, args, "enabled", true)?,
            }),
            "profiles.copy" => {
                let raw = parse_required_string_arg(name, args, "item")?;
                let item =
                    crate::profiles::copy::ProfileItem::parse(&raw).ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: format!("`{raw}` can't be copied between profiles"),
                    })?;
                Ok(Self::ProfileCopy { item })
            }
            "profiles.launch" => Ok(Self::ProfileLaunch {
                profile_id: parse_required_string_arg(name, args, "profile_id")?,
            }),
            "privacy.clear_history.open" | "privacy.clear_data.open" => {
                let mode = match find_arg(args, "mode") {
                    Some(raw) => crate::privacy::ClearDataDialogMode::parse(raw).ok_or_else(|| {
                        CommandError::InvalidArgument {
                            command: name.to_string(),
                            message: format!("unknown clear data mode `{raw}`"),
                        }
                    })?,
                    None => crate::privacy::ClearDataDialogMode::ClearHistory,
                };
                Ok(Self::ClearDataDialogOpen {
                    mode,
                    from_settings: parse_bool_arg(name, args, "from_settings", false)?,
                })
            }
            "privacy.clear_data.close" => Ok(Self::ClearDataDialogClose),
            "privacy.clear_data.set_time_span" => {
                let raw = parse_required_string_arg(name, args, "time_span")?;
                let time_span =
                    crate::privacy::ClearTimeSpan::parse(&raw).ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: format!("unknown clear time span `{raw}`"),
                    })?;
                Ok(Self::ClearDataSetTimeSpan { time_span })
            }
            "privacy.clear_data.toggle_item" => {
                let raw = parse_required_string_arg(name, args, "item")?;
                let item = crate::privacy::ClearDataItem::parse(&raw).ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("unknown clear data item `{raw}`"),
                })?;
                Ok(Self::ClearDataToggleItem {
                    item,
                    checked: parse_bool_arg(name, args, "checked", true)?,
                })
            }
            "privacy.clear_data.confirm" => Ok(Self::ClearDataConfirm),
            "privacy.refresh_engine" => Ok(Self::PrivacyRefreshEngineSettings),
            "privacy.set_gpc" => Ok(Self::PrivacySetGlobalPrivacyControl {
                enabled: parse_bool_arg(name, args, "enabled", true)?,
            }),
            "privacy.set_content_blocker" => Ok(Self::PrivacySetContentBlockerEnabled {
                enabled: parse_bool_arg(name, args, "enabled", true)?,
            }),
            "privacy.set_content_blocker_for_site" => Ok(Self::PrivacySetContentBlockerForSite {
                site: parse_required_string_arg(name, args, "site")?,
                enabled: parse_bool_arg(name, args, "enabled", true)?,
            }),
            "privacy.content_blocker.clear_exceptions" => Ok(Self::PrivacyContentBlockerClearExceptions),
            "privacy.set_doh" => {
                let mode = match find_arg(args, "mode") {
                    Some(raw) => {
                        Some(
                            crate::privacy::DohMode::parse(raw).ok_or_else(|| CommandError::InvalidArgument {
                                command: name.to_string(),
                                message: format!("unknown DoH mode `{raw}`"),
                            })?,
                        )
                    }
                    None => None,
                };
                let provider =
                    match find_arg(args, "provider") {
                        Some(raw) => Some(crate::privacy::DohProvider::parse(raw).ok_or_else(|| {
                            CommandError::InvalidArgument {
                                command: name.to_string(),
                                message: format!("unknown DoH provider `{raw}`"),
                            }
                        })?),
                        None => None,
                    };
                let custom_uri = find_arg(args, "custom_uri").map(ToString::to_string);
                let custom_type = match find_arg(args, "custom_type") {
                    Some(raw) => Some(crate::privacy::EngineDnsType::parse(raw).ok_or_else(|| {
                        CommandError::InvalidArgument {
                            command: name.to_string(),
                            message: format!("unknown DNS type `{raw}`"),
                        }
                    })?),
                    None => None,
                };
                let dnssec = if find_arg(args, "dnssec").is_some() {
                    Some(parse_bool_arg(name, args, "dnssec", false)?)
                } else {
                    None
                };
                Ok(Self::PrivacySetDoh {
                    mode,
                    provider,
                    custom_uri,
                    custom_type,
                    dnssec,
                })
            }
            "privacy.doh.exception_add" => Ok(Self::PrivacyDohExceptionAdd {
                host: parse_required_string_arg(name, args, "host")?,
            }),
            "privacy.doh.exception_remove" => Ok(Self::PrivacyDohExceptionRemove {
                host: parse_required_string_arg(name, args, "host")?,
            }),
            "privacy.cookie_exception.set" => {
                let policy = match find_arg(args, "policy") {
                    Some(raw) => crate::privacy::CookieExceptionPolicy::parse(raw).ok_or_else(|| {
                        CommandError::InvalidArgument {
                            command: name.to_string(),
                            message: format!("unknown cookie exception policy `{raw}`"),
                        }
                    })?,
                    None => crate::privacy::CookieExceptionPolicy::Allow,
                };
                Ok(Self::PrivacyCookieExceptionSet {
                    host: parse_required_string_arg(name, args, "host")?,
                    policy,
                })
            }
            "privacy.cookie_exception.remove" => Ok(Self::PrivacyCookieExceptionRemove {
                host: parse_required_string_arg(name, args, "host")?,
            }),
            "privacy.cookie_exceptions.clear" => Ok(Self::PrivacyCookieExceptionsClear),
            "privacy.set_https_only" => {
                let raw = parse_required_string_arg(name, args, "mode")?;
                let mode = crate::privacy::HttpsOnlyMode::parse(&raw).ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("unknown HTTPS-Only mode `{raw}`"),
                })?;
                Ok(Self::PrivacySetHttpsOnly { mode })
            }
            "privacy.https_only.exception_add" => Ok(Self::PrivacyHttpsOnlyExceptionAdd {
                host: parse_required_string_arg(name, args, "host")?,
            }),
            "privacy.https_only.exception_remove" => Ok(Self::PrivacyHttpsOnlyExceptionRemove {
                host: parse_required_string_arg(name, args, "host")?,
            }),
            "privacy.certificates.open" => Ok(Self::PrivacyCertificatesOpen),
            "privacy.certificates.close" => Ok(Self::PrivacyCertificatesClose),
            "app.quit" => {
                if parse_bool_arg(name, args, "from_shortcut", false)? {
                    Ok(Self::AppQuitShortcut)
                } else {
                    Ok(Self::AppQuit)
                }
            }
            "app.quit_shortcut" => Ok(Self::AppQuitShortcut),
            "window.focus" => Ok(Self::WindowFocus {
                window_id: crate::model::WindowId(parse_required_u64_arg(name, args, "window_id")?),
            }),
            "window.reopen_closed" => Ok(Self::WindowReopenClosed {
                index: parse_optional_u64_arg(name, args, "index")?.map(|v| v as usize),
            }),
            "window.reopen_all_closed" => Ok(Self::WindowReopenAllClosed),
            "window.close_warning_answer" => {
                let raw = parse_required_string_arg(name, args, "action")?;
                let action =
                    crate::windows::CloseWarningAction::parse(&raw).ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: format!("unknown close warning action `{raw}`"),
                    })?;
                let ask_again = parse_bool_arg(name, args, "ask_again", true)?;
                Ok(Self::CloseWarningAnswer { action, ask_again })
            }
            "page.open_link_in_new_window" => Ok(Self::PageOpenLinkInNewWindow {
                url: parse_required_string_arg(name, args, "url")?,
            }),
            "page.open_link_in_private_window" => Ok(Self::PageOpenLinkInPrivateWindow {
                url: parse_required_string_arg(name, args, "url")?,
            }),
            "page.inspect_element" => Ok(Self::PageInspectElement {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "page.copy_image" => Ok(Self::PageCopyImage {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "page.undo" => Ok(Self::PageUndo {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "page.redo" => Ok(Self::PageRedo {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "page.copy_link_to_highlight" => Ok(Self::PageCopyLinkToHighlight {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "page.look_up" => Ok(Self::PageLookUp {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                text: find_arg(args, "text")
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty()),
            }),
            "page.search_selected_text" => Ok(Self::PageSearchSelectedText {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                query: parse_required_string_arg(name, args, "query")?,
            }),
            "page.report_issue" => Ok(Self::PageReportIssue {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "page.report_issue.send" => Ok(Self::PageReportIssueSubmit {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                website: parse_required_string_arg(name, args, "website")?,
                description: find_arg(args, "description").unwrap_or_default().to_string(),
            }),
            "page.report_issue.close" => Ok(Self::PageReportIssueClose),
            "search_suggestions.fetch" => Ok(Self::SearchSuggestionsFetch {
                query: find_arg(args, "query").unwrap_or_default().to_string(),
                filter: match find_arg(args, "filter").unwrap_or("all") {
                    "tabs" => crate::address_bar::AddressBarFilter::Tabs,
                    "bookmarks" => crate::address_bar::AddressBarFilter::Bookmarks,
                    "history" => crate::address_bar::AddressBarFilter::History,
                    "search" => crate::address_bar::AddressBarFilter::Search,
                    _ => crate::address_bar::AddressBarFilter::All,
                },
            }),
            "search_suggestions.clear" => Ok(Self::SearchSuggestionsClear),
            "search_engine.add_custom" => Ok(Self::SearchEngineAddCustom {
                name: parse_required_string_arg(name, args, "name")?,
                search_url: parse_required_string_arg(name, args, "search_url")?,
                suggestions_url: find_arg(args, "suggestions_url")
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                make_default: parse_bool_arg(name, args, "make_default", true)?,
            }),
            "help.shortcuts" => Ok(Self::HelpShortcuts),
            "help.release_notes" => Ok(Self::HelpReleaseNotes),
            "page.cut" => Ok(Self::PageCut {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "page.copy" => Ok(Self::PageCopy {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "page.paste" => Ok(Self::PagePaste {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                match_style: parse_bool_arg(name, args, "match_style", false)?,
            }),
            "page.paste_and_match_style" => Ok(Self::PagePaste {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                match_style: true,
            }),
            "page.select_all" => Ok(Self::PageSelectAll {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "page.copy_link" | "page.copy_image_address" | "page.copy_media_address" => Ok(Self::PageCopyLink {
                url: parse_required_string_arg(name, args, "url")?,
            }),
            "page.open_link_in_new_tab" | "page.open_image_in_new_tab" | "page.open_media_in_new_tab" => {
                Ok(Self::PageOpenLinkInNewTab {
                    tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                    url: parse_required_string_arg(name, args, "url")?,
                    activate: parse_bool_arg(name, args, "activate", false)?,
                })
            }
            "page.view_source" => Ok(Self::PageViewSource {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "page.replace_misspelling" => Ok(Self::PageReplaceMisspelling {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                replacement: parse_required_string_arg(name, args, "replacement")?,
            }),
            "page.ignore_misspelling" => Ok(Self::PageIgnoreMisspelling {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                word: parse_required_string_arg(name, args, "word")?,
            }),
            "page.learn_misspelling" => Ok(Self::PageLearnMisspelling {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                word: parse_required_string_arg(name, args, "word")?,
            }),
            "media.toggle_play" => Ok(Self::MediaContextAction {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                action: MediaAction::TogglePlay,
            }),
            "media.toggle_mute" => Ok(Self::MediaContextAction {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                action: MediaAction::ToggleMute,
            }),
            "media.toggle_controls" => Ok(Self::MediaContextAction {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                action: MediaAction::ToggleControls,
            }),
            "media.toggle_loop" => Ok(Self::MediaContextAction {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                action: MediaAction::ToggleLoop,
            }),
            "media.toggle_pip" => Ok(Self::MediaContextAction {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                action: MediaAction::TogglePictureInPicture,
            }),
            "media.toggle_fullscreen" => Ok(Self::MediaContextAction {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                action: MediaAction::ToggleFullscreen,
            }),
            "media.action" => {
                let raw = parse_required_string_arg(name, args, "action")?;
                let action = MediaAction::parse(&raw).ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("unknown media action `{raw}`"),
                })?;
                Ok(Self::MediaContextAction {
                    tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                    action,
                })
            }
            "page.select_dropdown_choose" => {
                let item_id = match parse_optional_u64_arg(name, args, "item_id")? {
                    Some(v) => Some(u32::try_from(v).map_err(|_| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: format!("argument `item_id` out of u32 range: `{v}`"),
                    })?),
                    None => None,
                };
                Ok(Self::PageSelectDropdownChoose {
                    tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                    item_id,
                })
            }
            "split.tabs" => Ok(Self::SplitTabs {
                tab_ids: parse_u64_list_arg(name, args, "tab_ids")?
                    .into_iter()
                    .map(TabId)
                    .collect(),
                direction: parse_direction_arg(name, args, "direction", SplitDirection::Horizontal)?,
            }),
            "split.new_empty" => Ok(Self::SplitNewEmpty),
            "split.open_url" => {
                let zone = match find_arg(args, "zone") {
                    Some(raw) => Some(DropZone::parse(raw).ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: format!("unknown drop zone `{raw}`"),
                    })?),
                    None => None,
                };
                Ok(Self::SplitOpenUrl {
                    tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                    url: parse_required_string_arg(name, args, "url")?,
                    zone,
                })
            }
            "split.drop" => {
                let raw = parse_required_string_arg(name, args, "zone")?;
                let zone = DropZone::parse(&raw).ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("unknown drop zone `{raw}`"),
                })?;
                Ok(Self::SplitDrop {
                    tab_id: TabId(parse_required_u64_arg(name, args, "tab_id")?),
                    target_tab_id: TabId(parse_required_u64_arg(name, args, "target_tab_id")?),
                    zone,
                })
            }
            "split.remove_tab" => match parse_optional_u64_arg(name, args, "tab_id")? {
                Some(id) => Ok(Self::SplitRemoveTab { tab_id: TabId(id) }),
                None => Ok(Self::Splits(crate::split_actions::SplitAction::RemoveActiveTab)),
            },
            "split.unsplit" => Ok(Self::SplitUnsplit {
                group_id: parse_optional_u64_arg(name, args, "group_id")?.map(SplitGroupId),
            }),
            "split.set_layout" => Ok(Self::SplitSetLayout {
                group_id: parse_optional_u64_arg(name, args, "group_id")?.map(SplitGroupId),
                direction: parse_direction_arg(name, args, "direction", SplitDirection::Grid)?,
            }),
            "split.resize" => Ok(Self::SplitResize {
                group_id: SplitGroupId(parse_required_u64_arg(name, args, "group_id")?),
                ratios: parse_f32_list_arg(name, args, "ratios")?,
            }),
            "glance.open" => {
                let x = parse_optional_f32_arg(name, args, "x")?;
                let y = parse_optional_f32_arg(name, args, "y")?;
                let width = parse_optional_f32_arg(name, args, "width")?.unwrap_or(0.0);
                let height = parse_optional_f32_arg(name, args, "height")?.unwrap_or(0.0);
                Ok(Self::GlanceOpen {
                    url: parse_required_string_arg(name, args, "url")?,
                    // Page menu entries pass the page's tab as `tab_id`.
                    parent_tab_id: parse_optional_u64_arg(name, args, "parent_tab_id")?
                        .or(parse_optional_u64_arg(name, args, "tab_id")?)
                        .map(TabId),
                    origin: x
                        .zip(y)
                        .map(|(x, y)| crate::split::GlanceOrigin { x, y, width, height }),
                })
            }
            "glance.close" => Ok(Self::GlanceClose {
                has_focused: parse_bool_arg(name, args, "has_focused", false)?,
            }),
            "glance.cancel_confirm" => Ok(Self::GlanceCancelConfirm),
            "glance.expand" => Ok(Self::GlanceExpand),
            "glance.split" => Ok(Self::GlanceSplit),
            "toast.show" => Ok(Self::ToastShow {
                message: parse_required_string_arg(name, args, "message")?,
                timeout_ms: parse_optional_u64_arg(name, args, "timeout_ms")?,
                action_label: find_arg(args, "action_label").map(str::to_string),
                action_command: find_arg(args, "action_command").map(str::to_string),
            }),
            "toast.dismiss" => Ok(Self::ToastDismiss {
                toast_id: ToastId(parse_required_u64_arg(name, args, "toast_id")?),
            }),
            "media.session.toggle_play"
            | "media.session.toggle_mute"
            | "media.session.toggle_mic"
            | "media.session.toggle_camera"
            | "media.session.previous"
            | "media.session.next"
            | "media.session.pip"
            | "media.session.focus"
            | "media.session.dismiss"
            | "media.session.seek" => {
                let control = match name {
                    "media.session.toggle_play" => MediaControl::TogglePlay,
                    "media.session.toggle_mute" => MediaControl::ToggleMute,
                    "media.session.toggle_mic" => MediaControl::ToggleMic,
                    "media.session.toggle_camera" => MediaControl::ToggleCamera,
                    "media.session.previous" => MediaControl::Previous,
                    "media.session.next" => MediaControl::Next,
                    "media.session.pip" => MediaControl::PictureInPicture,
                    "media.session.focus" => MediaControl::Focus,
                    "media.session.dismiss" => MediaControl::Dismiss,
                    _ => MediaControl::Seek(parse_optional_f32_arg(name, args, "position")?.ok_or_else(|| {
                        CommandError::InvalidArgument {
                            command: name.to_string(),
                            message: "missing required argument `position`".to_string(),
                        }
                    })?),
                };
                Ok(Self::MediaSessionControl {
                    session_id: MediaSessionId(parse_required_u64_arg(name, args, "session_id")?),
                    control,
                })
            }
            "pip.toggle" => Ok(Self::PipToggle {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                video_ref: parse_optional_u64_arg(name, args, "video_ref")?,
            }),
            "pip.back_to_tab" => Ok(Self::PipBackToTab),
            "fullscreen.exit" => Ok(Self::FullscreenExit),
            "fullscreen.exit_dom" => Ok(Self::FullscreenExitDom),
            "pointer_lock.exit" => Ok(Self::PointerLockExit),
            "pip.close" => Ok(Self::PipClose {
                keep_playing: parse_bool_arg(name, args, "keep_playing", false)?,
            }),
            "pip.play_pause" => Ok(Self::PipControl {
                action: crate::pip::PipControlAction::TogglePlay,
            }),
            "pip.seek_back" => Ok(Self::PipControl {
                action: crate::pip::PipControlAction::SeekBack,
            }),
            "pip.seek_forward" => Ok(Self::PipControl {
                action: crate::pip::PipControlAction::SeekForward,
            }),
            "pip.seek" => Ok(Self::PipControl {
                action: crate::pip::PipControlAction::Seek(
                    parse_optional_f32_arg(name, args, "position")?.ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: "missing required argument `position`".to_string(),
                    })?,
                ),
            }),
            "pip.toggle_mute" => Ok(Self::PipControl {
                action: crate::pip::PipControlAction::ToggleMute,
            }),
            "pip.set_volume" => Ok(Self::PipControl {
                action: crate::pip::PipControlAction::SetVolume(
                    parse_optional_f32_arg(name, args, "volume")?.ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: "missing required argument `volume`".to_string(),
                    })?,
                ),
            }),
            "pip.set_playback_rate" => Ok(Self::PipControl {
                action: crate::pip::PipControlAction::SetPlaybackRate(
                    parse_optional_f32_arg(name, args, "rate")?.ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: "missing required argument `rate`".to_string(),
                    })?,
                ),
            }),
            "pip.toggle_subtitles" => Ok(Self::PipControl {
                action: crate::pip::PipControlAction::ToggleSubtitles,
            }),
            "pip.set_subtitle_size" => {
                let raw = parse_required_string_arg(name, args, "size")?;
                let size = crate::pip::PipSubtitleSize::parse(&raw).ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("unknown subtitle size `{raw}` (expected small, medium, or large)"),
                })?;
                Ok(Self::PipControl {
                    action: crate::pip::PipControlAction::SetSubtitleSize(size),
                })
            }
            "pip.toggle_fullscreen" => Ok(Self::PipControl {
                action: crate::pip::PipControlAction::ToggleFullscreen,
            }),
            "layout.set_compact_hide" => {
                let raw = parse_required_string_arg(name, args, "hide")?;
                let hide = CompactHide::parse(&raw).ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("unknown compact mode target `{raw}`"),
                })?;
                Ok(Self::LayoutSetCompactHide { hide })
            }
            "layout.compact_reveal_sidebar" => Ok(Self::LayoutCompactRevealSidebar),
            "layout.set_tab_switch_motion" => Ok(Self::LayoutSetTabSwitchMotion {
                enabled: parse_bool_arg(name, args, "enabled", true)?,
            }),
            "debug.sample_download" => Ok(Self::DebugSampleDownload),
            "debug.sample_media" => Ok(Self::DebugSampleMedia),
            "statusline.set_show" => {
                let raw = parse_required_string_arg(name, args, "show")?;
                let show = StatuslineShow::parse(&raw).ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("unknown statusline.show value `{raw}` (expected always, shrink, or never)"),
                })?;
                Ok(Self::StatuslineSetShow { show })
            }
            "statusline.set_mascot" => {
                let raw = parse_required_string_arg(name, args, "mascot")?;
                let mascot = Mascot::parse(&raw).ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("unknown mascot `{raw}` (expected pip, duo, or drop)"),
                })?;
                Ok(Self::StatuslineSetMascot { mascot })
            }
            "vim.set_window_colour" => {
                let raw = parse_required_string_arg(name, args, "colour")?;
                let colour = VimWindowColour::parse(&raw).ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("unknown window colour `{raw}` (expected mode or space)"),
                })?;
                Ok(Self::VimSetWindowColour { colour })
            }
            "statusline.set_enabled" => Ok(Self::StatuslineSetEnabled {
                enabled: parse_bool_arg(name, args, "enabled", true)?,
            }),
            "statusline.announce" => Ok(Self::StatuslineAnnounce {
                message: parse_required_string_arg(name, args, "message")?,
                timeout_ms: parse_optional_u64_arg(name, args, "timeout_ms")?,
            }),
            "statusline.clear_announcement" => Ok(Self::StatuslineClearAnnouncement),
            "which_key.show_all" => Ok(Self::WhichKeyShowAll),
            "which_key.back" => Ok(Self::WhichKeyBack),
            "which_key.hide" => Ok(Self::WhichKeyHide),
            // Entering the focus surfaces uses the names of the vim profile (Base/res/keyboard/vim.toml).
            "explorer.toggle" => Ok(Self::ExplorerOpen),
            "explorer.close" => Ok(Self::ExplorerClose),
            "explorer.move" => {
                let raw = parse_required_string_arg(name, args, "direction")?;
                let direction = FocusDirection::parse(&raw).ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("unknown focus direction `{raw}`"),
                })?;
                let count = parse_optional_u64_arg(name, args, "count")?.map(|c| c.min(u64::from(u32::MAX)) as u32);
                Ok(Self::ExplorerMove { direction, count })
            }
            "explorer.select" => Ok(Self::ExplorerSelect {
                range: parse_bool_arg(name, args, "range", false)?,
            }),
            "explorer.activate" => Ok(Self::ExplorerActivate),
            "explorer.pick" => Ok(Self::ExplorerPick),
            "focus.hint_input" => Ok(Self::FocusHintInput {
                key: parse_required_string_arg(name, args, "key")?,
            }),
            "focus.hint_cancel" => Ok(Self::FocusHintCancel),
            "toolbar.open" | "toolbar.focus_open" => Ok(Self::ToolbarFocusOpen),
            "toolbar.focus_close" => Ok(Self::ToolbarFocusClose),
            "toolbar.focus_move" => {
                let raw = parse_required_string_arg(name, args, "direction")?;
                let direction = FocusDirection::parse(&raw).ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("unknown focus direction `{raw}`"),
                })?;
                let count = parse_optional_u64_arg(name, args, "count")?.map(|c| c.min(u64::from(u32::MAX)) as u32);
                Ok(Self::ToolbarFocusMove { direction, count })
            }
            "toolbar.focus_activate" => Ok(Self::ToolbarFocusActivate),
            "window.mode" | "window_mode.open" => Ok(Self::WindowModeOpen),
            "window_mode.close" => Ok(Self::WindowModeClose),
            "window_mode.focus_pane" => Ok(Self::WindowModeFocusPane {
                pane: parse_required_u64_arg(name, args, "pane")? as usize,
            }),
            "window_mode.move_pane" => {
                let raw = parse_required_string_arg(name, args, "direction")?;
                let direction = PaneDirection::parse(&raw).ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("unknown pane direction `{raw}`"),
                })?;
                Ok(Self::WindowModeMovePane { direction })
            }
            "window_mode.carry_toggle" => Ok(Self::WindowModeCarryToggle),
            "window_mode.drop" => Ok(Self::WindowModeDrop),
            "picker.open" => Ok(Self::PickerOpen {
                name: find_arg(args, "name").map(str::to_string),
                request_id: find_arg(args, "request_id").map(PickerRequestId::new),
            }),
            "picker.choose" => Ok(Self::PickerChoose {
                request_id: find_arg(args, "request_id").map(PickerRequestId::new),
                item_id: parse_required_string_arg(name, args, "item_id")?,
            }),
            "picker.close" => Ok(Self::PickerClose {
                request_id: find_arg(args, "request_id").map(PickerRequestId::new),
            }),
            "library.toggle" => Ok(Self::LibraryToggle {
                section: parse_optional_library_section_arg(name, args)?,
            }),
            "library.open" => Ok(Self::LibraryOpen {
                section: parse_optional_library_section_arg(name, args)?,
            }),
            "library.close" => Ok(Self::LibraryClose),
            "library.focus" => Ok(Self::LibraryFocusSet {
                focused: parse_bool_arg(name, args, "focused", true)?,
            }),
            "history.open" => Ok(Self::HistoryOpen {
                entry_id: parse_optional_u64_arg(name, args, "entry_id")?.map(HistoryEntryId),
                url: find_arg(args, "url").map(str::to_string),
                new_tab: parse_bool_arg(name, args, "new_tab", false)?,
                in_background: parse_bool_arg(name, args, "in_background", false)?,
            }),
            "history.delete" => Ok(Self::HistoryDelete {
                entry_id: HistoryEntryId(parse_required_u64_arg(name, args, "entry_id")?),
            }),
            "history.forget_site" => Ok(Self::HistoryForgetSite {
                host: parse_required_string_arg(name, args, "host")?,
            }),
            "history.forget_site.ask" => Ok(Self::HistoryForgetSiteAsk {
                host: parse_required_string_arg(name, args, "host")?,
            }),
            "history.clear" | "history.clear.ask" => {
                let range = match find_arg(args, "range") {
                    None => HistoryClearRange::All,
                    Some(raw) => HistoryClearRange::parse(raw).ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: format!("unknown history clear range `{raw}`"),
                    })?,
                };
                Ok(if name == "history.clear" {
                    Self::HistoryClear { range }
                } else {
                    Self::HistoryClearAsk { range }
                })
            }
            "history.clear_between" => Ok(Self::HistoryClearBetween {
                since_unix: parse_required_u64_arg(name, args, "since_unix")?,
                until_unix: parse_required_u64_arg(name, args, "until_unix")?,
            }),
            "history.clear_day" => {
                let raw = parse_required_string_arg(name, args, "day_index")?;
                let day_index = raw.parse::<i64>().map_err(|_| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("argument `day_index` expected integer, got `{raw}`"),
                })?;
                Ok(Self::HistoryClearDay { day_index })
            }
            "history.copy_url" => Ok(Self::HistoryCopyUrl {
                entry_id: HistoryEntryId(parse_required_u64_arg(name, args, "entry_id")?),
            }),
            "download.add" => {
                let url = find_arg(args, "url")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: "missing required argument `url`".to_string(),
                    })?
                    .to_string();
                let folder = find_arg(args, "folder")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string);
                let filename = find_arg(args, "filename")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string);
                let start = parse_bool_arg(name, args, "start", true)?;
                Ok(Self::DownloadAdd {
                    url,
                    folder,
                    filename,
                    start,
                })
            }
            "download.add_from_page"
            | "page.download_link"
            | "page.save_link_as"
            | "page.save_image"
            | "page.download_image" => {
                let url = find_arg(args, "url")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: "missing required argument `url`".to_string(),
                    })?
                    .to_string();
                let tab_id = parse_optional_u64_arg(name, args, "tab_id")?.map(TabId);
                let referrer = find_arg(args, "referrer")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string);
                let suggested_filename = find_arg(args, "suggested_filename")
                    .or_else(|| find_arg(args, "filename"))
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string);
                let cookie_header = find_arg(args, "cookie_header")
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string);
                let user_agent = find_arg(args, "user_agent")
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string);
                let is_private = parse_bool_arg(name, args, "is_private", false)?;
                let default_save_as = matches!(name, "page.save_link_as" | "page.save_image");
                let save_as = parse_bool_arg(name, args, "save_as", default_save_as)?;
                Ok(Self::DownloadAddFromPage {
                    tab_id,
                    url,
                    referrer,
                    suggested_filename,
                    cookie_header,
                    user_agent,
                    is_private,
                    save_as,
                })
            }
            "download.prompt_url" => Ok(Self::DownloadPromptUrl),
            "download.open" => Ok(Self::DownloadOpen {
                download_id: DownloadId(parse_required_u64_arg(name, args, "download_id")?),
            }),
            "download.show_in_folder" => Ok(Self::DownloadShowInFolder {
                download_id: DownloadId(parse_required_u64_arg(name, args, "download_id")?),
            }),
            "download.pause" => Ok(Self::DownloadPause {
                download_id: DownloadId(parse_required_u64_arg(name, args, "download_id")?),
            }),
            "download.resume" => Ok(Self::DownloadResume {
                download_id: DownloadId(parse_required_u64_arg(name, args, "download_id")?),
            }),
            "download.retry" => Ok(Self::DownloadRetry {
                download_id: DownloadId(parse_required_u64_arg(name, args, "download_id")?),
            }),
            "download.cancel" => Ok(Self::DownloadCancel {
                download_id: DownloadId(parse_required_u64_arg(name, args, "download_id")?),
            }),
            "download.remove" => Ok(Self::DownloadRemove {
                download_id: DownloadId(parse_required_u64_arg(name, args, "download_id")?),
            }),
            "download.clear_finished" => Ok(Self::DownloadClearFinished),
            "download.copy_link" => Ok(Self::DownloadCopyLink {
                download_id: DownloadId(parse_required_u64_arg(name, args, "download_id")?),
            }),
            "download.toggle_open_when_done" => Ok(Self::DownloadToggleOpenWhenDone {
                download_id: DownloadId(parse_required_u64_arg(name, args, "download_id")?),
            }),
            "download.stop_keep" => Ok(Self::DownloadStopKeep {
                download_id: DownloadId(parse_required_u64_arg(name, args, "download_id")?),
            }),
            "download.verify" => {
                let download_id = DownloadId(parse_required_u64_arg(name, args, "download_id")?);
                let algo_raw = find_arg(args, "algorithm").unwrap_or("sha256");
                let algorithm =
                    ChecksumAlgorithm::from_name(algo_raw).ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: format!("unsupported checksum algorithm `{algo_raw}`"),
                    })?;
                let expected = find_arg(args, "expected")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string);
                Ok(Self::DownloadVerify {
                    download_id,
                    algorithm,
                    expected,
                })
            }
            "download.set_connections" => {
                let download_id = DownloadId(parse_required_u64_arg(name, args, "download_id")?);
                let connections = (parse_required_u64_arg(name, args, "connections")? as u32).clamp(1, 128);
                Ok(Self::DownloadSetConnections {
                    download_id,
                    connections,
                })
            }
            "download.set_speed_limit" => {
                let download_id = DownloadId(parse_required_u64_arg(name, args, "download_id")?);
                let bytes_per_sec = parse_optional_u64_arg(name, args, "bytes_per_sec")?.filter(|&v| v > 0);
                Ok(Self::DownloadSetSpeedLimit {
                    download_id,
                    bytes_per_sec,
                })
            }
            "download.set_global_speed_limit" => {
                let bytes_per_sec = parse_optional_u64_arg(name, args, "bytes_per_sec")?.filter(|&v| v > 0);
                Ok(Self::DownloadSetGlobalSpeedLimit { bytes_per_sec })
            }
            "download.start_over" | "download.restart" => Ok(Self::DownloadStartOver {
                download_id: DownloadId(parse_required_u64_arg(name, args, "download_id")?),
            }),
            "download.open_details" => Ok(Self::DownloadOpenDetails {
                download_id: DownloadId(parse_required_u64_arg(name, args, "download_id")?),
            }),
            "download.close_details" => Ok(Self::DownloadCloseDetails),
            "download.tick" => Ok(Self::DownloadTick),
            "download.add_dialog.open" => Ok(Self::DownloadAddDialogOpen {
                input: find_arg(args, "input").map(ToString::to_string),
                mode: find_arg(args, "mode")
                    .filter(|v| !v.trim().is_empty())
                    .map(|v| v.trim().to_string()),
            }),
            "download.add_dialog.probe" => Ok(Self::DownloadAddDialogProbe {
                input: find_arg(args, "input").map(ToString::to_string).ok_or_else(|| {
                    CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: "missing required argument `input`".to_string(),
                    }
                })?,
            }),
            "download.add_dialog.confirm" => Ok(Self::DownloadAddDialogConfirm {
                filename: find_arg(args, "filename")
                    .filter(|v| !v.trim().is_empty())
                    .map(|v| v.trim().to_string()),
                folder: find_arg(args, "folder")
                    .filter(|v| !v.trim().is_empty())
                    .map(|v| v.trim().to_string()),
                category: find_arg(args, "category")
                    .filter(|v| !v.trim().is_empty())
                    .map(|v| v.trim().to_string()),
                description: find_arg(args, "description")
                    .filter(|v| !v.trim().is_empty())
                    .map(|v| v.trim().to_string()),
                start: parse_start_when(find_arg(args, "start")),
            }),
            "download.add_dialog.duplicate" => Ok(Self::DownloadAddDialogDuplicate {
                choice: find_arg(args, "choice").map(ToString::to_string).ok_or_else(|| {
                    CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: "missing required argument `choice`".to_string(),
                    }
                })?,
            }),
            "download.add_dialog.close" => Ok(Self::DownloadAddDialogClose),
            "download.add_batch" => Ok(Self::DownloadAddBatch {
                pattern: find_arg(args, "pattern").map(ToString::to_string).ok_or_else(|| {
                    CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: "missing required argument `pattern`".to_string(),
                    }
                })?,
                folder: find_arg(args, "folder")
                    .filter(|v| !v.trim().is_empty())
                    .map(|v| v.trim().to_string()),
                start: parse_start_when(find_arg(args, "start")),
            }),
            "download.add_list" => Ok(Self::DownloadAddList {
                text: find_arg(args, "text")
                    .map(ToString::to_string)
                    .ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: "missing required argument `text`".to_string(),
                    })?,
                folder: find_arg(args, "folder")
                    .filter(|v| !v.trim().is_empty())
                    .map(|v| v.trim().to_string()),
                start: parse_start_when(find_arg(args, "start")),
            }),
            "download.import_list" => Ok(Self::DownloadImportList {
                path: find_arg(args, "path")
                    .map(ToString::to_string)
                    .ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: "missing required argument `path`".to_string(),
                    })?,
            }),
            "download.export_list" => Ok(Self::DownloadExportList {
                path: find_arg(args, "path")
                    .map(ToString::to_string)
                    .ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: "missing required argument `path`".to_string(),
                    })?,
            }),
            "download.properties.open" => Ok(Self::DownloadPropertiesOpen {
                download_id: DownloadId(parse_required_u64_arg(name, args, "download_id")?),
            }),
            "download.properties.save" => Ok(Self::DownloadPropertiesSave {
                download_id: DownloadId(parse_required_u64_arg(name, args, "download_id")?),
                properties: Box::new(parse_json_arg(name, args, "properties")?),
            }),
            "download.delete" => Ok(Self::DownloadDelete {
                download_id: DownloadId(parse_required_u64_arg(name, args, "download_id")?),
                with_file: parse_bool_arg(name, args, "with_file", false)?,
            }),
            "download.delete_completed" => Ok(Self::DownloadDeleteCompleted {
                with_files: parse_bool_arg(name, args, "with_files", false)?,
            }),
            "download.redownload" => Ok(Self::DownloadRedownload {
                download_id: DownloadId(parse_required_u64_arg(name, args, "download_id")?),
            }),
            "download.archive.test" => Ok(Self::DownloadArchiveTest {
                download_id: DownloadId(parse_required_u64_arg(name, args, "download_id")?),
            }),
            "download.archive.extract" => Ok(Self::DownloadArchiveExtract {
                download_id: DownloadId(parse_required_u64_arg(name, args, "download_id")?),
            }),
            "download.archive.cancel" => Ok(Self::DownloadArchiveCancel {
                download_id: DownloadId(parse_required_u64_arg(name, args, "download_id")?),
            }),
            "download.archive.repair" => Ok(Self::DownloadArchiveRepair {
                download_id: DownloadId(parse_required_u64_arg(name, args, "download_id")?),
            }),
            "download.archive.dismiss" => Ok(Self::DownloadArchiveDismiss {
                download_id: DownloadId(parse_required_u64_arg(name, args, "download_id")?),
            }),
            "download.archive.ask_password" => Ok(Self::DownloadArchiveAskPassword {
                download_id: DownloadId(parse_required_u64_arg(name, args, "download_id")?),
            }),
            "download.grabber.add" => Ok(Self::DownloadGrabberAdd {
                text: parse_required_string_arg(name, args, "text")?,
                source: find_arg(args, "source").map(str::to_string),
                expand: parse_bool_arg(name, args, "expand", true)?,
            }),
            "download.grabber.collect" => Ok(Self::DownloadGrabberCollect {
                scope: find_arg(args, "scope").map(str::to_string),
            }),
            "download.grabber.toggle" => Ok(Self::DownloadGrabberToggle {
                id: parse_required_u64_arg(name, args, "id")?,
                checked: parse_bool_arg(name, args, "checked", true)?,
            }),
            "download.grabber.expand_package" => Ok(Self::DownloadGrabberExpandPackage {
                id: parse_required_u64_arg(name, args, "id")?,
                expanded: parse_bool_arg(name, args, "expanded", true)?,
            }),
            "download.grabber.rename" => Ok(Self::DownloadGrabberRename {
                id: parse_required_u64_arg(name, args, "id")?,
                name: parse_required_string_arg(name, args, "name")?,
            }),
            "download.grabber.remove" => Ok(Self::DownloadGrabberRemove {
                id: parse_required_u64_arg(name, args, "id")?,
            }),
            "download.grabber.clear" => Ok(Self::DownloadGrabberClear),
            "download.grabber.look_up" => Ok(Self::DownloadGrabberLookUp),
            "download.grabber.start" => Ok(Self::DownloadGrabberStart {
                later: parse_bool_arg(name, args, "later", false)?,
            }),
            "download.grabber.zip_open" => Ok(Self::DownloadGrabberZipOpen {
                url: parse_required_string_arg(name, args, "url")?,
            }),
            "download.grabber.zip_toggle" => Ok(Self::DownloadGrabberZipToggle {
                index: parse_required_u64_arg(name, args, "index")?,
            }),
            "download.grabber.zip_fetch" => Ok(Self::DownloadGrabberZipFetch),
            "download.grabber.zip_close" => Ok(Self::DownloadGrabberZipClose),
            "download.cnl.answer" => Ok(Self::DownloadClickNLoadAnswer {
                id: parse_required_u64_arg(name, args, "id")?,
                accept: parse_bool_arg(name, args, "accept", true)?,
            }),
            "download.prefs.set_click_n_load" => Ok(Self::DownloadPrefsSetClickNLoad {
                enabled: parse_bool_arg(name, args, "enabled", true)?,
            }),
            "download.grabber.set_filters" => Ok(Self::DownloadGrabberSetFilters {
                filters: Box::new(parse_json_arg(name, args, "filters")?),
            }),
            "download.prefs.set_outside" => Ok(Self::DownloadPrefsSetOutside {
                prefs: Box::new(parse_json_arg(name, args, "prefs")?),
            }),
            "download.aria2.new_secret" => Ok(Self::DownloadAria2NewSecret),
            "download.accounts.choose" => Ok(Self::DownloadAccountsChoose {
                service: parse_required_string_arg(name, args, "service")?,
            }),
            "download.accounts.sign_in" => Ok(Self::DownloadAccountsSignIn {
                service: parse_required_string_arg(name, args, "service")?,
            }),
            "download.accounts.add_token" => Ok(Self::DownloadAccountsAddToken {
                service: parse_required_string_arg(name, args, "service")?,
                token: parse_required_string_arg(name, args, "token")?,
            }),
            "download.accounts.sign_in_password" => Ok(Self::DownloadAccountsSignInPassword {
                service: parse_required_string_arg(name, args, "service")?,
                login: parse_required_string_arg(name, args, "login")?,
                password: parse_required_string_arg(name, args, "password")?,
            }),
            "download.accounts.cancel_sign_in" => Ok(Self::DownloadAccountsCancelSignIn),
            "download.accounts.remove" => Ok(Self::DownloadAccountsRemove {
                id: parse_required_u64_arg(name, args, "id")?,
            }),
            "download.accounts.move" => Ok(Self::DownloadAccountsMove {
                id: parse_required_u64_arg(name, args, "id")?,
                up: parse_bool_arg(name, args, "up", true)?,
            }),
            "download.accounts.refresh" => Ok(Self::DownloadAccountsRefresh),
            "download.prefs.set_accounts" => Ok(Self::DownloadPrefsSetAccounts {
                enabled: parse_bool_arg(name, args, "enabled", true)?,
                torrents: parse_bool_arg(name, args, "torrents", false)?,
            }),
            "download.set_direct" => Ok(Self::DownloadSetDirect {
                download_id: parse_required_u64_arg(name, args, "download_id")?,
                direct: parse_bool_arg(name, args, "direct", true)?,
            }),
            "download.video.gallery_limit" => Ok(Self::DownloadVideoGalleryLimit {
                limit: find_arg(args, "limit").and_then(|v| v.trim().parse().ok()),
            }),
            "download.video.button" => Ok(Self::DownloadVideoButton),
            "download.video.button_hide" => Ok(Self::DownloadVideoButtonHide),
            "download.video.button_pick" => Ok(Self::DownloadVideoButtonPick {
                pick: parse_required_string_arg(name, args, "pick")?,
            }),
            "download.video.open" => Ok(Self::DownloadVideoOpen {
                url: parse_required_string_arg(name, args, "url")?,
            }),
            "download.video.open_media" => Ok(Self::DownloadVideoOpenMedia {
                url: parse_required_string_arg(name, args, "url")?,
                page_url: find_arg(args, "page_url").map(str::to_string).filter(|s| !s.is_empty()),
                referer: find_arg(args, "referer").map(str::to_string).filter(|s| !s.is_empty()),
            }),
            "download.video.pick" => Ok(Self::DownloadVideoPick {
                pick: parse_required_string_arg(name, args, "pick")?,
            }),
            "download.video.format" => Ok(Self::DownloadVideoFormat {
                format: find_arg(args, "format").map(str::to_string).filter(|s| !s.is_empty()),
            }),
            "download.video.toggle_entry" => Ok(Self::DownloadVideoToggleEntry {
                index: parse_required_u64_arg(name, args, "index")?,
            }),
            "download.video.tick_all" => Ok(Self::DownloadVideoTickAll {
                on: parse_bool_arg(name, args, "on", true)?,
            }),
            "download.video.whole_playlist" => Ok(Self::DownloadVideoWholePlaylist {
                on: parse_bool_arg(name, args, "on", true)?,
            }),
            "download.video.start" => Ok(Self::DownloadVideoStart {
                later: parse_bool_arg(name, args, "later", false)?,
            }),
            "download.video.close" => Ok(Self::DownloadVideoClose),
            "download.helpers.refresh" => Ok(Self::DownloadHelpersRefresh),
            "download.helpers.install" => Ok(Self::DownloadHelpersInstall {
                name: parse_required_string_arg(name, args, "name")?,
                version: find_arg(args, "version").map(str::to_string).filter(|s| !s.is_empty()),
            }),
            "download.helpers.roll_back" => Ok(Self::DownloadHelpersRollBack {
                name: parse_required_string_arg(name, args, "name")?,
            }),
            "download.helpers.check_updates" => Ok(Self::DownloadHelpersCheckUpdates),
            "download.helpers.set_own" => Ok(Self::DownloadHelpersSetOwn {
                name: parse_required_string_arg(name, args, "name")?,
                path: find_arg(args, "path").map(str::to_string).filter(|s| !s.is_empty()),
            }),
            "download.video.set_options" => Ok(Self::DownloadVideoSetOptions {
                options: Box::new(parse_json_arg(name, args, "options")?),
            }),
            "download.prefs.set_video" => Ok(Self::DownloadPrefsSetVideo {
                prefs: Box::new(parse_json_arg(name, args, "prefs")?),
            }),
            "download.archive.password" => Ok(Self::DownloadArchivePassword {
                download_id: DownloadId(parse_required_u64_arg(name, args, "download_id")?),
                password: parse_required_string_arg(name, args, "password")?,
                remember: parse_bool_arg(name, args, "remember", false)?,
            }),
            "download.archive.add_password" => Ok(Self::DownloadArchiveAddPassword {
                password: parse_required_string_arg(name, args, "password")?,
            }),
            "download.archive.forget_passwords" => Ok(Self::DownloadArchiveForgetPasswords),
            "download.prefs.set_archives" => Ok(Self::DownloadPrefsSetArchives {
                prefs: Box::new(parse_json_arg(name, args, "prefs")?),
            }),
            "download.queue.save" => Ok(Self::DownloadQueueSave {
                queue: Box::new(parse_json_arg(name, args, "queue")?),
            }),
            "download.queue.remove" => Ok(Self::DownloadQueueRemove {
                id: find_arg(args, "id")
                    .map(ToString::to_string)
                    .ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: "missing required argument `id`".to_string(),
                    })?,
            }),
            "download.queue.start" => Ok(Self::DownloadQueueStart {
                id: find_arg(args, "id")
                    .map(ToString::to_string)
                    .ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: "missing required argument `id`".to_string(),
                    })?,
            }),
            "download.queue.stop" => Ok(Self::DownloadQueueStop {
                id: find_arg(args, "id")
                    .map(ToString::to_string)
                    .ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: "missing required argument `id`".to_string(),
                    })?,
            }),
            "download.queue.move_item" => Ok(Self::DownloadQueueMoveItem {
                download_id: DownloadId(parse_required_u64_arg(name, args, "download_id")?),
                delta: find_arg(args, "delta")
                    .and_then(|d| d.trim().parse().ok())
                    .unwrap_or(-1),
            }),
            "download.queue.assign" => Ok(Self::DownloadQueueAssign {
                download_ids: parse_json_arg(name, args, "download_ids")?,
                queue_id: find_arg(args, "queue_id").map(ToString::to_string).ok_or_else(|| {
                    CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: "missing required argument `queue_id`".to_string(),
                    }
                })?,
            }),
            "download.power.cancel" => Ok(Self::DownloadPowerCancel),
            "download.prefs.set_general" => Ok(Self::DownloadPrefsSetGeneral {
                general: Box::new(parse_json_arg(name, args, "general")?),
            }),
            "download.clipboard.answer" => Ok(Self::DownloadClipboardAnswer {
                take: parse_bool_arg(name, args, "take", false)?,
            }),
            "download.torrent.open" => Ok(Self::DownloadTorrentOpen {
                source: find_arg(args, "source")
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| s.trim().to_string())
                    .ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: "missing required argument `source`".to_string(),
                    })?,
            }),
            "download.torrent.confirm" => Ok(Self::DownloadTorrentConfirm {
                files: match find_arg(args, "files") {
                    Some(_) => Some(parse_json_arg(name, args, "files")?),
                    None => None,
                },
                folder: find_arg(args, "folder")
                    .filter(|f| !f.trim().is_empty())
                    .map(ToString::to_string),
                paused: parse_bool_arg(name, args, "paused", false)?,
                sequential: parse_bool_arg(name, args, "sequential", false)?,
                renames: match find_arg(args, "renames") {
                    Some(_) => parse_json_arg(name, args, "renames")?,
                    None => Vec::new(),
                },
            }),
            "download.torrent.dismiss" => Ok(Self::DownloadTorrentDismiss),
            "download.torrent.set_files" => Ok(Self::DownloadTorrentSetFiles {
                download_id: DownloadId(parse_required_u64_arg(name, args, "download_id")?),
                files: parse_json_arg(name, args, "files")?,
            }),
            "download.torrent.set_limits" => Ok(Self::DownloadTorrentSetLimits {
                download_id: DownloadId(parse_required_u64_arg(name, args, "download_id")?),
                download_bps: parse_optional_u64_arg(name, args, "down")?.map(|v| v.min(u64::from(u32::MAX)) as u32),
                upload_bps: parse_optional_u64_arg(name, args, "up")?.map(|v| v.min(u64::from(u32::MAX)) as u32),
                ratio_limit_milli: parse_optional_u64_arg(name, args, "ratio_milli")?
                    .map(|v| v.min(u64::from(u32::MAX)) as u32),
            }),
            "download.torrent.recheck" => Ok(Self::DownloadTorrentRecheck {
                download_id: DownloadId(parse_required_u64_arg(name, args, "download_id")?),
            }),
            "download.torrent.announce" => Ok(Self::DownloadTorrentAnnounce {
                download_id: DownloadId(parse_required_u64_arg(name, args, "download_id")?),
            }),
            "download.torrent.watch" => Ok(Self::DownloadTorrentWatch {
                download_id: parse_optional_u64_arg(name, args, "download_id")?.map(DownloadId),
            }),
            "download.prefs.set_torrents" => Ok(Self::DownloadPrefsSetTorrents {
                settings: Box::new(parse_json_arg(name, args, "settings")?),
            }),
            "download.torrent.refresh_lists" => Ok(Self::DownloadTorrentRefreshLists),
            "download.rss.feed.save" => Ok(Self::DownloadRssFeedSave {
                feed: Box::new(parse_json_arg(name, args, "feed")?),
            }),
            "download.rss.feed.remove" => Ok(Self::DownloadRssFeedRemove {
                id: parse_required_u64_arg(name, args, "id")?,
            }),
            "download.rss.feed.refresh" => Ok(Self::DownloadRssFeedRefresh {
                id: parse_optional_u64_arg(name, args, "id")?,
            }),
            "download.rss.rule.save" => Ok(Self::DownloadRssRuleSave {
                rule: Box::new(parse_json_arg(name, args, "rule")?),
            }),
            "download.rss.rule.remove" => Ok(Self::DownloadRssRuleRemove {
                id: parse_required_u64_arg(name, args, "id")?,
            }),
            "download.rss.take" => Ok(Self::DownloadRssTake {
                feed_id: parse_required_u64_arg(name, args, "feed_id")?,
                item_id: find_arg(args, "item_id").unwrap_or_default().to_string(),
            }),
            "download.prefs.set_network" => Ok(Self::DownloadPrefsSetNetwork {
                network: Box::new(parse_json_arg(name, args, "network")?),
            }),
            "download.prefs.set_proxy_password" => Ok(Self::DownloadPrefsSetProxyPassword {
                password: find_arg(args, "password")
                    .filter(|p| !p.is_empty())
                    .map(ToString::to_string),
            }),
            "download.prefs.set_capture" => Ok(Self::DownloadPrefsSetCapture {
                capture: Box::new(parse_json_arg(name, args, "capture")?),
            }),
            "download.site_rule.save" => Ok(Self::DownloadSiteRuleSave {
                rule: Box::new(parse_json_arg(name, args, "rule")?),
            }),
            "download.site_rule.remove" => Ok(Self::DownloadSiteRuleRemove {
                id: parse_required_u64_arg(name, args, "id")?,
            }),
            "download.site_login.save" => Ok(Self::DownloadSiteLoginSave {
                login: Box::new(parse_json_arg(name, args, "login")?),
                password: find_arg(args, "password").map(ToString::to_string),
            }),
            "download.site_login.remove" => Ok(Self::DownloadSiteLoginRemove {
                id: parse_required_u64_arg(name, args, "id")?,
            }),
            "download.network.refresh" => Ok(Self::DownloadNetworkRefresh),
            "download.network.test" => Ok(Self::DownloadNetworkTest {
                dns: find_arg(args, "kind").is_none_or(|k| k.eq_ignore_ascii_case("dns")),
                target: find_arg(args, "target")
                    .filter(|t| !t.trim().is_empty())
                    .map(ToString::to_string),
            }),
            "download.host_limit.clear" => Ok(Self::DownloadHostLimitClear {
                host: find_arg(args, "host")
                    .filter(|h| !h.trim().is_empty())
                    .map(ToString::to_string),
            }),
            "library.media.set_enabled" => Ok(Self::LibraryMediaSetEnabled {
                enabled: parse_bool_arg(name, args, "enabled", true)?,
            }),
            "library.media.refresh" => Ok(Self::LibraryMediaRefresh),
            "library.media.preview.open" => Ok(Self::LibraryMediaPreviewOpen {
                media_id: LibraryMediaId(parse_required_u64_arg(name, args, "media_id")?),
            }),
            "library.media.preview.close" => Ok(Self::LibraryMediaPreviewClose),
            "library.media.preview.step" => {
                let raw = find_arg(args, "delta").ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: "missing required argument `delta`".to_string(),
                })?;
                let delta = raw.parse::<i32>().map_err(|_| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("argument `delta` expected i32, got `{raw}`"),
                })?;
                Ok(Self::LibraryMediaPreviewStep { delta })
            }
            "library.media.open" => Ok(Self::LibraryMediaOpen {
                media_id: LibraryMediaId(parse_required_u64_arg(name, args, "media_id")?),
            }),
            "library.media.show_in_folder" => Ok(Self::LibraryMediaShowInFolder {
                media_id: LibraryMediaId(parse_required_u64_arg(name, args, "media_id")?),
            }),
            "library.media.copy" => Ok(Self::LibraryMediaCopy {
                media_id: LibraryMediaId(parse_required_u64_arg(name, args, "media_id")?),
            }),
            "onboarding.open" => Ok(Self::OnboardingOpen),
            "onboarding.restart" => Ok(Self::OnboardingRestart),
            "onboarding.goto" => {
                let raw = parse_required_string_arg(name, args, "moment")?;
                let moment =
                    crate::onboarding::OnboardingMoment::parse(&raw).ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: format!("unknown onboarding moment `{raw}`"),
                    })?;
                Ok(Self::OnboardingGoto { moment })
            }
            "onboarding.set_sites" => Ok(Self::OnboardingSetSites {
                urls: find_arg(args, "urls")
                    .unwrap_or_default()
                    .split_whitespace()
                    .map(str::to_string)
                    .collect(),
            }),
            "onboarding.set_agent" => Ok(Self::OnboardingSetAgent {
                agent_id: parse_required_string_arg(name, args, "agent_id")?,
            }),
            "onboarding.finish" => Ok(Self::OnboardingFinish),
            "onboarding.close" => Ok(Self::OnboardingClose),
            "shortcut.set" => Ok(Self::ShortcutSet {
                id: parse_required_string_arg(name, args, "id")?,
                // Keys are separated by spaces (a key notation never contains one: `<Space>`).
                keys: find_arg(args, "keys").map(|keys| keys.split_whitespace().map(str::to_string).collect()),
            }),
            "shortcuts.restore_all" => Ok(Self::ShortcutsRestoreAll),
            "search.engine_add" => Ok(Self::SearchEngineAdd {
                name: parse_required_string_arg(name, args, "name")?,
                search_url: parse_required_string_arg(name, args, "search_url")?,
                keyword: find_arg(args, "keyword").unwrap_or_default().trim().to_string(),
            }),
            "search.engine_remove" => Ok(Self::SearchEngineRemove {
                name: parse_required_string_arg(name, args, "name")?,
            }),
            "search.engine_set_keyword" => Ok(Self::SearchEngineSetKeyword {
                name: parse_required_string_arg(name, args, "name")?,
                keyword: find_arg(args, "keyword").unwrap_or_default().trim().to_string(),
            }),
            "search.engines_restore_defaults" => Ok(Self::SearchEnginesRestoreDefaults),
            "shield.set_enabled" => Ok(Self::ShieldSetEnabled {
                enabled: parse_bool_arg(name, args, "enabled", true)?,
            }),
            "import.start" => Ok(Self::ImportStart {
                source_key: parse_required_string_arg(name, args, "source_key")?,
                profile_id: args
                    .iter()
                    .find(|(k, _)| k == "profile_id")
                    .map(|(_, v)| v.clone())
                    .filter(|v| !v.trim().is_empty()),
            }),
            "import.set_default_browser" => Ok(Self::ImportSetDefaultBrowser {
                enabled: parse_bool_arg(name, args, "enabled", false)?,
            }),
            "import.open" => Ok(Self::ImportOpen {
                source_key: find_arg(args, "source_key")
                    .map(str::to_string)
                    .filter(|v| !v.trim().is_empty()),
            }),
            "import.close" => Ok(Self::ImportClose),
            "import.refresh" => Ok(Self::ImportRefresh),
            "import.select_source" => Ok(Self::ImportSelectSource {
                source_key: parse_required_string_arg(name, args, "source_key")?,
                profile_id: find_arg(args, "profile_id")
                    .map(str::to_string)
                    .filter(|v| !v.trim().is_empty()),
            }),
            "import.toggle_resource" => {
                let raw = parse_required_string_arg(name, args, "resource")?;
                let resource =
                    crate::import::ImportResourceKind::parse(&raw).ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: format!("unknown import resource `{raw}`"),
                    })?;
                Ok(Self::ImportToggleResource {
                    resource,
                    enabled: parse_bool_arg(name, args, "enabled", true)?,
                })
            }
            "import.file" => {
                let raw = parse_required_string_arg(name, args, "kind")?;
                let kind = crate::import::ImportFileKind::parse(&raw).ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("unknown import file kind `{raw}`"),
                })?;
                Ok(Self::ImportFile {
                    kind,
                    path: parse_required_string_arg(name, args, "path")?,
                })
            }
            "default_browser.check" => Ok(Self::DefaultBrowserCheck),
            "default_browser.set" => Ok(Self::DefaultBrowserSet),
            "default_browser.dismiss_prompt" => Ok(Self::DefaultBrowserDismissPrompt {
                dont_ask_again: parse_bool_arg(name, args, "dont_ask_again", false)?,
            }),
            "default_browser.show_prompt" => Ok(Self::DefaultBrowserShowPrompt),
            "spellcheck.set_enabled" => Ok(Self::SpellCheckSetEnabled {
                enabled: parse_bool_arg(name, args, "enabled", true)?,
            }),
            "spellcheck.toggle_language" => {
                let language = parse_required_string_arg(name, args, "language")?;
                let enabled = if find_arg(args, "enabled").is_some() {
                    Some(parse_bool_arg(name, args, "enabled", true)?)
                } else {
                    None
                };
                Ok(Self::SpellCheckToggleLanguage { language, enabled })
            }
            "spellcheck.learn" => Ok(Self::SpellCheckLearn {
                word: parse_required_string_arg(name, args, "word")?,
            }),
            "spellcheck.unlearn" => Ok(Self::SpellCheckUnlearn {
                word: parse_required_string_arg(name, args, "word")?,
            }),
            "spellcheck.refresh_dictionaries" => Ok(Self::SpellCheckRefreshDictionaries),
            "drm.set_enabled" => Ok(Self::DrmSetEnabled {
                enabled: parse_bool_arg(name, args, "enabled", true)?,
            }),
            "drm.set_activation" => {
                let raw = parse_required_string_arg(name, args, "activation")?;
                let activation =
                    crate::drm::WidevineActivation::parse(&raw).ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: format!("unknown Widevine activation `{raw}`"),
                    })?;
                Ok(Self::DrmSetActivation { activation })
            }
            "drm.set_auto_update" => Ok(Self::DrmSetAutoUpdate {
                enabled: parse_bool_arg(name, args, "enabled", true)?,
            }),
            "drm.check_updates" => Ok(Self::DrmCheckUpdates),
            "drm.enable_from_bar" => Ok(Self::DrmEnableFromBar {
                tab_id: TabId(parse_required_u64_arg(name, args, "tab_id")?),
            }),
            "drm.dismiss_bar" => Ok(Self::DrmDismissBar {
                tab_id: TabId(parse_required_u64_arg(name, args, "tab_id")?),
            }),
            "drm.reload_after_crash" => Ok(Self::DrmReloadAfterCrash {
                tab_id: TabId(parse_required_u64_arg(name, args, "tab_id")?),
            }),
            "drm.open_learn_more" => Ok(Self::DrmOpenLearnMore),
            "translation.panel.open" => Ok(Self::Translation(crate::translation::TranslationAction::PanelOpen {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            })),
            "translation.panel.close" => Ok(Self::Translation(crate::translation::TranslationAction::PanelClose)),
            "translation.translate" => Ok(Self::Translation(crate::translation::TranslationAction::Translate {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                source_language: parse_required_string_arg(name, args, "source")?,
                target_language: parse_required_string_arg(name, args, "target")?,
            })),
            "translation.show_original" => Ok(Self::Translation(crate::translation::TranslationAction::ShowOriginal {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            })),
            "translation.always_translate_language" => Ok(Self::Translation(
                crate::translation::TranslationAction::ToggleAlwaysLanguage {
                    language: parse_required_string_arg(name, args, "language")?,
                    tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                    from_settings: parse_bool_arg(name, args, "from_settings", false)?,
                },
            )),
            "translation.never_translate_language" => Ok(Self::Translation(
                crate::translation::TranslationAction::ToggleNeverLanguage {
                    language: parse_required_string_arg(name, args, "language")?,
                    tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                    from_settings: parse_bool_arg(name, args, "from_settings", false)?,
                },
            )),
            "translation.never_translate_site" => Ok(Self::Translation(
                crate::translation::TranslationAction::ToggleNeverSite {
                    origin: parse_required_string_arg(name, args, "origin")?,
                    tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                    from_settings: parse_bool_arg(name, args, "from_settings", false)?,
                },
            )),
            "translation.set_always_offer" => Ok(Self::Translation(
                crate::translation::TranslationAction::SetAutomaticallyPopup {
                    enabled: parse_bool_arg(name, args, "enabled", true)?,
                },
            )),
            "translation.set_enabled" => Ok(Self::Translation(crate::translation::TranslationAction::SetEnabled {
                enabled: parse_bool_arg(name, args, "enabled", true)?,
            })),
            "translation.set_prefer_higher_quality" => Ok(Self::Translation(
                crate::translation::TranslationAction::SetPreferHigherQuality {
                    prefer: parse_bool_arg(name, args, "prefer", false)?,
                    tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                },
            )),
            "translation.download_language" => Ok(Self::Translation(
                crate::translation::TranslationAction::DownloadLanguage {
                    language: parse_required_string_arg(name, args, "language")?,
                },
            )),
            "translation.download_all_languages" => Ok(Self::Translation(
                crate::translation::TranslationAction::DownloadAllLanguages,
            )),
            "translation.remove_language" => Ok(Self::Translation(
                crate::translation::TranslationAction::RemoveLanguage {
                    language: parse_required_string_arg(name, args, "language")?,
                },
            )),
            "translation.remove_all_languages" => Ok(Self::Translation(
                crate::translation::TranslationAction::RemoveAllLanguages,
            )),
            "translation.set_preferred_languages" => {
                let raw = parse_required_string_arg(name, args, "languages")?;
                let languages: Vec<String> = raw
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                Ok(Self::Translation(
                    crate::translation::TranslationAction::SetPreferredLanguages { languages },
                ))
            }
            "translation.open_settings" => Ok(Self::Translation(crate::translation::TranslationAction::OpenSettings)),
            "region.pick" => Ok(Self::RegionPick {
                tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
            }),
            "region.capture" => {
                let x = parse_optional_f32_arg(name, args, "x")?;
                let y = parse_optional_f32_arg(name, args, "y")?;
                let width = parse_optional_f32_arg(name, args, "width")?;
                let height = parse_optional_f32_arg(name, args, "height")?;
                let rect = match (x, y, width, height) {
                    (Some(x), Some(y), Some(width), Some(height)) => Some(RegionRect::new(x, y, width, height)),
                    (None, None, None, None) => None,
                    _ => {
                        return Err(CommandError::InvalidArgument {
                            command: name.to_string(),
                            message: "region.capture requires all of x, y, width, height when specifying a rect"
                                .to_string(),
                        });
                    }
                };
                let whole_page = parse_bool_arg(name, args, "whole_page", rect.is_none())?;
                Ok(Self::RegionCapture {
                    tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                    rect,
                    whole_page,
                })
            }
            "region.cancel" => Ok(Self::RegionCancel),
            "theme.set_system_dark" => Ok(Self::ThemeSetSystemDark {
                prefers_dark: parse_bool_arg(name, args, "prefers_dark", true)?,
            }),
            "theme.set_websites" => {
                let raw = parse_required_string_arg(name, args, "scheme")?;
                Ok(Self::ThemeSetWebsites {
                    scheme: ThemeScheme::parse(&raw).ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: format!("unknown theme scheme `{raw}`"),
                    })?,
                })
            }
            "sidebar.set_pinned_collapsed" => {
                let space_id = SpaceId(parse_required_u64_arg(name, args, "space_id")?);
                let collapsed = match find_arg(args, "collapsed") {
                    None => None,
                    Some("true") => Some(true),
                    Some("false") => Some(false),
                    Some(other) => {
                        return Err(CommandError::InvalidArgument {
                            command: name.to_string(),
                            message: format!("argument `collapsed` expected bool, got `{other}`"),
                        });
                    }
                };
                Ok(Self::SidebarSetPinnedCollapsed { space_id, collapsed })
            }
            _ => {
                if let Some(cmd) = crate::space_routing::parse_command(name, args)? {
                    return Ok(cmd);
                }
                if let Some(cmd) = crate::space_appearance::parse_command(name, args)? {
                    return Ok(cmd);
                }
                if let Some(cmd) = crate::vim_keys::parse_command(name, args)? {
                    return Ok(cmd);
                }
                if let Some(cmd) = crate::tab_actions::parse_command(name, args)? {
                    return Ok(cmd);
                }
                if let Some(cmd) = crate::split_actions::parse_command(name, args)? {
                    return Ok(cmd);
                }
                if let Some(cmd) = crate::chrome_actions::parse_command(name, args)? {
                    return Ok(cmd);
                }
                if let Some(cmd) = crate::yank_webchat_actions::parse_command(name, args)? {
                    return Ok(cmd);
                }
                if let Some(cmd) = crate::page_actions::parse_command(name, args)? {
                    return Ok(cmd);
                }
                if let Some(cmd) = crate::share::parse_command(name, args)? {
                    return Ok(cmd);
                }
                if let Some(cmd) = crate::stub::settings_modules::parse_command(name, args)? {
                    return Ok(cmd);
                }
                if let Some(action) = crate::devtools::DevToolsAction::from_name_and_args(name, args)? {
                    return Ok(Self::DevTools(action));
                }
                if let Some(cmd) = crate::sync::parse_command(name, args)? {
                    return Ok(cmd);
                }
                if let Some(action) = crate::reader::ReaderAction::from_name_and_args(name, args)? {
                    return Ok(Self::Reader(action));
                }
                if let Some(cmd) = crate::background_tabs::parse_command(name, args)? {
                    return Ok(cmd);
                }
                Ok(Self::vim_profile_alias(name, args)?.unwrap_or_else(|| Self::Custom {
                    name: name.to_string(),
                    args: args.to_vec(),
                }))
            }
        }
    }

    /// The vim profile, ported from the fork, names some focus actions its own way. Those names parse to the same
    /// typed commands so keys from either source reach one implementation.
    fn vim_profile_alias(name: &str, args: &[(String, String)]) -> Result<Option<Self>, CommandError> {
        use crate::focus::FocusDirection as Dir;
        let count = parse_optional_u64_arg(name, args, "count")?.map(|c| c.min(u64::from(u32::MAX)) as u32);
        let explorer = |direction| Self::ExplorerMove { direction, count };
        let toolbar = |direction| Self::ToolbarFocusMove { direction, count };
        Ok(Some(match name {
            "explorer.open" => Self::ExplorerActivate,
            "explorer.down" => explorer(Dir::Next),
            "explorer.up" => explorer(Dir::Previous),
            "explorer.first" => explorer(Dir::First),
            "explorer.last" => explorer(Dir::Last),
            "explorer.right" => explorer(Dir::Into),
            "explorer.collapse" => explorer(Dir::Out),
            "explorer.quit" => Self::ExplorerClose,
            "explorer.jump" => Self::ExplorerPick,
            "explorer.visual" => Self::ExplorerSelect { range: true },
            "explorer.toggle_select" => Self::ExplorerSelect { range: false },
            "toolbar.left" => toolbar(Dir::Previous),
            "toolbar.right" => toolbar(Dir::Next),
            "toolbar.first" => toolbar(Dir::First),
            "toolbar.last" => toolbar(Dir::Last),
            "toolbar.press" => Self::ToolbarFocusActivate,
            "toolbar.quit" => Self::ToolbarFocusClose,
            "window.quit" => Self::WindowModeClose,
            "window.drop" => Self::WindowModeDrop,
            _ => return Ok(None),
        }))
    }
}

fn parse_direction_arg(
    command: &str,
    args: &[(String, String)],
    key: &str,
    default: SplitDirection,
) -> Result<SplitDirection, CommandError> {
    match find_arg(args, key) {
        None => Ok(default),
        Some(raw) => parse_direction(raw).ok_or_else(|| CommandError::InvalidArgument {
            command: command.to_string(),
            message: format!("unknown split direction `{raw}`"),
        }),
    }
}

fn parse_optional_f32_arg(command: &str, args: &[(String, String)], key: &str) -> Result<Option<f32>, CommandError> {
    match find_arg(args, key) {
        None => Ok(None),
        Some(raw) => raw
            .trim()
            .parse::<f32>()
            .ok()
            .filter(|value| value.is_finite())
            .map(Some)
            .ok_or_else(|| CommandError::InvalidArgument {
                command: command.to_string(),
                message: format!("argument `{key}` is not a number: `{raw}`"),
            }),
    }
}

/// Parses a comma-separated list such as `tab_ids=3,5,8`.
fn parse_u64_list_arg(command: &str, args: &[(String, String)], key: &str) -> Result<Vec<u64>, CommandError> {
    let raw = parse_required_string_arg(command, args, key)?;
    raw.split(',')
        .map(|part| {
            part.trim().parse::<u64>().map_err(|_| CommandError::InvalidArgument {
                command: command.to_string(),
                message: format!("argument `{key}` has a bad entry: `{part}`"),
            })
        })
        .collect()
}

fn parse_f32_list_arg(command: &str, args: &[(String, String)], key: &str) -> Result<Vec<f32>, CommandError> {
    let raw = parse_required_string_arg(command, args, key)?;
    raw.split(',')
        .map(|part| {
            part.trim()
                .parse::<f32>()
                .ok()
                .filter(|value| value.is_finite())
                .ok_or_else(|| CommandError::InvalidArgument {
                    command: command.to_string(),
                    message: format!("argument `{key}` has a bad entry: `{part}`"),
                })
        })
        .collect()
}

fn parse_tab_move_target(command: &str, args: &[(String, String)]) -> Result<TabMoveTarget, CommandError> {
    let index = parse_optional_u64_arg(command, args, "index")?.unwrap_or(0) as usize;
    let section = find_arg(args, "section").unwrap_or("normal");
    match section {
        "normal" => Ok(TabMoveTarget::Normal {
            space_id: parse_optional_u64_arg(command, args, "space_id")?.map(SpaceId),
            index,
        }),
        "pinned" => Ok(TabMoveTarget::Pinned {
            space_id: parse_optional_u64_arg(command, args, "space_id")?.map(SpaceId),
            index,
        }),
        "folder" => Ok(TabMoveTarget::Folder {
            folder_id: FolderId(parse_required_u64_arg(command, args, "folder_id")?),
            index,
        }),
        "essential" => Ok(TabMoveTarget::Essential { index }),
        other => Err(CommandError::InvalidArgument {
            command: command.to_string(),
            message: format!("unknown section `{other}`"),
        }),
    }
}

fn parse_dnd_drop_command(name: &str, args: &[(String, String)]) -> Result<Command, CommandError> {
    use crate::dnd::DropTarget;

    let target_name = parse_required_string_arg(name, args, "target")?;
    let target = match target_name.as_str() {
        "tab_list" => DropTarget::TabList {
            target: parse_tab_move_target(name, args)?,
        },
        "tab" => DropTarget::Tab {
            tab_id: TabId(parse_required_u64_arg(name, args, "tab_id")?),
        },
        "space" => DropTarget::SpaceIcon {
            space_id: SpaceId(parse_required_u64_arg(name, args, "space_id")?),
        },
        "folder" => DropTarget::Folder {
            folder_id: FolderId(parse_required_u64_arg(name, args, "folder_id")?),
        },
        "essentials" => DropTarget::Essentials {
            index: parse_optional_u64_arg(name, args, "index")?.unwrap_or(usize::MAX as u64) as usize,
        },
        "split_edge" => {
            let raw_zone = find_arg(args, "zone").unwrap_or("right");
            let zone = DropZone::parse(raw_zone).ok_or_else(|| CommandError::InvalidArgument {
                command: name.to_string(),
                message: format!("unknown drop zone `{raw_zone}`"),
            })?;
            DropTarget::SplitEdge {
                target_tab_id: TabId(parse_required_u64_arg(name, args, "tab_id")?),
                zone,
            }
        }
        "address_bar" => DropTarget::AddressBar,
        "downloads" => DropTarget::DownloadsLibrary,
        "webchat" => DropTarget::WebChat {
            site_id: find_arg(args, "site_id")
                .filter(|s| !s.trim().is_empty())
                .map(ChatSiteId::new),
        },
        other => {
            return Err(CommandError::InvalidArgument {
                command: name.to_string(),
                message: format!("unknown dnd.drop target `{other}`"),
            });
        }
    };

    let payload = parse_dnd_payload(name, args)?;

    Ok(Command::DndDrop {
        target,
        payload,
        in_background: parse_bool_arg(name, args, "in_background", false)?,
    })
}

fn parse_dnd_ask_command(name: &str, args: &[(String, String)]) -> Result<Command, CommandError> {
    use crate::dnd::DropAskTarget;
    let target_name = parse_required_string_arg(name, args, "target")?;
    let target = match target_name.as_str() {
        "agent" => DropAskTarget::Agent,
        "webchat" => DropAskTarget::WebChat {
            site_id: find_arg(args, "site_id")
                .filter(|s| !s.trim().is_empty())
                .map(ChatSiteId::new),
            all: parse_bool_arg(name, args, "all", false)?,
        },
        other => {
            return Err(CommandError::InvalidArgument {
                command: name.to_string(),
                message: format!("unknown dnd.ask target `{other}`"),
            });
        }
    };
    Ok(Command::DndAsk {
        payload: parse_dnd_payload(name, args)?,
        target,
        prompt_id: find_arg(args, "prompt_id")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    })
}

fn parse_dnd_payload(name: &str, args: &[(String, String)]) -> Result<crate::dnd::DragPayload, CommandError> {
    use crate::dnd::DragPayload;
    let kind = parse_required_string_arg(name, args, "kind")?;
    let payload = match kind.as_str() {
        "link" => DragPayload::Link {
            url: parse_required_string_arg(name, args, "url")?,
            title: find_arg(args, "title").map(str::to_string),
        },
        "text" => DragPayload::Text {
            text: parse_required_string_arg(name, args, "text")?,
        },
        "file" => DragPayload::Files {
            paths: vec![std::path::PathBuf::from(parse_required_string_arg(name, args, "path")?)],
        },
        "image" => {
            let url = find_arg(args, "url")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let path = find_arg(args, "path")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(std::path::PathBuf::from);
            if url.is_none() && path.is_none() {
                return Err(CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: "image drag payload requires `url` or `path`".to_string(),
                });
            }
            DragPayload::Image {
                url,
                path,
                title: find_arg(args, "title").map(str::to_string),
                source_tab_id: parse_optional_u64_arg(name, args, "tab_id")?.map(TabId),
                bytes: None,
                mime: None,
            }
        }
        "tabs" => DragPayload::Tabs {
            tab_ids: parse_u64_list_arg(name, args, "tab_ids")?
                .into_iter()
                .map(TabId)
                .collect(),
        },
        "video" => DragPayload::Video {
            tab_id: TabId(parse_required_u64_arg(name, args, "tab_id")?),
            url: find_arg(args, "url").unwrap_or_default().to_string(),
            title: find_arg(args, "title").map(str::to_string),
            time_ms: parse_optional_u64_arg(name, args, "time_ms")?,
        },
        other => {
            return Err(CommandError::InvalidArgument {
                command: name.to_string(),
                message: format!("unknown dnd payload kind `{other}`"),
            });
        }
    };
    Ok(payload)
}

/// Scalar or identifier type expected for a command argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArgumentType {
    String,
    Bool,
    Integer,
    TabId,
    SpaceId,
    FolderId,
    NotificationId,
    SidePanelId,
    AgentId,
    ConversationId,
    ChatSiteId,
    SplitDirection,
    ThemeScheme,
    Float,
    ToolbarLayout,
    SidebarSide,
    SitePermission,
    PermissionState,
}

/// Schema entry describing one argument of a command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArgumentSchema {
    pub name: String,
    pub arg_type: ArgumentType,
    pub required: bool,
    pub description: String,
}

impl ArgumentSchema {
    pub fn new(
        name: impl Into<String>,
        arg_type: ArgumentType,
        required: bool,
        description: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            arg_type,
            required,
            description: description.into(),
        }
    }
}

/// Metadata describing a registered command for the command palette and keymap validation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandDescriptor {
    pub name: String,
    pub title: String,
    pub description: String,
    pub arguments: Vec<ArgumentSchema>,
}

/// Whether a command belongs to the agents or the web chat, which are nowhere to be seen while AI features are off.
pub fn is_ai_command(name: &str) -> bool {
    let of_agents = [
        "background_tabs.close_agent_run",
        "background_tabs.close_finished",
        "debug.sample_agent",
        "debug.toggle_agent_service",
    ];
    of_agents.contains(&name)
        || ["agent.", "agents.", "webchat."]
            .iter()
            .any(|prefix| name.starts_with(prefix))
}

/// Errors returned when invoking a command fails.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandError {
    UnknownCommand(String),
    InvalidArgument { command: String, message: String },
    TargetNotFound { command: String, target: String },
    BackendUnavailable(String),
    Failed(String),
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownCommand(name) => write!(f, "unknown command `{name}`"),
            Self::InvalidArgument { command, message } => {
                write!(f, "invalid argument for `{command}`: {message}")
            }
            Self::TargetNotFound { command, target } => {
                write!(f, "target `{target}` not found for `{command}`")
            }
            Self::BackendUnavailable(message) => write!(f, "backend unavailable: {message}"),
            Self::Failed(message) => write!(f, "command failed: {message}"),
        }
    }
}

impl std::error::Error for CommandError {}

pub type CommandResult = Result<(), CommandError>;

/// Descriptors for the core's built-in commands.
/// Process-wide cached descriptor list for all built-in browser commands (constructed once on first access).
pub fn builtin_command_descriptors_shared() -> &'static [CommandDescriptor] {
    static DESCRIPTORS: std::sync::OnceLock<Vec<CommandDescriptor>> = std::sync::OnceLock::new();
    DESCRIPTORS.get_or_init(build_builtin_command_descriptors).as_slice()
}

pub fn builtin_command_descriptors() -> Vec<CommandDescriptor> {
    builtin_command_descriptors_shared().to_vec()
}

fn build_builtin_command_descriptors() -> Vec<CommandDescriptor> {
    let mut descriptors = vec![
        CommandDescriptor {
            name: "tab.new".to_string(),
            title: "New Tab".to_string(),
            description: "Open a new browser tab".to_string(),
            arguments: vec![
                ArgumentSchema::new("url", ArgumentType::String, false, "Initial URL to load"),
                ArgumentSchema::new("after", ArgumentType::TabId, false, "Insert after this tab"),
                ArgumentSchema::new("activate", ArgumentType::Bool, false, "Focus the new tab"),
            ],
        },
        CommandDescriptor {
            name: "page.dialog.answer".to_string(),
            title: "Answer Page Dialog".to_string(),
            description: "Answer the dialog the page is waiting on (OK, Leave page, Open Link, Done)".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Tab whose dialog to answer"),
                ArgumentSchema::new("accepted", ArgumentType::Bool, false, "OK rather than Cancel"),
                ArgumentSchema::new("text", ArgumentType::String, false, "A prompt's text or a picked date"),
                ArgumentSchema::new("color", ArgumentType::String, false, "A picked colour, #rrggbb"),
                ArgumentSchema::new("checked", ArgumentType::Bool, false, "The dialog's checkbox"),
            ],
        },
        CommandDescriptor {
            name: "passwords.open".to_string(),
            title: "Saved Passwords".to_string(),
            description: "Open your saved logins".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "password.prompt.answer".to_string(),
            title: "Answer Password Prompt".to_string(),
            description: "Save, update, or decline the login a page sent".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Tab"),
                ArgumentSchema::new(
                    "action",
                    ArgumentType::String,
                    true,
                    "save, update, not_now, never or remove",
                ),
                ArgumentSchema::new("username", ArgumentType::String, false, "Username to save"),
                ArgumentSchema::new("password", ArgumentType::String, false, "Password to save"),
            ],
        },
        CommandDescriptor {
            name: "print.set".to_string(),
            title: "Change Print Setting".to_string(),
            description: "Change a setting of the open print dialog".to_string(),
            arguments: vec![
                ArgumentSchema::new(
                    "key",
                    ArgumentType::String,
                    true,
                    "destination, copies, paper, orientation, pages, scale, margins, backgrounds, headers_footers or simplify",
                ),
                ArgumentSchema::new("value", ArgumentType::String, false, "The new value"),
            ],
        },
        CommandDescriptor {
            name: "print.run".to_string(),
            title: "Print From the Print Dialog".to_string(),
            description: "Print, or save as PDF, what the print dialog shows".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "print.cancel".to_string(),
            title: "Close Print Dialog".to_string(),
            description: "Close the print dialog without printing".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "webshare.choose".to_string(),
            title: "Send Page's Share".to_string(),
            description: "Send what the page shares to a target of its share sheet".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Tab"),
                ArgumentSchema::new(
                    "target",
                    ArgumentType::String,
                    true,
                    "copy, email, webchat:<site>, qr, or done",
                ),
            ],
        },
        CommandDescriptor {
            name: "protocol_handler.set_action".to_string(),
            title: "Choose Application for Links".to_string(),
            description: "Choose what links of a scheme open with: ask, the system's application, or a site"
                .to_string(),
            arguments: vec![
                ArgumentSchema::new("scheme", ArgumentType::String, true, "Link scheme, such as mailto"),
                ArgumentSchema::new(
                    "action",
                    ArgumentType::String,
                    true,
                    "ask, system, or the URL template of a site that handles them",
                ),
            ],
        },
        CommandDescriptor {
            name: "protocol_handler.remove".to_string(),
            title: "Remove Site as Link Handler".to_string(),
            description: "Stop a site from opening links of a scheme".to_string(),
            arguments: vec![
                ArgumentSchema::new("scheme", ArgumentType::String, true, "Link scheme"),
                ArgumentSchema::new("url_template", ArgumentType::String, true, "The site's URL template"),
            ],
        },
        CommandDescriptor {
            name: "storage_access.forget".to_string(),
            title: "Forget Embedded Site's Cookie Access".to_string(),
            description: "Forget the decision on an embedded site's cookies under a site".to_string(),
            arguments: vec![
                ArgumentSchema::new("top", ArgumentType::String, true, "The site it is embedded in"),
                ArgumentSchema::new("embedded", ArgumentType::String, true, "The embedded site"),
            ],
        },
        CommandDescriptor {
            name: "webshare.cancel".to_string(),
            title: "Close Page's Share Sheet".to_string(),
            description: "Close the page's share sheet without sharing".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Tab")],
        },
        CommandDescriptor {
            name: "http_auth.answer".to_string(),
            title: "Answer Login Prompt".to_string(),
            description: "Sign in to the site's HTTP login prompt, or cancel it (no username)".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Tab"),
                ArgumentSchema::new("username", ArgumentType::String, false, "Username; leave out to cancel"),
                ArgumentSchema::new("password", ArgumentType::String, false, "Password"),
                ArgumentSchema::new(
                    "remember",
                    ArgumentType::Bool,
                    false,
                    "Save the login with the passwords",
                ),
            ],
        },
        CommandDescriptor {
            name: "passkeys.load".to_string(),
            title: "List Passkeys".to_string(),
            description: "List the passkeys Zendia keeps in your keyring".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "passkey.remove".to_string(),
            title: "Remove Passkey".to_string(),
            description: "Remove a passkey Zendia keeps".to_string(),
            arguments: vec![ArgumentSchema::new("id", ArgumentType::String, true, "Credential id")],
        },
        CommandDescriptor {
            name: "passkey.prompt.show".to_string(),
            title: "Show Passkey Prompt".to_string(),
            description: "Open the page's folded passkey prompt".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Tab"),
                ArgumentSchema::new("open", ArgumentType::Bool, false, "Open rather than fold"),
            ],
        },
        CommandDescriptor {
            name: "passkey.prompt.answer".to_string(),
            title: "Answer Passkey Prompt".to_string(),
            description: "Pick a passkey or where to keep one, give the PIN, or cancel".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Tab"),
                ArgumentSchema::new("choose", ArgumentType::Integer, false, "Index of the option to pick"),
                ArgumentSchema::new("pin", ArgumentType::String, false, "The PIN asked for"),
            ],
        },
        CommandDescriptor {
            name: "password.prompt.show".to_string(),
            title: "Show Password Prompt".to_string(),
            description: "Open the page's folded password prompt".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Tab"),
                ArgumentSchema::new("open", ArgumentType::Bool, false, "Open rather than fold"),
            ],
        },
        CommandDescriptor {
            name: "notification.click".to_string(),
            title: "Click Notification".to_string(),
            description: "Activate a web notification and switch to its tab and space".to_string(),
            arguments: vec![ArgumentSchema::new(
                "id",
                ArgumentType::Integer,
                true,
                "Notification id",
            )],
        },
        CommandDescriptor {
            name: "notification.button_click".to_string(),
            title: "Press Notification Button".to_string(),
            description: "Press a button of an extension's notification".to_string(),
            arguments: vec![
                ArgumentSchema::new("id", ArgumentType::Integer, true, "Notification id"),
                ArgumentSchema::new("button", ArgumentType::Integer, true, "Which button, from 0"),
            ],
        },
        CommandDescriptor {
            name: "web_notification.dismiss".to_string(),
            title: "Dismiss Web Notification".to_string(),
            description: "Close an active or fallback web notification".to_string(),
            arguments: vec![
                ArgumentSchema::new("id", ArgumentType::Integer, true, "Notification id"),
                ArgumentSchema::new("by_user", ArgumentType::Bool, false, "Dismissed by user"),
            ],
        },
        CommandDescriptor {
            name: "notification.focus_tab".to_string(),
            title: "Focus Notification Tab".to_string(),
            description: "Switch to a notification's space and activate its tab".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, true, "Tab to focus")],
        },
        CommandDescriptor {
            name: "notification.open_url".to_string(),
            title: "Open Notification URL".to_string(),
            description: "Open a URL from a closed tab's notification in a new tab".to_string(),
            arguments: vec![
                ArgumentSchema::new("url", ArgumentType::String, true, "URL to open"),
                ArgumentSchema::new("after", ArgumentType::TabId, false, "Insert after tab"),
            ],
        },
        CommandDescriptor {
            name: "notifications.toggle_dnd".to_string(),
            title: "Toggle Do Not Disturb".to_string(),
            description: "Hold or resume website notifications".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "notifications.flush_held".to_string(),
            title: "Show Held Notifications".to_string(),
            description: "Deliver website notifications held during full screen or Do Not Disturb".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "permission.prompt.show".to_string(),
            title: "Show Permission Prompt".to_string(),
            description: "Open or fold a waiting site permission prompt".to_string(),
            arguments: vec![
                ArgumentSchema::new("view_id", ArgumentType::Integer, true, "Hub view id"),
                ArgumentSchema::new("answer_id", ArgumentType::Integer, true, "Prompt answer id"),
                ArgumentSchema::new("open", ArgumentType::Bool, false, "Open rather than fold"),
            ],
        },
        CommandDescriptor {
            name: "permission.prompt.set_remember".to_string(),
            title: "Toggle Remember Permission".to_string(),
            description: "Toggle 'Remember this decision' on a pending permission prompt".to_string(),
            arguments: vec![
                ArgumentSchema::new("view_id", ArgumentType::Integer, true, "Hub view id"),
                ArgumentSchema::new("answer_id", ArgumentType::Integer, true, "Prompt answer id"),
                ArgumentSchema::new("remember", ArgumentType::Bool, false, "Remember decision"),
            ],
        },
        CommandDescriptor {
            name: "permission.prompt.select_device".to_string(),
            title: "Select Permission Device".to_string(),
            description: "Choose a camera, microphone, or screen source in a permission prompt".to_string(),
            arguments: vec![
                ArgumentSchema::new("view_id", ArgumentType::Integer, true, "Hub view id"),
                ArgumentSchema::new("answer_id", ArgumentType::Integer, true, "Prompt answer id"),
                ArgumentSchema::new("kind", ArgumentType::String, true, "audio, video or screen"),
                ArgumentSchema::new("device_id", ArgumentType::String, true, "Device identifier"),
            ],
        },
        CommandDescriptor {
            name: "permission.prompt.answer".to_string(),
            title: "Answer Permission Prompt".to_string(),
            description: "Allow, block, or dismiss a pending site permission prompt".to_string(),
            arguments: vec![
                ArgumentSchema::new("view_id", ArgumentType::Integer, true, "Hub view id"),
                ArgumentSchema::new("answer_id", ArgumentType::Integer, true, "Prompt answer id"),
                ArgumentSchema::new("action", ArgumentType::String, true, "allow, block or dismiss"),
            ],
        },
        CommandDescriptor {
            name: "site.permission.clear_all".to_string(),
            title: "Clear Site Permissions".to_string(),
            description: "Remove all per-site overrides for a permission kind".to_string(),
            arguments: vec![ArgumentSchema::new(
                "permission",
                ArgumentType::String,
                true,
                "Permission kind (notifications, location, microphone, ...)",
            )],
        },
        CommandDescriptor {
            name: "site.permission.policy.set".to_string(),
            title: "Set Default Permission Policy".to_string(),
            description: "Block or allow new permission requests globally".to_string(),
            arguments: vec![
                ArgumentSchema::new("permission", ArgumentType::String, true, "Permission kind"),
                ArgumentSchema::new("block_new", ArgumentType::Bool, false, "Block new requests"),
            ],
        },
        CommandDescriptor {
            name: "sharing.toggle_mic".to_string(),
            title: "Mute or Unmute Shared Microphone".to_string(),
            description: "Toggle microphone mute for a tab sharing devices".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Tab")],
        },
        CommandDescriptor {
            name: "sharing.toggle_camera".to_string(),
            title: "Turn Shared Camera On or Off".to_string(),
            description: "Toggle camera output for a tab sharing devices".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Tab")],
        },
        CommandDescriptor {
            name: "sharing.stop".to_string(),
            title: "Stop Sharing Devices".to_string(),
            description: "Stop active camera, microphone, screen, or location sharing for a tab".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Tab")],
        },
        CommandDescriptor {
            name: "sharing.focus_tab".to_string(),
            title: "Focus Sharing Tab".to_string(),
            description: "Switch to the tab currently sharing camera, microphone, or screen".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, true, "Tab")],
        },
        CommandDescriptor {
            name: "login.save".to_string(),
            title: "Save Login".to_string(),
            description: "Add a login or change a saved one".to_string(),
            arguments: vec![
                ArgumentSchema::new("guid", ArgumentType::String, false, "Login to change"),
                ArgumentSchema::new("origin", ArgumentType::String, true, "Site"),
                ArgumentSchema::new("username", ArgumentType::String, false, "Username"),
                ArgumentSchema::new("password", ArgumentType::String, true, "Password"),
            ],
        },
        CommandDescriptor {
            name: "login.remove".to_string(),
            title: "Remove Login".to_string(),
            description: "Remove a saved login".to_string(),
            arguments: vec![ArgumentSchema::new("guid", ArgumentType::String, true, "Login")],
        },
        CommandDescriptor {
            name: "logins.remove_all".to_string(),
            title: "Remove All Logins".to_string(),
            description: "Remove every saved login".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "login.never_save.remove".to_string(),
            title: "Allow Saving for Site".to_string(),
            description: "Take a site off the Never save list".to_string(),
            arguments: vec![ArgumentSchema::new("origin", ArgumentType::String, true, "Site")],
        },
        CommandDescriptor {
            name: "logins.import".to_string(),
            title: "Import Passwords".to_string(),
            description: "Import logins from a CSV file".to_string(),
            arguments: vec![ArgumentSchema::new("path", ArgumentType::String, true, "CSV file")],
        },
        CommandDescriptor {
            name: "logins.export".to_string(),
            title: "Export Passwords".to_string(),
            description: "Export your logins to a CSV file".to_string(),
            arguments: vec![ArgumentSchema::new("path", ArgumentType::String, true, "CSV file")],
        },
        CommandDescriptor {
            name: "login.dropdown.move".to_string(),
            title: "Next Saved Login".to_string(),
            description: "Move through the logins offered for a field".to_string(),
            arguments: vec![ArgumentSchema::new(
                "delta",
                ArgumentType::String,
                false,
                "Rows to move",
            )],
        },
        CommandDescriptor {
            name: "login.dropdown.pick".to_string(),
            title: "Use Saved Login".to_string(),
            description: "Fill the chosen login".to_string(),
            arguments: vec![ArgumentSchema::new("index", ArgumentType::String, false, "Row")],
        },
        CommandDescriptor {
            name: "login.dropdown.close".to_string(),
            title: "Close Saved Logins".to_string(),
            description: "Close the list of logins under a field".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "login.generate_password".to_string(),
            title: "Use a Generated Password".to_string(),
            description: "Generate and fill a strong password into the active password form".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Tab")],
        },
        CommandDescriptor {
            name: "login.fill_saved".to_string(),
            title: "Fill Saved Login".to_string(),
            description: "Fill a saved login into the active login form".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Tab"),
                ArgumentSchema::new("guid", ArgumentType::String, true, "Login GUID"),
            ],
        },
        CommandDescriptor {
            name: "passwords.set_primary".to_string(),
            title: "Change Primary Password".to_string(),
            description: "Set, change or remove the primary password".to_string(),
            arguments: vec![
                ArgumentSchema::new("current", ArgumentType::String, false, "Current primary password"),
                ArgumentSchema::new(
                    "new",
                    ArgumentType::String,
                    false,
                    "New primary password, empty to remove",
                ),
            ],
        },
        CommandDescriptor {
            name: "passwords.unlock".to_string(),
            title: "Unlock Passwords".to_string(),
            description: "Give the primary password so logins fill".to_string(),
            arguments: vec![ArgumentSchema::new(
                "password",
                ArgumentType::String,
                true,
                "Primary password",
            )],
        },
        CommandDescriptor {
            name: "autofill.prompt.answer".to_string(),
            title: "Answer Autofill Prompt".to_string(),
            description: "Save, update or decline the address or card a form sent".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Tab"),
                ArgumentSchema::new("action", ArgumentType::String, true, "save, not_now or never"),
            ],
        },
        CommandDescriptor {
            name: "autofill.prompt.show".to_string(),
            title: "Show Autofill Prompt".to_string(),
            description: "Open the page's folded save address or card prompt".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Tab"),
                ArgumentSchema::new("open", ArgumentType::Bool, false, "Open rather than fold"),
            ],
        },
        CommandDescriptor {
            name: "autofill.address.save".to_string(),
            title: "Save Address".to_string(),
            description: "Add or change a saved address".to_string(),
            arguments: vec![
                ArgumentSchema::new("guid", ArgumentType::String, false, "Address to change"),
                ArgumentSchema::new("name", ArgumentType::String, false, "Name"),
                ArgumentSchema::new("organization", ArgumentType::String, false, "Organization"),
                ArgumentSchema::new("street_address", ArgumentType::String, false, "Street address"),
                ArgumentSchema::new("city", ArgumentType::String, false, "City"),
                ArgumentSchema::new("state", ArgumentType::String, false, "State or province"),
                ArgumentSchema::new("postal_code", ArgumentType::String, false, "Postal code"),
                ArgumentSchema::new("country", ArgumentType::String, false, "Country"),
                ArgumentSchema::new("tel", ArgumentType::String, false, "Phone"),
                ArgumentSchema::new("email", ArgumentType::String, false, "Email"),
            ],
        },
        CommandDescriptor {
            name: "autofill.card.save".to_string(),
            title: "Save Payment Card".to_string(),
            description: "Add or change a saved card".to_string(),
            arguments: vec![
                ArgumentSchema::new("guid", ArgumentType::String, false, "Card to change"),
                ArgumentSchema::new("name", ArgumentType::String, false, "Name on card"),
                ArgumentSchema::new("number", ArgumentType::String, true, "Card number"),
                ArgumentSchema::new("exp_month", ArgumentType::String, false, "Expiry month"),
                ArgumentSchema::new("exp_year", ArgumentType::String, false, "Expiry year"),
            ],
        },
        CommandDescriptor {
            name: "autofill.remove".to_string(),
            title: "Remove Address or Card".to_string(),
            description: "Remove a saved address or card".to_string(),
            arguments: vec![ArgumentSchema::new(
                "guid",
                ArgumentType::String,
                true,
                "Address or card",
            )],
        },
        CommandDescriptor {
            name: "form_history.remove".to_string(),
            title: "Forget Form Entry".to_string(),
            description: "Forget one value typed in a field".to_string(),
            arguments: vec![
                ArgumentSchema::new("field", ArgumentType::String, true, "Field name"),
                ArgumentSchema::new("value", ArgumentType::String, true, "Value"),
            ],
        },
        CommandDescriptor {
            name: "form_history.clear".to_string(),
            title: "Clear Form History".to_string(),
            description: "Forget everything typed in forms".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "page.dialog.color".to_string(),
            title: "Pick Colour".to_string(),
            description: "Change the colour of the open colour picker".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Tab whose picker it is"),
                ArgumentSchema::new("color", ArgumentType::String, true, "Colour, #rrggbb"),
            ],
        },
        CommandDescriptor {
            name: "tab.close".to_string(),
            title: "Close Tab".to_string(),
            description: "Close the active or specified tab".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Tab to close"),
                ArgumentSchema::new("force", ArgumentType::Bool, false, "Close without waiting for page"),
            ],
        },
        CommandDescriptor {
            name: "tab.activate".to_string(),
            title: "Activate Tab".to_string(),
            description: "Switch focus to a tab".to_string(),
            arguments: vec![ArgumentSchema::new(
                "tab_id",
                ArgumentType::TabId,
                true,
                "Tab to activate",
            )],
        },
        CommandDescriptor {
            name: "tab.next".to_string(),
            title: "Next Tab".to_string(),
            description: "Switch to the next tab in the strip".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "tab.switch_recent".to_string(),
            title: "Switch to Recent Tab".to_string(),
            description: "Switch between the two tabs used last, or to the next tab if that is turned off".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "tab.previous".to_string(),
            title: "Previous Tab".to_string(),
            description: "Switch to the previous tab in the strip".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "location.focus".to_string(),
            title: "Focus Location Bar".to_string(),
            description: "Move keyboard focus to the address bar".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "address_bar.open".to_string(),
            title: "Open Floating Address Bar".to_string(),
            description: "Open the floating address bar over the page".to_string(),
            arguments: vec![
                ArgumentSchema::new(
                    "new_tab",
                    ArgumentType::Bool,
                    false,
                    "Open submitted URL or search in a new tab",
                ),
                ArgumentSchema::new(
                    "initial_query",
                    ArgumentType::String,
                    false,
                    "Optional initial query text",
                ),
            ],
        },
        CommandDescriptor {
            name: "address_bar.submit".to_string(),
            title: "Submit Address Bar".to_string(),
            description: "Navigate to a URL or search query in the current or a new tab".to_string(),
            arguments: vec![
                ArgumentSchema::new("input", ArgumentType::String, true, "URL or search query text"),
                ArgumentSchema::new(
                    "new_tab",
                    ArgumentType::Bool,
                    false,
                    "Whether to open the destination in a new tab",
                ),
            ],
        },
        CommandDescriptor {
            name: "address_bar.switch_to_tab".to_string(),
            title: "Switch to Open Tab".to_string(),
            description: "Activate an open tab across spaces from the address bar".to_string(),
            arguments: vec![ArgumentSchema::new(
                "tab_id",
                ArgumentType::TabId,
                true,
                "Tab to switch to",
            )],
        },
        CommandDescriptor {
            name: "address_bar.copy_current_url".to_string(),
            title: "Copy Current URL".to_string(),
            description: "Copy the active tab's URL to the clipboard".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "palette.open".to_string(),
            title: "Open Command Palette".to_string(),
            description: "Open the command palette in Actions mode".to_string(),
            arguments: vec![ArgumentSchema::new(
                "initial_query",
                ArgumentType::String,
                false,
                "Optional initial filter query",
            )],
        },
        CommandDescriptor {
            name: "site.panel.toggle".to_string(),
            title: "Toggle Site Data Panel".to_string(),
            description: "Open or close the site security, permissions, and extensions panel".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "site.permission.set".to_string(),
            title: "Set Site Permission".to_string(),
            description: "Allow, block, or reset a permission for a site origin".to_string(),
            arguments: vec![
                ArgumentSchema::new(
                    "origin",
                    ArgumentType::String,
                    false,
                    "Target origin (defaults to active tab)",
                ),
                ArgumentSchema::new("permission", ArgumentType::SitePermission, true, "Permission category"),
                ArgumentSchema::new(
                    "state",
                    ArgumentType::PermissionState,
                    true,
                    "Permission state (allow, block, prompt)",
                ),
            ],
        },
        CommandDescriptor {
            name: "site.tracking_protection.toggle".to_string(),
            title: "Toggle Tracking Protection".to_string(),
            description: "Enable or disable tracking protection for the current site".to_string(),
            arguments: vec![ArgumentSchema::new(
                "origin",
                ArgumentType::String,
                false,
                "Target origin (defaults to active tab)",
            )],
        },
        CommandDescriptor {
            name: "site.clear_data".to_string(),
            title: "Clear Site Data".to_string(),
            description: "Clear cookies and stored site data for the current site".to_string(),
            arguments: vec![ArgumentSchema::new(
                "origin",
                ArgumentType::String,
                false,
                "Target origin (defaults to active tab)",
            )],
        },
        CommandDescriptor {
            name: "site.bookmark.toggle".to_string(),
            title: "Toggle Page Bookmark".to_string(),
            description: "Bookmark or unbookmark the active tab's page".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "site.screenshot".to_string(),
            title: "Capture Screenshot".to_string(),
            description: "Capture a screenshot of the current page".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "site.share".to_string(),
            title: "Share Page".to_string(),
            description: "Share or copy the current page link".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "site.reader_mode.toggle".to_string(),
            title: "Toggle Reader Mode".to_string(),
            description: "Toggle reader view for the active page".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "site.bookmark.edit".to_string(),
            title: "Bookmark Current Tab".to_string(),
            description: "Bookmark the page if needed and open the bookmark panel".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "bookmark.update".to_string(),
            title: "Edit Bookmark".to_string(),
            description: "Change a bookmark's name, folder and spaces".to_string(),
            arguments: vec![
                ArgumentSchema::new("bookmark_id", ArgumentType::String, true, "Bookmark ID"),
                ArgumentSchema::new("title", ArgumentType::String, true, "Name"),
                ArgumentSchema::new("folder_id", ArgumentType::String, false, "Folder ID"),
                ArgumentSchema::new("spaces", ArgumentType::String, false, "Comma-separated space IDs"),
                ArgumentSchema::new("url", ArgumentType::String, false, "New address"),
            ],
        },
        CommandDescriptor {
            name: "bookmark.remove".to_string(),
            title: "Remove Bookmark".to_string(),
            description: "Delete a bookmark".to_string(),
            arguments: vec![
                ArgumentSchema::new("bookmark_id", ArgumentType::String, true, "Bookmark ID"),
                ArgumentSchema::new("undoable", ArgumentType::Bool, false, "Offer Undo in a toast"),
            ],
        },
        CommandDescriptor {
            name: "bookmark.open".to_string(),
            title: "Open Bookmark".to_string(),
            description: "Open a bookmark in a new tab or the active one".to_string(),
            arguments: vec![
                ArgumentSchema::new("bookmark_id", ArgumentType::String, true, "Bookmark ID"),
                ArgumentSchema::new("new_tab", ArgumentType::Bool, false, "Open in a new tab (default true)"),
                ArgumentSchema::new(
                    "in_background",
                    ArgumentType::Bool,
                    false,
                    "Leave the new tab in the background",
                ),
            ],
        },
        CommandDescriptor {
            name: "bookmark.move".to_string(),
            title: "Move Bookmark".to_string(),
            description: "Move a bookmark into a folder, before another bookmark or to the end".to_string(),
            arguments: vec![
                ArgumentSchema::new("bookmark_id", ArgumentType::String, true, "Bookmark ID"),
                ArgumentSchema::new("folder_id", ArgumentType::String, true, "Folder ID"),
                ArgumentSchema::new("before", ArgumentType::String, false, "Bookmark ID to stand before"),
            ],
        },
        CommandDescriptor {
            name: "bookmark.restore".to_string(),
            title: "Undo Remove Bookmark".to_string(),
            description: "Put back the bookmarks or folder removed last".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "bookmark.folder.rename".to_string(),
            title: "Rename Bookmark Folder".to_string(),
            description: "Rename one of your bookmark folders".to_string(),
            arguments: vec![
                ArgumentSchema::new("folder_id", ArgumentType::String, true, "Folder ID"),
                ArgumentSchema::new("title", ArgumentType::String, true, "Name"),
            ],
        },
        CommandDescriptor {
            name: "bookmark.folder.remove".to_string(),
            title: "Remove Bookmark Folder".to_string(),
            description: "Remove one of your bookmark folders with everything in it".to_string(),
            arguments: vec![ArgumentSchema::new(
                "folder_id",
                ArgumentType::String,
                true,
                "Folder ID",
            )],
        },
        CommandDescriptor {
            name: "download.record_file".to_string(),
            title: "Record Saved File".to_string(),
            description: "List a file the browser saved itself as a finished download".to_string(),
            arguments: vec![
                ArgumentSchema::new("path", ArgumentType::String, true, "File path"),
                ArgumentSchema::new("url", ArgumentType::String, false, "Page the file came from"),
            ],
        },
        CommandDescriptor {
            name: "bookmark.folder.create".to_string(),
            title: "New Bookmark Folder".to_string(),
            description: "Create a bookmark folder".to_string(),
            arguments: vec![
                ArgumentSchema::new("parent", ArgumentType::String, false, "Parent folder ID"),
                ArgumentSchema::new("title", ArgumentType::String, false, "Name"),
            ],
        },
        CommandDescriptor {
            name: "site.clear_data.confirm".to_string(),
            title: "Remove Cookies and Site Data".to_string(),
            description: "Remove the cookies and site data of a base domain and its subdomains".to_string(),
            arguments: vec![ArgumentSchema::new(
                "base_domain",
                ArgumentType::String,
                true,
                "Base domain",
            )],
        },
        CommandDescriptor {
            name: "site.identity.open".to_string(),
            title: "Site Information".to_string(),
            description: "Open the connection security popup for the active page".to_string(),
            arguments: vec![],
        },
        CommandDescriptor {
            name: "page_info.open".to_string(),
            title: "Page Info".to_string(),
            description: "Open Page Info for a tab: general, media, permissions or security".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab"),
                ArgumentSchema::new(
                    "section",
                    ArgumentType::String,
                    false,
                    "general, media, permissions or security",
                ),
            ],
        },
        CommandDescriptor {
            name: "site.get_extensions".to_string(),
            title: "Add Extensions".to_string(),
            description: "Switch to an extension store, opening it in a new tab if none is open".to_string(),
            arguments: vec![ArgumentSchema::new(
                "store",
                ArgumentType::String,
                false,
                "firefox (addons.mozilla.org, the default) or chrome (Chrome Web Store)",
            )],
        },
        CommandDescriptor {
            name: "settings.set_search_engine".to_string(),
            title: "Set Default Search Engine".to_string(),
            description: "Set the default search engine used by the address bar".to_string(),
            arguments: vec![
                ArgumentSchema::new("name", ArgumentType::String, true, "Display name of the search engine"),
                ArgumentSchema::new("search_url", ArgumentType::String, true, "Search URL template with %s"),
            ],
        },
        CommandDescriptor {
            name: "layout.toggle_compact_mode".to_string(),
            title: "Toggle Compact Mode".to_string(),
            description: "Toggle compact mode in profile layout settings".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "sidebar.toggle_side".to_string(),
            title: "Toggle Tabs on Right".to_string(),
            description: "Move the vertical sidebar between left and right edges".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "folder.collapse_all".to_string(),
            title: "Collapse All Folders".to_string(),
            description: "Collapse every folder in the active space".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "folder.expand_all".to_string(),
            title: "Expand All Folders".to_string(),
            description: "Expand every folder in the active space".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "navigation.back".to_string(),
            title: "Go Back".to_string(),
            description: "Navigate one step back in session history".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "navigation.forward".to_string(),
            title: "Go Forward".to_string(),
            description: "Navigate one step forward in session history".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "navigation.reload".to_string(),
            title: "Reload Page".to_string(),
            description: "Reload the current page".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab"),
                ArgumentSchema::new("bypass_cache", ArgumentType::Bool, false, "Ignore cached resources"),
            ],
        },
        CommandDescriptor {
            name: "address_bar.record_choice".to_string(),
            title: "Record Address Bar Choice".to_string(),
            description: "Teach the address bar which actions you use and which you pass over".to_string(),
            arguments: vec![
                ArgumentSchema::new("used", ArgumentType::String, false, "The action picked"),
                ArgumentSchema::new("seen", ArgumentType::String, true, "The actions shown, one per line"),
            ],
        },
        CommandDescriptor {
            name: "toolbar.customize".to_string(),
            title: "Customize Toolbar".to_string(),
            description: "Choose which buttons the toolbar shows, and their order".to_string(),
            arguments: vec![],
        },
        CommandDescriptor {
            name: "toolbar.customize_close".to_string(),
            title: "Close Customize Toolbar".to_string(),
            description: "Close the toolbar customization panel".to_string(),
            arguments: vec![],
        },
        CommandDescriptor {
            name: "toolbar.item.set_visible".to_string(),
            title: "Show or Hide Toolbar Button".to_string(),
            description: "Put a toolbar button on or take it off".to_string(),
            arguments: vec![
                ArgumentSchema::new("item_id", ArgumentType::String, true, "Toolbar item id"),
                ArgumentSchema::new("visible", ArgumentType::Bool, true, "Whether it shows"),
            ],
        },
        CommandDescriptor {
            name: "toolbar.item.move".to_string(),
            title: "Move Toolbar Button".to_string(),
            description: "Move a toolbar button within its area".to_string(),
            arguments: vec![
                ArgumentSchema::new("item_id", ArgumentType::String, true, "Toolbar item id"),
                ArgumentSchema::new(
                    "delta",
                    ArgumentType::String,
                    true,
                    "Places to move (negative: towards the start)",
                ),
            ],
        },
        CommandDescriptor {
            name: "toolbar.reset".to_string(),
            title: "Restore Default Toolbar".to_string(),
            description: "Put every toolbar button back where it was".to_string(),
            arguments: vec![],
        },
        CommandDescriptor {
            name: "navigation.home".to_string(),
            title: "Go to Home Page".to_string(),
            description: "Open your home page in this tab, or the address bar when you have none".to_string(),
            arguments: vec![],
        },
        CommandDescriptor {
            name: "navigation.stop".to_string(),
            title: "Stop Loading".to_string(),
            description: "Stop loading the current page".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "navigation.load_url".to_string(),
            title: "Go to Address".to_string(),
            description: "Load a URL or search query in a tab".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab"),
                ArgumentSchema::new("input", ArgumentType::String, true, "URL or search text"),
            ],
        },
        CommandDescriptor {
            name: "space.switch".to_string(),
            title: "Switch Space".to_string(),
            description: "Switch the active workspace".to_string(),
            arguments: vec![ArgumentSchema::new(
                "space_id",
                ArgumentType::SpaceId,
                true,
                "Destination space",
            )],
        },
        CommandDescriptor {
            name: "space.next".to_string(),
            title: "Next Space".to_string(),
            description: "Switch to the next workspace".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "space.previous".to_string(),
            title: "Previous Space".to_string(),
            description: "Switch to the previous workspace".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "space.clear_tabs".to_string(),
            title: "Clear Unpinned Tabs".to_string(),
            description: "Close all normal tabs in the active or specified space".to_string(),
            arguments: vec![ArgumentSchema::new(
                "space_id",
                ArgumentType::SpaceId,
                false,
                "Target space (defaults to active space)",
            )],
        },
        CommandDescriptor {
            name: "tab.pin".to_string(),
            title: "Pin Tab".to_string(),
            description: "Pin a tab to the current space".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "tab.unpin".to_string(),
            title: "Unpin Tab".to_string(),
            description: "Return a pinned tab to the normal tab list".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "tab.toggle_pin".to_string(),
            title: "Toggle Pin Tab".to_string(),
            description: "Pin or unpin the active or specified tab".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "tab.add_to_essentials".to_string(),
            title: "Add to Essentials".to_string(),
            description: "Promote a tab into the shared essentials grid".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "tab.remove_from_essentials".to_string(),
            title: "Remove from Essentials".to_string(),
            description: "Move an essential tab back to the active space".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "tab.toggle_essential".to_string(),
            title: "Toggle Essential Tab".to_string(),
            description: "Add or remove a tab from shared essentials".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "tab.toggle_mute".to_string(),
            title: "Mute / Unmute Tab".to_string(),
            description: "Toggle audio mute state on a tab".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "tab.duplicate".to_string(),
            title: "Duplicate Tab".to_string(),
            description: "Open a duplicate of the specified tab".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "tab.rename".to_string(),
            title: "Rename Tab".to_string(),
            description: "Assign or clear a custom title on a tab".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab"),
                ArgumentSchema::new(
                    "title",
                    ArgumentType::String,
                    true,
                    "Custom title (empty clears the override)",
                ),
            ],
        },
        CommandDescriptor {
            name: "tab.start_rename".to_string(),
            title: "Start Renaming Tab".to_string(),
            description: "Focus the inline rename field for a tab".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "tab.move".to_string(),
            title: "Move Tab".to_string(),
            description: "Reorder a tab within normal tabs, pinned tabs, a folder, or essentials".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, true, "Tab to move"),
                ArgumentSchema::new(
                    "section",
                    ArgumentType::String,
                    true,
                    "Destination section (normal, pinned, folder, or essential)",
                ),
                ArgumentSchema::new("index", ArgumentType::Integer, false, "Insertion index"),
                ArgumentSchema::new("space_id", ArgumentType::SpaceId, false, "Destination space"),
                ArgumentSchema::new("folder_id", ArgumentType::FolderId, false, "Destination folder"),
            ],
        },
        CommandDescriptor {
            name: "tab.move_to_folder".to_string(),
            title: "Move Tab to Folder".to_string(),
            description: "Move a tab into a folder or out of its current folder".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab"),
                ArgumentSchema::new(
                    "folder_id",
                    ArgumentType::FolderId,
                    false,
                    "Destination folder (omit to remove from folder)",
                ),
            ],
        },
        CommandDescriptor {
            name: "tab.move_to_space".to_string(),
            title: "Move Tab to Space".to_string(),
            description: "Move a tab into another workspace".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab"),
                ArgumentSchema::new("space_id", ArgumentType::SpaceId, true, "Destination space"),
            ],
        },
        CommandDescriptor {
            name: "folder.create".to_string(),
            title: "New Folder".to_string(),
            description: "Create a tab folder in the active or specified space".to_string(),
            arguments: vec![
                ArgumentSchema::new("name", ArgumentType::String, false, "Folder name"),
                ArgumentSchema::new("space_id", ArgumentType::SpaceId, false, "Target space"),
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Optional initial tab"),
            ],
        },
        CommandDescriptor {
            name: "tabs.move_to_folder".to_string(),
            title: "Move Tabs to Folder".to_string(),
            description: "Move multiple tabs into a folder or remove them from folders".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_ids", ArgumentType::String, true, "Comma-separated tab IDs"),
                ArgumentSchema::new("folder_id", ArgumentType::FolderId, false, "Destination folder"),
            ],
        },
        CommandDescriptor {
            name: "folder.group_tabs".to_string(),
            title: "Group Tabs into Folder".to_string(),
            description: "Group tabs into a new or existing tab folder".to_string(),
            arguments: vec![
                ArgumentSchema::new("name", ArgumentType::String, false, "Folder name"),
                ArgumentSchema::new("tab_ids", ArgumentType::String, true, "Comma-separated tab IDs"),
                ArgumentSchema::new("force_new", ArgumentType::Bool, false, "Always create a new folder"),
                ArgumentSchema::new(
                    "parent_folder_id",
                    ArgumentType::FolderId,
                    false,
                    "Parent folder for nesting",
                ),
            ],
        },
        CommandDescriptor {
            name: "folder.rename".to_string(),
            title: "Rename Folder".to_string(),
            description: "Change the name of a tab folder".to_string(),
            arguments: vec![
                ArgumentSchema::new("folder_id", ArgumentType::FolderId, true, "Target folder"),
                ArgumentSchema::new("name", ArgumentType::String, true, "New folder name"),
            ],
        },
        CommandDescriptor {
            name: "folder.start_rename".to_string(),
            title: "Start Renaming Folder".to_string(),
            description: "Focus the inline rename field for a folder".to_string(),
            arguments: vec![ArgumentSchema::new(
                "folder_id",
                ArgumentType::FolderId,
                true,
                "Target folder",
            )],
        },
        CommandDescriptor {
            name: "folder.delete".to_string(),
            title: "Delete Folder".to_string(),
            description: "Delete a folder and close its tabs".to_string(),
            arguments: vec![ArgumentSchema::new(
                "folder_id",
                ArgumentType::FolderId,
                true,
                "Target folder",
            )],
        },
        CommandDescriptor {
            name: "folder.unpack".to_string(),
            title: "Unpack Folder".to_string(),
            description: "Remove a folder while keeping its tabs".to_string(),
            arguments: vec![ArgumentSchema::new(
                "folder_id",
                ArgumentType::FolderId,
                true,
                "Target folder",
            )],
        },
        CommandDescriptor {
            name: "folder.toggle_collapsed".to_string(),
            title: "Toggle Folder Collapsed".to_string(),
            description: "Expand or collapse a tab folder".to_string(),
            arguments: vec![ArgumentSchema::new(
                "folder_id",
                ArgumentType::FolderId,
                true,
                "Target folder",
            )],
        },
        CommandDescriptor {
            name: "notification.dismiss".to_string(),
            title: "Dismiss Sidebar Notification".to_string(),
            description: "Dismiss a notification card from the sidebar".to_string(),
            arguments: vec![ArgumentSchema::new(
                "notification_id",
                ArgumentType::NotificationId,
                true,
                "Notification to dismiss",
            )],
        },
        CommandDescriptor {
            name: "split.add".to_string(),
            title: "Add to Split View".to_string(),
            description: "Show a tab alongside the active tab in a split group".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, true, "Tab to add to the split"),
                ArgumentSchema::new("direction", ArgumentType::SplitDirection, true, "Split orientation"),
            ],
        },
        CommandDescriptor {
            name: "panel.toggle".to_string(),
            title: "Toggle Side Panel".to_string(),
            description: "Open or close a side panel".to_string(),
            arguments: vec![ArgumentSchema::new(
                "panel_id",
                ArgumentType::SidePanelId,
                true,
                "Side panel identifier",
            )],
        },
        CommandDescriptor {
            name: "agent.send".to_string(),
            title: "Send Agent Prompt".to_string(),
            description: "Send a prompt to an AI agent conversation".to_string(),
            arguments: vec![
                ArgumentSchema::new(
                    "conversation_id",
                    ArgumentType::ConversationId,
                    false,
                    "Existing conversation to continue",
                ),
                ArgumentSchema::new(
                    "agent_id",
                    ArgumentType::AgentId,
                    false,
                    "Agent to use for a new conversation",
                ),
                ArgumentSchema::new("prompt", ArgumentType::String, true, "Prompt text"),
            ],
        },
        CommandDescriptor {
            name: "agent.dismiss".to_string(),
            title: "Dismiss Agent Run".to_string(),
            description: "Remove a conversation from the Agents roster".to_string(),
            arguments: vec![ArgumentSchema::new(
                "conversation_id",
                ArgumentType::ConversationId,
                true,
                "Conversation to dismiss",
            )],
        },
        CommandDescriptor {
            name: "agent.capture_region".to_string(),
            title: "Capture Region for Agent".to_string(),
            description: "Drag a screen region on the active tab and attach the screenshot to the Agent composer"
                .to_string(),
            arguments: vec![ArgumentSchema::new(
                "tab_id",
                ArgumentType::TabId,
                false,
                "Optional tab to capture from (defaults to active tab)",
            )],
        },
        CommandDescriptor {
            name: "webchat.toggle".to_string(),
            title: "Toggle Web Chat Panel".to_string(),
            description: "Open or close the web chat side panel".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "webchat.account_select".to_string(),
            title: "Select Web Chat Account".to_string(),
            description: "Switch Web Chat to the selected isolated account".to_string(),
            arguments: vec![ArgumentSchema::new(
                "account_id",
                ArgumentType::String,
                true,
                "Web Chat account ID to activate",
            )],
        },
        CommandDescriptor {
            name: "webchat.account_add".to_string(),
            title: "Add Web Chat Account".to_string(),
            description: "Create a new isolated Web Chat account and switch to it".to_string(),
            arguments: vec![ArgumentSchema::new(
                "name",
                ArgumentType::String,
                false,
                "Optional display name for the new account",
            )],
        },
        CommandDescriptor {
            name: "webchat.account_remove".to_string(),
            title: "Remove Web Chat Account".to_string(),
            description: "Remove a Web Chat account and destroy its container views".to_string(),
            arguments: vec![ArgumentSchema::new(
                "account_id",
                ArgumentType::String,
                true,
                "Web Chat account ID to remove",
            )],
        },
        CommandDescriptor {
            name: "webchat.account_same_as_browser".to_string(),
            title: "Web Chat Same as Regular Browsing".to_string(),
            description: "Toggle whether Web Chat shares regular browsing sessions".to_string(),
            arguments: vec![ArgumentSchema::new(
                "enabled",
                ArgumentType::Bool,
                true,
                "True to share regular browsing sessions, false for isolated account containers",
            )],
        },
        CommandDescriptor {
            name: "webchat.select_site".to_string(),
            title: "Select Web Chat Site".to_string(),
            description: "Switch the active chat site in the web chat panel".to_string(),
            arguments: vec![ArgumentSchema::new(
                "site_id",
                ArgumentType::ChatSiteId,
                true,
                "Chat site to activate",
            )],
        },
        CommandDescriptor {
            name: "webchat.add_site".to_string(),
            title: "Add Web Chat Site".to_string(),
            description: "Add a custom web chat URL to the site strip".to_string(),
            arguments: vec![
                ArgumentSchema::new("url", ArgumentType::String, true, "Site URL"),
                ArgumentSchema::new("name", ArgumentType::String, false, "Optional display name"),
            ],
        },
        CommandDescriptor {
            name: "webchat.remove_site".to_string(),
            title: "Remove Web Chat Site".to_string(),
            description: "Remove a custom chat site from the web chat strip".to_string(),
            arguments: vec![ArgumentSchema::new(
                "site_id",
                ArgumentType::ChatSiteId,
                true,
                "Chat site to remove",
            )],
        },
        CommandDescriptor {
            name: "webchat.reload".to_string(),
            title: "Reload Web Chat Site".to_string(),
            description: "Reload the active web chat site view".to_string(),
            arguments: vec![ArgumentSchema::new(
                "site_id",
                ArgumentType::ChatSiteId,
                false,
                "Optional site to reload (defaults to active)",
            )],
        },
        CommandDescriptor {
            name: "webchat.new_chat".to_string(),
            title: "New Web Chat".to_string(),
            description: "Navigate the active web chat site back to its home URL".to_string(),
            arguments: vec![ArgumentSchema::new(
                "site_id",
                ArgumentType::ChatSiteId,
                false,
                "Optional site to reset (defaults to active)",
            )],
        },
        CommandDescriptor {
            name: "webchat.open_in_tab".to_string(),
            title: "Open Web Chat in Tab".to_string(),
            description: "Open the active web chat site in a regular browser tab".to_string(),
            arguments: vec![ArgumentSchema::new(
                "site_id",
                ArgumentType::ChatSiteId,
                false,
                "Optional site to open (defaults to active)",
            )],
        },
        CommandDescriptor {
            name: "webchat.set_dictating".to_string(),
            title: "Set Web Chat Dictation State".to_string(),
            description: "Toggle the web chat voice dictation listening indicator".to_string(),
            arguments: vec![ArgumentSchema::new(
                "listening",
                ArgumentType::Bool,
                true,
                "Whether dictation is listening",
            )],
        },
        CommandDescriptor {
            name: "webchat.ask".to_string(),
            title: "Ask Web Chat".to_string(),
            description: "Send a prompt to a configured web chat site".to_string(),
            arguments: vec![
                ArgumentSchema::new("site_id", ArgumentType::ChatSiteId, true, "Target chat site"),
                ArgumentSchema::new("prompt", ArgumentType::String, true, "Prompt text"),
            ],
        },
        CommandDescriptor {
            name: "webchat.ask_all".to_string(),
            title: "Ask Every Web Chat Site".to_string(),
            description: "Send a prompt to every configured web chat site at once".to_string(),
            arguments: vec![
                ArgumentSchema::new("prompt_id", ArgumentType::String, false, "Optional prompt template ID"),
                ArgumentSchema::new(
                    "kind",
                    ArgumentType::String,
                    false,
                    "Subject kind (selection, page, image, tabs, ...)",
                ),
            ],
        },
        CommandDescriptor {
            name: "webchat.set_language".to_string(),
            title: "Set Web Chat Language".to_string(),
            description: "Set the preferred language for Web Chat Ask prompts".to_string(),
            arguments: vec![ArgumentSchema::new(
                "code",
                ArgumentType::String,
                true,
                "Language tag (e.g. en, ja, fr)",
            )],
        },
        CommandDescriptor {
            name: "webchat.attach".to_string(),
            title: "Attach Files or Image to Web Chat".to_string(),
            description: "Attach dropped local files or an image to a web chat site's message box".to_string(),
            arguments: vec![
                ArgumentSchema::new(
                    "site_id",
                    ArgumentType::ChatSiteId,
                    false,
                    "Target chat site (default active)",
                ),
                ArgumentSchema::new("path", ArgumentType::String, false, "Local file path to attach"),
                ArgumentSchema::new(
                    "paths",
                    ArgumentType::String,
                    false,
                    "Newline-separated local file paths to attach",
                ),
                ArgumentSchema::new(
                    "image_url",
                    ArgumentType::String,
                    false,
                    "Image URL to fetch with source tab credentials and attach",
                ),
                ArgumentSchema::new("image_path", ArgumentType::String, false, "Local image path to attach"),
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Source tab for image credentials"),
            ],
        },
        CommandDescriptor {
            name: "webchat.drop_data".to_string(),
            title: "Drop Text or Links on Web Chat".to_string(),
            description: "Deliver dropped plain text or link URLs to the active web chat site's page".to_string(),
            arguments: vec![
                ArgumentSchema::new(
                    "site_id",
                    ArgumentType::ChatSiteId,
                    false,
                    "Target chat site (default active)",
                ),
                ArgumentSchema::new("text", ArgumentType::String, false, "Plain text to drop"),
                ArgumentSchema::new("url", ArgumentType::String, false, "Link URL to drop"),
                ArgumentSchema::new("title", ArgumentType::String, false, "Optional link title"),
            ],
        },
        CommandDescriptor {
            name: "theme.set".to_string(),
            title: "Set Theme".to_string(),
            description: "Update the color scheme or theme overrides".to_string(),
            arguments: vec![
                ArgumentSchema::new(
                    "scheme",
                    ArgumentType::ThemeScheme,
                    false,
                    "Color scheme (system, light, or dark)",
                ),
                ArgumentSchema::new(
                    "overrides",
                    ArgumentType::String,
                    false,
                    "Theme palette, role, glass, and agent color overrides",
                ),
            ],
        },
        CommandDescriptor {
            name: "theme.set_websites".to_string(),
            title: "Set Color Scheme of Websites".to_string(),
            description: "Ask websites for their light or dark design, or for the one Zendia has".to_string(),
            arguments: vec![ArgumentSchema::new(
                "scheme",
                ArgumentType::ThemeScheme,
                true,
                "Color scheme (system for Zendia's own, light, or dark)",
            )],
        },
        CommandDescriptor {
            name: "layout.set_toolbar_layout".to_string(),
            title: "Set Toolbar Layout".to_string(),
            description: "Switch between single toolbar, multiple toolbars, and collapsed toolbar".to_string(),
            arguments: vec![ArgumentSchema::new(
                "layout",
                ArgumentType::ToolbarLayout,
                true,
                "Toolbar layout (single, multiple, or collapsed)",
            )],
        },
        CommandDescriptor {
            name: "layout.set_compact_mode".to_string(),
            title: "Set Compact Mode".to_string(),
            description: "Enable or disable compact mode in profile layout settings".to_string(),
            arguments: vec![ArgumentSchema::new(
                "enabled",
                ArgumentType::Bool,
                true,
                "Whether compact mode is enabled",
            )],
        },
        CommandDescriptor {
            name: "sidebar.toggle_expanded".to_string(),
            title: "Toggle Sidebar Expanded".to_string(),
            description: "Toggle the vertical sidebar between expanded and collapsed".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "sidebar.set_expanded".to_string(),
            title: "Set Sidebar Expanded".to_string(),
            description: "Expand or collapse the vertical tab sidebar".to_string(),
            arguments: vec![ArgumentSchema::new(
                "expanded",
                ArgumentType::Bool,
                true,
                "Whether the sidebar should be expanded",
            )],
        },
        CommandDescriptor {
            name: "sidebar.set_side".to_string(),
            title: "Set Sidebar Side".to_string(),
            description: "Place the vertical sidebar on the left or right edge of the window".to_string(),
            arguments: vec![ArgumentSchema::new(
                "side",
                ArgumentType::SidebarSide,
                true,
                "Sidebar edge (left or right)",
            )],
        },
        CommandDescriptor {
            name: "sidebar.set_width".to_string(),
            title: "Set Sidebar Width".to_string(),
            description: "Resize the expanded sidebar width in logical pixels".to_string(),
            arguments: vec![ArgumentSchema::new(
                "width",
                ArgumentType::Float,
                true,
                "Width in logical pixels",
            )],
        },
        CommandDescriptor {
            name: "debug.cycle_input_state".to_string(),
            title: "Cycle Sample Vim State".to_string(),
            description: "Emit sample InputServer mode, pending keys, and which-key events".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "vim.set_enabled".to_string(),
            title: "Set Vim Mode".to_string(),
            description: "Enable or disable Neovim-style keyboard control".to_string(),
            arguments: vec![ArgumentSchema::new(
                "enabled",
                ArgumentType::Bool,
                true,
                "Whether vim mode should be enabled",
            )],
        },
        CommandDescriptor {
            name: "zoom.in".to_string(),
            title: "Zoom In".to_string(),
            description: "Increase page zoom level".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "zoom.out".to_string(),
            title: "Zoom Out".to_string(),
            description: "Decrease page zoom level".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "zoom.reset".to_string(),
            title: "Reset Zoom".to_string(),
            description: "Reset page zoom level to 100%".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "menu.app.toggle".to_string(),
            title: "Toggle Application Menu".to_string(),
            description: "Open or close the main application menu".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "app.about".to_string(),
            title: "About Zendia".to_string(),
            description: "Show version and license information for Zendia".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "app.check_updates".to_string(),
            title: "Check for Updates".to_string(),
            description: "Check whether a newer version of Zendia is available".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "app.set_update_status".to_string(),
            title: "Set Update Status".to_string(),
            description: "Update the About dialog's update status state".to_string(),
            arguments: vec![ArgumentSchema::new(
                "status",
                ArgumentType::String,
                true,
                "Update status preset name",
            )],
        },
        CommandDescriptor {
            name: "app.quit".to_string(),
            title: "Quit".to_string(),
            description: "Close all windows and exit Zendia".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "window.reopen_closed".to_string(),
            title: "Reopen Closed Window".to_string(),
            description: "Reopen a recently closed browser window".to_string(),
            arguments: vec![ArgumentSchema::new(
                "index",
                ArgumentType::Integer,
                false,
                "Index in recently closed windows (0 = most recent)",
            )],
        },
        CommandDescriptor {
            name: "window.reopen_all_closed".to_string(),
            title: "Reopen All Closed Windows".to_string(),
            description: "Reopen every recently closed browser window".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "page.open_link_in_new_window".to_string(),
            title: "Open Link in New Window".to_string(),
            description: "Open a URL in a new browser window".to_string(),
            arguments: vec![ArgumentSchema::new("url", ArgumentType::String, true, "URL to open")],
        },
        CommandDescriptor {
            name: "page.open_link_in_private_window".to_string(),
            title: "Open Link in New Private Window".to_string(),
            description: "Open a URL in a new private browsing window".to_string(),
            arguments: vec![ArgumentSchema::new("url", ArgumentType::String, true, "URL to open")],
        },
        CommandDescriptor {
            name: "page.inspect_element".to_string(),
            title: "Inspect Element".to_string(),
            description: "Open developer tools on the right-clicked page element".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "page.copy_image".to_string(),
            title: "Copy Image".to_string(),
            description: "Copy the right-clicked image to the clipboard".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "page.cut".to_string(),
            title: "Cut".to_string(),
            description: "Cut the selected editable text".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "page.copy".to_string(),
            title: "Copy".to_string(),
            description: "Copy the selected text to the clipboard".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "page.paste".to_string(),
            title: "Paste".to_string(),
            description: "Paste clipboard contents into the focused field".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab"),
                ArgumentSchema::new("match_style", ArgumentType::Bool, false, "Paste as plain text"),
            ],
        },
        CommandDescriptor {
            name: "page.select_all".to_string(),
            title: "Select All".to_string(),
            description: "Select all text in the active field or page".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "page.copy_link".to_string(),
            title: "Copy Link".to_string(),
            description: "Copy a link or resource address to the clipboard".to_string(),
            arguments: vec![ArgumentSchema::new(
                "url",
                ArgumentType::String,
                true,
                "Address to copy",
            )],
        },
        CommandDescriptor {
            name: "page.open_link_in_new_tab".to_string(),
            title: "Open Link in New Tab".to_string(),
            description: "Open a URL in a new tab".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Source tab"),
                ArgumentSchema::new("url", ArgumentType::String, true, "URL to open"),
                ArgumentSchema::new("activate", ArgumentType::Bool, false, "Focus the new tab"),
            ],
        },
        CommandDescriptor {
            name: "page.view_source".to_string(),
            title: "View Page Source".to_string(),
            description: "Open the HTML source of the current page".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "media.toggle_play".to_string(),
            title: "Play / Pause Media".to_string(),
            description: "Toggle playback on the context-menu media element".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "media.toggle_mute".to_string(),
            title: "Mute / Unmute Media".to_string(),
            description: "Toggle mute on the context-menu media element".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "media.toggle_controls".to_string(),
            title: "Show / Hide Media Controls".to_string(),
            description: "Toggle built-in controls on the context-menu media element".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "media.toggle_loop".to_string(),
            title: "Loop Media".to_string(),
            description: "Toggle looping on the context-menu media element".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "media.toggle_pip".to_string(),
            title: "Toggle Picture in Picture".to_string(),
            description: "Enter or exit picture-in-picture for the context-menu video".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "media.toggle_fullscreen".to_string(),
            title: "Toggle Media Full Screen".to_string(),
            description: "Enter or exit fullscreen for the context-menu video".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "split.tabs".to_string(),
            title: "Split Tabs".to_string(),
            description: "Show tabs side by side in one split view".to_string(),
            arguments: vec![
                ArgumentSchema::new(
                    "tab_ids",
                    ArgumentType::String,
                    true,
                    "Comma-separated tab ids (2 to 4)",
                ),
                ArgumentSchema::new(
                    "direction",
                    ArgumentType::SplitDirection,
                    false,
                    "horizontal, vertical or grid",
                ),
            ],
        },
        CommandDescriptor {
            name: "split.new_empty".to_string(),
            title: "New Split View".to_string(),
            description: "Open a new tab beside the current one".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "split.open_url".to_string(),
            title: "Open Link in Split View".to_string(),
            description: "Open a URL in a new tab split with the current tab".to_string(),
            arguments: vec![
                ArgumentSchema::new("url", ArgumentType::String, true, "URL to open"),
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Tab to split with"),
                ArgumentSchema::new(
                    "zone",
                    ArgumentType::String,
                    false,
                    "Split edge (left, right, top, or bottom; defaults to right)",
                ),
            ],
        },
        CommandDescriptor {
            name: "tab.new_at".to_string(),
            title: "New Tab at Position".to_string(),
            description: "Open a new tab at a specific sidebar section and index".to_string(),
            arguments: vec![
                ArgumentSchema::new("url", ArgumentType::String, false, "URL to load"),
                ArgumentSchema::new(
                    "section",
                    ArgumentType::String,
                    false,
                    "Destination section (normal, pinned, folder, or essential)",
                ),
                ArgumentSchema::new("index", ArgumentType::Integer, false, "Insertion index"),
                ArgumentSchema::new("space_id", ArgumentType::SpaceId, false, "Destination space"),
                ArgumentSchema::new("folder_id", ArgumentType::FolderId, false, "Destination folder"),
                ArgumentSchema::new("activate", ArgumentType::Bool, false, "Activate the new tab"),
            ],
        },
        CommandDescriptor {
            name: "space.open_url".to_string(),
            title: "Open URL in Space".to_string(),
            description: "Open a URL in a new tab inside the target space".to_string(),
            arguments: vec![
                ArgumentSchema::new("space_id", ArgumentType::SpaceId, true, "Destination space"),
                ArgumentSchema::new("url", ArgumentType::String, true, "URL to open"),
                ArgumentSchema::new("activate", ArgumentType::Bool, false, "Switch to the space and tab"),
            ],
        },
        CommandDescriptor {
            name: "dnd.drop".to_string(),
            title: "Perform Drag-and-Drop".to_string(),
            description: "Drop a link, text, file, or tab onto a browser drop target".to_string(),
            arguments: vec![
                ArgumentSchema::new(
                    "target",
                    ArgumentType::String,
                    true,
                    "Drop target (tab_list, tab, space, folder, essentials, split_edge, address_bar, downloads, webchat)",
                ),
                ArgumentSchema::new(
                    "kind",
                    ArgumentType::String,
                    true,
                    "Payload kind (link, text, file, tabs)",
                ),
                ArgumentSchema::new("url", ArgumentType::String, false, "URL for link drops"),
                ArgumentSchema::new("text", ArgumentType::String, false, "Text for text drops"),
                ArgumentSchema::new("path", ArgumentType::String, false, "File path for file drops"),
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab id"),
                ArgumentSchema::new("space_id", ArgumentType::SpaceId, false, "Target space id"),
                ArgumentSchema::new("folder_id", ArgumentType::FolderId, false, "Target folder id"),
                ArgumentSchema::new(
                    "zone",
                    ArgumentType::String,
                    false,
                    "Split edge (left, right, top, bottom)",
                ),
                ArgumentSchema::new("in_background", ArgumentType::Bool, false, "Open without activating"),
            ],
        },
        CommandDescriptor {
            name: "dnd.ask".to_string(),
            title: "Ask About a Drop".to_string(),
            description: "Give the agent or web chat a link, text, image, tab or video frame, and optionally send a prompt about it".to_string(),
            arguments: vec![
                ArgumentSchema::new("target", ArgumentType::String, true, "agent or webchat"),
                ArgumentSchema::new(
                    "kind",
                    ArgumentType::String,
                    true,
                    "Payload kind (link, text, file, image, tabs, video)",
                ),
                ArgumentSchema::new("prompt_id", ArgumentType::String, false, "Web chat prompt to send at once"),
                ArgumentSchema::new("site_id", ArgumentType::String, false, "Web chat site (the active one if omitted)"),
                ArgumentSchema::new("all", ArgumentType::Bool, false, "Every web chat site"),
                ArgumentSchema::new("url", ArgumentType::String, false, "URL for link, image or video drops"),
                ArgumentSchema::new("text", ArgumentType::String, false, "Text for text drops"),
                ArgumentSchema::new("path", ArgumentType::String, false, "File path for file drops"),
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Source tab (image, video)"),
                ArgumentSchema::new("tab_ids", ArgumentType::String, false, "Comma-separated tab ids for tab drops"),
                ArgumentSchema::new("time_ms", ArgumentType::Integer, false, "Video time in milliseconds"),
            ],
        },
        CommandDescriptor {
            name: "split.drop".to_string(),
            title: "Drop Tab Into Split View".to_string(),
            description: "Split a dragged tab onto one side of a pane".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, true, "Dragged tab"),
                ArgumentSchema::new(
                    "target_tab_id",
                    ArgumentType::TabId,
                    true,
                    "Tab of the pane it lands on",
                ),
                ArgumentSchema::new("zone", ArgumentType::String, true, "left, right, top or bottom"),
            ],
        },
        CommandDescriptor {
            name: "split.remove_tab".to_string(),
            title: "Remove Tab From Split View".to_string(),
            description: "Take a tab out of its split view".to_string(),
            arguments: vec![ArgumentSchema::new(
                "tab_id",
                ArgumentType::TabId,
                true,
                "Tab to take out",
            )],
        },
        CommandDescriptor {
            name: "split.unsplit".to_string(),
            title: "Unsplit Tabs".to_string(),
            description: "Close the split view and keep its tabs".to_string(),
            arguments: vec![ArgumentSchema::new(
                "group_id",
                ArgumentType::Integer,
                false,
                "Split group",
            )],
        },
        CommandDescriptor {
            name: "split.set_layout".to_string(),
            title: "Change Split View Layout".to_string(),
            description: "Arrange the split view side by side, stacked or as a grid".to_string(),
            arguments: vec![
                ArgumentSchema::new(
                    "direction",
                    ArgumentType::SplitDirection,
                    true,
                    "horizontal, vertical or grid",
                ),
                ArgumentSchema::new("group_id", ArgumentType::Integer, false, "Split group"),
            ],
        },
        CommandDescriptor {
            name: "split.resize".to_string(),
            title: "Resize Split View".to_string(),
            description: "Set the share of each pane".to_string(),
            arguments: vec![
                ArgumentSchema::new("group_id", ArgumentType::Integer, true, "Split group"),
                ArgumentSchema::new("ratios", ArgumentType::String, true, "Comma-separated fractions"),
            ],
        },
        CommandDescriptor {
            name: "glance.open".to_string(),
            title: "Open Link in Glance".to_string(),
            description: "Preview a page in a card over the current page".to_string(),
            arguments: vec![
                ArgumentSchema::new("url", ArgumentType::String, true, "URL to preview"),
                ArgumentSchema::new(
                    "parent_tab_id",
                    ArgumentType::TabId,
                    false,
                    "Tab the preview belongs to",
                ),
                ArgumentSchema::new(
                    "x",
                    ArgumentType::Float,
                    false,
                    "Animation origin, fraction of the page width",
                ),
                ArgumentSchema::new(
                    "y",
                    ArgumentType::Float,
                    false,
                    "Animation origin, fraction of the page height",
                ),
                ArgumentSchema::new(
                    "width",
                    ArgumentType::Float,
                    false,
                    "Width of the link it grows out of, fraction of the page width",
                ),
                ArgumentSchema::new(
                    "height",
                    ArgumentType::Float,
                    false,
                    "Height of the link it grows out of, fraction of the page height",
                ),
            ],
        },
        CommandDescriptor {
            name: "glance.close".to_string(),
            title: "Close Glance".to_string(),
            description: "Close the page preview".to_string(),
            arguments: vec![ArgumentSchema::new(
                "has_focused",
                ArgumentType::Bool,
                false,
                "A field of the page had the focus: ask for confirmation first",
            )],
        },
        CommandDescriptor {
            name: "glance.cancel_confirm".to_string(),
            title: "Cancel Glance Close Confirmation".to_string(),
            description: "Stop asking to confirm closing the page preview".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "glance.expand".to_string(),
            title: "Expand Glance".to_string(),
            description: "Open the previewed page as a tab".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "glance.split".to_string(),
            title: "Split Glance".to_string(),
            description: "Show the previewed page beside the current one".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "toast.show".to_string(),
            title: "Show Toast".to_string(),
            description: "Show a short message over the page".to_string(),
            arguments: vec![
                ArgumentSchema::new("message", ArgumentType::String, true, "Text to show"),
                ArgumentSchema::new("timeout_ms", ArgumentType::Integer, false, "How long it stays up"),
                ArgumentSchema::new(
                    "action_label",
                    ArgumentType::String,
                    false,
                    "Label of the toast's button",
                ),
                ArgumentSchema::new("action_command", ArgumentType::String, false, "Command the button runs"),
            ],
        },
        CommandDescriptor {
            name: "toast.dismiss".to_string(),
            title: "Dismiss Toast".to_string(),
            description: "Hide a toast".to_string(),
            arguments: vec![ArgumentSchema::new("toast_id", ArgumentType::Integer, true, "Toast")],
        },
        media_session_descriptor(
            "media.session.toggle_play",
            "Play / Pause",
            "Play or pause background media",
        ),
        media_session_descriptor(
            "media.session.toggle_mute",
            "Mute / Unmute",
            "Mute or unmute background media",
        ),
        media_session_descriptor("media.session.previous", "Previous Track", "Skip to the previous track"),
        media_session_descriptor("media.session.next", "Next Track", "Skip to the next track"),
        media_session_descriptor(
            "media.session.pip",
            "Picture in Picture",
            "Show the media in picture-in-picture",
        ),
        CommandDescriptor {
            name: "pip.toggle".to_string(),
            title: "Toggle Picture-in-Picture".to_string(),
            description: "Open or close Picture-in-Picture for the active tab's video".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::Integer, false, "Target tab"),
                ArgumentSchema::new("video_ref", ArgumentType::Integer, false, "Target video reference"),
            ],
        },
        CommandDescriptor {
            name: "pip.back_to_tab".to_string(),
            title: "Back to Tab (Picture-in-Picture)".to_string(),
            description: "Return the Picture-in-Picture video to its tab".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "pip.close".to_string(),
            title: "Close Picture-in-Picture".to_string(),
            description: "Close the active Picture-in-Picture window".to_string(),
            arguments: vec![ArgumentSchema::new(
                "keep_playing",
                ArgumentType::Bool,
                false,
                "Keep playing the video after closing Picture-in-Picture",
            )],
        },
        CommandDescriptor {
            name: "pip.play_pause".to_string(),
            title: "Play / Pause Picture-in-Picture".to_string(),
            description: "Toggle playback in the Picture-in-Picture window".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "pip.seek_back".to_string(),
            title: "Picture-in-Picture Seek Back".to_string(),
            description: "Seek backward 5 seconds in Picture-in-Picture".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "pip.seek_forward".to_string(),
            title: "Picture-in-Picture Seek Forward".to_string(),
            description: "Seek forward 5 seconds in Picture-in-Picture".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "pip.seek".to_string(),
            title: "Picture-in-Picture Seek".to_string(),
            description: "Seek to a timestamp in Picture-in-Picture".to_string(),
            arguments: vec![ArgumentSchema::new(
                "position",
                ArgumentType::String,
                true,
                "Target position in seconds",
            )],
        },
        CommandDescriptor {
            name: "pip.toggle_mute".to_string(),
            title: "Picture-in-Picture Mute / Unmute".to_string(),
            description: "Mute or unmute the Picture-in-Picture video".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "pip.set_volume".to_string(),
            title: "Picture-in-Picture Volume".to_string(),
            description: "Set volume (0.0 to 1.0) in Picture-in-Picture".to_string(),
            arguments: vec![ArgumentSchema::new(
                "volume",
                ArgumentType::String,
                true,
                "Volume level between 0.0 and 1.0",
            )],
        },
        CommandDescriptor {
            name: "pip.set_playback_rate".to_string(),
            title: "Picture-in-Picture Playback Speed".to_string(),
            description: "Set playback rate in Picture-in-Picture".to_string(),
            arguments: vec![ArgumentSchema::new(
                "rate",
                ArgumentType::String,
                true,
                "Playback rate multiplier (e.g. 1.0, 1.5, 2.0)",
            )],
        },
        CommandDescriptor {
            name: "pip.toggle_subtitles".to_string(),
            title: "Picture-in-Picture Subtitles".to_string(),
            description: "Toggle subtitles in Picture-in-Picture".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "pip.set_subtitle_size".to_string(),
            title: "Picture-in-Picture Subtitle Size".to_string(),
            description: "Set subtitle font size (small, medium, large) in Picture-in-Picture".to_string(),
            arguments: vec![ArgumentSchema::new(
                "size",
                ArgumentType::String,
                true,
                "Font size: small, medium, or large",
            )],
        },
        CommandDescriptor {
            name: "pip.toggle_fullscreen".to_string(),
            title: "Picture-in-Picture Fullscreen".to_string(),
            description: "Toggle fullscreen on the Picture-in-Picture window".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "fullscreen.exit".to_string(),
            title: "Exit Full Screen".to_string(),
            description: "Exit page fullscreen, pointer lock, or browser fullscreen".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "fullscreen.exit_dom".to_string(),
            title: "Exit Page Full Screen".to_string(),
            description: "Exit DOM/page fullscreen and restore browser fullscreen if active".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "pointer_lock.exit".to_string(),
            title: "Release Pointer Lock".to_string(),
            description: "Release pointer lock held by the current page".to_string(),
            arguments: Vec::new(),
        },
        media_session_descriptor(
            "media.session.focus",
            "Go to Media Tab",
            "Switch to the tab playing the media",
        ),
        media_session_descriptor(
            "media.session.dismiss",
            "Hide Media Controls",
            "Hide the controls for this media",
        ),
        CommandDescriptor {
            name: "media.session.seek".to_string(),
            title: "Seek Media".to_string(),
            description: "Move background media to a position".to_string(),
            arguments: vec![
                ArgumentSchema::new("session_id", ArgumentType::Integer, true, "Media session"),
                ArgumentSchema::new("position", ArgumentType::Float, true, "Position in seconds"),
            ],
        },
        CommandDescriptor {
            name: "layout.set_compact_hide".to_string(),
            title: "Set What Compact Mode Hides".to_string(),
            description: "Hide the sidebar, the toolbar or both in compact mode".to_string(),
            arguments: vec![ArgumentSchema::new(
                "hide",
                ArgumentType::String,
                true,
                "both, sidebar or toolbar",
            )],
        },
        CommandDescriptor {
            name: "layout.compact_reveal_sidebar".to_string(),
            title: "Show Sidebar in Compact Mode".to_string(),
            description: "Slide the hidden sidebar out, or back".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "layout.set_tab_switch_motion".to_string(),
            title: "Animate Tab Switches".to_string(),
            description: "Slide the page in when switching tabs".to_string(),
            arguments: vec![ArgumentSchema::new(
                "enabled",
                ArgumentType::Bool,
                true,
                "Whether to animate",
            )],
        },
        CommandDescriptor {
            name: "debug.sample_download".to_string(),
            title: "Start Sample Download (Debug)".to_string(),
            description: "Start a sample download to show the download animation".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "debug.sample_media".to_string(),
            title: "Play Sample Media (Debug)".to_string(),
            description: "Play sample media in a background tab to show the media controls".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "statusline.set_show".to_string(),
            title: "Set Statusline Visibility".to_string(),
            description:
                "Choose whether the vim mode indicator stays full size, shrinks to a badge, or hides when quiet"
                    .to_string(),
            arguments: vec![ArgumentSchema::new(
                "show",
                ArgumentType::String,
                true,
                "always, shrink, or never",
            )],
        },
        CommandDescriptor {
            name: "statusline.set_mascot".to_string(),
            title: "Choose Mascot".to_string(),
            description: "Choose the character that shows the vim mode in the corner".to_string(),
            arguments: vec![ArgumentSchema::new(
                "mascot",
                ArgumentType::String,
                true,
                "pip, duo, or drop",
            )],
        },
        CommandDescriptor {
            name: "vim.set_window_colour".to_string(),
            title: "Set Window Colour in Vim Mode".to_string(),
            description: "Have the window's colour follow the vim mode, or keep the space's".to_string(),
            arguments: vec![ArgumentSchema::new(
                "colour",
                ArgumentType::String,
                true,
                "mode or space",
            )],
        },
        CommandDescriptor {
            name: "statusline.announce".to_string(),
            title: "Show Statusline Announcement".to_string(),
            description: "Display a short transient message beside the vim mode indicator".to_string(),
            arguments: vec![
                ArgumentSchema::new("message", ArgumentType::String, true, "Message to announce"),
                ArgumentSchema::new(
                    "timeout_ms",
                    ArgumentType::Integer,
                    false,
                    "Auto-clear delay in milliseconds",
                ),
            ],
        },
        CommandDescriptor {
            name: "library.toggle".to_string(),
            title: "Toggle Library".to_string(),
            description: "Open or close the library".to_string(),
            arguments: vec![ArgumentSchema::new(
                "section",
                ArgumentType::String,
                false,
                "Section to open (history, downloads, media, spaces, space-routing)",
            )],
        },
        CommandDescriptor {
            name: "library.open".to_string(),
            title: "Open Library Section".to_string(),
            description: "Open the library on a section".to_string(),
            arguments: vec![ArgumentSchema::new(
                "section",
                ArgumentType::String,
                false,
                "Section to open (history, downloads, media, spaces, space-routing)",
            )],
        },
        CommandDescriptor {
            name: "library.close".to_string(),
            title: "Close Library".to_string(),
            description: "Close the library".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "library.focus".to_string(),
            title: "Set Library Keyboard Focus".to_string(),
            description: "Enter or leave LIBRARY input mode as library keyboard focus changes".to_string(),
            arguments: vec![ArgumentSchema::new(
                "focused",
                ArgumentType::Bool,
                false,
                "Whether the library holds keyboard focus",
            )],
        },
        CommandDescriptor {
            name: "history.open".to_string(),
            title: "Open History Entry".to_string(),
            description: "Open a history visit in the current tab or a new tab".to_string(),
            arguments: vec![
                ArgumentSchema::new("entry_id", ArgumentType::Integer, false, "History entry id"),
                ArgumentSchema::new("url", ArgumentType::String, false, "Direct URL to open"),
                ArgumentSchema::new("new_tab", ArgumentType::Bool, false, "Open in a new tab"),
                ArgumentSchema::new(
                    "in_background",
                    ArgumentType::Bool,
                    false,
                    "Keep the new tab in the background and leave the library open",
                ),
            ],
        },
        CommandDescriptor {
            name: "history.delete".to_string(),
            title: "Forget History Entry".to_string(),
            description: "Remove a single visit from browsing history".to_string(),
            arguments: vec![ArgumentSchema::new(
                "entry_id",
                ArgumentType::Integer,
                true,
                "History entry id",
            )],
        },
        CommandDescriptor {
            name: "history.forget_site".to_string(),
            title: "Forget About This Site".to_string(),
            description: "Remove history entries and site data for a host".to_string(),
            arguments: vec![ArgumentSchema::new(
                "host",
                ArgumentType::String,
                true,
                "Hostname to forget",
            )],
        },
        CommandDescriptor {
            name: "history.forget_site.ask".to_string(),
            title: "Forget About This Site\u{2026}".to_string(),
            description: "Ask before removing history entries and site data for a host".to_string(),
            arguments: vec![ArgumentSchema::new(
                "host",
                ArgumentType::String,
                true,
                "Hostname to forget",
            )],
        },
        CommandDescriptor {
            name: "history.clear.ask".to_string(),
            title: "Clear History\u{2026}".to_string(),
            description: "Ask before clearing browsing history for a time range or everything".to_string(),
            arguments: vec![ArgumentSchema::new(
                "range",
                ArgumentType::String,
                false,
                "Time range (last_hour, last_12_hours, today, last_week, last_month, all)",
            )],
        },
        CommandDescriptor {
            name: "history.clear".to_string(),
            title: "Clear History".to_string(),
            description: "Clear browsing history for a time range or everything".to_string(),
            arguments: vec![ArgumentSchema::new(
                "range",
                ArgumentType::String,
                false,
                "Time range (last_hour, last_12_hours, today, last_week, last_month, all)",
            )],
        },
        CommandDescriptor {
            name: "history.clear_between".to_string(),
            title: "Clear History Between".to_string(),
            description: "Clear the visits between two times".to_string(),
            arguments: vec![
                ArgumentSchema::new(
                    "since_unix",
                    ArgumentType::Integer,
                    true,
                    "First second to clear, since the epoch",
                ),
                ArgumentSchema::new(
                    "until_unix",
                    ArgumentType::Integer,
                    true,
                    "Last second to clear, since the epoch",
                ),
            ],
        },
        CommandDescriptor {
            name: "history.clear_day".to_string(),
            title: "Clear History Day".to_string(),
            description: "Clear browsing history entries for a single day".to_string(),
            arguments: vec![ArgumentSchema::new(
                "day_index",
                ArgumentType::Integer,
                true,
                "Local calendar day, in days since 1970-01-01",
            )],
        },
        CommandDescriptor {
            name: "history.copy_url".to_string(),
            title: "Copy History URL".to_string(),
            description: "Copy a history entry's URL to the clipboard".to_string(),
            arguments: vec![ArgumentSchema::new(
                "entry_id",
                ArgumentType::Integer,
                true,
                "History entry id",
            )],
        },
        CommandDescriptor {
            name: "download.open".to_string(),
            title: "Open Download".to_string(),
            description: "Open a completed download or toggle open-when-done for an active one".to_string(),
            arguments: vec![ArgumentSchema::new(
                "download_id",
                ArgumentType::Integer,
                true,
                "Target download id",
            )],
        },
        CommandDescriptor {
            name: "download.show_in_folder".to_string(),
            title: "Show Download in Folder".to_string(),
            description: "Reveal a completed download in its containing folder".to_string(),
            arguments: vec![ArgumentSchema::new(
                "download_id",
                ArgumentType::Integer,
                true,
                "Target download id",
            )],
        },
        CommandDescriptor {
            name: "download.pause".to_string(),
            title: "Pause Download".to_string(),
            description: "Pause an in-progress download".to_string(),
            arguments: vec![ArgumentSchema::new(
                "download_id",
                ArgumentType::Integer,
                true,
                "Target download id",
            )],
        },
        CommandDescriptor {
            name: "download.resume".to_string(),
            title: "Resume Download".to_string(),
            description: "Resume a paused download".to_string(),
            arguments: vec![ArgumentSchema::new(
                "download_id",
                ArgumentType::Integer,
                true,
                "Target download id",
            )],
        },
        CommandDescriptor {
            name: "download.retry".to_string(),
            title: "Retry Download".to_string(),
            description: "Restart a failed or cancelled download".to_string(),
            arguments: vec![ArgumentSchema::new(
                "download_id",
                ArgumentType::Integer,
                true,
                "Target download id",
            )],
        },
        CommandDescriptor {
            name: "download.cancel".to_string(),
            title: "Cancel Download".to_string(),
            description: "Cancel an active or paused download".to_string(),
            arguments: vec![ArgumentSchema::new(
                "download_id",
                ArgumentType::Integer,
                true,
                "Target download id",
            )],
        },
        CommandDescriptor {
            name: "download.remove".to_string(),
            title: "Remove Download".to_string(),
            description: "Remove a download entry from the library list".to_string(),
            arguments: vec![ArgumentSchema::new(
                "download_id",
                ArgumentType::Integer,
                true,
                "Target download id",
            )],
        },
        CommandDescriptor {
            name: "download.clear_finished".to_string(),
            title: "Clear Finished Downloads".to_string(),
            description: "Remove all completed, failed, and cancelled downloads from the library".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "download.copy_link".to_string(),
            title: "Copy Download Link".to_string(),
            description: "Copy a download's source URL to the clipboard".to_string(),
            arguments: vec![ArgumentSchema::new(
                "download_id",
                ArgumentType::Integer,
                true,
                "Target download id",
            )],
        },
        CommandDescriptor {
            name: "download.toggle_open_when_done".to_string(),
            title: "Toggle Open Download When Done".to_string(),
            description: "Toggle opening an in-progress download automatically when it finishes".to_string(),
            arguments: vec![ArgumentSchema::new(
                "download_id",
                ArgumentType::Integer,
                true,
                "Target download id",
            )],
        },
        CommandDescriptor {
            name: "download.stop_keep".to_string(),
            title: "Stop and Keep Download".to_string(),
            description: "Stop an endless or unknown-size stream and keep all bytes received so far".to_string(),
            arguments: vec![ArgumentSchema::new(
                "download_id",
                ArgumentType::Integer,
                true,
                "Target download id",
            )],
        },
        CommandDescriptor {
            name: "download.verify".to_string(),
            title: "Verify Download Checksum".to_string(),
            description: "Compute and verify MD5, SHA-1, SHA-256, SHA-512, or CRC32 digest on a download".to_string(),
            arguments: vec![
                ArgumentSchema::new("download_id", ArgumentType::Integer, true, "Target download id"),
                ArgumentSchema::new(
                    "algorithm",
                    ArgumentType::String,
                    false,
                    "Digest algorithm (md5, sha1, sha256, sha512, crc32; defaults to sha256)",
                ),
                ArgumentSchema::new(
                    "expected",
                    ArgumentType::String,
                    false,
                    "Optional expected hex digest to verify against",
                ),
            ],
        },
        CommandDescriptor {
            name: "download.set_connections".to_string(),
            title: "Set Download Connections".to_string(),
            description: "Set the maximum concurrent segment connections (1..=128) for a download".to_string(),
            arguments: vec![
                ArgumentSchema::new("download_id", ArgumentType::Integer, true, "Target download id"),
                ArgumentSchema::new(
                    "connections",
                    ArgumentType::Integer,
                    true,
                    "Target connection count (1..=128)",
                ),
            ],
        },
        CommandDescriptor {
            name: "download.set_speed_limit".to_string(),
            title: "Set Download Speed Limit".to_string(),
            description: "Set or clear (0/omitted) the per-download speed limit in bytes/sec".to_string(),
            arguments: vec![
                ArgumentSchema::new("download_id", ArgumentType::Integer, true, "Target download id"),
                ArgumentSchema::new(
                    "bytes_per_sec",
                    ArgumentType::Integer,
                    false,
                    "Speed cap in bytes/sec (omit or pass 0 for unlimited)",
                ),
            ],
        },
        CommandDescriptor {
            name: "download.set_global_speed_limit".to_string(),
            title: "Set Global Download Speed Limit".to_string(),
            description: "Set or clear (0/omitted) the global speed limit across all downloads in bytes/sec"
                .to_string(),
            arguments: vec![ArgumentSchema::new(
                "bytes_per_sec",
                ArgumentType::Integer,
                false,
                "Global speed cap in bytes/sec (omit or pass 0 for unlimited)",
            )],
        },
        CommandDescriptor {
            name: "download.start_over".to_string(),
            title: "Start Download Over".to_string(),
            description: "Discard partial resume state and restart the download from byte 0".to_string(),
            arguments: vec![ArgumentSchema::new(
                "download_id",
                ArgumentType::Integer,
                true,
                "Target download id",
            )],
        },
        CommandDescriptor {
            name: "download.open_details".to_string(),
            title: "Open Download Details".to_string(),
            description: "Open the live segment, speed, validator, and log details popover for a download".to_string(),
            arguments: vec![ArgumentSchema::new(
                "download_id",
                ArgumentType::Integer,
                true,
                "Target download id",
            )],
        },
        CommandDescriptor {
            name: "download.close_details".to_string(),
            title: "Close Download Details".to_string(),
            description: "Close the open Download Details popover".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "download.add_dialog.open".to_string(),
            title: "Add Download".to_string(),
            description: "Open the add download dialog, optionally with an address, pattern or list".to_string(),
            arguments: vec![
                ArgumentSchema::new(
                    "input",
                    ArgumentType::String,
                    false,
                    "Address, batch pattern or text with links",
                ),
                ArgumentSchema::new("mode", ArgumentType::String, false, "single, batch or list"),
            ],
        },
        CommandDescriptor {
            name: "download.add_dialog.probe".to_string(),
            title: "Check Address".to_string(),
            description: "Ask the server about the address in the add dialog, or expand its pattern or list"
                .to_string(),
            arguments: vec![ArgumentSchema::new(
                "input",
                ArgumentType::String,
                true,
                "Address, pattern or text",
            )],
        },
        CommandDescriptor {
            name: "download.add_dialog.confirm".to_string(),
            title: "Confirm Add Download".to_string(),
            description: "Add the download (or every download) shown in the add dialog".to_string(),
            arguments: vec![
                ArgumentSchema::new("filename", ArgumentType::String, false, "File name"),
                ArgumentSchema::new("folder", ArgumentType::String, false, "Folder"),
                ArgumentSchema::new("category", ArgumentType::String, false, "Category id"),
                ArgumentSchema::new("description", ArgumentType::String, false, "Description"),
                ArgumentSchema::new("start", ArgumentType::String, false, "now, later, or queue:<id>"),
            ],
        },
        CommandDescriptor {
            name: "download.add_dialog.duplicate".to_string(),
            title: "Answer Duplicate".to_string(),
            description: "Answer the add dialog's duplicate question: number, resume, open or cancel".to_string(),
            arguments: vec![ArgumentSchema::new(
                "choice",
                ArgumentType::String,
                true,
                "number, resume, open or cancel",
            )],
        },
        CommandDescriptor {
            name: "download.add_dialog.close".to_string(),
            title: "Close Add Download".to_string(),
            description: "Close the add download dialog".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "download.add_batch".to_string(),
            title: "Add Batch".to_string(),
            description: "Add every address a pattern such as https://x/img[001-120].jpg makes".to_string(),
            arguments: vec![
                ArgumentSchema::new("pattern", ArgumentType::String, true, "Batch pattern"),
                ArgumentSchema::new("folder", ArgumentType::String, false, "Folder"),
                ArgumentSchema::new("start", ArgumentType::String, false, "now, later, or queue:<id>"),
            ],
        },
        CommandDescriptor {
            name: "download.add_list".to_string(),
            title: "Add Links".to_string(),
            description: "Add every address found in a piece of text".to_string(),
            arguments: vec![
                ArgumentSchema::new("text", ArgumentType::String, true, "Text with links"),
                ArgumentSchema::new("folder", ArgumentType::String, false, "Folder"),
                ArgumentSchema::new("start", ArgumentType::String, false, "now, later, or queue:<id>"),
            ],
        },
        CommandDescriptor {
            name: "download.import_list".to_string(),
            title: "Import Links".to_string(),
            description: "Import addresses from a text file or another download manager's export (.ef2)".to_string(),
            arguments: vec![ArgumentSchema::new("path", ArgumentType::String, true, "File path")],
        },
        CommandDescriptor {
            name: "download.export_list".to_string(),
            title: "Export Links".to_string(),
            description: "Export every address in the list to a text file".to_string(),
            arguments: vec![ArgumentSchema::new("path", ArgumentType::String, true, "File path")],
        },
        CommandDescriptor {
            name: "download.properties.open".to_string(),
            title: "Download Properties…".to_string(),
            description: "Open the properties sheet of a download".to_string(),
            arguments: vec![ArgumentSchema::new(
                "download_id",
                ArgumentType::Integer,
                true,
                "Download id",
            )],
        },
        CommandDescriptor {
            name: "download.properties.save".to_string(),
            title: "Download Properties".to_string(),
            description: "Rename, move, describe, categorise a download or set its finish actions".to_string(),
            arguments: vec![
                ArgumentSchema::new("download_id", ArgumentType::Integer, true, "Download id"),
                ArgumentSchema::new("properties", ArgumentType::String, true, "JSON properties"),
            ],
        },
        CommandDescriptor {
            name: "download.delete".to_string(),
            title: "Delete Download".to_string(),
            description: "Remove a download from the list, and its file to the Trash if asked".to_string(),
            arguments: vec![
                ArgumentSchema::new("download_id", ArgumentType::Integer, true, "Download id"),
                ArgumentSchema::new(
                    "with_file",
                    ArgumentType::Bool,
                    false,
                    "Also move the file to the Trash",
                ),
            ],
        },
        CommandDescriptor {
            name: "download.delete_completed".to_string(),
            title: "Delete Completed".to_string(),
            description: "Remove every finished download, and their files to the Trash if asked".to_string(),
            arguments: vec![ArgumentSchema::new(
                "with_files",
                ArgumentType::Bool,
                false,
                "Also move the files to the Trash",
            )],
        },
        CommandDescriptor {
            name: "download.redownload".to_string(),
            title: "Download Again".to_string(),
            description: "Add the same address again as a new download".to_string(),
            arguments: vec![ArgumentSchema::new(
                "download_id",
                ArgumentType::Integer,
                true,
                "Download id",
            )],
        },
        CommandDescriptor {
            name: "download.archive.test".to_string(),
            title: "Test Archive".to_string(),
            description: "Test a finished archive for errors".to_string(),
            arguments: vec![ArgumentSchema::new(
                "download_id",
                ArgumentType::Integer,
                true,
                "Download id",
            )],
        },
        CommandDescriptor {
            name: "download.archive.extract".to_string(),
            title: "Extract Archive".to_string(),
            description: "Extract a finished archive next to it".to_string(),
            arguments: vec![ArgumentSchema::new(
                "download_id",
                ArgumentType::Integer,
                true,
                "Download id",
            )],
        },
        CommandDescriptor {
            name: "download.archive.cancel".to_string(),
            title: "Stop Archive Work".to_string(),
            description: "Stop testing, repairing or extracting an archive".to_string(),
            arguments: vec![ArgumentSchema::new(
                "download_id",
                ArgumentType::Integer,
                true,
                "Download id",
            )],
        },
        CommandDescriptor {
            name: "download.archive.repair".to_string(),
            title: "Repair Archive".to_string(),
            description: "Download the damaged parts of an archive again".to_string(),
            arguments: vec![ArgumentSchema::new(
                "download_id",
                ArgumentType::Integer,
                true,
                "Download id",
            )],
        },
        CommandDescriptor {
            name: "download.archive.dismiss".to_string(),
            title: "Dismiss Archive Status".to_string(),
            description: "Clear an archive's status line".to_string(),
            arguments: vec![ArgumentSchema::new(
                "download_id",
                ArgumentType::Integer,
                true,
                "Download id",
            )],
        },
        CommandDescriptor {
            name: "download.archive.ask_password".to_string(),
            title: "Enter Archive Password".to_string(),
            description: "Open the sheet that asks for an archive's password".to_string(),
            arguments: vec![ArgumentSchema::new(
                "download_id",
                ArgumentType::Integer,
                true,
                "Download id",
            )],
        },
        CommandDescriptor {
            name: "download.grabber.add".to_string(),
            title: "Add Links to Grabber".to_string(),
            description: "Add the links in a text to the link grabber".to_string(),
            arguments: vec![
                ArgumentSchema::new("text", ArgumentType::String, true, "Text with links"),
                ArgumentSchema::new("source", ArgumentType::String, false, "Where the links came from"),
            ],
        },
        CommandDescriptor {
            name: "download.grabber.collect".to_string(),
            title: "Grab Links".to_string(),
            description: "Gather the links of the current page (or its selection, or its images) into the grabber"
                .to_string(),
            arguments: vec![ArgumentSchema::new(
                "scope",
                ArgumentType::String,
                false,
                "page, selection, images or media",
            )],
        },
        CommandDescriptor {
            name: "download.grabber.toggle".to_string(),
            title: "Tick in Grabber".to_string(),
            description: "Tick or untick a link or a whole package".to_string(),
            arguments: vec![
                ArgumentSchema::new("id", ArgumentType::Integer, true, "Item or package id"),
                ArgumentSchema::new("checked", ArgumentType::Bool, false, "Ticked"),
            ],
        },
        CommandDescriptor {
            name: "download.grabber.expand_package".to_string(),
            title: "Open Package".to_string(),
            description: "Show or hide a package's links".to_string(),
            arguments: vec![
                ArgumentSchema::new("id", ArgumentType::Integer, true, "Package id"),
                ArgumentSchema::new("expanded", ArgumentType::Bool, false, "Shown"),
            ],
        },
        CommandDescriptor {
            name: "download.grabber.rename".to_string(),
            title: "Rename Package".to_string(),
            description: "Rename a package (and its folder)".to_string(),
            arguments: vec![
                ArgumentSchema::new("id", ArgumentType::Integer, true, "Package id"),
                ArgumentSchema::new("name", ArgumentType::String, true, "New name"),
            ],
        },
        CommandDescriptor {
            name: "download.grabber.remove".to_string(),
            title: "Remove from Grabber".to_string(),
            description: "Remove a link or a package from the grabber".to_string(),
            arguments: vec![ArgumentSchema::new(
                "id",
                ArgumentType::Integer,
                true,
                "Item or package id",
            )],
        },
        CommandDescriptor {
            name: "download.grabber.clear".to_string(),
            title: "Clear Grabber".to_string(),
            description: "Remove everything from the link grabber".to_string(),
            arguments: vec![],
        },
        CommandDescriptor {
            name: "download.grabber.look_up".to_string(),
            title: "Look Up Links".to_string(),
            description: "Check the grabber's links again: name, size, online".to_string(),
            arguments: vec![],
        },
        CommandDescriptor {
            name: "download.grabber.start".to_string(),
            title: "Download Ticked Links".to_string(),
            description: "Download the ticked links, each package into its folder".to_string(),
            arguments: vec![ArgumentSchema::new(
                "later",
                ArgumentType::Bool,
                false,
                "Put them in Download later instead",
            )],
        },
        CommandDescriptor {
            name: "download.grabber.zip_open".to_string(),
            title: "Look Inside ZIP".to_string(),
            description: "List the files inside a ZIP on a server".to_string(),
            arguments: vec![ArgumentSchema::new(
                "url",
                ArgumentType::String,
                true,
                "Address of the ZIP",
            )],
        },
        CommandDescriptor {
            name: "download.grabber.zip_toggle".to_string(),
            title: "Choose File in ZIP".to_string(),
            description: "Choose or unchoose a file inside the ZIP".to_string(),
            arguments: vec![ArgumentSchema::new("index", ArgumentType::Integer, true, "Entry index")],
        },
        CommandDescriptor {
            name: "download.grabber.zip_fetch".to_string(),
            title: "Download Chosen Files".to_string(),
            description: "Download only the chosen files from inside the ZIP".to_string(),
            arguments: vec![],
        },
        CommandDescriptor {
            name: "download.grabber.zip_close".to_string(),
            title: "Close ZIP".to_string(),
            description: "Close the list of files inside the ZIP".to_string(),
            arguments: vec![],
        },
        CommandDescriptor {
            name: "download.cnl.answer".to_string(),
            title: "Answer Click'n'Load".to_string(),
            description: "Take or refuse a package a page sent with Click'n'Load".to_string(),
            arguments: vec![
                ArgumentSchema::new("id", ArgumentType::Integer, true, "Offer id"),
                ArgumentSchema::new("accept", ArgumentType::Bool, false, "Take it into the grabber"),
            ],
        },
        CommandDescriptor {
            name: "download.prefs.set_click_n_load".to_string(),
            title: "Click'n'Load".to_string(),
            description: "Listen for Click'n'Load packages on 127.0.0.1:9666".to_string(),
            arguments: vec![ArgumentSchema::new("enabled", ArgumentType::Bool, false, "Listen")],
        },
        CommandDescriptor {
            name: "download.grabber.set_filters".to_string(),
            title: "Filter Grabber".to_string(),
            description: "Show only some types or sizes of links in the grabber".to_string(),
            arguments: vec![ArgumentSchema::new(
                "filters",
                ArgumentType::String,
                true,
                "Filters as JSON",
            )],
        },
        CommandDescriptor {
            name: "download.prefs.set_outside".to_string(),
            title: "Automation Settings".to_string(),
            description: "Agents managing downloads, and the aria2 RPC".to_string(),
            arguments: vec![ArgumentSchema::new("prefs", ArgumentType::String, true, "As JSON")],
        },
        CommandDescriptor {
            name: "download.aria2.new_secret".to_string(),
            title: "New aria2 Secret".to_string(),
            description: "Make a new secret token for the aria2 RPC".to_string(),
            arguments: vec![],
        },
        CommandDescriptor {
            name: "download.accounts.choose".to_string(),
            title: "Add Debrid Account".to_string(),
            description: "Open the add-account sheet for a service".to_string(),
            arguments: vec![ArgumentSchema::new(
                "service",
                ArgumentType::String,
                true,
                "real-debrid, alldebrid, premiumize, torbox or mega-debrid",
            )],
        },
        CommandDescriptor {
            name: "download.accounts.sign_in".to_string(),
            title: "Sign In With a Code".to_string(),
            description: "Sign in by a code typed on the service's page".to_string(),
            arguments: vec![ArgumentSchema::new("service", ArgumentType::String, true, "Service")],
        },
        CommandDescriptor {
            name: "download.accounts.add_token".to_string(),
            title: "Use a Token".to_string(),
            description: "Add an account by its API token or key".to_string(),
            arguments: vec![
                ArgumentSchema::new("service", ArgumentType::String, true, "Service"),
                ArgumentSchema::new("token", ArgumentType::String, true, "API token or key"),
            ],
        },
        CommandDescriptor {
            name: "download.accounts.sign_in_password".to_string(),
            title: "Sign In With a Password".to_string(),
            description: "Add a Mega-Debrid account by user name and password".to_string(),
            arguments: vec![
                ArgumentSchema::new("service", ArgumentType::String, true, "Service"),
                ArgumentSchema::new("login", ArgumentType::String, true, "User name"),
                ArgumentSchema::new("password", ArgumentType::String, true, "Password"),
            ],
        },
        CommandDescriptor {
            name: "download.accounts.cancel_sign_in".to_string(),
            title: "Close Sign-In".to_string(),
            description: "Close the add-account sheet".to_string(),
            arguments: vec![],
        },
        CommandDescriptor {
            name: "download.accounts.remove".to_string(),
            title: "Remove Account".to_string(),
            description: "Remove a debrid account (its sign-in leaves the keychain)".to_string(),
            arguments: vec![ArgumentSchema::new("id", ArgumentType::Integer, true, "Account id")],
        },
        CommandDescriptor {
            name: "download.accounts.move".to_string(),
            title: "Move Account".to_string(),
            description: "Move an account up or down the order links go through".to_string(),
            arguments: vec![
                ArgumentSchema::new("id", ArgumentType::Integer, true, "Account id"),
                ArgumentSchema::new("up", ArgumentType::Bool, false, "Up (else down)"),
            ],
        },
        CommandDescriptor {
            name: "download.accounts.refresh".to_string(),
            title: "Check Accounts".to_string(),
            description: "Check every account and its supported hosts again".to_string(),
            arguments: vec![],
        },
        CommandDescriptor {
            name: "download.prefs.set_accounts".to_string(),
            title: "Accounts Settings".to_string(),
            description: "Turn debrid accounts and sending torrents to them on or off".to_string(),
            arguments: vec![
                ArgumentSchema::new(
                    "enabled",
                    ArgumentType::Bool,
                    false,
                    "Download supported links through the accounts",
                ),
                ArgumentSchema::new(
                    "torrents",
                    ArgumentType::Bool,
                    false,
                    "Send torrents to the first account",
                ),
            ],
        },
        CommandDescriptor {
            name: "download.set_direct".to_string(),
            title: "Download Directly".to_string(),
            description: "Download a link from its host directly, not through a debrid account (or through it again)"
                .to_string(),
            arguments: vec![
                ArgumentSchema::new("download_id", ArgumentType::Integer, true, "Download id"),
                ArgumentSchema::new("direct", ArgumentType::Bool, false, "Directly"),
            ],
        },
        CommandDescriptor {
            name: "download.video.tick_all".to_string(),
            title: "Tick All Playlist Entries".to_string(),
            description: "Tick every entry of the playlist in the video panel, or none".to_string(),
            arguments: vec![ArgumentSchema::new(
                "on",
                ArgumentType::Bool,
                false,
                "Tick (default) or untick",
            )],
        },
        CommandDescriptor {
            name: "download.video.whole_playlist".to_string(),
            title: "Whole Playlist".to_string(),
            description: "Show the whole playlist the address also names, or only its video".to_string(),
            arguments: vec![ArgumentSchema::new(
                "on",
                ArgumentType::Bool,
                false,
                "The playlist (default) or the video",
            )],
        },
        CommandDescriptor {
            name: "download.video.gallery_limit".to_string(),
            title: "Gallery File Limit".to_string(),
            description: "Download only the first files of a gallery (empty: all)".to_string(),
            arguments: vec![ArgumentSchema::new(
                "limit",
                ArgumentType::Integer,
                false,
                "How many files",
            )],
        },
        CommandDescriptor {
            name: "download.video.button".to_string(),
            title: "Download This Video".to_string(),
            description: "Download the video under the pointer: the file it plays, else the page through yt-dlp"
                .to_string(),
            arguments: vec![],
        },
        CommandDescriptor {
            name: "download.video.button_pick".to_string(),
            title: "Download Video Quality".to_string(),
            description: "Download this quality of the video under the pointer (all: open the panel)".to_string(),
            arguments: vec![ArgumentSchema::new(
                "pick",
                ArgumentType::String,
                true,
                "best, 1080p, mp3, all, …",
            )],
        },
        CommandDescriptor {
            name: "download.video.button_hide".to_string(),
            title: "Hide Video Button".to_string(),
            description: "Hide the download button on the video under the pointer".to_string(),
            arguments: vec![],
        },
        CommandDescriptor {
            name: "download.video.open".to_string(),
            title: "Download Video".to_string(),
            description: "Open the video panel for an address: resolve it and pick a quality".to_string(),
            arguments: vec![ArgumentSchema::new(
                "url",
                ArgumentType::String,
                true,
                "Address of the video or playlist",
            )],
        },
        CommandDescriptor {
            name: "download.video.open_media".to_string(),
            title: "Download Page Video".to_string(),
            description: "Open the video panel for a video element on the page (without picture-gallery fallback)"
                .to_string(),
            arguments: vec![
                ArgumentSchema::new("url", ArgumentType::String, true, "Address of the post or stream"),
                ArgumentSchema::new("page_url", ArgumentType::String, false, "Enclosing page address"),
                ArgumentSchema::new("referer", ArgumentType::String, false, "Referer header for stream fallback"),
            ],
        },
        CommandDescriptor {
            name: "download.video.pick".to_string(),
            title: "Video Quality".to_string(),
            description: "Pick a quality in the video panel".to_string(),
            arguments: vec![ArgumentSchema::new(
                "pick",
                ArgumentType::String,
                true,
                "best, 1080p, audio, mp3, …",
            )],
        },
        CommandDescriptor {
            name: "download.video.format".to_string(),
            title: "Video Format".to_string(),
            description: "Choose one format from the table (empty: back to the pick)".to_string(),
            arguments: vec![ArgumentSchema::new("format", ArgumentType::String, false, "Format id")],
        },
        CommandDescriptor {
            name: "download.video.toggle_entry".to_string(),
            title: "Tick Playlist Entry".to_string(),
            description: "Tick or untick a playlist entry".to_string(),
            arguments: vec![ArgumentSchema::new("index", ArgumentType::Integer, true, "Entry index")],
        },
        CommandDescriptor {
            name: "download.video.start".to_string(),
            title: "Start Video Download".to_string(),
            description: "Download what the video panel shows".to_string(),
            arguments: vec![ArgumentSchema::new(
                "later",
                ArgumentType::Bool,
                false,
                "Put it in Download later instead",
            )],
        },
        CommandDescriptor {
            name: "download.video.close".to_string(),
            title: "Close Video Panel".to_string(),
            description: "Close the video panel".to_string(),
            arguments: vec![],
        },
        CommandDescriptor {
            name: "download.helpers.refresh".to_string(),
            title: "Find Helpers".to_string(),
            description: "Look again for yt-dlp, ffmpeg, a JavaScript runtime, gallery-dl and 7-Zip".to_string(),
            arguments: vec![],
        },
        CommandDescriptor {
            name: "download.helpers.install".to_string(),
            title: "Install Helper".to_string(),
            description: "Install or update a helper program".to_string(),
            arguments: vec![
                ArgumentSchema::new("name", ArgumentType::String, true, "yt-dlp, ffmpeg, deno or gallery-dl"),
                ArgumentSchema::new("version", ArgumentType::String, false, "A newer yt-dlp release"),
            ],
        },
        CommandDescriptor {
            name: "download.helpers.roll_back".to_string(),
            title: "Roll Back Helper".to_string(),
            description: "Go back to the helper's previous version".to_string(),
            arguments: vec![ArgumentSchema::new("name", ArgumentType::String, true, "Helper name")],
        },
        CommandDescriptor {
            name: "download.helpers.check_updates".to_string(),
            title: "Check Helper Updates".to_string(),
            description: "Look for a newer yt-dlp".to_string(),
            arguments: vec![],
        },
        CommandDescriptor {
            name: "download.helpers.set_own".to_string(),
            title: "Use Own Helper".to_string(),
            description: "Use your own copy of a helper program (empty: Zendia's or the system's)".to_string(),
            arguments: vec![
                ArgumentSchema::new("name", ArgumentType::String, true, "Helper name"),
                ArgumentSchema::new("path", ArgumentType::String, false, "Path of the program"),
            ],
        },
        CommandDescriptor {
            name: "download.video.set_options".to_string(),
            title: "Video Options".to_string(),
            description: "Change this video download's yt-dlp options".to_string(),
            arguments: vec![ArgumentSchema::new("options", ArgumentType::String, true, "As JSON")],
        },
        CommandDescriptor {
            name: "download.prefs.set_video".to_string(),
            title: "Video Settings".to_string(),
            description: "Save the video defaults and helper choices".to_string(),
            arguments: vec![ArgumentSchema::new("prefs", ArgumentType::String, true, "As JSON")],
        },
        CommandDescriptor {
            name: "download.archive.password".to_string(),
            title: "Archive Password".to_string(),
            description: "Try a password on an archive, and remember it if asked".to_string(),
            arguments: vec![
                ArgumentSchema::new("download_id", ArgumentType::Integer, true, "Download id"),
                ArgumentSchema::new("password", ArgumentType::String, true, "Password"),
                ArgumentSchema::new("remember", ArgumentType::Bool, false, "Add it to the saved passwords"),
            ],
        },
        CommandDescriptor {
            name: "download.archive.add_password".to_string(),
            title: "Add Archive Password".to_string(),
            description: "Add a password to try on archives".to_string(),
            arguments: vec![ArgumentSchema::new("password", ArgumentType::String, true, "Password")],
        },
        CommandDescriptor {
            name: "download.archive.forget_passwords".to_string(),
            title: "Forget Archive Passwords".to_string(),
            description: "Remove every saved archive password".to_string(),
            arguments: vec![],
        },
        CommandDescriptor {
            name: "download.prefs.set_archives".to_string(),
            title: "Archive Settings".to_string(),
            description: "Save how finished archives are tested and extracted".to_string(),
            arguments: vec![ArgumentSchema::new(
                "prefs",
                ArgumentType::String,
                true,
                "Archive settings as JSON",
            )],
        },
        CommandDescriptor {
            name: "download.queue.save".to_string(),
            title: "Save Queue".to_string(),
            description: "Add (empty id) or update a queue, its schedule, quota and when-done action".to_string(),
            arguments: vec![ArgumentSchema::new("queue", ArgumentType::String, true, "JSON queue")],
        },
        CommandDescriptor {
            name: "download.queue.remove".to_string(),
            title: "Remove Queue".to_string(),
            description: "Remove a queue; its downloads go to the main queue".to_string(),
            arguments: vec![ArgumentSchema::new("id", ArgumentType::String, true, "Queue id")],
        },
        CommandDescriptor {
            name: "download.queue.start".to_string(),
            title: "Start Queue".to_string(),
            description: "Start a queue now".to_string(),
            arguments: vec![ArgumentSchema::new("id", ArgumentType::String, true, "Queue id")],
        },
        CommandDescriptor {
            name: "download.queue.stop".to_string(),
            title: "Stop Queue".to_string(),
            description: "Stop a queue and pause what it is downloading".to_string(),
            arguments: vec![ArgumentSchema::new("id", ArgumentType::String, true, "Queue id")],
        },
        CommandDescriptor {
            name: "download.queue.move_item".to_string(),
            title: "Move In Queue".to_string(),
            description: "Move a download up (-1) or down (1) in its queue".to_string(),
            arguments: vec![
                ArgumentSchema::new("download_id", ArgumentType::Integer, true, "Download id"),
                ArgumentSchema::new("delta", ArgumentType::Integer, false, "-1 up, 1 down"),
            ],
        },
        CommandDescriptor {
            name: "download.queue.assign".to_string(),
            title: "Move To Queue".to_string(),
            description: "Put downloads in a queue".to_string(),
            arguments: vec![
                ArgumentSchema::new("download_ids", ArgumentType::String, true, "JSON list of download ids"),
                ArgumentSchema::new("queue_id", ArgumentType::String, true, "Queue id"),
            ],
        },
        CommandDescriptor {
            name: "download.power.cancel".to_string(),
            title: "Cancel Power Action".to_string(),
            description: "Cancel the sleep, hibernate, shut down or quit counting down after a queue finished"
                .to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "download.prefs.set_general".to_string(),
            title: "General Download Settings".to_string(),
            description: "Replace duplicates, finish actions, categories and notification settings".to_string(),
            arguments: vec![ArgumentSchema::new(
                "general",
                ArgumentType::String,
                true,
                "JSON settings",
            )],
        },
        CommandDescriptor {
            name: "download.clipboard.answer".to_string(),
            title: "Answer Clipboard Offer".to_string(),
            description: "Add (take) or dismiss the link the clipboard watcher offers".to_string(),
            arguments: vec![ArgumentSchema::new("take", ArgumentType::Bool, false, "Add the link")],
        },
        CommandDescriptor {
            name: "download.torrent.open".to_string(),
            title: "Add Torrent".to_string(),
            description: "Open the torrent add dialog for a magnet link, .torrent URL or .torrent file".to_string(),
            arguments: vec![ArgumentSchema::new(
                "source",
                ArgumentType::String,
                true,
                "Magnet link, URL or path",
            )],
        },
        CommandDescriptor {
            name: "download.torrent.confirm".to_string(),
            title: "Confirm Torrent".to_string(),
            description: "Add the torrent shown in the add dialog".to_string(),
            arguments: vec![
                ArgumentSchema::new(
                    "files",
                    ArgumentType::String,
                    false,
                    "JSON list of file indexes to download",
                ),
                ArgumentSchema::new("folder", ArgumentType::String, false, "Folder"),
                ArgumentSchema::new("paused", ArgumentType::Bool, false, "Add paused"),
                ArgumentSchema::new("sequential", ArgumentType::Bool, false, "Fetch in order"),
                ArgumentSchema::new("renames", ArgumentType::String, false, "JSON list of [index, new name]"),
            ],
        },
        CommandDescriptor {
            name: "download.torrent.dismiss".to_string(),
            title: "Close Torrent Dialog".to_string(),
            description: "Close the torrent add dialog without adding".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "download.torrent.set_files".to_string(),
            title: "Choose Torrent Files".to_string(),
            description: "Change which files of a torrent are downloaded".to_string(),
            arguments: vec![
                ArgumentSchema::new("download_id", ArgumentType::Integer, true, "Download id"),
                ArgumentSchema::new("files", ArgumentType::String, true, "JSON list of file indexes"),
            ],
        },
        CommandDescriptor {
            name: "download.torrent.set_limits".to_string(),
            title: "Torrent Limits".to_string(),
            description: "Set a torrent's speed limits and seeding ratio".to_string(),
            arguments: vec![
                ArgumentSchema::new("download_id", ArgumentType::Integer, true, "Download id"),
                ArgumentSchema::new("down", ArgumentType::Integer, false, "Download bytes per second"),
                ArgumentSchema::new("up", ArgumentType::Integer, false, "Upload bytes per second"),
                ArgumentSchema::new(
                    "ratio_milli",
                    ArgumentType::Integer,
                    false,
                    "Seeding ratio in thousandths",
                ),
            ],
        },
        CommandDescriptor {
            name: "download.torrent.recheck".to_string(),
            title: "Recheck Torrent".to_string(),
            description: "Check every piece of a torrent on disk again".to_string(),
            arguments: vec![ArgumentSchema::new(
                "download_id",
                ArgumentType::Integer,
                true,
                "Download id",
            )],
        },
        CommandDescriptor {
            name: "download.torrent.announce".to_string(),
            title: "Ask Trackers".to_string(),
            description: "Ask a torrent's trackers for peers now".to_string(),
            arguments: vec![ArgumentSchema::new(
                "download_id",
                ArgumentType::Integer,
                true,
                "Download id",
            )],
        },
        CommandDescriptor {
            name: "download.torrent.watch".to_string(),
            title: "Watch Torrent".to_string(),
            description: "Show live peers, trackers and pieces of a torrent".to_string(),
            arguments: vec![ArgumentSchema::new(
                "download_id",
                ArgumentType::Integer,
                false,
                "Download id; omit to stop",
            )],
        },
        CommandDescriptor {
            name: "download.prefs.set_torrents".to_string(),
            title: "Torrent Settings".to_string(),
            description: "Replace the torrent session settings".to_string(),
            arguments: vec![ArgumentSchema::new(
                "settings",
                ArgumentType::String,
                true,
                "JSON settings",
            )],
        },
        CommandDescriptor {
            name: "download.torrent.refresh_lists".to_string(),
            title: "Refresh Torrent Lists".to_string(),
            description: "Fetch the blocklist and public tracker list again".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "download.rss.feed.save".to_string(),
            title: "Save RSS Feed".to_string(),
            description: "Add or update an RSS feed".to_string(),
            arguments: vec![ArgumentSchema::new("feed", ArgumentType::String, true, "JSON feed")],
        },
        CommandDescriptor {
            name: "download.rss.feed.remove".to_string(),
            title: "Remove RSS Feed".to_string(),
            description: "Remove an RSS feed".to_string(),
            arguments: vec![ArgumentSchema::new("id", ArgumentType::Integer, true, "Feed id")],
        },
        CommandDescriptor {
            name: "download.rss.feed.refresh".to_string(),
            title: "Refresh RSS Feed".to_string(),
            description: "Fetch a feed now, or every feed".to_string(),
            arguments: vec![ArgumentSchema::new("id", ArgumentType::Integer, false, "Feed id")],
        },
        CommandDescriptor {
            name: "download.rss.rule.save".to_string(),
            title: "Save RSS Rule".to_string(),
            description: "Add or update an RSS download rule".to_string(),
            arguments: vec![ArgumentSchema::new("rule", ArgumentType::String, true, "JSON rule")],
        },
        CommandDescriptor {
            name: "download.rss.rule.remove".to_string(),
            title: "Remove RSS Rule".to_string(),
            description: "Remove an RSS download rule".to_string(),
            arguments: vec![ArgumentSchema::new("id", ArgumentType::Integer, true, "Rule id")],
        },
        CommandDescriptor {
            name: "download.rss.take".to_string(),
            title: "Download Feed Item".to_string(),
            description: "Download one feed item by hand".to_string(),
            arguments: vec![
                ArgumentSchema::new("feed_id", ArgumentType::Integer, true, "Feed id"),
                ArgumentSchema::new("item_id", ArgumentType::String, true, "Item id"),
            ],
        },
        CommandDescriptor {
            name: "download.prefs.set_network".to_string(),
            title: "Set Download Network Settings".to_string(),
            description: "Replace the download proxy, DNS, adapter, kill switch and connection defaults".to_string(),
            arguments: vec![ArgumentSchema::new(
                "network",
                ArgumentType::String,
                true,
                "NetworkConfigSpec as JSON",
            )],
        },
        CommandDescriptor {
            name: "download.prefs.set_proxy_password".to_string(),
            title: "Set Download Proxy Password".to_string(),
            description: "Store the manual proxy password in the keychain (empty forgets it)".to_string(),
            arguments: vec![ArgumentSchema::new(
                "password",
                ArgumentType::String,
                false,
                "The password",
            )],
        },
        CommandDescriptor {
            name: "download.prefs.set_capture".to_string(),
            title: "Set Download Capture Rules".to_string(),
            description: "Choose which page downloads Zendia's download engine takes".to_string(),
            arguments: vec![ArgumentSchema::new(
                "capture",
                ArgumentType::String,
                true,
                "CaptureRules as JSON",
            )],
        },
        CommandDescriptor {
            name: "download.site_rule.save".to_string(),
            title: "Save Download Site Rule".to_string(),
            description: "Add (id 0) or update a site rule: User-Agent, headers, connections, proxy, adapter"
                .to_string(),
            arguments: vec![ArgumentSchema::new(
                "rule",
                ArgumentType::String,
                true,
                "SiteRule as JSON",
            )],
        },
        CommandDescriptor {
            name: "download.site_rule.remove".to_string(),
            title: "Remove Download Site Rule".to_string(),
            description: "Delete a download site rule".to_string(),
            arguments: vec![ArgumentSchema::new("id", ArgumentType::Integer, true, "Site rule id")],
        },
        CommandDescriptor {
            name: "download.site_login.save".to_string(),
            title: "Save Download Site Login".to_string(),
            description: "Add (id 0) or update a site login; the password goes to the keychain".to_string(),
            arguments: vec![
                ArgumentSchema::new("login", ArgumentType::String, true, "SiteLogin as JSON"),
                ArgumentSchema::new(
                    "password",
                    ArgumentType::String,
                    false,
                    "New password (omit to keep the stored one)",
                ),
            ],
        },
        CommandDescriptor {
            name: "download.site_login.remove".to_string(),
            title: "Remove Download Site Login".to_string(),
            description: "Delete a site login and its stored password".to_string(),
            arguments: vec![ArgumentSchema::new("id", ArgumentType::Integer, true, "Site login id")],
        },
        CommandDescriptor {
            name: "download.network.refresh".to_string(),
            title: "Refresh Network Adapters".to_string(),
            description: "List network adapters and learned host limits from the download engine".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "download.network.test".to_string(),
            title: "Test Download Network".to_string(),
            description: "Test the saved DNS or proxy settings".to_string(),
            arguments: vec![
                ArgumentSchema::new("kind", ArgumentType::String, false, "dns or proxy"),
                ArgumentSchema::new(
                    "target",
                    ArgumentType::String,
                    false,
                    "Host name (DNS) or address (proxy) to try",
                ),
            ],
        },
        CommandDescriptor {
            name: "download.host_limit.clear".to_string(),
            title: "Clear Learned Host Limit".to_string(),
            description: "Forget a learned per-host connection limit (all hosts when omitted)".to_string(),
            arguments: vec![ArgumentSchema::new("host", ArgumentType::String, false, "Host name")],
        },
        CommandDescriptor {
            name: "download.tick".to_string(),
            title: "Tick Download Progress".to_string(),
            description: "Advance active stub transfers by one progress step".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "library.media.set_enabled".to_string(),
            title: "Toggle Library Media".to_string(),
            description: "Enable or disable showing local media in the library".to_string(),
            arguments: vec![ArgumentSchema::new(
                "enabled",
                ArgumentType::Bool,
                false,
                "Whether to enable Media in the library (default true)",
            )],
        },
        CommandDescriptor {
            name: "library.media.refresh".to_string(),
            title: "Refresh Library Media".to_string(),
            description: "Rescan media files from folders and completed downloads".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "library.media.preview.open".to_string(),
            title: "Open Media Preview".to_string(),
            description: "Open the full-size preview for a media item".to_string(),
            arguments: vec![ArgumentSchema::new(
                "media_id",
                ArgumentType::Integer,
                true,
                "Target media item id",
            )],
        },
        CommandDescriptor {
            name: "library.media.preview.close".to_string(),
            title: "Close Media Preview".to_string(),
            description: "Close the full-size media preview overlay".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "library.media.preview.step".to_string(),
            title: "Step Media Preview".to_string(),
            description: "Move the open media preview to the previous or next item".to_string(),
            arguments: vec![ArgumentSchema::new(
                "delta",
                ArgumentType::Integer,
                true,
                "Step offset (-1 for previous, +1 for next)",
            )],
        },
        CommandDescriptor {
            name: "library.media.open".to_string(),
            title: "Open Media File".to_string(),
            description: "Open a media file in its default viewer".to_string(),
            arguments: vec![ArgumentSchema::new(
                "media_id",
                ArgumentType::Integer,
                true,
                "Target media item id",
            )],
        },
        CommandDescriptor {
            name: "library.media.show_in_folder".to_string(),
            title: "Show Media in Folder".to_string(),
            description: "Reveal a media file in its containing folder".to_string(),
            arguments: vec![ArgumentSchema::new(
                "media_id",
                ArgumentType::Integer,
                true,
                "Target media item id",
            )],
        },
        CommandDescriptor {
            name: "library.media.copy".to_string(),
            title: "Copy Media".to_string(),
            description: "Copy a media item to the clipboard".to_string(),
            arguments: vec![ArgumentSchema::new(
                "media_id",
                ArgumentType::Integer,
                true,
                "Target media item id",
            )],
        },
        CommandDescriptor {
            name: "picker.open".to_string(),
            title: "Open Picker".to_string(),
            description: "Open a built-in (tabs, agents) or registered Zendia picker modal".to_string(),
            arguments: vec![
                ArgumentSchema::new(
                    "name",
                    ArgumentType::String,
                    false,
                    "Built-in picker name (tabs or agents)",
                ),
                ArgumentSchema::new(
                    "request_id",
                    ArgumentType::String,
                    false,
                    "Registered custom picker request id",
                ),
            ],
        },
        CommandDescriptor {
            name: "statusline.clear_announcement".to_string(),
            title: "Clear Statusline Announcement".to_string(),
            description: "Dismiss the active statusline announcement".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "which_key.show_all".to_string(),
            title: "Show All Vim Keymaps".to_string(),
            description: "Open the which-key popup listing every mapping in the active vim mode".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "which_key.back".to_string(),
            title: "Which-Key Step Back".to_string(),
            description: "Pop one pending prefix key in the active which-key popup".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "which_key.hide".to_string(),
            title: "Hide Which-Key Popup".to_string(),
            description: "Close the active which-key popup".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "explorer.toggle".to_string(),
            title: "Open Explorer Focus".to_string(),
            description: "Focus sidebar rows in vim explorer mode".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "explorer.close".to_string(),
            title: "Close Explorer Focus".to_string(),
            description: "Leave vim explorer mode".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "explorer.move".to_string(),
            title: "Move Explorer Cursor".to_string(),
            description: "Move the explorer cursor over sidebar rows".to_string(),
            arguments: vec![ArgumentSchema::new(
                "direction",
                ArgumentType::String,
                true,
                "Direction to move (next, previous, first, last, into, out)",
            )],
        },
        CommandDescriptor {
            name: "explorer.select".to_string(),
            title: "Select Explorer Row".to_string(),
            description: "Toggle selection on the focused sidebar row or start visual range selection".to_string(),
            arguments: vec![ArgumentSchema::new(
                "range",
                ArgumentType::Bool,
                false,
                "Toggle visual range selection instead of picking one row",
            )],
        },
        CommandDescriptor {
            name: "explorer.activate".to_string(),
            title: "Activate Explorer Row".to_string(),
            description: "Activate the focused tab or toggle the focused folder".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "explorer.pick".to_string(),
            title: "Show Sidebar Hint Labels".to_string(),
            description: "Display jump hint labels over visible sidebar rows".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "focus.hint_input".to_string(),
            title: "Type Hint Label Key".to_string(),
            description: "Narrow or jump to an active hint label".to_string(),
            arguments: vec![ArgumentSchema::new(
                "key",
                ArgumentType::String,
                true,
                "Hint character typed",
            )],
        },
        CommandDescriptor {
            name: "focus.hint_cancel".to_string(),
            title: "Cancel Hint Labels".to_string(),
            description: "Dismiss active hint labels".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "toolbar.open".to_string(),
            title: "Open Toolbar Focus".to_string(),
            description: "Focus toolbar buttons and the address bar in vim toolbar mode".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "toolbar.focus_close".to_string(),
            title: "Close Toolbar Focus".to_string(),
            description: "Leave vim toolbar mode".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "toolbar.focus_move".to_string(),
            title: "Move Toolbar Cursor".to_string(),
            description: "Move the toolbar cursor across toolbar buttons and the address bar".to_string(),
            arguments: vec![ArgumentSchema::new(
                "direction",
                ArgumentType::String,
                true,
                "Direction to move (next, previous, first, last)",
            )],
        },
        CommandDescriptor {
            name: "toolbar.focus_activate".to_string(),
            title: "Activate Toolbar Item".to_string(),
            description: "Press the focused toolbar button or open the address bar".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "window.mode".to_string(),
            title: "Open Window Mode".to_string(),
            description: "Enter vim window mode over split panes".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "window_mode.close".to_string(),
            title: "Close Window Mode".to_string(),
            description: "Leave vim window mode".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "window_mode.focus_pane".to_string(),
            title: "Focus Split Pane by Number".to_string(),
            description: "Focus a numbered pane in the active split group".to_string(),
            arguments: vec![ArgumentSchema::new(
                "pane",
                ArgumentType::Integer,
                true,
                "1-based pane number",
            )],
        },
        CommandDescriptor {
            name: "window_mode.move_pane".to_string(),
            title: "Move Split Pane".to_string(),
            description: "Move the active pane or carry landing target in a direction".to_string(),
            arguments: vec![ArgumentSchema::new(
                "direction",
                ArgumentType::String,
                true,
                "Direction to move (left, right, up, down)",
            )],
        },
        CommandDescriptor {
            name: "window_mode.carry_toggle".to_string(),
            title: "Toggle Window Mode Carry".to_string(),
            description: "Pick up or release the active pane to show landing labels".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "window_mode.drop".to_string(),
            title: "Drop Carried Pane".to_string(),
            description: "Land the carried pane at the selected target".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "picker.choose".to_string(),
            title: "Choose Picker Item".to_string(),
            description: "Select an item from the active picker and invoke its command".to_string(),
            arguments: vec![
                ArgumentSchema::new("request_id", ArgumentType::String, false, "Picker request id"),
                ArgumentSchema::new("item_id", ArgumentType::String, true, "Item id to choose"),
            ],
        },
        CommandDescriptor {
            name: "picker.close".to_string(),
            title: "Close Picker".to_string(),
            description: "Dismiss the active Zendia picker modal".to_string(),
            arguments: vec![ArgumentSchema::new(
                "request_id",
                ArgumentType::String,
                false,
                "Picker request id",
            )],
        },
        CommandDescriptor {
            name: "region.pick".to_string(),
            title: "Pick Page Region".to_string(),
            description: "Start the page region selection overlay".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "region.capture".to_string(),
            title: "Capture Page Region".to_string(),
            description: "Capture a page rectangle or the whole page view".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab"),
                ArgumentSchema::new("x", ArgumentType::Float, false, "Left edge in page CSS pixels"),
                ArgumentSchema::new("y", ArgumentType::Float, false, "Top edge in page CSS pixels"),
                ArgumentSchema::new("width", ArgumentType::Float, false, "Width in page CSS pixels"),
                ArgumentSchema::new("height", ArgumentType::Float, false, "Height in page CSS pixels"),
                ArgumentSchema::new("whole_page", ArgumentType::Bool, false, "Capture the whole page view"),
            ],
        },
        CommandDescriptor {
            name: "region.cancel".to_string(),
            title: "Cancel Page Region Pick".to_string(),
            description: "Cancel an active page region selection".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "panel.open".to_string(),
            title: "Open Side Panel".to_string(),
            description: "Open a registered side panel in the dock host".to_string(),
            arguments: vec![
                ArgumentSchema::new("panel_id", ArgumentType::String, true, "Side panel identifier"),
                ArgumentSchema::new("focus", ArgumentType::Bool, false, "Focus the panel input"),
            ],
        },
        CommandDescriptor {
            name: "panel.close".to_string(),
            title: "Close Side Panel".to_string(),
            description: "Close a registered side panel in the dock host".to_string(),
            arguments: vec![ArgumentSchema::new(
                "panel_id",
                ArgumentType::String,
                true,
                "Side panel identifier",
            )],
        },
        CommandDescriptor {
            name: "panel.set_layout".to_string(),
            title: "Set Side Panel Layout".to_string(),
            description: "Switch a side panel between float, slide, and split layouts".to_string(),
            arguments: vec![
                ArgumentSchema::new("panel_id", ArgumentType::String, true, "Side panel identifier"),
                ArgumentSchema::new("layout", ArgumentType::String, true, "float, slide, or split"),
            ],
        },
        CommandDescriptor {
            name: "panel.set_side".to_string(),
            title: "Move Side Panel Edge".to_string(),
            description: "Dock a side panel on the left or right edge".to_string(),
            arguments: vec![
                ArgumentSchema::new("panel_id", ArgumentType::String, true, "Side panel identifier"),
                ArgumentSchema::new("side", ArgumentType::String, true, "left or right"),
            ],
        },
        CommandDescriptor {
            name: "panel.set_width".to_string(),
            title: "Resize Side Panel".to_string(),
            description: "Set a side panel's logical width in pixels".to_string(),
            arguments: vec![
                ArgumentSchema::new("panel_id", ArgumentType::String, true, "Side panel identifier"),
                ArgumentSchema::new("width", ArgumentType::Float, true, "Width in logical pixels"),
            ],
        },
        CommandDescriptor {
            name: "panel.reset_width".to_string(),
            title: "Reset Side Panel Width".to_string(),
            description: "Reset a side panel to its default narrowest width".to_string(),
            arguments: vec![ArgumentSchema::new(
                "panel_id",
                ArgumentType::String,
                true,
                "Side panel identifier",
            )],
        },
        CommandDescriptor {
            name: "agent.toggle".to_string(),
            title: "Toggle Agent Panel".to_string(),
            description: "Open or close the AI agent side panel".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "agent.ask".to_string(),
            title: "Ask Agent About This Tab".to_string(),
            description: "Open the agent side panel and focus its composer".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "agent.send_with_files".to_string(),
            title: "Send Agent Prompt with Files".to_string(),
            description: "Send a prompt and attached filenames to the active agent conversation".to_string(),
            arguments: vec![
                ArgumentSchema::new("conversation_id", ArgumentType::Integer, false, "Target conversation"),
                ArgumentSchema::new("agent_id", ArgumentType::String, false, "Target agent"),
                ArgumentSchema::new("prompt", ArgumentType::String, false, "Prompt text"),
                ArgumentSchema::new("files", ArgumentType::String, false, "Comma-separated filenames"),
            ],
        },
        CommandDescriptor {
            name: "agent.stop".to_string(),
            title: "Stop Agent Run".to_string(),
            description: "Stop the active agent turn while keeping its trace".to_string(),
            arguments: vec![ArgumentSchema::new(
                "conversation_id",
                ArgumentType::Integer,
                false,
                "Target conversation",
            )],
        },
        CommandDescriptor {
            name: "agent.new".to_string(),
            title: "New Agent Chat".to_string(),
            description: "Start a fresh agent conversation for the active tab".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "agent.select".to_string(),
            title: "Select Agent".to_string(),
            description: "Switch to a specific agent or open the agents picker".to_string(),
            arguments: vec![ArgumentSchema::new("agent_id", ArgumentType::String, false, "Agent id")],
        },
        CommandDescriptor {
            name: "agent.cycle".to_string(),
            title: "Cycle Agent".to_string(),
            description: "Cycle to the next or previous available agent".to_string(),
            arguments: vec![ArgumentSchema::new(
                "direction",
                ArgumentType::String,
                false,
                "next or previous",
            )],
        },
        CommandDescriptor {
            name: "agent.model".to_string(),
            title: "Choose Agent Model".to_string(),
            description: "Open the model card or select a model for the active agent".to_string(),
            arguments: vec![
                ArgumentSchema::new("agent_id", ArgumentType::String, false, "Target agent"),
                ArgumentSchema::new("model_id", ArgumentType::String, false, "Model id (empty for Default)"),
            ],
        },
        CommandDescriptor {
            name: "agent.set_effort".to_string(),
            title: "Set Model Reasoning Effort".to_string(),
            description: "Set reasoning effort for the active agent (or default)".to_string(),
            arguments: vec![
                ArgumentSchema::new("agent_id", ArgumentType::String, false, "Target agent"),
                ArgumentSchema::new("effort", ArgumentType::String, false, "Effort level or default"),
            ],
        },
        CommandDescriptor {
            name: "agent.set_context".to_string(),
            title: "Set Model Context Window".to_string(),
            description: "Choose a context window size for the active agent".to_string(),
            arguments: vec![
                ArgumentSchema::new("agent_id", ArgumentType::String, false, "Target agent"),
                ArgumentSchema::new("context_id", ArgumentType::String, true, "Context choice id"),
            ],
        },
        CommandDescriptor {
            name: "agent.refresh".to_string(),
            title: "Refresh Installed Agents".to_string(),
            description: "Re-scan installed coding agent CLIs and refresh their model lists".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "agent.confirm".to_string(),
            title: "Answer Agent Permission Prompt".to_string(),
            description: "Allow or deny a pending agent confirmation card".to_string(),
            arguments: vec![
                ArgumentSchema::new("conversation_id", ArgumentType::Integer, true, "Conversation id"),
                ArgumentSchema::new("step_id", ArgumentType::Integer, true, "Confirmation step id"),
                ArgumentSchema::new("allow", ArgumentType::Bool, true, "Whether to allow the action"),
            ],
        },
        CommandDescriptor {
            name: "agent.switch_conversation".to_string(),
            title: "Switch Tab Agent Chat".to_string(),
            description: "Switch to another agent conversation on the active tab".to_string(),
            arguments: vec![ArgumentSchema::new(
                "conversation_id",
                ArgumentType::Integer,
                true,
                "Conversation id",
            )],
        },
        CommandDescriptor {
            name: "agent.mark_seen".to_string(),
            title: "Mark Agent Chat Seen".to_string(),
            description: "Clear the unseen indicator for an agent conversation".to_string(),
            arguments: vec![ArgumentSchema::new(
                "conversation_id",
                ArgumentType::Integer,
                true,
                "Conversation id",
            )],
        },
        CommandDescriptor {
            name: "agent.instructions.open".to_string(),
            title: "Open Agent Instructions".to_string(),
            description: "Open the agent guidelines page over the agent panel".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "agent.instructions.add".to_string(),
            title: "Add Agent Instruction".to_string(),
            description: "Create a new agent instruction card".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "agent.instructions.update".to_string(),
            title: "Update Agent Instruction".to_string(),
            description: "Edit an agent instruction card's enabled state, title, or text".to_string(),
            arguments: vec![
                ArgumentSchema::new("id", ArgumentType::Integer, true, "Instruction id"),
                ArgumentSchema::new("enabled", ArgumentType::Bool, false, "Enabled state"),
                ArgumentSchema::new("title", ArgumentType::String, false, "Instruction title"),
                ArgumentSchema::new("text", ArgumentType::String, false, "Instruction text"),
            ],
        },
        CommandDescriptor {
            name: "agent.instructions.remove".to_string(),
            title: "Delete Agent Instruction".to_string(),
            description: "Delete a saved agent instruction card".to_string(),
            arguments: vec![ArgumentSchema::new("id", ArgumentType::Integer, true, "Instruction id")],
        },
        CommandDescriptor {
            name: "agent.instructions.set_file".to_string(),
            title: "Attach File to Instruction".to_string(),
            description: "Attach or remove the file on an instruction card".to_string(),
            arguments: vec![
                ArgumentSchema::new("id", ArgumentType::Integer, true, "Instruction id"),
                ArgumentSchema::new("name", ArgumentType::String, false, "Filename (omit to clear)"),
            ],
        },
        CommandDescriptor {
            name: "agent.summarize_captcha".to_string(),
            title: "Summarize Challenge Finding".to_string(),
            description: "Summarize the challenge detected on the active tab".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "agent.resume_captcha".to_string(),
            title: "Resume Agent After Challenge".to_string(),
            description: "Tell a held agent that the challenge on the active tab is solved so it can continue".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "agent.log".to_string(),
            title: "Open Agent Trace Log".to_string(),
            description: "Open the conversation log for the active tab".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "agent.mention".to_string(),
            title: "Mention Tabs in Agent".to_string(),
            description: "Point the agent at tabs by writing them into its composer".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Tab to mention (the active tab by default)"),
                ArgumentSchema::new("tab_ids", ArgumentType::String, false, "Comma-separated tab ids"),
            ],
        },
        CommandDescriptor {
            name: "agent.list".to_string(),
            title: "Toggle Agents Roster Panel".to_string(),
            description: "Open or close the cross-window agents panel".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "agent.observe".to_string(),
            title: "Observe Page for Agent".to_string(),
            description: "Inspect interactive controls and page state for an agent".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "agent.act".to_string(),
            title: "Act on Page for Agent".to_string(),
            description: "Perform an agent element action on the page".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "agent.extract".to_string(),
            title: "Extract Page Content for Agent".to_string(),
            description: "Extract structured text from the page for an agent".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "agent.fetch".to_string(),
            title: "Fetch Resource for Agent".to_string(),
            description: "Fetch a URL resource on behalf of an agent".to_string(),
            arguments: vec![ArgumentSchema::new("url", ArgumentType::String, false, "Resource URL")],
        },
        CommandDescriptor {
            name: "agent.version".to_string(),
            title: "Agent Harness Version".to_string(),
            description: "Return the Zendia agent harness protocol version".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "debug.sample_agent".to_string(),
            title: "Load Sample Agent Conversation".to_string(),
            description: "Populate the active tab with a sample Markdown, table, and confirmation agent run"
                .to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "debug.toggle_agent_service".to_string(),
            title: "Toggle AgentServer Health (Debug)".to_string(),
            description: "Toggle AgentServer between Running and Stopped to preview the service-down state".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "download.add".to_string(),
            title: "Download URL".to_string(),
            description: "Start or queue a download for a URL".to_string(),
            arguments: vec![
                ArgumentSchema::new("url", ArgumentType::String, true, "URL to download"),
                ArgumentSchema::new("folder", ArgumentType::String, false, "Destination folder"),
                ArgumentSchema::new("filename", ArgumentType::String, false, "Explicit file name"),
                ArgumentSchema::new("start", ArgumentType::Bool, false, "Start immediately (default true)"),
            ],
        },
        CommandDescriptor {
            name: "download.add_from_page".to_string(),
            title: "Download Link from Page".to_string(),
            description: "Download a link or media resource from a tab with its referrer and cookies".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Originating tab"),
                ArgumentSchema::new("url", ArgumentType::String, true, "Resource URL"),
                ArgumentSchema::new("referrer", ArgumentType::String, false, "Referrer URL"),
                ArgumentSchema::new("suggested_filename", ArgumentType::String, false, "Suggested file name"),
                ArgumentSchema::new("save_as", ArgumentType::Bool, false, "Prompt for destination path"),
            ],
        },
        CommandDescriptor {
            name: "download.prompt_url".to_string(),
            title: "Download URL...".to_string(),
            description: "Open the URL prompt to download a file directly".to_string(),
            arguments: Vec::new(),
        },
    ];
    descriptors.extend(crate::space_routing::command_descriptors());
    descriptors.extend(crate::onboarding::command_descriptors());
    descriptors.extend(crate::space_appearance::command_descriptors());
    descriptors.extend(crate::share::command_descriptors());
    descriptors.extend(crate::stub::settings_modules::command_descriptors());
    descriptors.extend(crate::vim_keys::descriptors());
    descriptors.extend(crate::tab_actions::descriptors());
    descriptors.extend(crate::split_actions::descriptors());
    descriptors.extend(crate::chrome_actions::descriptors());
    descriptors.extend(crate::yank_webchat_actions::descriptors());
    descriptors.extend(crate::page_actions::descriptors());
    descriptors.extend(crate::devtools::command_descriptors());
    descriptors.extend([
        CommandDescriptor {
            name: "page.undo".to_string(),
            title: "Undo".to_string(),
            description: "Undo the last text edit on the active page".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "page.redo".to_string(),
            title: "Redo".to_string(),
            description: "Redo the last undone text edit on the active page".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "page.copy_link_to_highlight".to_string(),
            title: "Copy Link to Highlight".to_string(),
            description: "Copy the text-fragment link for the current page selection".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "page.look_up".to_string(),
            title: "Look Up".to_string(),
            description: "Look up the selected word or phrase in the macOS system dictionary".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab"),
                ArgumentSchema::new("text", ArgumentType::String, false, "Word or phrase to look up"),
            ],
        },
        CommandDescriptor {
            name: "page.report_issue".to_string(),
            title: "Report Website Issue".to_string(),
            description: "Open the web compatibility report review dialog for the active page".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "page.take_screenshot".to_string(),
            title: "Take Screenshot".to_string(),
            description: "Start the page screenshot tool on the active tab".to_string(),
            arguments: vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
        },
        CommandDescriptor {
            name: "search_suggestions.fetch".to_string(),
            title: "Fetch Search Suggestions".to_string(),
            description: "Fetch remote search suggestions for the floating address bar".to_string(),
            arguments: vec![ArgumentSchema::new("query", ArgumentType::String, true, "Search query")],
        },
        CommandDescriptor {
            name: "search_suggestions.clear".to_string(),
            title: "Clear Search Suggestions".to_string(),
            description: "Cancel any in-flight search suggestion request and clear cached suggestions".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "search_engine.add_custom".to_string(),
            title: "Add Custom Search Engine".to_string(),
            description: "Register a custom search engine with optional OpenSearch suggestions URL".to_string(),
            arguments: vec![
                ArgumentSchema::new("name", ArgumentType::String, true, "Engine name"),
                ArgumentSchema::new("search_url", ArgumentType::String, true, "Search URL template (%s)"),
                ArgumentSchema::new(
                    "suggestions_url",
                    ArgumentType::String,
                    false,
                    "OpenSearch suggestions URL template (%s)",
                ),
            ],
        },
        CommandDescriptor {
            name: "help.shortcuts".to_string(),
            title: "Keyboard Shortcuts".to_string(),
            description: "Show the keyboard shortcuts reference".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "help.release_notes".to_string(),
            title: "Release Notes".to_string(),
            description: "Open Zendia release notes in a new tab".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "page.search_selected_text".to_string(),
            title: "Search Selected Text".to_string(),
            description: "Search the selected text with the default search engine in a new tab".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab"),
                ArgumentSchema::new("query", ArgumentType::String, true, "Selected text to search"),
            ],
        },
    ]);
    descriptors.extend(crate::import::import_command_descriptors());
    descriptors.extend(crate::default_browser::default_browser_command_descriptors());
    descriptors.extend(crate::spellcheck::spellcheck_command_descriptors());
    descriptors.extend(crate::translation::TranslationAction::descriptors());
    descriptors.extend(crate::sync::command_descriptors());
    descriptors.extend([
        CommandDescriptor {
            name: "app.download_update".to_string(),
            title: "Download Update".to_string(),
            description: "Download and stage the available Zendia update".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "app.restart_to_update".to_string(),
            title: "Restart to Update".to_string(),
            description: "Apply the staged Zendia update and restart the browser".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "app.dismiss_update_prompt".to_string(),
            title: "Dismiss Update Prompt".to_string(),
            description: "Dismiss the current Zendia update prompt".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "profiles.open".to_string(),
            title: "Profiles".to_string(),
            description: "Switch to another profile, change one or make one".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "privacy.clear_history.open".to_string(),
            title: "Clear Recent History…".to_string(),
            description: "Open the Clear Recent History dialog to clear browsing history, cookies, cache, form data, or site settings".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "privacy.clear_data.close".to_string(),
            title: "Close Clear Recent History".to_string(),
            description: "Close the Clear Recent History dialog".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "privacy.clear_data.set_time_span".to_string(),
            title: "Set Clear History Time Range".to_string(),
            description: "Choose the time range in the Clear Recent History dialog".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "privacy.clear_data.toggle_item".to_string(),
            title: "Toggle Clear History Item".to_string(),
            description: "Check or uncheck a category in the Clear Recent History dialog".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "privacy.clear_data.confirm".to_string(),
            title: "Confirm Clear Recent History".to_string(),
            description: "Clear the selected browsing data categories or save shutdown clearing preferences".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "privacy.refresh_engine".to_string(),
            title: "Refresh Privacy Settings".to_string(),
            description: "Read current privacy, content blocking, DNS, and disk usage settings from the engine".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "privacy.set_gpc".to_string(),
            title: "Set Global Privacy Control".to_string(),
            description: "Tell websites not to sell or share your data (Global Privacy Control)".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "privacy.set_content_blocker".to_string(),
            title: "Set Built-In Content Blocker".to_string(),
            description: "Enable or disable Ladybird's built-in tracking and ad content blocker".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "privacy.set_content_blocker_for_site".to_string(),
            title: "Set Content Blocker Exception".to_string(),
            description: "Enable or disable the engine content blocker for a specific website".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "privacy.content_blocker.clear_exceptions".to_string(),
            title: "Clear Content Blocker Exceptions".to_string(),
            description: "Re-enable content blocking on all excepted websites".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "privacy.set_doh".to_string(),
            title: "Configure DNS over HTTPS".to_string(),
            description: "Configure encrypted DNS protection level, provider, or custom server".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "privacy.doh.exception_add".to_string(),
            title: "Add DNS Exception".to_string(),
            description: "Add a domain to the DNS over HTTPS exception list".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "privacy.doh.exception_remove".to_string(),
            title: "Remove DNS Exception".to_string(),
            description: "Remove a domain from the DNS over HTTPS exception list".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "privacy.cookie_exception.set".to_string(),
            title: "Set Cookie Exception".to_string(),
            description: "Allow or block cookies and site data for a website".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "privacy.cookie_exception.remove".to_string(),
            title: "Remove Cookie Exception".to_string(),
            description: "Remove a website from cookie and site data exceptions".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "privacy.cookie_exceptions.clear".to_string(),
            title: "Clear Cookie Exceptions".to_string(),
            description: "Remove all cookie and site data exceptions".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "privacy.set_https_only".to_string(),
            title: "Set HTTPS-Only Mode".to_string(),
            description: "Choose whether to upgrade browser-initiated HTTP navigations to HTTPS".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "privacy.https_only.exception_add".to_string(),
            title: "Add HTTPS-Only Exception".to_string(),
            description: "Allow a website to load over plain HTTP when HTTPS-Only Mode is on".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "privacy.https_only.exception_remove".to_string(),
            title: "Remove HTTPS-Only Exception".to_string(),
            description: "Remove a website from HTTPS-Only Mode exceptions".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "privacy.certificates.open".to_string(),
            title: "View Certificates".to_string(),
            description: "Open the trusted root CA certificates viewer".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "privacy.certificates.close".to_string(),
            title: "Close Certificates Viewer".to_string(),
            description: "Close the trusted root CA certificates viewer".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "profiles.close".to_string(),
            title: "Close Profiles".to_string(),
            description: "Close the Profiles panel".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "profiles.new".to_string(),
            title: "New Profile".to_string(),
            description: "Make a separate browser, with its own spaces, logins, extensions and settings".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "profiles.create".to_string(),
            title: "Create Profile".to_string(),
            description: "Make a profile and open it, or open the one that has this name".to_string(),
            arguments: vec![
                ArgumentSchema::new(
                    "name",
                    ArgumentType::String,
                    true,
                    "Its name. Without one it gets a number",
                ),
                ArgumentSchema::new("symbol", ArgumentType::String, false, PROFILE_SYMBOL_HELP),
                ArgumentSchema::new("colour", ArgumentType::String, false, PROFILE_COLOUR_HELP),
                ArgumentSchema::new(
                    "directory",
                    ArgumentType::String,
                    false,
                    "The folder to keep it in, instead of one of Zendia's own",
                ),
            ],
        },
        CommandDescriptor {
            name: "profiles.edit".to_string(),
            title: "Change Profile".to_string(),
            description: "Change a profile's name, symbol or colour".to_string(),
            arguments: vec![
                ArgumentSchema::new("profile_id", ArgumentType::String, true, "Profile identifier"),
                ArgumentSchema::new("name", ArgumentType::String, false, "Its new name"),
                ArgumentSchema::new("symbol", ArgumentType::String, false, PROFILE_SYMBOL_HELP),
                ArgumentSchema::new("colour", ArgumentType::String, false, PROFILE_COLOUR_HELP),
            ],
        },
        CommandDescriptor {
            name: "profiles.delete".to_string(),
            title: "Delete Profile".to_string(),
            description: "Close a profile's windows and delete it, with its files if asked to".to_string(),
            arguments: vec![
                ArgumentSchema::new("profile_id", ArgumentType::String, true, "Profile identifier"),
                ArgumentSchema::new(
                    "delete_files",
                    ArgumentType::Bool,
                    false,
                    "Delete profile directory on disk",
                ),
            ],
        },
        CommandDescriptor {
            name: "profiles.set_default".to_string(),
            title: "Set Default Profile".to_string(),
            description: "Make a profile the one that opens when Zendia starts".to_string(),
            arguments: vec![ArgumentSchema::new(
                "profile_id",
                ArgumentType::String,
                true,
                "Profile identifier",
            )],
        },
        CommandDescriptor {
            name: "profiles.set_ask_at_startup".to_string(),
            title: "Ask for a Profile at Startup".to_string(),
            description: "Choose whether Zendia asks which profile to open when it starts and none is open"
                .to_string(),
            arguments: vec![ArgumentSchema::new(
                "enabled",
                ArgumentType::Bool,
                true,
                "Whether to ask",
            )],
        },
        CommandDescriptor {
            name: "profiles.copy".to_string(),
            title: "Copy from Another Profile".to_string(),
            description: "Copy something into a new profile from the one it was made from".to_string(),
            arguments: vec![ArgumentSchema::new(
                "item",
                ArgumentType::String,
                true,
                "settings, extensions, bookmarks or passwords",
            )],
        },
        CommandDescriptor {
            name: "profiles.launch".to_string(),
            title: "Switch to Profile".to_string(),
            description: "Go to a profile's window, or open the profile if it has none".to_string(),
            arguments: vec![ArgumentSchema::new(
                "profile_id",
                ArgumentType::String,
                true,
                "Profile identifier",
            )],
        },
    ]);
    descriptors.push(CommandDescriptor {
        name: "shortcut.set".to_string(),
        title: "Change Keyboard Shortcut".to_string(),
        description: "Change, clear or restore one shortcut of the standard keymap.".to_string(),
        arguments: vec![
            ArgumentSchema::new("id", ArgumentType::String, true, "Shortcut id (command and arguments)"),
            ArgumentSchema::new(
                "keys",
                ArgumentType::String,
                false,
                "New keys separated by spaces; empty clears the shortcut; omitted restores the default",
            ),
        ],
    });
    for (name, title, description, arguments) in [
        (
            "search.engine_add",
            "Add Search Engine",
            "Add a search engine with a URL (%s for the terms) and a keyword.",
            vec![
                ArgumentSchema::new("name", ArgumentType::String, true, "Engine name"),
                ArgumentSchema::new(
                    "search_url",
                    ArgumentType::String,
                    true,
                    "URL with %s for the search terms",
                ),
                ArgumentSchema::new(
                    "keyword",
                    ArgumentType::String,
                    false,
                    "Keyword to type before the terms",
                ),
            ],
        ),
        (
            "search.engine_remove",
            "Remove Search Engine",
            "Remove a search engine from the list.",
            vec![ArgumentSchema::new("name", ArgumentType::String, true, "Engine name")],
        ),
        (
            "search.engine_set_keyword",
            "Set Search Engine Keyword",
            "Set the keyword that searches an engine from the address bar.",
            vec![
                ArgumentSchema::new("name", ArgumentType::String, true, "Engine name"),
                ArgumentSchema::new("keyword", ArgumentType::String, false, "Keyword; empty removes it"),
            ],
        ),
        (
            "search.engines_restore_defaults",
            "Restore Default Search Engines",
            "Bring back removed built-in search engines and their keywords.",
            Vec::new(),
        ),
    ] {
        descriptors.push(CommandDescriptor {
            name: name.to_string(),
            title: title.to_string(),
            description: description.to_string(),
            arguments,
        });
    }
    descriptors.push(CommandDescriptor {
        name: "shortcuts.restore_all".to_string(),
        title: "Restore Default Keyboard Shortcuts".to_string(),
        description: "Remove every custom keyboard shortcut.".to_string(),
        arguments: Vec::new(),
    });
    descriptors.extend(crate::reader::ReaderAction::descriptors());
    descriptors.extend(crate::background_tabs::command_descriptors());
    if !crate::captcha::captcha_subagent_allowed() {
        descriptors.retain(|d| !matches!(d.name.as_str(), "agent.summarize_captcha" | "agent.resume_captcha"));
    }
    descriptors
}

fn media_session_descriptor(name: &str, title: &str, description: &str) -> CommandDescriptor {
    CommandDescriptor {
        name: name.to_string(),
        title: title.to_string(),
        description: description.to_string(),
        arguments: vec![ArgumentSchema::new(
            "session_id",
            ArgumentType::Integer,
            true,
            "Media session",
        )],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The vim profile ported from the fork, shipped with the browser.
    const VIM_PROFILE: &str = include_str!("../../../Base/res/keyboard/vim.toml");

    /// Vim profile commands for phase 5's surfaces that have no implementation yet. Each one is a later feature;
    /// remove it here when it lands.
    const NOT_YET: &[&str] = &[];

    #[test]
    fn vim_profile_focus_commands_reach_typed_commands() {
        let namespaces = [
            "explorer.",
            "toolbar.",
            "window.",
            "picker.",
            "region.",
            "statusline.",
            "which_key.",
            "agent.",
        ];
        let mut missing = Vec::new();
        for line in VIM_PROFILE.lines() {
            let Some(name) = line
                .trim()
                .strip_prefix("command = \"")
                .and_then(|rest| rest.strip_suffix('"'))
            else {
                continue;
            };
            if !namespaces.iter().any(|prefix| name.starts_with(prefix)) || NOT_YET.contains(&name) {
                continue;
            }
            let parsed = Command::from_name_and_args(name, &[]);
            let typed = match parsed {
                Ok(Command::Custom { .. }) => false,
                Ok(_) => true,
                // A typed command that needs arguments the profile line gives separately still exists.
                Err(CommandError::InvalidArgument { .. }) => true,
                Err(_) => false,
            };
            if !typed && !missing.contains(&name) {
                missing.push(name);
            }
        }
        assert!(
            missing.is_empty(),
            "vim.toml commands with no typed command: {missing:?}"
        );
    }

    #[test]
    fn entering_focus_surfaces_uses_the_vim_profile_names() {
        assert_eq!(Command::ExplorerOpen.name(), "explorer.toggle");
        assert_eq!(Command::ToolbarFocusOpen.name(), "toolbar.open");
        assert_eq!(Command::WindowModeOpen.name(), "window.mode");
        assert_eq!(
            Command::from_name_and_args("explorer.open", &[]).unwrap(),
            Command::ExplorerActivate,
            "in the vim profile, explorer.open opens the item under the cursor"
        );
        assert_eq!(
            Command::from_name_and_args("window_mode.open", &[]).unwrap(),
            Command::WindowModeOpen
        );
    }
}
