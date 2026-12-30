/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Unified drag-and-drop model owned by the browser core.
//!
//! Defines one [`DragPayload`] covering every draggable kind (tabs, link, image, text, files, download, history entry,
//! bookmark), every [`DropTarget`] surface with its acceptance rules, conversion from drops into typed [`Command`]s,
//! MIME wire encoding matching the old Zendia / Firefox (`application/x-moz-file`, `text/uri-list`, `text/x-moz-url`,
//! `text/plain`, `x-special/gnome-copied-files`), and the cross-platform [`PlatformDragBackend`] trait.

use crate::address_bar::{LocationInputKind, SearchEngine, classify_location_input};
use crate::commands::Command;
use crate::model::{
    BookmarkId, ChatSiteId, DownloadId, FolderId, HistoryEntryId, SpaceId, TabId, TabMoveTarget, WindowId,
};
use crate::split::DropZone;
use crate::webchat::WebChatImageAttachment;
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Zen's space-switch hover delay when dragging over a space switcher icon or sidebar edge
/// (`zen.tabs.dnd-switch-space-delay` in `prefs/zen/zen.yaml`).
pub const DND_SWITCH_SPACE_DELAY: Duration = Duration::from_millis(500);

/// Maximum non-URI lines scanned in dropped plain text before falling back to a single search query
/// (Firefox `ContentAreaDropListener.sys.mjs`).
const MAX_NON_URI_LINES: usize = 50;

/// Bytes percent-encoded when building a `file://` URI path per RFC 8089 / RFC 3986.
const FILE_URI_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}')
    .add(b'[')
    .add(b']')
    .add(b'^')
    .add(b'\\')
    .add(b'|');

/// Everything that can be dragged inside, into, or out of Zendia.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DragPayload {
    /// One or more browser tabs dragged from the sidebar or spaces library.
    Tabs { tab_ids: Vec<TabId> },
    /// A web or local link with an optional display title.
    Link { url: String, title: Option<String> },
    /// An image with an optional URL, local path, title/alt text, source tab (for credentialed page fetches),
    /// and/or inline encoded bytes + MIME (from external image drags or page-origin drags).
    Image {
        url: Option<String>,
        path: Option<PathBuf>,
        title: Option<String>,
        source_tab_id: Option<TabId>,
        bytes: Option<Vec<u8>>,
        mime: Option<String>,
    },
    /// Plain text (one or more URLs, or a search phrase).
    Text { text: String },
    /// One or more local files from the OS or library.
    Files { paths: Vec<PathBuf> },
    /// A finished download row from the Downloads library.
    Download {
        download_id: DownloadId,
        path: PathBuf,
        url: String,
        filename: String,
    },
    /// A visit row from the History library.
    HistoryEntry {
        entry_id: HistoryEntryId,
        url: String,
        title: String,
    },
    /// A bookmark item from the Bookmarks library.
    Bookmark {
        bookmark_id: BookmarkId,
        url: String,
        title: String,
    },
    /// The video playing in a tab, at the moment it was dragged (from the sidebar's media card): its frame goes to
    /// the agent or web chat, and `url` is the page's address at that time where the site has one ([`timestamped_url`]).
    Video {
        tab_id: TabId,
        url: String,
        title: Option<String>,
        /// Where the video was, in whole milliseconds.
        time_ms: Option<u64>,
    },
}

/// Where a drop that asks something goes ([`crate::commands::Command::DndAsk`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DropAskTarget {
    /// The agent panel's composer, in the window the drop happened in.
    Agent,
    /// A web chat site: `site_id` (the active one when `None`), or every site when `all`.
    WebChat { site_id: Option<ChatSiteId>, all: bool },
}

/// What a drop on the agent or web chat stands for, so their prompts apply (`None`: files, downloads; they only
/// attach).
pub fn drop_ask_kind(payload: &DragPayload) -> Option<crate::webchat::AskKind> {
    use crate::webchat::AskKind;
    match payload {
        DragPayload::Text { text } if !text.trim().is_empty() => Some(AskKind::Selection),
        DragPayload::Link { url, .. } | DragPayload::HistoryEntry { url, .. } | DragPayload::Bookmark { url, .. }
            if !is_disallowed_drop_scheme(url) =>
        {
            Some(AskKind::Link)
        }
        DragPayload::Image { .. } if payload.webchat_attach_kind().is_some() => Some(AskKind::Image),
        DragPayload::Tabs { tab_ids } => match tab_ids.len() {
            0 => None,
            1 => Some(AskKind::Page),
            _ => Some(AskKind::Tabs),
        },
        DragPayload::Video { .. } => Some(AskKind::Video),
        _ => None,
    }
}

/// The prompts a drop on the agent or web chat offers while hovering, in order: each sends at once. Built-in web
/// chat prompt ids ([`crate::webchat::builtin_prompts`]).
pub fn drop_quick_actions(kind: crate::webchat::AskKind) -> &'static [&'static str] {
    use crate::webchat::AskKind;
    match kind {
        AskKind::Selection | AskKind::Editable => &["explain", "summarize", "translate"],
        AskKind::Link => &["summarize-link"],
        AskKind::Image => &["describe", "ocr", "translate-image"],
        AskKind::Video => &["describe", "explain-image"],
        AskKind::Page => &["summarize-page", "key-points", "translate-page"],
        AskKind::Tabs => &["summarize-tabs", "compare-tabs"],
        AskKind::Region => &[],
    }
}

/// `url` at `secs` into its video, where the site takes a time in the address (YouTube `t=`, Vimeo `#t=`); other
/// pages keep their address.
pub fn timestamped_url(url: &str, secs: f64) -> String {
    let Ok(mut parsed) = url::Url::parse(url) else {
        return url.to_string();
    };
    if !secs.is_finite() || secs < 1.0 {
        return url.to_string();
    }
    let whole = secs.floor() as u64;
    let host = parsed
        .host_str()
        .unwrap_or("")
        .trim_start_matches("www.")
        .trim_start_matches("m.")
        .to_string();
    if host == "youtube.com" || host == "youtu.be" || host == "music.youtube.com" {
        let kept: Vec<(String, String)> = parsed
            .query_pairs()
            .filter(|(k, _)| k != "t" && k != "start")
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        parsed
            .query_pairs_mut()
            .clear()
            .extend_pairs(kept)
            .append_pair("t", &format!("{whole}s"));
        return parsed.to_string();
    }
    if host == "vimeo.com" || host == "player.vimeo.com" {
        parsed.set_fragment(Some(&format!("t={whole}s")));
        return parsed.to_string();
    }
    url.to_string()
}

/// The address that searches the web with the image at `image_url`, for `engine` (see
/// [`DragPayload::image_search_url`]).
pub fn reverse_image_search_url(engine: &SearchEngine, image_url: &str) -> String {
    let encoded: String = utf8_percent_encode(image_url, QUERY_ENCODE_SET).collect();
    let host = url::Url::parse(&engine.search_url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
        .unwrap_or_default();
    if host.ends_with("bing.com") {
        format!("https://www.bing.com/images/search?view=detailv2&iss=sbi&q=imgurl:{encoded}")
    } else if host.contains("yandex.") {
        format!("https://yandex.com/images/search?rpt=imageview&url={encoded}")
    } else {
        format!("https://lens.google.com/uploadbyurl?url={encoded}")
    }
}

/// Bytes percent-encoded when an address goes in another's query string.
const QUERY_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'&')
    .add(b'+')
    .add(b'<')
    .add(b'=')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}');

