/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Unified drag-and-drop coordinator across Zendia chrome, library, web pages, and OS windows.
//!
//! Owns:
//! - Process-wide channels forwarding incoming [`ExternalDndEvent`] and [`OutgoingDragStatus`] from `freya-winit`.
//! - [`FreyaPlatformDragBackend`] implementing [`zendia_browser_core::dnd::PlatformDragBackend`].
//! - Measured logical geometry registry ([`DropRects`]) for chrome drop targets (address bar, space icons, tab rows,
//!   folders, essentials, tab list, split edges, page panes, and drawers).
//! - Pure hit-testing ([`hit_test_drop_target`]) and Zen's 500 ms space-icon dwell switch.
//! - [`DragOverlayLayer`] rendering the Liquid Glass drag preview pill and drop insertion indicators at
//!   [`POPUP_OVERLAY_LEVEL`].

use crate::ui::core_view::CoreView;
use crate::ui::kit::{Icon, IconSize, surface_glass};
use crate::ui::liquid_glass::GlassVariant;
use crate::ui::page::page_area::drop_zone_label;
use crate::ui::page::surface_store::PageSurfaceContext;
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, ResolvedScheme, ThemeRole, use_theme};
use freya::prelude::*;
use freya_winit::dnd::{
    ExternalDndEvent, ExternalDndOfferKind, ExternalDndPayload, ExternalDndPhase, OutgoingDragActions,
    OutgoingDragPayload, OutgoingDragStatus,
};
use hub_protocol::{Web_DevicePixelPoint, Web_DragEvent_Type};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use zendia_browser_core::commands::Command;
use zendia_browser_core::dnd::{
    DND_SWITCH_SPACE_DELAY, DragActions, DragPayload, DropAskTarget, DropTarget, PlatformDragBackend,
    WebChatAttachHintKind, WireDragData, accepts_drop,
};
use zendia_browser_core::model::{ChatSiteId, FolderId, SpaceId, TabId, TabMoveTarget, WindowId};
use zendia_browser_core::split::{self, DropZone};
use zendia_browser_core::webchat::{
    AskKind, DROP_HINT_IDLE_HIDE_DELAY, DROP_HINT_LEAVE_HIDE_DELAY, drop_hint_files, drop_hint_image,
};

/// Width of the outer edge band of a page pane where file drops offer split-view instead of page drop.
const PAGE_FILE_SPLIT_RIM_PX: f32 = 44.0;
/// Pointer drag distance threshold in logical pixels before an item begins dragging.
pub const ITEM_DRAG_THRESHOLD_PX: f32 = 6.0;

// -----------------------------------------------------------------------------
// Process-wide channels from freya-winit -> BrowserRuntime -> per-window inbox
// -----------------------------------------------------------------------------

fn external_dnd_channel() -> &'static (
    async_channel::Sender<ExternalDndEvent>,
    async_channel::Receiver<ExternalDndEvent>,
) {
    static CH: OnceLock<(
        async_channel::Sender<ExternalDndEvent>,
        async_channel::Receiver<ExternalDndEvent>,
    )> = OnceLock::new();
    CH.get_or_init(async_channel::unbounded)
}

pub fn emit_external_dnd(event: ExternalDndEvent) {
    let _ = external_dnd_channel().0.try_send(event);
}

pub fn external_dnd_receiver() -> async_channel::Receiver<ExternalDndEvent> {
    external_dnd_channel().1.clone()
}

fn outgoing_status_channel() -> &'static (
    async_channel::Sender<OutgoingDragStatus>,
    async_channel::Receiver<OutgoingDragStatus>,
) {
    static CH: OnceLock<(
        async_channel::Sender<OutgoingDragStatus>,
        async_channel::Receiver<OutgoingDragStatus>,
    )> = OnceLock::new();
    CH.get_or_init(async_channel::unbounded)
}

pub fn emit_outgoing_drag_status(status: OutgoingDragStatus) {
    let _ = outgoing_status_channel().0.try_send(status);
}

pub fn outgoing_drag_status_receiver() -> async_channel::Receiver<OutgoingDragStatus> {
    outgoing_status_channel().1.clone()
}

// -----------------------------------------------------------------------------
// PlatformDragBackend implementation bridging BrowserCore -> freya-winit
// -----------------------------------------------------------------------------

fn map_drag_actions(actions: DragActions) -> OutgoingDragActions {
    match (actions.move_, actions.link) {
        (true, true) => OutgoingDragActions::CopyMoveLink,
        (true, false) => OutgoingDragActions::CopyMove,
        (false, true) => OutgoingDragActions::CopyLink,
        (false, false) => OutgoingDragActions::Copy,
    }
}

/// Live OS drag backend delegating outgoing file/link drags to `freya-winit` (X11 XDND / Wayland wl_data_device).
#[derive(Default)]
pub struct FreyaPlatformDragBackend;

impl PlatformDragBackend for FreyaPlatformDragBackend {
    fn start_drag(&self, _window_id: WindowId, data: WireDragData) -> bool {
        if data.entries.is_empty() {
            return false;
        }
        let payload = OutgoingDragPayload {
            mime_data: data.entries,
            actions: map_drag_actions(data.actions),
        };
        Platform::get().start_external_drag(Platform::window_id(), payload);
        true
    }

    fn update_pointer(&self, _window_id: WindowId, x: f64, y: f64) {
        Platform::get().update_external_drag_pointer(Platform::window_id(), x, y);
    }

    fn finish_drag(&self, _window_id: WindowId, cancel: bool) {
        Platform::get().finish_external_drag(Platform::window_id(), cancel);
    }
}

/// No-op backend for `zendia-gallery` and unit tests where no OS drag source should run.
#[derive(Default)]
pub struct NoopPlatformDragBackend;

impl PlatformDragBackend for NoopPlatformDragBackend {
    fn start_drag(&self, _window_id: WindowId, _data: WireDragData) -> bool {
        false
    }

    fn update_pointer(&self, _window_id: WindowId, _x: f64, _y: f64) {}

    fn finish_drag(&self, _window_id: WindowId, _cancel: bool) {}
}

// -----------------------------------------------------------------------------
// Geometry registry & pure hit testing
// -----------------------------------------------------------------------------

/// Logical window rectangle recorded from a component's `on_sized`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RectBounds {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl RectBounds {
    pub fn from_area(area: Area) -> Self {
        Self {
            x: area.min_x(),
            y: area.min_y(),
            width: area.width(),
            height: area.height(),
        }
    }

    pub fn contains(self, px: f32, py: f32) -> bool {
        self.width > 0.0
            && self.height > 0.0
            && px >= self.x
            && px <= self.x + self.width
            && py >= self.y
            && py <= self.y + self.height
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TabRowDropRect {
    pub bounds: RectBounds,
    pub space_id: SpaceId,
    /// Exact [`TabMoveTarget`] representing inserting just before this tab row.
    pub drop_target: TabMoveTarget,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PagePaneDropRect {
    pub tab_id: TabId,
    pub view_id: Option<u64>,
    pub bounds: RectBounds,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WebChatStageRect {
    pub bounds: RectBounds,
    pub site_id: Option<ChatSiteId>,
    pub site_name: String,
    pub view_id: Option<u64>,
}

/// Active attachment drop overlay hint shown over the Web Chat stage during file/image hover.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebChatDropHint {
    pub kind: WebChatAttachHintKind,
    pub site_name: String,
}

impl WebChatDropHint {
    pub fn label(&self) -> String {
        match self.kind {
            WebChatAttachHintKind::Files => drop_hint_files(&self.site_name),
            WebChatAttachHintKind::Image => drop_hint_image(&self.site_name),
        }
    }
}

#[derive(Default, Debug, Clone)]
pub struct DropRects {
    pub address_bar: Option<RectBounds>,
    pub space_icons: HashMap<SpaceId, RectBounds>,
    pub tab_rows: HashMap<TabId, TabRowDropRect>,
    pub folders: HashMap<FolderId, RectBounds>,
    pub essentials: Option<(RectBounds, usize)>,
    pub tab_list: Option<(RectBounds, SpaceId, usize)>,
    pub new_tab_row: Option<(RectBounds, SpaceId, usize)>,
    pub page_area: Option<RectBounds>,
    pub page_panes: Vec<PagePaneDropRect>,
    pub downloads_panel: Option<RectBounds>,
    pub agent_panel: Option<RectBounds>,
    pub webchat_panel: Option<RectBounds>,
    pub webchat_stage: Option<WebChatStageRect>,
    pub library_panel: Option<RectBounds>,
    pub bookmarks_panel: Option<RectBounds>,
    /// The rows of the agent's and web chat's drop actions cards, while they are shown.
    pub drop_actions: Vec<DropActionRect>,
    /// The web chat panel's site icons.
    pub webchat_site_icons: Vec<WebChatSiteIconRect>,
    /// Whether the floating Background Tabs modal overlay is currently open (shields underlying main-window targets).
    pub background_tabs_open: bool,
    /// Live mounted background tab page card bounds (accepts full-card `DropTarget::Page` with no split-edge rim).
    pub background_tab_pane: Option<PagePaneDropRect>,
    /// Blank (`about:newtab` / `about:blank`), sleeping, or empty Background Tabs stage bounds: `(bounds, selected_tab)`.
    pub background_tabs_stage: Option<(RectBounds, Option<TabId>)>,
    /// Floating URL bar inside Background Tabs: `(bounds, selected_tab)`.
    pub background_tabs_url_bar: Option<(RectBounds, Option<TabId>)>,
    /// Tab rows inside the Background Tabs side rail (`TabId -> bounds`).
    pub background_tab_rows: HashMap<TabId, RectBounds>,
}

/// Which panel a drop's action rows belong to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActionPanel {
    Agent,
    WebChat,
}

/// What a drop on one of a panel's action rows, or a web chat site's icon, does instead of a plain drop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DropAction {
    /// Send this web chat prompt about the drop at once (`summarize`, `explain`, …).
    Prompt(String),
    /// Add the drop to this web chat site's box (its icon in the panel's strip).
    Site(ChatSiteId),
    /// Add the drop to every web chat site's box.
    AllSites,
    /// Open dropped file(s) / URL(s) as new background tab(s) from the empty Background Tabs hub or URL bar.
    OpenBackgroundTabs,
    /// Load dropped file(s) / URL(s) directly in the selected background tab from the Background Tabs URL bar.
    LoadInBackgroundTab,
    /// Drop onto the Background Tabs stage card (blank/sleeping tab or external link over a live background tab).
    DropOnBackgroundStage,
}

/// A row of a panel's drop actions card, measured where it is drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct DropActionRect {
    pub panel: ActionPanel,
    pub action: DropAction,
    pub label: String,
    pub bounds: RectBounds,
}

/// A web chat site's icon in the panel's strip, measured where it is drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct WebChatSiteIconRect {
    pub site_id: ChatSiteId,
    pub site_name: String,
    pub bounds: RectBounds,
}

/// Resolved drop target plus visual highlight metrics for the active pointer coordinate.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedDropHit {
    pub target: DropTarget,
    pub highlight_rect: RectBounds,
    /// Horizontal drop-line Y coordinate when inserting into a vertical tab list.
    pub insertion_line_y: Option<f32>,
    /// Live Hub view ID when `target` is [`DropTarget::Page`].
    pub page_view_id: Option<u64>,
    /// Short human-readable action hint shown inside the floating drag preview pill.
    pub hint: String,
    /// An action row or site icon under the pointer: the drop does that instead of a plain drop.
    pub action: Option<DropAction>,
}

fn next_move_target(target: TabMoveTarget) -> TabMoveTarget {
    match target {
        TabMoveTarget::Essential { index } => TabMoveTarget::Essential { index: index + 1 },
        TabMoveTarget::Pinned { space_id, index } => TabMoveTarget::Pinned {
            space_id,
            index: index + 1,
        },
        TabMoveTarget::Folder { folder_id, index } => TabMoveTarget::Folder {
            folder_id,
            index: index + 1,
        },
        TabMoveTarget::Normal { space_id, index } => TabMoveTarget::Normal {
            space_id,
            index: index + 1,
        },
    }
}

/// For live tests: with `ZENDIA_TEST_DROP_LOG=<file>`, where drop action rows and web chat site icons are drawn is
/// appended to that file, one line each, so a test can aim a drag at them.
fn test_drop_log(line: &str) {
    static PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
    let Some(path) = PATH.get_or_init(|| std::env::var_os("ZENDIA_TEST_DROP_LOG").map(PathBuf::from)) else {
        return;
    };
    use std::io::Write as _;
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{line}");
    }
}

/// Makes an element drag out (an agent answer or code block as its text, the media card as its video): pressed and
/// moved past [`ITEM_DRAG_THRESHOLD_PX`], it starts a drag Zendia carries onto its targets (a page's text field, the
/// address bar, web chat, the agent) or out to other applications.
#[derive(Clone)]
pub struct DragSource {
    origin: State<Option<(f32, f32)>>,
    ctx: Option<DragContextState>,
    core: CoreView,
    page: Option<PageSurfaceContext>,
    payload: Rc<Option<DragPayload>>,
}

/// The [`DragSource`] for `text` (call it in render, like any hook); empty text drags nothing.
pub fn use_text_drag_source(text: String) -> DragSource {
    use_drag_source((!text.trim().is_empty()).then_some(DragPayload::Text { text }))
}

/// The [`DragSource`] for `payload` (call it in render, like any hook); `None` drags nothing.
pub fn use_drag_source(payload: Option<DragPayload>) -> DragSource {
    DragSource {
        origin: use_state(|| None::<(f32, f32)>),
        ctx: try_use_drag_context(),
        core: crate::ui::core_view::use_core(),
        page: try_consume_context::<PageSurfaceContext>(),
        payload: Rc::new(payload),
    }
}

impl DragSource {
    /// Gives `el` the handlers: a left press arms the drag (and stops there, so an enclosing source does not arm too),
    /// a move past the threshold starts it, a release disarms it.
    pub fn attach(&self, el: Rect) -> Rect {
        let mut origin = self.origin;
        let armed = self.payload.is_some();
        let ctx = self.ctx.clone();
        let core = self.core.clone();
        let page = self.page.clone();
        let payload = Rc::clone(&self.payload);
        let kind = self.payload.as_ref().as_ref().map(|p| p.icon_name()).unwrap_or("none");
        el.on_sized(move |e: Event<SizedEventData>| {
            test_drop_log(&format!(
                "source {kind} {} {} {} {}",
                e.area.min_x(),
                e.area.min_y(),
                e.area.width(),
                e.area.height()
            ));
        })
        .on_pointer_down(move |e: Event<PointerEventData>| {
            if armed && e.button() == Some(MouseButton::Left) {
                e.stop_propagation();
                origin.set(Some((e.global_location().x as f32, e.global_location().y as f32)));
            }
        })
        .on_global_pointer_move(move |e: Event<PointerEventData>| {
            let Some((ox, oy)) = *origin.peek() else {
                return;
            };
            let px = e.global_location().x as f32;
            let py = e.global_location().y as f32;
            if ((px - ox).powi(2) + (py - oy).powi(2)).sqrt() < ITEM_DRAG_THRESHOLD_PX {
                return;
            }
            origin.set(None);
            if let (Some(ctx), Some(payload)) = (ctx.as_ref(), payload.as_ref().as_ref()) {
                ctx.start_internal_drag(core.window_id(), payload.clone(), px, py, &core, page.as_ref());
            }
        })
        .on_global_pointer_up(move |_: Event<PointerEventData>| {
            if origin.peek().is_some() {
                origin.set(None);
            }
        })
    }
}

