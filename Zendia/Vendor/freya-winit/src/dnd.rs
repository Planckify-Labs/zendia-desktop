// SPDX-License-Identifier: MIT
//
// Shared drag-and-drop payload types and MIME parsing helpers for X11 (XDND) and
// Wayland (wl_data_device) backends in freya-winit.

use std::{ffi::OsString, path::PathBuf};

#[cfg(unix)]
use std::os::unix::ffi::OsStringExt;

/// Ordered MIME preference list for incoming external drops.
///
/// `application/x-moz-file-promise-url` is checked first so image drags from browsers carry their
/// image URL rather than a surrounding hyperlink; `text/x-moz-url` comes ahead of `text/uri-list`
/// so link drags preserve page titles alongside URLs; URI/file lists come ahead of raw image bytes
/// and plain text so file managers deliver real file paths, while raw image bytes from image
/// editors/screenshot tools come ahead of plain text.
pub const INCOMING_DND_MIMES: [&str; 13] = [
    "application/x-moz-file-promise-url",
    "text/x-moz-url",
    "text/uri-list",
    "x-special/gnome-copied-files",
    "application/vnd.portal.files",
    "image/png",
    "image/jpeg",
    "image/webp",
    "image/gif",
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "STRING",
];

/// A single link decoded from an incoming external drag (`text/x-moz-url` or `text/uri-list`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalDndLink {
    pub url: String,
    pub title: Option<String>,
}

/// Summary of MIME families advertised by a drag source before drop bytes are transferred.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ExternalDndOfferKind {
    pub has_files_or_uris: bool,
    pub has_moz_url: bool,
    /// True when the source offers `application/x-moz-file-promise-url` (a browser image drag).
    pub has_image_promise: bool,
    pub has_image: bool,
    pub has_text: bool,
}

impl ExternalDndOfferKind {
    pub fn any(self) -> bool {
        self.has_files_or_uris || self.has_moz_url || self.has_image_promise || self.has_image || self.has_text
    }
}

/// Decoded payload of an incoming external drag-and-drop event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExternalDndPayload {
    /// Local filesystem paths decoded from `file://` URIs.
    Files(Vec<PathBuf>),
    /// Web/navigable links (`http://`, `https://`, `ftp://`, `ftps://`, `magnet:?`).
    Links(Vec<ExternalDndLink>),
    /// An image dragged from another browser (`application/x-moz-file-promise-url`) or external
    /// application (`image/png`, `image/jpeg`, `image/webp`, `image/gif`).
    Image {
        url: Option<String>,
        mime: Option<String>,
        bytes: Option<Vec<u8>>,
    },
    /// Plain text dragged from another application.
    Text(String),
    /// Drag is hovering and the advertised MIME families are known, but the source has not
    /// yet supplied the raw bytes (typical during Wayland hover before drop).
    Pending(ExternalDndOfferKind),
}

/// Phase of an incoming external drag-and-drop gesture over a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalDndPhase {
    Enter,
    Move,
    Leave,
    Drop,
}

/// Incoming external drag-and-drop event delivered to plugins and application handlers.
#[derive(Debug, Clone, PartialEq)]
pub struct ExternalDndEvent {
    pub window_id: winit::window::WindowId,
    pub phase: ExternalDndPhase,
    /// Pointer X coordinate in logical pixels relative to the window's content area.
    pub logical_x: f64,
    /// Pointer Y coordinate in logical pixels relative to the window's content area.
    pub logical_y: f64,
    pub payload: ExternalDndPayload,
}

/// Allowed OS drag actions for outgoing drags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutgoingDragActions {
    Copy,
    CopyMove,
    CopyLink,
    CopyMoveLink,
}

/// Wire payload offered by Zendia when dragging an item out of the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutgoingDragPayload {
    /// Ordered `(mime_type, raw_bytes)` pairs to offer to external drop targets.
    pub mime_data: Vec<(String, Vec<u8>)>,
    /// Drag actions advertised to the OS / drop target.
    pub actions: OutgoingDragActions,
}

