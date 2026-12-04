// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Real-Debrid (`api.real-debrid.com`, REST 1.0 and its OAuth2 device flow for open-source apps). The secret is a
//! personal API token, or the credentials the device flow gave (client id, client secret, refresh token), from which
//! an access token is fetched and kept in memory until it expires.

use super::{
    Body, DeviceCode, DevicePoll, RemoteFile, RemoteTorrent, Service, Unlocked, call, i64_of, problem, str_of, u64_of,
};
use crate::EngineOptions;
use crate::error::EngineError;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use zendia_download_protocol::DownloadErrorKind;

const S: Service = Service::RealDebrid;
/// Real-Debrid's published client id for open-source applications.
const OPEN_SOURCE_CLIENT_ID: &str = "X245A4XAIBGVM";
const DEVICE_GRANT: &str = "http://oauth.net/grant_type/device/1.0";

/// Access tokens by refresh token, with when they expire.
type Tokens = Mutex<HashMap<String, (String, Instant)>>;

fn tokens() -> &'static Tokens {
    static T: OnceLock<Tokens> = OnceLock::new();
    T.get_or_init(Default::default)
}

/// The bearer token for `secret`: the token itself, or one fetched with the device flow's credentials.
async fn bearer(secret: &str, options: &EngineOptions) -> Result<String, EngineError> {
    let Ok(creds) = serde_json::from_str::<Value>(secret) else {
        return Ok(secret.trim().to_string());
    };
    let refresh = str_of(&creds, "refresh_token").unwrap_or_default();
    if let Some((t, until)) = tokens().lock().unwrap_or_else(|e| e.into_inner()).get(&refresh)
        && *until > Instant::now()
    {
        return Ok(t.clone());
    }
    let fields = [
        ("client_id", str_of(&creds, "client_id").unwrap_or_default()),
        ("client_secret", str_of(&creds, "client_secret").unwrap_or_default()),
        ("code", refresh.clone()),
        ("grant_type", DEVICE_GRANT.to_string()),
    ];
    let (status, v) = call(S, options, "/oauth/v2/token", None, Body::Form(&fields)).await?;
    let token = str_of(&v, "access_token").filter(|_| status < 400).ok_or_else(|| {
        problem(
            S,
            DownloadErrorKind::AuthRequired,
            "sign in again (the sign-in expired)",
            false,
        )
    })?;
    let life = u64_of(&v, "expires_in").unwrap_or(3600).saturating_sub(60);
    tokens()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(refresh, (token.clone(), Instant::now() + Duration::from_secs(life)));
    Ok(token)
}

/// Real-Debrid's `{error, error_code}`, worded for the person.
fn error(v: &Value, status: u16) -> EngineError {
    let code = i64_of(v, "error_code").unwrap_or(-1);
    let (kind, what, retry) = match code {
        8 | 9 | 12 | 13 | 14 => (
            DownloadErrorKind::AuthRequired,
            "sign in again (the token was refused)",
            false,
        ),
        16 => (DownloadErrorKind::Other, "this host is not supported", false),
        17 | 18 | 23 => (
            DownloadErrorKind::Other,
            "the link's host is not available right now",
            true,
        ),
        19 => (
            DownloadErrorKind::Network,
            "the host is down for now; trying again later",
            true,
        ),
        20 | 21 => (DownloadErrorKind::Forbidden, "premium needed for this host", false),
        22 => (DownloadErrorKind::Forbidden, "the account's IP is not allowed", false),
        24 | 25 => (DownloadErrorKind::NotFound, "the file is gone from the host", false),
        26 | 27 => (DownloadErrorKind::Other, "the torrent could not be read", false),
        34 => (
            DownloadErrorKind::Refused,
            "asked too often; try again in a minute",
            true,
        ),
        35 => (DownloadErrorKind::Forbidden, "the service refuses this file", false),
        36 => (
            DownloadErrorKind::Refused,
            "the account's traffic is used up for today",
            true,
        ),
        _ => {
            return problem(
                S,
                DownloadErrorKind::Other,
                &str_of(v, "error").unwrap_or_else(|| format!("unexpected answer (HTTP {status})")),
                status >= 500,
            );
        }
    };
    problem(S, kind, what, retry)
}

async fn get(secret: &str, path: &str, options: &EngineOptions) -> Result<Value, EngineError> {
    let t = bearer(secret, options).await?;
    let (status, v) = call(S, options, &format!("/rest/1.0{path}"), Some(&t), Body::None).await?;
    if status >= 400 { Err(error(&v, status)) } else { Ok(v) }
}

async fn post(
    secret: &str,
    path: &str,
    fields: &[(&str, String)],
    options: &EngineOptions,
) -> Result<Value, EngineError> {
    let t = bearer(secret, options).await?;
    let (status, v) = call(S, options, &format!("/rest/1.0{path}"), Some(&t), Body::Form(fields)).await?;
    if status >= 400 { Err(error(&v, status)) } else { Ok(v) }
}