/// `secs` as the clock a player shows (`1:05`, `1:02:09`).
pub fn format_media_time(secs: f64) -> String {
    let total = if secs.is_finite() && secs > 0.0 {
        secs.floor() as u64
    } else {
        0
    };
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Every surface in Zendia that can accept a drop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DropTarget {
    /// Insert into the sidebar tab list (pinned, normal, folder, or essentials) at `target`.
    TabList { target: TabMoveTarget },
    /// Load directly inside an existing tab (or group into a folder when dragging another tab).
    Tab { tab_id: TabId },
    /// Open in (or move tabs into) the target space.
    SpaceIcon { space_id: SpaceId },
    /// Open in (or move tabs into) a sidebar folder.
    Folder { folder_id: FolderId },
    /// Open in (or move tabs into) the essentials grid.
    Essentials { index: usize },
    /// Open/split alongside `target_tab_id` on `zone`'s edge.
    SplitEdge { target_tab_id: TabId, zone: DropZone },
    /// Navigate or search in the active tab via the address bar.
    AddressBar,
    /// Attach local files to the agent composer.
    AgentComposer,
    /// Attach files/images to a Web Chat site's message box, or deliver dropped text/links to its page.
    WebChat { site_id: Option<ChatSiteId> },
    /// Add dropped URLs or files to the Downloads library / link grabber.
    DownloadsLibrary,
    /// Hand local files to the web page's HTML5 drag-and-drop / `<input type=file>` target.
    Page { tab_id: TabId },
}

/// Which kind of attachment overlay hint the Web Chat panel shows while dragging over its site stage.
///
/// Text and plain links return `None` because they fall through to the chat site's page without showing the dashed
/// attachment overlay (`ZendiaWebChatDock.sys.mjs` `#dropped`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebChatAttachHintKind {
    /// Local files (`"Drop to attach to {site}"`).
    Files,
    /// An image from a tab, Library media/preview, or external app (`"Drop to attach the image to {site}"`).
    Image,
}

/// Drag operations offered to external OS applications.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DragActions {
    pub copy: bool,
    pub move_: bool,
    pub link: bool,
}

impl DragActions {
    pub const COPY_MOVE: Self = Self {
        copy: true,
        move_: true,
        link: false,
    };

    pub const COPY_LINK: Self = Self {
        copy: true,
        move_: false,
        link: true,
    };

    pub const COPY_ONLY: Self = Self {
        copy: true,
        move_: false,
        link: false,
    };
}

/// Wire-ready MIME payload exported to other OS applications (X11 XDND, Wayland `wl_data_device`, macOS, Windows).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WireDragData {
    /// Ordered `(mime_type, bytes)` representations offered to external drop targets.
    pub entries: Vec<(String, Vec<u8>)>,
    /// Allowed drag operations (`copyMove` for files, `copyLink` for links).
    pub actions: DragActions,
    /// Concise display label for Zendia's drag preview pill.
    pub label: String,
    /// Optional local preview file path (for images/downloads).
    pub preview_path: Option<PathBuf>,
}

/// Cross-platform OS drag-out interface. Linux X11/Wayland plugs in now; macOS (`NSDraggingSession`) and Windows
/// (`DoDragDrop`) implement the same trait later.
pub trait PlatformDragBackend: Send + Sync {
    /// Starts an outgoing OS drag session for `window_id` with the encoded wire payload.
    fn start_drag(&self, window_id: WindowId, data: WireDragData) -> bool;

    /// Reports live pointer coordinates (physical pixels relative to `window_id`) during an outgoing drag.
    fn update_pointer(&self, window_id: WindowId, x: f64, y: f64);

    /// Completes or cancels the active outgoing OS drag session for `window_id`.
    fn finish_drag(&self, window_id: WindowId, cancel: bool);
}

/// Converts a local filesystem path into a properly percent-encoded `file://` URI.
/// The payload of a drag the user started inside a web page, from the engine's report of it (`view_did_start_drag`):
/// the page's drag data store items (`text/uri-list`, `text/plain`, …) and Zendia's hints
/// `application/x-zendia-drag-source` (`link`, `image` or `element`) and `application/x-zendia-link-title`. An image
/// keeps the tab it came from, so it can be fetched with that page's credentials. `None` when nothing usable is
/// dragged, or the URL has a scheme a drop must not carry (`javascript:`, …).
pub fn payload_from_page_drag(
    types: &[String],
    values: &[String],
    source_tab_id: Option<TabId>,
) -> Option<DragPayload> {
    let get = |wanted: &str| {
        types
            .iter()
            .zip(values)
            .find(|(t, _)| t.eq_ignore_ascii_case(wanted))
            .map(|(_, v)| v.as_str())
    };
    // Internal Zendia hints are appended last by EventHandler; read from the end as defense-in-depth.
    let get_hint = |wanted: &str| {
        types
            .iter()
            .zip(values)
            .rfind(|(t, _)| t.eq_ignore_ascii_case(wanted))
            .map(|(_, v)| v.as_str())
    };
    let source = get_hint("application/x-zendia-drag-source").unwrap_or("element");
    let url = get("text/uri-list")
        .and_then(|list| {
            list.lines()
                .map(str::trim)
                .find(|line| !line.is_empty() && !line.starts_with('#'))
        })
        .or_else(|| get("text/x-moz-url").and_then(|v| v.lines().next()))
        .map(str::to_string);
    let text = get("text/plain").map(str::trim).filter(|t| !t.is_empty());

    if let Some(url) = url {
        // An image drawn from a `data:` URL (thumbnails, pasted pictures, generated images) carries its own bytes:
        // the drag holds them, never the URL, so nothing can navigate to it.
        if source == "image"
            && let Some((bytes, mime)) =
                crate::webchat::decode_image_data_url(&url, crate::webchat::MAX_DROPPED_IMAGE_BYTES)
        {
            return Some(DragPayload::Image {
                url: None,
                path: None,
                title: None,
                source_tab_id,
                bytes: Some(bytes),
                mime: Some(mime),
            });
        }
        // Page-initiated drags must never carry `file://` or privileged internal schemes (prevents local file
        // exfiltration when dragged onto another window or after leaving a window).
        if !is_allowed_page_drag_scheme(&url) {
            return None;
        }
        if source == "image" {
            return Some(DragPayload::Image {
                url: Some(url),
                path: None,
                title: None,
                source_tab_id,
                bytes: None,
                mime: None,
            });
        }
        let title = get_hint("application/x-zendia-link-title")
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string);
        return Some(DragPayload::Link { url, title });
    }
    text.map(|text| DragPayload::Text { text: text.to_string() })
}

/// Whether `url` has an explicit web scheme safe to originate from an untrusted web page's `dragstart` event.
/// Blocks `file:`, `about:`, `javascript:`, `data:`, `chrome-extension:`, `moz-extension:`, `zendia:`, etc.
pub fn is_allowed_page_drag_scheme(url: &str) -> bool {
    let trimmed = url.trim();
    let Some((scheme, rest)) = trimmed.split_once(':') else {
        return false;
    };
    !rest.is_empty()
        && matches!(
            scheme.to_ascii_lowercase().as_str(),
            "http" | "https" | "mailto" | "ftp" | "magnet"
        )
}

pub fn path_to_file_uri(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim_start_matches('/');
    let mut encoded = String::with_capacity(trimmed.len() + 12);
    encoded.push_str("file:///");
    for (idx, segment) in trimmed.split('/').enumerate() {
        if idx > 0 {
            encoded.push('/');
        }
        for part in utf8_percent_encode(segment, FILE_URI_ENCODE_SET) {
            encoded.push_str(part);
        }
    }
    encoded
}

/// Whether `url` uses a scheme disallowed for untrusted drops (`javascript:`, `data:`, `vbscript:`),
/// matching Firefox's `Services.droppedLinkHandler.dropLinks(event, /* disallowInherit = */ true)`.
pub fn is_disallowed_drop_scheme(url: &str) -> bool {
    let trimmed = url.trim();
    let Some((scheme, _)) = trimmed.split_once(':') else {
        return false;
    };
    matches!(scheme.to_ascii_lowercase().as_str(), "javascript" | "data" | "vbscript")
}