/// Live status updates from an active outgoing OS drag session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutgoingDragStatus {
    /// An external window under the pointer accepted the drag offer.
    TargetAccepted { window_id: winit::window::WindowId },
    /// The external window under the pointer rejected the drag offer (or none is under pointer).
    TargetRejected { window_id: winit::window::WindowId },
    /// The pointer moved back inside the originating window.
    InsideSourceWindow { window_id: winit::window::WindowId },
    /// The OS drag session ended (`dropped == true` means an external target accepted the drop).
    Finished {
        window_id: winit::window::WindowId,
        dropped: bool,
    },
}

/// Returns the MIME essence without trailing parameters (e.g. `"text/uri-list;charset=utf-8"` -> `"text/uri-list"`).
fn mime_essence(mime: &str) -> &str {
    mime.split(';').next().unwrap_or(mime).trim()
}

/// Picks the highest-priority supported MIME type from an offered list.
pub fn select_incoming_mime(offered: &[String]) -> Option<String> {
    for target in INCOMING_DND_MIMES {
        if let Some(exact) = offered.iter().find(|m| m.eq_ignore_ascii_case(target)) {
            return Some(exact.clone());
        }
        // Match parameterized variants such as `text/uri-list;charset=utf-8` or `text/plain; charset=utf-8`.
        if !target.contains(';')
            && let Some(param_match) = offered.iter().find(|m| mime_essence(m).eq_ignore_ascii_case(target))
        {
            return Some(param_match.clone());
        }
    }
    None
}

/// Classifies the families of MIME types advertised by an incoming drag source.
pub fn classify_offer_kind(offered: &[String]) -> ExternalDndOfferKind {
    let mut kind = ExternalDndOfferKind::default();
    for mime in offered {
        let lower = mime.to_ascii_lowercase();
        let essence = mime_essence(&lower);
        if essence == "application/x-moz-file-promise-url" {
            kind.has_image_promise = true;
            kind.has_image = true;
            continue;
        }
        if essence.starts_with("image/") {
            kind.has_image = true;
            continue;
        }
        match essence {
            "text/uri-list"
            | "x-special/gnome-copied-files"
            | "application/vnd.portal.files"
            | "application/x-moz-file" => kind.has_files_or_uris = true,
            "text/x-moz-url" => kind.has_moz_url = true,
            "utf8_string" | "text/plain" | "string" => {
                kind.has_text = true;
            }
            _ => {}
        }
    }
    kind
}

/// Parses incoming drag bytes according to `mime` into a typed [`ExternalDndPayload`].
pub fn parse_incoming_payload(mime: &str, raw: &[u8]) -> Option<ExternalDndPayload> {
    let lower = mime.to_ascii_lowercase();
    let essence = mime_essence(&lower);
    match essence {
        "application/x-moz-file-promise-url" => parse_file_promise_url_bytes(raw),
        "text/x-moz-url" => {
            let (files, links) = parse_moz_url_bytes(raw);
            if !links.is_empty() {
                Some(ExternalDndPayload::Links(links))
            } else if !files.is_empty() {
                Some(ExternalDndPayload::Files(files))
            } else {
                None
            }
        }
        "text/uri-list" | "x-special/gnome-copied-files" | "application/vnd.portal.files" => {
            let (files, links) = parse_uri_list_items(raw);
            if !files.is_empty() && links.is_empty() {
                Some(ExternalDndPayload::Files(files))
            } else if !links.is_empty() {
                Some(ExternalDndPayload::Links(links))
            } else {
                None
            }
        }
        "image/png" | "image/jpeg" | "image/webp" | "image/gif" => {
            if raw.is_empty() {
                None
            } else {
                Some(ExternalDndPayload::Image {
                    url: None,
                    mime: Some(essence.to_string()),
                    bytes: Some(raw.to_vec()),
                })
            }
        }
        "utf8_string" | "text/plain" | "string" => {
            let text = normalize_to_lf(decode_text_bytes(raw));
            let trimmed = text.trim_matches('\0');
            if trimmed.trim().is_empty() {
                None
            } else {
                Some(ExternalDndPayload::Text(trimmed.to_string()))
            }
        }
        _ => None,
    }
}