pub(super) async fn account(secret: &str, options: &EngineOptions) -> Result<super::AccountInfo, EngineError> {
    let v = get(secret, "/user", options).await?;
    let premium_secs = i64_of(&v, "premium").unwrap_or(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    Ok(super::AccountInfo {
        name: str_of(&v, "username").unwrap_or_default(),
        premium: Some(str_of(&v, "type").as_deref() == Some("premium") || premium_secs > 0),
        premium_until: (premium_secs > 0).then_some(now + premium_secs),
        traffic_left: None,
    })
}

pub(super) async fn hosts(secret: &str, options: &EngineOptions) -> Result<Vec<String>, EngineError> {
    let v = get(secret, "/hosts/domains", options).await?;
    Ok(v.as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default())
}

pub(super) async fn unlock(secret: &str, link: &str, options: &EngineOptions) -> Result<Unlocked, EngineError> {
    let v = post(secret, "/unrestrict/link", &[("link", link.to_string())], options).await?;
    let url = str_of(&v, "download").ok_or_else(|| problem(S, DownloadErrorKind::Other, "no link came back", true))?;
    Ok(Unlocked {
        filename: str_of(&v, "filename"),
        size: u64_of(&v, "filesize"),
        url,
    })
}

pub(super) async fn device_start(options: &EngineOptions) -> Result<DeviceCode, EngineError> {
    let (status, v) = call(
        S,
        options,
        &format!("/oauth/v2/device/code?client_id={OPEN_SOURCE_CLIENT_ID}&new_credentials=yes"),
        None,
        Body::None,
    )
    .await?;
    if status >= 400 {
        return Err(error(&v, status));
    }
    Ok(DeviceCode {
        user_code: str_of(&v, "user_code").unwrap_or_default(),
        verification_url: str_of(&v, "verification_url").unwrap_or_else(|| "https://real-debrid.com/device".into()),
        poll: str_of(&v, "device_code").unwrap_or_default(),
        interval_secs: u64_of(&v, "interval").unwrap_or(5).max(2),
        expires_in_secs: u64_of(&v, "expires_in").unwrap_or(600),
    })
}

pub(super) async fn device_poll(code: &DeviceCode, options: &EngineOptions) -> Result<DevicePoll, EngineError> {
    let (status, v) = call(
        S,
        options,
        &format!(
            "/oauth/v2/device/credentials?client_id={OPEN_SOURCE_CLIENT_ID}&code={}",
            code.poll
        ),
        None,
        Body::None,
    )
    .await?;
    let (Some(client_id), Some(client_secret)) = (str_of(&v, "client_id"), str_of(&v, "client_secret")) else {
        return Ok(if status == 403 || status < 400 {
            DevicePoll::Pending
        } else {
            DevicePoll::Expired
        });
    };
    let fields = [
        ("client_id", client_id.clone()),
        ("client_secret", client_secret.clone()),
        ("code", code.poll.clone()),
        ("grant_type", DEVICE_GRANT.to_string()),
    ];
    let (status, t) = call(S, options, "/oauth/v2/token", None, Body::Form(&fields)).await?;
    let refresh = str_of(&t, "refresh_token")
        .filter(|_| status < 400)
        .ok_or_else(|| error(&t, status))?;
    if let Some(access) = str_of(&t, "access_token") {
        let life = u64_of(&t, "expires_in").unwrap_or(3600).saturating_sub(60);
        tokens()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(refresh.clone(), (access, Instant::now() + Duration::from_secs(life)));
    }
    Ok(DevicePoll::Signed(
        json!({"client_id": client_id, "client_secret": client_secret, "refresh_token": refresh}).to_string(),
    ))
}

pub(super) async fn torrent_add(secret: &str, magnet: &str, options: &EngineOptions) -> Result<String, EngineError> {
    let v = post(
        secret,
        "/torrents/addMagnet",
        &[("magnet", magnet.to_string())],
        options,
    )
    .await?;
    str_of(&v, "id").ok_or_else(|| problem(S, DownloadErrorKind::Other, "the torrent was not taken", false))
}

pub(super) async fn torrent_state(
    secret: &str,
    id: &str,
    options: &EngineOptions,
) -> Result<RemoteTorrent, EngineError> {
    let v = get(secret, &format!("/torrents/info/{id}"), options).await?;
    let status = str_of(&v, "status").unwrap_or_default();
    let progress = v.get("progress").and_then(Value::as_f64).unwrap_or(0.0) as f32 / 100.0;
    match status.as_str() {
        "waiting_files_selection" => {
            // Every file: the whole torrent comes down.
            post(
                secret,
                &format!("/torrents/selectFiles/{id}"),
                &[("files", "all".to_string())],
                options,
            )
            .await?;
            Ok(RemoteTorrent::default())
        }
        "downloaded" => {
            let links: Vec<String> = v
                .get("links")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                .unwrap_or_default();
            let selected: Vec<&Value> = v
                .get("files")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter(|f| i64_of(f, "selected") == Some(1)).collect())
                .unwrap_or_default();
            // One link per selected file, in order (a single link when the service packed them in one archive).
            let files = if links.len() == selected.len() {
                selected
                    .iter()
                    .zip(&links)
                    .map(|(f, l)| RemoteFile {
                        path: str_of(f, "path")
                            .unwrap_or_default()
                            .trim_start_matches('/')
                            .to_string(),
                        size: u64_of(f, "bytes"),
                        locator: l.clone(),
                    })
                    .collect()
            } else {
                links
                    .iter()
                    .map(|l| RemoteFile {
                        path: String::new(),
                        size: None,
                        locator: l.clone(),
                    })
                    .collect()
            };
            Ok(RemoteTorrent {
                progress: 1.0,
                ready: true,
                error: None,
                files,
            })
        }
        "magnet_error" | "error" | "virus" | "dead" => Ok(RemoteTorrent {
            error: Some(match status.as_str() {
                "virus" => "the service found a virus in it".into(),
                "dead" => "no peers have it".into(),
                _ => "the service could not get the torrent".into(),
            }),
            ..RemoteTorrent::default()
        }),
        _ => Ok(RemoteTorrent {
            progress,
            ..RemoteTorrent::default()
        }),
    }
}

pub(super) async fn torrent_delete(secret: &str, id: &str, options: &EngineOptions) -> Result<(), EngineError> {
    let t = bearer(secret, options).await?;
    call(
        S,
        options,
        &format!("/rest/1.0/torrents/delete/{id}"),
        Some(&t),
        Body::Delete,
    )
    .await?;
    Ok(())
}
