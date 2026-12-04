// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! HTTP site logins: a `Basic` header sent up front, and `Digest` (RFC 7616, MD5 and SHA-256, `qop=auth`) answered
//! when the server asks for it.

use base64::Engine;
use md5::Md5;
use sha2::{Digest as _, Sha256};

/// `Authorization: Basic ...` value for `user:password`.
pub fn basic_authorization(user: &str, password: &str) -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
    format!("Basic {encoded}")
}

/// The parameters of one `WWW-Authenticate: Digest ...` challenge.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DigestChallenge {
    pub realm: String,
    pub nonce: String,
    pub opaque: Option<String>,
    pub algorithm: DigestAlgorithm,
    pub session: bool,
    pub qop_auth: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DigestAlgorithm {
    #[default]
    Md5,
    Sha256,
}

impl DigestChallenge {
    /// Finds and parses the `Digest` challenge among a response's `WWW-Authenticate` header values. Returns `None`
    /// when there is none, or it uses an algorithm we do not speak.
    pub fn from_headers<'a>(values: impl IntoIterator<Item = &'a str>) -> Option<Self> {
        values.into_iter().find_map(Self::parse)
    }

    /// Parses one `WWW-Authenticate` value such as `Digest realm="x", nonce="y", qop="auth"`.
    pub fn parse(value: &str) -> Option<Self> {
        let trimmed = value.trim_start();
        let rest = trimmed
            .get(..6)
            .filter(|scheme| scheme.eq_ignore_ascii_case("digest"))
            .map(|_| &trimmed[6..])?;
        let mut challenge = DigestChallenge::default();
        let mut saw_nonce = false;
        for (key, val) in parse_auth_params(rest) {
            match key.to_ascii_lowercase().as_str() {
                "realm" => challenge.realm = val,
                "nonce" => {
                    challenge.nonce = val;
                    saw_nonce = true;
                }
                "opaque" => challenge.opaque = Some(val),
                "qop" => {
                    challenge.qop_auth = val.split(',').any(|q| q.trim().eq_ignore_ascii_case("auth"));
                }
                "algorithm" => {
                    let upper = val.to_ascii_uppercase();
                    let (base, session) = match upper.strip_suffix("-SESS") {
                        Some(base) => (base.to_string(), true),
                        None => (upper, false),
                    };
                    challenge.algorithm = match base.as_str() {
                        "MD5" => DigestAlgorithm::Md5,
                        "SHA-256" => DigestAlgorithm::Sha256,
                        _ => return None,
                    };
                    challenge.session = session;
                }
                _ => {}
            }
        }
        saw_nonce.then_some(challenge)
    }

    /// Builds the `Authorization: Digest ...` value for one request. `uri` is the request target (path and query);
    /// `nc` counts the requests made with this nonce, from 1.
    pub fn authorization(&self, user: &str, password: &str, method: &str, uri: &str, cnonce: &str, nc: u32) -> String {
        let hash = |s: &str| -> String {
            match self.algorithm {
                DigestAlgorithm::Md5 => hex(&Md5::digest(s.as_bytes())),
                DigestAlgorithm::Sha256 => hex(&Sha256::digest(s.as_bytes())),
            }
        };
        let mut ha1 = hash(&format!("{user}:{}:{password}", self.realm));
        if self.session {
            ha1 = hash(&format!("{ha1}:{}:{cnonce}", self.nonce));
        }
        let ha2 = hash(&format!("{method}:{uri}"));
        let nc_hex = format!("{nc:08x}");
        let response = if self.qop_auth {
            hash(&format!("{ha1}:{}:{nc_hex}:{cnonce}:auth:{ha2}", self.nonce))
        } else {
            hash(&format!("{ha1}:{}:{ha2}", self.nonce))
        };
        let algorithm = match (self.algorithm, self.session) {
            (DigestAlgorithm::Md5, false) => "MD5",
            (DigestAlgorithm::Md5, true) => "MD5-sess",
            (DigestAlgorithm::Sha256, false) => "SHA-256",
            (DigestAlgorithm::Sha256, true) => "SHA-256-sess",
        };
        let mut out = format!(
            "Digest username=\"{}\", realm=\"{}\", nonce=\"{}\", uri=\"{}\", algorithm={algorithm}, response=\"{response}\"",
            quote_escape(user),
            quote_escape(&self.realm),
            quote_escape(&self.nonce),
            quote_escape(uri),
        );
        if self.qop_auth {
            out.push_str(&format!(", qop=auth, nc={nc_hex}, cnonce=\"{}\"", quote_escape(cnonce)));
        }
        if let Some(opaque) = &self.opaque {
            out.push_str(&format!(", opaque=\"{}\"", quote_escape(opaque)));
        }
        out
    }
}

/// A Digest login in use for one download: the server's challenge and a request counter shared by every connection,
/// so each request carries the next `nc` as servers that check for replays expect.
#[derive(Clone, Debug)]
pub struct DigestSession {
    challenge: DigestChallenge,
    username: String,
    password: String,
    cnonce: String,
    nc: u32,
}

