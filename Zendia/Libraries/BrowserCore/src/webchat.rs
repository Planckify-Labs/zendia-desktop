/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Web chat site catalog, URL normalization, Ask prompt templates, language selection, and live status types.
//!
//! Pure domain types and helpers live here so Freya, headless runners, and unit tests all share one source of truth.

use crate::model::{ChatSite, ChatSiteId, TabId};
use base64::Engine as _;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Built-in side panel identifier for Zendia's web chat panel.
pub const WEBCHAT_PANEL_ID: &str = "zendia.webchat";

/// Default logical width of the web chat side panel (`460 px`).
pub const WEBCHAT_DEFAULT_WIDTH: f32 = 460.0;

/// Maximum tabs included in one multi-tab Web Chat Ask request.
pub const MAX_ASK_TABS: usize = 12;

/// Maximum number of local files accepted in one drop onto the Web Chat panel
/// (`MAX_DROPPED_FILES` in `ZendiaWebChatDock.sys.mjs:54`).
pub const MAX_DROPPED_FILES: usize = 10;

/// Maximum per-file size (50 MiB) accepted in a drop onto the Web Chat panel
/// (`MAX_DROPPED_BYTES` in `ZendiaWebChatDock.sys.mjs:55`).
pub const MAX_DROPPED_BYTES: u64 = 50 * 1024 * 1024;

/// Maximum byte size (20 MiB) accepted for a fetched remote image dropped onto the Web Chat panel
/// (`MAX_IMAGE_BYTES` in `ZendiaWebChatAsk.sys.mjs:53`).
pub const MAX_DROPPED_IMAGE_BYTES: usize = 20 * 1024 * 1024;

/// Idle delay before the Web Chat drop hint hides after the pointer stops moving
/// (`#hideDropHint(400)` in `ZendiaWebChatDock.sys.mjs:610`).
pub const DROP_HINT_IDLE_HIDE_DELAY: Duration = Duration::from_millis(400);

/// Grace delay before the Web Chat drop hint hides after `dragleave`
/// (`#hideDropHint(150)` in `ZendiaWebChatDock.sys.mjs:594`).
pub const DROP_HINT_LEAVE_HIDE_DELAY: Duration = Duration::from_millis(150);

/// Default maximum selected-text character limit before cutting.
pub const DEFAULT_TEXT_LIMIT: usize = 30_000;

/// Default maximum page-text character limit before cutting.
pub const DEFAULT_PAGE_LIMIT: usize = 60_000;

/// Exact toast copy from Zendia's Web Chat localization catalog (`zen-general.ftl`).
pub const TOAST_NO_SELECTION: &str = "Select some text to ask about first.";
pub const TOAST_NO_IMAGE: &str = "No image on screen to ask about.";
pub const TOAST_NO_REPLY: &str = "No reply to put back yet.";
pub const TOAST_SYNCED_LOGINS: &str = "Browser logins copied to the web chat.";

pub fn toast_no_attach(site_name: &str) -> String {
    format!("{site_name} did not take the image. Sign in to it, or drop the image in yourself.")
}

/// The site never finished uploading what was attached, so the prompt waits in its box instead of being sent.
pub fn toast_upload_stuck(site_name: &str) -> String {
    format!("{site_name} is still uploading the file. Your prompt is in its box: send it once the upload finishes.")
}

pub fn toast_not_ready(site_name: &str) -> String {
    format!("{site_name} is not ready. Sign in to it in the panel, then ask again.")
}

pub fn toast_file_failed(site_name: &str) -> String {
    format!("{site_name} did not take the file. It may not take this kind of file, or wants you signed in.")
}

/// Drop-overlay hint text when hovering local files over a Web Chat site (`ZendiaWebChatDock.sys.mjs:608`).
pub fn drop_hint_files(site_name: &str) -> String {
    format!("Drop to attach to {site_name}")
}

/// Drop-overlay hint text when hovering an image over a Web Chat site (`ZendiaWebChatDock.sys.mjs:607`).
pub fn drop_hint_image(site_name: &str) -> String {
    format!("Drop to attach the image to {site_name}")
}

/// Image payload to attach to a Web Chat site's message box (from a tab, Library media, preview, or another app).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebChatImageAttachment {
    /// Image URL (`http://`, `https://`, or `data:image/...`), fetched with `source_tab_id`'s credentials.
    pub url: Option<String>,
    /// Local image file path (e.g. Library media item or media preview).
    pub path: Option<PathBuf>,
    /// Optional alt text / display title used as a filename fallback when no URL or path is present.
    pub title: Option<String>,
    /// Source tab whose cookie jar / credentials should be used when fetching `url`
    /// (falls back to the active tab when `None`).
    pub source_tab_id: Option<TabId>,
    /// Optional pre-encoded image bytes (from external `image/*` XDND/Wayland drops or page-origin drags).
    pub bytes: Option<Vec<u8>>,
    /// Optional MIME type for `bytes` (e.g. `"image/png"`).
    pub mime: Option<String>,
}

/// Sanitizes a filename segment following `ZendiaWebChatDock.sys.mjs:649` (`replace(/[^\w.-]+/g, "_")`).
fn sanitize_filename_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_underscore = false;
    for ch in raw.chars() {
        let keep = ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-');
        if keep {
            out.push(ch);
            prev_underscore = false;
        } else if !prev_underscore {
            out.push('_');
            prev_underscore = true;
        }
    }
    if out.is_empty() || out == "." || out == ".." {
        String::new()
    } else {
        out
    }
}

/// File extension corresponding to a common image MIME type.
pub fn extension_for_image_mime(mime: &str) -> &'static str {
    match mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "image/jpeg" | "image/jpg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        "image/avif" => "avif",
        "image/bmp" => "bmp",
        "image/x-icon" | "image/vnd.microsoft.icon" => "ico",
        _ => "png",
    }
}

/// Derives the attachment filename for a dropped image following `ZendiaWebChatDock.sys.mjs:646-650`.
///
/// For `http`/`https` URLs, percent-decodes the final path segment and replaces runs of characters outside
/// `[A-Za-z0-9_.-]` with `_` (falling back to `"image"`). For local paths, uses the file's basename. For `data:`
/// URLs or inline image bytes, uses `title` (if present) or `image.<ext>`.
pub fn dropped_image_filename(url: Option<&str>, path: Option<&Path>, title: Option<&str>, mime: &str) -> String {
    if let Some(raw_url) = url.map(str::trim).filter(|s| !s.is_empty()) {
        if raw_url.len() >= 5 && raw_url[..5].eq_ignore_ascii_case("data:") {
            if let Some(t) = title.map(str::trim).filter(|s| !s.is_empty()) {
                let sanitized = sanitize_filename_segment(t);
                if !sanitized.is_empty() && sanitized != "_" {
                    return if sanitized.contains('.') {
                        sanitized
                    } else {
                        format!("{sanitized}.{}", extension_for_image_mime(mime))
                    };
                }
            }
            return format!("image.{}", extension_for_image_mime(mime));
        }
        if let Ok(parsed) = url::Url::parse(raw_url) {
            let last = parsed.path().rsplit('/').next().unwrap_or("");
            if !last.is_empty() {
                let decoded = percent_encoding::percent_decode_str(last).decode_utf8_lossy();
                let sanitized = sanitize_filename_segment(&decoded);
                if !sanitized.is_empty() {
                    return sanitized;
                }
            }
        }
        return "image".to_string();
    }
    if let Some(local) = path
        && let Some(name) = local.file_name().map(|n| n.to_string_lossy().into_owned())
        && !name.trim().is_empty()
    {
        return name;
    }
    if let Some(t) = title.map(str::trim).filter(|s| !s.is_empty()) {
        let sanitized = sanitize_filename_segment(t);
        if !sanitized.is_empty() && sanitized != "_" {
            return if sanitized.contains('.') {
                sanitized
            } else {
                format!("{sanitized}.{}", extension_for_image_mime(mime))
            };
        }
    }
    format!("image.{}", extension_for_image_mime(mime))
}

/// Sniffs common image MIME types from leading magic bytes.
pub fn sniff_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.starts_with(b"BM") {
        Some("image/bmp")
    } else {
        None
    }
}

