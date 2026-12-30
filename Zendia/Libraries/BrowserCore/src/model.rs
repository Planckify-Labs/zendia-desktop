/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The data types that make up the browser core's model snapshot.
//!
//! Views read this model to draw windows, tabs, spaces, panels, and service state. None of these types depend on any UI
//! toolkit so headless runners and background services can share the crate.

use crate::address_bar::{SearchEngine, SearchSuggestionsState};
use crate::agent::{
    AgentDeclaredPage, AgentHtmlPage, AgentInstruction, AgentSelection, AgentTable, ContextChoice, SidePanelPrefs,
    SteerStatus, WorkSummary,
};
use crate::contributions::{
    Contributions, SidePanelId, ToolbarArea, ToolbarItem, ToolbarPlacement, ToolbarPlacementRules,
};
use crate::crash_reports::{CrashReportSummary, TabCrashOverlay, WebCompatReportDraft};
use crate::default_browser::DefaultBrowserState;
use crate::devtools::{CompositorLayersSnapshot, DevToolsState, ProcessSnapshot, TabPerformanceStats};
use crate::events::Event;
use crate::focus::FocusState;
use crate::ime::ImeCompositionState;
use crate::import::ImportDialogState;
use crate::input_state::{StatuslineAnnouncement, StatuslineSettings};
use crate::modules::{ExtensionCommand, ExtensionId, ExtensionInfo, ExtensionInstall, ExtensionPrompt};
use crate::onboarding::OnboardingState;
use crate::settings::BrowserSettings;
use crate::share::ShareSettings;
use crate::site_info::{SiteExtension, SiteInfo, TabContentBlocking, origin_for_url};
use crate::space_appearance::SpaceAppearance;
use crate::space_routing::SpaceRoutingSettings;
use crate::spellcheck::SpellCheckState;
use crate::split::Glance;
use crate::toasts::Toast;
use crate::translation::{TabTranslationState, TranslationState};
use std::collections::BTreeMap;

/// Stable identifier for a browser window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WindowId(pub u64);

/// Stable identifier for a workspace (space).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SpaceId(pub u64);

/// Stable identifier for a tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct TabId(pub u64);

/// Most folder levels the sidebar allows, the outermost folder included (Zen's `zen.folders.max-subfolders`).
pub const MAX_FOLDER_DEPTH: usize = 5;

/// Stable identifier for a tab folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FolderId(pub u64);

/// Stable identifier for a split view group.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SplitGroupId(pub u64);

/// Stable identifier for a download item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct DownloadId(pub u64);

/// Stable identifier for an item in the library's Media section.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LibraryMediaId(pub u64);

/// Stable identifier for a browsing history entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct HistoryEntryId(pub u64);

/// Stable identifier for a saved bookmark.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BookmarkId(pub u64);

/// Stable identifier for an active media playback session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MediaSessionId(pub u64);

/// Stable identifier for a sidebar notification card.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NotificationId(pub u64);

/// One clickable link row inside a [`SidebarNotification`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SidebarNotificationLink {
    pub label: String,
    pub icon: String,
    pub url: Option<String>,
    pub command: Option<String>,
    pub special: bool,
}

/// Core-published notification card displayed at the foot of the expanded sidebar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SidebarNotification {
    pub id: NotificationId,
    pub heading: String,
    pub links: Vec<SidebarNotificationLink>,
    pub auto_hide_ms: Option<u64>,
}

/// Destination section and insertion index for a `tab.move` reorder command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabMoveTarget {
    Normal { space_id: Option<SpaceId>, index: usize },
    Pinned { space_id: Option<SpaceId>, index: usize },
    Folder { folder_id: FolderId, index: usize },
    Essential { index: usize },
}

/// Stable identifier for an installed AI agent.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AgentId(pub String);

impl AgentId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }
}

/// Stable identifier for an agent conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ConversationId(pub u64);

/// Stable identifier for a single step within an agent conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StepId(pub u64);

/// Stable identifier for an LLM model offered by an agent.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ModelId(pub String);

impl ModelId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }
}

/// Stable identifier for a configured web chat site.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChatSiteId(pub String);

impl ChatSiteId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }
}

/// Identifies one of the browser's child processes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ServiceId {
    Hub,
    InputServer,
    AgentServer,
    ExtensionServer,
    SyncServer,
}

/// A top-level browser window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Window {
    pub id: WindowId,
    pub title: String,
    pub kind: crate::windows::WindowKind,
    pub is_private: bool,
    pub active_space: Option<SpaceId>,
    pub active_tab: Option<TabId>,
    /// Set for a [`crate::windows::WindowKind::Popup`] window.
    pub popup: Option<crate::windows::PopupWindow>,
}

impl Window {
    pub fn new_normal(id: WindowId, active_space: Option<SpaceId>, active_tab: Option<TabId>) -> Self {
        Self {
            id,
            title: crate::windows::WindowKind::Normal.window_title().to_string(),
            kind: crate::windows::WindowKind::Normal,
            is_private: false,
            active_space,
            active_tab,
            popup: None,
        }
    }

    pub fn new_blank(id: WindowId, active_space: Option<SpaceId>, active_tab: Option<TabId>) -> Self {
        Self {
            id,
            title: crate::windows::WindowKind::Blank.window_title().to_string(),
            kind: crate::windows::WindowKind::Blank,
            is_private: false,
            active_space,
            active_tab,
            popup: None,
        }
    }

    /// A popup window (see [`crate::windows::WindowKind::Popup`]), private when its opener is.
    pub fn new_popup(
        id: WindowId,
        active_space: Option<SpaceId>,
        is_private: bool,
        popup: crate::windows::PopupWindow,
    ) -> Self {
        Self {
            id,
            title: crate::windows::WindowKind::Popup.window_title().to_string(),
            kind: crate::windows::WindowKind::Popup,
            is_private,
            active_space,
            active_tab: None,
            popup: Some(popup),
        }
    }

    pub fn new_private(id: WindowId, active_space: Option<SpaceId>, active_tab: Option<TabId>) -> Self {
        Self {
            id,
            title: crate::windows::WindowKind::Private.window_title().to_string(),
            kind: crate::windows::WindowKind::Private,
            is_private: true,
            active_space,
            active_tab,
            popup: None,
        }
    }
}

/// Background gradient configuration for a space.
#[derive(Clone, Debug, PartialEq)]
pub struct SpaceGradient {
    pub stops: Vec<(u8, u8, u8)>,
    pub angle_deg: f32,
    pub opacity: f32,
}

/// A workspace grouping tabs, pinned tabs, and folders with its own theme tint.
#[derive(Clone, Debug, PartialEq)]
pub struct Space {
    pub id: SpaceId,
    pub name: String,
    pub icon: String,
    pub gradient: SpaceGradient,
    /// Last tab that was active while viewing this space, restored when switching back.
    pub last_active_tab: Option<TabId>,
}

/// Where a tab lives in the sidebar hierarchy, or [`TabKind::Background`] when kept strictly off the main tab list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabKind {
    Normal,
    Pinned,
    Essential,
    /// Managed exclusively inside the floating Background Tabs UI (never shown in the main sidebar tab list).
    Background,
}

/// Largest favicon side (in pixels) retained in memory and persisted to `session.json`.
/// Sidebar tiles render at 14–24 CSS px (up to 48 px at 2× DPI), so 64 px preserves full sharpness
/// while preventing oversized 512×512 site icons from pinning megabytes of RAM per tab.
pub const MAX_FAVICON_SIDE: u32 = 64;

fn favicon_bytes_hash(bytes: &[u8]) -> u64 {
    // 64-bit FNV-1a: fast, deterministic, allocation-free hash for weak-interning favicon payloads.
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn intern_favicon_payload(width: u32, height: u32, deflated: Vec<u8>) -> std::sync::Arc<[u8]> {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock, Weak};

    type Pool = HashMap<(u32, u32, u64), Vec<Weak<[u8]>>>;
    static POOL: OnceLock<Mutex<Pool>> = OnceLock::new();

    let key = (width, height, favicon_bytes_hash(&deflated));
    let pool = POOL.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = pool.lock().unwrap_or_else(|e| e.into_inner());
    let bucket = guard.entry(key).or_default();
    let mut found: Option<Arc<[u8]>> = None;
    bucket.retain(|weak| {
        if let Some(arc) = weak.upgrade() {
            if found.is_none() && arc.as_ref() == deflated.as_slice() {
                found = Some(arc);
            }
            true
        } else {
            false
        }
    });
    if let Some(arc) = found {
        return arc;
    }
    let arc: Arc<[u8]> = deflated.into();
    bucket.push(Arc::downgrade(&arc));
    // Periodically prune empty buckets so closed tabs never leave stale map slots behind.
    if guard.len() > 256 {
        guard.retain(|_, list| {
            list.retain(|weak| weak.strong_count() > 0);
            !list.is_empty()
        });
    }
    arc
}

/// Premultiplied box-filter downscale so neither side exceeds `max_side`.
fn shrink_rgba(width: u32, height: u32, rgba: Vec<u8>, max_side: u32) -> (u32, u32, Vec<u8>) {
    let largest = width.max(height);
    if largest <= max_side || max_side == 0 {
        return (width, height, rgba);
    }
    let out_w = (u64::from(width) * u64::from(max_side) / u64::from(largest)).max(1) as u32;
    let out_h = (u64::from(height) * u64::from(max_side) / u64::from(largest)).max(1) as u32;
    let mut out = Vec::with_capacity((out_w * out_h * 4) as usize);
    for oy in 0..out_h {
        let y0 = oy * height / out_h;
        let y1 = ((oy + 1) * height / out_h).max(y0 + 1);
        for ox in 0..out_w {
            let x0 = ox * width / out_w;
            let x1 = ((ox + 1) * width / out_w).max(x0 + 1);
            let (mut r, mut g, mut b, mut a, mut n) = (0u64, 0u64, 0u64, 0u64, 0u64);
            for y in y0..y1.min(height) {
                for x in x0..x1.min(width) {
                    let i = ((y * width + x) * 4) as usize;
                    let alpha = u64::from(rgba[i + 3]);
                    r += u64::from(rgba[i]) * alpha;
                    g += u64::from(rgba[i + 1]) * alpha;
                    b += u64::from(rgba[i + 2]) * alpha;
                    a += alpha;
                    n += 1;
                }
            }
            match (r.checked_div(a), g.checked_div(a), b.checked_div(a)) {
                (Some(r), Some(g), Some(b)) => {
                    out.extend_from_slice(&[r as u8, g as u8, b as u8, (a / n.max(1)) as u8])
                }
                _ => out.extend_from_slice(&[0, 0, 0, 0]),
            }
        }
    }
    (out_w, out_h, out)
}

/// A page's own favicon: straight (not premultiplied) RGBA8888, stored deflate-compressed and
/// content-interned at rest so hundreds of unloaded tabs in folders keep favicons in kilobytes
/// instead of megabytes and identical site icons share one allocation and GPU texture.
#[derive(Clone)]
pub struct FaviconImage {
    pub width: u32,
    pub height: u32,
    compressed_rgba: std::sync::Arc<[u8]>,
}

impl PartialEq for FaviconImage {
    fn eq(&self, other: &Self) -> bool {
        self.width == other.width
            && self.height == other.height
            && (std::sync::Arc::ptr_eq(&self.compressed_rgba, &other.compressed_rgba)
                || self.compressed_rgba == other.compressed_rgba)
    }
}

impl Eq for FaviconImage {}

impl FaviconImage {
    /// Returns `None` when `rgba` does not hold exactly `width * height` pixels.
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        use std::io::Write as _;
        let expected = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
        if width == 0 || height == 0 || rgba.len() != expected {
            return None;
        }
        let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&rgba).ok()?;
        let deflated = encoder.finish().ok()?;
        Some(Self {
            width,
            height,
            compressed_rgba: intern_favicon_payload(width, height, deflated),
        })
    }

    /// Creates a favicon capped so neither dimension exceeds `max_side` (downscaling if larger).
    pub fn new_capped(width: u32, height: u32, rgba: Vec<u8>, max_side: u32) -> Option<Self> {
        let expected = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
        if width == 0 || height == 0 || rgba.len() != expected {
            return None;
        }
        let (w, h, shrunk) = shrink_rgba(width, height, rgba, max_side);
        Self::new(w, h, shrunk)
    }

    /// Wraps pre-deflated RGBA8888 bytes (e.g., directly from `session.json`) without inflating
    /// them at startup. Decompression happens lazily only when the icon is actually painted.
    pub fn from_deflated(width: u32, height: u32, deflated: Vec<u8>) -> Option<Self> {
        let _ = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
        if width == 0 || height == 0 || deflated.is_empty() {
            return None;
        }
        Some(Self {
            width,
            height,
            compressed_rgba: intern_favicon_payload(width, height, deflated),
        })
    }

    /// Inflates the stored straight RGBA8888 pixels (`width * height * 4` bytes).
    pub fn decode_rgba(&self) -> Option<Vec<u8>> {
        use std::io::Read as _;
        let expected = (self.width as usize)
            .checked_mul(self.height as usize)?
            .checked_mul(4)?;
        let mut rgba = Vec::with_capacity(expected);
        let limit = (expected as u64).saturating_add(1);
        flate2::read::DeflateDecoder::new(self.compressed_rgba.as_ref())
            .take(limit)
            .read_to_end(&mut rgba)
            .ok()?;
        (rgba.len() == expected).then_some(rgba)
    }

    /// Raw deflate-compressed RGBA8888 payload (ready for base64 serialization in `session.json`).
    pub fn deflated_bytes(&self) -> &[u8] {
        &self.compressed_rgba
    }

    /// Shared interned payload handle, used by UI favicon caches for O(1) pointer identity & dedup.
    pub fn compressed_arc(&self) -> &std::sync::Arc<[u8]> {
        &self.compressed_rgba
    }
}

impl std::fmt::Debug for FaviconImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "FaviconImage({}x{}, {}B)",
            self.width,
            self.height,
            self.compressed_rgba.len()
        )
    }
}

/// Lossless, deflate-compressed, reference-counted storage for a tab's hex-encoded
/// `WebView::SessionHistorySnapshot`. Keeps hundreds of unloaded folder tabs compact in RAM
/// (~10×–20× smaller than uncompressed hex strings) and makes cloning across `StubBackend`
/// and `HubTabAdapter` an O(1) refcount bump.
#[derive(Clone)]
pub struct SessionHistoryBlob {
    data: std::sync::Arc<[u8]>,
}

const HISTORY_TAG_RAW: u8 = 0;
const HISTORY_TAG_HEX_DEFLATED: u8 = 1;
const HISTORY_TAG_UTF8_DEFLATED: u8 = 2;

fn decode_lowercase_hex(hex: &str) -> Option<Vec<u8>> {
    let bytes = hex.as_bytes();
    if bytes.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let nibble = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            _ => None,
        }
    };
    for pair in bytes.chunks_exact(2) {
        out.push((nibble(pair[0])? << 4) | nibble(pair[1])?);
    }
    Some(out)
}

fn encode_lowercase_hex(raw: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(raw.len() * 2);
    for &b in raw {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

impl SessionHistoryBlob {
    pub fn from_hex(hex: &str) -> Self {
        use std::io::Write as _;
        if hex.len() <= 32 {
            let mut buf = Vec::with_capacity(1 + hex.len());
            buf.push(HISTORY_TAG_RAW);
            buf.extend_from_slice(hex.as_bytes());
            return Self { data: buf.into() };
        }
        let (tag, payload_bytes): (u8, std::borrow::Cow<'_, [u8]>) = match decode_lowercase_hex(hex) {
            Some(raw) => (HISTORY_TAG_HEX_DEFLATED, std::borrow::Cow::Owned(raw)),
            None => (HISTORY_TAG_UTF8_DEFLATED, std::borrow::Cow::Borrowed(hex.as_bytes())),
        };
        let mut buf = Vec::with_capacity(1 + payload_bytes.len() / 4);
        buf.push(tag);
        let mut encoder = flate2::write::DeflateEncoder::new(buf, flate2::Compression::fast());
        if encoder.write_all(&payload_bytes).is_ok()
            && let Ok(finished) = encoder.finish()
            && finished.len() < 1 + hex.len()
        {
            return Self { data: finished.into() };
        }
        let mut raw = Vec::with_capacity(1 + hex.len());
        raw.push(HISTORY_TAG_RAW);
        raw.extend_from_slice(hex.as_bytes());
        Self { data: raw.into() }
    }

    pub fn to_hex(&self) -> String {
        use std::io::Read as _;
        let Some((&tag, rest)) = self.data.split_first() else {
            return String::new();
        };
        match tag {
            HISTORY_TAG_RAW => String::from_utf8_lossy(rest).into_owned(),
            HISTORY_TAG_HEX_DEFLATED => {
                let mut raw = Vec::new();
                if flate2::read::DeflateDecoder::new(rest).read_to_end(&mut raw).is_ok() {
                    encode_lowercase_hex(&raw)
                } else {
                    String::new()
                }
            }
            HISTORY_TAG_UTF8_DEFLATED => {
                let mut text = String::new();
                if flate2::read::DeflateDecoder::new(rest)
                    .read_to_string(&mut text)
                    .is_ok()
                {
                    text
                } else {
                    String::new()
                }
            }
            _ => String::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.data.len() <= 1
    }

    pub fn compressed_len(&self) -> usize {
        self.data.len()
    }
}

impl PartialEq for SessionHistoryBlob {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.data, &other.data) || self.data == other.data
    }
}

impl Eq for SessionHistoryBlob {}

impl std::fmt::Debug for SessionHistoryBlob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SessionHistoryBlob({}B)", self.data.len())
    }
}

/// A single browser tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tab {
    pub id: TabId,
    /// The Hub view backing this tab, when attached to a live engine.
    pub view_id: Option<u64>,
    pub space_id: Option<SpaceId>,
    pub folder_id: Option<FolderId>,
    pub split_group_id: Option<SplitGroupId>,
    pub kind: TabKind,
    pub title: String,
    /// User-assigned custom title from `tab.rename`, preserved across page title updates.
    pub custom_title: Option<String>,
    pub url: String,
    /// Icon name of a built-in favicon (sample data, internal pages); `favicon_image` wins when the page has one.
    pub favicon: Option<String>,
    /// The page's own favicon from the engine.
    pub favicon_image: Option<FaviconImage>,
    pub is_loading: bool,
    pub can_navigate_back: bool,
    pub can_navigate_forward: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub is_node_picker_active: bool,
    pub is_audible: bool,
    pub is_muted: bool,
    pub closing: bool,
}