fn parse_file_promise_url_bytes(raw: &[u8]) -> Option<ExternalDndPayload> {
    let decoded = decode_moz_url_string(raw);
    let normalized = normalize_to_lf(decoded);
    let first = normalized
        .trim_matches('\0')
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    if let Some(path) = parse_file_uri_or_abs_path(first.as_bytes()) {
        return Some(ExternalDndPayload::Files(vec![path]));
    }
    if is_allowed_image_promise_uri(first.as_bytes()) {
        return Some(ExternalDndPayload::Image {
            url: Some(first.to_string()),
            mime: None,
            bytes: None,
        });
    }
    None
}

fn is_allowed_image_promise_uri(trimmed: &[u8]) -> bool {
    [&b"https://"[..], b"http://", b"data:image/"]
        .iter()
        .any(|scheme| trimmed.len() > scheme.len() && trimmed[..scheme.len()].eq_ignore_ascii_case(scheme))
}

/// Converts a concrete [`ExternalDndPayload`] into legacy `PlatformEvent::File` paths so existing
/// `.on_file_drop` consumers (Downloads library, Agent composer) continue receiving files and
/// dragged web links without change.
pub fn file_paths_for_platform_event(payload: &ExternalDndPayload) -> Option<Vec<PathBuf>> {
    match payload {
        ExternalDndPayload::Files(paths) if !paths.is_empty() => Some(paths.clone()),
        ExternalDndPayload::Links(links) if !links.is_empty() => {
            Some(links.iter().map(|l| PathBuf::from(&l.url)).collect())
        }
        _ => None,
    }
}

/// Parses `text/uri-list` and `x-special/gnome-copied-files` payloads into local file paths and
/// navigable web links. Disallowed schemes (e.g. `javascript:`, `data:`) are dropped.
pub fn parse_uri_list_items(raw: &[u8]) -> (Vec<PathBuf>, Vec<ExternalDndLink>) {
    let mut files = Vec::new();
    let mut links = Vec::new();
    for line in raw.split(|&b| b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let trimmed = trim_ascii(line);
        if trimmed.is_empty() || trimmed.starts_with(b"#") || trimmed == b"copy" || trimmed == b"cut" {
            continue;
        }
        if let Some(path) = parse_file_uri_or_abs_path(trimmed) {
            files.push(path);
        } else if is_allowed_web_uri(trimmed)
            && let Ok(url) = std::str::from_utf8(trimmed)
        {
            links.push(ExternalDndLink {
                url: url.to_string(),
                title: None,
            });
        }
    }
    (files, links)
}

/// Parses `text/x-moz-url` payloads (`url\ntitle` pairs) encoded in either UTF-16LE, UTF-16BE,
/// or UTF-8.
pub fn parse_moz_url_bytes(raw: &[u8]) -> (Vec<PathBuf>, Vec<ExternalDndLink>) {
    let decoded = decode_moz_url_string(raw);
    let normalized = normalize_to_lf(decoded);
    let cleaned = normalized.trim_matches('\0');
    let lines: Vec<&str> = cleaned.lines().collect();

    let mut files = Vec::new();
    let mut links = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let url_line = lines[i].trim();
        let title_line = lines.get(i + 1).map(|s| s.trim()).filter(|s| !s.is_empty());
        i += 2;

        if url_line.is_empty() {
            continue;
        }
        if let Some(path) = parse_file_uri_or_abs_path(url_line.as_bytes()) {
            files.push(path);
        } else if is_allowed_web_uri(url_line.as_bytes()) {
            links.push(ExternalDndLink {
                url: url_line.to_string(),
                title: title_line.map(str::to_string),
            });
        }
    }
    (files, links)
}

/// Compatibility helper preserving the flat `Vec<PathBuf>` return shape used by earlier Wayland
/// file-drop tests.
pub fn parse_uri_list_bytes(raw: &[u8]) -> Vec<PathBuf> {
    let (mut files, links) = parse_uri_list_items(raw);
    files.extend(links.into_iter().map(|l| PathBuf::from(l.url)));
    files
}