/// Infers a MIME type from a file's extension and leading magic bytes, defaulting to `"application/octet-stream"`.
pub fn infer_mime_type(path: &Path, bytes: &[u8]) -> String {
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        let known = match ext.to_ascii_lowercase().as_str() {
            "png" => Some("image/png"),
            "jpg" | "jpeg" => Some("image/jpeg"),
            "gif" => Some("image/gif"),
            "webp" => Some("image/webp"),
            "svg" => Some("image/svg+xml"),
            "avif" => Some("image/avif"),
            "bmp" => Some("image/bmp"),
            "ico" => Some("image/x-icon"),
            "pdf" => Some("application/pdf"),
            "txt" | "log" => Some("text/plain"),
            "md" | "markdown" => Some("text/markdown"),
            "csv" => Some("text/csv"),
            "json" => Some("application/json"),
            "xml" => Some("application/xml"),
            "html" | "htm" => Some("text/html"),
            "css" => Some("text/css"),
            "js" | "mjs" | "cjs" => Some("text/javascript"),
            "ts" | "tsx" | "jsx" | "rs" | "py" | "go" | "c" | "h" | "cpp" | "cc" | "java" | "sh" | "toml" | "yaml"
            | "yml" => Some("text/plain"),
            "zip" => Some("application/zip"),
            "tar" => Some("application/x-tar"),
            "gz" | "tgz" => Some("application/gzip"),
            "mp3" => Some("audio/mpeg"),
            "wav" => Some("audio/wav"),
            "ogg" => Some("audio/ogg"),
            "mp4" => Some("video/mp4"),
            "webm" => Some("video/webm"),
            "mov" => Some("video/quicktime"),
            "doc" => Some("application/msword"),
            "docx" => Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
            "xls" => Some("application/vnd.ms-excel"),
            "xlsx" => Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
            "ppt" => Some("application/vnd.ms-powerpoint"),
            "pptx" => Some("application/vnd.openxmlformats-officedocument.presentationml.presentation"),
            _ => None,
        };
        if let Some(mime) = known {
            return mime.to_string();
        }
    }
    if let Some(mime) = sniff_image_mime(bytes) {
        return mime.to_string();
    }
    if bytes.starts_with(b"%PDF-") {
        return "application/pdf".to_string();
    }
    "application/octet-stream".to_string()
}

/// Decodes a `data:image/...` URL into raw bytes and its lowercase MIME type, enforcing `max_bytes`.
pub fn decode_image_data_url(raw: &str, max_bytes: usize) -> Option<(Vec<u8>, String)> {
    let trimmed = raw.trim();
    if trimmed.len() < 5 || !trimmed[..5].eq_ignore_ascii_case("data:") {
        return None;
    }
    let rest = &trimmed[5..];
    let (meta, payload) = rest.split_once(',')?;
    let mut parts = meta.split(';');
    let mime = parts.next()?.trim().to_ascii_lowercase();
    if !mime.starts_with("image/") {
        return None;
    }
    let is_base64 = parts.any(|p| p.trim().eq_ignore_ascii_case("base64"));
    let bytes = if is_base64 {
        let compact: String = payload.chars().filter(|c| !c.is_ascii_whitespace()).collect();
        base64::engine::general_purpose::STANDARD
            .decode(&compact)
            .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(&compact))
            .ok()?
    } else {
        percent_encoding::percent_decode_str(payload).collect::<Vec<u8>>()
    };
    if bytes.is_empty() || bytes.len() > max_bytes {
        return None;
    }
    Some((bytes, mime))
}

/// Applies the old Zendia file-drop limits (`ZendiaWebChatDock.sys.mjs:630-633`): takes at most
/// [`MAX_DROPPED_FILES`] (10) paths and keeps only regular files with size `<= MAX_DROPPED_BYTES` (50 MiB).
pub fn filter_dropped_files(paths: &[PathBuf]) -> Vec<PathBuf> {
    paths
        .iter()
        .take(MAX_DROPPED_FILES)
        .filter(|path| {
            std::fs::metadata(path)
                .map(|meta| meta.is_file() && meta.len() <= MAX_DROPPED_BYTES)
                .unwrap_or(false)
        })
        .cloned()
        .collect()
}

/// Live activity status for one Web Chat site in the side panel and toolbar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WebChatSiteStatus {
    /// True while the site is actively generating a reply to a Zendia Ask prompt.
    pub replying: bool,
    /// True once a reply finished while the panel was closed or another site was in front.
    pub unseen: bool,
}

/// One Web Chat account entry, backed by its own isolated Hub browsing container when not sharing regular browsing.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WebChatAccount {
    pub id: String,
    pub name: String,
}

/// A chat site the person added, as it is saved in the settings.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WebChatCustomSite {
    pub id: String,
    pub name: String,
    pub url: String,
}

impl WebChatCustomSite {
    pub fn of(site: &ChatSite) -> Self {
        Self {
            id: site.id.0.clone(),
            name: site.name.clone(),
            url: site.url.clone(),
        }
    }

    pub fn into_site(self) -> ChatSite {
        ChatSite {
            id: ChatSiteId::new(self.id),
            name: self.name,
            url: self.url,
            icon: "web-chat".to_string(),
            accent_hex: "#7aa2f7".to_string(),
            is_custom: true,
        }
    }
}

/// Default Web Chat account list (`Account 1`).
pub fn default_webchat_accounts() -> Vec<WebChatAccount> {
    vec![WebChatAccount {
        id: "default".to_string(),
        name: "Account 1".to_string(),
    }]
}

/// Default active Web Chat account ID.
pub fn default_webchat_active_account_id() -> String {
    "default".to_string()
}

/// Default value for whether Web Chat shares regular browsing cookies (`true`).
pub fn default_webchat_same_as_browser() -> bool {
    true
}

/// Hub container name for a Web Chat account.
///
/// Returns `None` when `same_as_browser` is `true` (sharing the regular browsing session / cookie jar), or
/// `Some("webchat-<account_id>")` for an isolated browsing container.
pub fn webchat_container_name(account_id: &str, same_as_browser: bool) -> Option<String> {
    if same_as_browser {
        None
    } else {
        let clean = account_id.trim();
        let id = if clean.is_empty() { "default" } else { clean };
        Some(format!("webchat-{id}"))
    }
}

/// Tracks a tab's editable selection whose Web Chat reply can be put back in place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebChatPutBackTarget {
    pub tab_id: TabId,
    pub site_id: ChatSiteId,
    /// True once the chat site has finished writing a non-empty reply.
    pub ready: bool,
}

/// Target chat site(s) for a Web Chat Ask request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WebChatAskTarget {
    /// Ask the explicitly chosen site, or the currently active site when `None`.
    Site(Option<ChatSiteId>),
    /// Ask every configured chat site in parallel (`Ask Every Site`).
    All,
}

/// Structured Web Chat Ask invocation routed from menus, Vim shortcuts, and pickers to the live Web Chat controller.
#[derive(Clone, Debug, PartialEq)]
pub struct WebChatAskRequest {
    pub target: WebChatAskTarget,
    pub tab_id: Option<TabId>,
    pub tab_ids: Vec<TabId>,
    /// Built-in or custom prompt ID (e.g. `"explain"`, `"rewrite"`, `"summarize-page"`, `"ask"`).
    /// When `None` and `literal_prompt` is `None`, opens the prompt picker for the gathered subject.
    pub prompt_id: Option<String>,
    /// Literal pre-rendered prompt text (used by `Command::WebChatAsk { site_id, prompt }` or custom callers).
    pub literal_prompt: Option<String>,
    /// Subject kind (`selection`, `editable`, `page`, `link`, `image`, `video`, `region`, `tabs`).
    pub kind: Option<AskKind>,
    /// Language code override (defaults to the first entry in `webchat_recent_languages`).
    pub lang: Option<String>,
    /// Whether to submit immediately (`true`) or leave the draft in the composer for editing (`false`).
    pub send: bool,
    pub link_url: Option<String>,
    pub link_text: Option<String>,
    pub media_url: Option<String>,
    pub click_x: Option<f32>,
    pub click_y: Option<f32>,
    /// Optional keyboard image-picker mark chosen via `webchat.pick_image_chosen`.
    pub image_mark: Option<String>,
}

impl Default for WebChatAskRequest {
    fn default() -> Self {
        Self {
            target: WebChatAskTarget::Site(None),
            tab_id: None,
            tab_ids: Vec::new(),
            prompt_id: None,
            literal_prompt: None,
            kind: None,
            lang: None,
            send: true,
            link_url: None,
            link_text: None,
            media_url: None,
            click_x: None,
            click_y: None,
            image_mark: None,
        }
    }
}