impl Tab {
    /// Human-readable label shown in tab strips and pickers.
    pub fn display_title(&self) -> String {
        if let Some(custom) = &self.custom_title
            && !custom.is_empty()
        {
            custom.clone()
        } else if !self.title.is_empty() {
            self.title.clone()
        } else if !self.url.is_empty() && self.url != "about:blank" {
            self.url.clone()
        } else {
            "New Tab".to_string()
        }
    }
}

/// An essential tab tile pinned across spaces at the top of the sidebar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Essential {
    pub tab_id: TabId,
    pub order: usize,
}

/// A tab pinned to a specific space.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinnedTab {
    pub tab_id: TabId,
    pub space_id: SpaceId,
    pub order: usize,
}

/// A collapsible folder of tabs inside a space.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder {
    pub id: FolderId,
    pub space_id: SpaceId,
    pub name: String,
    pub icon: String,
    pub collapsed: bool,
    pub tab_ids: Vec<TabId>,
}

/// How panes in a split group are arranged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitDirection {
    /// Panes side by side (Zen's `vsep`).
    Horizontal,
    /// Panes stacked (Zen's `hsep`).
    Vertical,
    /// Two columns, as in Zen's grid.
    Grid,
}

/// A set of tabs displayed side by side in the page area.
#[derive(Clone, Debug, PartialEq)]
pub struct SplitGroup {
    pub id: SplitGroupId,
    pub space_id: SpaceId,
    pub direction: SplitDirection,
    pub tab_ids: Vec<TabId>,
    pub ratios: Vec<f32>,
    /// Recursive split layout tree (`nsSplitNode` / `nsSplitLeafNode`, `WIN-10`, `WIN-17`).
    pub tree: Option<crate::split::SplitNode>,
    /// Tab currently filling the split view (`wf` / chip zoom, `WIN-09`, `WIN-14`).
    pub zoomed_tab: Option<TabId>,
}

pub use zendia_download_protocol::{
    ChecksumAlgorithm, DownloadErrorKind, DownloadKind, DownloadLogEntry, DownloadLogLevel,
    SegmentSnapshot as DownloadSegment,
};

/// Which subsystem owns and drives a download's network/disk lifecycle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadOwner {
    /// Driven out-of-process by `zendia-download-server` (or `zendia-torrent-server` in D6).
    #[default]
    Engine,
    /// Kept inside Ladybird's `FileDownloader` (`blob:`, `data:`, `POST`, or declined offers) and mirrored into the list.
    Page,
}

/// Structured error metadata stored on a failed download row.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DownloadError {
    pub kind: DownloadErrorKind,
    pub message: String,
    pub retryable: bool,
}

/// Expected and/or verified digest metadata stored on a download row.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DownloadChecksum {
    pub algorithm: ChecksumAlgorithm,
    #[serde(default)]
    pub expected_hex: Option<String>,
    #[serde(default)]
    pub computed_hex: Option<String>,
    #[serde(default)]
    pub verified: Option<bool>,
}

/// Lifecycle state of a download.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DownloadStatus {
    #[default]
    Queued,
    Probing,
    InProgress,
    Completed,
    Paused,
    Verifying,
    WaitingToRetry {
        retry_at_unix: u64,
        attempt: u32,
    },
    Failed {
        reason: String,
    },
    Damaged {
        reason: String,
    },
    Cancelled,
}

fn default_eight_connections() -> u32 {
    8
}

/// A file download shown in the library and download indicators.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Download {
    pub id: DownloadId,
    pub filename: String,
    pub url: String,
    #[serde(default)]
    pub final_url: Option<String>,
    pub bytes_received: u64,
    #[serde(default)]
    pub total_bytes: Option<u64>,
    pub status: DownloadStatus,
    #[serde(default)]
    pub target_path: Option<String>,
    #[serde(default)]
    pub speed_bytes_per_sec: Option<u64>,
    #[serde(default)]
    pub average_speed_bytes_per_sec: Option<u64>,
    #[serde(default)]
    pub speed_history: Vec<u64>,
    #[serde(default)]
    pub speed_limit_bytes_per_sec: Option<u64>,
    #[serde(default)]
    pub updated_at_unix: u64,
    #[serde(default)]
    pub file_exists: bool,
    #[serde(default)]
    pub open_when_done: bool,
    /// Whether the stub backend should advance this download on `download.tick`.
    #[serde(default)]
    pub simulated: bool,
    #[serde(default)]
    pub is_endless: bool,
    #[serde(default)]
    pub accepts_ranges: Option<bool>,
    #[serde(default)]
    pub etag: Option<String>,
    #[serde(default)]
    pub last_modified: Option<String>,
    #[serde(default)]
    pub kind: DownloadKind,
    #[serde(default)]
    pub owner: DownloadOwner,
    /// Upstream `FileDownloader` id when `owner == DownloadOwner::Page`.
    #[serde(default)]
    pub hub_download_id: Option<u64>,
    #[serde(default)]
    pub origin_url: Option<String>,
    #[serde(default)]
    pub origin_tab: Option<TabId>,
    #[serde(default)]
    pub referrer: Option<String>,
    /// Transient session cookies used while transferring; never persisted to `downloads.json`.
    #[serde(skip_serializing, default)]
    pub cookie_header: Option<String>,
    #[serde(default)]
    pub user_agent: Option<String>,
    #[serde(default)]
    pub target_folder: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub queue_id: Option<String>,
    #[serde(default = "default_eight_connections")]
    pub connections_requested: u32,
    #[serde(default)]
    pub connections_active: u32,
    #[serde(default)]
    pub host_connection_limit: Option<u32>,
    #[serde(default)]
    pub segments: Vec<DownloadSegment>,
    #[serde(default)]
    pub eta_secs: Option<u64>,
    #[serde(default)]
    pub error_info: Option<DownloadError>,
    #[serde(default)]
    pub checksum: Option<DownloadChecksum>,
    #[serde(default)]
    pub log_entries: Vec<DownloadLogEntry>,
    #[serde(default)]
    pub added_at_unix: u64,
    #[serde(default)]
    pub finished_at_unix: Option<u64>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub is_private: bool,
    #[serde(default)]
    pub server_ip: Option<String>,
    #[serde(default)]
    pub server_country: Option<String>,
    #[serde(default)]
    pub debrid_service: Option<String>,
    /// Set once the engine handed this download to Ladybird after a bot check refused it, so it happens only once.
    #[serde(default)]
    pub browser_retry_tried: bool,
    /// What a torrent row knows beyond a plain download (`kind: Torrent`).
    #[serde(default)]
    pub torrent: Option<crate::downloads::torrents::TorrentInfo>,
    /// This download's own finish actions, over the defaults.
    #[serde(default)]
    pub finish: Option<crate::downloads::finish::FinishActions>,
    /// Where the file goes once finished (a move or rename asked for while it ran).
    #[serde(default)]
    pub pending_move: Option<String>,
    /// Entries of a ZIP on a server this row fetches and extracts (instead of the whole file).
    #[serde(default)]
    pub remote_zip_entries: Option<Vec<usize>>,
    /// A video download's job (yt-dlp's selector and options) as JSON, run again on retry.
    #[serde(default)]
    pub video_job: Option<String>,
    /// Downloaded from the host directly, not through a debrid account that supports it.
    #[serde(default)]
    pub debrid_direct: bool,
    /// A torrent sent to a debrid account (its job as JSON, without the secret).
    #[serde(default)]
    pub debrid_torrent: Option<String>,
    /// Testing, repairing or extracting the finished archive.
    #[serde(default)]
    pub archive: Option<crate::downloads::archives::ArchiveStatus>,
}

impl Default for Download {
    fn default() -> Self {
        Self {
            id: DownloadId(0),
            filename: String::new(),
            url: String::new(),
            final_url: None,
            bytes_received: 0,
            total_bytes: None,
            status: DownloadStatus::Queued,
            target_path: None,
            speed_bytes_per_sec: None,
            average_speed_bytes_per_sec: None,
            speed_history: Vec::new(),
            speed_limit_bytes_per_sec: None,
            updated_at_unix: 0,
            file_exists: false,
            open_when_done: false,
            simulated: false,
            is_endless: false,
            accepts_ranges: None,
            etag: None,
            last_modified: None,
            kind: DownloadKind::Http,
            owner: DownloadOwner::Engine,
            hub_download_id: None,
            origin_url: None,
            origin_tab: None,
            referrer: None,
            cookie_header: None,
            user_agent: None,
            target_folder: None,
            category: None,
            queue_id: None,
            connections_requested: 8,
            connections_active: 0,
            host_connection_limit: None,
            segments: Vec::new(),
            eta_secs: None,
            error_info: None,
            checksum: None,
            log_entries: Vec::new(),
            added_at_unix: 0,
            finished_at_unix: None,
            description: String::new(),
            is_private: false,
            server_ip: None,
            server_country: None,
            debrid_service: None,
            browser_retry_tried: false,
            torrent: None,
            finish: None,
            pending_move: None,
            remote_zip_entries: None,
            video_job: None,
            debrid_direct: false,
            debrid_torrent: None,
            archive: None,
        }
    }
}

/// A visited page recorded in browsing history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    pub id: HistoryEntryId,
    pub url: String,
    pub title: String,
    pub visited_at_unix: u64,
    pub visit_count: u32,
}

/// A saved bookmark entry owned by the browser core.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bookmark {
    pub id: BookmarkId,
    pub url: String,
    pub title: String,
    pub favicon: Option<String>,
    /// The folder's title, for views that only show it.
    pub folder: Option<String>,
    pub created_at_unix: u64,
    /// The [`BookmarkFolder`] it is in.
    pub folder_id: u64,
    /// The spaces it belongs to (the bookmark panel's "Spaces" row); empty means every space.
    pub spaces: Vec<SpaceId>,
}

/// The root folders every profile has, as Firefox names them.
pub const BOOKMARKS_TOOLBAR: u64 = 1;
pub const BOOKMARKS_MENU: u64 = 2;
pub const OTHER_BOOKMARKS: u64 = 3;

/// A bookmark folder; the three roots have no parent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BookmarkFolder {
    pub id: u64,
    pub title: String,
    pub parent: Option<u64>,
}

/// The three root folders.
pub fn root_bookmark_folders() -> Vec<BookmarkFolder> {
    [
        (BOOKMARKS_TOOLBAR, "Bookmarks Toolbar"),
        (BOOKMARKS_MENU, "Bookmarks Menu"),
        (OTHER_BOOKMARKS, "Other Bookmarks"),
    ]
    .into_iter()
    .map(|(id, title)| BookmarkFolder {
        id,
        title: title.to_string(),
        parent: None,
    })
    .collect()
}

/// Media currently playing in a tab, surfaced in the sidebar media controls and system now-playing (MPRIS).
#[derive(Clone, Debug, PartialEq)]
pub struct MediaSession {
    pub id: MediaSessionId,
    pub tab_id: TabId,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// `file://` or `https://` artwork URL when supplied by the page's Media Session metadata.
    pub artwork_url: Option<String>,
    pub is_playing: bool,
    pub is_muted: bool,
    pub position_secs: f32,
    pub duration_secs: Option<f32>,
    pub playback_rate: f32,
    /// True for livestreams (infinite or `>= 900_000 s` duration): hides time and seek bar.
    pub is_live: bool,
    pub has_previous: bool,
    pub has_next: bool,
    pub can_seek: bool,
    pub supports_pip: bool,
    /// True once playback has survived Zen's 1 s confirmation window (or for sample/gallery sessions).
    pub confirmed: bool,
    /// True while this tab's video is shown in Picture-in-Picture (hides the sidebar card).
    pub in_pip: bool,
    /// True while this tab's video is fullscreen (hides the sidebar card).
    pub in_fullscreen: bool,
    /// Set when the user closes the controls; cleared when the media plays again.
    pub dismissed: bool,
    /// True while the tab is capturing the microphone.
    pub sharing_mic: bool,
    /// True while the tab is capturing the camera.
    pub sharing_camera: bool,
    /// True when the tab's microphone capture is muted from the media controls card.
    pub mic_muted: bool,
    /// True when the tab's camera capture is muted from the media controls card.
    pub camera_muted: bool,
}

/// An available AI agent that can run sessions in Zendia.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub id: AgentId,
    pub name: String,
    pub description: String,
    pub icon: String,
    pub accent_rgb: (u8, u8, u8),
    pub available: bool,
}

/// What kind of work a conversation step represents.
#[derive(Clone, Debug, PartialEq)]
pub enum StepKind {
    UserPrompt,
    Thinking,
    ToolCall { tool: String },
    Response,
    Confirmation { prompt: String, resolved: Option<bool> },
    AgentTable(AgentTable),
    DeclaredPage(AgentDeclaredPage),
    HtmlPage(AgentHtmlPage),
    Note,
    Error,
}

/// Execution state of a conversation step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepStatus {
    Pending,
    Running,
    Completed,
    Failed,
    WaitingForUser,
}

/// One entry in an agent conversation's trace.
#[derive(Clone, Debug, PartialEq)]
pub struct ConversationStep {
    pub id: StepId,
    pub kind: StepKind,
    pub summary: String,
    pub detail: Option<String>,
    pub status: StepStatus,
    /// Filenames attached to a user prompt step.
    pub files: Vec<String>,
    /// Delivery state when a user message was sent while the agent was still working.
    pub steer: Option<SteerStatus>,
    /// True while a response step is actively streaming in (enables partial Markdown and veil fade).
    pub streaming: bool,
    /// True for steps produced by the internal browser subagent (hidden from the Agent panel in release builds).
    pub subagent: bool,
}

impl ConversationStep {
    pub fn simple(id: StepId, kind: StepKind, summary: impl Into<String>, status: StepStatus) -> Self {
        Self {
            id,
            kind,
            summary: summary.into(),
            detail: None,
            status,
            files: Vec::new(),
            steer: None,
            streaming: false,
            subagent: false,
        }
    }
}

/// Aggregate state of an agent conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConversationStatus {
    Idle,
    Working,
    WaitingForUser,
    Finished,
    Stopped,
}

/// A single conversation with an AI agent, optionally scoped to a tab.
#[derive(Clone, Debug, PartialEq)]
pub struct Conversation {
    pub id: ConversationId,
    pub agent_id: AgentId,
    pub tab_id: Option<TabId>,
    pub title: String,
    pub model_id: ModelId,
    pub status: ConversationStatus,
    pub steps: Vec<ConversationStep>,
    /// True when the agent finished or updated while the panel was closed.
    pub unseen: bool,
    /// Elapsed working time in seconds for the current turn (drives the working clock and pill).
    pub elapsed_secs: u64,
}

/// Reasoning effort setting exposed by the model card.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ModelEffort {
    None,
    Minimal,
    Low,
    Medium,
    High,
    XHigh,
    Max,
    Ultra,
}

impl ModelEffort {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
            Self::Max => "max",
            Self::Ultra => "ultra",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Minimal => "Minimal",
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
            Self::XHigh => "X-High",
            Self::Max => "Max",
            Self::Ultra => "Ultra",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "none" => Some(Self::None),
            "minimal" => Some(Self::Minimal),
            "low" => Some(Self::Low),
            "medium" => Some(Self::Medium),
            "high" => Some(Self::High),
            "xhigh" | "x-high" => Some(Self::XHigh),
            "max" => Some(Self::Max),
            "ultra" => Some(Self::Ultra),
            _ => None,
        }
    }
}

/// Public metadata for a selectable language model (API keys never leave AgentServer).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelInfo {
    pub id: ModelId,
    pub name: String,
    pub provider: String,
    pub context_window: u32,
    pub effort: ModelEffort,
    pub section: Option<String>,
    pub detail: Option<String>,
    pub efforts: Vec<ModelEffort>,
    pub context_choices: Vec<ContextChoice>,
    pub supports_images: bool,
    pub supports_video: bool,
    pub supports_audio: bool,
    pub supports_pdf: bool,
    pub inputs_known: bool,
}

impl ModelInfo {
    pub fn simple(
        id: ModelId,
        name: impl Into<String>,
        provider: impl Into<String>,
        context_window: u32,
        effort: ModelEffort,
    ) -> Self {
        Self {
            id,
            name: name.into(),
            provider: provider.into(),
            context_window,
            effort,
            section: None,
            detail: None,
            efforts: vec![ModelEffort::Low, ModelEffort::Medium, ModelEffort::High],
            context_choices: Vec::new(),
            supports_images: true,
            supports_video: false,
            supports_audio: false,
            supports_pdf: true,
            inputs_known: true,
        }
    }
}

/// A web chat website loaded inside the web chat side panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatSite {
    pub id: ChatSiteId,
    pub name: String,
    pub url: String,
    pub icon: String,
    pub accent_hex: String,
    pub is_custom: bool,
}

/// Health state of one of Zendia's background service processes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServiceStatus {
    Running,
    Starting,
    Restarting,
    Stopped { reason: Option<String> },
}

impl ServiceStatus {
    const NOT_STARTED: &str = "Starts when it is first used";

    /// A service that nothing has needed yet. Its first command starts it.
    pub fn not_started() -> Self {
        Self::Stopped {
            reason: Some(Self::NOT_STARTED.to_string()),
        }
    }

    pub fn is_not_started(&self) -> bool {
        matches!(self, Self::Stopped { reason: Some(reason) } if reason == Self::NOT_STARTED)
    }

    /// Whether the service stopped although it was needed. One that hasn't been needed yet still takes commands.
    pub fn is_down(&self) -> bool {
        matches!(self, Self::Stopped { .. }) && !self.is_not_started()
    }
}

/// Current status of a child service, shown by service-backed surfaces.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceState {
    pub service: ServiceId,
    pub status: ServiceStatus,
}

/// Keyboard input mode published by InputServer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InputMode {
    #[default]
    Normal,
    Insert,
    Visual,
    Explorer,
    Toolbar,
    Library,
    Window,
}

/// One next-key suggestion shown in the which-key popup, published by InputServer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WhichKeyEntry {
    pub key: String,
    pub description: String,
    pub is_group: bool,
}

/// Active which-key popup state published by InputServer when waiting on a multi-key chord.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WhichKeyState {
    pub title: String,
    pub entries: Vec<WhichKeyEntry>,
}