/// Drops `text` into the page of `view_id` at (`x`, `y`) in its CSS pixels, as a drop from another application would:
/// the page's own drop handler takes it, else the text field under the point does (off the UI thread).
fn drop_text_into_page(view_id: u64, text: String, x: f32, y: f32) {
    let rt = crate::runtime::runtime();
    let zoom = rt.hub_adapter.view_capabilities(view_id).zoom_level;
    let zoom = if zoom > 0.0 { zoom } else { 1.0 };
    let _ = std::thread::Builder::new()
        .name("zendia-page-drop-text".into())
        .spawn(move || {
            let _ = rt.hub_adapter.eval_automation_view_sync(
                view_id,
                zendia_automation::AutomationRequest::WebChatDropData {
                    site: String::new(),
                    text: Some(text),
                    urls: Vec::new(),
                    title: None,
                    x: Some((x / zoom) as f64),
                    y: Some((y / zoom) as f64),
                },
                std::time::Duration::from_secs(5),
            );
        });
}

/// What a drop that `hit` resolved to on the agent or web chat asks (`dnd.ask`): where, and which prompt (`None` adds
/// it unsent). `None` when the hit is elsewhere, or a plain drop there adds the payload as it is.
pub fn ask_for_hit(hit: &ResolvedDropHit, payload: &DragPayload) -> Option<(DropAskTarget, Option<String>)> {
    let prompt = match &hit.action {
        Some(DropAction::Prompt(id)) => Some(id.clone()),
        _ => None,
    };
    let plain_reads = hit.action.is_some() || drop_reads_content(payload);
    match &hit.target {
        DropTarget::AgentComposer if plain_reads => Some((DropAskTarget::Agent, prompt)),
        DropTarget::WebChat { site_id } => match &hit.action {
            Some(DropAction::Site(id)) => Some((
                DropAskTarget::WebChat {
                    site_id: Some(id.clone()),
                    all: false,
                },
                None,
            )),
            Some(DropAction::AllSites) => Some((
                DropAskTarget::WebChat {
                    site_id: None,
                    all: true,
                },
                None,
            )),
            _ if plain_reads => Some((
                DropAskTarget::WebChat {
                    site_id: site_id.clone(),
                    all: false,
                },
                prompt,
            )),
            _ => None,
        },
        _ => None,
    }
}

/// Whether a plain drop on the agent or web chat reads what it stands for (a tab's page, a link's page, a video's
/// frame) rather than adding it as it is.
pub fn drop_reads_content(payload: &DragPayload) -> bool {
    matches!(
        zendia_browser_core::dnd::drop_ask_kind(payload),
        Some(AskKind::Page | AskKind::Tabs | AskKind::Link | AskKind::Video)
    )
}

/// What a plain drop on a web chat site does, for the drag pill and the panel's drop card.
pub fn webchat_drop_hint(payload: &DragPayload, site_name: &str) -> String {
    match (
        payload.webchat_attach_kind(),
        zendia_browser_core::dnd::drop_ask_kind(payload),
    ) {
        (Some(WebChatAttachHintKind::Files), _) => drop_hint_files(site_name),
        (Some(WebChatAttachHintKind::Image), _) => drop_hint_image(site_name),
        (None, Some(AskKind::Page)) => format!("Add the page to {site_name}"),
        (None, Some(AskKind::Tabs)) => format!("Add the pages to {site_name}"),
        (None, Some(AskKind::Link)) => format!("Add the linked page to {site_name}"),
        (None, Some(AskKind::Video)) => format!("Add the frame to {site_name}"),
        _ => format!("Drop in {site_name}"),
    }
}

/// What a plain drop on the agent panel does, for the drag pill.
pub fn agent_drop_hint(payload: &DragPayload) -> &'static str {
    match zendia_browser_core::dnd::drop_ask_kind(payload) {
        Some(AskKind::Page) if matches!(payload, DragPayload::Tabs { .. }) => "Mention this tab",
        Some(AskKind::Tabs) => "Mention these tabs",
        Some(AskKind::Page) => "Attach the page",
        Some(AskKind::Link) => "Attach the linked page",
        Some(AskKind::Video) => "Attach the frame",
        Some(AskKind::Image) => "Attach to agent",
        _ if payload.webchat_attach_kind().is_some() => "Attach to agent",
        _ => "Add to message",
    }
}

/// Pure hit-test resolving `(px, py)` against all registered drop target rectangles.
pub fn hit_test_drop_target(
    px: f32,
    py: f32,
    payload: &DragPayload,
    rects: &DropRects,
    active_space: Option<SpaceId>,
    space_names: &HashMap<SpaceId, String>,
    library_open: bool,
) -> Option<ResolvedDropHit> {
    // 0. Open Background Tabs modal overlay shields the entire underlying browser window.
    if rects.background_tabs_open {
        // 0a. Floating URL bar inside Background Tabs -> navigate selected background tab (never main active tab).
        if let Some((r, selected_tab)) = rects.background_tabs_url_bar
            && r.contains(px, py)
        {
            if !matches!(payload, DragPayload::Tabs { .. }) {
                if let Some(tab_id) = selected_tab {
                    let target = DropTarget::Tab { tab_id };
                    if accepts_drop(&target, payload) {
                        let count = payload.local_paths().len();
                        let hint = if count > 1 {
                            format!("Open {count} files in Background Tabs")
                        } else if count == 1 {
                            "Open file in this background tab".to_string()
                        } else {
                            "Open in this background tab".to_string()
                        };
                        return Some(ResolvedDropHit {
                            target,
                            highlight_rect: r,
                            insertion_line_y: None,
                            page_view_id: None,
                            action: Some(DropAction::LoadInBackgroundTab),
                            hint,
                        });
                    }
                } else if payload.extract_address_bar_input(true).is_some() {
                    let count = payload.local_paths().len();
                    let hint = if count > 1 {
                        format!("Open {count} files in Background Tabs")
                    } else if count == 1 {
                        "Open file in Background Tabs".to_string()
                    } else {
                        "Open in Background Tabs".to_string()
                    };
                    return Some(ResolvedDropHit {
                        target: DropTarget::AddressBar,
                        highlight_rect: r,
                        insertion_line_y: None,
                        page_view_id: None,
                        action: Some(DropAction::OpenBackgroundTabs),
                        hint,
                    });
                }
            }
            return None;
        }

        // 0b. Tab rows in the Background Tabs side rail -> upload files to that tab or load URL in it.
        for (&tab_id, &r) in &rects.background_tab_rows {
            if !r.contains(px, py) {
                continue;
            }
            if matches!(payload, DragPayload::Tabs { .. }) {
                return None;
            }
            let target = DropTarget::Tab { tab_id };
            if accepts_drop(&target, payload) {
                let hint = if !payload.local_paths().is_empty() {
                    "Upload to this background tab"
                } else {
                    "Open in this background tab"
                };
                return Some(ResolvedDropHit {
                    target,
                    highlight_rect: r,
                    insertion_line_y: None,
                    page_view_id: None,
                    action: None,
                    hint: hint.to_string(),
                });
            }
            return None;
        }

        // 0c. Live Background Tab page card -> full-card `DropTarget::Page` with no split-edge rim.
        if let Some(pane) = rects.background_tab_pane
            && pane.bounds.contains(px, py)
        {
            let has_local_files = !payload.local_paths().is_empty();
            let has_raw_image = matches!(payload, DragPayload::Image { bytes: Some(bytes), .. } if !bytes.is_empty());
            let is_text = matches!(payload, DragPayload::Text { .. });
            let drops_into_page = has_local_files || has_raw_image || is_text;

            if drops_into_page {
                let page_target = DropTarget::Page { tab_id: pane.tab_id };
                if accepts_drop(&page_target, payload) {
                    let count = payload.local_paths().len();
                    let hint = if is_text {
                        "Drop into the page".to_string()
                    } else if has_raw_image && count == 0 {
                        "Drop image on page".to_string()
                    } else if count > 1 {
                        format!("Drop {count} files on page")
                    } else {
                        "Drop file on page".to_string()
                    };
                    return Some(ResolvedDropHit {
                        target: page_target,
                        highlight_rect: pane.bounds,
                        insertion_line_y: None,
                        page_view_id: pane.view_id,
                        action: None,
                        hint,
                    });
                }
            } else if !matches!(payload, DragPayload::Tabs { .. }) {
                let target = DropTarget::Tab { tab_id: pane.tab_id };
                if accepts_drop(&target, payload) {
                    return Some(ResolvedDropHit {
                        target,
                        highlight_rect: pane.bounds,
                        insertion_line_y: None,
                        page_view_id: pane.view_id,
                        action: Some(DropAction::DropOnBackgroundStage),
                        hint: "Open in this background tab".to_string(),
                    });
                }
            }
            return None;
        }

        // 0d. Blank (`about:newtab` / `about:blank`), sleeping, or empty Background Tabs stage.
        if let Some((r, selected_tab)) = rects.background_tabs_stage
            && r.contains(px, py)
        {
            if !matches!(payload, DragPayload::Tabs { .. }) {
                if let Some(tab_id) = selected_tab {
                    let target = DropTarget::Tab { tab_id };
                    if accepts_drop(&target, payload) {
                        let count = payload.local_paths().len();
                        let hint = if count > 1 {
                            format!("Open {count} files in Background Tabs")
                        } else if count == 1 {
                            "Open file in this background tab".to_string()
                        } else {
                            "Open in this background tab".to_string()
                        };
                        return Some(ResolvedDropHit {
                            target,
                            highlight_rect: r,
                            insertion_line_y: None,
                            page_view_id: None,
                            action: Some(DropAction::DropOnBackgroundStage),
                            hint,
                        });
                    }
                } else if payload.extract_address_bar_input(true).is_some() {
                    let count = payload.local_paths().len();
                    let hint = if count > 1 {
                        format!("Open {count} files in Background Tabs")
                    } else if count == 1 {
                        "Open file in Background Tabs".to_string()
                    } else {
                        "Open in Background Tabs".to_string()
                    };
                    return Some(ResolvedDropHit {
                        target: DropTarget::AddressBar,
                        highlight_rect: r,
                        insertion_line_y: None,
                        page_view_id: None,
                        action: Some(DropAction::OpenBackgroundTabs),
                        hint,
                    });
                }
            }
            return None;
        }

        // Everything else inside the open Background Tabs overlay shields the hidden main window underneath.
        return None;
    }

    // 1. Address bar (top toolbar or single-toolbar sidebar).
    if let Some(r) = rects.address_bar
        && r.contains(px, py)
        && accepts_drop(&DropTarget::AddressBar, payload)
    {
        return Some(ResolvedDropHit {
            target: DropTarget::AddressBar,
            highlight_rect: r,
            insertion_line_y: None,
            page_view_id: None,
            action: None,
            hint: if matches!(payload, DragPayload::Image { url: Some(u), .. } if u.starts_with("http")) {
                "Search with this image"
            } else {
                "Navigate or search"
            }
            .to_string(),
        });
    }

    // 2. Downloads library drop surface (when Library -> Downloads is open).
    if library_open
        && let Some(r) = rects.downloads_panel
        && r.contains(px, py)
        && accepts_drop(&DropTarget::DownloadsLibrary, payload)
    {
        return Some(ResolvedDropHit {
            target: DropTarget::DownloadsLibrary,
            highlight_rect: r,
            insertion_line_y: None,
            page_view_id: None,
            action: None,
            hint: "Add to downloads".to_string(),
        });
    }

    // 2b. A drop actions card's row (over the agent or web chat panel): send that prompt, or add to every site.
    if let Some(row) = rects.drop_actions.iter().find(|row| row.bounds.contains(px, py)) {
        let target = match row.panel {
            ActionPanel::Agent => DropTarget::AgentComposer,
            ActionPanel::WebChat => DropTarget::WebChat {
                site_id: rects.webchat_stage.as_ref().and_then(|s| s.site_id.clone()),
            },
        };
        let fits = accepts_drop(&target, payload)
            && match &row.action {
                DropAction::Prompt(id) => zendia_browser_core::dnd::drop_ask_kind(payload)
                    .is_some_and(|kind| zendia_browser_core::dnd::drop_quick_actions(kind).contains(&id.as_str())),
                DropAction::Site(_) | DropAction::AllSites => true,
                DropAction::OpenBackgroundTabs
                | DropAction::LoadInBackgroundTab
                | DropAction::DropOnBackgroundStage => false,
            };
        if fits {
            return Some(ResolvedDropHit {
                target,
                highlight_rect: row.bounds,
                insertion_line_y: None,
                page_view_id: None,
                hint: row.label.clone(),
                action: Some(row.action.clone()),
            });
        }
    }

    // 2c. A web chat site's icon: add the drop to that site's box.
    if let Some(icon) = rects
        .webchat_site_icons
        .iter()
        .find(|icon| icon.bounds.contains(px, py))
    {
        let target = DropTarget::WebChat {
            site_id: Some(icon.site_id.clone()),
        };
        if accepts_drop(&target, payload) {
            return Some(ResolvedDropHit {
                target,
                highlight_rect: icon.bounds,
                insertion_line_y: None,
                page_view_id: None,
                hint: format!("Add to {}", icon.site_name),
                action: Some(DropAction::Site(icon.site_id.clone())),
            });
        }
    }

    // 3. Agent composer panel.
    if let Some(r) = rects.agent_panel
        && r.contains(px, py)
        && accepts_drop(&DropTarget::AgentComposer, payload)
    {
        return Some(ResolvedDropHit {
            target: DropTarget::AgentComposer,
            highlight_rect: r,
            insertion_line_y: None,
            page_view_id: None,
            action: None,
            hint: agent_drop_hint(payload).to_string(),
        });
    }

    // 3b. Web Chat panel stage (attaches files/images; lets text/links fall through to the chat site).
    if let Some(ref stage) = rects.webchat_stage
        && stage.bounds.contains(px, py)
    {
        let target = DropTarget::WebChat {
            site_id: stage.site_id.clone(),
        };
        if accepts_drop(&target, payload) {
            let hint = webchat_drop_hint(payload, &stage.site_name);
            return Some(ResolvedDropHit {
                target,
                highlight_rect: stage.bounds,
                insertion_line_y: None,
                page_view_id: stage.view_id,
                action: None,
                hint,
            });
        }
        return None;
    }
    // Web Chat panel header/strip shields underlying tabs when floating or sliding over the page.
    if let Some(r) = rects.webchat_panel
        && r.contains(px, py)
    {
        return None;
    }

    // 4. Space switcher icons (with 500 ms dwell switch handled by DragContextState).
    let mut matched_space: Option<(SpaceId, RectBounds)> = None;
    for (&space_id, &r) in &rects.space_icons {
        if r.contains(px, py) && space_names.contains_key(&space_id) {
            matched_space = Some((space_id, r));
            break;
        }
    }
    if let Some((space_id, r)) = matched_space {
        let target = DropTarget::SpaceIcon { space_id };
        if accepts_drop(&target, payload) {
            let name = space_names.get(&space_id).map(|s| s.as_str()).unwrap_or("space");
            return Some(ResolvedDropHit {
                target,
                highlight_rect: r,
                insertion_line_y: None,
                page_view_id: None,
                action: None,
                hint: format!("Open in {name}"),
            });
        }
    }

    // 5. Individual tab rows (Firefox 25% before / 50% load-in-tab / 25% after rule).
    for (&tab_id, entry) in &rects.tab_rows {
        if let Some(active) = active_space
            && entry.space_id != active
        {
            continue;
        }
        let r = entry.bounds;
        if !r.contains(px, py) {
            continue;
        }
        let frac = (py - r.y) / r.height.max(1.0);
        if frac < 0.25 {
            let target = DropTarget::TabList {
                target: entry.drop_target,
            };
            if accepts_drop(&target, payload) {
                return Some(ResolvedDropHit {
                    target,
                    highlight_rect: r,
                    insertion_line_y: Some(r.y),
                    page_view_id: None,
                    action: None,
                    hint: "Open new tab here".to_string(),
                });
            }
        } else if frac > 0.75 {
            let target = DropTarget::TabList {
                target: next_move_target(entry.drop_target),
            };
            if accepts_drop(&target, payload) {
                return Some(ResolvedDropHit {
                    target,
                    highlight_rect: r,
                    insertion_line_y: Some(r.y + r.height),
                    page_view_id: None,
                    action: None,
                    hint: "Open new tab here".to_string(),
                });
            }
        }
        let target = DropTarget::Tab { tab_id };
        if accepts_drop(&target, payload) {
            let hint = if matches!(payload, DragPayload::Tabs { .. }) {
                "Group into folder"
            } else if !payload.local_paths().is_empty() {
                "Upload to this page"
            } else {
                "Load in tab"
            };
            return Some(ResolvedDropHit {
                target,
                highlight_rect: r,
                insertion_line_y: None,
                page_view_id: None,
                action: None,
                hint: hint.to_string(),
            });
        }
    }

    // 6. Folder headers.
    for (&folder_id, &r) in &rects.folders {
        if r.contains(px, py) {
            let target = DropTarget::Folder { folder_id };
            if accepts_drop(&target, payload) {
                return Some(ResolvedDropHit {
                    target,
                    highlight_rect: r,
                    insertion_line_y: None,
                    page_view_id: None,
                    action: None,
                    hint: "Open in folder".to_string(),
                });
            }
        }
    }

    // 7. Essentials grid.
    if let Some((r, count)) = rects.essentials
        && r.contains(px, py)
    {
        let target = DropTarget::Essentials { index: count };
        if accepts_drop(&target, payload) {
            return Some(ResolvedDropHit {
                target,
                highlight_rect: r,
                insertion_line_y: None,
                page_view_id: None,
                action: None,
                hint: "Add to Essentials".to_string(),
            });
        }
    }

    // 8. New Tab row & remaining TabList strip.
    if let Some((r, space_id, count)) = rects.new_tab_row
        && r.contains(px, py)
    {
        let target = DropTarget::TabList {
            target: TabMoveTarget::Normal {
                space_id: Some(space_id),
                index: count,
            },
        };
        if accepts_drop(&target, payload) {
            return Some(ResolvedDropHit {
                target,
                highlight_rect: r,
                insertion_line_y: Some(r.y),
                page_view_id: None,
                action: None,
                hint: "Open in new tab".to_string(),
            });
        }
    }
    if let Some((r, space_id, count)) = rects.tab_list
        && r.contains(px, py)
    {
        let target = DropTarget::TabList {
            target: TabMoveTarget::Normal {
                space_id: Some(space_id),
                index: count,
            },
        };
        if accepts_drop(&target, payload) {
            let bottom_of_tabs = rects
                .tab_rows
                .values()
                .filter(|t| t.space_id == space_id)
                .map(|t| t.bounds.y + t.bounds.height)
                .fold(r.y + 4.0, f32::max)
                .min(r.y + r.height - 4.0);
            return Some(ResolvedDropHit {
                target,
                highlight_rect: r,
                insertion_line_y: Some(bottom_of_tabs),
                page_view_id: None,
                action: None,
                hint: "Open in new tab".to_string(),
            });
        }
    }

    // 9. Open Library drawer shields the web page behind it.
    if library_open
        && let Some(r) = rects.library_panel
        && r.contains(px, py)
    {
        return None;
    }

    // 10. Page panes: split edges vs page file drop interior.
    let has_local_files = !payload.local_paths().is_empty();
    let has_raw_image = matches!(payload, DragPayload::Image { bytes: Some(bytes), .. } if !bytes.is_empty());
    // Text drops into the page like files do (into the field under the pointer); its rim still splits.
    let is_text = matches!(payload, DragPayload::Text { .. });
    let drops_into_page = has_local_files || has_raw_image || is_text;
    for pane in &rects.page_panes {
        let r = pane.bounds;
        if !r.contains(px, py) {
            continue;
        }
        let rel_x = ((px - r.x) / r.width.max(1.0)).clamp(0.0, 1.0);
        let rel_y = ((py - r.y) / r.height.max(1.0)).clamp(0.0, 1.0);
        let zone = split::drop_zone_at(rel_x, rel_y);

        if drops_into_page {
            let near_edge = (px - r.x) <= PAGE_FILE_SPLIT_RIM_PX
                || (r.x + r.width - px) <= PAGE_FILE_SPLIT_RIM_PX
                || (py - r.y) <= PAGE_FILE_SPLIT_RIM_PX
                || (r.y + r.height - py) <= PAGE_FILE_SPLIT_RIM_PX;
            if near_edge {
                let target = DropTarget::SplitEdge {
                    target_tab_id: pane.tab_id,
                    zone,
                };
                if accepts_drop(&target, payload) {
                    return Some(ResolvedDropHit {
                        target,
                        highlight_rect: r,
                        insertion_line_y: None,
                        page_view_id: pane.view_id,
                        action: None,
                        hint: drop_zone_label(zone).to_string(),
                    });
                }
            }
            let page_target = DropTarget::Page { tab_id: pane.tab_id };
            if accepts_drop(&page_target, payload) {
                let count = payload.local_paths().len();
                let hint = if is_text {
                    "Drop into the page".to_string()
                } else if has_raw_image && count == 0 {
                    "Drop image on page".to_string()
                } else if count > 1 {
                    format!("Drop {count} files on page")
                } else {
                    "Drop file on page".to_string()
                };
                return Some(ResolvedDropHit {
                    target: page_target,
                    highlight_rect: r,
                    insertion_line_y: None,
                    page_view_id: pane.view_id,
                    action: None,
                    hint,
                });
            }
        } else {
            let target = DropTarget::SplitEdge {
                target_tab_id: pane.tab_id,
                zone,
            };
            if accepts_drop(&target, payload) {
                return Some(ResolvedDropHit {
                    target,
                    highlight_rect: r,
                    insertion_line_y: None,
                    page_view_id: pane.view_id,
                    action: None,
                    hint: drop_zone_label(zone).to_string(),
                });
            }
        }
    }

    None
}