/// Parses optional test-only built-in site URL overrides from `ZENDIA_WEBCHAT_SITE_OVERRIDES`.
///
/// Accepts either a JSON object (`{"chatgpt":"http://127.0.0.1:8890/chat-chatgpt.html"}`) or comma/semicolon-separated
/// `id=url` pairs (`chatgpt=http://127.0.0.1:8890/chat-chatgpt.html,claude=...`). Completely inert when unset.
pub fn parse_site_url_overrides(raw: &str) -> BTreeMap<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return BTreeMap::new();
    }
    if trimmed.starts_with('{')
        && let Ok(map) = serde_json::from_str::<BTreeMap<String, String>>(trimmed)
    {
        return map
            .into_iter()
            .filter(|(k, v)| !k.trim().is_empty() && !v.trim().is_empty())
            .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
            .collect();
    }
    let mut out = BTreeMap::new();
    for part in trimmed.split([',', ';']) {
        let Some((id, url)) = part.split_once('=') else {
            continue;
        };
        let id = id.trim().to_ascii_lowercase();
        let url = url.trim().to_string();
        if !id.is_empty() && !url.is_empty() {
            out.insert(id, url);
        }
    }
    out
}

/// Returns Zendia's built-in catalog of web chat sites matching the site strip order.
///
/// When `ZENDIA_WEBCHAT_SITE_OVERRIDES` is set (for local offline QA), overrides the URL of matching built-in sites.
pub fn builtin_chat_sites() -> Vec<ChatSite> {
    let overrides = std::env::var("ZENDIA_WEBCHAT_SITE_OVERRIDES")
        .ok()
        .map(|raw| parse_site_url_overrides(&raw))
        .unwrap_or_default();
    builtin_chat_sites_with_overrides(&overrides)
}

/// Builds the built-in web chat site catalog applying any test URL overrides.
pub fn builtin_chat_sites_with_overrides(overrides: &BTreeMap<String, String>) -> Vec<ChatSite> {
    let mut sites = vec![
        ChatSite {
            id: ChatSiteId::new("chatgpt"),
            name: "ChatGPT".to_string(),
            url: "https://chatgpt.com/".to_string(),
            icon: "chatgpt".to_string(),
            accent_hex: "#10a37f".to_string(),
            is_custom: false,
        },
        ChatSite {
            id: ChatSiteId::new("claude"),
            name: "Claude".to_string(),
            url: "https://claude.ai/".to_string(),
            icon: "claude".to_string(),
            accent_hex: "#d97757".to_string(),
            is_custom: false,
        },
        ChatSite {
            id: ChatSiteId::new("gemini"),
            name: "Gemini".to_string(),
            url: "https://gemini.google.com/".to_string(),
            icon: "gemini".to_string(),
            accent_hex: "#4b8bf5".to_string(),
            is_custom: false,
        },
        ChatSite {
            id: ChatSiteId::new("kimi"),
            name: "Kimi".to_string(),
            url: "https://kimi.moonshot.cn/".to_string(),
            icon: "kimi".to_string(),
            accent_hex: "#6b7280".to_string(),
            is_custom: false,
        },
        ChatSite {
            id: ChatSiteId::new("grok"),
            name: "Grok".to_string(),
            url: "https://grok.com/".to_string(),
            icon: "grok".to_string(),
            accent_hex: "#94a3b8".to_string(),
            is_custom: false,
        },
        ChatSite {
            id: ChatSiteId::new("deepseek"),
            name: "DeepSeek".to_string(),
            url: "https://chat.deepseek.com/".to_string(),
            icon: "deepseek".to_string(),
            accent_hex: "#4d6bfe".to_string(),
            is_custom: false,
        },
        ChatSite {
            id: ChatSiteId::new("perplexity"),
            name: "Perplexity".to_string(),
            url: "https://www.perplexity.ai/".to_string(),
            icon: "perplexity".to_string(),
            accent_hex: "#20b2aa".to_string(),
            is_custom: false,
        },
        ChatSite {
            id: ChatSiteId::new("copilot"),
            name: "Copilot".to_string(),
            url: "https://copilot.microsoft.com/".to_string(),
            icon: "copilot".to_string(),
            accent_hex: "#3b82f6".to_string(),
            is_custom: false,
        },
    ];
    for site in &mut sites {
        if let Some(url) = overrides.get(&site.id.0) {
            site.url = url.clone();
        }
    }
    sites
}

/// Normalizes a user-typed custom chat site URL, prepending `https://` when no scheme is present.
///
/// Returns `None` for empty inputs or malformed hostnames.
pub fn normalize_chat_site_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return None;
    }
    let with_scheme = if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    };
    let rest = with_scheme
        .strip_prefix("https://")
        .or_else(|| with_scheme.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty() || (!host.contains('.') && !host.starts_with("localhost")) {
        return None;
    }
    Some(with_scheme)
}

/// Normalizes a user-typed custom chat site URL, requiring `https://` (prepending it when no scheme is given).
///
/// Rejects `http://` and other non-HTTPS schemes (`WC-03`, matching `ZendiaWebChats.sys.mjs:124-134`), except that
/// loopback URLs (`http://127.0.0.1...` or `http://localhost...`) are accepted when `ZENDIA_WEBCHAT_SITE_OVERRIDES`
/// is set for local offline QA.
pub fn normalize_https_chat_site_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return None;
    }
    let allow_loopback_http = std::env::var("ZENDIA_WEBCHAT_SITE_OVERRIDES")
        .ok()
        .is_some_and(|v| !v.trim().is_empty());
    if allow_loopback_http && (trimmed.starts_with("http://127.0.0.1") || trimmed.starts_with("http://localhost")) {
        return Some(trimmed.to_string());
    }
    if trimmed.contains("://") && !trimmed.starts_with("https://") {
        return None;
    }
    let with_scheme = if trimmed.starts_with("https://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    };
    let rest = with_scheme.strip_prefix("https://")?;
    let host = rest.split(['/', '?', '#', ':']).next().unwrap_or("");
    if host.is_empty() || !host.contains('.') || host.starts_with('.') || host.ends_with('.') {
        return None;
    }
    Some(with_scheme)
}

/// Derives a readable display name and stable identifier slug for a custom chat site URL.
pub fn derive_custom_site_identity(url: &str, explicit_name: Option<&str>) -> (ChatSiteId, String) {
    let raw_host = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url)
        .split(['/', '?', '#', ':'])
        .next()
        .unwrap_or("custom")
        .to_ascii_lowercase();
    let slug_host = raw_host.strip_prefix("www.").unwrap_or(&raw_host);
    let trimmed_host = slug_host
        .strip_prefix("chat.")
        .or_else(|| slug_host.strip_prefix("app."))
        .unwrap_or(slug_host);

    let host_label = trimmed_host.split('.').next().unwrap_or("custom");
    let display_name = explicit_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| {
            let mut chars = host_label.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => "Custom".to_string(),
            }
        });

    let slug: String = slug_host
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    (ChatSiteId::new(format!("custom-{slug}")), display_name)
}

// --------------------------------------------------------------------------------------------------------------------
// Prompt catalog, templates, and language helpers (ported from `ZendiaWebChatPrompts.sys.mjs`)
// --------------------------------------------------------------------------------------------------------------------

/// What a Web Chat Ask prompt can be about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AskKind {
    Selection,
    Editable,
    Image,
    Video,
    Link,
    Page,
    Tabs,
    Region,
}

impl AskKind {
    pub const ALL: &'static [Self] = &[
        Self::Selection,
        Self::Editable,
        Self::Image,
        Self::Video,
        Self::Link,
        Self::Page,
        Self::Tabs,
        Self::Region,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Selection => "selection",
            Self::Editable => "editable",
            Self::Image => "image",
            Self::Video => "video",
            Self::Link => "link",
            Self::Page => "page",
            Self::Tabs => "tabs",
            Self::Region => "region",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "selection" => Some(Self::Selection),
            "editable" => Some(Self::Editable),
            "image" => Some(Self::Image),
            "video" => Some(Self::Video),
            "link" => Some(Self::Link),
            "page" => Some(Self::Page),
            "tabs" => Some(Self::Tabs),
            "region" => Some(Self::Region),
            _ => None,
        }
    }

    pub fn is_image_kind(self) -> bool {
        matches!(self, Self::Image | Self::Video | Self::Region)
    }
}

/// One Web Chat Ask prompt definition (built-in or user-customized).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebChatPrompt {
    pub id: String,
    pub label: String,
    pub key: Option<char>,
    pub on: Vec<AskKind>,
    pub prompt: String,
    pub send: bool,
    pub site: Option<String>,
    pub group: Option<String>,
    pub max_words: Option<usize>,
    pub translates: bool,
    pub custom: bool,
}

impl WebChatPrompt {
    /// Returns this prompt's menu/picker label with `{{lang}}` substituted.
    pub fn label_for(&self, lang_name: &str) -> String {
        replace_placeholders(&self.label, |name| if name == "lang" { lang_name } else { "" })
    }

    /// Returns whether the prompt's label includes `{{lang}}` and therefore changes with the active language.
    pub fn names_language(&self) -> bool {
        has_placeholder(&self.label, "lang")
    }
}