/// Escapes HTML special characters for `text/html` link drags (`UrlbarInputBase.mjs:6524`).
fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn validate_url_candidate(raw: &str, engine: &SearchEngine, disallow_inherit: bool) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if disallow_inherit && is_disallowed_drop_scheme(trimmed) {
        return None;
    }
    match classify_location_input(trimmed, engine)? {
        LocationInputKind::Url { normalized_url, .. } => {
            if disallow_inherit && is_disallowed_drop_scheme(&normalized_url) {
                None
            } else {
                Some(normalized_url)
            }
        }
        LocationInputKind::Search { search_url, .. } => Some(search_url),
    }
}

/// Extracts navigable URLs from plain text using Firefox's `ContentAreaDropListener._addLinksFromItem` rules:
/// - Comment lines starting with `#` and empty lines are skipped.
/// - If at least one line classifies as a URL (scanning at most 50 non-URL lines), every URL line is returned.
/// - Otherwise, all whitespace is collapsed to single spaces and turned into one search URL using `engine`.
pub fn extract_urls_from_text(text: &str, engine: &SearchEngine, disallow_inherit: bool) -> Vec<String> {
    let mut urls = Vec::new();
    let mut non_uri_lines = 0usize;
    let mut has_uri = false;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if disallow_inherit && is_disallowed_drop_scheme(line) {
            non_uri_lines += 1;
            if non_uri_lines > MAX_NON_URI_LINES {
                break;
            }
            continue;
        }
        if let Some(LocationInputKind::Url { normalized_url, .. }) = classify_location_input(line, engine) {
            if !disallow_inherit || !is_disallowed_drop_scheme(&normalized_url) {
                has_uri = true;
                urls.push(normalized_url);
            }
        } else {
            non_uri_lines += 1;
            if non_uri_lines > MAX_NON_URI_LINES {
                break;
            }
        }
    }

    if has_uri {
        return urls;
    }

    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return Vec::new();
    }
    if disallow_inherit && is_disallowed_drop_scheme(&collapsed) {
        return Vec::new();
    }
    vec![engine.search_url_for(&collapsed)]
}