// -----------------------------------------------------------------------------
// Active drag session & reactive Freya context
// -----------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragSourceOrigin {
    Internal,
    External,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ActiveDragSession {
    pub source: DragSourceOrigin,
    pub payload: DragPayload,
    pub extra_urls: Vec<String>,
    pub is_pending_external: bool,
    pub pointer_x: f32,
    pub pointer_y: f32,
    pub hovered: Option<ResolvedDropHit>,
    pub external_target_accepted: bool,
    pub outside_source_window: bool,
    pub is_gallery_preview: bool,
    /// Optional Hub view ID when a drag started inside a web page (used to guard self-drop on Web Chat).
    pub source_view_id: Option<u64>,
    /// Where the compositor last saw this drag (Wayland), when it reports it as a drag over our own window: the drag
    /// is Zendia's own, so it stays inside the window and the target's status is ours, not another application's.
    pub inside_by_compositor: bool,
}

/// Where a drop on the agent panel lands: the composer's text and its staged files, and how a dropped image becomes
/// a file (fetched with its page's credentials, off the UI thread).
#[derive(Clone)]
pub struct AgentDropSink {
    pub composer_text: State<String>,
    pub staged: State<Vec<zendia_browser_core::agent::InstructionAttachment>>,
    pub attach_image: Rc<dyn Fn(zendia_browser_core::webchat::WebChatImageAttachment)>,
}

#[derive(Clone)]
pub struct DragContextState {
    pub session: State<Option<ActiveDragSession>>,
    rects: Rc<RefCell<DropRects>>,
    backend: Arc<dyn PlatformDragBackend>,
    space_dwell_target: State<Option<SpaceId>>,
    space_dwell_seq: State<u64>,
    webchat_hint: State<Option<WebChatDropHint>>,
    webchat_hint_seq: State<u64>,
    library_open_flag: Rc<RefCell<bool>>,
    /// Where the pointer was last seen in the window, so a drag the engine reports (from a page) starts there.
    last_pointer: Rc<std::cell::Cell<(f32, f32)>>,
    agent_sink: Rc<RefCell<Option<AgentDropSink>>>,
    /// Counts drags started, so a deferred end only ends the drag it was meant for.
    drag_seq: Rc<std::cell::Cell<u64>>,
    /// Whether the window's primary button is down: the engine reports a page's drag a moment after it starts, and a
    /// drag reported after the release must not start then.
    primary_held: Rc<std::cell::Cell<bool>>,
    /// Whether that press was on the page, where it may be selecting text or about to drag something.
    page_held: Rc<std::cell::Cell<bool>>,
    /// A drag a page runs by itself, with nothing Zendia can carry (its view): only that page can take its drop.
    page_only_drag: Rc<std::cell::Cell<Option<u64>>>,
    /// A sidebar tab drag over the agent or web chat panel (the sidebar runs that drag itself): what it would do.
    tab_panel_hover: State<Option<(DragPayload, ResolvedDropHit)>>,
    /// When an external file drop on the agent was already taken by an action row, so the panel's own file drop
    /// handler (Freya's `on_file_drop`, which fires for the same drop) leaves it.
    agent_file_drop_taken: Rc<std::cell::Cell<Option<std::time::Instant>>>,
}

impl PartialEq for DragContextState {
    fn eq(&self, other: &Self) -> bool {
        self.session == other.session && Rc::ptr_eq(&self.rects, &other.rects)
    }
}

pub fn use_provide_drag_context(use_live_backend: bool) -> DragContextState {
    let session = use_state(|| None::<ActiveDragSession>);
    let rects = use_hook(|| Rc::new(RefCell::new(DropRects::default())));
    let backend: Arc<dyn PlatformDragBackend> = use_hook(|| {
        if use_live_backend {
            Arc::new(FreyaPlatformDragBackend) as Arc<dyn PlatformDragBackend>
        } else {
            Arc::new(NoopPlatformDragBackend) as Arc<dyn PlatformDragBackend>
        }
    });
    let space_dwell_target = use_state(|| None::<SpaceId>);
    let space_dwell_seq = use_state(|| 0u64);
    let webchat_hint = use_state(|| None::<WebChatDropHint>);
    let webchat_hint_seq = use_state(|| 0u64);
    let library_open_flag = use_hook(|| Rc::new(RefCell::new(false)));
    let last_pointer = use_hook(|| Rc::new(std::cell::Cell::new((0.0f32, 0.0f32))));
    let agent_sink = use_hook(|| Rc::new(RefCell::new(None::<AgentDropSink>)));
    let drag_seq = use_hook(|| Rc::new(std::cell::Cell::new(0u64)));
    let primary_held = use_hook(|| Rc::new(std::cell::Cell::new(false)));
    let page_held = use_hook(|| Rc::new(std::cell::Cell::new(false)));
    let page_only_drag = use_hook(|| Rc::new(std::cell::Cell::new(None::<u64>)));
    let tab_panel_hover = use_state(|| None::<(DragPayload, ResolvedDropHit)>);
    let agent_file_drop_taken = use_hook(|| Rc::new(std::cell::Cell::new(None::<std::time::Instant>)));

    let state = DragContextState {
        session,
        rects,
        backend,
        space_dwell_target,
        space_dwell_seq,
        webchat_hint,
        webchat_hint_seq,
        library_open_flag,
        last_pointer,
        agent_sink,
        drag_seq,
        primary_held,
        page_held,
        page_only_drag,
        tab_panel_hover,
        agent_file_drop_taken,
    };
    provide_context(state.clone());
    state
}

pub fn try_use_drag_context() -> Option<DragContextState> {
    try_consume_context::<DragContextState>()
}

impl DragContextState {
    // -- Geometry registration ------------------------------------------------

    /// Records the rows of `panel`'s drop actions card (replacing its earlier rows).
    pub fn register_drop_actions(&self, panel: ActionPanel, rows: Vec<DropActionRect>) {
        let mut rects = self.rects.borrow_mut();
        rects.drop_actions.retain(|row| row.panel != panel);
        rects.drop_actions.extend(rows);
    }

    /// Records one row of `panel`'s drop actions card, measured where it is drawn.
    pub fn register_drop_action(&self, row: DropActionRect) {
        test_drop_log(&format!(
            "row {:?} {:?} {} {} {} {}",
            row.panel, row.action, row.bounds.x, row.bounds.y, row.bounds.width, row.bounds.height
        ));
        let mut rects = self.rects.borrow_mut();
        rects
            .drop_actions
            .retain(|r| !(r.panel == row.panel && r.action == row.action));
        rects.drop_actions.push(row);
    }

    /// Forgets `panel`'s drop actions card (it is gone).
    pub fn clear_drop_actions(&self, panel: ActionPanel) {
        self.rects.borrow_mut().drop_actions.retain(|row| row.panel != panel);
    }

    /// Records where one web chat site's icon is (`None` bounds: it is gone).
    pub fn register_webchat_site_icon(&self, site_id: ChatSiteId, site_name: String, bounds: Option<RectBounds>) {
        if let Some(b) = bounds {
            test_drop_log(&format!("site {} {} {} {} {}", site_id.0, b.x, b.y, b.width, b.height));
        }
        let mut rects = self.rects.borrow_mut();
        rects.webchat_site_icons.retain(|icon| icon.site_id != site_id);
        if let Some(bounds) = bounds {
            rects.webchat_site_icons.push(WebChatSiteIconRect {
                site_id,
                site_name,
                bounds,
            });
        }
    }