/// Rewrites a prompt template so the answer language is stated at both the opening instruction and the end.
pub fn in_language(template: &str) -> String {
    let (instruction, rest) = match template.find("\n\n") {
        Some(idx) => (&template[..idx], &template[idx..]),
        None => (template, ""),
    };
    let said = if let Some(prefix) = instruction.strip_suffix(':') {
        format!("{prefix}, in {{{{lang}}}}:")
    } else {
        format!("{instruction} Write the answer in {{{{lang}}}}.")
    };
    format!("{said}{rest}\n\nAnswer in {{{{lang}}}}.")
}

/// Returns the "Ask…" prompt that leaves gathered content in the chat box unsent for the user to finish.
pub fn ask_prompt(kind: AskKind) -> WebChatPrompt {
    let template = match kind {
        AskKind::Selection => "{{quote}}\n\nFrom: {{source}}\n\n",
        AskKind::Editable => "{{quote}}\n\n",
        AskKind::Image | AskKind::Video | AskKind::Region => "From: {{source}}\n\n",
        AskKind::Link | AskKind::Page => "# {{title}}\n{{url}}\n\n{{page}}\n\n",
        AskKind::Tabs => "{{tabs}}\n\n",
    };
    WebChatPrompt {
        id: "ask".to_string(),
        label: "Ask\u{2026}".to_string(),
        key: Some('a'),
        on: vec![kind],
        prompt: template.to_string(),
        send: false,
        site: None,
        group: None,
        max_words: None,
        translates: false,
        custom: false,
    }
}

const ANSWERING_IDS: &[&str] = &[
    "explain",
    "summarize",
    "define",
    "factcheck",
    "describe",
    "explain-image",
    "summarize-link",
    "summarize-page",
    "key-points",
    "summarize-tabs",
    "compare-tabs",
];

/// Returns all built-in Web Chat prompts matching `ZendiaWebChatPrompts.sys.mjs`.
pub fn builtin_prompts() -> Vec<WebChatPrompt> {
    let raw = vec![
        WebChatPrompt {
            id: "explain".into(),
            label: "Explain".into(),
            key: Some('e'),
            on: vec![AskKind::Selection, AskKind::Editable],
            prompt: "Explain this in plain words:\n\n{{quote}}\n\nFrom: {{source}}".into(),
            send: true,
            site: None,
            group: None,
            max_words: None,
            translates: false,
            custom: false,
        },
        WebChatPrompt {
            id: "summarize".into(),
            label: "Summarize".into(),
            key: Some('s'),
            on: vec![AskKind::Selection],
            prompt: "Summarize this in a few short bullet points:\n\n{{quote}}\n\nFrom: {{source}}".into(),
            send: true,
            site: None,
            group: None,
            max_words: None,
            translates: false,
            custom: false,
        },
        WebChatPrompt {
            id: "translate".into(),
            label: "Translate to {{lang}}".into(),
            key: Some('t'),
            on: vec![AskKind::Selection, AskKind::Editable],
            prompt: "Translate this into {{lang}}. Reply with the translation only.\n\n{{quote}}".into(),
            send: true,
            site: None,
            group: None,
            max_words: None,
            translates: true,
            custom: false,
        },
        WebChatPrompt {
            id: "define".into(),
            label: "Define".into(),
            key: Some('d'),
            on: vec![AskKind::Selection],
            prompt: "What does \"{{text}}\" mean here? Answer in two or three sentences.\n\nContext: {{context}}\n\nFrom: {{source}}".into(),
            send: true,
            site: None,
            group: None,
            max_words: Some(4),
            translates: false,
            custom: false,
        },
        WebChatPrompt {
            id: "factcheck".into(),
            label: "Fact-Check".into(),
            key: Some('f'),
            on: vec![AskKind::Selection],
            prompt: "Fact-check this. Say what holds up, what does not, and how sure you are, with sources.\n\n{{quote}}\n\nFrom: {{source}}".into(),
            send: true,
            site: None,
            group: None,
            max_words: None,
            translates: false,
            custom: false,
        },
        WebChatPrompt {
            id: "reply".into(),
            label: "Draft a Reply".into(),
            key: Some('y'),
            on: vec![AskKind::Selection],
            prompt: "Draft a reply to this message. Keep it short and plain, and reply with the draft only.\n\n{{quote}}".into(),
            send: true,
            site: None,
            group: None,
            max_words: None,
            translates: false,
            custom: false,
        },
        WebChatPrompt {
            id: "rewrite".into(),
            label: "Rewrite".into(),
            key: Some('r'),
            on: vec![AskKind::Editable],
            prompt: "Rewrite this so it reads better. Keep its meaning and its language. Reply with the new text only.\n\n{{quote}}".into(),
            send: true,
            site: None,
            group: None,
            max_words: None,
            translates: false,
            custom: false,
        },
        WebChatPrompt {
            id: "grammar".into(),
            label: "Fix Spelling and Grammar".into(),
            key: Some('g'),
            on: vec![AskKind::Editable],
            prompt: "Fix the spelling and grammar of this, and change nothing else. Reply with the corrected text only.\n\n{{quote}}".into(),
            send: true,
            site: None,
            group: None,
            max_words: None,
            translates: false,
            custom: false,
        },
        WebChatPrompt {
            id: "shorter".into(),
            label: "Make Shorter".into(),
            key: Some('h'),
            on: vec![AskKind::Editable],
            prompt: "Make this shorter without losing anything that matters. Keep its language. Reply with the new text only.\n\n{{quote}}".into(),
            send: true,
            site: None,
            group: None,
            max_words: None,
            translates: false,
            custom: false,
        },
        WebChatPrompt {
            id: "longer".into(),
            label: "Make Longer".into(),
            key: Some('l'),
            on: vec![AskKind::Editable],
            prompt: "Expand this with a little more detail. Keep its language and its voice. Reply with the new text only.\n\n{{quote}}".into(),
            send: true,
            site: None,
            group: None,
            max_words: None,
            translates: false,
            custom: false,
        },
        WebChatPrompt {
            id: "tone-formal".into(),
            label: "Formal".into(),
            key: Some('1'),
            on: vec![AskKind::Editable],
            prompt: "Rewrite this in a formal tone. Keep its meaning and its language. Reply with the new text only.\n\n{{quote}}".into(),
            send: true,
            site: None,
            group: Some("Change Tone".into()),
            max_words: None,
            translates: false,
            custom: false,
        },
        WebChatPrompt {
            id: "tone-friendly".into(),
            label: "Friendly".into(),
            key: Some('2'),
            on: vec![AskKind::Editable],
            prompt: "Rewrite this in a friendly tone. Keep its meaning and its language. Reply with the new text only.\n\n{{quote}}".into(),
            send: true,
            site: None,
            group: Some("Change Tone".into()),
            max_words: None,
            translates: false,
            custom: false,
        },
        WebChatPrompt {
            id: "tone-confident".into(),
            label: "Confident".into(),
            key: Some('3'),
            on: vec![AskKind::Editable],
            prompt: "Rewrite this in a confident tone. Keep its meaning and its language. Reply with the new text only.\n\n{{quote}}".into(),
            send: true,
            site: None,
            group: Some("Change Tone".into()),
            max_words: None,
            translates: false,
            custom: false,
        },
        WebChatPrompt {
            id: "tone-casual".into(),
            label: "Casual".into(),
            key: Some('4'),
            on: vec![AskKind::Editable],
            prompt: "Rewrite this in a casual tone. Keep its meaning and its language. Reply with the new text only.\n\n{{quote}}".into(),
            send: true,
            site: None,
            group: Some("Change Tone".into()),
            max_words: None,
            translates: false,
            custom: false,
        },
        WebChatPrompt {
            id: "describe".into(),
            label: "Describe".into(),
            key: Some('d'),
            on: vec![AskKind::Image, AskKind::Video, AskKind::Region],
            prompt: "Describe what this shows.\n\nFrom: {{source}}".into(),
            send: true,
            site: None,
            group: None,
            max_words: None,
            translates: false,
            custom: false,
        },
        WebChatPrompt {
            id: "ocr".into(),
            label: "Extract Text".into(),
            key: Some('x'),
            on: vec![AskKind::Image, AskKind::Video, AskKind::Region],
            prompt: "Write out all the text in this image, laid out as it is. Reply with the text only.".into(),
            send: true,
            site: None,
            group: None,
            max_words: None,
            translates: false,
            custom: false,
        },
        WebChatPrompt {
            id: "translate-image".into(),
            label: "Translate Text in Image to {{lang}}".into(),
            key: Some('t'),
            on: vec![AskKind::Image, AskKind::Video, AskKind::Region],
            prompt: "Translate the text in this image into {{lang}}.".into(),
            send: true,
            site: None,
            group: None,
            max_words: None,
            translates: true,
            custom: false,
        },
        WebChatPrompt {
            id: "explain-image".into(),
            label: "Explain".into(),
            key: Some('e'),
            on: vec![AskKind::Image, AskKind::Video, AskKind::Region],
            prompt: "Explain this: what it is, and what it means.\n\nFrom: {{source}}".into(),
            send: true,
            site: None,
            group: None,
            max_words: None,
            translates: false,
            custom: false,
        },
        WebChatPrompt {
            id: "summarize-link".into(),
            label: "Summarize Linked Page".into(),
            key: Some('s'),
            on: vec![AskKind::Link],
            prompt: "Summarize this page in a few short bullet points.\n\n# {{title}}\n{{url}}\n\n{{page}}".into(),
            send: true,
            site: None,
            group: None,
            max_words: None,
            translates: false,
            custom: false,
        },
        WebChatPrompt {
            id: "summarize-page".into(),
            label: "Summarize Page".into(),
            key: Some('s'),
            on: vec![AskKind::Page],
            prompt: "Summarize this page in a few short bullet points.\n\n# {{title}}\n{{url}}\n\n{{page}}".into(),
            send: true,
            site: None,
            group: None,
            max_words: None,
            translates: false,
            custom: false,
        },
        WebChatPrompt {
            id: "key-points".into(),
            label: "Key Points and Action Items".into(),
            key: Some('k'),
            on: vec![AskKind::Page],
            prompt: "List the key points of this page, then any action items or deadlines it mentions.\n\n# {{title}}\n{{url}}\n\n{{page}}".into(),
            send: true,
            site: None,
            group: None,
            max_words: None,
            translates: false,
            custom: false,
        },
        WebChatPrompt {
            id: "translate-page".into(),
            label: "Translate Page to {{lang}}".into(),
            key: Some('t'),
            on: vec![AskKind::Page],
            prompt: "Translate this page into {{lang}}, keeping its headings.\n\n# {{title}}\n\n{{page}}".into(),
            send: true,
            site: None,
            group: None,
            max_words: None,
            translates: true,
            custom: false,
        },
        WebChatPrompt {
            id: "summarize-tabs".into(),
            label: "Summarize Each".into(),
            key: Some('s'),
            on: vec![AskKind::Tabs],
            prompt: "Summarize each of these pages in two or three bullet points, under its title.\n\n{{tabs}}".into(),
            send: true,
            site: None,
            group: None,
            max_words: None,
            translates: false,
            custom: false,
        },
        WebChatPrompt {
            id: "compare-tabs".into(),
            label: "Compare".into(),
            key: Some('c'),
            on: vec![AskKind::Tabs],
            prompt: "Compare these pages: what they have in common, how they differ, and which comes out best for what. End with a short table.\n\n{{tabs}}".into(),
            send: true,
            site: None,
            group: None,
            max_words: None,
            translates: false,
            custom: false,
        },
    ];
    raw.into_iter()
        .map(|mut p| {
            if ANSWERING_IDS.contains(&p.id.as_str()) {
                p.label = format!("{} in {{{{lang}}}}", p.label);
                p.prompt = in_language(&p.prompt);
            }
            p
        })
        .collect()
}