impl DragPayload {
    /// Human-readable short label for drag preview pills and status hints.
    pub fn display_label(&self) -> String {
        match self {
            Self::Tabs { tab_ids } => {
                if tab_ids.len() == 1 {
                    "1 tab".to_string()
                } else {
                    format!("{} tabs", tab_ids.len())
                }
            }
            Self::Link { url, title } => title
                .as_deref()
                .filter(|t| !t.trim().is_empty())
                .unwrap_or(url.as_str())
                .to_string(),
            Self::Image { url, path, title, .. } => title
                .as_deref()
                .filter(|t| !t.trim().is_empty())
                .map(str::to_string)
                .or_else(|| {
                    path.as_ref()
                        .and_then(|p| p.file_name())
                        .map(|n| n.to_string_lossy().into_owned())
                })
                .or_else(|| url.clone())
                .unwrap_or_else(|| "Image".to_string()),
            Self::Text { text } => {
                let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
                if collapsed.len() > 48 {
                    format!("{}…", collapsed.chars().take(47).collect::<String>())
                } else {
                    collapsed
                }
            }
            Self::Files { paths } => match paths.as_slice() {
                [] => "Files".to_string(),
                [single] => single
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| single.display().to_string()),
                many => format!("{} files", many.len()),
            },
            Self::Download { filename, .. } => filename.clone(),
            Self::HistoryEntry { title, url, .. } => {
                if title.trim().is_empty() {
                    url.clone()
                } else {
                    title.clone()
                }
            }
            Self::Bookmark { title, url, .. } => {
                if title.trim().is_empty() {
                    url.clone()
                } else {
                    title.clone()
                }
            }
            Self::Video {
                title, url, time_ms, ..
            } => {
                let name = title
                    .as_deref()
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or(url.as_str());
                match time_ms {
                    Some(ms) => format!("{name} at {}", format_media_time(*ms as f64 / 1000.0)),
                    None => name.to_string(),
                }
            }
        }
    }

    /// Secondary subtitle (host/path) for drag preview pills.
    pub fn display_subtitle(&self) -> Option<String> {
        match self {
            Self::Link { url, .. }
            | Self::HistoryEntry { url, .. }
            | Self::Bookmark { url, .. }
            | Self::Video { url, .. } => Some(crate::address_bar::display_url_for_result(url)),
            Self::Download { path, .. } => path.parent().map(|p| p.display().to_string()),
            Self::Image { path: Some(p), .. } => p.parent().map(|d| d.display().to_string()),
            Self::Image { url: Some(u), .. } => Some(crate::address_bar::display_url_for_result(u)),
            Self::Files { paths } if paths.len() == 1 => paths[0].parent().map(|d| d.display().to_string()),
            _ => None,
        }
    }

    /// Interface icon meaning name for this payload (`IconGuide.md`).
    pub fn icon_name(&self) -> &'static str {
        match self {
            Self::Tabs { .. } => "tab",
            Self::Link { .. } => "link",
            Self::Image { .. } => "image",
            Self::Text { .. } => "search",
            Self::Files { .. } => "document",
            Self::Download { .. } => "downloads",
            Self::HistoryEntry { .. } => "history",
            Self::Bookmark { .. } => "bookmark",
            Self::Video { .. } => "video",
        }
    }

    /// Local filesystem paths carried by this payload (for page uploads, agent attachments, and OS file drags).
    pub fn local_paths(&self) -> Vec<PathBuf> {
        match self {
            Self::Files { paths } => paths.clone(),
            Self::Download { path, .. } => vec![path.clone()],
            Self::Image { path: Some(path), .. } => vec![path.clone()],
            _ => Vec::new(),
        }
    }

    /// Whether this payload carries local files (used to distinguish page-upload drops from split-edge link drops).
    pub fn is_file_payload(&self) -> bool {
        matches!(
            self,
            Self::Files { .. } | Self::Download { .. } | Self::Image { path: Some(_), .. }
        )
    }

    /// For an image on the web (`http(s)`), the address that searches with it: the search engine's own image search
    /// where it has one that takes an address (Bing, Yandex), else Google Lens. `None` for other payloads and for
    /// images that have no web address (their bytes only).
    pub fn image_search_url(&self, engine: &SearchEngine) -> Option<String> {
        let Self::Image { url: Some(url), .. } = self else {
            return None;
        };
        let url = url.trim();
        let lower = url.to_ascii_lowercase();
        if !(lower.starts_with("http://") || lower.starts_with("https://")) {
            return None;
        }
        Some(reverse_image_search_url(engine, url))
    }

    /// What a drop puts in the agent's message: dropped text, or a link's address.
    pub fn agent_drop_text(&self) -> Option<String> {
        let text = match self {
            Self::Text { text } => text.as_str(),
            Self::Link { url, .. }
            | Self::HistoryEntry { url, .. }
            | Self::Bookmark { url, .. }
            | Self::Video { url, .. } => {
                if is_disallowed_drop_scheme(url) {
                    return None;
                }
                url.as_str()
            }
            _ => return None,
        };
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_string())
    }

    /// Classifies whether the Web Chat panel intercepts this payload as an attachment (showing the dashed
    /// `"Drop to attach..."` overlay) or lets it fall through to the site's page (`None`, for plain text and links).
    pub fn webchat_attach_kind(&self) -> Option<WebChatAttachHintKind> {
        match self {
            Self::Files { paths } if !paths.is_empty() => Some(WebChatAttachHintKind::Files),
            Self::Download { path, .. } if !path.as_os_str().is_empty() => Some(WebChatAttachHintKind::Files),
            Self::Image {
                url, path, bytes, mime, ..
            } if url.as_deref().is_some_and(|u| !u.trim().is_empty())
                || path.as_ref().is_some_and(|p| !p.as_os_str().is_empty())
                || bytes.as_ref().is_some_and(|b| !b.is_empty())
                || mime
                    .as_deref()
                    .is_some_and(|m| m.trim().to_ascii_lowercase().starts_with("image/")) =>
            {
                Some(WebChatAttachHintKind::Image)
            }
            _ => None,
        }
    }

    /// Extracts navigable URLs for tab/space/split drops.
    pub fn extract_urls(&self, engine: &SearchEngine, disallow_inherit: bool) -> Vec<String> {
        match self {
            Self::Tabs { .. } => Vec::new(),
            Self::Link { url, .. }
            | Self::HistoryEntry { url, .. }
            | Self::Bookmark { url, .. }
            | Self::Video { url, .. } => validate_url_candidate(url, engine, disallow_inherit)
                .into_iter()
                .collect(),
            Self::Image { url, path, .. } => {
                if let Some(u) = url.as_deref()
                    && let Some(valid) = validate_url_candidate(u, engine, disallow_inherit)
                {
                    return vec![valid];
                }
                path.as_ref().map(|p| path_to_file_uri(p)).into_iter().collect()
            }
            Self::Text { text } => extract_urls_from_text(text, engine, disallow_inherit),
            Self::Files { paths } => paths.iter().map(|p| path_to_file_uri(p)).collect(),
            Self::Download { path, url, .. } => {
                if !path.as_os_str().is_empty() {
                    vec![path_to_file_uri(path)]
                } else {
                    validate_url_candidate(url, engine, disallow_inherit)
                        .into_iter()
                        .collect()
                }
            }
        }
    }

    /// Extracts the input string for an address bar drop (`AddressBarSubmit`), preserving search text so the
    /// address bar applies Zendia's search engine and URL fixup identically to typing.
    pub fn extract_address_bar_input(&self, disallow_inherit: bool) -> Option<String> {
        match self {
            Self::Tabs { .. } => None,
            Self::Link { url, .. }
            | Self::HistoryEntry { url, .. }
            | Self::Bookmark { url, .. }
            | Self::Video { url, .. } => {
                let trimmed = url.trim();
                if trimmed.is_empty() || (disallow_inherit && is_disallowed_drop_scheme(trimmed)) {
                    None
                } else {
                    Some(trimmed.to_string())
                }
            }
            Self::Image { url, path, .. } => {
                if let Some(u) = url.as_deref().map(str::trim).filter(|u| !u.is_empty())
                    && (!disallow_inherit || !is_disallowed_drop_scheme(u))
                {
                    return Some(u.to_string());
                }
                path.as_ref().map(|p| path_to_file_uri(p))
            }
            Self::Text { text } => {
                let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
                if collapsed.is_empty() || (disallow_inherit && is_disallowed_drop_scheme(&collapsed)) {
                    None
                } else {
                    Some(collapsed)
                }
            }
            Self::Files { paths } => paths.first().map(|p| path_to_file_uri(p)),
            Self::Download { path, url, .. } => {
                if !path.as_os_str().is_empty() {
                    Some(path_to_file_uri(path))
                } else {
                    let trimmed = url.trim();
                    (!trimmed.is_empty() && (!disallow_inherit || !is_disallowed_drop_scheme(trimmed)))
                        .then(|| trimmed.to_string())
                }
            }
        }
    }

    /// Encodes this payload into OS drag-and-drop MIME representations matching the old Zendia:
    /// - Files (`Download`, `Files`, `Image` with path): `application/x-moz-file`, `text/uri-list`,
    ///   `x-special/gnome-copied-files`, `text/plain;charset=utf-8`, `UTF8_STRING`, `text/plain` (`copyMove`).
    /// - Links (`Link`, `HistoryEntry`, `Bookmark`): `text/x-moz-url` (`{url}\n{title}`), `text/uri-list`,
    ///   `text/plain;charset=utf-8`, `UTF8_STRING`, `text/plain`, `text/html` (`copyLink`).
    /// - Text: `text/plain;charset=utf-8`, `UTF8_STRING`, `text/plain` (`copy`).
    ///
    /// When `require_files_exist` is true, file drags require at least one existing file on disk (matching old
    /// Zendia's `file.exists()` guard in `ZenLibraryDownloadsSection.mjs:542` and `ZenLibraryMediaSection.mjs:292`).
    pub fn to_wire_drag_data(&self, require_files_exist: bool) -> Option<WireDragData> {
        match self {
            Self::Tabs { .. } => None,
            Self::Download { path, filename, .. } => {
                if require_files_exist && !path.is_file() {
                    return None;
                }
                Some(encode_files_wire(
                    std::slice::from_ref(path),
                    filename.clone(),
                    Some(path.clone()),
                ))
            }
            Self::Files { paths } => {
                let valid: Vec<PathBuf> = paths
                    .iter()
                    .filter(|p| !p.as_os_str().is_empty() && (!require_files_exist || p.is_file()))
                    .cloned()
                    .collect();
                if valid.is_empty() {
                    return None;
                }
                let preview = valid.first().cloned();
                Some(encode_files_wire(&valid, self.display_label(), preview))
            }
            Self::Image {
                url,
                path,
                title,
                bytes,
                mime,
                ..
            } => {
                if let Some(p) = path
                    && !p.as_os_str().is_empty()
                    && (!require_files_exist || p.is_file())
                {
                    return Some(encode_files_wire(
                        std::slice::from_ref(p),
                        self.display_label(),
                        Some(p.clone()),
                    ));
                }
                if let Some(u) = url.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
                    let display = title.as_deref().filter(|t| !t.trim().is_empty()).unwrap_or(u);
                    return Some(encode_link_wire(u, display));
                }
                if let Some(raw) = bytes.as_ref().filter(|b| !b.is_empty()) {
                    let mime_name = mime.clone().unwrap_or_else(|| "image/png".to_string());
                    return Some(WireDragData {
                        entries: vec![(mime_name, raw.clone())],
                        actions: DragActions::COPY_ONLY,
                        label: self.display_label(),
                        preview_path: None,
                    });
                }
                None
            }
            Self::Link { url, title } => {
                let url = url.trim();
                if url.is_empty() {
                    return None;
                }
                let display = title.as_deref().filter(|t| !t.trim().is_empty()).unwrap_or(url);
                Some(encode_link_wire(url, display))
            }
            Self::Video { url, .. } => {
                let url = url.trim();
                if url.is_empty() || is_disallowed_drop_scheme(url) {
                    return None;
                }
                Some(encode_link_wire(url, &self.display_label()))
            }
            Self::HistoryEntry { url, title, .. } | Self::Bookmark { url, title, .. } => {
                let url = url.trim();
                if url.is_empty() {
                    return None;
                }
                let display = if title.trim().is_empty() { url } else { title.trim() };
                Some(encode_link_wire(url, display))
            }
            Self::Text { text } => {
                if text.trim().is_empty() {
                    return None;
                }
                let bytes = text.as_bytes().to_vec();
                Some(WireDragData {
                    entries: vec![
                        ("text/plain;charset=utf-8".to_string(), bytes.clone()),
                        ("UTF8_STRING".to_string(), bytes.clone()),
                        ("text/plain".to_string(), bytes),
                    ],
                    actions: DragActions::COPY_ONLY,
                    label: self.display_label(),
                    preview_path: None,
                })
            }
        }
    }
}