/// User-selected color scheme preference stored in profile settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeScheme {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeScheme {
    /// Its name in commands and settings, Zendia's and the engine's.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "system" => Some(Self::System),
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            _ => None,
        }
    }
}

/// Color override for either both schemes or a light/dark pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThemeColorOverride {
    Single(String),
    Pair { light: String, dark: String },
}

/// Role override pointing at a palette entry, another role, a `#rrggbb` hex color, or a light/dark pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThemeRoleOverride {
    Single(String),
    Pair { light: String, dark: String },
}

/// Glass surface tuning overrides (matching `zendia.theme`'s `glass` block).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThemeGlassOverrides {
    /// Surface opacity in `0.0..=1.0`.
    pub opacity: Option<f32>,
    /// Backdrop blur radius in logical pixels (`>= 0.0`).
    pub blur: Option<f32>,
}

/// User overrides layered over Zendia's default Tokyonight theme.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThemeOverrides {
    pub palette: BTreeMap<String, ThemeColorOverride>,
    pub roles: BTreeMap<String, ThemeRoleOverride>,
    pub glass: ThemeGlassOverrides,
    pub agents: BTreeMap<String, String>,
}

/// Profile theme settings owned by the browser core and resolved by views.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThemeSettings {
    pub scheme: ThemeScheme,
    /// What websites are asked to show: `System` is the scheme Zendia has. The engine keeps this setting
    /// (`appearance.websiteColorScheme`), and `about:settings` changes it too, so this only mirrors it.
    pub websites: ThemeScheme,
    pub overrides: ThemeOverrides,
}

/// Default expanded sidebar width in logical pixels (matching Zen's Linux default).
pub const SIDEBAR_DEFAULT_WIDTH: f32 = 186.0;
/// Minimum expanded sidebar width in logical pixels (matching `--zen-toolbox-min-width`).
pub const SIDEBAR_MIN_WIDTH: f32 = 163.0;
/// Maximum expanded sidebar width in logical pixels (matching `zen.view.sidebar-expanded.max-width`).
pub const SIDEBAR_MAX_WIDTH: f32 = 500.0;
/// Fixed width of the collapsed icon-only sidebar in logical pixels (`48px` tab column + `6px` padding each side).
pub const SIDEBAR_COLLAPSED_WIDTH: f32 = 60.0;

/// Toolbar layout mode, corresponding to Zen's `zen.view.use-single-toolbar` and `zen.view.sidebar-expanded`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ToolbarLayout {
    /// Buttons and address bar sit inside the expanded sidebar with no top toolbar.
    #[default]
    Single,
    /// Full-width top toolbar paired with an expanded vertical tab sidebar.
    Multiple,
    /// Full-width top toolbar paired with a collapsed icon-only sidebar.
    Collapsed,
}

/// Horizontal edge of the window where the vertical sidebar sits (`zen.tabs.vertical.right-side`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SidebarSide {
    #[default]
    Left,
    Right,
}

/// What compact mode hides (`zen.view.compact.hide-tabbar` and `zen.view.compact.hide-toolbar`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CompactHide {
    /// The sidebar and the top toolbar.
    Both,
    #[default]
    Sidebar,
    Toolbar,
}

impl CompactHide {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Both => "both",
            Self::Sidebar => "sidebar",
            Self::Toolbar => "toolbar",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "both" => Some(Self::Both),
            "sidebar" | "tabbar" => Some(Self::Sidebar),
            "toolbar" => Some(Self::Toolbar),
            _ => None,
        }
    }
}

/// Profile layout settings owned by the browser core and read by views.
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutSettings {
    pub toolbar_layout: ToolbarLayout,
    pub sidebar_side: SidebarSide,
    pub sidebar_expanded: bool,
    pub sidebar_width: f32,
    /// Compact mode: the page card fills the window and the chrome slides out when the pointer reaches its edge.
    pub compact_mode: bool,
    pub compact_hide: CompactHide,
    /// Whether switching tabs slides the page in (`ZendiaTabMotion`).
    pub tab_switch_motion: bool,
}

impl Default for LayoutSettings {
    fn default() -> Self {
        Self {
            toolbar_layout: ToolbarLayout::Single,
            // Zendia's defaults: the sidebar on the right, and compact mode hiding the sidebar.
            sidebar_side: SidebarSide::Right,
            sidebar_expanded: true,
            sidebar_width: SIDEBAR_DEFAULT_WIDTH,
            compact_mode: false,
            compact_hide: CompactHide::Sidebar,
            tab_switch_motion: true,
        }
    }
}

impl LayoutSettings {
    /// Clamps a candidate sidebar width into `[SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH]`.
    pub fn clamp_sidebar_width(width: f32) -> f32 {
        if width.is_finite() {
            width.clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH)
        } else {
            SIDEBAR_DEFAULT_WIDTH
        }
    }

    /// Whether compact mode hides the sidebar now.
    pub fn compact_hides_sidebar(&self) -> bool {
        crate::shell_layout::effective_compact_hides_sidebar(self)
    }

    /// Whether compact mode hides the top toolbar now (only layouts with a top toolbar have one to hide).
    pub fn compact_hides_toolbar(&self) -> bool {
        crate::shell_layout::effective_compact_hides_toolbar(self)
    }

    /// Normalizes illegal compact states (e.g. Collapsed + Right + Hide Toolbar Only).
    pub fn normalize_compact_state(&mut self) {
        crate::shell_layout::normalize_compact_layout(self);
    }

    /// Logical width the sidebar occupies in its current expanded/collapsed state.
    pub fn effective_sidebar_width(&self) -> f32 {
        if self.sidebar_expanded {
            crate::shell_layout::clamp_sidebar_width_for_layout(self, self.sidebar_width)
        } else {
            SIDEBAR_COLLAPSED_WIDTH
        }
    }

    /// Whether the active toolbar layout renders a full-width top toolbar above the sidebar and page.
    pub fn has_top_toolbar(&self) -> bool {
        !matches!(self.toolbar_layout, ToolbarLayout::Single) || !self.sidebar_expanded
    }

    /// Whether single-toolbar compact mode provides the collapsible compact top bar for Agents, Chat, and window
    /// controls.
    pub fn has_compact_top_bar(&self) -> bool {
        crate::shell_layout::effective_has_compact_top_bar(self)
    }

    /// With multiple toolbars, whether the sidebar's top buttons (Compact Mode) stay at the top of the sidebar. They
    /// move to the start of the top toolbar when the sidebar is collapsed, or when compact mode takes it away; a
    /// right-hand sidebar that stays while only the toolbar hides keeps them, as Zen keeps them with the window buttons.
    pub fn keeps_top_buttons_in_sidebar(&self) -> bool {
        self.toolbar_layout == ToolbarLayout::Multiple
            && self.sidebar_expanded
            && (!self.compact_mode
                || (self.compact_hide == CompactHide::Toolbar && self.sidebar_side == SidebarSide::Right))
    }

    /// Whether the top toolbar spans only the page, leaving the sidebar its full height beside it.
    pub fn top_toolbar_beside_sidebar(&self) -> bool {
        self.toolbar_layout == ToolbarLayout::Multiple && self.sidebar_expanded && !self.compact_hides_sidebar()
    }

    /// The [`ToolbarArea`] `item` occupies, counting where the sidebar's top buttons are at the moment.
    pub fn toolbar_area_of(&self, item: &ToolbarItem) -> Option<ToolbarArea> {
        let area = self.resolve_toolbar_area(item.placement_rules)?;
        if item.placement == ToolbarPlacement::SidebarTop
            && area == ToolbarArea::TopBarStart
            && self.keeps_top_buttons_in_sidebar()
        {
            return Some(ToolbarArea::SidebarTopStart);
        }
        Some(area)
    }

    /// Resolves which [`ToolbarArea`] an item occupies under this layout's toolbar mode and compact state.
    pub fn resolve_toolbar_area(&self, rules: ToolbarPlacementRules) -> Option<ToolbarArea> {
        if !self.sidebar_expanded {
            return rules.collapsed_toolbar;
        }
        match self.toolbar_layout {
            ToolbarLayout::Single if self.has_compact_top_bar() => rules.single_toolbar_compact,
            ToolbarLayout::Single => rules.single_toolbar,
            ToolbarLayout::Multiple => rules.multiple_toolbars,
            ToolbarLayout::Collapsed => rules.collapsed_toolbar,
        }
    }
}