/// One parsed user prompt entry or built-in override from `webchat_custom_prompts_json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomPromptEntry {
    pub id: String,
    pub hidden: bool,
    pub label: Option<String>,
    pub prompt: Option<String>,
    pub group: Option<String>,
    pub key: Option<char>,
    pub site: Option<String>,
    pub on: Option<Vec<AskKind>>,
    pub send: Option<bool>,
    pub max_words: Option<usize>,
    pub translates: Option<bool>,
}

fn is_valid_prompt_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    if bytes.is_empty() || bytes.len() > 32 || id == "ask" {
        return false;
    }
    let first = bytes[0];
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// Parses custom Web Chat prompt JSON, silently skipping malformed entries.
pub fn parse_custom_prompts(json: &str) -> Vec<CustomPromptEntry> {
    let Ok(serde_json::Value::Array(list)) = serde_json::from_str::<serde_json::Value>(json) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in list.into_iter().take(48) {
        let Some(obj) = item.as_object() else { continue };
        let Some(id) = obj.get("id").and_then(serde_json::Value::as_str) else {
            continue;
        };
        if !is_valid_prompt_id(id) || !seen.insert(id.to_string()) {
            continue;
        }
        let clean_str = |key: &str, max: usize| {
            obj.get(key)
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(max).collect::<String>())
        };
        let key = obj.get("key").and_then(serde_json::Value::as_str).and_then(|s| {
            let mut chars = s.chars();
            let ch = chars.next()?;
            if !ch.is_whitespace() && chars.next().is_none() {
                Some(ch)
            } else {
                None
            }
        });
        let site = obj
            .get("site")
            .and_then(serde_json::Value::as_str)
            .filter(|s| is_valid_prompt_id(s))
            .map(str::to_string);
        let on = obj.get("on").and_then(serde_json::Value::as_array).map(|arr| {
            let mut kinds = Vec::new();
            for val in arr {
                if let Some(s) = val.as_str()
                    && let Some(kind) = AskKind::parse(s)
                    && !kinds.contains(&kind)
                {
                    kinds.push(kind);
                }
            }
            kinds
        });
        out.push(CustomPromptEntry {
            id: id.to_string(),
            hidden: obj.get("hidden").and_then(serde_json::Value::as_bool).unwrap_or(false),
            label: clean_str("label", 60),
            prompt: clean_str("prompt", 4000),
            group: clean_str("group", 60),
            key,
            site,
            on: on.filter(|v| !v.is_empty()),
            send: obj.get("send").and_then(serde_json::Value::as_bool),
            max_words: obj
                .get("maxWords")
                .and_then(serde_json::Value::as_u64)
                .map(|n| n as usize),
            translates: obj.get("translates").and_then(serde_json::Value::as_bool),
        });
    }
    out
}

/// Merges built-in prompts with user overrides and additions.
pub fn merge_prompts(custom_entries: &[CustomPromptEntry]) -> Vec<WebChatPrompt> {
    let by_id: BTreeMap<&str, &CustomPromptEntry> = custom_entries.iter().map(|e| (e.id.as_str(), e)).collect();
    let mut out = Vec::new();
    let mut used = HashSet::new();
    for mut p in builtin_prompts() {
        if let Some(over) = by_id.get(p.id.as_str()) {
            used.insert(p.id.clone());
            if over.hidden {
                continue;
            }
            if let Some(ref label) = over.label {
                p.label = label.clone();
            }
            if let Some(ref prompt) = over.prompt {
                p.prompt = prompt.clone();
            }
            if let Some(ref group) = over.group {
                p.group = Some(group.clone());
            }
            if let Some(key) = over.key {
                p.key = Some(key);
            }
            if let Some(ref site) = over.site {
                p.site = Some(site.clone());
            }
            if let Some(ref on) = over.on {
                p.on = on.clone();
            }
            if let Some(send) = over.send {
                p.send = send;
            }
            if let Some(max_words) = over.max_words {
                p.max_words = Some(max_words);
            }
            if let Some(translates) = over.translates {
                p.translates = translates;
            }
        }
        out.push(p);
    }
    for entry in custom_entries {
        if used.contains(&entry.id) || entry.hidden {
            continue;
        }
        let (Some(label), Some(prompt), Some(on)) = (&entry.label, &entry.prompt, &entry.on) else {
            continue;
        };
        out.push(WebChatPrompt {
            id: entry.id.clone(),
            label: label.clone(),
            key: entry.key,
            on: on.clone(),
            prompt: prompt.clone(),
            send: entry.send.unwrap_or(true),
            site: entry.site.clone(),
            group: entry.group.clone(),
            max_words: entry.max_words,
            translates: entry.translates.unwrap_or(false),
            custom: true,
        });
    }
    out
}

/// Returns all prompts applicable to `kind` (filtered by `word_count` for `max_words`), with `"Ask…"` last.
pub fn prompts_for(kind: AskKind, word_count: Option<usize>, custom_json: &str) -> Vec<WebChatPrompt> {
    let custom = parse_custom_prompts(custom_json);
    let mut list: Vec<WebChatPrompt> = merge_prompts(&custom)
        .into_iter()
        .filter(|p| {
            p.on.contains(&kind)
                && match (p.max_words, word_count) {
                    (Some(max), Some(words)) => words <= max,
                    _ => true,
                }
        })
        .collect();
    list.push(ask_prompt(kind));
    list
}

