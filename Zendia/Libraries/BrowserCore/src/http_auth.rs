/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! HTTP logins (Basic and Digest authentication): the challenge a server sends with a 401, the `Authorization`
//! value that answers it, and the tab-modal prompt that asks the user, filled from the logins kept for that realm.
//!
//! Behaviour follows the old Zendia (Firefox's `PromptParent`/`LoginManagerAuthPrompter`): one prompt per realm,
//! however many of a page's requests ask at once; a login that worked is used again without asking for the rest of
//! the session; one that failed asks again with what was typed; and "Use Password Manager to remember this
//! password" saves it as a login of the realm.

use crate::model::TabId;
use md5::Md5;
use sha2::{Digest as _, Sha256};
use std::collections::BTreeMap;

/// An authentication scheme Zendia answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthScheme {
    Basic,
    Digest,
}

/// One challenge of a `WWW-Authenticate` header: its scheme and its parameters (names lower-cased).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Challenge {
    pub scheme: String,
    pub params: BTreeMap<String, String>,
}

impl Challenge {
    pub fn realm(&self) -> String {
        self.params.get("realm").cloned().unwrap_or_default()
    }

    fn supported_scheme(&self) -> Option<AuthScheme> {
        if self.scheme.eq_ignore_ascii_case("basic") {
            return Some(AuthScheme::Basic);
        }
        if !self.scheme.eq_ignore_ascii_case("digest") || !self.params.contains_key("nonce") {
            return None;
        }
        let algorithm = self.params.get("algorithm").map(|a| a.to_ascii_uppercase());
        let qop_ok = self
            .params
            .get("qop")
            .is_none_or(|qop| qop.split(',').any(|q| q.trim().eq_ignore_ascii_case("auth")));
        match algorithm.as_deref() {
            None | Some("MD5") | Some("MD5-SESS") | Some("SHA-256") | Some("SHA-256-SESS") if qop_ok => {
                Some(AuthScheme::Digest)
            }
            _ => None,
        }
    }
}

/// Splits a `WWW-Authenticate` value (several headers joined with commas) into its challenges.
pub fn parse_challenges(header: &str) -> Vec<Challenge> {
    let mut challenges: Vec<Challenge> = Vec::new();
    let chars: Vec<char> = header.chars().collect();
    let mut i = 0;
    let skip = |i: &mut usize, pred: &dyn Fn(char) -> bool| {
        while *i < chars.len() && pred(chars[*i]) {
            *i += 1;
        }
    };
    let is_token = |c: char| !c.is_whitespace() && c != ',' && c != '=' && c != '"';
    while i < chars.len() {
        skip(&mut i, &|c| c.is_whitespace() || c == ',');
        let start = i;
        skip(&mut i, &is_token);
        if start == i {
            i += 1;
            continue;
        }
        let word: String = chars[start..i].iter().collect();
        let mut j = i;
        skip(&mut j, &|c| c.is_whitespace());
        if j < chars.len() && chars[j] == '=' {
            // A parameter of the challenge before it (token68 values, such as `Negotiate abc==`, are ignored).
            j += 1;
            skip(&mut j, &|c| c.is_whitespace());
            let value = if j < chars.len() && chars[j] == '"' {
                j += 1;
                let mut value = String::new();
                while j < chars.len() && chars[j] != '"' {
                    if chars[j] == '\\' && j + 1 < chars.len() {
                        j += 1;
                    }
                    value.push(chars[j]);
                    j += 1;
                }
                j += 1;
                value
            } else {
                let value_start = j;
                skip(&mut j, &|c| c != ',' && !c.is_whitespace());
                chars[value_start..j].iter().collect()
            };
            if let Some(challenge) = challenges.last_mut() {
                challenge.params.insert(word.to_ascii_lowercase(), value);
            }
            i = j;
        } else {
            challenges.push(Challenge {
                scheme: word,
                params: BTreeMap::new(),
            });
        }
    }
    challenges
}

/// The challenge Zendia answers: Digest before Basic (it never sends the password), as Firefox prefers it.
pub fn pick_challenge(header: &str) -> Option<(AuthScheme, Challenge)> {
    let challenges = parse_challenges(header);
    let find = |wanted: AuthScheme| {
        challenges
            .iter()
            .find(|c| c.supported_scheme() == Some(wanted))
            .map(|c| (wanted, c.clone()))
    };
    find(AuthScheme::Digest).or_else(|| find(AuthScheme::Basic))
}