    /// What a drag over `panel` would do there, for its drop overlay: a drag running now (from a page, Zendia's UI
    /// or another application) or a sidebar tab drag. Reactive.
    pub fn panel_hover(&self, panel: ActionPanel) -> Option<(DragPayload, ResolvedDropHit)> {
        let on_panel = |hit: &ResolvedDropHit| match panel {
            ActionPanel::Agent => matches!(hit.target, DropTarget::AgentComposer),
            ActionPanel::WebChat => {
                matches!(hit.target, DropTarget::WebChat { .. }) && !matches!(hit.action, Some(DropAction::Site(_)))
            }
        };
        if let Some(session) = self.session.read().as_ref()
            && !session.outside_source_window
            && let Some(hit) = session.hovered.as_ref()
            && on_panel(hit)
        {
            return Some((session.payload.clone(), hit.clone()));
        }
        self.tab_panel_hover
            .read()
            .as_ref()
            .filter(|(_, hit)| on_panel(hit))
            .cloned()
    }

    /// A sidebar tab drag moved to (`px`, `py`): over the agent or web chat panel (or an action row, or a site icon)
    /// it would ask there. Returns what it would do.
    pub fn update_tab_panel_hover(
        &self,
        px: f32,
        py: f32,
        tab_ids: Vec<TabId>,
        core: &CoreView,
    ) -> Option<ResolvedDropHit> {
        let payload = DragPayload::Tabs { tab_ids };
        let hit = self
            .compute_hit(px, py, &payload, None, core)
            .filter(|hit| matches!(hit.target, DropTarget::AgentComposer | DropTarget::WebChat { .. }));
        let next = hit.clone().map(|hit| (payload, hit));
        let mut hover = self.tab_panel_hover;
        if *hover.peek() != next {
            hover.set(next);
        }
        hit
    }

    /// Ends a sidebar tab drag's panel hover.
    pub fn clear_tab_panel_hover(&self) {
        let mut hover = self.tab_panel_hover;
        hover.set_if_modified(None);
    }

    /// The web chat site whose icon a drag is over (it lights up). Reactive.
    pub fn hovered_webchat_site(&self) -> Option<ChatSiteId> {
        let site_of = |hit: &ResolvedDropHit| match &hit.action {
            Some(DropAction::Site(id)) => Some(id.clone()),
            _ => None,
        };
        if let Some(session) = self.session.read().as_ref()
            && let Some(id) = session.hovered.as_ref().and_then(site_of)
        {
            return Some(id);
        }
        self.tab_panel_hover.read().as_ref().and_then(|(_, hit)| site_of(hit))
    }