/// Finds a specific prompt by `id` (accepting `"ask"` and built-in/custom IDs, plus aliases like `"fact-check"`).
pub fn find_prompt(id: &str, kind: AskKind, custom_json: &str) -> Option<WebChatPrompt> {
    let normalized = match id {
        "fact-check" => "factcheck",
        "fix" => "grammar",
        "page-summary" => "summarize-page",
        "page-points" => "key-points",
        "page-translate" => "translate-page",
        "link-summary" => "summarize-link",
        "image-describe" => "describe",
        "image-text" => "ocr",
        "image-explain" => "explain-image",
        "tabs-summary" => "summarize-tabs",
        "tabs-compare" => "compare-tabs",
        other => other,
    };
    if normalized == "ask" {
        return Some(ask_prompt(kind));
    }
    let custom = parse_custom_prompts(custom_json);
    merge_prompts(&custom).into_iter().find(|p| p.id == normalized)
}

/// Counts whitespace-delimited words in `text`.
pub fn word_count(text: &str) -> usize {
    text.split_whitespace().count()
}

/// Truncates `text` to at most `max` Unicode scalar values, appending Zendia's cut marker when trimmed.
pub fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let prefix: String = text.chars().take(max).collect();
    format!(
        "{}\n\n[\u{2026} cut here: the rest is longer than {max} characters]",
        prefix.trim_end()
    )
}

/// Wraps `text` in triple-quote fences so the chat model separates user material from instructions.
pub fn quote(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("\"\"\"\n{trimmed}\n\"\"\"")
    }
}

/// Strips matching outer quotes or triple-quote/code-fence wrappers a chat site might add around a rewrite reply.
pub fn unquote_reply(text: &str) -> String {
    let mut s = text.trim();
    loop {
        if let Some(inner) = s.strip_prefix("\"\"\"").and_then(|r| r.strip_suffix("\"\"\"")) {
            s = inner.trim();
            continue;
        }
        if let Some(inner) = s.strip_prefix("'''").and_then(|r| r.strip_suffix("'''")) {
            s = inner.trim();
            continue;
        }
        if s.starts_with("```")
            && s.ends_with("```")
            && s.len() >= 6
            && let Some(first_nl) = s.find('\n')
        {
            let body = &s[first_nl + 1..s.len() - 3];
            s = body.trim();
            continue;
        }
        if let Some(inner) = s.strip_prefix('"').and_then(|r| r.strip_suffix('"'))
            && !inner.contains('"')
        {
            s = inner.trim();
            continue;
        }
        if let Some(inner) = s.strip_prefix('\u{201c}').and_then(|r| r.strip_suffix('\u{201d}'))
            && !inner.contains('\u{201c}')
            && !inner.contains('\u{201d}')
        {
            s = inner.trim();
            continue;
        }
        break;
    }
    s.to_string()
}

fn has_placeholder(input: &str, wanted: &str) -> bool {
    let mut rest = input;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else { break };
        let name = after[..end].trim();
        if name == wanted {
            return true;
        }
        rest = &after[end + 2..];
    }
    false
}

fn replace_placeholders<'a>(input: &str, lookup: impl Fn(&str) -> &'a str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            out.push_str("{{");
            rest = after;
            break;
        };
        let name = after[..end].trim();
        if !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase()) {
            out.push_str(lookup(name));
        } else {
            out.push_str(&rest[start..start + 2 + end + 2]);
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out
}

/// Fills a `{{placeholder}}` prompt template, dropping lines whose placeholders all resolved to empty.
pub fn render_prompt_template(template: &str, values: &BTreeMap<&str, String>) -> String {
    let mut lines = Vec::new();
    for line in template.split('\n') {
        let mut used = 0usize;
        let mut filled = 0usize;
        let mut out = String::with_capacity(line.len());
        let mut rest = line;
        while let Some(start) = rest.find("{{") {
            out.push_str(&rest[..start]);
            let after = &rest[start + 2..];
            let Some(end) = after.find("}}") else {
                out.push_str("{{");
                rest = after;
                break;
            };
            let name = after[..end].trim();
            if !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase()) {
                used += 1;
                if let Some(val) = values.get(name)
                    && !val.is_empty()
                {
                    filled += 1;
                    out.push_str(val);
                }
            } else {
                out.push_str(&rest[start..start + 2 + end + 2]);
            }
            rest = &after[end + 2..];
        }
        out.push_str(rest);
        if used == 0 || filled > 0 {
            lines.push(out);
        }
    }
    let joined = lines.join("\n");
    let mut collapsed = String::with_capacity(joined.len());
    let mut newlines = 0usize;
    for ch in joined.chars() {
        if ch == '\n' {
            newlines += 1;
            if newlines <= 2 {
                collapsed.push(ch);
            }
        } else {
            newlines = 0;
            collapsed.push(ch);
        }
    }
    collapsed.trim_start_matches('\n').to_string()
}

/// One tab's extracted content for multi-tab Ask (`AskKind::Tabs`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AskTabContent {
    pub title: String,
    pub url: String,
    pub text: String,
}

/// Input subject material gathered from the page/tab(s) to render a Web Chat prompt.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AskTemplateInput {
    pub text: String,
    pub context: String,
    pub title: String,
    pub url: String,
    pub page: String,
    pub lang: String,
    pub tabs: Vec<AskTabContent>,
}

/// Builds the placeholder value map matching `ZendiaWebChatPrompts.templateValues`.
pub fn template_values(input: &AskTemplateInput, max_text: usize, max_page: usize) -> BTreeMap<&'static str, String> {
    let text = cut(input.text.trim(), max_text);
    let title = input.title.trim().to_string();
    let url = input.url.clone();
    let source = match (title.is_empty(), url.is_empty()) {
        (false, false) => format!("{title} \u{2014} {url}"),
        (false, true) => title.clone(),
        (true, false) => url.clone(),
        (true, true) => String::new(),
    };
    let per_tab = if input.tabs.is_empty() {
        0
    } else {
        (max_page / input.tabs.len()).max(1)
    };
    let tabs = input
        .tabs
        .iter()
        .enumerate()
        .map(|(idx, tab)| {
            let heading = if tab.title.trim().is_empty() {
                tab.url.as_str()
            } else {
                tab.title.trim()
            };
            let body = cut(tab.text.trim(), per_tab);
            let body = if body.is_empty() {
                "(not loaded)".to_string()
            } else {
                body
            };
            format!("## {}. {heading}\n{}\n\n{body}", idx + 1, tab.url)
        })
        .collect::<Vec<_>>()
        .join("\n\n");

    let mut map = BTreeMap::new();
    map.insert("quote", quote(&text));
    map.insert("text", text);
    map.insert("context", cut(input.context.trim(), 1500));
    map.insert("title", title);
    map.insert("url", url);
    map.insert("source", source);
    map.insert("page", cut(input.page.trim(), max_page));
    map.insert("lang", input.lang.clone());
    map.insert("tabs", tabs);
    map
}

/// Extracts the page topic key for `newChatPerPage`: URL without `#fragment`, or empty for internal pages.
pub fn topic_of(url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("about:")
        || trimmed.starts_with("chrome:")
        || trimmed.starts_with("javascript:")
        || trimmed.starts_with("view-source:")
        || trimmed.starts_with("zendia:")
    {
        return None;
    }
    Some(trimmed.split('#').next().unwrap_or(trimmed).to_string())
}

/// Returns whether two URLs refer to the same origin and path (ignoring query, fragment, and trailing slash).
pub fn is_same_address(a: &str, b: &str) -> bool {
    fn origin_and_path(raw: &str) -> Option<(String, String)> {
        let (scheme, rest) = raw.trim().split_once("://")?;
        let before_q = rest.split(['?', '#']).next().unwrap_or(rest);
        let (host, path) = match before_q.find('/') {
            Some(idx) => (&before_q[..idx], &before_q[idx..]),
            None => (before_q, "/"),
        };
        let norm_path = path.trim_end_matches('/');
        Some((
            format!("{}://{}", scheme.to_ascii_lowercase(), host.to_ascii_lowercase()),
            if norm_path.is_empty() {
                "/".to_string()
            } else {
                norm_path.to_string()
            },
        ))
    }
    match (origin_and_path(a), origin_and_path(b)) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

/// Common language codes offered in the Ask language picker (`ZendiaWebChatPrompts.COMMON_LANGUAGES`).
pub const COMMON_LANGUAGES: &[&str] = &[
    "en", "id", "es", "fr", "de", "pt", "it", "nl", "ru", "ja", "ko", "zh-Hans", "ar", "hi", "tr", "vi", "th", "ms",
];

const MAX_RECENT_LANGUAGES: usize = 5;

/// Moves `code` to the front of `recent` (deduplicated, capped at 5).
pub fn with_recent_language(recent: &[String], code: &str) -> Vec<String> {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return recent.to_vec();
    }
    let mut out = Vec::with_capacity(MAX_RECENT_LANGUAGES);
    out.push(trimmed.to_string());
    for existing in recent {
        if existing != trimmed && out.len() < MAX_RECENT_LANGUAGES {
            out.push(existing.clone());
        }
    }
    out
}

