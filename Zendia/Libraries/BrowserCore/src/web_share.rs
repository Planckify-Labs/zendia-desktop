/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Web Share (`navigator.share`): what a page shares, the tab's share sheet and the targets it offers. The engine
//! asks (`zendia_page_request`, kind `share`), the sheet asks the user, and the page's promise settles with the
//! answer: it resolves once a target took the data and rejects with `AbortError` when the user closes the sheet.
//!
//! The old Zendia had no Web Share on Linux (Firefox only turns it on for Windows and macOS, whose system share
//! sheets it opens). Linux has no share portal, so Zendia's sheet is its own: copy, email, a web chat site, a QR code.

use crate::model::{ChatSiteId, TabId};
use std::path::PathBuf;

/// A file a page shares, saved where the targets can read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedFile {
    pub name: String,
    pub mime: String,
    pub size: u64,
    pub path: PathBuf,
}

impl SharedFile {
    pub fn is_image(&self) -> bool {
        self.mime.starts_with("image/")
    }
}

/// A page's share (`zendia_page_request` of kind `share`), as the engine checked it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebShareRequest {
    pub view_id: u64,
    pub answer_id: u64,
    /// The sharing document's origin, from the UI process's record of it.
    pub origin: String,
    pub title: Option<String>,
    pub text: Option<String>,
    /// The URL, already parsed against the page's base and serialized (`http:` or `https:` only).
    pub url: Option<String>,
    pub files: Vec<SharedFile>,
}

impl WebShareRequest {
    /// Reads the engine's details; `files` are the files it sent, saved in the order the details list them.
    pub fn from_engine_json(view_id: u64, answer_id: u64, json: &str, files: Vec<SharedFile>) -> Option<Self> {
        let value: serde_json::Value = serde_json::from_str(json).ok()?;
        let text = |key: &str| value.get(key).and_then(serde_json::Value::as_str).map(str::to_string);
        Some(Self {
            view_id,
            answer_id,
            origin: text("origin")?,
            title: text("title"),
            text: text("text"),
            url: text("url"),
            files,
        })
    }