/// Complete snapshot of browser state owned by the core and read by views.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BrowserModel {
    pub windows: Vec<Window>,
    pub spaces: Vec<Space>,
    pub active_space: Option<SpaceId>,
    pub space_appearances: BTreeMap<SpaceId, SpaceAppearance>,
    pub space_routing: SpaceRoutingSettings,
    pub share: ShareSettings,
    pub tabs: Vec<Tab>,
    pub active_tab: Option<TabId>,
    pub essentials: Vec<Essential>,
    pub pinned_tabs: Vec<PinnedTab>,
    pub folders: Vec<Folder>,
    pub split_groups: Vec<SplitGroup>,
    pub downloads: Vec<Download>,
    /// Settings -> Downloads: network, capture, site rules and logins (no secrets).
    pub download_prefs: crate::download_prefs::DownloadPrefs,
    /// Live network facts from DownloadServer for Settings.
    pub download_network: crate::download_prefs::DownloadNetworkStatus,
    /// The torrent add dialog, when open.
    pub torrent_add: Option<crate::downloads::torrents::TorrentAddState>,
    /// Peers, trackers and pieces of the torrent whose details are open.
    pub torrent_details: Option<crate::downloads::torrents::TorrentDetailsView>,
    pub torrent_session: crate::downloads::torrents::TorrentSessionView,
    /// RSS feeds, rules and what they took.
    pub rss: crate::downloads::rss::RssState,
    /// The add download dialog, when open.
    pub download_add: Option<crate::downloads::add::AddDialogState>,
    /// The link grabber: packages of links waiting to be downloaded, ZIP previews and Click'n'Load offers.
    pub grabber: crate::downloads::grabber::GrabberState,
    /// The aria2 RPC while it runs: its port and secret token (for Settings to show and copy).
    pub aria2: Option<(u16, String)>,
    /// The add-account sheet of Settings -> Downloads -> Accounts.
    pub debrid_sign_in: Option<crate::downloads::debrid::SignInState>,
    /// The video panel, when open.
    pub video_panel: Option<crate::downloads::video::VideoPanel>,
    /// The video under the pointer, for the download button over it.
    pub media_hover: Option<crate::downloads::video::MediaHover>,
    /// What the button knows about the page's video (looked up as it appears).
    pub media_lookup: Option<crate::downloads::video::ButtonLookup>,
    /// What the button's last press did ("Added · 1080p"), until the pointer leaves.
    pub media_feedback: Option<String>,
    /// The helper programs, for Settings.
    pub helpers: crate::downloads::video::HelpersView,
    /// Queues, their schedules, quota usage and retries.
    pub download_queues: crate::downloads::queues::QueueState,
    /// Notifications kept while a window is full screen.
    pub held_notifications: Vec<crate::downloads::add::HeldNotification>,
    /// Sleep, hibernate, shut down or quit counting down after a queue finished.
    pub pending_power: Option<crate::downloads::add::PendingPowerAction>,
    /// A window or page is full screen (notifications wait).
    pub window_fullscreen: bool,
    /// Detailed browser/DOM fullscreen, pointer lock, and keyboard lock state.
    pub fullscreen: crate::fullscreen::FullscreenState,
    /// Keyboard shortcuts the user changed in Settings → Keyboard Shortcuts (`crate::shortcuts`).
    pub shortcut_overrides: crate::shortcuts::ShortcutOverrides,
    /// A copied link the clipboard watcher offers to download.
    pub clipboard_offer: Option<String>,
    pub library_media_enabled: bool,
    pub library_media: Vec<crate::library_media::LibraryMediaItem>,
    pub library_media_folders: Vec<String>,
    pub history: Vec<HistoryEntry>,
    pub closed_tabs: Vec<HistoryEntry>,
    pub bookmarks: Vec<Bookmark>,
    pub search_engine: SearchEngine,
    pub site_info: BTreeMap<String, SiteInfo>,
    /// Bookmark folders: the three roots, then the user's.
    pub bookmark_folders: Vec<BookmarkFolder>,
    /// The site panel's extension tiles, in the user's order.
    pub extension_order: Vec<crate::modules::ExtensionId>,
    /// Hosts the content blocker skips (Tracking Protection off), as the engine's settings hold them.
    pub content_blocker_disabled_hosts: std::collections::BTreeSet<String>,
    /// Reader view per tab: `(available, active)`.
    pub tab_reader: BTreeMap<TabId, (bool, bool)>,
    /// Active Reader View article & Read Aloud session per tab.
    pub reader_sessions: BTreeMap<TabId, crate::reader::ReaderTabSession>,
    /// Discovered system TTS voices for Reader View Read Aloud.
    pub reader_voices: Vec<crate::tts::TtsVoice>,
    /// Tabs capturing from the microphone right now.
    pub tab_microphone_in_use: std::collections::BTreeSet<TabId>,
    /// Active web notifications (OS-delivered and Zendia fallback toasts).
    pub web_notifications: Vec<crate::notifications::WebNotification>,
    /// Number of web notifications currently held while fullscreen or Do Not Disturb is active.
    pub held_web_notifications_count: usize,
    /// Active or quiet-waiting site permission prompts.
    pub permission_prompts: Vec<crate::permissions::PermissionPrompt>,
    /// Global default policies for new permission requests (synced with the engine).
    pub permission_defaults: crate::permissions::PermissionDefaults,
    /// Privacy & Security runtime state (engine GPC/content blocker/DNS, Clear Recent History dialog, disk usage, certificates).
    pub privacy: crate::privacy::PrivacyRuntimeState,
    /// Live camera/microphone/screen/location sharing state per tab.
    pub tab_sharing: BTreeMap<TabId, crate::permissions::TabSharingState>,
    /// Each tab's latest page load, kept after it ends so the load bar can say how it ended.
    pub page_loads: BTreeMap<TabId, crate::page_load::PageLoad>,
    /// The dialog each tab is waiting on (`alert`, "Leave page?", a picker), at most one per tab.
    pub page_dialogs: BTreeMap<TabId, crate::page_dialog::PageDialog>,
    /// Saved logins, decrypted (empty while a primary password locks them).
    pub logins: Vec<crate::passwords::Login>,
    /// Origins set to "Never save".
    pub logins_never_save: std::collections::BTreeSet<String>,
    /// A primary password protects the logins.
    pub logins_have_primary_password: bool,
    /// The primary password has not been given yet: nothing fills or saves.
    pub logins_locked: bool,
    /// Logins of sites that leaked passwords since they last changed: GUID → the breach's name.
    pub logins_breached: BTreeMap<String, String>,
    /// The save or update prompt of each tab.
    pub password_prompts: BTreeMap<TabId, crate::passwords::PasswordPrompt>,
    /// The open print dialog.
    pub print_dialog: Option<crate::print::PrintDialog>,
    /// Customize Toolbar is open.
    pub toolbar_customizer_open: bool,
    /// The HTTP login prompt (Basic and Digest) of each tab.
    pub http_auth_prompts: BTreeMap<TabId, crate::http_auth::HttpAuthPrompt>,
    /// The share sheet a page opened in each tab (`navigator.share`).
    pub web_share_prompts: BTreeMap<TabId, crate::web_share::WebSharePrompt>,
    /// The sites that open links of a scheme, and what the user chose for each scheme (Settings → Applications).
    pub protocol_handlers: crate::protocol_handlers::ProtocolHandlers,
    /// The passkeys the browser keeps, once Settings asked for them.
    pub stored_passkeys: Option<crate::passkeys::StoredPasskeys>,
    /// The passkey prompt of each tab in a WebAuthn ceremony.
    pub passkey_prompts: BTreeMap<TabId, crate::passkeys::PasskeyPrompt>,
    /// The list under the focused login field (or form field: addresses, cards, form history).
    pub login_dropdown: Option<crate::passwords::LoginDropdown>,
    /// The login field currently focused or right-clicked per tab, for password context-menu actions.
    pub focused_login_fields: BTreeMap<TabId, crate::passwords::FocusedLoginField>,
    /// Tabs of private windows: their visits, logins and sessions are never kept.
    pub private_tabs: std::collections::BTreeSet<TabId>,
    /// Saved addresses.
    pub autofill_addresses: Vec<crate::autofill::Address>,
    /// Saved payment cards, numbers decrypted (empty while a primary password locks them).
    pub autofill_cards: Vec<crate::autofill::CreditCard>,
    /// The save address or card prompt of each tab.
    pub autofill_prompts: BTreeMap<TabId, crate::autofill::AutofillPrompt>,
    pub site_extensions: Vec<SiteExtension>,
    pub media_sessions: Vec<MediaSession>,
    /// Active Picture-in-Picture window state, if one is open.
    pub pip: Option<crate::pip::PipSession>,
    /// Per-tab video playback and PiP eligibility summary from the Automation World.
    pub tab_videos: BTreeMap<TabId, crate::pip::TabVideoInfo>,
    /// Floating hover PiP toggle over a video `>= 45 s` in the active tab, when pointed at.
    pub pip_hover_toggle: Option<crate::pip::PipHoverToggle>,
    /// True while the browser holds a display wake lock (engine wake lock or visible/PiP playing video).
    pub wake_lock_active: bool,
    pub sidebar_notifications: Vec<SidebarNotification>,
    pub show_essentials_promo: bool,
    /// The Glance shown over the active tab.
    pub glance: Option<Glance>,
    /// Every open Glance, the shown one included; the others belong to tabs in the background.
    pub glances: Vec<Glance>,
    /// Why the Glances last changed, and a count of the changes, so a view can tell a new change from an old one.
    pub glance_transition: Option<(u64, crate::split::GlanceTransition)>,
    pub toasts: Vec<Toast>,
    pub contributions: Contributions,
    pub side_panel_prefs: BTreeMap<SidePanelId, SidePanelPrefs>,
    pub agents: Vec<Agent>,
    pub default_agent_id: Option<AgentId>,
    pub agent_selections: BTreeMap<AgentId, AgentSelection>,
    pub conversations: Vec<Conversation>,
    pub active_conversations: BTreeMap<TabId, ConversationId>,
    pub agent_instructions: Vec<AgentInstruction>,
    pub tab_captcha_findings: BTreeMap<TabId, String>,
    pub models: Vec<ModelInfo>,
    /// Per-agent model catalogs populated by `AgentServer`.
    pub models_by_agent: BTreeMap<AgentId, Vec<ModelInfo>>,
    /// Detected CLI version strings keyed by agent ID.
    pub agent_versions: BTreeMap<AgentId, String>,
    /// Install command hints keyed by agent ID.
    pub agent_install_cmds: BTreeMap<AgentId, String>,
    /// Tabs currently driven by an active AI agent (supports multi-tab driving).
    pub driving_tabs: BTreeMap<TabId, AgentId>,
    /// All tabs touched by each conversation (for multi-tab ownership & tab picker).
    pub conversation_tabs: BTreeMap<ConversationId, Vec<TabId>>,
    /// Unsent steer text restored into the composer when a turn is stopped.
    pub conversation_unsent: BTreeMap<ConversationId, String>,
    /// JSONL trace log file paths keyed by conversation ID.
    pub conversation_log_paths: BTreeMap<ConversationId, String>,
    /// Work-list progress summaries keyed by conversation ID.
    pub conversation_work: BTreeMap<ConversationId, WorkSummary>,
    /// Last activity epoch timestamp in milliseconds keyed by conversation ID.
    pub conversation_updated_at: BTreeMap<ConversationId, u64>,
    pub chat_sites: Vec<ChatSite>,
    pub active_chat_site_id: Option<ChatSiteId>,
    pub webchat_pending_prompt: Option<(ChatSiteId, String)>,
    pub webchat_dictating: bool,
    /// Per-site live replying / unseen-reply indicator state for the Web Chat strip and toolbar button.
    pub webchat_site_status: BTreeMap<ChatSiteId, crate::webchat::WebChatSiteStatus>,
    /// Remembered editable-field target whose Web Chat reply can be put back in place.
    pub webchat_put_back: Option<crate::webchat::WebChatPutBackTarget>,
    /// Recently selected Web Chat Ask language tags, newest first.
    pub webchat_recent_languages: Vec<String>,
    /// Configured Web Chat accounts (each maps to an isolated Hub container when `webchat_same_as_browser` is false).
    pub webchat_accounts: Vec<crate::webchat::WebChatAccount>,
    /// Active Web Chat account ID.
    pub webchat_active_account_id: String,
    /// When true, Web Chat shares the browser's regular cookie jar instead of an account container.
    pub webchat_same_as_browser: bool,
    pub services: Vec<ServiceState>,
    pub input_mode: InputMode,
    pub pending_keys: Vec<String>,
    pub pending_count: Option<u32>,
    pub which_key: Option<WhichKeyState>,
    pub statusline: StatuslineSettings,
    pub statusline_announcement: Option<StatuslineAnnouncement>,
    pub focus: FocusState,
    pub theme: ThemeSettings,
    pub layout: LayoutSettings,
    pub settings: BrowserSettings,
    pub extensions: Vec<ExtensionInfo>,
    pub extension_commands: Vec<ExtensionCommand>,
    pub pending_extension_prompt: Option<ExtensionPrompt>,
    /// The extension install in progress or just finished, shown as a card under the toolbar.
    pub extension_install: Option<ExtensionInstall>,
    pub vim_mode_enabled: bool,
    /// Auxiliary page surface (extension popup or web chat panel) that currently owns vim keyboard focus, if any.
    pub keyed_page: Option<TabId>,
    /// Whether an editable field has focus on the effective keyed page.
    pub page_editing: bool,
    /// Whether an interactive focusable `<canvas>` (e.g. a WebGL/3D game canvas) has focus on the effective keyed page.
    pub page_canvas_focused: bool,
    /// Whether explicit `I` insert mode is active on the effective keyed page.
    pub explicit_insert: bool,
    /// Whether an async mode-changing page action is in flight on the effective keyed page (`RT-04`).
    pub mode_transition_pending: bool,
    pub shield_enabled: bool,
    pub onboarding: OnboardingState,
    /// Browser data import dialog state and discovered profiles.
    pub import_dialog: ImportDialogState,
    /// Operating-system default browser status and startup prompt state.
    pub default_browser: DefaultBrowserState,
    /// Hunspell spell-checking state, available/active languages, and personal dictionary words.
    pub spellcheck: SpellCheckState,
    /// Global full-page translation preferences, automatic lists, and offline language packs.
    pub translation: TranslationState,
    /// Per-tab full-page translation detection, language selection, and progress state.
    pub tab_translations: BTreeMap<TabId, TabTranslationState>,
    /// Active web-page IME preedit composition state (used to suppress Vim key interception while composing).
    pub ime: ImeCompositionState,
    /// Whether an assistive technology / screen reader is currently observing the accessibility tree.
    pub screen_reader_active: bool,
    /// Firefox account, Sync engines, connected devices, and remote synced tabs.
    pub sync: crate::sync::SyncState,
    pub zoom_level: f32,
    /// Per-tab zoom levels (`SL-03`, `JMP-01`).
    pub tab_zoom: BTreeMap<TabId, f32>,
    pub about_update_status: crate::menus::AboutUpdateStatus,
    /// Application updater state (version, feed status, OS-managed flag, prompt banner).
    pub updater: crate::updater::UpdaterState,
    /// Digital Rights Management (DRM / Widevine CDM) state and per-tab notification bars.
    pub drm: crate::drm::DrmState,
    /// User profile registry and in-browser Profile Manager (`about:profiles`) state.
    pub profile_manager: crate::profiles::ProfileManagerState,
    /// Original URL recorded when a tab was pinned (for Zen's pinned URL-drift reset button).
    pub pinned_urls: BTreeMap<TabId, String>,
    /// Tabs currently unloaded/discarded (`pending="true"` in Zen).
    pub unloaded_tabs: std::collections::BTreeSet<TabId>,
    /// The unloaded tabs the user unloaded (`pending` and `discarded` in Firefox): only these look faded, as
    /// `browser.tabs.fadeOutExplicitlyUnloadedTabs` (on) and `fadeOutUnloadedTabs` (off) have it. Tabs restored from
    /// the last session and not loaded yet look like any other tab.
    pub discarded_tabs: std::collections::BTreeSet<TabId>,
    /// Spaces whose pinned-tabs section is collapsed in the sidebar (`EXP-16`).
    pub collapsed_pinned_spaces: std::collections::BTreeSet<SpaceId>,
    /// Optional OS dark-mode preference reported by the windowing shell (`None` defaults to `true`, `NAV-11`).
    pub system_prefers_dark: Option<bool>,
    /// Optional parent folder mapping for nested folders (`FLD-05`).
    pub folder_parents: BTreeMap<FolderId, FolderId>,
    /// Active native page-DOM hint overlay session (`s`, `gs`, `S`, `v`+`s`, `i`, `gc`).
    pub page_hints: Option<crate::page_actions::PageHintSession>,
    /// Current visual-mode caret rectangle reported by the Automation World.
    pub visual_caret: Option<zendia_automation::ViewportRect>,
    /// Explicitly focused scrollable region (`zs`, `zl`, `[z`, `]z`) on the effective page, if any.
    pub scroll_focus: Option<PageScrollFocus>,
    /// What a yank or a put just took on the page, which the UI flashes for a moment.
    pub page_flash: Option<PageFlash>,
    /// Transient `1.2 s` pane-chip flash `(tab_id, seq)` triggered by split mutations outside Window mode (`WIN-11`).
    pub chip_flash: Option<(TabId, u64)>,
    /// Find in page: the last text searched, which `n` and `N` search again, and its matches.
    pub page_find: PageFind,
    /// Developer tools, debug toggles, and page behaviour overrides.
    pub devtools: DevToolsState,
    /// Latest process snapshots reported by Hub for the Task Manager.
    pub process_snapshots: Vec<ProcessSnapshot>,
    /// Per-tab live performance stats for the toolbar performance monitor.
    pub tab_performance_stats: BTreeMap<TabId, TabPerformanceStats>,
    /// Per-tab compositor layer snapshots for the Compositor Layers inspector window.
    pub compositor_layers: BTreeMap<TabId, CompositorLayersSnapshot>,
    /// Per-tab crash overlay state (crashed, OOM, embedded report review).
    pub tab_crash_overlays: BTreeMap<TabId, TabCrashOverlay>,
    /// Pending unreviewed crash reports found on disk in `crash_report_directory`.
    pub pending_crash_reports: Vec<CrashReportSummary>,
    /// Directory where Hub writes `.txt` crash reports (from `Hub::InitialState`).
    pub crash_report_directory: Option<std::path::PathBuf>,
    /// Active "Report Website Issue" draft, if open.
    pub webcompat_draft: Option<WebCompatReportDraft>,
    /// Latest `#:~:text=` link-to-highlight URL generated for a tab's open context menu.
    pub tab_link_to_highlight: BTreeMap<TabId, String>,
    /// Live content blocking status and blocked resources reported by Hub per tab.
    pub tab_content_blocking: BTreeMap<TabId, TabContentBlocking>,
    /// Live remote search suggestions for the floating address bar.
    pub search_suggestions: SearchSuggestionsState,
    /// What the address bar learned of the actions you use and pass over (Zen's results learner).
    pub results_learner: crate::results_learner::ResultsLearner,
    /// User-configured custom search engines (mirrored with Hub's `searchEngine.custom`).
    pub custom_search_engines: Vec<SearchEngine>,
    /// Most recent debug page dump `(title, body)` returned by Hub.
    pub last_page_dump: Option<(String, String)>,
    /// Window currently holding OS keyboard focus (or most recently focused).
    pub focused_window: Option<WindowId>,
    /// Window this projected snapshot represents (set by [`BrowserModel::project_for_window`]).
    pub current_window: Option<WindowId>,
    /// Owning window of each non-synced tab (normal tabs in synced windows, and all tabs in blank/private windows).
    /// Synced pinned and essential tabs have no entry here because they appear in every synced normal window.
    pub tab_windows: BTreeMap<TabId, WindowId>,
    /// Owning window of isolated local spaces (blank and private windows). Shared synced spaces have no entry.
    pub space_owners: BTreeMap<SpaceId, WindowId>,
    /// Per-window memory of the last active tab in each space so switching spaces in one window never overwrites another.
    pub window_space_last_active: BTreeMap<(WindowId, SpaceId), TabId>,
    /// Recently closed normal windows (newest first, capped by `settings.max_windows_undo`).
    pub closed_windows: Vec<crate::windows::ClosedWindowEntry>,
    /// Open close-tabs or quit confirmation modal, if any.
    pub close_warning: Option<crate::windows::CloseWarningPrompt>,
    /// Compressed `WebView::SessionHistorySnapshot` per non-private tab, persisted into `session.json`.
    pub tab_session_history: BTreeMap<TabId, SessionHistoryBlob>,
    /// Ownership metadata (`User` vs `Agent { agent_id, conversation_id, run_title }`) for `TabKind::Background` tabs.
    pub background_tabs: BTreeMap<TabId, crate::background_tabs::BackgroundTabOwner>,
    /// `TabKind::Background` tabs explicitly pinned by the user to persist across window closes and browser restarts.
    pub pinned_background_tabs: std::collections::BTreeSet<TabId>,
}

/// Find in page (`/`, `n`, `N`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageFind {
    /// The last text searched for.
    pub query: String,
    /// The tab whose page shows its matches now, if any.
    pub tab_id: Option<TabId>,
    /// The match the page is on, from 0.
    pub current: Option<usize>,
    /// How many matches the page has, once it has counted them.
    pub total: Option<usize>,
    /// Highlight every match on the page (`NAV-09`).
    pub highlight_all: bool,
    /// Case-sensitive matching (`NAV-09`).
    pub match_case: bool,
    /// Whole-word matching (`NAV-09`).
    pub whole_words: bool,
}

impl Default for PageFind {
    fn default() -> Self {
        Self {
            query: String::new(),
            tab_id: None,
            current: None,
            total: None,
            highlight_all: true,
            match_case: false,
            whole_words: false,
        }
    }
}

/// Whether a page flash highlights yanked text or a field where a yank was put (`YNK-05`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PageFlashKind {
    #[default]
    Yank,
    Put,
}

/// Rects of a page that the UI highlights for a moment: the text a visual yank copied, or the field a put went in.
#[derive(Clone, Debug, PartialEq)]
pub struct PageFlash {
    /// Grows with each flash, so the UI can tell a new one from the last.
    pub serial: u64,
    pub tab_id: TabId,
    pub rects: Vec<zendia_automation::ViewportRect>,
    pub kind: PageFlashKind,
}

/// An explicitly focused scrollable area inside a page (`zs`, `zl`, `[z`, `]z`).
#[derive(Clone, Debug, PartialEq)]
pub struct PageScrollFocus {
    pub tab_id: TabId,
    /// Clipped viewport rectangle of the focused scroll area in CSS pixels.
    pub rect: zendia_automation::ViewportRect,
    /// Scrollable axes: `"y"`, `"x"`, or `"xy"`.
    pub axis: String,
    /// Monotonic counter bumped whenever the user locks or switches to a scroll area (drives the lock flash).
    pub lock_seq: u64,
    /// Monotonic counter bumped whenever vim scroll motions scroll the locked area (drives the active-scroll border).
    pub scroll_seq: u64,
}

/// Puts the buttons the user ordered before every other button of their area.
const TOOLBAR_ORDER_BASE: i32 = 1_000_000;

/// Toolbar buttons Customize Toolbar cannot take off: without them the address bar and the menu (and from it,
/// Customize Toolbar itself) would be out of reach.
pub fn toolbar_item_is_fixed(id: &str) -> bool {
    matches!(id, "builtin.url_bar" | "builtin.app_menu")
}

impl BrowserModel {
    pub fn tab(&self, tab_id: TabId) -> Option<&Tab> {
        self.tabs.iter().find(|tab| tab.id == tab_id)
    }

    pub fn extension(&self, extension_id: &ExtensionId) -> Option<&ExtensionInfo> {
        self.extensions.iter().find(|ext| &ext.id == extension_id)
    }

    pub fn tab_by_view_id(&self, view_id: u64) -> Option<&Tab> {
        self.tabs.iter().find(|tab| tab.view_id == Some(view_id))
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.active_tab.and_then(|id| self.tab(id))
    }

    /// Turns vim mode on or off, and the App Menu's Vim mode switch with it, so the two never disagree.
    pub fn set_vim_mode_enabled(&mut self, enabled: bool) {
        self.vim_mode_enabled = enabled;
        for entry in &mut self.contributions.menu_entries {
            if entry.id.as_str() == crate::menus::APP_MENU_VIM_MODE_ID {
                entry.kind = crate::contributions::MenuEntryKind::Toggle { checked: enabled };
                entry.command_args = vec![("enabled".to_string(), (!enabled).to_string())];
            }
        }
    }

    /// Returns the page (`TabId`) that currently receives page-level vim keys and commands:
    /// an auxiliary focused view (`keyed_page`), else an open Glance (`PG-02`), else `active_tab`.
    pub fn effective_keyed_tab(&self) -> Option<TabId> {
        self.keyed_page
            .or_else(|| self.glance.as_ref().map(|g| g.tab_id))
            .or(self.active_tab)
    }

    /// True while the effective keyed page holds OS pointer lock (e.g. an active 3D FPS/WebGL game).
    /// All game keys — including Vim keys and crouch chords like Ctrl+W/S/D/R — pass straight through
    /// to the page until Escape releases pointer lock.
    pub fn is_pointer_lock_passthrough(&self) -> bool {
        self.fullscreen.pointer_lock_tab.is_some() && self.fullscreen.pointer_lock_tab == self.effective_keyed_tab()
    }

    /// True while Vim mode is on and the effective keyed page is in DOM fullscreen (`requestFullscreen()`),
    /// where the Vim statusline and browser chrome are hidden so plain game/media keys should pass through.
    pub fn is_dom_fullscreen_vim_passthrough(&self) -> bool {
        self.vim_mode_enabled
            && self.fullscreen.dom_fullscreen_tab.is_some()
            && self.fullscreen.dom_fullscreen_tab == self.effective_keyed_tab()
    }

    /// Returns the zoom factor of `tab_id` (`JMP-01`, `SL-03`).
    pub fn zoom_for_tab(&self, tab_id: TabId) -> f32 {
        self.tab_zoom.get(&tab_id).copied().unwrap_or_else(|| {
            if self.effective_keyed_tab() == Some(tab_id) && self.zoom_level > 0.0 {
                self.zoom_level
            } else {
                1.0
            }
        })
    }

    pub fn space(&self, space_id: SpaceId) -> Option<&Space> {
        self.spaces.iter().find(|space| space.id == space_id)
    }

    pub fn folder(&self, folder_id: FolderId) -> Option<&Folder> {
        self.folders.iter().find(|folder| folder.id == folder_id)
    }

    pub fn active_space(&self) -> Option<&Space> {
        self.active_space.and_then(|id| self.space(id))
    }

    /// Returns the stored [`SpaceAppearance`] for `space_id`, or an empty default appearance if none has been set.
    pub fn space_appearance(&self, space_id: SpaceId) -> SpaceAppearance {
        self.space_appearances.get(&space_id).cloned().unwrap_or_default()
    }

    /// Original URL recorded when `tab_id` was pinned.
    pub fn pinned_url_for(&self, tab_id: TabId) -> Option<&str> {
        self.pinned_urls.get(&tab_id).map(String::as_str)
    }

    /// Whether a pinned tab has navigated away from its original pinned URL (`zen-pinned-changed="true"`).
    pub fn has_pinned_url_drift(&self, tab_id: TabId) -> bool {
        let Some(tab) = self.tab(tab_id) else {
            return false;
        };
        if tab.kind != TabKind::Pinned {
            return false;
        }
        let Some(pinned_url) = self.pinned_urls.get(&tab_id) else {
            return false;
        };
        !pinned_url.is_empty() && !tab.url.is_empty() && tab.url != *pinned_url
    }

    /// Whether `tab_id` is currently unloaded/discarded.
    pub fn is_tab_unloaded(&self, tab_id: TabId) -> bool {
        self.unloaded_tabs.contains(&tab_id)
    }

    /// Whether the tab is unloaded because the user unloaded it (see [`Self::discarded_tabs`]).
    pub fn is_tab_discarded(&self, tab_id: TabId) -> bool {
        self.unloaded_tabs.contains(&tab_id) && self.discarded_tabs.contains(&tab_id)
    }