/// Parses a comma-separated list of BCP-47 language tags.
pub fn parse_recent_languages(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|code| {
            !code.is_empty() && code.len() <= 24 && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        .map(str::to_string)
        .take(MAX_RECENT_LANGUAGES)
        .collect()
}

/// Builds the ordered, deduplicated list of language codes to show (recent first, then browser default, then common).
pub fn language_choices(recent: &[String], own: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for code in recent
        .iter()
        .map(String::as_str)
        .chain(std::iter::once(own))
        .chain(COMMON_LANGUAGES.iter().copied())
    {
        if !code.is_empty() && seen.insert(code.to_string()) {
            out.push(code.to_string());
        }
    }
    out
}

/// English display name for a language tag.
pub fn language_name(code: &str) -> String {
    match code.trim() {
        "en" => "English",
        "id" => "Indonesian",
        "es" => "Spanish",
        "fr" => "French",
        "de" => "German",
        "pt" => "Portuguese",
        "it" => "Italian",
        "nl" => "Dutch",
        "ru" => "Russian",
        "ja" => "Japanese",
        "ko" => "Korean",
        "zh-Hans" | "zh-CN" | "zh" => "Chinese (Simplified)",
        "zh-Hant" | "zh-TW" => "Chinese (Traditional)",
        "ar" => "Arabic",
        "hi" => "Hindi",
        "tr" => "Turkish",
        "vi" => "Vietnamese",
        "th" => "Thai",
        "ms" => "Malay",
        "pl" => "Polish",
        "uk" => "Ukrainian",
        "sv" => "Swedish",
        "da" => "Danish",
        "no" | "nb" => "Norwegian",
        "fi" => "Finnish",
        "el" => "Greek",
        "he" => "Hebrew",
        "fa" => "Persian",
        "bn" => "Bengali",
        other => return other.to_string(),
    }
    .to_string()
}

/// Native name for a language tag when distinct from its English display name.
pub fn native_language_name(code: &str) -> Option<&'static str> {
    match code.trim() {
        "id" => Some("Bahasa Indonesia"),
        "es" => Some("Español"),
        "fr" => Some("Français"),
        "de" => Some("Deutsch"),
        "pt" => Some("Português"),
        "it" => Some("Italiano"),
        "nl" => Some("Nederlands"),
        "ru" => Some("Русский"),
        "ja" => Some("日本語"),
        "ko" => Some("한국어"),
        "zh-Hans" | "zh-CN" | "zh" => Some("简体中文"),
        "zh-Hant" | "zh-TW" => Some("繁體中文"),
        "ar" => Some("العربية"),
        "hi" => Some("हिन्दी"),
        "tr" => Some("Türkçe"),
        "vi" => Some("Tiếng Việt"),
        "th" => Some("ไทย"),
        "ms" => Some("Bahasa Melayu"),
        "pl" => Some("Polski"),
        "uk" => Some("Українська"),
        "sv" => Some("Svenska"),
        "da" => Some("Dansk"),
        "no" | "nb" => Some("Norsk"),
        "fi" => Some("Suomi"),
        "el" => Some("Ελληνικά"),
        "he" => Some("עברית"),
        "fa" => Some("فارسی"),
        "bn" => Some("বাংলা"),
        _ => None,
    }
}

