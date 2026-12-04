// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Mega-Debrid (`www.mega-debrid.eu/api.php`): sign in with a user name and password for a token, which stays valid
//! until the next sign-in anywhere; so the secret keeps the user name and password, a token is kept in memory, and
//! a refused token signs in again once. The user name, password and token go in the request's body, not in the
//! address, where no proxy or server log keeps them. A token given on its own (an application key) is used as it is.
//! Its documentation lists no account call and no torrents through the API.

use super::{Body, Service, Unlocked, call, i64_of, name_from_url, problem, str_of};
use crate::EngineOptions;
use crate::error::EngineError;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use zendia_download_protocol::DownloadErrorKind;

const S: Service = Service::MegaDebrid;

/// Tokens by user name, with the end of the account's premium.
type Tokens = Mutex<HashMap<String, (String, Option<i64>)>>;

fn tokens() -> &'static Tokens {
    static T: OnceLock<Tokens> = OnceLock::new();
    T.get_or_init(Default::default)
}

fn ok(v: &Value) -> bool {
    str_of(v, "response_code").as_deref() == Some("ok")
}

fn error(v: &Value) -> EngineError {
    let text = str_of(v, "response_text").unwrap_or_else(|| "unexpected answer".into());
    let lower = text.to_ascii_lowercase();
    if lower.contains("token") || lower.contains("login") || lower.contains("password") {
        problem(S, DownloadErrorKind::AuthRequired, "sign in again", false)
    } else if lower.contains("premium") || lower.contains("vip") {
        problem(S, DownloadErrorKind::Forbidden, "premium needed", false)
    } else {
        problem(S, DownloadErrorKind::Other, &text, false)
    }
}

/// The user name and password in a secret (`{"login", "password"}`), or none for a key used as it is.
fn credentials(secret: &str) -> Option<(String, String)> {
    let v: Value = serde_json::from_str(secret).ok()?;
    Some((str_of(&v, "login")?, str_of(&v, "password")?))
}

pub(super) async fn sign_in(login: &str, password: &str, options: &EngineOptions) -> Result<String, EngineError> {
    let fields = [("login", login.to_string()), ("password", password.to_string())];
    let (_, v) = call(S, options, "/api.php?action=connectUser", None, Body::Form(&fields)).await?;
    if !ok(&v) {
        return Err(error(&v));
    }
    let token = str_of(&v, "token").ok_or_else(|| problem(S, DownloadErrorKind::Other, "no token came back", false))?;
    tokens()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(login.to_string(), (token.clone(), i64_of(&v, "vip_end")));
    Ok(token)
}

async fn token(secret: &str, fresh: bool, options: &EngineOptions) -> Result<String, EngineError> {
    let Some((login, password)) = credentials(secret) else {
        return Ok(secret.trim().to_string());
    };
    if !fresh && let Some((t, _)) = tokens().lock().unwrap_or_else(|e| e.into_inner()).get(&login) {
        return Ok(t.clone());
    }
    sign_in(&login, &password, options).await
}

pub(super) async fn account(secret: &str, options: &EngineOptions) -> Result<super::AccountInfo, EngineError> {
    let Some((login, _)) = credentials(secret) else {
        // A key on its own: Mega-Debrid does not say whether its account is premium.
        return Ok(super::AccountInfo::default());
    };
    token(secret, true, options).await?;
    let vip_end = tokens()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&login)
        .and_then(|t| t.1);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    Ok(super::AccountInfo {
        name: login,
        premium: vip_end.map(|t| t > now),
        premium_until: vip_end.filter(|t| *t > now),
        traffic_left: None,
    })
}

pub(super) async fn hosts(options: &EngineOptions) -> Result<Vec<String>, EngineError> {
    let (_, v) = call(S, options, "/api.php?action=getHostersList", None, Body::None).await?;
    if !ok(&v) {
        return Err(error(&v));
    }
    let mut out = Vec::new();
    for h in v.get("hosters").and_then(Value::as_array).cloned().unwrap_or_default() {
        if let Some(d) = h.get("domains").and_then(Value::as_array) {
            out.extend(d.iter().filter_map(|x| x.as_str().map(str::to_string)));
        }
    }
    Ok(out)
}

pub(super) async fn unlock(secret: &str, link: &str, options: &EngineOptions) -> Result<Unlocked, EngineError> {
    for fresh in [false, true] {
        let t = token(secret, fresh, options).await?;
        let fields = [("token", t), ("link", link.to_string())];
        let (_, v) = call(S, options, "/api.php?action=getLink", None, Body::Form(&fields)).await?;
        if ok(&v) {
            let url = str_of(&v, "debridLink")
                .map(|l| l.trim_matches('"').to_string())
                .ok_or_else(|| problem(S, DownloadErrorKind::Other, "no link came back", true))?;
            return Ok(Unlocked {
                filename: name_from_url(&url),
                size: None,
                url,
            });
        }
        let e = error(&v);
        // Signed in elsewhere since: sign in again, once (only with a user name and password to do it with).
        if !(e.kind == DownloadErrorKind::AuthRequired && credentials(secret).is_some() && !fresh) {
            return Err(e);
        }
    }
    Err(problem(S, DownloadErrorKind::AuthRequired, "sign in again", false))
}