fn encode_files_wire(paths: &[PathBuf], label: String, preview_path: Option<PathBuf>) -> WireDragData {
    let uris: Vec<String> = paths.iter().map(|p| path_to_file_uri(p)).collect();
    let uri_list = format!("{}\r\n", uris.join("\r\n"));
    let moz_file = paths
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("\n");
    let gnome_copied = format!("copy\n{}", uris.join("\n"));
    let plain = uris.join("\n");

    WireDragData {
        entries: vec![
            ("text/uri-list".to_string(), uri_list.into_bytes()),
            ("application/x-moz-file".to_string(), moz_file.into_bytes()),
            ("x-special/gnome-copied-files".to_string(), gnome_copied.into_bytes()),
            ("text/plain;charset=utf-8".to_string(), plain.as_bytes().to_vec()),
            ("UTF8_STRING".to_string(), plain.as_bytes().to_vec()),
            ("text/plain".to_string(), plain.into_bytes()),
        ],
        actions: DragActions::COPY_MOVE,
        label,
        preview_path,
    }
}

fn encode_link_wire(url: &str, title: &str) -> WireDragData {
    // Strip control characters and never advertise `file://` or dangerous schemes on outgoing link drags.
    let safe_url = if is_disallowed_drop_scheme(url)
        || url.trim().to_ascii_lowercase().starts_with("file:")
        || url.contains('\r')
        || url.contains('\n')
    {
        ""
    } else {
        url
    };
    let safe_title = title.replace(['\r', '\n'], " ");
    let moz_url = format!("{safe_url}\n{safe_title}");
    let uri_list = format!("{safe_url}\r\n");
    let html = format!("<a href=\"{}\">{}</a>", escape_html(safe_url), escape_html(&safe_title));

    let mut entries = vec![
        ("text/plain;charset=utf-8".to_string(), safe_url.as_bytes().to_vec()),
        ("UTF8_STRING".to_string(), safe_url.as_bytes().to_vec()),
        ("text/plain".to_string(), safe_url.as_bytes().to_vec()),
        ("text/html".to_string(), html.into_bytes()),
    ];
    if !safe_url.is_empty() {
        entries.insert(0, ("text/uri-list".to_string(), uri_list.into_bytes()));
        entries.insert(0, ("text/x-moz-url".to_string(), moz_url.into_bytes()));
    }

    WireDragData {
        entries,
        actions: DragActions::COPY_LINK,
        label: safe_title,
        preview_path: None,
    }
}

/// Decides whether `target` accepts `payload`.
pub fn accepts_drop(target: &DropTarget, payload: &DragPayload) -> bool {
    match target {
        DropTarget::TabList { .. } | DropTarget::SpaceIcon { .. } | DropTarget::Folder { .. } => match payload {
            DragPayload::Tabs { tab_ids } => !tab_ids.is_empty(),
            _ => payload.extract_address_bar_input(true).is_some(),
        },
        DropTarget::Essentials { .. } => match payload {
            DragPayload::Tabs { tab_ids } => !tab_ids.is_empty(),
            _ => payload.extract_address_bar_input(true).is_some(),
        },
        DropTarget::Tab { tab_id } => match payload {
            DragPayload::Tabs { tab_ids } => tab_ids.iter().any(|id| id != tab_id),
            _ => payload.extract_address_bar_input(true).is_some(),
        },
        DropTarget::SplitEdge { target_tab_id, .. } => match payload {
            DragPayload::Tabs { tab_ids } => tab_ids.iter().any(|id| id != target_tab_id),
            _ => payload.extract_address_bar_input(true).is_some(),
        },
        DropTarget::AddressBar => match payload {
            DragPayload::Tabs { .. } => false,
            _ => payload.extract_address_bar_input(true).is_some(),
        },
        // Files and images attach to the request; text and links go into the message, as a text box takes them.
        DropTarget::AgentComposer => {
            payload.webchat_attach_kind().is_some()
                || payload.agent_drop_text().is_some()
                || drop_ask_kind(payload).is_some()
        }
        DropTarget::WebChat { .. } => {
            if payload.webchat_attach_kind().is_some() || drop_ask_kind(payload).is_some() {
                return true;
            }
            match payload {
                DragPayload::Text { text } => !text.trim().is_empty(),
                DragPayload::Link { url, .. }
                | DragPayload::HistoryEntry { url, .. }
                | DragPayload::Bookmark { url, .. } => {
                    let trimmed = url.trim();
                    !trimmed.is_empty() && !is_disallowed_drop_scheme(trimmed)
                }
                _ => false,
            }
        }
        DropTarget::DownloadsLibrary => match payload {
            DragPayload::Tabs { .. } => false,
            DragPayload::Files { paths } => !paths.is_empty(),
            DragPayload::Download { .. } => false,
            _ => payload.extract_address_bar_input(true).is_some(),
        },
        // Files and raw images go to the page's upload areas; text into the field under the pointer (or drop handler).
        DropTarget::Page { .. } => {
            !payload.local_paths().is_empty()
                || matches!(payload, DragPayload::Image { bytes: Some(bytes), .. } if !bytes.is_empty())
                || matches!(payload, DragPayload::Text { text } if !text.trim().is_empty())
        }
    }
}