    /// Ordered vertical tab IDs visible in `space_id` (pinned -> expanded folder children -> normal) for Shift+Click range selection.
    pub fn ordered_vertical_tab_ids_in_space(&self, space_id: SpaceId) -> Vec<TabId> {
        let mut out = Vec::new();
        for tab in self.pinned_tabs_in_space(space_id) {
            out.push(tab.id);
        }
        for folder in self.folders_in_drawn_order(space_id) {
            for tab in self.visible_folder_tabs(folder.id) {
                out.push(tab.id);
            }
        }
        // A split view is drawn as one row, where its first tab is.
        let normal: Vec<TabId> = self.normal_tabs_in_space(space_id).iter().map(|tab| tab.id).collect();
        for id in &normal {
            if out.contains(id) {
                continue;
            }
            match self.split_group_for_tab(*id) {
                Some(group) => out.extend(group.tab_ids.iter().filter(|id| normal.contains(id))),
                None => out.push(*id),
            }
        }
        out
    }

    /// Essential tabs shared across all spaces, in their configured tile order.
    pub fn essential_tabs(&self) -> Vec<&Tab> {
        let mut ordered = self.essentials.clone();
        ordered.sort_by_key(|item| item.order);
        let mut out = Vec::new();
        for item in &ordered {
            if let Some(tab) = self.tab(item.tab_id)
                && tab.kind == TabKind::Essential
            {
                out.push(tab);
            }
        }
        for tab in &self.tabs {
            if tab.kind == TabKind::Essential && !out.iter().any(|existing| existing.id == tab.id) {
                out.push(tab);
            }
        }
        out
    }

    /// Top-level pinned tabs belonging to `space_id` (excluding tabs nested inside folders), in pinned order.
    pub fn pinned_tabs_in_space(&self, space_id: SpaceId) -> Vec<&Tab> {
        let mut ordered: Vec<&PinnedTab> = self
            .pinned_tabs
            .iter()
            .filter(|item| item.space_id == space_id)
            .collect();
        ordered.sort_by_key(|item| item.order);
        let mut out = Vec::new();
        for item in ordered {
            if let Some(tab) = self.tab(item.tab_id)
                && tab.kind == TabKind::Pinned
                && tab.space_id == Some(space_id)
                && tab.folder_id.is_none()
            {
                out.push(tab);
            }
        }
        for tab in &self.tabs {
            if tab.kind == TabKind::Pinned
                && tab.space_id == Some(space_id)
                && tab.folder_id.is_none()
                && !out.iter().any(|existing| existing.id == tab.id)
            {
                out.push(tab);
            }
        }
        out
    }

    /// Folders belonging to `space_id`, in sidebar order.
    pub fn folders_in_space(&self, space_id: SpaceId) -> Vec<&Folder> {
        self.folders
            .iter()
            .filter(|folder| folder.space_id == space_id)
            .collect()
    }

    /// Nesting depth of `folder_id` (0 for top-level folders, capped at [`MAX_FOLDER_DEPTH`] against cycles).
    pub fn folder_depth(&self, folder_id: FolderId) -> usize {
        self.folder_ancestors(folder_id).len()
    }

    /// The folder `folder_id` sits in, if it is nested.
    pub fn folder_parent(&self, folder_id: FolderId) -> Option<FolderId> {
        self.folder_parents
            .get(&folder_id)
            .copied()
            .filter(|parent| *parent != folder_id && self.folder(*parent).is_some())
    }

    /// Ancestors of `folder_id`, nearest first. Stops at [`MAX_FOLDER_DEPTH`] levels and on any cycle.
    pub fn folder_ancestors(&self, folder_id: FolderId) -> Vec<FolderId> {
        let mut out = Vec::new();
        let mut cur = folder_id;
        while out.len() < MAX_FOLDER_DEPTH {
            let Some(parent) = self.folder_parent(cur) else {
                break;
            };
            if parent == folder_id || out.contains(&parent) {
                break;
            }
            out.push(parent);
            cur = parent;
        }
        out
    }

    /// Whether `folder_id` is `ancestor` itself or sits somewhere inside it.
    pub fn folder_is_within(&self, folder_id: FolderId, ancestor: FolderId) -> bool {
        folder_id == ancestor || self.folder_ancestors(folder_id).contains(&ancestor)
    }

    /// Folders directly inside `parent` (or the space's top-level folders for `None`), in sidebar order.
    pub fn child_folders(&self, space_id: SpaceId, parent: Option<FolderId>) -> Vec<&Folder> {
        self.folders
            .iter()
            .filter(|folder| folder.space_id == space_id && self.folder_parent(folder.id) == parent)
            .collect()
    }

    /// How many levels `folder_id`'s subtree spans, counting the folder itself (1 for a folder with no subfolders).
    pub fn folder_subtree_levels(&self, folder_id: FolderId) -> usize {
        fn walk(model: &BrowserModel, id: FolderId, level: usize) -> usize {
            let Some(folder) = model.folder(id) else {
                return level;
            };
            if level > MAX_FOLDER_DEPTH + 1 {
                return level;
            }
            model
                .child_folders(folder.space_id, Some(id))
                .into_iter()
                .map(|child| walk(model, child.id, level + 1))
                .max()
                .unwrap_or(level)
        }
        walk(self, folder_id, 1)
    }

    /// Whether `folder_id` (with everything inside it) may move into `parent` without a cycle or passing
    /// [`MAX_FOLDER_DEPTH`].
    pub fn can_nest_folder(&self, folder_id: FolderId, parent: Option<FolderId>) -> bool {
        let Some(parent) = parent else {
            return true;
        };
        if self.folder(parent).is_none() || self.folder_is_within(parent, folder_id) {
            return false;
        }
        let parent_depth = self.folder_depth(parent);
        parent_depth + 1 + self.folder_subtree_levels(folder_id) <= MAX_FOLDER_DEPTH
    }

    /// `folder_id` and every folder inside it, parents before children, in drawn order.
    pub fn folder_subtree(&self, folder_id: FolderId) -> Vec<FolderId> {
        let mut out = Vec::new();
        if let Some(folder) = self.folder(folder_id) {
            self.push_folder_subtree(folder.space_id, folder_id, &mut out);
        }
        out
    }

    fn push_folder_subtree(&self, space_id: SpaceId, folder_id: FolderId, out: &mut Vec<FolderId>) {
        if out.contains(&folder_id) || out.len() > self.folders.len() {
            return;
        }
        out.push(folder_id);
        for child in self.child_folders(space_id, Some(folder_id)) {
            self.push_folder_subtree(space_id, child.id, out);
        }
    }

    /// Every folder of `space_id` in the order the sidebar draws them: each folder, then its subfolders.
    pub fn folders_in_drawn_order(&self, space_id: SpaceId) -> Vec<&Folder> {
        let mut ids = Vec::new();
        for top in self.child_folders(space_id, None) {
            self.push_folder_subtree(space_id, top.id, &mut ids);
        }
        ids.into_iter().filter_map(|id| self.folder(id)).collect()
    }

    /// Every tab inside `folder_id` and its subfolders, in drawn order (a folder's tabs, then its subfolders').
    pub fn folder_tabs_deep(&self, folder_id: FolderId) -> Vec<&Tab> {
        self.folder_subtree(folder_id)
            .into_iter()
            .flat_map(|id| self.folder_tabs(id))
            .collect()
    }

    /// Whether some folder around `folder_id` is collapsed, hiding it.
    pub fn folder_hidden_by_ancestor(&self, folder_id: FolderId) -> bool {
        self.folder_ancestors(folder_id)
            .into_iter()
            .any(|id| self.folder(id).is_some_and(|folder| folder.collapsed))
    }

    /// The outermost collapsed folder around or at `folder_id`, which is where a hidden active tab is drawn.
    pub fn outermost_collapsed_folder(&self, folder_id: FolderId) -> Option<FolderId> {
        let mut chain = self.folder_ancestors(folder_id);
        chain.reverse();
        chain.push(folder_id);
        chain
            .into_iter()
            .find(|id| self.folder(*id).is_some_and(|folder| folder.collapsed))
    }

    /// The folder's name with its ancestors', outermost first: `Project / Design`.
    pub fn folder_path(&self, folder_id: FolderId) -> String {
        let mut chain = self.folder_ancestors(folder_id);
        chain.reverse();
        chain.push(folder_id);
        chain
            .into_iter()
            .filter_map(|id| self.folder(id).map(|folder| folder.name.clone()))
            .collect::<Vec<_>>()
            .join(" / ")
    }

    /// All tabs contained in `folder_id`, in folder order.
    pub fn folder_tabs(&self, folder_id: FolderId) -> Vec<&Tab> {
        let Some(folder) = self.folder(folder_id) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for tab_id in &folder.tab_ids {
            if let Some(tab) = self.tab(*tab_id)
                && tab.folder_id == Some(folder_id)
            {
                out.push(tab);
            }
        }
        for tab in &self.tabs {
            if tab.folder_id == Some(folder_id) && !out.iter().any(|existing| existing.id == tab.id) {
                out.push(tab);
            }
        }
        out
    }

    /// Tabs currently visible under `folder_id`: all tabs when expanded, or only the active tab when collapsed.
    pub fn visible_folder_tabs(&self, folder_id: FolderId) -> Vec<&Tab> {
        let Some(folder) = self.folder(folder_id) else {
            return Vec::new();
        };
        if self.folder_hidden_by_ancestor(folder_id) {
            return Vec::new();
        }
        if !folder.collapsed {
            return self.folder_tabs(folder_id);
        }
        // A collapsed folder still shows the active tab from anywhere inside it, under its own header.
        self.folder_tabs_deep(folder_id)
            .into_iter()
            .filter(|tab| self.active_tab == Some(tab.id))
            .collect()
    }

    /// Normal (unpinned, non-essential, non-folder) tabs belonging to `space_id`, in sidebar order.
    pub fn normal_tabs_in_space(&self, space_id: SpaceId) -> Vec<&Tab> {
        self.tabs
            .iter()
            .filter(|tab| tab.kind == TabKind::Normal && tab.space_id == Some(space_id) && tab.folder_id.is_none())
            .filter(|tab| !self.is_glance_tab(tab.id))
            .collect()
    }

    /// Whether `tab_id` is a Background Tab kept strictly off the main sidebar tab list.
    pub fn is_background_tab(&self, tab_id: TabId) -> bool {
        self.tab(tab_id).is_some_and(|tab| tab.kind == TabKind::Background)
    }

    /// Whether `tab_id` is a Background Tab explicitly pinned to persist across window closes and restarts.
    pub fn is_background_tab_pinned(&self, tab_id: TabId) -> bool {
        self.is_background_tab(tab_id) && self.pinned_background_tabs.contains(&tab_id)
    }

    /// Returns the owner of `tab_id` if it is a Background Tab.
    pub fn background_tab_owner(&self, tab_id: TabId) -> Option<&crate::background_tabs::BackgroundTabOwner> {
        self.is_background_tab(tab_id)
            .then(|| self.background_tabs.get(&tab_id))
            .flatten()
    }

    /// All Background Tabs in tab-list order.
    pub fn background_tabs_ordered(&self) -> Vec<&Tab> {
        self.tabs.iter().filter(|tab| tab.kind == TabKind::Background).collect()
    }

    /// The tabs of the section `tab_id` is in, in the sidebar's order: the Essentials, its space's pinned tabs, its
    /// folder, or its space's other tabs. Background tabs are never part of any sidebar section.
    pub fn tab_section(&self, tab_id: TabId) -> Vec<TabId> {
        let Some(tab) = self.tab(tab_id) else {
            return Vec::new();
        };
        let ids = |tabs: Vec<&Tab>| tabs.into_iter().map(|tab| tab.id).collect();
        match (tab.kind, tab.folder_id, tab.space_id.or(self.active_space)) {
            (TabKind::Background, _, _) => Vec::new(),
            (TabKind::Essential, _, _) => ids(self.essential_tabs()),
            (_, Some(folder_id), _) => self.folder(folder_id).map(|f| f.tab_ids.clone()).unwrap_or_default(),
            (TabKind::Pinned, None, Some(space_id)) => ids(self.pinned_tabs_in_space(space_id)),
            (TabKind::Normal, None, Some(space_id)) => ids(self.normal_tabs_in_space(space_id)),
            (_, None, None) => Vec::new(),
        }
    }

    /// The tabs "Close Other Tabs" closes in `window_id`: the loose tabs of the space the first of `keep` is in, but
    /// not `keep`, pinned tabs, Essentials or tabs in folders.
    pub fn other_closable_tabs(&self, keep: &[TabId], window_id: WindowId) -> Vec<TabId> {
        let space_id = keep
            .first()
            .and_then(|id| self.tab(*id))
            .and_then(|tab| tab.space_id)
            .or(self.active_space);
        let Some(space_id) = space_id else {
            return Vec::new();
        };
        self.normal_tabs_in_space(space_id)
            .into_iter()
            .filter(|tab| !keep.contains(&tab.id) && self.is_tab_visible_in_window(tab, window_id))
            .map(|tab| tab.id)
            .collect()
    }

    /// Whether `tab_id` is the page of an open Glance, shown or not, which the sidebar leaves out of its lists.
    pub fn is_glance_tab(&self, tab_id: TabId) -> bool {
        self.glances.iter().any(|glance| glance.tab_id == tab_id)
            || self.glance.as_ref().is_some_and(|glance| glance.tab_id == tab_id)
    }

    /// The open Glance that belongs to `parent`, shown or not.
    pub fn glance_of(&self, parent: TabId) -> Option<&Glance> {
        self.glances.iter().find(|glance| glance.parent_tab_id == Some(parent))
    }

    /// `tab_id`, or the tab a Glance page belongs to (Zen's `getTabOrGlanceParent`).
    pub fn tab_or_glance_parent(&self, tab_id: TabId) -> TabId {
        self.glances
            .iter()
            .find(|glance| glance.tab_id == tab_id)
            .and_then(|glance| glance.parent_tab_id)
            .unwrap_or(tab_id)
    }

    pub fn split_group(&self, group_id: SplitGroupId) -> Option<&SplitGroup> {
        self.split_groups.iter().find(|group| group.id == group_id)
    }

    /// The split group `tab_id` belongs to, if any.
    pub fn split_group_for_tab(&self, tab_id: TabId) -> Option<&SplitGroup> {
        self.split_groups.iter().find(|group| group.tab_ids.contains(&tab_id))
    }

    /// The split group on screen: the one holding the active tab.
    pub fn active_split_group(&self) -> Option<&SplitGroup> {
        self.active_tab.and_then(|tab_id| self.split_group_for_tab(tab_id))
    }

    /// Ordered list of tabs reachable in the active space (essentials, pinned, folders, then normal tabs).
    pub fn tabs_in_active_space_order(&self) -> Vec<TabId> {
        let mut out: Vec<TabId> = self.essential_tabs().into_iter().map(|tab| tab.id).collect();
        if let Some(space_id) = self.active_space {
            for tab in self.pinned_tabs_in_space(space_id) {
                out.push(tab.id);
            }
            for folder in self.folders_in_space(space_id) {
                for tab in self.folder_tabs(folder.id) {
                    out.push(tab.id);
                }
            }
            for tab in self.normal_tabs_in_space(space_id) {
                out.push(tab.id);
            }
        } else {
            for tab in &self.tabs {
                if !out.contains(&tab.id) {
                    out.push(tab.id);
                }
            }
        }
        out
    }

    pub fn service_state(&self, service: ServiceId) -> Option<&ServiceState> {
        self.services.iter().find(|state| state.service == service)
    }

    /// Returns the window matching `id`, if open.
    pub fn window(&self, id: WindowId) -> Option<&Window> {
        self.windows.iter().find(|window| window.id == id)
    }

    /// Returns the window matching `id` mutably, if open.
    pub fn window_mut(&mut self, id: WindowId) -> Option<&mut Window> {
        self.windows.iter_mut().find(|window| window.id == id)
    }

    /// Returns the window that takes view requests from callers with no window of their own.
    pub fn focused_window(&self) -> Option<WindowId> {
        self.focused_window
            .filter(|id| self.window(*id).is_some())
            .or_else(|| self.windows.first().map(|window| window.id))
    }

    /// Returns the window this model snapshot represents (`current_window` when projected, else `focused_window`).
    pub fn effective_window_id(&self) -> Option<WindowId> {
        self.current_window
            .filter(|id| self.window(*id).is_some())
            .or_else(|| self.focused_window())
    }

    /// Returns the [`WindowKind`] of this snapshot's window.
    pub fn current_window_kind(&self) -> crate::windows::WindowKind {
        self.effective_window_id()
            .and_then(|id| self.window(id))
            .map(|window| window.kind)
            .unwrap_or(crate::windows::WindowKind::Normal)
    }

    /// Whether this snapshot represents a private browsing window.
    pub fn is_private_window(&self) -> bool {
        self.effective_window_id()
            .and_then(|id| self.window(id))
            .is_some_and(|window| window.is_private)
    }

    pub fn set_profiles(&mut self, profiles: crate::profiles::ProfileManagerState) {
        let several = profiles.are_several();
        self.profile_manager = profiles;
        let items = &mut self.contributions.toolbar_items;
        if let Some(mark) = items
            .iter_mut()
            .find(|item| item.id.as_str() == crate::profiles::MARK_ITEM_ID)
        {
            mark.visible = several;
        }
    }

    /// The toolbar items as the user customized them (Customize Toolbar): the ones taken off are not visible, and the
    /// ones put in order come in that order in their area, before the rest.
    pub fn customized_toolbar_items(&self) -> Vec<ToolbarItem> {
        let settings = &self.settings;
        let mut items = self.contributions.toolbar_items.clone();
        for item in &mut items {
            let id = item.id.as_str();
            if settings.toolbar_hidden.iter().any(|hidden| hidden == id) && !toolbar_item_is_fixed(id) {
                item.visible = false;
            }
            if let Some(position) = settings.toolbar_order.iter().position(|ordered| ordered == id) {
                item.order = position as i32 - TOOLBAR_ORDER_BASE;
            }
        }
        items
    }

    /// Whether an extension shows in this window: in a private window only those allowed to run there do, as in Firefox.
    pub fn extension_shows_here(&self, extension_id: &ExtensionId) -> bool {
        !self.is_private_window()
            || self
                .extensions
                .iter()
                .any(|ext| &ext.id == extension_id && ext.private_allowed)
    }