/// Resolves a language tag from either a tag (`"ja"`) or display name (`"Japanese"`).
pub fn language_code_from_label_or_code(raw: &str) -> String {
    let trimmed = raw.trim();
    for &code in COMMON_LANGUAGES {
        if code.eq_ignore_ascii_case(trimmed) || language_name(code).eq_ignore_ascii_case(trimmed) {
            return code.to_string();
        }
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "chinese" | "simplified chinese" => "zh-Hans".to_string(),
        "traditional chinese" => "zh-Hant".to_string(),
        _ => trimmed.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_catalog_lists_all_eight_default_sites() {
        let sites = builtin_chat_sites_with_overrides(&BTreeMap::new());
        assert_eq!(sites.len(), 8);
        assert_eq!(sites[0].id.0, "chatgpt");
        assert_eq!(sites[1].id.0, "claude");
        assert_eq!(sites[7].id.0, "copilot");
    }

    #[test]
    fn site_overrides_parse_json_and_pairs_and_rewrite_builtin_urls() {
        let from_json = parse_site_url_overrides(r#"{"chatgpt":"http://127.0.0.1:8890/chat-chatgpt.html"}"#);
        assert_eq!(
            from_json.get("chatgpt").map(String::as_str),
            Some("http://127.0.0.1:8890/chat-chatgpt.html")
        );
        let from_pairs =
            parse_site_url_overrides("claude=http://127.0.0.1:8890/c.html, gemini=http://127.0.0.1:8890/g.html");
        let sites = builtin_chat_sites_with_overrides(&from_pairs);
        assert_eq!(sites[1].url, "http://127.0.0.1:8890/c.html");
        assert_eq!(sites[2].url, "http://127.0.0.1:8890/g.html");
        assert_eq!(sites[0].url, "https://chatgpt.com/");
    }

    #[test]
    fn normalize_url_adds_https_and_rejects_blank_or_invalid() {
        assert_eq!(
            normalize_chat_site_url("poe.com/chat").as_deref(),
            Some("https://poe.com/chat")
        );
        assert_eq!(
            normalize_chat_site_url("http://localhost:8080").as_deref(),
            Some("http://localhost:8080")
        );
        assert_eq!(normalize_chat_site_url("   "), None);
        assert_eq!(normalize_chat_site_url("not a url"), None);
        assert_eq!(normalize_chat_site_url("singleword"), None);
    }

    #[test]
    fn derives_readable_name_and_slug_for_custom_sites() {
        let (id, name) = derive_custom_site_identity("https://www.poe.com/chat", None);
        assert_eq!(id.0, "custom-poe-com");
        assert_eq!(name, "Poe");

        let (mistral_id, mistral_name) = derive_custom_site_identity("https://chat.mistral.ai", None);
        assert_eq!(mistral_id.0, "custom-chat-mistral-ai");
        assert_eq!(mistral_name, "Mistral");

        let (app_id, app_name) = derive_custom_site_identity("https://app.openrouter.ai/chat", None);
        assert_eq!(app_id.0, "custom-app-openrouter-ai");
        assert_eq!(app_name, "Openrouter");

        let (_, explicit) = derive_custom_site_identity("https://chat.local.dev", Some("Local LLM"));
        assert_eq!(explicit, "Local LLM");
    }

    #[test]
    fn normalize_https_rejects_plain_http() {
        assert_eq!(
            normalize_https_chat_site_url("chat.mistral.ai").as_deref(),
            Some("https://chat.mistral.ai")
        );
        assert_eq!(
            normalize_https_chat_site_url("https://chat.mistral.ai/chat").as_deref(),
            Some("https://chat.mistral.ai/chat")
        );
        assert_eq!(normalize_https_chat_site_url("http://chat.mistral.ai"), None);
        assert_eq!(normalize_https_chat_site_url("ftp://example.com"), None);
        assert_eq!(normalize_https_chat_site_url("not a url"), None);
    }

    #[test]
    fn prompts_for_filters_define_by_word_count_and_appends_ask_last() {
        let short = prompts_for(AskKind::Selection, Some(2), "");
        assert!(short.iter().any(|p| p.id == "define"));
        assert_eq!(short.last().map(|p| p.id.as_str()), Some("ask"));
        assert!(!short.last().unwrap().send);

        let long = prompts_for(AskKind::Selection, Some(8), "");
        assert!(!long.iter().any(|p| p.id == "define"));
    }

    #[test]
    fn render_prompt_template_drops_empty_placeholder_lines_and_collapses_blanks() {
        let prompt = find_prompt("explain", AskKind::Selection, "").unwrap();
        let vals = template_values(
            &AskTemplateInput {
                text: "Hello world".into(),
                title: "Docs".into(),
                url: "https://example.com/docs".into(),
                lang: "Japanese".into(),
                ..Default::default()
            },
            DEFAULT_TEXT_LIMIT,
            DEFAULT_PAGE_LIMIT,
        );
        let rendered = render_prompt_template(&prompt.prompt, &vals);
        assert!(rendered.starts_with("Explain this in plain words, in Japanese:"));
        assert!(rendered.contains("\"\"\"\nHello world\n\"\"\""));
        assert!(rendered.contains("From: Docs \u{2014} https://example.com/docs"));
        assert!(rendered.ends_with("Answer in Japanese."));

        // Missing source omits the `From: {{source}}` line cleanly.
        let no_src_vals = template_values(
            &AskTemplateInput {
                text: "Hi".into(),
                lang: "English".into(),
                ..Default::default()
            },
            DEFAULT_TEXT_LIMIT,
            DEFAULT_PAGE_LIMIT,
        );
        let rendered_no_src = render_prompt_template(&prompt.prompt, &no_src_vals);
        assert!(!rendered_no_src.contains("From:"));
    }

    #[test]
    fn unquote_reply_strips_triple_quotes_code_fences_and_smart_quotes() {
        assert_eq!(unquote_reply("\"\"\"\nCleaned text\n\"\"\""), "Cleaned text");
        assert_eq!(unquote_reply("```markdown\nRewritten line\n```"), "Rewritten line");
        assert_eq!(unquote_reply("\u{201c}Short phrase\u{201d}"), "Short phrase");
        assert_eq!(unquote_reply("\"hello\" and \"world\""), "\"hello\" and \"world\"");
    }

    #[test]
    fn topic_of_and_same_address_handle_fragments_and_internal_pages() {
        assert_eq!(
            topic_of("https://example.com/article?a=1#section2").as_deref(),
            Some("https://example.com/article?a=1")
        );
        assert_eq!(topic_of("about:blank"), None);
        assert!(is_same_address("https://chatgpt.com/?model=o4", "https://chatgpt.com/"));
        assert!(!is_same_address("https://chatgpt.com/c/123", "https://chatgpt.com/"));
    }

    #[test]
    fn custom_prompts_override_hide_and_add_entries() {
        let json = r#"[
            {"id":"define","hidden":true},
            {"id":"factcheck","site":"perplexity"},
            {"id":"eli5","label":"ELI5","key":"5","on":["selection"],"prompt":"Explain like I am five:\n\n{{quote}}"}
        ]"#;
        let list = prompts_for(AskKind::Selection, Some(2), json);
        assert!(!list.iter().any(|p| p.id == "define"));
        assert_eq!(
            list.iter()
                .find(|p| p.id == "factcheck")
                .and_then(|p| p.site.as_deref()),
            Some("perplexity")
        );
        assert!(list.iter().any(|p| p.id == "eli5" && p.custom));
    }

    #[test]
    fn recent_languages_deduplicates_and_orders_choices() {
        let recent = with_recent_language(&["en".into(), "fr".into()], "ja");
        assert_eq!(recent, vec!["ja", "en", "fr"]);
        let choices = language_choices(&recent, "en");
        assert_eq!(choices[0], "ja");
        assert_eq!(choices[1], "en");
        assert_eq!(choices[2], "fr");
        assert_eq!(language_name("ja"), "Japanese");
        assert_eq!(native_language_name("ja"), Some("日本語"));
    }

    #[test]
    fn dropped_image_filename_matches_old_zendia_rules() {
        assert_eq!(
            dropped_image_filename(
                Some("https://cdn.example.com/photos/my%20cat%20(1).png?w=640"),
                None,
                None,
                "image/png"
            ),
            "my_cat_1_.png"
        );
        assert_eq!(
            dropped_image_filename(Some("https://cdn.example.com/"), None, None, "image/jpeg"),
            "image"
        );
        assert_eq!(
            dropped_image_filename(
                Some("data:image/webp;base64,UklGRh4AAABXRUJQVlA4"),
                None,
                None,
                "image/webp"
            ),
            "image.webp"
        );
        assert_eq!(
            dropped_image_filename(None, Some(Path::new("/tmp/diagram.jpg")), None, "image/jpeg"),
            "diagram.jpg"
        );
        assert_eq!(
            dropped_image_filename(None, None, Some("Architecture Sketch"), "image/png"),
            "Architecture_Sketch.png"
        );
        assert_eq!(dropped_image_filename(None, None, None, "image/gif"), "image.gif");
    }

    #[test]
    fn decode_image_data_url_enforces_image_mime_and_max_bytes() {
        let tiny_png_b64 =
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
        let url = format!("data:image/png;base64,{tiny_png_b64}");
        let (bytes, mime) = decode_image_data_url(&url, MAX_DROPPED_IMAGE_BYTES).expect("valid png data url");
        assert_eq!(mime, "image/png");
        assert_eq!(sniff_image_mime(&bytes), Some("image/png"));

        // Non-image MIME is rejected.
        assert!(decode_image_data_url("data:text/plain;base64,aGVsbG8=", MAX_DROPPED_IMAGE_BYTES).is_none());
        // Oversized data URL is rejected.
        assert!(decode_image_data_url(&url, 10).is_none());
    }

    #[test]
    fn drop_hints_and_toasts_match_old_zendia_copy() {
        assert_eq!(drop_hint_files("ChatGPT"), "Drop to attach to ChatGPT");
        assert_eq!(drop_hint_image("Claude"), "Drop to attach the image to Claude");
        assert_eq!(
            toast_file_failed("Gemini"),
            "Gemini did not take the file. It may not take this kind of file, or wants you signed in."
        );
        assert_eq!(
            toast_no_attach("ChatGPT"),
            "ChatGPT did not take the image. Sign in to it, or drop the image in yourself."
        );
    }

    #[test]
    fn filter_dropped_files_caps_at_ten_and_skips_oversized_or_missing() {
        let dir = std::env::temp_dir().join(format!("zendia-wcdrop-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut paths = Vec::new();
        for i in 0..12 {
            let p = dir.join(format!("f{i}.txt"));
            std::fs::write(&p, format!("file {i}")).unwrap();
            paths.push(p);
        }
        let accepted = filter_dropped_files(&paths);
        assert_eq!(accepted.len(), MAX_DROPPED_FILES);
        assert_eq!(accepted[0], paths[0]);
        assert_eq!(accepted[9], paths[9]);

        // Sparse file > 50 MiB is filtered out without taking disk space.
        let big = dir.join("huge.bin");
        let f = std::fs::File::create(&big).unwrap();
        f.set_len(MAX_DROPPED_BYTES + 1).unwrap();
        drop(f);
        assert!(filter_dropped_files(&[big, dir.clone(), dir.join("missing.txt")]).is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn multi_account_container_isolation_and_commands() {
        use crate::BrowserCore as _;
        use crate::commands::Command;
        use crate::events::Event;
        use crate::stub::StubBackend;

        assert_eq!(webchat_container_name("default", true), None);
        assert_eq!(
            webchat_container_name("default", false).as_deref(),
            Some("webchat-default")
        );
        assert_eq!(
            webchat_container_name("account-2", false).as_deref(),
            Some("webchat-account-2")
        );

        let core = StubBackend::new();
        let rx = core.subscribe();
        assert_eq!(core.model().webchat_accounts.len(), 1);
        assert_eq!(core.model().webchat_active_container(), None);

        // Adding a new account switches to it and disables `same_as_browser`.
        core.invoke(Command::WebChatAccountAdd { name: None }).unwrap();
        let model = core.model();
        assert_eq!(model.webchat_accounts.len(), 2);
        assert_eq!(model.webchat_active_account_id, "account-2");
        assert!(!model.webchat_same_as_browser);
        assert_eq!(model.webchat_active_container().as_deref(), Some("webchat-account-2"));

        // Toggling `same_as_browser` back on shares regular browsing sessions.
        core.invoke(Command::WebChatAccountSetSameAsBrowser { enabled: true })
            .unwrap();
        assert_eq!(core.model().webchat_active_container(), None);

        // Selecting Account 1 isolates it in `webchat-default`.
        core.invoke(Command::WebChatAccountSelect {
            account_id: "default".to_string(),
        })
        .unwrap();
        assert_eq!(
            core.model().webchat_active_container().as_deref(),
            Some("webchat-default")
        );

        // Removing Account 2 emits ViewRequest::WebChatAccountRemoved and keeps Account 1.
        core.invoke(Command::WebChatAccountRemove {
            account_id: "account-2".to_string(),
        })
        .unwrap();
        assert_eq!(core.model().webchat_accounts.len(), 1);
        let saw_removed = std::iter::from_fn(|| rx.try_recv().ok()).any(|e| {
            matches!(
                e,
                Event::ViewRequested {
                    request: crate::events::ViewRequest::WebChatAccountRemoved { container },
                    ..
                } if container == "webchat-account-2"
            )
        });
        assert!(saw_removed);

        // Cannot remove the last remaining account.
        assert!(
            core.invoke(Command::WebChatAccountRemove {
                account_id: "default".to_string(),
            })
            .is_err()
        );
    }
}