/// Turns a validated drop of `payload` onto `target` into the ordered typed [`Command`]s the browser core executes.
///
/// `in_background` follows Firefox's `browser.tabs.loadInBackground` (Shift-drop flips it).
pub fn commands_for_drop(
    target: &DropTarget,
    payload: &DragPayload,
    search_engine: &SearchEngine,
    in_background: bool,
) -> Vec<Command> {
    if !accepts_drop(target, payload) {
        return Vec::new();
    }
    let activate = !in_background;
    match target {
        DropTarget::TabList { target: move_target } => match payload {
            DragPayload::Tabs { tab_ids } => tab_ids
                .iter()
                .map(|&tab_id| Command::TabMove {
                    tab_id,
                    target: *move_target,
                })
                .collect(),
            _ => {
                let urls = payload.extract_urls(search_engine, true);
                urls.into_iter()
                    .enumerate()
                    .map(|(idx, url)| Command::TabNewAt {
                        url: Some(url),
                        target: offset_move_target(*move_target, idx),
                        activate: activate && idx == 0,
                    })
                    .collect()
            }
        },
        DropTarget::Tab { tab_id } => match payload {
            DragPayload::Tabs { tab_ids } => {
                let mut grouped = Vec::with_capacity(tab_ids.len() + 1);
                grouped.push(*tab_id);
                for &id in tab_ids {
                    if id != *tab_id && !grouped.contains(&id) {
                        grouped.push(id);
                    }
                }
                if grouped.len() >= 2 {
                    vec![Command::FolderGroupTabs {
                        name: None,
                        tab_ids: grouped,
                        force_new: false,
                        parent_folder_id: None,
                    }]
                } else {
                    Vec::new()
                }
            }
            _ => {
                let urls = payload.extract_urls(search_engine, true);
                let mut cmds = Vec::with_capacity(urls.len() + 1);
                if let Some((first, rest)) = urls.split_first() {
                    cmds.push(Command::NavigationLoadUrl {
                        tab_id: Some(*tab_id),
                        input: first.clone(),
                    });
                    if activate {
                        cmds.push(Command::TabActivate { tab_id: *tab_id });
                    }
                    for extra in rest {
                        cmds.push(Command::TabNew {
                            url: Some(extra.clone()),
                            after: Some(*tab_id),
                            activate: false,
                        });
                    }
                }
                cmds
            }
        },
        DropTarget::SpaceIcon { space_id } => match payload {
            DragPayload::Tabs { tab_ids } => tab_ids
                .iter()
                .map(|&tab_id| Command::TabMoveToSpace {
                    tab_id: Some(tab_id),
                    space_id: *space_id,
                })
                .collect(),
            _ => {
                let urls = payload.extract_urls(search_engine, true);
                urls.into_iter()
                    .enumerate()
                    .map(|(idx, url)| Command::SpaceOpenUrl {
                        space_id: *space_id,
                        url,
                        activate: activate && idx == 0,
                    })
                    .collect()
            }
        },
        DropTarget::Folder { folder_id } => match payload {
            DragPayload::Tabs { tab_ids } => tab_ids
                .iter()
                .map(|&tab_id| Command::TabMoveToFolder {
                    tab_id: Some(tab_id),
                    folder_id: Some(*folder_id),
                })
                .collect(),
            _ => {
                let urls = payload.extract_urls(search_engine, true);
                urls.into_iter()
                    .enumerate()
                    .map(|(idx, url)| Command::TabNewAt {
                        url: Some(url),
                        target: TabMoveTarget::Folder {
                            folder_id: *folder_id,
                            index: usize::MAX,
                        },
                        activate: activate && idx == 0,
                    })
                    .collect()
            }
        },
        DropTarget::Essentials { index } => match payload {
            DragPayload::Tabs { tab_ids } => tab_ids
                .iter()
                .enumerate()
                .map(|(offset, &tab_id)| Command::TabMove {
                    tab_id,
                    target: TabMoveTarget::Essential {
                        index: index.saturating_add(offset),
                    },
                })
                .collect(),
            _ => {
                let urls = payload.extract_urls(search_engine, true);
                urls.into_iter()
                    .enumerate()
                    .map(|(idx, url)| Command::TabNewAt {
                        url: Some(url),
                        target: TabMoveTarget::Essential {
                            index: index.saturating_add(idx),
                        },
                        activate: activate && idx == 0,
                    })
                    .collect()
            }
        },
        DropTarget::SplitEdge { target_tab_id, zone } => match payload {
            DragPayload::Tabs { tab_ids } => tab_ids
                .iter()
                .find(|&&id| id != *target_tab_id)
                .map(|&dragged| {
                    vec![Command::SplitDrop {
                        tab_id: dragged,
                        target_tab_id: *target_tab_id,
                        zone: *zone,
                    }]
                })
                .unwrap_or_default(),
            _ => {
                let urls = payload.extract_urls(search_engine, true);
                urls.into_iter()
                    .take(1)
                    .map(|url| Command::SplitOpenUrl {
                        tab_id: Some(*target_tab_id),
                        url,
                        zone: Some(*zone),
                    })
                    .collect()
            }
        },
        // An image from the web searches with itself (reverse image search); anything else navigates or searches.
        DropTarget::AddressBar => payload
            .image_search_url(search_engine)
            .or_else(|| payload.extract_address_bar_input(true))
            .map(|input| vec![Command::AddressBarSubmit { input, new_tab: false }])
            .unwrap_or_default(),
        DropTarget::DownloadsLibrary => {
            let mut cmds = Vec::new();
            let mut links = Vec::new();
            for path in payload.local_paths() {
                let text = path.to_string_lossy().into_owned();
                if text.to_ascii_lowercase().ends_with(".torrent") {
                    cmds.push(Command::DownloadTorrentOpen { source: text });
                }
            }
            if payload.local_paths().is_empty() {
                for url in payload.extract_urls(search_engine, true) {
                    let lower = url.to_ascii_lowercase();
                    if lower.starts_with("magnet:") || lower.ends_with(".torrent") {
                        cmds.push(Command::DownloadTorrentOpen { source: url });
                    } else if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("ftp")
                    {
                        links.push(url);
                    }
                }
            }
            if !links.is_empty() {
                let mode = (links.len() > 1).then(|| "list".to_string());
                cmds.push(Command::DownloadAddDialogOpen {
                    input: Some(links.join("\n")),
                    mode,
                });
            }
            cmds
        }
        DropTarget::WebChat { site_id } => match payload {
            DragPayload::Files { paths } if !paths.is_empty() => vec![Command::WebChatAttach {
                site_id: site_id.clone(),
                paths: paths.clone(),
                image: None,
            }],
            DragPayload::Download { path, .. } if !path.as_os_str().is_empty() => vec![Command::WebChatAttach {
                site_id: site_id.clone(),
                paths: vec![path.clone()],
                image: None,
            }],
            DragPayload::Image {
                url,
                path,
                title,
                source_tab_id,
                bytes,
                mime,
            } => vec![Command::WebChatAttach {
                site_id: site_id.clone(),
                paths: Vec::new(),
                image: Some(Box::new(WebChatImageAttachment {
                    url: url.clone(),
                    path: path.clone(),
                    title: title.clone(),
                    source_tab_id: *source_tab_id,
                    bytes: bytes.clone(),
                    mime: mime.clone(),
                })),
            }],
            DragPayload::Text { text } => vec![Command::WebChatDropData {
                site_id: site_id.clone(),
                text: Some(text.clone()),
                urls: Vec::new(),
                title: None,
                local_x: None,
                local_y: None,
            }],
            DragPayload::Link { url, title } => vec![Command::WebChatDropData {
                site_id: site_id.clone(),
                text: None,
                urls: vec![url.clone()],
                title: title.clone(),
                local_x: None,
                local_y: None,
            }],
            DragPayload::HistoryEntry { url, title, .. } | DragPayload::Bookmark { url, title, .. } => {
                vec![Command::WebChatDropData {
                    site_id: site_id.clone(),
                    text: None,
                    urls: vec![url.clone()],
                    title: (!title.trim().is_empty()).then(|| title.clone()),
                    local_x: None,
                    local_y: None,
                }]
            }
            _ => Vec::new(),
        },
        // Page file drops and agent attachments are handled by their respective surface pipelines
        // (`view_enqueue_drag_event` and `stage_attachment_paths`).
        DropTarget::AgentComposer | DropTarget::Page { .. } => Vec::new(),
    }
}

fn offset_move_target(target: TabMoveTarget, offset: usize) -> TabMoveTarget {
    match target {
        TabMoveTarget::Normal { space_id, index } => TabMoveTarget::Normal {
            space_id,
            index: index.saturating_add(offset),
        },
        TabMoveTarget::Pinned { space_id, index } => TabMoveTarget::Pinned {
            space_id,
            index: index.saturating_add(offset),
        },
        TabMoveTarget::Folder { folder_id, index } => TabMoveTarget::Folder {
            folder_id,
            index: index.saturating_add(offset),
        },
        TabMoveTarget::Essential { index } => TabMoveTarget::Essential {
            index: index.saturating_add(offset),
        },
    }
}

#[cfg(test)]
mod tests {
    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn page_drags_become_links_images_or_text() {
        let link = payload_from_page_drag(
            &strings(&[
                "text/uri-list",
                "application/x-zendia-link-title",
                "application/x-zendia-drag-source",
            ]),
            &strings(&["https://example.org/a\r\n", "  Example  ", "link"]),
            Some(TabId(3)),
        );
        assert_eq!(
            link,
            Some(DragPayload::Link {
                url: "https://example.org/a".to_string(),
                title: Some("Example".to_string())
            })
        );
        let image = payload_from_page_drag(
            &strings(&["text/uri-list", "application/x-zendia-drag-source"]),
            &strings(&["# comment\r\nhttps://example.org/p.png", "image"]),
            Some(TabId(3)),
        );
        assert!(matches!(
            image,
            Some(DragPayload::Image { url: Some(ref u), source_tab_id: Some(TabId(3)), .. }) if u == "https://example.org/p.png"
        ));
        let text = payload_from_page_drag(
            &strings(&["text/plain", "application/x-zendia-drag-source"]),
            &strings(&["hello", "element"]),
            None,
        );
        assert_eq!(
            text,
            Some(DragPayload::Text {
                text: "hello".to_string()
            })
        );
        let script = payload_from_page_drag(
            &strings(&["text/uri-list", "application/x-zendia-drag-source"]),
            &strings(&["javascript:alert(1)", "link"]),
            None,
        );
        assert_eq!(script, None);
        let inline = payload_from_page_drag(
            &strings(&["text/uri-list", "application/x-zendia-drag-source"]),
            &strings(&["data:image/png;base64,iVBORw0KGgo=", "image"]),
            Some(TabId(3)),
        );
        assert!(matches!(
            inline,
            Some(DragPayload::Image { url: None, bytes: Some(ref b), mime: Some(ref m), source_tab_id: Some(TabId(3)), .. })
                if b.starts_with(b"\x89PNG") && m == "image/png"
        ));
        let inline = inline.unwrap();
        assert!(accepts_drop(&DropTarget::AgentComposer, &inline));
        assert!(accepts_drop(
            &DropTarget::WebChat {
                site_id: Some(ChatSiteId("chatgpt".into()))
            },
            &inline
        ));
        assert!(!accepts_drop(&DropTarget::AddressBar, &inline));
        // A `data:` URL dragged as a link or that is no image still carries nothing.
        assert_eq!(
            payload_from_page_drag(
                &strings(&["text/uri-list", "application/x-zendia-drag-source"]),
                &strings(&["data:text/html,<b>x</b>", "image"]),
                None
            ),
            None
        );
        assert_eq!(
            payload_from_page_drag(
                &strings(&["application/x-zendia-drag-source"]),
                &strings(&["element"]),
                None
            ),
            None
        );
    }