    /// The window's toolbar items: [`Self::extension_shows_here`] decides for extension buttons, and `settings.ai_enabled`
    /// hides built-in AI buttons when AI features are turned off.
    pub fn toolbar_items_here(&self) -> Vec<ToolbarItem> {
        let mut items = self.customized_toolbar_items();
        let ai_enabled = self.settings.ai_enabled;
        items.retain(|item| {
            if !ai_enabled
                && matches!(
                    item.id.as_str(),
                    "zendia.agents" | "zendia.agent" | "zendia.webchat" | "zendia.chat"
                )
            {
                return false;
            }
            match &item.source {
                crate::contributions::ContributionSource::Extension { extension_id } => {
                    self.extension_shows_here(&ExtensionId::new(extension_id.clone()))
                }
                _ => true,
            }
        });
        items
    }

    /// Whether this snapshot represents an unsynced blank window.
    pub fn is_blank_window(&self) -> bool {
        self.current_window_kind().is_blank()
    }

    /// Whether this snapshot participates in Zen's window sync (synced normal windows only).
    pub fn is_synced_window(&self) -> bool {
        self.current_window_kind().is_synced()
    }

    /// First open synced normal window (used as fallback owner for legacy unowned normal tabs).
    pub fn first_normal_window_id(&self) -> Option<WindowId> {
        self.windows
            .iter()
            .find(|window| window.kind == crate::windows::WindowKind::Normal)
            .map(|window| window.id)
            .or_else(|| self.windows.first().map(|window| window.id))
    }

    /// Whether `tab` is visible inside `window_id` according to Zen's window sync rules:
    /// - Synced normal windows share pinned/essential tabs (unowned in `tab_windows`) plus their own normal tabs.
    /// - Blank and Private windows show strictly their own tabs (`tab_windows[tab.id] == window_id`).
    pub fn is_tab_visible_in_window(&self, tab: &Tab, window_id: WindowId) -> bool {
        let Some(window) = self.window(window_id) else {
            return false;
        };
        if tab.kind == TabKind::Background {
            // Non-private background tabs are visible from every synced normal window; private/blank ones stay local.
            if window.kind.is_synced() {
                return !self.private_tabs.contains(&tab.id)
                    && self
                        .tab_windows
                        .get(&tab.id)
                        .is_none_or(|&owner| self.window(owner).is_none_or(|w| w.kind.is_synced()));
            }
            return self.tab_windows.get(&tab.id).copied() == Some(window_id);
        }
        if window.kind.is_synced() {
            if matches!(tab.kind, TabKind::Pinned | TabKind::Essential) && !self.tab_windows.contains_key(&tab.id) {
                return true;
            }
            match self.tab_windows.get(&tab.id).copied() {
                Some(owner) => owner == window_id,
                None => self.first_normal_window_id() == Some(window_id),
            }
        } else {
            self.tab_windows.get(&tab.id).copied() == Some(window_id)
        }
    }

    /// Whether `space_id` belongs to `window_id` (shared synced spaces for normal windows; local space for blank/private).
    pub fn is_space_visible_in_window(&self, space_id: SpaceId, window_id: WindowId) -> bool {
        let Some(window) = self.window(window_id) else {
            return false;
        };
        if window.kind.is_synced() {
            !self.space_owners.contains_key(&space_id)
        } else {
            self.space_owners.get(&space_id).copied() == Some(window_id)
        }
    }

    /// Returns the window that owns `tab_id` (or the focused/first synced window for shared pinned/essential tabs).
    pub fn window_for_tab(&self, tab_id: TabId) -> Option<WindowId> {
        if let Some(owner) = self.tab_windows.get(&tab_id).copied()
            && self.window(owner).is_some()
        {
            return Some(owner);
        }
        if let Some(focused) = self.focused_window()
            && let Some(tab) = self.tab(tab_id)
            && self.is_tab_visible_in_window(tab, focused)
        {
            return Some(focused);
        }
        if let Some(showing) = self.windows.iter().find(|w| w.active_tab == Some(tab_id)) {
            return Some(showing.id);
        }
        self.first_normal_window_id()
    }

    /// Counts visible, loaded (non-pending, non-glance) tabs in `window_id`'s active space, matching Zen's
    /// `browser-js.patch` / `BrowserGlue-sys-mjs.patch` count for close-tabs warnings.
    pub fn visible_loaded_tab_count_in_window(&self, window_id: WindowId) -> usize {
        let Some(window) = self.window(window_id) else {
            return 0;
        };
        self.tabs
            .iter()
            .filter(|tab| {
                tab.kind != TabKind::Background
                    && self.is_tab_visible_in_window(tab, window_id)
                    && !self.is_glance_tab(tab.id)
                    && !self.unloaded_tabs.contains(&tab.id)
                    && (tab.kind == TabKind::Essential || tab.space_id == window.active_space)
            })
            .count()
    }

    /// Counts all visible (non-glance) tabs in `window_id`'s active space (loaded or unloaded).
    pub fn visible_tab_count_in_window(&self, window_id: WindowId) -> usize {
        let Some(window) = self.window(window_id) else {
            return 0;
        };
        self.tabs
            .iter()
            .filter(|tab| {
                tab.kind != TabKind::Background
                    && self.is_tab_visible_in_window(tab, window_id)
                    && !self.is_glance_tab(tab.id)
                    && (tab.kind == TabKind::Essential || tab.space_id == window.active_space)
            })
            .count()
    }

    /// Builds a snapshot [`Event::WindowsChanged`] carrying all window ownership and focus maps.
    /// The window a tab opened from `window_id` goes to: itself, unless it is a popup, which holds its one page only (as
    /// in Firefox, a new tab from a popup opens in a browser window): then its opener's window, else the last focused
    /// browser window of the same privacy, else any browser window.
    pub fn tab_home_window(&self, window_id: WindowId) -> WindowId {
        let Some(window) = self.window(window_id).filter(|w| w.kind.is_popup()) else {
            return window_id;
        };
        let is_browser_window = |w: &Window| !w.kind.is_popup() && w.is_private == window.is_private;
        window
            .popup
            .and_then(|popup| popup.opener_window)
            .and_then(|id| self.window(id))
            .filter(|w| is_browser_window(w))
            .or_else(|| self.windows.iter().rev().find(|w| is_browser_window(w)))
            .or_else(|| self.windows.iter().find(|w| !w.kind.is_popup()))
            .map_or(window_id, |w| w.id)
    }

    pub fn windows_changed_event(&self) -> Event {
        Event::WindowsChanged {
            windows: self.windows.clone(),
            focused_window: self.focused_window(),
            tab_windows: self.tab_windows.clone(),
            space_owners: self.space_owners.clone(),
            window_space_last_active: self.window_space_last_active.clone(),
            private_tabs: self.private_tabs.clone(),
        }
    }

    /// Projects this global browser model into the per-window snapshot rendered by `window_id`'s Freya UI tree.
    pub fn project_for_window(&self, window_id: WindowId) -> Self {
        let Some(window) = self.window(window_id) else {
            let mut copy = self.clone();
            copy.current_window = Some(window_id);
            copy.tab_session_history.clear();
            return copy;
        };
        let mut projected = self.clone();
        // UI components never read per-tab session history blobs; omit them from per-window snapshots.
        projected.tab_session_history.clear();
        projected.current_window = Some(window_id);
        projected.active_space = window.active_space;
        projected.active_tab = window.active_tab;
        projected.fullscreen = self.fullscreen.for_window(window_id);

        if window.kind.is_synced() {
            projected
                .spaces
                .retain(|space| !self.space_owners.contains_key(&space.id));
            for space in &mut projected.spaces {
                if let Some(last) = self.window_space_last_active.get(&(window_id, space.id)).copied() {
                    space.last_active_tab = Some(last);
                }
            }
        } else {
            projected
                .spaces
                .retain(|space| self.space_owners.get(&space.id).copied() == Some(window_id));
            projected.pinned_tabs.clear();
            projected.essentials.clear();
            projected.folders.clear();
            projected.folder_parents.clear();
        }

        projected
            .tabs
            .retain(|tab| self.is_tab_visible_in_window(tab, window_id));
        let visible_ids: std::collections::BTreeSet<TabId> = projected.tabs.iter().map(|t| t.id).collect();
        projected
            .background_tabs
            .retain(|tab_id, _| visible_ids.contains(tab_id));
        projected
            .pinned_background_tabs
            .retain(|tab_id| visible_ids.contains(tab_id));
        projected
            .split_groups
            .retain(|group| group.tab_ids.iter().all(|id| visible_ids.contains(id)));
        projected.glances.retain(|glance| visible_ids.contains(&glance.tab_id));
        projected.glance = projected.active_tab.and_then(|active| {
            projected
                .glances
                .iter()
                .find(|g| g.parent_tab_id == Some(active))
                .cloned()
        });
        if projected
            .close_warning
            .as_ref()
            .is_some_and(|warning| warning.window_id != window_id)
        {
            projected.close_warning = None;
        }
        projected
    }

    /// Returns whether a view request addressed to `target` is for the view of `window`.
    pub fn view_request_is_for(&self, target: Option<WindowId>, window: WindowId) -> bool {
        target.or_else(|| self.focused_window()) == Some(window)
    }

    /// Returns profile settings for `panel_id`, falling back to its contribution's defaults.
    pub fn panel_prefs(&self, panel_id: &SidePanelId) -> SidePanelPrefs {
        if let Some(prefs) = self.side_panel_prefs.get(panel_id) {
            return *prefs;
        }
        if let Some(entry) = self
            .contributions
            .side_panels
            .iter()
            .find(|panel| &panel.id == panel_id)
        {
            return SidePanelPrefs {
                layout: entry.default_layout,
                side: entry.default_side,
                width: SidePanelPrefs::clamp_width_for(panel_id.as_str(), entry.default_width),
                split_fallback: crate::contributions::SidePanelLayout::Float,
            };
        }
        SidePanelPrefs::default()
    }

    /// Returns the agent entry matching `agent_id` (normalizing `claude-code` and `claude`).
    pub fn agent(&self, agent_id: &AgentId) -> Option<&Agent> {
        self.agents.iter().find(|agent| &agent.id == agent_id).or_else(|| {
            self.agents
                .iter()
                .find(|agent| crate::agent::same_agent_id(&agent.id.0, &agent_id.0))
        })
    }

    /// Returns the saved model/effort/context selection for `agent_id` (normalizing `claude-code` and `claude`).
    pub fn selection_for_agent(&self, agent_id: &AgentId) -> Option<&AgentSelection> {
        self.agent_selections.get(agent_id).or_else(|| {
            self.agent_selections
                .iter()
                .find(|(k, _)| crate::agent::same_agent_id(&k.0, &agent_id.0))
                .map(|(_, v)| v)
        })
    }

    /// Returns the default available agent for new conversations.
    pub fn default_agent(&self) -> Option<&Agent> {
        self.default_agent_id
            .as_ref()
            .and_then(|id| self.agent(id))
            .filter(|agent| agent.available)
            .or_else(|| self.agents.iter().find(|agent| agent.available))
    }

    /// Returns all conversations scoped to `tab_id` (primary tab or any tab touched by the conversation).
    pub fn conversations_for_tab(&self, tab_id: TabId) -> Vec<&Conversation> {
        self.conversations
            .iter()
            .filter(|conv| {
                conv.tab_id == Some(tab_id)
                    || self
                        .conversation_tabs
                        .get(&conv.id)
                        .is_some_and(|tabs| tabs.contains(&tab_id))
            })
            .collect()
    }

    /// Returns the conversation currently shown on `tab_id`, if any.
    pub fn active_conversation_for_tab(&self, tab_id: TabId) -> Option<&Conversation> {
        if let Some(conv_id) = self.active_conversations.get(&tab_id)
            && let Some(conv) = self.conversations.iter().find(|c| c.id == *conv_id)
        {
            return Some(conv);
        }
        self.conversations.iter().rev().find(|conv| {
            conv.tab_id == Some(tab_id)
                || self
                    .conversation_tabs
                    .get(&conv.id)
                    .is_some_and(|tabs| tabs.contains(&tab_id))
        })
    }

    /// Returns the model catalog for `agent_id`, falling back to the flat sample `models` list only when no live
    /// per-agent catalog (`models_by_agent`) has been populated yet.
    pub fn models_for_agent(&self, agent_id: &AgentId) -> &[ModelInfo] {
        if let Some(list) = self.models_by_agent.get(agent_id)
            && !list.is_empty()
        {
            return list.as_slice();
        }
        if let Some((_, list)) = self
            .models_by_agent
            .iter()
            .find(|(k, list)| !list.is_empty() && crate::agent::same_agent_id(&k.0, &agent_id.0))
        {
            return list.as_slice();
        }
        if !self.models_by_agent.is_empty() {
            return &[];
        }
        &self.models
    }

    /// Returns the selected model metadata for `agent_id` (or the default model).
    pub fn effective_model_for_agent(&self, agent_id: &AgentId) -> Option<&ModelInfo> {
        let list = self.models_for_agent(agent_id);
        if let Some(sel) = self.selection_for_agent(agent_id)
            && let Some(model_id) = &sel.model_id
            && let Some(model) = list.iter().find(|m| &m.id == model_id)
        {
            return Some(model);
        }
        list.first()
    }

    /// Count of enabled non-empty agent instruction guidelines (`ZendiaAgentInstructions.activeCount`).
    pub fn active_instruction_count(&self) -> usize {
        self.agent_instructions
            .iter()
            .filter(|item| item.enabled && (!item.text.trim().is_empty() || item.file.is_some()))
            .count()
    }

    /// Returns the currently active web chat site (falling back to the first configured site).
    pub fn active_chat_site(&self) -> Option<&ChatSite> {
        self.active_chat_site_id
            .as_ref()
            .and_then(|id| self.chat_sites.iter().find(|site| &site.id == id))
            .or_else(|| self.chat_sites.first())
    }

    /// Returns whether `url` matches an existing bookmark in the core model.
    pub fn is_url_bookmarked(&self, url: &str) -> bool {
        let normalized = url.trim().trim_end_matches('/');
        if normalized.is_empty() {
            return false;
        }
        self.bookmarks
            .iter()
            .any(|b| b.url.trim().trim_end_matches('/').eq_ignore_ascii_case(normalized))
    }

    /// Returns the Hub container name for the active Web Chat account (`None` when sharing regular browsing).
    pub fn webchat_active_container(&self) -> Option<String> {
        crate::webchat::webchat_container_name(&self.webchat_active_account_id, self.webchat_same_as_browser)
    }

    /// Returns the effective [`SiteInfo`] for `url`, combining per-origin overrides with bookmark status.
    pub fn site_info_for_url(&self, url: &str) -> SiteInfo {
        let origin = origin_for_url(url);
        let mut info = self
            .site_info
            .get(&origin)
            .cloned()
            .unwrap_or_else(|| SiteInfo::for_url(url));
        info.bookmarked = self.is_url_bookmarked(url);
        // Tracking Protection is on unless the engine's content blocker skips this host.
        info.tracking_protection_enabled = match crate::site_info::content_blocking_host(url) {
            Some(host) => !self.content_blocker_disabled_hosts.contains(&host),
            None => false,
        };
        info
    }

    /// Returns the effective [`SiteInfo`] for the active tab (or an internal `about:blank` fallback), with the tab's
    /// own state: reader view and the permissions it is using.
    pub fn active_site_info(&self) -> SiteInfo {
        match self.active_tab() {
            Some(tab) => {
                let mut info = self.site_info_for_url(&tab.url);
                if let Some(&(available, active)) = self.tab_reader.get(&tab.id) {
                    info.reader_mode_available = available || active;
                    info.reader_mode_active = active;
                }
                if self.tab_microphone_in_use.contains(&tab.id) {
                    info.in_use.push(crate::site_info::SitePermissionKind::Microphone);
                }
                if let Some(sharing) = self.tab_sharing.get(&tab.id) {
                    for kind in sharing.active_kinds() {
                        if !info.in_use.contains(&kind) {
                            info.in_use.push(kind);
                        }
                    }
                }
                if let Some(blocking) = self.tab_content_blocking.get(&tab.id) {
                    info.content_blocking = Some(blocking.clone());
                    match blocking.status {
                        crate::site_info::ContentBlockingStatus::Enabled
                        | crate::site_info::ContentBlockingStatus::NoRules => {
                            info.tracking_protection_enabled = true;
                        }
                        crate::site_info::ContentBlockingStatus::SiteDisabled
                        | crate::site_info::ContentBlockingStatus::Disabled => {
                            info.tracking_protection_enabled = false;
                        }
                        crate::site_info::ContentBlockingStatus::Unavailable => {}
                    }
                }
                info
            }
            None => SiteInfo::for_url("about:blank"),
        }
    }

