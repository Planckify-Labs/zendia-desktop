/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Web protocol handlers (`navigator.registerProtocolHandler`): sites that open links of a scheme (`mailto:`,
//! `web+foo:`) in a page of their own, and what the user chose for each scheme. As in the old Zendia (Firefox's
//! `WebProtocolHandlerRegistrar.sys.mjs` and the Applications list in Settings):
//!
//! - A site asks; the user is asked "Add {host} as an application for {scheme} links?". Private windows never ask.
//! - A scheme with web handlers opens its links as the user chose: always ask (the default once a site is added),
//!   the system's application, or one of the sites.
//! - The engine hears the choices that change what it does (`zendia_set_protocol_handlers`): a scheme to open in a
//!   site, and a scheme to always ask about (even `mailto:`, which it otherwise opens without asking).

use std::collections::BTreeMap;
use std::path::Path;

/// A site that opens links of `scheme`: `url_template` with `%s` for the link.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WebProtocolHandler {
    pub scheme: String,
    pub url_template: String,
    /// The origin that registered it, the only one that may remove it.
    pub origin: String,
    /// What the user sees: the site's host.
    pub name: String,
}

/// What links of a scheme open with.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "action", content = "template", rename_all = "snake_case")]
pub enum SchemeAction {
    /// Ask which application or site, every time (Firefox's "Always ask").
    Ask,
    /// The system's application, as without web handlers.
    System,
    /// The web handler with this URL template.
    Web(String),
}

/// The handlers and the choices, kept in the profile's `protocol-handlers.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProtocolHandlers {
    #[serde(default)]
    pub handlers: Vec<WebProtocolHandler>,
    #[serde(default)]
    pub actions: BTreeMap<String, SchemeAction>,
}

/// The schemes any site may handle (HTML's safelisted schemes), besides `web+` schemes.
pub const SAFELISTED_SCHEMES: &[&str] = &[
    "bitcoin",
    "cabal",
    "dat",
    "did",
    "doi",
    "dweb",
    "ethereum",
    "ftp",
    "ftps",
    "geo",
    "im",
    "ipfs",
    "ipns",
    "irc",
    "ircs",
    "magnet",
    "mailto",
    "matrix",
    "mms",
    "news",
    "nntp",
    "openpgp4fpr",
    "sftp",
    "sip",
    "sms",
    "smsto",
    "ssb",
    "ssh",
    "tel",
    "urn",
    "webcal",
    "wtai",
    "xmpp",
];

/// Whether a page may register `scheme` (already lowercased), as HTML's "normalize protocol handler parameters" has
/// it: a safelisted scheme, or `web+` and one or more ASCII lowercase letters.
pub fn is_registrable_scheme(scheme: &str) -> bool {
    if SAFELISTED_SCHEMES.contains(&scheme) {
        return true;
    }
    scheme
        .strip_prefix("web+")
        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_lowercase()))
}

/// What the user calls a scheme's links: "email" for `mailto`, the scheme itself otherwise.
pub fn scheme_label(scheme: &str) -> String {
    match scheme {
        "mailto" => "email".to_string(),
        "tel" => "phone".to_string(),
        "webcal" => "calendar".to_string(),
        other => other.to_string(),
    }
}

/// The page a web handler opens for `url`: the template with its first `%s` replaced by `url`, escaped as a URL
/// component (HTML: "the escaped string", the component percent-encode set).
pub fn handler_url(template: &str, url: &str) -> String {
    use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
    // https://url.spec.whatwg.org/#component-percent-encode-set
    const COMPONENT: &AsciiSet = &CONTROLS
        .add(b' ')
        .add(b'"')
        .add(b'#')
        .add(b'<')
        .add(b'>')
        .add(b'?')
        .add(b'`')
        .add(b'{')
        .add(b'}')
        .add(b'/')
        .add(b':')
        .add(b';')
        .add(b'=')
        .add(b'@')
        .add(b'[')
        .add(b'\\')
        .add(b']')
        .add(b'^')
        .add(b'|')
        .add(b'$')
        .add(b'%')
        .add(b'&')
        .add(b'+')
        .add(b',');
    let escaped = utf8_percent_encode(url, COMPONENT).to_string();
    template.replacen("%s", &escaped, 1)
}