    /// Whether an external file drop on the agent was just taken by an action row (so its file handler skips it).
    pub fn agent_file_drop_taken(&self) -> bool {
        self.agent_file_drop_taken
            .get()
            .is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(1500))
    }

    /// Connects drops on the agent panel to its composer.
    pub fn set_agent_sink(&self, sink: AgentDropSink) {
        *self.agent_sink.borrow_mut() = Some(sink);
    }

    pub fn set_library_open(&self, open: bool) {
        *self.library_open_flag.borrow_mut() = open;
    }

    pub fn rects_snapshot(&self) -> DropRects {
        self.rects.borrow().clone()
    }

    pub fn register_address_bar(&self, rect: RectBounds) {
        self.rects.borrow_mut().address_bar = Some(rect);
    }

    pub fn clear_address_bar(&self) {
        self.rects.borrow_mut().address_bar = None;
    }

    pub fn register_space_icon(&self, space_id: SpaceId, rect: RectBounds) {
        self.rects.borrow_mut().space_icons.insert(space_id, rect);
    }

    pub fn unregister_space_icon(&self, space_id: SpaceId) {
        self.rects.borrow_mut().space_icons.remove(&space_id);
    }

    pub fn register_tab_row(&self, tab_id: TabId, entry: TabRowDropRect) {
        self.rects.borrow_mut().tab_rows.insert(tab_id, entry);
    }

    pub fn unregister_tab_row(&self, tab_id: TabId) {
        self.rects.borrow_mut().tab_rows.remove(&tab_id);
    }

    pub fn register_folder(&self, folder_id: FolderId, rect: RectBounds) {
        self.rects.borrow_mut().folders.insert(folder_id, rect);
    }

    pub fn unregister_folder(&self, folder_id: FolderId) {
        self.rects.borrow_mut().folders.remove(&folder_id);
    }

    pub fn register_essentials(&self, rect: RectBounds, count: usize) {
        self.rects.borrow_mut().essentials = Some((rect, count));
    }

    pub fn register_tab_list(&self, rect: RectBounds, space_id: SpaceId, unpinned_count: usize) {
        self.rects.borrow_mut().tab_list = Some((rect, space_id, unpinned_count));
    }

    pub fn register_new_tab_row(&self, rect: RectBounds, space_id: SpaceId, unpinned_count: usize) {
        self.rects.borrow_mut().new_tab_row = Some((rect, space_id, unpinned_count));
    }

    pub fn update_tab_list_meta(&self, space_id: SpaceId, unpinned_count: usize) {
        let mut rects = self.rects.borrow_mut();
        if let Some((_, sid, count)) = rects.tab_list.as_mut() {
            *sid = space_id;
            *count = unpinned_count;
        }
        if let Some((_, sid, count)) = rects.new_tab_row.as_mut() {
            *sid = space_id;
            *count = unpinned_count;
        }
    }

    pub fn register_page_area(&self, rect: RectBounds, panes: Vec<PagePaneDropRect>) {
        let mut rects = self.rects.borrow_mut();
        rects.page_area = Some(rect);
        rects.page_panes = panes;
    }

    pub fn register_downloads_panel(&self, rect: Option<RectBounds>) {
        self.rects.borrow_mut().downloads_panel = rect;
    }

    pub fn register_agent_panel(&self, rect: Option<RectBounds>) {
        self.rects.borrow_mut().agent_panel = rect;
    }

    pub fn register_webchat_panel(&self, rect: Option<RectBounds>) {
        let mut rects = self.rects.borrow_mut();
        rects.webchat_panel = rect;
        if rect.is_none() {
            rects.webchat_stage = None;
        }
    }

    pub fn register_webchat_stage(&self, stage: Option<WebChatStageRect>) {
        self.rects.borrow_mut().webchat_stage = stage;
    }

    pub fn update_webchat_stage_meta(
        &self,
        site_id: Option<ChatSiteId>,
        site_name: String,
        view_id: Option<u64>,
        has_sites: bool,
    ) {
        let mut rects = self.rects.borrow_mut();
        if !has_sites {
            rects.webchat_stage = None;
            return;
        }
        if let Some(ref mut stage) = rects.webchat_stage {
            stage.site_id = site_id;
            stage.site_name = site_name;
            stage.view_id = view_id;
        }
    }

    pub fn register_library_panel(&self, rect: Option<RectBounds>) {
        self.rects.borrow_mut().library_panel = rect;
    }

    pub fn register_bookmarks_panel(&self, rect: Option<RectBounds>) {
        self.rects.borrow_mut().bookmarks_panel = rect;
    }

    pub fn set_background_tabs_open(&self, open: bool) {
        let mut rects = self.rects.borrow_mut();
        rects.background_tabs_open = open;
        if !open {
            rects.background_tab_pane = None;
            rects.background_tabs_stage = None;
            rects.background_tabs_url_bar = None;
            rects.background_tab_rows.clear();
        }
    }

    pub fn register_background_tab_pane(&self, pane: Option<PagePaneDropRect>) {
        let mut rects = self.rects.borrow_mut();
        rects.background_tab_pane = pane;
        if pane.is_some() {
            rects.background_tabs_stage = None;
        }
    }

    pub fn register_background_tabs_stage(&self, stage: Option<(RectBounds, Option<TabId>)>) {
        let mut rects = self.rects.borrow_mut();
        rects.background_tabs_stage = stage;
        if stage.is_some() {
            rects.background_tab_pane = None;
        }
    }

    pub fn register_background_tabs_url_bar(&self, bar: Option<(RectBounds, Option<TabId>)>) {
        self.rects.borrow_mut().background_tabs_url_bar = bar;
    }

    pub fn register_background_tab_row(&self, tab_id: TabId, rect: RectBounds) {
        self.rects.borrow_mut().background_tab_rows.insert(tab_id, rect);
    }

    pub fn unregister_background_tab_row(&self, tab_id: TabId) {
        self.rects.borrow_mut().background_tab_rows.remove(&tab_id);
    }

    pub fn is_inside_bookmarks_panel(&self, px: f32, py: f32) -> bool {
        self.rects.borrow().bookmarks_panel.is_some_and(|r| r.contains(px, py))
    }

    // -- Reactive state queries for UI components -----------------------------

    /// Where the pointer was last seen in the window (see [`DragContextState::update_internal_pointer`]).
    pub fn last_pointer(&self) -> (f32, f32) {
        self.last_pointer.get()
    }

    pub fn is_active(&self) -> bool {
        self.session.read().is_some()
    }

    pub fn is_address_bar_hovered(&self) -> bool {
        self.session
            .read()
            .as_ref()
            .and_then(|s| s.hovered.as_ref())
            .is_some_and(|h| h.target == DropTarget::AddressBar)
    }

    pub fn hovered_space_icon(&self) -> Option<SpaceId> {
        self.session
            .read()
            .as_ref()
            .and_then(|s| s.hovered.as_ref())
            .and_then(|h| match h.target {
                DropTarget::SpaceIcon { space_id } => Some(space_id),
                _ => None,
            })
    }

    pub fn hovered_tab_load(&self) -> Option<TabId> {
        self.session
            .read()
            .as_ref()
            .and_then(|s| s.hovered.as_ref())
            .filter(|h| h.action.is_none())
            .and_then(|h| match h.target {
                DropTarget::Tab { tab_id } => Some(tab_id),
                _ => None,
            })
    }

    pub fn is_background_url_bar_hovered(&self) -> bool {
        let url_bar_rect = self.rects.borrow().background_tabs_url_bar.map(|(r, _)| r);
        self.session
            .read()
            .as_ref()
            .and_then(|s| s.hovered.as_ref())
            .is_some_and(|h| {
                matches!(h.action, Some(DropAction::LoadInBackgroundTab))
                    || (matches!(h.action, Some(DropAction::OpenBackgroundTabs))
                        && url_bar_rect == Some(h.highlight_rect))
            })
    }

    pub fn hovered_background_stage(&self) -> Option<String> {
        let stage_rect = self.rects.borrow().background_tabs_stage.map(|(r, _)| r);
        let pane_rect = self.rects.borrow().background_tab_pane.map(|p| p.bounds);
        self.session
            .read()
            .as_ref()
            .and_then(|s| s.hovered.as_ref())
            .filter(|h| match h.action {
                Some(DropAction::DropOnBackgroundStage) => true,
                Some(DropAction::OpenBackgroundTabs) => {
                    stage_rect == Some(h.highlight_rect) || pane_rect == Some(h.highlight_rect)
                }
                _ => false,
            })
            .map(|h| h.hint.clone())
    }

    pub fn hovered_folder(&self) -> Option<FolderId> {
        self.session
            .read()
            .as_ref()
            .and_then(|s| s.hovered.as_ref())
            .and_then(|h| match h.target {
                DropTarget::Folder { folder_id } => Some(folder_id),
                _ => None,
            })
    }

    pub fn is_essentials_hovered(&self) -> bool {
        self.session
            .read()
            .as_ref()
            .and_then(|s| s.hovered.as_ref())
            .is_some_and(|h| matches!(h.target, DropTarget::Essentials { .. }))
    }

    pub fn hovered_split_edge(&self) -> Option<(TabId, DropZone)> {
        self.session
            .read()
            .as_ref()
            .and_then(|s| s.hovered.as_ref())
            .and_then(|h| match h.target {
                DropTarget::SplitEdge { target_tab_id, zone } => Some((target_tab_id, zone)),
                _ => None,
            })
    }

    pub fn hovered_page_drop(&self, tab_id: TabId) -> Option<String> {
        self.session
            .read()
            .as_ref()
            .and_then(|s| s.hovered.as_ref())
            .filter(|h| h.target == DropTarget::Page { tab_id })
            .map(|h| h.hint.clone())
    }

    /// Returns the currently visible Web Chat attachment drop overlay hint (fades out after 400 ms idle,
    /// 150 ms on leave, or immediately on drop; never set for plain text or links).
    pub fn webchat_drop_hint(&self) -> Option<WebChatDropHint> {
        self.webchat_hint.read().clone()
    }

    pub fn webchat_drop_hint_peek(&self) -> Option<WebChatDropHint> {
        self.webchat_hint.peek().clone()
    }

    /// Pins a deterministic preview session (used by `zendia-gallery`).
    pub fn set_gallery_preview(&self, preview: Option<ActiveDragSession>) {
        let mut s = self.session;
        s.set(preview);
    }

    /// Pins a deterministic Web Chat drop hint overlay for `zendia-gallery` (no auto-fade timer).
    pub fn set_gallery_webchat_hint(&self, hint: Option<WebChatDropHint>) {
        let mut seq_state = self.webchat_hint_seq;
        let next_seq = seq_state.peek().wrapping_add(1);
        seq_state.set(next_seq);
        let mut state = self.webchat_hint;
        state.set(hint);
    }

    // -- Internal / outgoing drag lifecycle -----------------------------------

    /// Begins a unified internal + OS outgoing drag from a Zendia surface (Downloads, Media, History, Bookmarks,
    /// LocationBar).
    pub fn start_internal_drag(
        &self,
        window_id: Option<WindowId>,
        payload: DragPayload,
        px: f32,
        py: f32,
        core: &CoreView,
        page_ctx: Option<&PageSurfaceContext>,
    ) {
        self.start_drag_with_source(window_id, None, payload, px, py, core, page_ctx);
    }

    /// Entry point for engine-originated drags from a web page (a link, an image or a draggable element dragged out of
    /// a Ladybird WebContent view, `view_did_start_drag`). Over its own page the page runs the drag itself; elsewhere
    /// Zendia's drop targets take it, and leaving the window hands it to the OS.
    #[allow(clippy::too_many_arguments)]
    pub fn start_page_drag(
        &self,
        window_id: Option<WindowId>,
        source_view_id: Option<u64>,
        payload: DragPayload,
        px: f32,
        py: f32,
        core: &CoreView,
        page_ctx: Option<&PageSurfaceContext>,
    ) -> bool {
        self.start_drag_with_source(window_id, source_view_id, payload, px, py, core, page_ctx);
        true
    }

    /// The window's primary button went down or up (its global pointer events).
    pub fn set_primary_held(&self, held: bool) {
        self.primary_held.set(held);
        if !held {
            self.page_held.set(false);
        }
    }

    /// The primary button went down on the page.
    pub fn set_page_held(&self) {
        self.page_held.set(true);
    }

    /// Whether the primary button is down since a press on the page.
    pub fn is_page_held(&self) -> bool {
        self.page_held.get()
    }

    /// Whether a drag a page reports now is still going: its button is still down. One the engine reports after the
    /// release already ended in the page, which took that release.
    pub fn page_drag_still_held(&self) -> bool {
        self.primary_held.get()
    }

    /// A page started a drag of something Zendia cannot carry (an image from a `data:` URL, an element with only the
    /// page's own data): the page runs it by itself, and only that page can take its drop.
    pub fn start_page_only_drag(&self, view_id: u64) {
        if let Some(previous) = self.page_only_drag.replace(Some(view_id))
            && previous != view_id
        {
            crate::hub_adapter::cancel_page_pointer(previous);
        }
    }

    /// Ends a drag a page runs by itself, at the release at (`px`, `py`) or a press that shows its release was lost
    /// (`None`). The page gets a release over it itself and drops there; elsewhere (Zendia's UI, outside the window)
    /// nothing takes it, and the page is told the drag is over, or it stays mid-drag and takes no more input.
    pub fn end_page_only_drag(&self, at: Option<(f32, f32)>, page_ctx: Option<&PageSurfaceContext>) {
        let Some(view_id) = self.page_only_drag.take() else {
            return;
        };
        let over_page = at.zip(page_ctx).is_some_and(|((px, py), page_ctx)| {
            page_ctx.tracker().borrow().surface_rect(view_id).is_some_and(|rect| {
                px >= rect.x && py >= rect.y && px <= rect.x + rect.width && py <= rect.y + rect.height
            })
        });
        if !over_page {
            crate::hub_adapter::cancel_page_pointer(view_id);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn start_drag_with_source(
        &self,
        window_id: Option<WindowId>,
        source_view_id: Option<u64>,
        payload: DragPayload,
        px: f32,
        py: f32,
        core: &CoreView,
        page_ctx: Option<&PageSurfaceContext>,
    ) {
        let window_id = window_id.unwrap_or(WindowId(1));
        self.drag_seq.set(self.drag_seq.get().wrapping_add(1));
        if let Some(wire) = payload.to_wire_drag_data(true) {
            let _ = self.backend.start_drag(window_id, wire);
            self.backend.update_pointer(window_id, px as f64, py as f64);
        }
        let hit = self.compute_hit(px, py, &payload, source_view_id, core);
        self.sync_space_dwell(&hit, &payload, core);
        self.sync_webchat_hint(&hit, &payload);
        self.sync_page_hover(&hit, &payload, false, px, py, page_ctx);

        let mut session = self.session;
        session.set(Some(ActiveDragSession {
            source: DragSourceOrigin::Internal,
            payload,
            extra_urls: Vec::new(),
            is_pending_external: false,
            pointer_x: px,
            pointer_y: py,
            hovered: hit,
            external_target_accepted: false,
            outside_source_window: false,
            is_gallery_preview: false,
            source_view_id,
            inside_by_compositor: false,
        }));
    }

    /// Updates pointer coordinates during an active internal / outgoing drag.
    pub fn update_internal_pointer(
        &self,
        window_id: Option<WindowId>,
        px: f32,
        py: f32,
        core: &CoreView,
        page_ctx: Option<&PageSurfaceContext>,
    ) {
        let window_id = window_id.unwrap_or(WindowId(1));
        self.last_pointer.set((px, py));
        let current = self.session.peek().clone();
        let Some(mut cur) = current else {
            return;
        };
        if cur.source != DragSourceOrigin::Internal || cur.is_gallery_preview {
            return;
        }
        self.backend.update_pointer(window_id, px as f64, py as f64);
        cur.pointer_x = px;
        cur.pointer_y = py;
        let hit = if cur.outside_source_window {
            None
        } else {
            self.compute_hit(px, py, &cur.payload, cur.source_view_id, core)
        };
        self.sync_space_dwell(&hit, &cur.payload, core);
        self.sync_webchat_hint(&hit, &cur.payload);
        self.sync_page_hover(&hit, &cur.payload, false, px, py, page_ctx);
        cur.hovered = hit;
        let mut session = self.session;
        session.set(Some(cur));
    }

    /// Finishes or cancels an active internal / outgoing drag.
    pub fn finish_internal_drag(
        &self,
        window_id: Option<WindowId>,
        cancel: bool,
        core: &CoreView,
        page_ctx: Option<&PageSurfaceContext>,
    ) {
        let window_id = window_id.unwrap_or(WindowId(1));
        let mut session = self.session;
        let current = session.peek().clone();
        let Some(cur) = current else {
            return;
        };
        if cur.source != DragSourceOrigin::Internal || cur.is_gallery_preview {
            return;
        }

        self.backend.finish_drag(window_id, cancel);
        self.cancel_space_dwell();
        self.clear_webchat_hint_now();
        session.set(None);

        // A page that started the drag ends its own (firing dragend), whether it was dropped there or elsewhere.
        if let Some(view_id) = cur.source_view_id {
            crate::hub_adapter::cancel_page_pointer(view_id);
        }

        if cancel || cur.outside_source_window || cur.external_target_accepted {
            if let Some(page_ctx) = page_ctx {
                page_ctx.tracker().borrow_mut().send_drag_leave();
            }
            return;
        }

        if let Some(hit) = cur.hovered {
            self.dispatch_drop(
                &cur.payload,
                &cur.extra_urls,
                &hit,
                false,
                cur.pointer_x,
                cur.pointer_y,
                core,
                page_ctx,
            );
        } else if let Some(page_ctx) = page_ctx {
            page_ctx.tracker().borrow_mut().send_drag_leave();
        }
    }

    // -- External incoming drag lifecycle (X11 XDND / Wayland wl_data_device) -

    pub fn handle_external_dnd(&self, event: ExternalDndEvent, core: &CoreView, page_ctx: &PageSurfaceContext) {
        if self.route_own_drag(&event, core, page_ctx) {
            return;
        }
        let px = event.logical_x as f32;
        let py = event.logical_y as f32;
        if event.phase != ExternalDndPhase::Leave {
            self.last_pointer.set((px, py));
        }
        match event.phase {
            ExternalDndPhase::Enter | ExternalDndPhase::Move => {
                let Some((payload, extra_urls, is_pending)) = payload_from_external(event.payload) else {
                    return;
                };
                let hit = self.compute_hit(px, py, &payload, None, core);
                self.sync_space_dwell(&hit, &payload, core);
                self.sync_webchat_hint(&hit, &payload);
                self.sync_page_hover(&hit, &payload, is_pending, px, py, Some(page_ctx));
                let mut session = self.session;
                session.set(Some(ActiveDragSession {
                    source: DragSourceOrigin::External,
                    payload,
                    extra_urls,
                    is_pending_external: is_pending,
                    pointer_x: px,
                    pointer_y: py,
                    hovered: hit,
                    external_target_accepted: false,
                    outside_source_window: false,
                    is_gallery_preview: false,
                    source_view_id: None,
                    inside_by_compositor: false,
                }));
            }
            ExternalDndPhase::Leave => {
                self.cancel_space_dwell();
                self.schedule_webchat_hint_hide(DROP_HINT_LEAVE_HIDE_DELAY);
                page_ctx.tracker().borrow_mut().send_drag_leave();
                let mut session = self.session;
                if session
                    .peek()
                    .as_ref()
                    .is_some_and(|s| s.source == DragSourceOrigin::External && !s.is_gallery_preview)
                {
                    session.set(None);
                }
            }
            ExternalDndPhase::Drop => {
                self.cancel_space_dwell();
                self.clear_webchat_hint_now();
                let mut session = self.session;
                session.set(None);

                let Some((payload, extra_urls, is_pending)) = payload_from_external(event.payload) else {
                    page_ctx.tracker().borrow_mut().send_drag_leave();
                    return;
                };
                if is_pending {
                    page_ctx.tracker().borrow_mut().send_drag_leave();
                    return;
                }
                let hit = self.compute_hit(px, py, &payload, None, core);
                if let Some(hit) = hit {
                    self.dispatch_drop(&payload, &extra_urls, &hit, true, px, py, core, Some(page_ctx));
                } else {
                    page_ctx.tracker().borrow_mut().send_drag_leave();
                }
            }
        }
    }

    /// While Zendia's own drag is out, drag events over its window are that drag. On Wayland a drag the window starts
    /// belongs to the compositor from then on: the window gets no pointer motion or release, only these events, so
    /// they move the drag and drop it here, with what was dragged (and the page that started it is told the drag is
    /// over). X11 never reports a window's own drag to it.
    fn route_own_drag(&self, event: &ExternalDndEvent, core: &CoreView, page_ctx: &PageSurfaceContext) -> bool {
        let mut session = self.session;
        let Some(mut cur) = session.peek().clone() else {
            return false;
        };
        if cur.source != DragSourceOrigin::Internal || cur.is_gallery_preview {
            return false;
        }
        let px = event.logical_x as f32;
        let py = event.logical_y as f32;
        match event.phase {
            ExternalDndPhase::Enter | ExternalDndPhase::Move => {
                let source_view_id = cur.source_view_id;
                cur.inside_by_compositor = true;
                cur.outside_source_window = false;
                cur.external_target_accepted = false;
                session.set(Some(cur));
                self.update_internal_pointer(core.window_id(), px, py, core, Some(page_ctx));
                Self::forward_to_source_page(source_view_id, px, py, false, page_ctx);
            }
            ExternalDndPhase::Leave => {
                cur.inside_by_compositor = false;
                cur.outside_source_window = true;
                cur.hovered = None;
                session.set(Some(cur));
                self.cancel_space_dwell();
                self.clear_webchat_hint_now();
                page_ctx.tracker().borrow_mut().send_drag_leave();
            }
            ExternalDndPhase::Drop => {
                // The drop is the button's release, which the compositor keeps from the window.
                self.set_primary_held(false);
                // Over the page it came from, the page drops it into itself.
                Self::forward_to_source_page(cur.source_view_id, px, py, true, page_ctx);
                self.last_pointer.set((px, py));
                cur.hovered = self.compute_hit(px, py, &cur.payload, cur.source_view_id, core);
                cur.pointer_x = px;
                cur.pointer_y = py;
                cur.inside_by_compositor = true;
                cur.outside_source_window = false;
                cur.external_target_accepted = false;
                session.set(Some(cur));
                self.finish_internal_drag(core.window_id(), false, core, Some(page_ctx));
            }
        }
        true
    }

    /// While the compositor has the pointer (Wayland), the page a drag started in gets no mouse input from it: over
    /// that page, the drag's motion and its release go to the page, so a drag inside the page still works there.
    fn forward_to_source_page(
        source_view_id: Option<u64>,
        px: f32,
        py: f32,
        release: bool,
        page_ctx: &PageSurfaceContext,
    ) {
        let Some(view_id) = source_view_id else {
            return;
        };
        let mut tracker = page_ctx.tracker().borrow_mut();
        let Some(rect) = tracker.surface_rect(view_id) else {
            return;
        };
        if px < rect.x || py < rect.y || px > rect.x + rect.width || py > rect.y + rect.height {
            return;
        }
        let dpr = rect.device_pixel_ratio;
        let local = Web_DevicePixelPoint {
            x: ((px - rect.x) as f64 * dpr).round() as i32,
            y: ((py - rect.y) as f64 * dpr).round() as i32,
        };
        let screen = Web_DevicePixelPoint {
            x: (px as f64 * dpr).round() as i32,
            y: (py as f64 * dpr).round() as i32,
        };
        if release {
            tracker.send_mouse_up(view_id, local, screen, hub_protocol::Web_UIEvents_MouseButton::Primary);
        } else {
            tracker.send_mouse_move(view_id, local, screen);
        }
    }

    pub fn handle_outgoing_drag_status(
        &self,
        status: OutgoingDragStatus,
        core: &CoreView,
        page_ctx: &PageSurfaceContext,
    ) {
        let mut session = self.session;
        let Some(mut cur) = session.peek().clone() else {
            return;
        };
        if cur.source != DragSourceOrigin::Internal || cur.is_gallery_preview {
            return;
        }
        // Over our own window the compositor's target is us (Wayland): the drag hasn't left.
        if cur.inside_by_compositor
            && matches!(
                status,
                OutgoingDragStatus::TargetAccepted { .. } | OutgoingDragStatus::TargetRejected { .. }
            )
        {
            return;
        }
        match status {
            OutgoingDragStatus::TargetAccepted { .. } => {
                cur.outside_source_window = true;
                cur.external_target_accepted = true;
                cur.hovered = None;
                self.clear_webchat_hint_now();
                session.set(Some(cur));
            }
            OutgoingDragStatus::TargetRejected { .. } => {
                cur.outside_source_window = true;
                cur.external_target_accepted = false;
                cur.hovered = None;
                self.clear_webchat_hint_now();
                session.set(Some(cur));
            }
            OutgoingDragStatus::InsideSourceWindow { .. } => {
                cur.outside_source_window = false;
                cur.external_target_accepted = false;
                session.set(Some(cur));
            }
            OutgoingDragStatus::Finished { dropped, .. } => {
                // The drag ended at its button's release, which on Wayland the compositor keeps from the window.
                self.set_primary_held(false);
                if dropped {
                    // Another application took it. A page that started the drag ends its own (on Wayland it never
                    // saw the release).
                    self.cancel_space_dwell();
                    self.clear_webchat_hint_now();
                    session.set(None);
                    if let Some(view_id) = cur.source_view_id {
                        crate::hub_adapter::cancel_page_pointer(view_id);
                    }
                    page_ctx.tracker().borrow_mut().send_drag_leave();
                } else if cur.outside_source_window {
                    // Let go outside over nothing that takes it, or given up (Escape): nothing is dropped.
                    session.set(Some(cur));
                    self.finish_internal_drag(core.window_id(), true, core, Some(page_ctx));
                } else {
                    // Let go over the window: on X11 the release that follows drops it. On Wayland that release
                    // never comes when the drop wasn't reported to us, so it drops here a moment later.
                    cur.external_target_accepted = false;
                    session.set(Some(cur));
                    let seq = self.drag_seq.get();
                    let this = self.clone();
                    let core = core.clone();
                    let page_ctx = page_ctx.clone();
                    spawn(async move {
                        timer(std::time::Duration::from_millis(250)).await;
                        if this.drag_seq.get() == seq {
                            this.finish_internal_drag(core.window_id(), false, &core, Some(&page_ctx));
                        }
                    });
                }
            }
        }
    }

    /// Handles `view_finish_handling_drag_event` from the Hub: when the page did not consume a file `Drop`,
    /// falls back to opening the dropped file URL(s) in that tab (matching Qt/Firefox behavior).
    pub fn handle_page_drag_finished(
        &self,
        view_id: u64,
        input_id: u64,
        event_type: Web_DragEvent_Type,
        core: &CoreView,
        page_ctx: &PageSurfaceContext,
    ) {
        let fallback_paths = page_ctx
            .tracker()
            .borrow_mut()
            .on_drag_event_finished(view_id, input_id, event_type);
        let Some(paths) = fallback_paths else {
            return;
        };
        if paths.is_empty() {
            return;
        }
        let target_tab = {
            let model = core.model().peek();
            model
                .tabs
                .iter()
                .find(|t| t.view_id == Some(view_id))
                .map(|t| t.id)
                .or(model.active_tab)
        };
        if let Some(tab_id) = target_tab {
            core.invoke_or_log(Command::DndDrop {
                payload: DragPayload::Files { paths },
                target: DropTarget::Tab { tab_id },
                in_background: false,
            });
        }
    }

    // -- Internal helpers -----------------------------------------------------

    /// A drop on the agent panel: files go with the request, an image becomes a file, and text or a link's address
    /// goes into the message.
    fn drop_on_agent(&self, payload: &DragPayload) {
        let Some(sink) = self.agent_sink.borrow().clone() else {
            return;
        };
        let paths = payload.local_paths();
        if !paths.is_empty() {
            let existing = sink.staged.peek().clone();
            let (next, _) = crate::ui::agent::attachments::stage_attachment_paths(&existing, &paths);
            let mut staged = sink.staged;
            staged.set(next);
            return;
        }
        if let DragPayload::Image {
            url,
            path,
            title,
            source_tab_id,
            bytes,
            mime,
        } = payload
        {
            (sink.attach_image)(zendia_browser_core::webchat::WebChatImageAttachment {
                url: url.clone(),
                path: path.clone(),
                title: title.clone(),
                source_tab_id: *source_tab_id,
                bytes: bytes.clone(),
                mime: mime.clone(),
            });
            return;
        }
        if let Some(text) = payload.agent_drop_text() {
            let mut composer = sink.composer_text;
            let current = composer.peek().clone();
            let joined = if current.is_empty() {
                text
            } else if current.ends_with(char::is_whitespace) {
                format!("{current}{text}")
            } else {
                format!("{current} {text}")
            };
            composer.set(joined);
        }
    }

    fn compute_hit(
        &self,
        px: f32,
        py: f32,
        payload: &DragPayload,
        source_view_id: Option<u64>,
        core: &CoreView,
    ) -> Option<ResolvedDropHit> {
        let (active_space, space_names) = {
            let model = core.model().peek();
            let names: HashMap<SpaceId, String> = model.spaces.iter().map(|s| (s.id, s.name.clone())).collect();
            (model.active_space, names)
        };
        let library_open = *self.library_open_flag.borrow();
        let rects = self.rects.borrow();
        let hit = hit_test_drop_target(px, py, payload, &rects, active_space, &space_names, library_open);
        // A drag that started in a page is the page's own while over it (the page drops into itself, and a web chat
        // view never attaches what was dragged out of it).
        if let Some(ref h) = hit
            && source_view_id.is_some()
            && source_view_id == h.page_view_id
        {
            return None;
        }
        hit
    }

    fn sync_webchat_hint(&self, hit: &Option<ResolvedDropHit>, payload: &DragPayload) {
        let is_webchat_hit = hit
            .as_ref()
            .is_some_and(|h| matches!(h.target, DropTarget::WebChat { .. }));
        if is_webchat_hit && let Some(kind) = payload.webchat_attach_kind() {
            let site_name = self
                .rects
                .borrow()
                .webchat_stage
                .as_ref()
                .map(|s| s.site_name.clone())
                .unwrap_or_else(|| "the chat".to_string());
            let next_hint = WebChatDropHint { kind, site_name };
            let mut hint_state = self.webchat_hint;
            hint_state.set_if_modified(Some(next_hint));
            // Match old Zendia `#hideDropHint(400)`: keep resetting the 400 ms idle fade timer on every hover/move.
            self.schedule_webchat_hint_hide(DROP_HINT_IDLE_HIDE_DELAY);
            return;
        }
        // Moving onto text/links over Web Chat hides immediately; moving off the stage fades after 150 ms.
        if is_webchat_hit {
            self.clear_webchat_hint_now();
        } else if self.webchat_hint.peek().is_some() {
            self.schedule_webchat_hint_hide(DROP_HINT_LEAVE_HIDE_DELAY);
        }
    }

    fn schedule_webchat_hint_hide(&self, delay: std::time::Duration) {
        let mut seq_state = self.webchat_hint_seq;
        let next_seq = seq_state.peek().wrapping_add(1);
        seq_state.set(next_seq);
        let mut hint_state = self.webchat_hint;
        spawn(async move {
            timer(delay).await;
            if *seq_state.peek() == next_seq {
                hint_state.set_if_modified(None);
            }
        });
    }

    fn clear_webchat_hint_now(&self) {
        let mut seq_state = self.webchat_hint_seq;
        let next_seq = seq_state.peek().wrapping_add(1);
        seq_state.set(next_seq);
        let mut hint_state = self.webchat_hint;
        hint_state.set_if_modified(None);
    }

    fn sync_space_dwell(&self, hit: &Option<ResolvedDropHit>, payload: &DragPayload, core: &CoreView) {
        if matches!(payload, DragPayload::Tabs { .. }) {
            self.cancel_space_dwell();
            return;
        }
        let hovered_space = hit.as_ref().and_then(|h| match h.target {
            DropTarget::SpaceIcon { space_id } => Some(space_id),
            _ => None,
        });
        let active_space = core.model().peek().active_space;
        let target_to_switch = hovered_space.filter(|&id| Some(id) != active_space);

        if *self.space_dwell_target.peek() == target_to_switch {
            return;
        }
        let mut dwell_target = self.space_dwell_target;
        let mut seq_state = self.space_dwell_seq;
        let next_seq = seq_state.peek().wrapping_add(1);
        seq_state.set(next_seq);
        dwell_target.set(target_to_switch);

        if let Some(space_id) = target_to_switch {
            let core = core.clone();
            spawn(async move {
                timer(DND_SWITCH_SPACE_DELAY).await;
                if *seq_state.peek() == next_seq && *dwell_target.peek() == Some(space_id) {
                    core.invoke_or_log(Command::SpaceSwitch { space_id });
                }
            });
        }
    }

    fn cancel_space_dwell(&self) {
        let mut seq_state = self.space_dwell_seq;
        let next_seq = seq_state.peek().wrapping_add(1);
        seq_state.set(next_seq);
        let mut dwell_target = self.space_dwell_target;
        dwell_target.set_if_modified(None);
    }

    fn sync_page_hover(
        &self,
        hit: &Option<ResolvedDropHit>,
        payload: &DragPayload,
        is_pending: bool,
        px: f32,
        py: f32,
        page_ctx: Option<&PageSurfaceContext>,
    ) {
        let Some(page_ctx) = page_ctx else {
            return;
        };
        let Some(hit) = hit else {
            page_ctx.tracker().borrow_mut().send_drag_leave();
            return;
        };
        if let DropTarget::Page { .. } = hit.target
            && let Some(view_id) = hit.page_view_id
        {
            let mut tracker = page_ctx.tracker().borrow_mut();
            if let Some(rect) = tracker.surface_rect(view_id) {
                let dpr = rect.device_pixel_ratio;
                let local = Web_DevicePixelPoint {
                    x: ((px - rect.x) as f64 * dpr).round() as i32,
                    y: ((py - rect.y) as f64 * dpr).round() as i32,
                };
                let screen = Web_DevicePixelPoint {
                    x: (px as f64 * dpr).round() as i32,
                    y: (py as f64 * dpr).round() as i32,
                };
                if is_pending {
                    match payload {
                        DragPayload::Files { .. } => {
                            let _ = tracker.send_drag_hover_pending(view_id, local, screen, None);
                            return;
                        }
                        DragPayload::Image {
                            bytes: Some(_), mime, ..
                        } => {
                            let _ = tracker.send_drag_hover_pending(
                                view_id,
                                local,
                                screen,
                                mime.as_deref().or(Some("image/png")),
                            );
                            return;
                        }
                        _ => {}
                    }
                } else {
                    let paths = payload.local_paths();
                    if !paths.is_empty() {
                        let _ = tracker.send_drag_hover(view_id, local, screen, &paths);
                        return;
                    }
                    if let DragPayload::Image {
                        bytes: Some(bytes),
                        mime,
                        ..
                    } = payload
                        && !bytes.is_empty()
                    {
                        let _ = tracker.send_drag_hover_pending(
                            view_id,
                            local,
                            screen,
                            mime.as_deref().or(Some("image/png")),
                        );
                        return;
                    }
                }
            }
        }
        page_ctx.tracker().borrow_mut().send_drag_leave();
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_drop(
        &self,
        payload: &DragPayload,
        extra_urls: &[String],
        hit: &ResolvedDropHit,
        is_external: bool,
        px: f32,
        py: f32,
        core: &CoreView,
        page_ctx: Option<&PageSurfaceContext>,
    ) {
        if matches!(hit.action, Some(DropAction::OpenBackgroundTabs)) {
            if let Some(page_ctx) = page_ctx {
                page_ctx.tracker().borrow_mut().send_drag_leave();
            }
            let search_engine = core.model().peek().search_engine.clone();
            let mut urls = payload.extract_urls(&search_engine, true);
            urls.extend(extra_urls.iter().cloned());
            for (idx, url) in urls.into_iter().enumerate() {
                core.invoke_or_log(Command::BackgroundTabNew {
                    url: Some(url),
                    open_ui: idx == 0,
                });
            }
            return;
        }
        match &hit.target {
            DropTarget::Page { .. } if matches!(payload, DragPayload::Text { .. }) => {
                if let Some(page_ctx) = page_ctx {
                    page_ctx.tracker().borrow_mut().send_drag_leave();
                }
                if let (DragPayload::Text { text }, Some(view_id)) = (payload, hit.page_view_id) {
                    drop_text_into_page(
                        view_id,
                        text.clone(),
                        px - hit.highlight_rect.x,
                        py - hit.highlight_rect.y,
                    );
                }
            }
            DropTarget::Page { .. } => {
                if let (Some(page_ctx), Some(view_id)) = (page_ctx, hit.page_view_id) {
                    let paths = payload.local_paths();
                    if !paths.is_empty() {
                        let mut tracker = page_ctx.tracker().borrow_mut();
                        if let Some(rect) = tracker.surface_rect(view_id) {
                            let dpr = rect.device_pixel_ratio;
                            let local = Web_DevicePixelPoint {
                                x: ((px - rect.x) as f64 * dpr).round() as i32,
                                y: ((py - rect.y) as f64 * dpr).round() as i32,
                            };
                            let screen = Web_DevicePixelPoint {
                                x: (px as f64 * dpr).round() as i32,
                                y: (py as f64 * dpr).round() as i32,
                            };
                            let _ = tracker.send_drag_drop(view_id, local, screen, &paths);
                            return;
                        }
                    } else if let DragPayload::Image {
                        bytes: Some(bytes),
                        mime,
                        title,
                        ..
                    } = payload
                        && !bytes.is_empty()
                    {
                        let mut tracker = page_ctx.tracker().borrow_mut();
                        if let Some(rect) = tracker.surface_rect(view_id) {
                            let dpr = rect.device_pixel_ratio;
                            let local = Web_DevicePixelPoint {
                                x: ((px - rect.x) as f64 * dpr).round() as i32,
                                y: ((py - rect.y) as f64 * dpr).round() as i32,
                            };
                            let screen = Web_DevicePixelPoint {
                                x: (px as f64 * dpr).round() as i32,
                                y: (py as f64 * dpr).round() as i32,
                            };
                            let ext = match mime.as_deref() {
                                Some("image/jpeg") => "jpg",
                                Some("image/webp") => "webp",
                                Some("image/gif") => "gif",
                                _ => "png",
                            };
                            let file_name = title
                                .as_deref()
                                .filter(|name| !name.is_empty())
                                .map(str::to_string)
                                .unwrap_or_else(|| format!("image.{ext}"));
                            let _ = tracker.send_drag_drop_raw_image(view_id, local, screen, &file_name, bytes.clone());
                            return;
                        }
                    }
                }
                if let Some(page_ctx) = page_ctx {
                    page_ctx.tracker().borrow_mut().send_drag_leave();
                }
            }
            DropTarget::AgentComposer | DropTarget::WebChat { .. } if ask_for_hit(hit, payload).is_some() => {
                if let Some(page_ctx) = page_ctx {
                    page_ctx.tracker().borrow_mut().send_drag_leave();
                }
                if is_external && !payload.local_paths().is_empty() && hit.target == DropTarget::AgentComposer {
                    self.agent_file_drop_taken.set(Some(std::time::Instant::now()));
                }
                if let Some((target, prompt_id)) = ask_for_hit(hit, payload) {
                    core.invoke_or_log(Command::DndAsk {
                        payload: payload.clone(),
                        target,
                        prompt_id,
                    });
                }
            }
            DropTarget::AgentComposer if !(is_external && !payload.local_paths().is_empty()) => {
                if let Some(page_ctx) = page_ctx {
                    page_ctx.tracker().borrow_mut().send_drag_leave();
                }
                self.drop_on_agent(payload);
            }
            DropTarget::AgentComposer | DropTarget::DownloadsLibrary if is_external => {
                // External drops onto Agent composer and Downloads library are delivered via their
                // existing `.on_file_drop` handlers from `PlatformEvent::File`, avoiding double dispatch.
                if let Some(page_ctx) = page_ctx {
                    page_ctx.tracker().borrow_mut().send_drag_leave();
                }
            }
            DropTarget::WebChat { site_id } => {
                if let Some(page_ctx) = page_ctx {
                    page_ctx.tracker().borrow_mut().send_drag_leave();
                }
                if payload.webchat_attach_kind().is_some() {
                    core.invoke_or_log(Command::DndDrop {
                        payload: payload.clone(),
                        target: DropTarget::WebChat {
                            site_id: site_id.clone(),
                        },
                        in_background: false,
                    });
                } else {
                    let local_x = (px - hit.highlight_rect.x).max(0.0);
                    let local_y = (py - hit.highlight_rect.y).max(0.0);
                    let (text, mut urls, title) = match payload {
                        DragPayload::Text { text } => (Some(text.clone()), Vec::new(), None),
                        DragPayload::Link { url, title } => (Some(url.clone()), vec![url.clone()], title.clone()),
                        DragPayload::HistoryEntry { url, title, .. } => {
                            (Some(url.clone()), vec![url.clone()], Some(title.clone()))
                        }
                        DragPayload::Bookmark { url, title, .. } => {
                            (Some(url.clone()), vec![url.clone()], Some(title.clone()))
                        }
                        _ => (None, Vec::new(), None),
                    };
                    urls.extend(extra_urls.iter().cloned());
                    if text.is_some() || !urls.is_empty() {
                        core.invoke_or_log(Command::WebChatDropData {
                            site_id: site_id.clone(),
                            text,
                            urls,
                            title,
                            local_x: Some(local_x),
                            local_y: Some(local_y),
                        });
                    }
                }
            }
            // Files dropped on a sidebar/rail tab go to that page's upload area (it is shown first); a page with none
            // opens them, as before. Drops on the Background Tabs URL bar or a blank tab open the file(s) directly.
            DropTarget::Tab { tab_id } if !payload.local_paths().is_empty() => {
                if let Some(page_ctx) = page_ctx {
                    page_ctx.tracker().borrow_mut().send_drag_leave();
                }
                let is_blank_tab = core
                    .model()
                    .peek()
                    .tab(*tab_id)
                    .is_some_and(|t| t.url.is_empty() || t.url == "about:blank" || t.url == "about:newtab");
                if matches!(hit.action, Some(DropAction::LoadInBackgroundTab)) || is_blank_tab {
                    core.invoke_or_log(Command::DndDrop {
                        payload: payload.clone(),
                        target: DropTarget::Tab { tab_id: *tab_id },
                        in_background: false,
                    });
                } else {
                    crate::runtime::runtime().upload_files_to_tab(*tab_id, payload.clone());
                }
            }
            target => {
                if let Some(page_ctx) = page_ctx {
                    page_ctx.tracker().borrow_mut().send_drag_leave();
                }
                core.invoke_or_log(Command::DndDrop {
                    payload: payload.clone(),
                    target: target.clone(),
                    in_background: false,
                });
                let mut cur_target = target.clone();
                for url in extra_urls {
                    if let DropTarget::TabList { target: mt } = cur_target {
                        cur_target = DropTarget::TabList {
                            target: next_move_target(mt),
                        };
                    }
                    core.invoke_or_log(Command::DndDrop {
                        payload: DragPayload::Link {
                            url: url.clone(),
                            title: None,
                        },
                        target: cur_target.clone(),
                        in_background: true,
                    });
                }
            }
        }
    }
}

fn payload_from_external(payload: ExternalDndPayload) -> Option<(DragPayload, Vec<String>, bool)> {
    match payload {
        ExternalDndPayload::Files(paths) if !paths.is_empty() => {
            Some((DragPayload::Files { paths }, Vec::new(), false))
        }
        ExternalDndPayload::Links(links) if !links.is_empty() => {
            let mut iter = links.into_iter();
            let first = iter.next()?;
            let extra = iter.map(|l| l.url).collect();
            Some((
                DragPayload::Link {
                    url: first.url,
                    title: first.title,
                },
                extra,
                false,
            ))
        }
        ExternalDndPayload::Image { url, mime, bytes } => {
            let title = url
                .as_deref()
                .filter(|u| !(u.len() >= 5 && u[..5].eq_ignore_ascii_case("data:")))
                .and_then(|u| u.split(['?', '#']).next())
                .and_then(|u| u.rsplit('/').next())
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            Some((
                DragPayload::Image {
                    url,
                    path: None,
                    title,
                    source_tab_id: None,
                    bytes,
                    mime,
                },
                Vec::new(),
                false,
            ))
        }
        ExternalDndPayload::Text(text) if !text.trim().is_empty() => {
            Some((DragPayload::Text { text }, Vec::new(), false))
        }
        ExternalDndPayload::Pending(kind) => pending_preview_payload(kind),
        _ => None,
    }
}

fn pending_preview_payload(kind: ExternalDndOfferKind) -> Option<(DragPayload, Vec<String>, bool)> {
    // Match `freya_winit::dnd::INCOMING_DND_MIMES` priority so file managers that offer both `text/uri-list` and
    // `image/*` preview as local files (dropping into web pages) rather than an unbacked image.
    if kind.has_image_promise {
        Some((
            DragPayload::Image {
                url: None,
                path: None,
                title: Some("Dragged image".to_string()),
                source_tab_id: None,
                bytes: None,
                mime: Some("image/png".to_string()),
            },
            Vec::new(),
            true,
        ))
    } else if kind.has_moz_url {
        Some((
            DragPayload::Link {
                url: "https://pending.invalid".to_string(),
                title: Some("Dragged link".to_string()),
            },
            Vec::new(),
            true,
        ))
    } else if kind.has_files_or_uris {
        Some((
            DragPayload::Files {
                paths: vec![PathBuf::from("Dragged file")],
            },
            Vec::new(),
            true,
        ))
    } else if kind.has_image {
        Some((
            DragPayload::Image {
                url: None,
                path: None,
                title: Some("Dragged image".to_string()),
                source_tab_id: None,
                bytes: Some(vec![0]),
                mime: Some("image/png".to_string()),
            },
            Vec::new(),
            true,
        ))
    } else if kind.has_text {
        Some((
            DragPayload::Text {
                text: "Dragged text".to_string(),
            },
            Vec::new(),
            true,
        ))
    } else {
        None
    }
}

// -----------------------------------------------------------------------------
// DragOverlayLayer: floating Liquid Glass drag ghost pill + insertion indicator
// -----------------------------------------------------------------------------

/// Top-level overlay mounted in [`WindowShell`] at [`POPUP_OVERLAY_LEVEL`] showing the Liquid Glass drag ghost pill
/// and sidebar tab-list drop insertion indicator for active drags.
#[derive(Clone, Copy, PartialEq, Default)]
pub struct DragOverlayLayer;

impl Component for DragOverlayLayer {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let drag_ctx = try_use_drag_context();
        let session = drag_ctx.and_then(|ctx| ctx.session.read().clone());
        let Some(session) = session else {
            return rect().width(Size::px(0.0)).height(Size::px(0.0)).into_element();
        };

        let accent = theme.color(ThemeRole::Accent);
        let text_color = theme.color(ThemeRole::Text);
        let muted_color = theme.color(ThemeRole::TextMuted);
        let pill_bg_badge = if theme.scheme == ResolvedScheme::Dark {
            theme.rgba(ThemeRole::Accent).with_alpha(0.24).to_color()
        } else {
            theme.rgba(ThemeRole::Accent).with_alpha(0.16).to_color()
        };

        // Crisp 2px accent drop line with leading dot when hovering a tab list insertion point.
        let insertion_bar = session.hovered.as_ref().and_then(|hit| {
            let line_y = hit.insertion_line_y?;
            let line_x = hit.highlight_rect.x + 6.0;
            let line_w = (hit.highlight_rect.width - 12.0).max(28.0);
            Some(
                rect()
                    .position(Position::new_global().left(line_x).top((line_y - 3.0).max(0.0)))
                    .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL + 2))
                    .interactive(Interactive::No)
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .child(
                        rect()
                            .width(Size::px(6.0))
                            .height(Size::px(6.0))
                            .corner_radius(CornerRadius::new_all(999.0))
                            .background(accent),
                    )
                    .child(
                        rect()
                            .width(Size::px((line_w - 6.0).max(16.0)))
                            .height(Size::px(2.0))
                            .corner_radius(CornerRadius::new_all(1.0))
                            .background(accent),
                    ),
            )
        });

        let primary_text = session.payload.display_label();
        let subtitle = if session.external_target_accepted {
            Some("Drop in external app".to_string())
        } else if session.outside_source_window {
            Some("Drag to another window".to_string())
        } else {
            session
                .hovered
                .as_ref()
                .map(|h| h.hint.clone())
                .or_else(|| session.payload.display_subtitle())
        };
        let icon_name = session.payload.icon_name();

        const GHOST_WIDTH: f32 = 248.0;
        const GHOST_HEIGHT: f32 = 44.0;
        let root_size = *Platform::get().current_window().root_size.peek();
        let max_left = (root_size.width - GHOST_WIDTH - 8.0).max(8.0);
        let max_top = (root_size.height - GHOST_HEIGHT - 12.0).max(8.0);
        let preferred_x = if session.pointer_x + 14.0 + GHOST_WIDTH <= root_size.width - 8.0 {
            session.pointer_x + 14.0
        } else {
            session.pointer_x - GHOST_WIDTH - 14.0
        };
        let preferred_y = if session.pointer_y + 14.0 + GHOST_HEIGHT <= root_size.height - 12.0 {
            session.pointer_y + 14.0
        } else {
            session.pointer_y - GHOST_HEIGHT - 14.0
        };
        let ghost_x = preferred_x.clamp(8.0, max_left);
        let ghost_y = preferred_y.clamp(8.0, max_top);

        let ghost_pill = rect()
            .position(Position::new_global().left(ghost_x).top(ghost_y))
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL + 2))
            .interactive(Interactive::No)
            .child(
                surface_glass(12.0)
                    .variant(GlassVariant::Default)
                    .elevated(true)
                    .optical(true)
                    .adaptive(false)
                    .pops_in(false)
                    .child(
                        rect()
                            .width(Size::px(GHOST_WIDTH))
                            .height(Size::px(GHOST_HEIGHT))
                            .padding(Gaps::new(0.0, 12.0, 0.0, 10.0))
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::center())
                            .spacing(9.0)
                            .child(
                                rect()
                                    .width(Size::px(26.0))
                                    .height(Size::px(26.0))
                                    .corner_radius(CornerRadius::new_all(7.0))
                                    .background(pill_bg_badge)
                                    .center()
                                    .child(Icon::new(icon_name).size(IconSize::Regular).role(ThemeRole::Accent)),
                            )
                            .child(
                                rect()
                                    .width(Size::flex(1.0))
                                    .overflow(Overflow::Clip)
                                    .direction(Direction::Vertical)
                                    .spacing(1.0)
                                    .child(
                                        label()
                                            .text(primary_text)
                                            .font_size(12.0)
                                            .font_weight(FontWeight::MEDIUM)
                                            .color(text_color)
                                            .max_lines(1)
                                            .text_overflow(TextOverflow::Ellipsis),
                                    )
                                    .maybe_child(subtitle.map(|sub| {
                                        label()
                                            .text(sub)
                                            .font_size(10.5)
                                            .color(if session.external_target_accepted || session.hovered.is_some() {
                                                accent
                                            } else {
                                                muted_color
                                            })
                                            .max_lines(1)
                                            .text_overflow(TextOverflow::Ellipsis)
                                    })),
                            ),
                    ),
            );

        rect()
            .width(Size::px(0.0))
            .height(Size::px(0.0))
            .maybe_child(insertion_bar)
            .child(ghost_pill)
            .into_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_rects() -> (DropRects, HashMap<SpaceId, String>) {
        let mut rects = DropRects {
            address_bar: Some(RectBounds {
                x: 12.0,
                y: 8.0,
                width: 220.0,
                height: 34.0,
            }),
            essentials: Some((
                RectBounds {
                    x: 12.0,
                    y: 52.0,
                    width: 220.0,
                    height: 44.0,
                },
                0,
            )),
            tab_list: Some((
                RectBounds {
                    x: 12.0,
                    y: 108.0,
                    width: 220.0,
                    height: 360.0,
                },
                SpaceId(1),
                2,
            )),
            page_area: Some(RectBounds {
                x: 244.0,
                y: 8.0,
                width: 960.0,
                height: 700.0,
            }),
            page_panes: vec![PagePaneDropRect {
                tab_id: TabId(10),
                view_id: Some(10),
                bounds: RectBounds {
                    x: 244.0,
                    y: 8.0,
                    width: 960.0,
                    height: 700.0,
                },
            }],
            ..DropRects::default()
        };
        rects.tab_rows.insert(
            TabId(10),
            TabRowDropRect {
                bounds: RectBounds {
                    x: 12.0,
                    y: 112.0,
                    width: 220.0,
                    height: 36.0,
                },
                space_id: SpaceId(1),
                drop_target: TabMoveTarget::Normal {
                    space_id: Some(SpaceId(1)),
                    index: 0,
                },
            },
        );
        rects.space_icons.insert(
            SpaceId(2),
            RectBounds {
                x: 110.0,
                y: 670.0,
                width: 24.0,
                height: 24.0,
            },
        );
        let mut names = HashMap::new();
        names.insert(SpaceId(1), "Personal".to_string());
        names.insert(SpaceId(2), "Work".to_string());
        (rects, names)
    }

    #[test]
    fn tab_row_splits_into_before_load_and_after_zones() {
        let (rects, names) = sample_rects();
        let link = DragPayload::Link {
            url: "https://zendia.dev".into(),
            title: None,
        };

        // Top 25% of tab row [112..148] -> insert before (index 0)
        let top = hit_test_drop_target(80.0, 116.0, &link, &rects, Some(SpaceId(1)), &names, false).unwrap();
        assert_eq!(
            top.target,
            DropTarget::TabList {
                target: TabMoveTarget::Normal {
                    space_id: Some(SpaceId(1)),
                    index: 0
                }
            }
        );
        assert_eq!(top.insertion_line_y, Some(112.0));

        // Middle 50% -> load in tab
        let mid = hit_test_drop_target(80.0, 130.0, &link, &rects, Some(SpaceId(1)), &names, false).unwrap();
        assert_eq!(mid.target, DropTarget::Tab { tab_id: TabId(10) });
        assert_eq!(mid.insertion_line_y, None);

        // Bottom 25% -> insert after (index 1)
        let bot = hit_test_drop_target(80.0, 144.0, &link, &rects, Some(SpaceId(1)), &names, false).unwrap();
        assert_eq!(
            bot.target,
            DropTarget::TabList {
                target: TabMoveTarget::Normal {
                    space_id: Some(SpaceId(1)),
                    index: 1
                }
            }
        );
        assert_eq!(bot.insertion_line_y, Some(148.0));
    }

    #[test]
    fn page_pane_distinguishes_file_interior_from_split_rim_and_links() {
        let (rects, names) = sample_rects();
        let files = DragPayload::Files {
            paths: vec![PathBuf::from("/tmp/doc.pdf")],
        };
        let link = DragPayload::Link {
            url: "https://zendia.dev".into(),
            title: None,
        };

        // File in interior of page -> Page drop (with live view_id).
        let center = hit_test_drop_target(700.0, 350.0, &files, &rects, Some(SpaceId(1)), &names, false).unwrap();
        assert_eq!(center.target, DropTarget::Page { tab_id: TabId(10) });
        assert_eq!(center.page_view_id, Some(10));

        // File on right 44px rim -> SplitEdge(Right).
        let rim = hit_test_drop_target(1190.0, 350.0, &files, &rects, Some(SpaceId(1)), &names, false).unwrap();
        assert_eq!(
            rim.target,
            DropTarget::SplitEdge {
                target_tab_id: TabId(10),
                zone: DropZone::Right
            }
        );

        // Link over right half of page -> SplitEdge(Right).
        let link_right = hit_test_drop_target(1050.0, 350.0, &link, &rects, Some(SpaceId(1)), &names, false).unwrap();
        assert_eq!(
            link_right.target,
            DropTarget::SplitEdge {
                target_tab_id: TabId(10),
                zone: DropZone::Right
            }
        );
    }

    #[test]
    fn text_drops_into_the_page_and_its_rim_still_splits() {
        let (rects, names) = sample_rects();
        let text = DragPayload::Text { text: "hello".into() };
        let inside = hit_test_drop_target(700.0, 350.0, &text, &rects, Some(SpaceId(1)), &names, false).unwrap();
        assert_eq!(inside.target, DropTarget::Page { tab_id: TabId(10) });
        assert_eq!(inside.hint, "Drop into the page");
        let rim = hit_test_drop_target(1190.0, 350.0, &text, &rects, Some(SpaceId(1)), &names, false).unwrap();
        assert!(matches!(rim.target, DropTarget::SplitEdge { .. }));
    }

    #[test]
    fn action_rows_and_site_icons_ask_instead_of_a_plain_drop() {
        let (mut rects, names) = sample_rects();
        let panel = RectBounds {
            x: 900.0,
            y: 60.0,
            width: 300.0,
            height: 600.0,
        };
        rects.agent_panel = Some(panel);
        rects.drop_actions = vec![
            DropActionRect {
                panel: ActionPanel::Agent,
                action: DropAction::Prompt("summarize".into()),
                label: "Summarize".into(),
                bounds: RectBounds {
                    x: 920.0,
                    y: 500.0,
                    width: 260.0,
                    height: 34.0,
                },
            },
            DropActionRect {
                panel: ActionPanel::Agent,
                action: DropAction::Prompt("describe".into()),
                label: "Describe".into(),
                bounds: RectBounds {
                    x: 920.0,
                    y: 534.0,
                    width: 260.0,
                    height: 34.0,
                },
            },
        ];
        let text = DragPayload::Text { text: "hello".into() };
        let row = hit_test_drop_target(1000.0, 510.0, &text, &rects, None, &names, false).unwrap();
        assert_eq!(row.target, DropTarget::AgentComposer);
        assert_eq!(row.action, Some(DropAction::Prompt("summarize".into())));
        assert_eq!(
            ask_for_hit(&row, &text),
            Some((DropAskTarget::Agent, Some("summarize".to_string())))
        );
        // A row whose prompt doesn't fit the payload is only the panel.
        let stale = hit_test_drop_target(1000.0, 540.0, &text, &rects, None, &names, false).unwrap();
        assert_eq!(stale.target, DropTarget::AgentComposer);
        assert_eq!(stale.action, None);
        // Plain text on the panel is added as it is; a tab's page is read.
        assert_eq!(ask_for_hit(&stale, &text), None);
        let tab = DragPayload::Tabs {
            tab_ids: vec![TabId(3)],
        };
        let tab_hit = hit_test_drop_target(1000.0, 200.0, &tab, &rects, None, &names, false).unwrap();
        assert_eq!(tab_hit.hint, "Mention this tab");
        assert_eq!(ask_for_hit(&tab_hit, &tab), Some((DropAskTarget::Agent, None)));

        // A web chat site's icon adds to that site.
        rects.agent_panel = None;
        rects.drop_actions.clear();
        rects.webchat_site_icons = vec![WebChatSiteIconRect {
            site_id: ChatSiteId::new("gemini"),
            site_name: "Gemini".into(),
            bounds: RectBounds {
                x: 950.0,
                y: 64.0,
                width: 30.0,
                height: 30.0,
            },
        }];
        let icon = hit_test_drop_target(960.0, 70.0, &text, &rects, None, &names, false).unwrap();
        assert_eq!(icon.hint, "Add to Gemini");
        assert_eq!(
            ask_for_hit(&icon, &text),
            Some((
                DropAskTarget::WebChat {
                    site_id: Some(ChatSiteId::new("gemini")),
                    all: false
                },
                None
            ))
        );
    }

    #[test]
    fn web_images_over_the_address_bar_offer_an_image_search() {
        let (rects, names) = sample_rects();
        let image = DragPayload::Image {
            url: Some("https://example.org/a.png".into()),
            path: None,
            title: None,
            source_tab_id: None,
            bytes: None,
            mime: None,
        };
        let bar = hit_test_drop_target(100.0, 20.0, &image, &rects, Some(SpaceId(1)), &names, false).unwrap();
        assert_eq!(bar.target, DropTarget::AddressBar);
        assert_eq!(bar.hint, "Search with this image");
    }

    #[test]
    fn address_bar_space_icon_and_library_shield_work() {
        let (mut rects, names) = sample_rects();
        let text = DragPayload::Text {
            text: "rust lang".into(),
        };

        let bar = hit_test_drop_target(100.0, 20.0, &text, &rects, Some(SpaceId(1)), &names, false).unwrap();
        assert_eq!(bar.target, DropTarget::AddressBar);

        let space = hit_test_drop_target(120.0, 680.0, &text, &rects, Some(SpaceId(1)), &names, false).unwrap();
        assert_eq!(space.target, DropTarget::SpaceIcon { space_id: SpaceId(2) });
        assert_eq!(space.hint, "Open in Work");

        // When Library panel covers the page area, drops over it do not fall through to Page.
        rects.library_panel = rects.page_area;
        let files = DragPayload::Files {
            paths: vec![PathBuf::from("/tmp/a.png")],
        };
        assert_eq!(
            hit_test_drop_target(700.0, 350.0, &files, &rects, Some(SpaceId(1)), &names, true),
            None
        );
    }

    #[test]
    fn webchat_stage_accepts_files_images_text_and_links_and_shields_underlying_page() {
        let (mut rects, names) = sample_rects();
        // Floating Web Chat panel on the right overlapping the page pane.
        rects.webchat_panel = Some(RectBounds {
            x: 820.0,
            y: 8.0,
            width: 380.0,
            height: 700.0,
        });
        rects.webchat_stage = Some(WebChatStageRect {
            bounds: RectBounds {
                x: 820.0,
                y: 96.0,
                width: 380.0,
                height: 612.0,
            },
            site_id: Some(ChatSiteId::new("claude")),
            site_name: "Claude".to_string(),
            view_id: Some(99),
        });

        let files = DragPayload::Files {
            paths: vec![PathBuf::from("/tmp/notes.pdf")],
        };
        let image = DragPayload::Image {
            url: Some("https://cdn.example.com/photo.png".into()),
            path: None,
            title: None,
            source_tab_id: Some(TabId(10)),
            bytes: None,
            mime: None,
        };
        let text = DragPayload::Text {
            text: "hello world".into(),
        };
        let link = DragPayload::Link {
            url: "https://example.org".into(),
            title: Some("Example".into()),
        };

        // Inside Web Chat stage -> WebChat target with exact hint strings.
        let hit_files = hit_test_drop_target(950.0, 300.0, &files, &rects, Some(SpaceId(1)), &names, false).unwrap();
        assert_eq!(
            hit_files.target,
            DropTarget::WebChat {
                site_id: Some(ChatSiteId::new("claude"))
            }
        );
        assert_eq!(hit_files.hint, "Drop to attach to Claude");
        assert_eq!(hit_files.page_view_id, Some(99));

        let hit_img = hit_test_drop_target(950.0, 300.0, &image, &rects, Some(SpaceId(1)), &names, false).unwrap();
        assert_eq!(
            hit_img.target,
            DropTarget::WebChat {
                site_id: Some(ChatSiteId::new("claude"))
            }
        );
        assert_eq!(hit_img.hint, "Drop to attach the image to Claude");

        // Plain text and links hit WebChat (falling through to the chat site, NOT splitting the tab behind it).
        let hit_text = hit_test_drop_target(950.0, 300.0, &text, &rects, Some(SpaceId(1)), &names, false).unwrap();
        assert_eq!(
            hit_text.target,
            DropTarget::WebChat {
                site_id: Some(ChatSiteId::new("claude"))
            }
        );
        assert_eq!(hit_text.hint, "Drop in Claude");

        let hit_link = hit_test_drop_target(950.0, 300.0, &link, &rects, Some(SpaceId(1)), &names, false).unwrap();
        assert_eq!(
            hit_link.target,
            DropTarget::WebChat {
                site_id: Some(ChatSiteId::new("claude"))
            }
        );

        // Over Web Chat header (outside stage) -> shielded (does NOT hit Page/SplitEdge underneath).
        assert_eq!(
            hit_test_drop_target(950.0, 40.0, &files, &rects, Some(SpaceId(1)), &names, false),
            None
        );
        assert_eq!(
            hit_test_drop_target(950.0, 40.0, &link, &rects, Some(SpaceId(1)), &names, false),
            None
        );

        // External browser image promise offers preview as Image before drop bytes arrive.
        let pending_img = payload_from_external(ExternalDndPayload::Pending(ExternalDndOfferKind {
            has_files_or_uris: true,
            has_moz_url: true,
            has_image_promise: true,
            has_image: true,
            has_text: true,
        }))
        .unwrap();
        assert_eq!(pending_img.0.webchat_attach_kind(), Some(WebChatAttachHintKind::Image));
        assert!(pending_img.2);

        // File manager drags offering both `text/uri-list` and raw `image/png` preview as Files so hovering over a
        // website targets `DropTarget::Page` rather than split-edge.
        let pending_file_img = payload_from_external(ExternalDndPayload::Pending(ExternalDndOfferKind {
            has_files_or_uris: true,
            has_moz_url: false,
            has_image_promise: false,
            has_image: true,
            has_text: true,
        }))
        .unwrap();
        assert!(matches!(pending_file_img.0, DragPayload::Files { .. }));
        assert!(pending_file_img.2);

        // Verify freya-winit MIME selection & parsing for image promise URLs and raw PNG payloads.
        assert_eq!(
            freya_winit::dnd::select_incoming_mime(&[
                "text/x-moz-url".into(),
                "application/x-moz-file-promise-url".into(),
                "text/plain".into(),
            ]),
            Some("application/x-moz-file-promise-url".into())
        );
        let utf16_url: Vec<u8> = "https://cdn.example.com/chart.png"
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        let parsed_url =
            freya_winit::dnd::parse_incoming_payload("application/x-moz-file-promise-url", &utf16_url).unwrap();
        let (img_payload, _, is_pending) = payload_from_external(parsed_url).unwrap();
        assert!(!is_pending);
        assert_eq!(img_payload.webchat_attach_kind(), Some(WebChatAttachHintKind::Image));

        let parsed_data = freya_winit::dnd::parse_incoming_payload(
            "application/x-moz-file-promise-url",
            b"data:image/png;base64,iVBORw0KGgo=",
        )
        .unwrap();
        let (data_payload, _, _) = payload_from_external(parsed_data).unwrap();
        assert!(matches!(data_payload, DragPayload::Image { title: None, .. }));

        let raw_png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let parsed_png = freya_winit::dnd::parse_incoming_payload("image/png", &raw_png).unwrap();
        assert_eq!(freya_winit::dnd::file_paths_for_platform_event(&parsed_png), None);
        let (png_payload, _, _) = payload_from_external(parsed_png).unwrap();
        assert_eq!(png_payload.webchat_attach_kind(), Some(WebChatAttachHintKind::Image));
    }

    #[test]
    fn background_tabs_accepts_full_card_file_drops_and_shields_main_window() {
        let (mut rects, names) = sample_rects();
        rects.background_tabs_open = true;
        rects.background_tab_pane = Some(PagePaneDropRect {
            tab_id: TabId(55),
            view_id: Some(550),
            bounds: RectBounds {
                x: 320.0,
                y: 72.0,
                width: 820.0,
                height: 600.0,
            },
        });
        rects.background_tabs_url_bar = Some((
            RectBounds {
                x: 420.0,
                y: 16.0,
                width: 520.0,
                height: 40.0,
            },
            Some(TabId(55)),
        ));
        rects.background_tab_rows.insert(
            TabId(56),
            RectBounds {
                x: 24.0,
                y: 160.0,
                width: 260.0,
                height: 46.0,
            },
        );

        let files = DragPayload::Files {
            paths: vec![PathBuf::from("/tmp/report.pdf")],
        };
        let link = DragPayload::Link {
            url: "https://example.org".into(),
            title: None,
        };
        let text = DragPayload::Text { text: "hello".into() };

        // File in interior of live background tab -> Page drop with its live view_id.
        let center = hit_test_drop_target(600.0, 320.0, &files, &rects, Some(SpaceId(1)), &names, false).unwrap();
        assert_eq!(center.target, DropTarget::Page { tab_id: TabId(55) });
        assert_eq!(center.page_view_id, Some(550));
        assert_eq!(center.hint, "Drop file on page");

        // File right against the edge of the background tab card -> STILL Page drop (never SplitEdge!).
        let edge = hit_test_drop_target(1135.0, 320.0, &files, &rects, Some(SpaceId(1)), &names, false).unwrap();
        assert_eq!(edge.target, DropTarget::Page { tab_id: TabId(55) });
        assert_eq!(edge.page_view_id, Some(550));

        // Text in live background tab -> Page drop.
        let text_hit = hit_test_drop_target(600.0, 320.0, &text, &rects, Some(SpaceId(1)), &names, false).unwrap();
        assert_eq!(text_hit.target, DropTarget::Page { tab_id: TabId(55) });

        // Link dropped onto live background tab -> navigates that background tab, preserving page_view_id self-drag guard.
        let link_hit = hit_test_drop_target(600.0, 320.0, &link, &rects, Some(SpaceId(1)), &names, false).unwrap();
        assert_eq!(link_hit.target, DropTarget::Tab { tab_id: TabId(55) });
        assert_eq!(link_hit.page_view_id, Some(550));
        assert_eq!(link_hit.action, Some(DropAction::DropOnBackgroundStage));

        // File dropped onto background tab rail row -> Tab drop targeting that background tab.
        let rail_hit = hit_test_drop_target(120.0, 180.0, &files, &rects, Some(SpaceId(1)), &names, false).unwrap();
        assert_eq!(rail_hit.target, DropTarget::Tab { tab_id: TabId(56) });
        assert_eq!(rail_hit.action, None);

        // File dropped onto background tabs URL bar -> loads in selected background tab, NOT main address bar.
        let bar_hit = hit_test_drop_target(600.0, 32.0, &files, &rects, Some(SpaceId(1)), &names, false).unwrap();
        assert_eq!(bar_hit.target, DropTarget::Tab { tab_id: TabId(55) });
        assert_eq!(bar_hit.action, Some(DropAction::LoadInBackgroundTab));

        // Underlying main window address bar, main tab rows, and main page pane outside the background card are shielded!
        assert_eq!(
            hit_test_drop_target(100.0, 20.0, &files, &rects, Some(SpaceId(1)), &names, false),
            None
        );
        assert_eq!(
            hit_test_drop_target(80.0, 130.0, &files, &rects, Some(SpaceId(1)), &names, false),
            None
        );
        assert_eq!(
            hit_test_drop_target(260.0, 350.0, &files, &rects, Some(SpaceId(1)), &names, false),
            None
        );

        // Empty hub stage (0 background tabs) -> OpenBackgroundTabs action.
        rects.background_tab_pane = None;
        rects.background_tabs_stage = Some((
            RectBounds {
                x: 24.0,
                y: 72.0,
                width: 1120.0,
                height: 600.0,
            },
            None,
        ));
        let empty_hit = hit_test_drop_target(600.0, 320.0, &files, &rects, Some(SpaceId(1)), &names, false).unwrap();
        assert_eq!(empty_hit.action, Some(DropAction::OpenBackgroundTabs));
    }
}