fn decode_moz_url_string(raw: &[u8]) -> String {
    if raw.len() >= 2 && raw[0] == 0xFF && raw[1] == 0xFE {
        let units: Vec<u16> = raw[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if raw.len() >= 2 && raw[0] == 0xFE && raw[1] == 0xFF {
        let units: Vec<u16> = raw[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    // Firefox / GTK frequently send UTF-16LE without BOM for `text/x-moz-url`:
    // ASCII URLs have NUL bytes in odd positions (`h\0t\0t\0p\0`).
    if raw.len() >= 4 && raw.len().is_multiple_of(2) && raw.iter().skip(1).step_by(2).any(|&b| b == 0) {
        let units: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return String::from_utf16_lossy(&units);
    }
    decode_text_bytes(raw)
}

fn decode_text_bytes(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw).into_owned()
}

fn is_allowed_web_uri(trimmed: &[u8]) -> bool {
    [&b"https://"[..], b"http://", b"ftp://", b"ftps://", b"magnet:?"]
        .iter()
        .any(|scheme| trimmed.len() > scheme.len() && trimmed[..scheme.len()].eq_ignore_ascii_case(scheme))
}

fn parse_file_uri_or_abs_path(trimmed: &[u8]) -> Option<PathBuf> {
    let is_windows_drive =
        |b: &[u8]| b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'/' || b[2] == b'\\');

    let rest = if let Some(r) = trimmed.strip_prefix(b"file://localhost/") {
        if is_windows_drive(r) {
            r.to_vec()
        } else {
            let mut v = Vec::with_capacity(r.len() + 1);
            v.push(b'/');
            v.extend_from_slice(r);
            v
        }
    } else if let Some(r) = trimmed.strip_prefix(b"file:///") {
        if is_windows_drive(r) {
            r.to_vec()
        } else {
            let mut v = Vec::with_capacity(r.len() + 1);
            v.push(b'/');
            v.extend_from_slice(r);
            v
        }
    } else if trimmed.starts_with(b"/") || is_windows_drive(trimmed) || trimmed.starts_with(b"\\\\") {
        trimmed.to_vec()
    } else {
        return None;
    };

    let decoded = percent_decode_bytes(&rest);
    if decoded.is_empty() {
        return None;
    }
    #[cfg(unix)]
    {
        Some(PathBuf::from(OsString::from_vec(decoded)))
    }
    #[cfg(not(unix))]
    {
        let mut s = String::from_utf8_lossy(&decoded).into_owned();
        if s.len() >= 3 && s.as_bytes()[0] == b'/' && is_windows_drive(&s.as_bytes()[1..]) {
            s.remove(0);
        }
        Some(PathBuf::from(s.replace('/', "\\")))
    }
}

pub fn normalize_to_lf(text: String) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub fn percent_decode_bytes(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%'
            && i + 2 < raw.len()
            && let (Some(hi), Some(lo)) = (hex_val(raw[i + 1]), hex_val(raw[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(raw[i]);
        i += 1;
    }
    out
}

fn trim_ascii(mut s: &[u8]) -> &[u8] {
    while let Some((first, rest)) = s.split_first() {
        if first.is_ascii_whitespace() {
            s = rest;
        } else {
            break;
        }
    }
    while let Some((last, rest)) = s.split_last() {
        if last.is_ascii_whitespace() {
            s = rest;
        } else {
            break;
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn mime_selection_prefers_moz_url_then_uri_list_then_plain_text() {
        assert_eq!(
            select_incoming_mime(&["text/plain".into(), "text/uri-list".into(), "text/x-moz-url".into(),]),
            Some("text/x-moz-url".into())
        );
        assert_eq!(
            select_incoming_mime(&["text/plain".into(), "text/uri-list".into()]),
            Some("text/uri-list".into())
        );
        assert_eq!(
            select_incoming_mime(&["STRING".into(), "UTF8_STRING".into()]),
            Some("UTF8_STRING".into())
        );
        assert_eq!(select_incoming_mime(&["application/octet-stream".into()]), None);
    }

    #[test]
    fn parses_utf8_and_utf16le_moz_url() {
        let utf8 = b"https://zendia.dev/docs\nZendia Docs\n";
        assert_eq!(
            parse_incoming_payload("text/x-moz-url", utf8),
            Some(ExternalDndPayload::Links(vec![ExternalDndLink {
                url: "https://zendia.dev/docs".into(),
                title: Some("Zendia Docs".into()),
            }]))
        );

        let utf16_str = "https://example.org/page\nExample Title";
        let utf16_bytes: Vec<u8> = utf16_str.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        assert_eq!(
            parse_incoming_payload("text/x-moz-url", &utf16_bytes),
            Some(ExternalDndPayload::Links(vec![ExternalDndLink {
                url: "https://example.org/page".into(),
                title: Some("Example Title".into()),
            }]))
        );
    }

    #[test]
    fn parses_uri_list_files_and_http_links_and_blocks_javascript() {
        let files_raw = b"# comment\r\ncopy\r\nfile:///tmp/my%20file.txt\r\n";
        assert_eq!(
            parse_incoming_payload("x-special/gnome-copied-files", files_raw),
            Some(ExternalDndPayload::Files(vec![PathBuf::from("/tmp/my file.txt")]))
        );

        let links_raw = b"https://example.org/a%20b\r\njavascript:alert(1)\r\ndata:text/html,hi\r\n";
        assert_eq!(
            parse_incoming_payload("text/uri-list", links_raw),
            Some(ExternalDndPayload::Links(vec![ExternalDndLink {
                url: "https://example.org/a%20b".into(),
                title: None,
            }]))
        );
    }

    #[test]
    fn parses_plain_text_and_classifies_offers() {
        assert_eq!(
            parse_incoming_payload("UTF8_STRING", b"hello\r\nworld\0"),
            Some(ExternalDndPayload::Text("hello\nworld".into()))
        );
        assert_eq!(parse_incoming_payload("text/plain", b"   \r\n\0"), None);

        let kind = classify_offer_kind(&["text/x-moz-url".into(), "text/plain".into()]);
        assert!(!kind.has_files_or_uris);
        assert!(kind.has_moz_url);
        assert!(!kind.has_image);
        assert!(kind.has_text);
    }

    #[test]
    fn parses_file_promise_url_and_raw_image_payloads() {
        assert_eq!(
            select_incoming_mime(&[
                "text/x-moz-url".into(),
                "application/x-moz-file-promise-url".into(),
                "text/plain".into(),
            ]),
            Some("application/x-moz-file-promise-url".into())
        );
        assert_eq!(
            select_incoming_mime(&["text/plain".into(), "image/png".into()]),
            Some("image/png".into())
        );

        let utf16_img: Vec<u8> = "https://cdn.example.com/photo.png"
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        assert_eq!(
            parse_incoming_payload("application/x-moz-file-promise-url", &utf16_img),
            Some(ExternalDndPayload::Image {
                url: Some("https://cdn.example.com/photo.png".into()),
                mime: None,
                bytes: None,
            })
        );
        assert_eq!(
            parse_incoming_payload(
                "application/x-moz-file-promise-url",
                b"data:image/png;base64,iVBORw0KGgo="
            ),
            Some(ExternalDndPayload::Image {
                url: Some("data:image/png;base64,iVBORw0KGgo=".into()),
                mime: None,
                bytes: None,
            })
        );
        assert_eq!(
            parse_incoming_payload("application/x-moz-file-promise-url", b"file:///tmp/pic.png"),
            Some(ExternalDndPayload::Files(vec![PathBuf::from("/tmp/pic.png")]))
        );
        assert_eq!(
            parse_incoming_payload("application/x-moz-file-promise-url", b"javascript:alert(1)"),
            None
        );

        let png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        assert_eq!(
            parse_incoming_payload("image/png", &png),
            Some(ExternalDndPayload::Image {
                url: None,
                mime: Some("image/png".into()),
                bytes: Some(png),
            })
        );
        assert_eq!(parse_incoming_payload("image/png", b""), None);

        let img_offer = classify_offer_kind(&["image/webp".into()]);
        assert!(img_offer.has_image);
        assert!(img_offer.any());
        assert_eq!(
            file_paths_for_platform_event(&ExternalDndPayload::Image {
                url: Some("https://cdn.example.com/photo.png".into()),
                mime: None,
                bytes: None,
            }),
            None
        );
    }
}