impl DigestSession {
    /// Starts a session from the `WWW-Authenticate` values of a 401 answer, or `None` without a usable Digest challenge.
    pub fn from_challenge<'a>(
        values: impl IntoIterator<Item = &'a str>,
        username: &str,
        password: &str,
    ) -> Option<Self> {
        Some(Self {
            challenge: DigestChallenge::from_headers(values)?,
            username: username.to_string(),
            password: password.to_string(),
            cnonce: new_cnonce(),
            nc: 0,
        })
    }

    /// The `Authorization` value for the next request to `url` (its path and query are the digest URI).
    pub fn next_authorization(&mut self, method: &str, url: &url::Url) -> String {
        self.nc = self.nc.wrapping_add(1).max(1);
        let mut uri = url.path().to_string();
        if let Some(q) = url.query() {
            uri.push('?');
            uri.push_str(q);
        }
        self.challenge
            .authorization(&self.username, &self.password, method, &uri, &self.cnonce, self.nc)
    }
}

/// A fresh client nonce: 16 hex digits from the clock and the process id, which is all `cnonce` needs.
pub fn new_cnonce() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mixed = (nanos as u64) ^ (u64::from(std::process::id()) << 32) ^ 0x9e37_79b9_7f4a_7c15;
    format!("{mixed:016x}")
}

fn parse_auth_params(input: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut chars = input.chars().peekable();
    loop {
        while chars.peek().is_some_and(|c| c.is_whitespace() || *c == ',') {
            chars.next();
        }
        let mut key = String::new();
        while let Some(&c) = chars.peek() {
            if c == '=' || c == ',' {
                break;
            }
            key.push(c);
            chars.next();
        }
        if key.trim().is_empty() {
            break;
        }
        if chars.peek() != Some(&'=') {
            continue;
        }
        chars.next();
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
        let mut value = String::new();
        if chars.peek() == Some(&'"') {
            chars.next();
            while let Some(c) = chars.next() {
                match c {
                    '\\' => {
                        if let Some(escaped) = chars.next() {
                            value.push(escaped);
                        }
                    }
                    '"' => break,
                    other => value.push(other),
                }
            }
        } else {
            while let Some(&c) = chars.peek() {
                if c == ',' {
                    break;
                }
                value.push(c);
                chars.next();
            }
        }
        out.push((key.trim().to_string(), value.trim().to_string()));
    }
    out
}

fn quote_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_header_encodes_user_and_password() {
        assert_eq!(
            basic_authorization("Aladdin", "open sesame"),
            "Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ=="
        );
    }

    #[test]
    fn digest_md5_matches_the_rfc_2617_example() {
        let challenge = DigestChallenge::parse(
            r#"Digest realm="testrealm@host.com", qop="auth,auth-int", nonce="dcd98b7102dd2f0e8b11d0f600bfb0c093", opaque="5ccc069c403ebaf9f0171e9517f40e41""#,
        )
        .unwrap();
        assert!(challenge.qop_auth);
        let header = challenge.authorization("Mufasa", "Circle Of Life", "GET", "/dir/index.html", "0a4f113b", 1);
        assert!(
            header.contains(r#"response="6629fae49393a05397450978507c4ef1""#),
            "{header}"
        );
        assert!(header.contains("nc=00000001"));
        assert!(header.contains(r#"opaque="5ccc069c403ebaf9f0171e9517f40e41""#));
    }

    #[test]
    fn digest_sha256_matches_the_rfc_7616_example() {
        let challenge = DigestChallenge::parse(
            r#"Digest realm="http-auth@example.org", qop="auth, auth-int", algorithm=SHA-256, nonce="7ypf/xlj9XXwfDPEoM4URrv/xwf94BcCAzFZH4GiTo0v", opaque="FQhe/qaU925kfnzjCev0ciny7QMkPqMAFRtzCUYo5tdS""#,
        )
        .unwrap();
        assert_eq!(challenge.algorithm, DigestAlgorithm::Sha256);
        let header = challenge.authorization(
            "Mufasa",
            "Circle of Life",
            "GET",
            "/dir/index.html",
            "f2/wE4q74E6zIJEtWaHKaf5wv/H5QzzpXusqGemxURZJ",
            1,
        );
        assert!(
            header.contains(r#"response="753927fa0e85d155564e2e272a28d1802ca10daf4496794697cf8db5856cb6c1""#),
            "{header}"
        );
    }

    #[test]
    fn non_digest_and_unknown_algorithms_are_ignored() {
        assert!(DigestChallenge::parse(r#"Basic realm="x""#).is_none());
        assert!(DigestChallenge::parse(r#"Digest realm="x", nonce="n", algorithm=SHA-512-256"#).is_none());
        let found = DigestChallenge::from_headers([r#"Basic realm="x""#, r#"Digest realm="y", nonce="z""#]).unwrap();
        assert_eq!(found.realm, "y");
        assert!(!found.qop_auth);
    }

    #[test]
    fn a_session_counts_requests() {
        let mut session = DigestSession::from_challenge(
            [r#"Basic realm="x""#, r#"Digest realm="r", nonce="n", qop="auth""#],
            "u",
            "p",
        )
        .unwrap();
        let url = url::Url::parse("https://h/a?b=1").unwrap();
        let first = session.next_authorization("GET", &url);
        let second = session.next_authorization("GET", &url);
        assert!(first.contains("nc=00000001") && first.contains(r#"uri="/a?b=1""#));
        assert!(second.contains("nc=00000002"));
    }
}