    use super::*;

    #[test]
    fn every_quick_action_is_a_prompt_for_its_kind() {
        use crate::webchat::{AskKind, find_prompt};
        for &kind in AskKind::ALL {
            for id in drop_quick_actions(kind) {
                assert!(find_prompt(id, kind, "").is_some(), "{id} is no prompt for {kind:?}");
            }
        }
        let tab = DragPayload::Tabs {
            tab_ids: vec![TabId(1)],
        };
        assert_eq!(drop_ask_kind(&tab), Some(AskKind::Page));
        let tabs = DragPayload::Tabs {
            tab_ids: vec![TabId(1), TabId(2)],
        };
        assert_eq!(drop_ask_kind(&tabs), Some(AskKind::Tabs));
        assert!(accepts_drop(&DropTarget::AgentComposer, &tab));
        assert!(accepts_drop(&DropTarget::WebChat { site_id: None }, &tabs));
        assert_eq!(
            drop_ask_kind(&DragPayload::Files {
                paths: vec![PathBuf::from("/tmp/a.pdf")]
            }),
            None
        );
    }

    #[test]
    fn web_images_dropped_on_the_address_bar_search_with_themselves() {
        let image = DragPayload::Image {
            url: Some("https://example.org/a b.png?x=1&y=2".into()),
            path: None,
            title: None,
            source_tab_id: None,
            bytes: None,
            mime: None,
        };
        let cmds = commands_for_drop(&DropTarget::AddressBar, &image, &engine(), false);
        assert_eq!(
            cmds,
            vec![Command::AddressBarSubmit {
                input: "https://lens.google.com/uploadbyurl?url=https://example.org/a%20b.png%3Fx%3D1%26y%3D2".into(),
                new_tab: false
            }]
        );
        let bing = SearchEngine::new("Bing", "https://www.bing.com/search?q=%s");
        assert!(
            image
                .image_search_url(&bing)
                .unwrap()
                .starts_with("https://www.bing.com/images/search")
        );
        // A link still navigates; an image dropped on the tab list still opens the image.
        let link = DragPayload::Link {
            url: "https://example.org/".into(),
            title: None,
        };
        assert_eq!(link.image_search_url(&engine()), None);
        assert_eq!(
            image.extract_urls(&engine(), true),
            vec!["https://example.org/a b.png?x=1&y=2".to_string()]
        );
    }

    #[test]
    fn video_frames_carry_a_timestamped_address() {
        assert_eq!(
            timestamped_url("https://www.youtube.com/watch?v=abc&t=5s", 83.7),
            "https://www.youtube.com/watch?v=abc&t=83s"
        );
        assert_eq!(
            timestamped_url("https://vimeo.com/123", 61.0),
            "https://vimeo.com/123#t=61s"
        );
        assert_eq!(timestamped_url("https://example.org/v", 61.0), "https://example.org/v");
        assert_eq!(
            timestamped_url("https://www.youtube.com/watch?v=abc", 0.4),
            "https://www.youtube.com/watch?v=abc"
        );
        assert_eq!(format_media_time(83.7), "1:23");
        assert_eq!(format_media_time(3729.0), "1:02:09");
        let video = DragPayload::Video {
            tab_id: TabId(4),
            url: "https://www.youtube.com/watch?v=abc&t=83s".into(),
            title: Some("Talk".into()),
            time_ms: Some(83_700),
        };
        assert_eq!(video.display_label(), "Talk at 1:23");
        assert!(accepts_drop(&DropTarget::AgentComposer, &video));
        assert!(accepts_drop(
            &DropTarget::TabList {
                target: TabMoveTarget::Normal {
                    space_id: None,
                    index: 0
                }
            },
            &video
        ));
    }

    fn engine() -> SearchEngine {
        SearchEngine::new("DuckDuckGo", "https://duckduckgo.com/?q=%s")
    }

    #[test]
    fn path_to_file_uri_percent_encodes_spaces_and_specials() {
        let uri = path_to_file_uri(Path::new("/tmp/My Docs/report #1 (final).pdf"));
        assert_eq!(uri, "file:///tmp/My%20Docs/report%20%231%20(final).pdf");
    }

    #[test]
    fn disallows_javascript_and_data_urls_on_chrome_drops() {
        let js = DragPayload::Link {
            url: "javascript:alert(1)".into(),
            title: None,
        };
        let data = DragPayload::Link {
            url: "data:text/html,<h1>x</h1>".into(),
            title: None,
        };
        assert!(!accepts_drop(&DropTarget::AddressBar, &js));
        assert!(!accepts_drop(&DropTarget::AddressBar, &data));
        assert!(!accepts_drop(&DropTarget::Tab { tab_id: TabId(1) }, &js));
        assert!(commands_for_drop(&DropTarget::AddressBar, &js, &engine(), false).is_empty());
    }

    #[test]
    fn plain_text_extracts_urls_or_falls_back_to_single_search() {
        let mixed = "# comment\nnot a url\nhttps://ladybird.org/\nhttp://example.com/a\n";
        assert_eq!(
            extract_urls_from_text(mixed, &engine(), true),
            vec!["https://ladybird.org/", "http://example.com/a"]
        );

        let phrase = "  liquid glass\n   drag and drop  ";
        assert_eq!(
            extract_urls_from_text(phrase, &engine(), true),
            vec!["https://duckduckgo.com/?q=liquid+glass+drag+and+drop"]
        );
    }

    #[test]
    fn drop_targets_resolve_to_typed_commands() {
        let link = DragPayload::Link {
            url: "https://example.org/docs".into(),
            title: Some("Docs".into()),
        };

        let cmds = commands_for_drop(
            &DropTarget::TabList {
                target: TabMoveTarget::Normal {
                    space_id: Some(SpaceId(1)),
                    index: 2,
                },
            },
            &link,
            &engine(),
            false,
        );
        assert_eq!(
            cmds,
            vec![Command::TabNewAt {
                url: Some("https://example.org/docs".into()),
                target: TabMoveTarget::Normal {
                    space_id: Some(SpaceId(1)),
                    index: 2,
                },
                activate: true,
            }]
        );

        let cmds = commands_for_drop(&DropTarget::Tab { tab_id: TabId(7) }, &link, &engine(), false);
        assert_eq!(
            cmds,
            vec![
                Command::NavigationLoadUrl {
                    tab_id: Some(TabId(7)),
                    input: "https://example.org/docs".into(),
                },
                Command::TabActivate { tab_id: TabId(7) },
            ]
        );

        let cmds = commands_for_drop(&DropTarget::SpaceIcon { space_id: SpaceId(2) }, &link, &engine(), false);
        assert_eq!(
            cmds,
            vec![Command::SpaceOpenUrl {
                space_id: SpaceId(2),
                url: "https://example.org/docs".into(),
                activate: true,
            }]
        );

        let cmds = commands_for_drop(
            &DropTarget::SplitEdge {
                target_tab_id: TabId(3),
                zone: DropZone::Left,
            },
            &link,
            &engine(),
            false,
        );
        assert_eq!(
            cmds,
            vec![Command::SplitOpenUrl {
                tab_id: Some(TabId(3)),
                url: "https://example.org/docs".into(),
                zone: Some(DropZone::Left),
            }]
        );

        let text = DragPayload::Text {
            text: "rust lang".into(),
        };
        let cmds = commands_for_drop(&DropTarget::AddressBar, &text, &engine(), false);
        assert_eq!(
            cmds,
            vec![Command::AddressBarSubmit {
                input: "rust lang".into(),
                new_tab: false,
            }]
        );
    }