impl ProtocolHandlers {
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(tmp, path)
    }

    pub fn is_registered(&self, scheme: &str, url_template: &str) -> bool {
        self.handlers
            .iter()
            .any(|h| h.scheme == scheme && h.url_template == url_template)
    }

    pub fn handlers_for(&self, scheme: &str) -> Vec<&WebProtocolHandler> {
        self.handlers.iter().filter(|h| h.scheme == scheme).collect()
    }

    /// Adds a site's handler. A scheme's first handler sets the scheme to ask, so the user meets it on the next link.
    pub fn register(&mut self, handler: WebProtocolHandler) -> bool {
        if self.is_registered(&handler.scheme, &handler.url_template) {
            return false;
        }
        if !self.actions.contains_key(&handler.scheme) {
            self.actions.insert(handler.scheme.clone(), SchemeAction::Ask);
        }
        self.handlers.push(handler);
        true
    }

    /// Removes a handler; a page may only remove its own origin's (`origin` given), the user any (`None`).
    pub fn unregister(&mut self, scheme: &str, url_template: &str, origin: Option<&str>) -> bool {
        let before = self.handlers.len();
        self.handlers.retain(|h| {
            !(h.scheme == scheme && h.url_template == url_template && origin.is_none_or(|o| h.origin == o))
        });
        let removed = self.handlers.len() != before;
        if removed {
            // NB: A scheme whose chosen site went falls back to asking, or to the system once no site is left.
            let has_any = self.handlers.iter().any(|h| h.scheme == scheme);
            match self.actions.get(scheme) {
                Some(SchemeAction::Web(template)) if template == url_template => {
                    if has_any {
                        self.actions.insert(scheme.to_string(), SchemeAction::Ask);
                    } else {
                        self.actions.remove(scheme);
                    }
                }
                Some(SchemeAction::Ask) if !has_any => {
                    self.actions.remove(scheme);
                }
                _ => {}
            }
        }
        removed
    }

    /// What links of `scheme` open with.
    pub fn action_for(&self, scheme: &str) -> SchemeAction {
        match self.actions.get(scheme) {
            Some(SchemeAction::Web(template)) if self.is_registered(scheme, template) => {
                SchemeAction::Web(template.clone())
            }
            Some(SchemeAction::Web(_)) | None => {
                if self.handlers.iter().any(|h| h.scheme == scheme) {
                    SchemeAction::Ask
                } else {
                    SchemeAction::System
                }
            }
            Some(other) => other.clone(),
        }
    }

    /// The schemes the user chose for, with at least one web handler (Settings' Applications list).
    pub fn schemes(&self) -> Vec<String> {
        let mut schemes: Vec<String> = self.handlers.iter().map(|h| h.scheme.clone()).collect();
        schemes.sort();
        schemes.dedup();
        schemes
    }

    /// What the engine needs to know (`zendia_set_protocol_handlers`): for each scheme that opens in a site, its
    /// template; for each scheme to always ask about, `ask`. Schemes left to the system are not named.
    pub fn engine_json(&self) -> String {
        let mut schemes = serde_json::Map::new();
        for scheme in self.schemes() {
            match self.action_for(&scheme) {
                SchemeAction::Web(template) => {
                    schemes.insert(scheme, serde_json::json!({ "action": "web", "template": template }));
                }
                SchemeAction::Ask => {
                    schemes.insert(scheme, serde_json::json!({ "action": "ask" }));
                }
                SchemeAction::System => {}
            }
        }
        serde_json::json!({ "schemes": schemes }).to_string()
    }
}

/// A site's request to handle a scheme, waiting for the user in the tab's permission prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProtocolHandlerRequest {
    pub scheme: String,
    pub url_template: String,
    pub origin: String,
    pub name: String,
}