/// The `Authorization` value that answers `challenge` for a request of `method` to `uri` (its path and query).
/// `cnonce` is the client's nonce for Digest (random in use; fixed in tests).
pub fn authorization(
    scheme: AuthScheme,
    challenge: &Challenge,
    method: &str,
    uri: &str,
    username: &str,
    password: &str,
    cnonce: &str,
) -> String {
    match scheme {
        AuthScheme::Basic => {
            use base64::Engine as _;
            format!(
                "Basic {}",
                base64::engine::general_purpose::STANDARD.encode(format!("{username}:{password}"))
            )
        }
        AuthScheme::Digest => {
            let algorithm = challenge
                .params
                .get("algorithm")
                .cloned()
                .unwrap_or_else(|| "MD5".to_string());
            let upper = algorithm.to_ascii_uppercase();
            let hash = |text: &str| -> String {
                if upper.starts_with("SHA-256") {
                    hex(&Sha256::digest(text.as_bytes()))
                } else {
                    hex(&Md5::digest(text.as_bytes()))
                }
            };
            let realm = challenge.realm();
            let nonce = challenge.params.get("nonce").cloned().unwrap_or_default();
            let mut ha1 = hash(&format!("{username}:{realm}:{password}"));
            if upper.ends_with("-SESS") {
                ha1 = hash(&format!("{ha1}:{nonce}:{cnonce}"));
            }
            let ha2 = hash(&format!("{method}:{uri}"));
            let uses_qop = challenge.params.contains_key("qop");
            let nc = "00000001";
            let response = if uses_qop {
                hash(&format!("{ha1}:{nonce}:{nc}:{cnonce}:auth:{ha2}"))
            } else {
                hash(&format!("{ha1}:{nonce}:{ha2}"))
            };
            let quote = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
            let mut value = format!(
                "Digest username=\"{}\", realm=\"{}\", nonce=\"{}\", uri=\"{}\", algorithm={algorithm}, response=\"{response}\"",
                quote(username),
                quote(&realm),
                quote(&nonce),
                quote(uri)
            );
            if uses_qop {
                value.push_str(&format!(", qop=auth, nc={nc}, cnonce=\"{cnonce}\""));
            }
            if let Some(opaque) = challenge.params.get("opaque") {
                value.push_str(&format!(", opaque=\"{}\"", quote(opaque)));
            }
            value
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A request of a page that waits for an HTTP login (`zendia_http_auth_requested`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpAuthRequest {
    pub view_id: u64,
    pub answer_id: u64,
    pub url: String,
    pub origin: String,
    pub method: String,
    pub challenge: String,
    /// The request already sent a login, which the server did not take.
    pub retry: bool,
    /// The request cannot prompt (a subresource): only a login given this session answers it.
    pub silent: bool,
    /// The request loads a page (rather than a subresource of one).
    pub navigation: bool,
    /// The challenge came from an HTTP proxy (`407 Proxy Authentication Required`).
    pub proxy: bool,
}

impl HttpAuthRequest {
    /// Reads the engine's details JSON.
    pub fn from_engine_json(view_id: u64, answer_id: u64, json: &str) -> Option<Self> {
        let value: serde_json::Value = serde_json::from_str(json).ok()?;
        let text = |key: &str| value.get(key).and_then(serde_json::Value::as_str).map(str::to_string);
        Some(Self {
            view_id,
            answer_id,
            url: text("url")?,
            origin: text("origin")?,
            method: text("method").unwrap_or_else(|| "GET".to_string()),
            challenge: text("challenge").unwrap_or_default(),
            retry: value.get("retry").and_then(serde_json::Value::as_bool).unwrap_or(false),
            silent: value
                .get("silent")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            navigation: value
                .get("navigation")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            proxy: value.get("proxy").and_then(serde_json::Value::as_bool).unwrap_or(false),
        })
    }

    /// The request's path and query, as Digest's `uri` names it.
    pub fn uri(&self) -> String {
        url::Url::parse(&self.url)
            .map(|url| match url.query() {
                Some(query) => format!("{}?{query}", url.path()),
                None => url.path().to_string(),
            })
            .unwrap_or_else(|_| "/".to_string())
    }
}

/// The engine's answer: the `Authorization` value, or that there is none (the user cancelled, the scheme is not one
/// Zendia answers, or a request that cannot prompt has no login of the session), which shows the server's own 401
/// response.
pub fn engine_answer(authorization: Option<&str>) -> String {
    match authorization {
        Some(value) => serde_json::json!({ "authorization": value }).to_string(),
        None => r#"{"cancelled":true}"#.to_string(),
    }
}

/// The login prompt of a tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpAuthPrompt {
    pub tab_id: TabId,
    /// Counts the prompts, so a view knows a new one.
    pub seq: u64,
    pub origin: String,
    pub realm: String,
    pub scheme: AuthScheme,
    /// The login sent before did not work.
    pub retry: bool,
    pub username: String,
    pub password: String,
    /// The password goes over an unencrypted connection (Basic on `http:`).
    pub insecure: bool,
    /// Offer to save it with the logins (not in private windows, nor when saving is off).
    pub offer_save: bool,
    /// True when authenticating to an HTTP proxy (HTTP 407) rather than the origin server (HTTP 401).
    pub proxy: bool,
}

impl HttpAuthPrompt {
    /// "https://intranet.example.com is requesting your username and password. The site says: "Staff only""
    pub fn message(&self) -> String {
        if self.proxy {
            if self.realm.is_empty() {
                format!("The proxy {} is requesting your username and password.", self.origin)
            } else {
                format!(
                    "The proxy {} is requesting your username and password. The proxy says: \u{201c}{}\u{201d}",
                    self.origin, self.realm
                )
            }
        } else if self.realm.is_empty() {
            format!("{} is requesting your username and password.", self.origin)
        } else {
            format!(
                "{} is requesting your username and password. The site says: \u{201c}{}\u{201d}",
                self.origin, self.realm
            )
        }
    }

    pub fn warning(&self) -> Option<&'static str> {
        if self.retry {
            Some("That username and password were not accepted. Try again.")
        } else if self.insecure {
            Some("Your password will be sent unencrypted: this connection is not secure.")
        } else {
            None
        }
    }
}

/// A random client nonce for Digest.
pub fn new_cnonce() -> String {
    use ring::rand::SecureRandom as _;
    let mut bytes = [0u8; 12];
    let _ = ring::rand::SystemRandom::new().fill(&mut bytes);
    hex(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn challenges_split_with_quoted_commas() {
        let challenges = parse_challenges(
            r#"Digest realm="Staff, only", qop="auth,auth-int", nonce="abc", opaque=xyz, Basic realm="b""#,
        );
        assert_eq!(challenges.len(), 2);
        assert_eq!(challenges[0].realm(), "Staff, only");
        assert_eq!(challenges[0].params["qop"], "auth,auth-int");
        assert_eq!(challenges[0].params["opaque"], "xyz");
        assert_eq!(challenges[1].scheme, "Basic");
        assert_eq!(challenges[1].realm(), "b");
        let (scheme, picked) = pick_challenge(r#"Basic realm="b", Digest realm="d", nonce="n""#).unwrap();
        assert_eq!(scheme, AuthScheme::Digest);
        assert_eq!(picked.realm(), "d");
        assert!(pick_challenge(r#"Negotiate abc=="#).is_none());
        assert!(pick_challenge(r#"Digest realm="d", nonce="n", algorithm=SHA-512-256"#).is_none());
    }

    #[test]
    fn basic_is_base64_of_the_login() {
        let (scheme, challenge) = pick_challenge(r#"Basic realm="WallyWorld""#).unwrap();
        assert_eq!(
            authorization(scheme, &challenge, "GET", "/", "Aladdin", "open sesame", ""),
            "Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ=="
        );
    }

    #[test]
    fn digest_matches_rfc_2617_example() {
        // RFC 2617 section 3.5.
        let (scheme, challenge) = pick_challenge(
            r#"Digest realm="testrealm@host.com", qop="auth,auth-int", nonce="dcd98b7102dd2f0e8b11d0f600bfb0c093", opaque="5ccc069c403ebaf9f0171e9517f40e41""#,
        )
        .unwrap();
        let value = authorization(
            scheme,
            &challenge,
            "GET",
            "/dir/index.html",
            "Mufasa",
            "Circle Of Life",
            "0a4f113b",
        );
        assert!(
            value.contains(r#"response="6629fae49393a05397450978507c4ef1""#),
            "{value}"
        );
        assert!(value.contains("qop=auth, nc=00000001, cnonce=\"0a4f113b\""));
        assert!(value.ends_with(r#"opaque="5ccc069c403ebaf9f0171e9517f40e41""#));
    }

    #[test]
    fn digest_sha256_matches_rfc_7616_example() {
        // RFC 7616 section 3.9.1.
        let (scheme, challenge) = pick_challenge(
            r#"Digest realm="http-auth@example.org", qop="auth, auth-int", algorithm=SHA-256, nonce="7ypf/xlj9XXwfDPEoM4URrv/xwf94BcCAzFZH4GiTo0v", opaque="FQhe/qaU925kfnzjCev0ciny7QMkPqMAFRtzCUYo5tdS""#,
        )
        .unwrap();
        let value = authorization(
            scheme,
            &challenge,
            "GET",
            "/dir/index.html",
            "Mufasa",
            "Circle of Life",
            "f2/wE4q74E6zIJEtWaHKaf5wv/H5QzzpXusqGemxURZJ",
        );
        assert!(
            value.contains(r#"response="753927fa0e85d155564e2e272a28d1802ca10daf4496794697cf8db5856cb6c1""#),
            "{value}"
        );
    }

    #[test]
    fn the_engine_details_read_with_the_uri() {
        let request = HttpAuthRequest::from_engine_json(
            3,
            4,
            r#"{"url":"http://h.test:8080/a/b?c=1","origin":"http://h.test:8080","method":"POST","challenge":"Basic realm=\"r\"","retry":true}"#,
        )
        .unwrap();
        assert_eq!(request.uri(), "/a/b?c=1");
        assert!(request.retry);
        assert!(!request.proxy);
        assert_eq!(engine_answer(Some("Basic x")), r#"{"authorization":"Basic x"}"#);

        let proxy_request = HttpAuthRequest::from_engine_json(
            3,
            5,
            r#"{"url":"https://site.test/","origin":"https://site.test","method":"GET","challenge":"Basic realm=\"Corp\"","proxy":true}"#,
        )
        .unwrap();
        assert!(proxy_request.proxy);
    }
}