    #[test]
    fn wire_encoding_matches_old_zendia_mime_types() {
        let dl = DragPayload::Download {
            download_id: DownloadId(1),
            path: PathBuf::from("/tmp/example file.txt"),
            url: "https://example.org/example%20file.txt".into(),
            filename: "example file.txt".into(),
        };
        let wire = dl.to_wire_drag_data(false).expect("file wire data");
        assert_eq!(wire.actions, DragActions::COPY_MOVE);
        let map: std::collections::HashMap<&str, &[u8]> =
            wire.entries.iter().map(|(k, v)| (k.as_str(), v.as_slice())).collect();
        assert_eq!(map["text/uri-list"], b"file:///tmp/example%20file.txt\r\n");
        assert_eq!(map["application/x-moz-file"], b"/tmp/example file.txt");
        assert_eq!(
            map["x-special/gnome-copied-files"],
            b"copy\nfile:///tmp/example%20file.txt"
        );

        let hist = DragPayload::HistoryEntry {
            entry_id: HistoryEntryId(5),
            url: "https://ladybird.org/".into(),
            title: "Ladybird Browser".into(),
        };
        let wire = hist.to_wire_drag_data(false).expect("link wire data");
        assert_eq!(wire.actions, DragActions::COPY_LINK);
        let map: std::collections::HashMap<&str, &[u8]> =
            wire.entries.iter().map(|(k, v)| (k.as_str(), v.as_slice())).collect();
        assert_eq!(map["text/x-moz-url"], b"https://ladybird.org/\nLadybird Browser");
        assert_eq!(map["text/uri-list"], b"https://ladybird.org/\r\n");
        assert_eq!(map["text/plain"], b"https://ladybird.org/");
        assert_eq!(
            map["text/html"],
            b"<a href=\"https://ladybird.org/\">Ladybird Browser</a>"
        );
    }

    #[test]
    fn page_takes_files_and_text_and_agent_takes_files_images_text_and_links() {
        let link = DragPayload::Link {
            url: "https://example.org".into(),
            title: None,
        };
        let files = DragPayload::Files {
            paths: vec![PathBuf::from("/tmp/a.png")],
        };
        assert!(!accepts_drop(&DropTarget::Page { tab_id: TabId(1) }, &link));
        assert!(accepts_drop(&DropTarget::Page { tab_id: TabId(1) }, &files));
        // Text goes into the page's field under the pointer.
        assert!(accepts_drop(
            &DropTarget::Page { tab_id: TabId(1) },
            &DragPayload::Text { text: "hi".into() }
        ));
        assert!(!accepts_drop(
            &DropTarget::Page { tab_id: TabId(1) },
            &DragPayload::Text { text: " ".into() }
        ));
        assert!(accepts_drop(&DropTarget::AgentComposer, &link));
        assert!(accepts_drop(&DropTarget::AgentComposer, &files));
        let image = DragPayload::Image {
            url: Some("https://example.org/a.png".into()),
            path: None,
            title: None,
            source_tab_id: None,
            bytes: None,
            mime: None,
        };
        assert!(accepts_drop(&DropTarget::AgentComposer, &image));
        let text = DragPayload::Text {
            text: "  hello  ".into(),
        };
        assert_eq!(text.agent_drop_text().as_deref(), Some("hello"));
        assert!(accepts_drop(&DropTarget::AgentComposer, &text));
        assert!(!accepts_drop(
            &DropTarget::AgentComposer,
            &DragPayload::Text { text: "  ".into() }
        ));
        let script = DragPayload::Link {
            url: "javascript:alert(1)".into(),
            title: None,
        };
        assert!(!accepts_drop(&DropTarget::AgentComposer, &script));
        // A sidebar tab gives the agent its page (`dnd.ask`).
        assert!(accepts_drop(
            &DropTarget::AgentComposer,
            &DragPayload::Tabs {
                tab_ids: vec![TabId(2)]
            }
        ));
    }

    #[test]
    fn webchat_target_classifies_files_images_text_and_links() {
        let target = DropTarget::WebChat {
            site_id: Some(ChatSiteId::new("claude")),
        };

        let files = DragPayload::Files {
            paths: vec![PathBuf::from("/tmp/notes.md")],
        };
        assert_eq!(files.webchat_attach_kind(), Some(WebChatAttachHintKind::Files));
        assert!(accepts_drop(&target, &files));
        assert_eq!(
            commands_for_drop(&target, &files, &engine(), false),
            vec![Command::WebChatAttach {
                site_id: Some(ChatSiteId::new("claude")),
                paths: vec![PathBuf::from("/tmp/notes.md")],
                image: None,
            }]
        );

        let image = DragPayload::Image {
            url: Some("https://example.com/photo.png".into()),
            path: None,
            title: Some("Photo".into()),
            source_tab_id: Some(TabId(4)),
            bytes: None,
            mime: None,
        };
        assert_eq!(image.webchat_attach_kind(), Some(WebChatAttachHintKind::Image));
        assert!(accepts_drop(&target, &image));
        assert_eq!(
            commands_for_drop(&target, &image, &engine(), false),
            vec![Command::WebChatAttach {
                site_id: Some(ChatSiteId::new("claude")),
                paths: Vec::new(),
                image: Some(Box::new(WebChatImageAttachment {
                    url: Some("https://example.com/photo.png".into()),
                    path: None,
                    title: Some("Photo".into()),
                    source_tab_id: Some(TabId(4)),
                    bytes: None,
                    mime: None,
                })),
            }]
        );

        let text = DragPayload::Text {
            text: "plain dropped text".into(),
        };
        assert_eq!(text.webchat_attach_kind(), None);
        assert!(accepts_drop(&target, &text));
        assert_eq!(
            commands_for_drop(&target, &text, &engine(), false),
            vec![Command::WebChatDropData {
                site_id: Some(ChatSiteId::new("claude")),
                text: Some("plain dropped text".into()),
                urls: Vec::new(),
                title: None,
                local_x: None,
                local_y: None,
            }]
        );

        let link = DragPayload::Link {
            url: "https://ladybird.org/".into(),
            title: Some("Ladybird".into()),
        };
        assert_eq!(link.webchat_attach_kind(), None);
        assert!(accepts_drop(&target, &link));
        assert_eq!(
            commands_for_drop(&target, &link, &engine(), false),
            vec![Command::WebChatDropData {
                site_id: Some(ChatSiteId::new("claude")),
                text: None,
                urls: vec!["https://ladybird.org/".into()],
                title: Some("Ladybird".into()),
                local_x: None,
                local_y: None,
            }]
        );

        let js = DragPayload::Link {
            url: "javascript:alert(1)".into(),
            title: None,
        };
        assert!(!accepts_drop(&target, &js));

        // A sidebar tab gives the site its page (`dnd.ask`).
        let tabs = DragPayload::Tabs {
            tab_ids: vec![TabId(1)],
        };
        assert!(accepts_drop(&target, &tabs));
    }
}