impl ProtocolHandlerRequest {
    /// Reads the engine's details (`registerProtocolHandler`/`unregisterProtocolHandler`), checking again what the
    /// engine checked: the scheme, the `%s`, and that the template is on the page's own origin over HTTP(S).
    pub fn from_engine_json(json: &str) -> Option<Self> {
        let value: serde_json::Value = serde_json::from_str(json).ok()?;
        let text = |key: &str| value.get(key).and_then(serde_json::Value::as_str).map(str::to_string);
        let scheme = text("scheme")?.to_ascii_lowercase();
        let url_template = text("url")?;
        let origin = text("origin")?;
        if !is_registrable_scheme(&scheme) || !url_template.contains("%s") {
            return None;
        }
        let template_url = url::Url::parse(&url_template).ok()?;
        if !matches!(template_url.scheme(), "http" | "https") || template_url.origin().ascii_serialization() != origin {
            return None;
        }
        let name = template_url.host_str().unwrap_or_default().to_string();
        Some(Self {
            scheme,
            url_template,
            origin,
            name,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn handler(scheme: &str, template: &str) -> WebProtocolHandler {
        WebProtocolHandler {
            scheme: scheme.to_string(),
            url_template: template.to_string(),
            origin: "https://mail.example".to_string(),
            name: "mail.example".to_string(),
        }
    }

    #[test]
    fn schemes_follow_html() {
        assert!(is_registrable_scheme("mailto"));
        assert!(is_registrable_scheme("web+zq"));
        assert!(!is_registrable_scheme("web+"));
        assert!(!is_registrable_scheme("web+Zq"));
        assert!(!is_registrable_scheme("web+z1"));
        assert!(!is_registrable_scheme("http"));
        assert!(!is_registrable_scheme("javascript"));
    }

    #[test]
    fn handler_url_escapes_the_link_into_the_first_placeholder() {
        assert_eq!(
            handler_url(
                "https://mail.example/compose?to=%s&x=%s",
                "mailto:ana@example.org?subject=Hi there"
            ),
            "https://mail.example/compose?to=mailto%3Aana%40example.org%3Fsubject%3DHi%20there&x=%s"
        );
    }

    #[test]
    fn first_handler_asks_and_removing_the_chosen_one_falls_back() {
        let mut handlers = ProtocolHandlers::default();
        assert_eq!(handlers.action_for("mailto"), SchemeAction::System);
        assert!(handlers.register(handler("mailto", "https://mail.example/?to=%s")));
        assert!(!handlers.register(handler("mailto", "https://mail.example/?to=%s")));
        assert_eq!(handlers.action_for("mailto"), SchemeAction::Ask);
        assert_eq!(handlers.engine_json(), r#"{"schemes":{"mailto":{"action":"ask"}}}"#);
        handlers.actions.insert(
            "mailto".to_string(),
            SchemeAction::Web("https://mail.example/?to=%s".to_string()),
        );
        assert_eq!(
            handlers.engine_json(),
            r#"{"schemes":{"mailto":{"action":"web","template":"https://mail.example/?to=%s"}}}"#
        );
        // Another origin cannot remove it.
        assert!(!handlers.unregister("mailto", "https://mail.example/?to=%s", Some("https://evil.example")));
        assert!(handlers.unregister("mailto", "https://mail.example/?to=%s", Some("https://mail.example")));
        assert_eq!(handlers.action_for("mailto"), SchemeAction::System);
        assert_eq!(handlers.engine_json(), r#"{"schemes":{}}"#);
    }

    #[test]
    fn system_choice_is_kept_and_not_sent() {
        let mut handlers = ProtocolHandlers::default();
        handlers.register(handler("web+zq", "https://mail.example/zq?u=%s"));
        handlers.actions.insert("web+zq".to_string(), SchemeAction::System);
        assert_eq!(handlers.action_for("web+zq"), SchemeAction::System);
        assert_eq!(handlers.engine_json(), r#"{"schemes":{}}"#);
    }

    #[test]
    fn engine_requests_are_checked_again() {
        let ok = ProtocolHandlerRequest::from_engine_json(
            r#"{"scheme":"MAILTO","url":"https://mail.example/?to=%s","origin":"https://mail.example"}"#,
        )
        .unwrap();
        assert_eq!(ok.scheme, "mailto");
        assert_eq!(ok.name, "mail.example");
        for bad in [
            r#"{"scheme":"mailto","url":"https://other.example/?to=%s","origin":"https://mail.example"}"#,
            r#"{"scheme":"mailto","url":"https://mail.example/","origin":"https://mail.example"}"#,
            r#"{"scheme":"http","url":"https://mail.example/?%s","origin":"https://mail.example"}"#,
        ] {
            assert!(ProtocolHandlerRequest::from_engine_json(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn store_round_trips() {
        let dir = std::env::temp_dir().join(format!("zendia-ph-{}", std::process::id()));
        let path = dir.join("protocol-handlers.json");
        let mut handlers = ProtocolHandlers::default();
        handlers.register(handler("mailto", "https://mail.example/?to=%s"));
        handlers.save(&path).unwrap();
        assert_eq!(ProtocolHandlers::load(&path), handlers);
        let _ = std::fs::remove_dir_all(dir);
    }
}