    /// The names and types of the files the details list, so the adapter saves each blob under its name.
    pub fn file_entries(json: &str) -> Vec<(String, String)> {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else {
            return Vec::new();
        };
        value
            .get("files")
            .and_then(serde_json::Value::as_array)
            .map(|files| {
                files
                    .iter()
                    .map(|file| {
                        let text = |key: &str| {
                            file.get(key)
                                .and_then(serde_json::Value::as_str)
                                .unwrap_or_default()
                                .to_string()
                        };
                        (text("name"), text("type"))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// Where the sheet sends a share.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WebShareTargetKind {
    /// The text and the link to the clipboard.
    Copy,
    /// A new email in the user's mail application (`mailto:`).
    Email,
    /// The message box of a web chat site, with the files attached.
    WebChat(ChatSiteId),
    /// The link as a QR code, to scan with a phone.
    QrCode,
}

impl WebShareTargetKind {
    /// The target's id in `webshare.choose` (`copy`, `email`, `webchat:<site>`, `qr`).
    pub fn id(&self) -> String {
        match self {
            Self::Copy => "copy".to_string(),
            Self::Email => "email".to_string(),
            Self::WebChat(site) => format!("webchat:{}", site.0),
            Self::QrCode => "qr".to_string(),
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "copy" => Some(Self::Copy),
            "email" => Some(Self::Email),
            "qr" => Some(Self::QrCode),
            _ => id
                .strip_prefix("webchat:")
                .filter(|site| !site.is_empty())
                .map(|site| Self::WebChat(ChatSiteId::new(site.to_string()))),
        }
    }
}

/// A target the sheet offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebShareTarget {
    pub kind: WebShareTargetKind,
    pub label: String,
    /// An icon of the set (`copy`, `mail`, `qr-code`), or a web chat site's own icon.
    pub icon: String,
}

/// The share sheet of a tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebSharePrompt {
    pub tab_id: TabId,
    /// Counts the sheets, so a view knows a new one.
    pub seq: u64,
    pub origin: String,
    pub title: Option<String>,
    pub text: Option<String>,
    pub url: Option<String>,
    pub files: Vec<SharedFile>,
    pub targets: Vec<WebShareTarget>,
    /// The sheet shows the link's QR code (the QR code target), with Done.
    pub showing_qr: bool,
}

impl WebSharePrompt {
    /// "example.com wants to share"
    pub fn heading(&self) -> String {
        let host = url::Url::parse(&self.origin)
            .ok()
            .and_then(|url| url.host_str().map(str::to_string))
            .unwrap_or_else(|| self.origin.clone());
        format!("{host} wants to share")
    }
}

/// The targets for a share: copying needs text or a link, email a mail application, the QR code a link; web chat
/// sites take anything. Files go only where they can be carried (web chat sites).
pub fn targets_for(
    request: &WebShareRequest,
    chat_sites: &[crate::model::ChatSite],
    has_mail_app: bool,
) -> Vec<WebShareTarget> {
    let has_words = request.title.is_some() || request.text.is_some() || request.url.is_some();
    let has_files = !request.files.is_empty();
    let mut targets = Vec::new();
    if has_words && !has_files {
        targets.push(WebShareTarget {
            kind: WebShareTargetKind::Copy,
            label: if request.url.is_some() && request.text.is_none() {
                "Copy Link".to_string()
            } else {
                "Copy".to_string()
            },
            icon: "copy".to_string(),
        });
        if has_mail_app {
            targets.push(WebShareTarget {
                kind: WebShareTargetKind::Email,
                label: "Email".to_string(),
                icon: "mail".to_string(),
            });
        }
    }
    for site in chat_sites {
        targets.push(WebShareTarget {
            kind: WebShareTargetKind::WebChat(site.id.clone()),
            label: site.name.clone(),
            icon: site.icon.clone(),
        });
    }
    if request.url.is_some() && !has_files {
        targets.push(WebShareTarget {
            kind: WebShareTargetKind::QrCode,
            label: "QR Code".to_string(),
            icon: "qr-code".to_string(),
        });
    }
    targets
}

/// What copying and web chat sites get: the text, then the link, each on its own line; the title only when there is
/// nothing else to say (a title alongside text or a link is the page's own heading, as share targets treat it).
pub fn shared_text(title: Option<&str>, text: Option<&str>, url: Option<&str>) -> String {
    let text = text.map(str::trim).filter(|t| !t.is_empty());
    let url = url.filter(|u| !u.is_empty());
    let mut lines: Vec<&str> = Vec::new();
    if let Some(text) = text {
        lines.push(text);
    }
    if let Some(url) = url
        && !text.is_some_and(|t| t.contains(url))
    {
        lines.push(url);
    }
    if lines.is_empty()
        && let Some(title) = title.map(str::trim).filter(|t| !t.is_empty())
    {
        lines.push(title);
    }
    lines.join("\n")
}

/// The `mailto:` URL of a new email with the share: the title as its subject, the text and link as its body.
pub fn mailto_url(title: Option<&str>, text: Option<&str>, url: Option<&str>) -> String {
    use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
    let body = {
        let text = text.map(str::trim).filter(|t| !t.is_empty());
        let mut parts: Vec<&str> = Vec::new();
        if let Some(text) = text {
            parts.push(text);
        }
        if let Some(url) = url.filter(|u| !u.is_empty())
            && !text.is_some_and(|t| t.contains(url))
        {
            parts.push(url);
        }
        // NB: Mail clients read line breaks in the body as CRLF.
        parts.join("\r\n\r\n")
    };
    let mut query = Vec::new();
    if let Some(title) = title.map(str::trim).filter(|t| !t.is_empty()) {
        query.push(format!("subject={}", utf8_percent_encode(title, NON_ALPHANUMERIC)));
    }
    if !body.is_empty() {
        query.push(format!("body={}", utf8_percent_encode(&body, NON_ALPHANUMERIC)));
    }
    if query.is_empty() {
        "mailto:".to_string()
    } else {
        format!("mailto:?{}", query.join("&"))
    }
}

/// The engine's answer: the share went to a target.
pub fn answer_shared() -> String {
    r#"{"shared":true}"#.to_string()
}

/// The engine's answer: the share did not happen (`AbortError` when the user closed the sheet or nothing can take it,
/// `DataError` when the target could not take the data).
pub fn answer_error(name: &str) -> String {
    serde_json::json!({ "error": name }).to_string()
}

/// `text` as a QR code, drawn as an SVG of dark modules on a light ground with the four-module quiet zone, for the
/// sheet to show at any size. `None` when the text is too long for a QR code.
pub fn qr_svg(text: &str) -> Option<String> {
    use qrcodegen::{QrCode, QrCodeEcc};
    let code = QrCode::encode_text(text, QrCodeEcc::Medium).ok()?;
    let size = code.size();
    let border = 4;
    let total = size + border * 2;
    let mut path = String::new();
    for y in 0..size {
        for x in 0..size {
            if code.get_module(x, y) {
                path.push_str(&format!("M{},{}h1v1h-1z", x + border, y + border));
            }
        }
    }
    Some(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {total} {total}\" shape-rendering=\"crispEdges\">\
<rect width=\"{total}\" height=\"{total}\" fill=\"#ffffff\"/><path d=\"{path}\" fill=\"#000000\"/></svg>"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(json: &str) -> WebShareRequest {
        WebShareRequest::from_engine_json(3, 9, json, Vec::new()).unwrap()
    }

    #[test]
    fn engine_details_are_read() {
        let request = request(
            r#"{"origin":"https://news.example","title":"Boats","text":"The boats are in","url":"https://news.example/a","files":[{"name":"a.png","type":"image/png","size":3}]}"#,
        );
        assert_eq!(request.origin, "https://news.example");
        assert_eq!(request.title.as_deref(), Some("Boats"));
        assert_eq!(request.url.as_deref(), Some("https://news.example/a"));
        assert_eq!(
            WebShareRequest::file_entries(r#"{"files":[{"name":"a.png","type":"image/png"}]}"#),
            vec![("a.png".to_string(), "image/png".to_string())]
        );
        assert!(WebShareRequest::from_engine_json(1, 1, r#"{"title":"x"}"#, Vec::new()).is_none());
    }

    #[test]
    fn shared_text_puts_text_then_link_and_falls_back_to_the_title() {
        assert_eq!(
            shared_text(Some("T"), Some("Look"), Some("https://a.example/")),
            "Look\nhttps://a.example/"
        );
        assert_eq!(
            shared_text(Some("T"), None, Some("https://a.example/")),
            "https://a.example/"
        );
        assert_eq!(
            shared_text(None, Some("see https://a.example/"), Some("https://a.example/")),
            "see https://a.example/"
        );
        assert_eq!(shared_text(Some("Only a title"), None, None), "Only a title");
    }

    #[test]
    fn mailto_has_subject_and_body() {
        assert_eq!(
            mailto_url(Some("Boats & ships"), Some("In port"), Some("https://a.example/?x=1")),
            "mailto:?subject=Boats%20%26%20ships&body=In%20port%0D%0A%0D%0Ahttps%3A%2F%2Fa%2Eexample%2F%3Fx%3D1"
        );
        assert_eq!(mailto_url(None, None, None), "mailto:");
    }

    #[test]
    fn targets_follow_what_is_shared() {
        let sites = vec![crate::model::ChatSite {
            id: ChatSiteId::new("chatgpt".to_string()),
            name: "ChatGPT".to_string(),
            url: "https://chatgpt.com/".to_string(),
            icon: "chatgpt".to_string(),
            accent_hex: String::new(),
            is_custom: false,
        }];
        let ids = |targets: Vec<WebShareTarget>| targets.into_iter().map(|t| t.kind.id()).collect::<Vec<_>>();
        let link = request(r#"{"origin":"https://a.example","url":"https://a.example/"}"#);
        assert_eq!(
            ids(targets_for(&link, &sites, true)),
            ["copy", "email", "webchat:chatgpt", "qr"]
        );
        assert_eq!(
            ids(targets_for(&link, &sites, false)),
            ["copy", "webchat:chatgpt", "qr"]
        );
        let mut files = request(r#"{"origin":"https://a.example","text":"hi"}"#);
        files.files.push(SharedFile {
            name: "a.png".to_string(),
            mime: "image/png".to_string(),
            size: 3,
            path: PathBuf::from("/tmp/a.png"),
        });
        assert_eq!(ids(targets_for(&files, &sites, true)), ["webchat:chatgpt"]);
        assert_eq!(
            WebShareTargetKind::from_id("webchat:chatgpt"),
            Some(WebShareTargetKind::WebChat(ChatSiteId::new("chatgpt".to_string())))
        );
        assert_eq!(WebShareTargetKind::from_id("webchat:"), None);
    }

    #[test]
    fn qr_code_is_an_svg_with_a_quiet_zone() {
        let svg = qr_svg("https://a.example/").unwrap();
        assert!(svg.starts_with("<svg"));
        // Version 2 (25 modules) plus the four-module border on each side.
        assert!(svg.contains("viewBox=\"0 0 33 33\""));
    }
}