    /// Applies an event published by the core to keep a view's cached snapshot in sync.
    ///
    /// Returns `true` if the snapshot changed, or `false` when the event is view-local (such as `ViewRequested`) or
    /// requires a full snapshot refresh (`ModelReplaced`).
    pub fn apply_event(&mut self, event: &Event) -> bool {
        match event {
            Event::TabOpened { tab, index } => {
                if self.tabs.iter().any(|existing| existing.id == tab.id) {
                    return false;
                }
                let insert_at = (*index).min(self.tabs.len());
                self.tabs.insert(insert_at, tab.clone());
                true
            }
            Event::TabUpdated { tab } => {
                if let Some(existing) = self.tabs.iter_mut().find(|existing| existing.id == tab.id) {
                    *existing = tab.clone();
                    true
                } else {
                    false
                }
            }
            Event::TabClosed { tab_id } => {
                let before = self.tabs.len();
                self.tabs.retain(|tab| tab.id != *tab_id);
                if self.active_tab == Some(*tab_id) {
                    self.active_tab = None;
                }
                self.essentials.retain(|item| item.tab_id != *tab_id);
                self.pinned_tabs.retain(|item| item.tab_id != *tab_id);
                self.pinned_urls.remove(tab_id);
                self.unloaded_tabs.remove(tab_id);
                self.discarded_tabs.remove(tab_id);
                self.private_tabs.remove(tab_id);
                self.tab_windows.remove(tab_id);
                self.tab_session_history.remove(tab_id);
                self.background_tabs.remove(tab_id);
                self.pinned_background_tabs.remove(tab_id);
                self.window_space_last_active.retain(|_, tid| tid != tab_id);
                self.tab_zoom.remove(tab_id);
                self.tab_captcha_findings.remove(tab_id);
                self.tab_reader.remove(tab_id);
                self.reader_sessions.remove(tab_id);
                self.tab_translations.remove(tab_id);
                if self.ime.tab_id == Some(*tab_id) {
                    self.ime.clear();
                }
                self.tab_microphone_in_use.remove(tab_id);
                self.tab_sharing.remove(tab_id);
                self.permission_prompts.retain(|p| p.tab_id != Some(*tab_id));
                self.tab_performance_stats.remove(tab_id);
                self.compositor_layers.remove(tab_id);
                self.tab_crash_overlays.remove(tab_id);
                self.tab_link_to_highlight.remove(tab_id);
                self.tab_content_blocking.remove(tab_id);
                self.page_loads.remove(tab_id);
                self.page_dialogs.remove(tab_id);
                self.password_prompts.remove(tab_id);
                self.passkey_prompts.remove(tab_id);
                self.http_auth_prompts.remove(tab_id);
                self.drm.tab_bars.remove(tab_id);
                self.web_share_prompts.remove(tab_id);
                self.autofill_prompts.remove(tab_id);
                if self.login_dropdown.as_ref().is_some_and(|d| d.tab_id == *tab_id) {
                    self.login_dropdown = None;
                }
                self.focused_login_fields.remove(tab_id);
                self.driving_tabs.remove(tab_id);
                self.active_conversations.remove(tab_id);
                for tabs in self.conversation_tabs.values_mut() {
                    tabs.retain(|id| id != tab_id);
                }
                if self.keyed_page == Some(*tab_id) {
                    self.keyed_page = None;
                }
                for folder in &mut self.folders {
                    folder.tab_ids.retain(|id| id != tab_id);
                }
                for space in &mut self.spaces {
                    if space.last_active_tab == Some(*tab_id) {
                        space.last_active_tab = None;
                    }
                }
                for group in &mut self.split_groups {
                    if let Some(position) = group.tab_ids.iter().position(|id| id == tab_id) {
                        group.tab_ids.remove(position);
                        group.ratios = crate::split::default_ratios(group.direction, group.tab_ids.len());
                    }
                }
                self.split_groups.retain(|group| group.tab_ids.len() > 1);
                if self.glance.as_ref().is_some_and(|glance| glance.tab_id == *tab_id) {
                    self.glance = None;
                }
                self.glances.retain(|glance| glance.tab_id != *tab_id);
                self.media_sessions.retain(|session| session.tab_id != *tab_id);
                self.tab_videos.remove(tab_id);
                if self.pip_hover_toggle.as_ref().is_some_and(|h| h.tab_id == *tab_id) {
                    self.pip_hover_toggle = None;
                }
                for window in &mut self.windows {
                    if window.active_tab == Some(*tab_id) {
                        window.active_tab = None;
                    }
                }
                self.tabs.len() != before
            }
            Event::TabActivated { tab_id } => {
                self.active_tab = *tab_id;
                if let Some(id) = *tab_id {
                    self.unloaded_tabs.remove(&id);
                    self.discarded_tabs.remove(&id);
                }
                if let Some(window) = self.windows.first_mut() {
                    window.active_tab = *tab_id;
                }
                if let Some(id) = *tab_id
                    && let Some(space_id) = self.tab(id).and_then(|tab| tab.space_id)
                    && let Some(space) = self.spaces.iter_mut().find(|s| s.id == space_id)
                {
                    space.last_active_tab = Some(id);
                }
                true
            }
            Event::SpaceSwitched { space_id } => {
                self.active_space = Some(*space_id);
                if let Some(window) = self.windows.first_mut() {
                    window.active_space = Some(*space_id);
                }
                true
            }
            Event::SpacesUpdated { spaces } => {
                self.spaces = spaces.clone();
                true
            }
            Event::SpaceAppearanceChanged { space_id, appearance } => {
                self.space_appearances.insert(*space_id, appearance.clone());
                true
            }
            Event::ShareSettingsChanged { settings } => {
                self.share = settings.clone();
                true
            }
            Event::SpaceRoutingChanged { settings } => {
                self.space_routing = settings.clone();
                true
            }
            Event::TabsReordered {
                tabs,
                essentials,
                pinned_tabs,
                folders,
            } => {
                self.tabs = tabs.clone();
                self.essentials = essentials.clone();
                self.pinned_tabs = pinned_tabs.clone();
                self.folders = folders.clone();
                true
            }
            Event::EssentialsChanged { essentials } => {
                self.essentials = essentials.clone();
                true
            }
            Event::PinnedTabsChanged { pinned_tabs } => {
                self.pinned_tabs = pinned_tabs.clone();
                true
            }
            Event::FolderCreated { folder } => {
                if self.folders.iter().any(|existing| existing.id == folder.id) {
                    return false;
                }
                self.folders.push(folder.clone());
                true
            }
            Event::FolderUpdated { folder } => {
                if let Some(existing) = self.folders.iter_mut().find(|existing| existing.id == folder.id) {
                    *existing = folder.clone();
                    true
                } else {
                    false
                }
            }
            Event::FolderDeleted { folder_id } => {
                let before = self.folders.len();
                self.folders.retain(|folder| folder.id != *folder_id);
                self.folder_parents.remove(folder_id);
                self.folders.len() != before
            }
            Event::SidebarNotificationAdded { notification } => {
                if let Some(existing) = self
                    .sidebar_notifications
                    .iter_mut()
                    .find(|item| item.id == notification.id)
                {
                    *existing = notification.clone();
                } else {
                    self.sidebar_notifications.push(notification.clone());
                }
                true
            }
            Event::SidebarNotificationDismissed { notification_id } => {
                let before = self.sidebar_notifications.len();
                self.sidebar_notifications.retain(|item| item.id != *notification_id);
                self.sidebar_notifications.len() != before
            }
            Event::EssentialsPromoChanged { visible } => {
                self.show_essentials_promo = *visible;
                true
            }
            Event::SplitGroupUpdated { group } => {
                for other in &mut self.split_groups {
                    if other.id != group.id {
                        other.tab_ids.retain(|id| !group.tab_ids.contains(id));
                    }
                }
                self.split_groups
                    .retain(|item| item.id == group.id || item.tab_ids.len() > 1);
                if let Some(existing) = self.split_groups.iter_mut().find(|item| item.id == group.id) {
                    *existing = group.clone();
                } else {
                    self.split_groups.push(group.clone());
                }
                for tab in &mut self.tabs {
                    if group.tab_ids.contains(&tab.id) {
                        tab.split_group_id = Some(group.id);
                    } else if tab.split_group_id == Some(group.id) {
                        tab.split_group_id = None;
                    }
                }
                true
            }
            Event::SplitGroupRemoved { group_id } => {
                let before = self.split_groups.len();
                self.split_groups.retain(|group| group.id != *group_id);
                for tab in &mut self.tabs {
                    if tab.split_group_id == Some(*group_id) {
                        tab.split_group_id = None;
                    }
                }
                self.split_groups.len() != before
            }
            Event::GlanceChanged {
                glance,
                glances,
                transition,
                seq,
            } => {
                self.glance = glance.clone();
                self.glances = glances.clone();
                self.glance_transition = Some((*seq, *transition));
                true
            }
            Event::ToastShown { toast } => {
                crate::toasts::push_toast(&mut self.toasts, toast.clone());
                true
            }
            Event::ToastDismissed { toast_id } => {
                let before = self.toasts.len();
                self.toasts.retain(|toast| toast.id != *toast_id);
                self.toasts.len() != before
            }
            Event::MediaSessionsChanged { sessions } => {
                self.media_sessions = sessions.clone();
                true
            }
            Event::PipChanged { pip } => {
                self.pip = pip.clone();
                true
            }
            Event::TabVideosChanged { tab_videos } => {
                self.tab_videos = tab_videos.clone();
                true
            }
            Event::PipHoverToggleChanged { hover } => {
                self.pip_hover_toggle = hover.clone();
                true
            }
            Event::FullscreenChanged { state } => {
                let window_fs = state.is_window_fullscreen();
                let state = match self.current_window {
                    Some(window) => state.for_window(window),
                    None => state.clone(),
                };
                let changed = self.fullscreen != state || self.window_fullscreen != window_fs;
                self.fullscreen = state;
                self.window_fullscreen = window_fs;
                changed
            }
            Event::WakeLockChanged { active } => {
                self.wake_lock_active = *active;
                true
            }
            Event::DownloadStarted { download } => {
                self.downloads.retain(|item| item.id != download.id);
                self.downloads.push(download.clone());
                true
            }
            Event::DownloadUpdated { download } => {
                if let Some(existing) = self.downloads.iter_mut().find(|item| item.id == download.id) {
                    *existing = download.clone();
                } else {
                    self.downloads.push(download.clone());
                }
                true
            }
            Event::DownloadRemoved { download_id } => {
                let before = self.downloads.len();
                self.downloads.retain(|item| item.id != *download_id);
                self.downloads.len() != before
            }
            Event::DownloadPrefsChanged { prefs } => {
                let changed = self.download_prefs != *prefs;
                self.download_prefs = prefs.clone();
                changed
            }
            Event::DownloadNetworkStatusChanged { status } => {
                let changed = self.download_network != *status;
                self.download_network = status.clone();
                changed
            }
            Event::TorrentAddChanged { state } => {
                let changed = self.torrent_add != *state;
                self.torrent_add = state.clone();
                changed
            }
            Event::TorrentDetailsChanged { details } => {
                let changed = self.torrent_details != *details;
                self.torrent_details = details.clone();
                changed
            }
            Event::TorrentSessionChanged { session } => {
                let changed = self.torrent_session != *session;
                self.torrent_session = session.clone();
                changed
            }
            Event::Aria2Changed { state } => {
                let changed = self.aria2 != *state;
                self.aria2 = state.clone();
                changed
            }
            Event::DebridSignInChanged { state } => {
                let changed = self.debrid_sign_in != *state;
                self.debrid_sign_in = state.clone();
                changed
            }
            Event::MediaLookupChanged { lookup, feedback } => {
                let changed = self.media_lookup != *lookup || self.media_feedback != *feedback;
                self.media_lookup = lookup.clone();
                self.media_feedback = feedback.clone();
                changed
            }
            Event::MediaHoverChanged { hover } => {
                let changed = self.media_hover != *hover;
                self.media_hover = hover.clone();
                changed
            }
            Event::VideoPanelChanged { panel } => {
                let panel = panel.as_deref().cloned();
                let changed = self.video_panel != panel;
                self.video_panel = panel;
                changed
            }
            Event::HelpersChanged { helpers } => {
                let changed = self.helpers != *helpers;
                self.helpers = helpers.clone();
                changed
            }
            Event::GrabberChanged { grabber } => {
                let changed = self.grabber != *grabber;
                self.grabber = grabber.clone();
                changed
            }
            Event::DownloadAddChanged { state } => {
                let changed = self.download_add != *state;
                self.download_add = state.clone();
                changed
            }
            Event::DownloadQueuesChanged { queues } => {
                let changed = self.download_queues != *queues;
                self.download_queues = queues.clone();
                changed
            }
            Event::DownloadAttentionChanged {
                held,
                pending_power,
                fullscreen,
                clipboard_offer,
            } => {
                let changed = self.held_notifications != *held
                    || self.pending_power != *pending_power
                    || self.window_fullscreen != *fullscreen
                    || self.clipboard_offer != *clipboard_offer;
                self.held_notifications = held.clone();
                self.pending_power = pending_power.clone();
                self.window_fullscreen = *fullscreen;
                self.clipboard_offer = clipboard_offer.clone();
                changed
            }
            Event::RssChanged { rss } => {
                let changed = self.rss != *rss;
                self.rss = rss.clone();
                changed
            }
            Event::DownloadsClearedFinished => {
                let before = self.downloads.len();
                self.downloads.retain(|item| !crate::downloads::is_finished(item));
                self.downloads.len() != before
            }
            Event::LibraryMediaChanged {
                enabled,
                items,
                folders,
            } => {
                self.library_media_enabled = *enabled;
                self.library_media = items.clone();
                self.library_media_folders = folders.clone();
                true
            }
            Event::ClosedTabsChanged { closed_tabs } => {
                self.closed_tabs = closed_tabs.clone();
                true
            }
            Event::ModeChanged { mode } => {
                self.input_mode = *mode;
                true
            }
            Event::PendingKeysChanged { keys } => {
                self.pending_keys = keys.clone();
                true
            }
            Event::PendingCountChanged { count } => {
                self.pending_count = *count;
                true
            }
            Event::WhichKeyChanged { state } => {
                self.which_key = state.clone();
                true
            }
            Event::StatuslineSettingsChanged { settings } => {
                self.statusline = settings.clone();
                true
            }
            Event::StatuslineAnnouncementChanged { announcement } => {
                self.statusline_announcement = announcement.clone();
                true
            }
            Event::FocusChanged { focus } => {
                self.focus = focus.clone();
                true
            }
            Event::ConversationUpdated { conversation } => {
                if let Some(existing) = self.conversations.iter_mut().find(|item| item.id == conversation.id) {
                    *existing = conversation.clone();
                } else {
                    self.conversations.push(conversation.clone());
                }
                true
            }
            Event::ConversationRemoved { conversation_id } => {
                let before = self.conversations.len();
                self.conversations.retain(|conv| conv.id != *conversation_id);
                self.active_conversations.retain(|_, id| id != conversation_id);
                self.conversation_tabs.remove(conversation_id);
                self.conversation_unsent.remove(conversation_id);
                self.conversation_log_paths.remove(conversation_id);
                self.conversation_work.remove(conversation_id);
                self.conversation_updated_at.remove(conversation_id);
                self.conversations.len() != before
            }
            Event::ActiveConversationChanged {
                tab_id,
                conversation_id,
            } => {
                if let Some(id) = conversation_id {
                    self.active_conversations.insert(*tab_id, *id);
                } else {
                    self.active_conversations.remove(tab_id);
                }
                true
            }
            Event::PanelPrefsChanged { panel_id, prefs } => {
                self.side_panel_prefs.insert(panel_id.clone(), *prefs);
                true
            }
            Event::AgentSettingsChanged {
                default_agent_id,
                selections,
            } => {
                self.default_agent_id = default_agent_id.clone();
                self.agent_selections = selections.clone();
                if let Some(def_id) = default_agent_id
                    && let Some(list) = self.models_by_agent.get(def_id)
                    && !list.is_empty()
                {
                    self.models = list.clone();
                }
                true
            }
            Event::AgentsCatalogChanged {
                agents,
                models_by_agent,
                agent_versions,
                agent_install_cmds,
                default_agent_id,
                selections,
            } => {
                self.agents = agents.clone();
                self.models_by_agent = models_by_agent.clone();
                self.agent_versions = agent_versions.clone();
                self.agent_install_cmds = agent_install_cmds.clone();
                self.default_agent_id = default_agent_id.clone();
                self.agent_selections = selections.clone();
                if let Some(def_id) = default_agent_id
                    && let Some(list) = models_by_agent.get(def_id)
                {
                    self.models = list.clone();
                } else if let Some(first) = models_by_agent.values().find(|l| !l.is_empty()) {
                    self.models = first.clone();
                }
                true
            }
            Event::LoginsChanged {
                logins,
                never_save,
                has_primary_password,
                locked,
                breached,
            } => {
                self.logins_breached = breached.clone();
                self.logins = logins.clone();
                self.logins_never_save = never_save.clone();
                self.logins_have_primary_password = *has_primary_password;
                self.logins_locked = *locked;
                true
            }
            Event::AutofillChanged { addresses, cards } => {
                self.autofill_addresses = addresses.clone();
                self.autofill_cards = cards.clone();
                true
            }
            Event::AutofillPromptChanged { tab_id, prompt } => {
                match prompt {
                    Some(prompt) => {
                        self.autofill_prompts.insert(*tab_id, prompt.clone());
                    }
                    None => {
                        if self.autofill_prompts.remove(tab_id).is_none() {
                            return false;
                        }
                    }
                }
                true
            }
            Event::PasswordPromptChanged { tab_id, prompt } => {
                match prompt {
                    Some(prompt) => {
                        self.password_prompts.insert(*tab_id, prompt.clone());
                    }
                    None => {
                        if self.password_prompts.remove(tab_id).is_none() {
                            return false;
                        }
                    }
                }
                true
            }
            Event::ToolbarCustomizerChanged { open } => {
                if self.toolbar_customizer_open == *open {
                    return false;
                }
                self.toolbar_customizer_open = *open;
                true
            }
            Event::PrintDialogChanged { dialog } => {
                if self.print_dialog == *dialog {
                    return false;
                }
                self.print_dialog = dialog.clone();
                true
            }
            Event::HttpAuthPromptChanged { tab_id, prompt } => {
                match prompt {
                    Some(prompt) => {
                        self.http_auth_prompts.insert(*tab_id, prompt.clone());
                    }
                    None => {
                        if self.http_auth_prompts.remove(tab_id).is_none() {
                            return false;
                        }
                    }
                }
                true
            }
            Event::ProtocolHandlersChanged { handlers } => {
                if &self.protocol_handlers == handlers {
                    return false;
                }
                self.protocol_handlers = handlers.clone();
                true
            }
            Event::WebSharePromptChanged { tab_id, prompt } => {
                match prompt {
                    Some(prompt) => {
                        self.web_share_prompts.insert(*tab_id, prompt.clone());
                    }
                    None => {
                        if self.web_share_prompts.remove(tab_id).is_none() {
                            return false;
                        }
                    }
                }
                true
            }
            Event::StoredPasskeysChanged { passkeys } => {
                if self.stored_passkeys.as_ref() == Some(passkeys) {
                    return false;
                }
                self.stored_passkeys = Some(passkeys.clone());
                true
            }
            Event::PasskeyPromptChanged { tab_id, prompt } => {
                match prompt {
                    Some(prompt) => {
                        if self.passkey_prompts.get(tab_id) == Some(prompt) {
                            return false;
                        }
                        self.passkey_prompts.insert(*tab_id, prompt.clone());
                    }
                    None => {
                        if self.passkey_prompts.remove(tab_id).is_none() {
                            return false;
                        }
                    }
                }
                true
            }
            Event::LoginDropdownChanged { dropdown } => {
                if self.login_dropdown == *dropdown {
                    return false;
                }
                self.login_dropdown = dropdown.clone();
                true
            }
            Event::FocusedLoginFieldChanged { tab_id, field } => match field {
                Some(field) => {
                    if self.focused_login_fields.get(tab_id) == Some(field) {
                        return false;
                    }
                    self.focused_login_fields.insert(*tab_id, field.clone());
                    true
                }
                None => self.focused_login_fields.remove(tab_id).is_some(),
            },
            Event::PageDialogChanged { tab_id, dialog } => {
                match dialog {
                    // NB: Panels' pages (web chat) have dialogs too, under their view's id.
                    Some(dialog) => {
                        self.page_dialogs.insert(*tab_id, dialog.clone());
                    }
                    None => {
                        if self.page_dialogs.remove(tab_id).is_none() {
                            return false;
                        }
                    }
                }
                true
            }
            Event::PageLoadChanged { tab_id, load } => {
                if !self.tabs.iter().any(|tab| tab.id == *tab_id) {
                    return false;
                }
                self.page_loads.insert(*tab_id, *load);
                true
            }
            Event::AgentDrivingTabsChanged { driving_tabs } => {
                self.driving_tabs = driving_tabs.clone();
                true
            }
            Event::BackgroundTabsChanged { owners, pinned } => {
                self.background_tabs = owners.clone();
                self.pinned_background_tabs = pinned.clone();
                true
            }
            Event::ConversationMetaChanged {
                conversation_id,
                tabs,
                unsent,
                log_path,
                work,
                updated_at_ms,
            } => {
                self.conversation_tabs.insert(*conversation_id, tabs.clone());
                if let Some(text) = unsent {
                    self.conversation_unsent.insert(*conversation_id, text.clone());
                } else {
                    self.conversation_unsent.remove(conversation_id);
                }
                if let Some(path) = log_path {
                    self.conversation_log_paths.insert(*conversation_id, path.clone());
                } else {
                    self.conversation_log_paths.remove(conversation_id);
                }
                if let Some(summary) = work {
                    self.conversation_work.insert(*conversation_id, summary.clone());
                } else {
                    self.conversation_work.remove(conversation_id);
                }
                if let Some(ts) = updated_at_ms {
                    self.conversation_updated_at.insert(*conversation_id, *ts);
                }
                true
            }
            Event::AgentInstructionsChanged { instructions } => {
                self.agent_instructions = instructions.clone();
                true
            }
            Event::ServiceStateChanged { state } => {
                if let Some(existing) = self.services.iter_mut().find(|item| item.service == state.service) {
                    *existing = state.clone();
                } else {
                    self.services.push(state.clone());
                }
                true
            }
            Event::ContributionsChanged { contributions } => {
                self.contributions = contributions.clone();
                true
            }
            Event::SettingsChanged { theme } => {
                self.theme = theme.clone();
                true
            }
            Event::BrowserSettingsChanged { settings } => {
                self.settings = settings.clone();
                true
            }
            Event::ExtensionsChanged { extensions } => {
                self.extensions = extensions.clone();
                self.site_extensions = crate::modules::unpinned_site_extensions(extensions);
                crate::modules::apply_extension_order(&mut self.site_extensions, &self.extension_order);
                true
            }
            Event::ExtensionCommandsChanged { commands } => {
                self.extension_commands = commands.clone();
                true
            }
            Event::ExtensionPromptChanged { prompt } => {
                self.pending_extension_prompt = prompt.clone();
                true
            }
            Event::ExtensionInstallChanged { install } => {
                self.extension_install = install.clone();
                true
            }
            Event::LayoutSettingsChanged { layout } => {
                self.layout = layout.clone();
                true
            }
            Event::VimModeChanged { enabled } => {
                self.vim_mode_enabled = *enabled;
                true
            }
            Event::OnboardingChanged { state } => {
                self.onboarding = state.clone();
                true
            }
            Event::ShieldChanged { enabled } => {
                self.shield_enabled = *enabled;
                true
            }
            Event::ImportStarted { .. } => false,
            Event::ZoomChanged { zoom_level } => {
                if (self.zoom_level - *zoom_level).abs() < f32::EPSILON {
                    return false;
                }
                self.zoom_level = *zoom_level;
                true
            }
            Event::TabZoomChanged { tab_id, zoom_level } => {
                if self
                    .tab_zoom
                    .get(tab_id)
                    .is_some_and(|prev| (*prev - *zoom_level).abs() < f32::EPSILON)
                {
                    return false;
                }
                self.tab_zoom.insert(*tab_id, *zoom_level);
                true
            }
            Event::VimPageStateChanged {
                keyed_page,
                page_editing,
                page_canvas_focused,
                explicit_insert,
                mode_transition_pending,
            } => {
                if self.keyed_page == *keyed_page
                    && self.page_editing == *page_editing
                    && self.page_canvas_focused == *page_canvas_focused
                    && self.explicit_insert == *explicit_insert
                    && self.mode_transition_pending == *mode_transition_pending
                {
                    return false;
                }
                self.keyed_page = *keyed_page;
                self.page_editing = *page_editing;
                self.page_canvas_focused = *page_canvas_focused;
                self.explicit_insert = *explicit_insert;
                self.mode_transition_pending = *mode_transition_pending;
                true
            }
            Event::AboutUpdateStatusChanged { status } => {
                self.about_update_status = status.clone();
                true
            }
            Event::UpdaterStateChanged { state } => {
                self.updater = state.clone();
                true
            }
            Event::DrmStateChanged { widevine } => {
                self.drm.widevine = widevine.clone();
                true
            }
            Event::DrmBarChanged { tab_id, bar } => {
                match bar {
                    Some(kind) => {
                        self.drm.tab_bars.insert(*tab_id, kind.clone());
                    }
                    None => {
                        self.drm.tab_bars.remove(tab_id);
                    }
                }
                true
            }
            Event::DrmCheckUpdatesRequested | Event::DrmEnableFromBarRequested { .. } => false,
            Event::ProfileCloseRequested { .. } | Event::ProfileCopyRequested { .. } => false,
            Event::ProfileManagerChanged { state } => {
                self.set_profiles(state.clone());
                true
            }
            Event::UpdateCheckRequested | Event::UpdateDownloadRequested | Event::UpdateRestartRequested => false,
            Event::TabPinnedUrlsChanged { pinned_urls } => {
                self.pinned_urls = pinned_urls.clone();
                true
            }
            Event::TabUnloadedChanged {
                unloaded_tabs,
                discarded_tabs,
            } => {
                self.unloaded_tabs = unloaded_tabs.clone();
                self.discarded_tabs = discarded_tabs.clone();
                self.media_sessions
                    .retain(|session| !unloaded_tabs.contains(&session.tab_id));
                for tab_id in unloaded_tabs {
                    self.tab_videos.remove(tab_id);
                }
                if self
                    .pip_hover_toggle
                    .as_ref()
                    .is_some_and(|h| unloaded_tabs.contains(&h.tab_id))
                {
                    self.pip_hover_toggle = None;
                }
                true
            }
            Event::PinnedCollapsedChanged {
                collapsed_pinned_spaces,
            } => {
                self.collapsed_pinned_spaces = collapsed_pinned_spaces.clone();
                true
            }
            Event::FolderHierarchyChanged {
                folders,
                folder_parents,
            } => {
                self.folders = folders.clone();
                self.folder_parents = folder_parents.clone();
                true
            }
            Event::SearchEngineChanged { engine } => {
                self.search_engine = engine.clone();
                true
            }
            Event::BookmarksChanged { bookmarks } => {
                self.bookmarks = bookmarks.clone();
                true
            }
            Event::BookmarkFoldersChanged { folders } => {
                self.bookmark_folders = folders.clone();
                true
            }
            Event::HistoryChanged { history } => {
                self.history = history.clone();
                true
            }
            Event::SiteInfoUpdated { info } => {
                self.site_info.insert(info.origin.clone(), info.clone());
                true
            }
            Event::ExtensionOrderChanged { order } => {
                self.extension_order = order.clone();
                crate::modules::apply_extension_order(&mut self.site_extensions, &self.extension_order);
                true
            }
            Event::ContentBlockerExceptionsChanged { hosts } => {
                let next: std::collections::BTreeSet<String> = hosts.iter().cloned().collect();
                let next_vec: Vec<String> = next.iter().cloned().collect();
                if self.content_blocker_disabled_hosts == next
                    && self.privacy.content_blocker_disabled_sites == next_vec
                {
                    return false;
                }
                self.content_blocker_disabled_hosts = next;
                self.privacy.content_blocker_disabled_sites = next_vec;
                true
            }
            Event::TabReaderStateChanged {
                tab_id,
                available,
                active,
            } => self.tab_reader.insert(*tab_id, (*available, *active)) != Some((*available, *active)),
            Event::TabReaderSessionChanged { tab_id, session } => match session {
                Some(next) => self.reader_sessions.insert(*tab_id, next.clone()).as_ref() != Some(next),
                None => self.reader_sessions.remove(tab_id).is_some(),
            },
            Event::ReaderVoicesChanged { voices } => {
                if self.reader_voices == *voices {
                    return false;
                }
                self.reader_voices = voices.clone();
                true
            }
            Event::TabMicrophoneInUseChanged { tab_id, in_use } => {
                if *in_use {
                    self.tab_microphone_in_use.insert(*tab_id)
                } else {
                    self.tab_microphone_in_use.remove(tab_id)
                }
            }
            Event::WebNotificationsChanged { active, held_count } => {
                let changed = self.web_notifications != *active || self.held_web_notifications_count != *held_count;
                self.web_notifications = active.clone();
                self.held_web_notifications_count = *held_count;
                changed
            }
            Event::PermissionPromptsChanged { prompts } => {
                if self.permission_prompts == *prompts {
                    return false;
                }
                self.permission_prompts = prompts.clone();
                true
            }
            Event::PermissionDefaultsChanged { defaults } => {
                if self.permission_defaults == *defaults {
                    return false;
                }
                self.permission_defaults = *defaults;
                true
            }
            Event::TabSharingChanged { tab_id, sharing } => match sharing {
                Some(state) => self.tab_sharing.insert(*tab_id, state.clone()).as_ref() != Some(state),
                None => self.tab_sharing.remove(tab_id).is_some(),
            },
            Event::SiteDataCleared { origin } => {
                if let Some(info) = self.site_info.get_mut(origin) {
                    info.clear_data();
                    true
                } else {
                    false
                }
            }
            Event::WebChatChanged {
                sites,
                active_site_id,
                pending_prompt,
                dictating,
            } => {
                self.chat_sites = sites.clone();
                self.active_chat_site_id = active_site_id.clone();
                self.webchat_pending_prompt = pending_prompt.clone();
                self.webchat_dictating = *dictating;
                true
            }
            Event::WebChatStatusChanged { status } => {
                self.webchat_site_status = status.clone();
                true
            }
            Event::WebChatPutBackChanged { target } => {
                self.webchat_put_back = target.clone();
                true
            }
            Event::WebChatLanguagesChanged { languages } => {
                self.webchat_recent_languages = languages.clone();
                self.settings.webchat_recent_languages = languages.clone();
                true
            }
            Event::WebChatAccountsChanged {
                accounts,
                active_account_id,
                same_as_browser,
            } => {
                self.webchat_accounts = accounts.clone();
                self.webchat_active_account_id = active_account_id.clone();
                self.webchat_same_as_browser = *same_as_browser;
                self.settings.webchat_accounts = accounts.clone();
                self.settings.webchat_active_account_id = active_account_id.clone();
                self.settings.webchat_same_as_browser = *same_as_browser;
                true
            }
            Event::PageHintsChanged { hints } => {
                self.page_hints = hints.clone();
                true
            }
            Event::VisualCaretChanged { caret } => {
                self.visual_caret = *caret;
                true
            }
            Event::ScrollFocusChanged { focus } => {
                self.scroll_focus = focus.clone();
                true
            }
            Event::PageFlashed { flash } => {
                self.page_flash = Some(flash.clone());
                true
            }
            Event::PaneChipFlashed { tab_id, seq } => {
                self.chip_flash = Some((*tab_id, *seq));
                true
            }
            Event::PageFindChanged { find } => {
                self.page_find = find.clone();
                true
            }
            Event::TabCaptchaFindingChanged { tab_id, finding } => {
                if let Some(text) = finding {
                    self.tab_captcha_findings.insert(*tab_id, text.clone());
                } else {
                    self.tab_captcha_findings.remove(tab_id);
                }
                true
            }
            Event::DevToolsStateChanged { state } => {
                if self.devtools == *state {
                    return false;
                }
                self.devtools = state.clone();
                true
            }
            Event::ProcessSnapshotsChanged { snapshots } => {
                self.process_snapshots = snapshots.clone();
                true
            }
            Event::TabPerformanceStatsChanged { tab_id, stats } => {
                match stats {
                    Some(stats) => {
                        self.tab_performance_stats.insert(*tab_id, stats.clone());
                    }
                    None => {
                        if self.tab_performance_stats.remove(tab_id).is_none() {
                            return false;
                        }
                    }
                }
                true
            }
            Event::CompositorLayersChanged { tab_id, snapshot } => {
                match snapshot {
                    Some(snapshot) => {
                        self.compositor_layers.insert(*tab_id, snapshot.clone());
                    }
                    None => {
                        if self.compositor_layers.remove(tab_id).is_none() {
                            return false;
                        }
                    }
                }
                true
            }
            Event::TabCrashOverlayChanged { tab_id, overlay } => {
                match overlay {
                    Some(overlay) => {
                        self.tab_crash_overlays.insert(*tab_id, overlay.clone());
                    }
                    None => {
                        if self.tab_crash_overlays.remove(tab_id).is_none() {
                            return false;
                        }
                    }
                }
                true
            }
            Event::PendingCrashReportsChanged { reports, directory } => {
                self.pending_crash_reports = reports.clone();
                if directory.is_some() {
                    self.crash_report_directory = directory.clone();
                }
                true
            }
            Event::WebCompatDraftChanged { draft } => {
                if self.webcompat_draft == *draft {
                    return false;
                }
                self.webcompat_draft = draft.clone();
                true
            }
            Event::TabLinkToHighlightChanged { tab_id, url } => {
                match url {
                    Some(url) => {
                        self.tab_link_to_highlight.insert(*tab_id, url.clone());
                    }
                    None => {
                        if self.tab_link_to_highlight.remove(tab_id).is_none() {
                            return false;
                        }
                    }
                }
                true
            }
            Event::TabContentBlockingChanged { tab_id, blocking } => {
                match blocking {
                    Some(blocking) => {
                        self.tab_content_blocking.insert(*tab_id, blocking.clone());
                    }
                    None => {
                        if self.tab_content_blocking.remove(tab_id).is_none() {
                            return false;
                        }
                    }
                }
                true
            }
            Event::ResultsLearnerChanged { learner } => {
                if self.results_learner == *learner {
                    return false;
                }
                self.results_learner = learner.clone();
                true
            }
            Event::SearchSuggestionsChanged { suggestions } => {
                if self.search_suggestions == *suggestions {
                    return false;
                }
                self.search_suggestions = suggestions.clone();
                true
            }
            Event::CustomSearchEnginesChanged { engines } => {
                self.custom_search_engines = engines.clone();
                true
            }
            Event::PageDumpReceived { title, body } => {
                self.last_page_dump = Some((title.clone(), body.clone()));
                true
            }
            Event::DefaultBrowserChanged { state } => {
                self.default_browser = state.clone();
                true
            }
            Event::PrivacyStateChanged { state } => {
                self.privacy = (**state).clone();
                true
            }
            Event::SpellCheckChanged { state } => {
                self.spellcheck = state.clone();
                true
            }
            Event::TranslationChanged { state } => {
                self.translation = state.clone();
                true
            }
            Event::TabTranslationChanged { tab_id, state } => {
                match state {
                    Some(st) => {
                        self.tab_translations.insert(*tab_id, st.clone());
                    }
                    None => {
                        self.tab_translations.remove(tab_id);
                    }
                }
                true
            }
            Event::ImeCompositionChanged { state } => {
                self.ime = state.clone();
                true
            }
            Event::ScreenReaderActiveChanged { active } => {
                if self.screen_reader_active == *active {
                    return false;
                }
                self.screen_reader_active = *active;
                true
            }
            Event::ImportDialogChanged { state } => {
                self.import_dialog = state.clone();
                true
            }
            Event::ShortcutsChanged { overrides } => {
                self.shortcut_overrides = overrides.clone();
                true
            }
            Event::ImportFinished { summary } => {
                self.import_dialog.last_summary = Some(summary.clone());
                true
            }
            Event::WindowOpened { window } => {
                if !self.windows.iter().any(|w| w.id == window.id) {
                    self.windows.push(window.clone());
                }
                true
            }
            Event::WindowClosed { window_id } => {
                let before = self.windows.len();
                self.windows.retain(|w| w.id != *window_id);
                if self.focused_window == Some(*window_id) {
                    self.focused_window = self.windows.first().map(|w| w.id);
                }
                self.windows.len() != before
            }
            Event::WindowsChanged {
                windows,
                focused_window,
                tab_windows,
                space_owners,
                window_space_last_active,
                private_tabs,
            } => {
                self.windows = windows.clone();
                self.focused_window = *focused_window;
                self.tab_windows = tab_windows.clone();
                self.space_owners = space_owners.clone();
                self.window_space_last_active = window_space_last_active.clone();
                self.private_tabs = private_tabs.clone();
                true
            }
            Event::ClosedWindowsChanged { closed_windows } => {
                self.closed_windows = closed_windows.clone();
                true
            }
            Event::CloseWarningChanged { warning } => {
                if self.close_warning == *warning {
                    return false;
                }
                self.close_warning = warning.clone();
                true
            }
            Event::SyncStateChanged { sync } => {
                if self.sync == **sync {
                    return false;
                }
                self.sync = (**sync).clone();
                true
            }
            Event::WindowClosePreflightRequested { .. }
            | Event::QuitPreflightRequested { .. }
            | Event::ResetPrivateBrowsingSessionRequested
            | Event::AgentRosterChanged
            | Event::QuitRequested
            | Event::ClipboardCopyRequested { .. }
            | Event::ClipboardFilesCopyRequested { .. }
            | Event::LibraryMediaScanRequested { .. }
            | Event::PickerChosen { .. }
            | Event::RegionCaptured { .. }
            | Event::PageMoved { .. }
            | Event::PopupTargetsUpdated { .. }
            | Event::YankRingChanged
            | Event::ViewRequested { .. }
            | Event::ModelReplaced => false,
        }
    }
}
