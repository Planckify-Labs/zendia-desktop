// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! TorBox (`api.torbox.app/v1/api`): the API key as a bearer token; sign-in by a code typed on its page (device
//! flow); file-host links as web downloads it fetches first ("40% at TorBox"), then a direct link per file; torrents
//! alike. Its download-link requests take the key as `token` in the address, as its API asks.
//!
//! From TorBox's public documentation: the device flow, torrents, errors and limits. The web-download and hoster
//! answers did not render in its documentation and follow the torrent endpoints' shapes: not confirmed live.

use super::{
    Backoff, Body, DeviceCode, DevicePoll, RemoteFile, RemoteTorrent, Service, Unlocked, call, name_from_url, problem,
    str_of, u64_of,
};
use crate::EngineOptions;
use crate::error::EngineError;
use serde_json::{Value, json};
use std::time::Duration;
use zendia_download_protocol::DownloadErrorKind;

const S: Service = Service::TorBox;

fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// TorBox's `{success: false, error: CODE, detail}`, worded for the person.
fn error(v: &Value, status: u16) -> EngineError {
    let code = str_of(v, "error").unwrap_or_default();
    let (kind, what, retry) = match code.as_str() {
        "NO_AUTH" | "BAD_TOKEN" | "AUTH_ERROR" => (
            DownloadErrorKind::AuthRequired,
            "sign in again (the key was refused)",
            false,
        ),
        "UNSUPPORTED_SITE" => (DownloadErrorKind::Other, "this host is not supported", false),
        "RATE_LIMIT_EXCEEDED" => (
            DownloadErrorKind::Refused,
            "asked too often; try again in a minute",
            true,
        ),
        "ACTIVE_LIMIT" | "DOWNLOAD_LIMIT_REACHED" | "DAILY_BANDWIDTH_LIMIT_EXCEEDED" | "MONTHLY_LIMIT" => (
            DownloadErrorKind::Refused,
            "the account's limit is reached for now",
            true,
        ),
        "PLAN_RESTRICTED_FEATURE" => (DownloadErrorKind::Forbidden, "premium needed", false),
        "ITEM_NOT_FOUND" | "DOWNLOAD_NOT_FOUND" => (DownloadErrorKind::NotFound, "not found on the account", false),
        _ => {
            return problem(
                S,
                if status == 401 {
                    DownloadErrorKind::AuthRequired
                } else {
                    DownloadErrorKind::Other
                },
                &str_of(v, "detail").unwrap_or_else(|| format!("unexpected answer (HTTP {status})")),
                status >= 500,
            );
        }
    };
    problem(S, kind, what, retry)
}

async fn req(key: Option<&str>, path: &str, body: Body<'_>, options: &EngineOptions) -> Result<Value, EngineError> {
    let (status, v) = call(S, options, &format!("/v1/api{path}"), key, body).await?;
    if status >= 400 || v.get("success").and_then(Value::as_bool) == Some(false) {
        return Err(error(&v, status));
    }
    Ok(v.get("data").cloned().unwrap_or(Value::Null))
}

pub(super) async fn account(key: &str, options: &EngineOptions) -> Result<super::AccountInfo, EngineError> {
    let d = req(Some(key), "/user/me", Body::None, options).await?;
    let plan = u64_of(&d, "plan").unwrap_or(0);
    Ok(super::AccountInfo {
        name: str_of(&d, "email").unwrap_or_default(),
        premium: Some(plan > 0),
        premium_until: None,
        traffic_left: None,
    })
}

pub(super) async fn hosts(key: &str, options: &EngineOptions) -> Result<Vec<String>, EngineError> {
    let d = req(Some(key), "/webdl/hosters", Body::None, options).await?;
    let mut out = Vec::new();
    for h in d.as_array().cloned().unwrap_or_default() {
        if let Some(domains) = h.get("domains").and_then(Value::as_array) {
            out.extend(domains.iter().filter_map(|x| x.as_str().map(str::to_string)));
        } else if let Some(d) = str_of(&h, "domain").or_else(|| str_of(&h, "url")) {
            out.push(
                d.trim_start_matches("https://")
                    .trim_start_matches("http://")
                    .trim_end_matches('/')
                    .to_string(),
            );
        }
    }
    Ok(out)
}

fn files_of(d: &Value) -> Vec<RemoteFile> {
    d.get("files")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|f| RemoteFile {
                    path: str_of(f, "name")
                        .or_else(|| str_of(f, "short_name"))
                        .unwrap_or_default(),
                    size: u64_of(f, "size"),
                    locator: str_of(f, "id").unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn finished(d: &Value) -> bool {
    d.get("download_finished").and_then(Value::as_bool) == Some(true)
        || matches!(
            str_of(d, "download_state").as_deref(),
            Some("completed" | "cached" | "uploading")
        )
}

fn first_of_list(d: Value) -> Value {
    match d {
        Value::Array(a) => a.into_iter().next().unwrap_or(Value::Null),
        v => v,
    }
}

pub(super) async fn unlock(
    key: &str,
    link: &str,
    options: &EngineOptions,
    waiting: &(dyn Fn(String) + Send + Sync),
) -> Result<Unlocked, EngineError> {
    let created = req(
        Some(key),
        "/webdl/createwebdownload",
        Body::Form(&[("link", link.to_string())]),
        options,
    )
    .await?;
    let id = str_of(&created, "webdownload_id")
        .or_else(|| str_of(&created, "id"))
        .ok_or_else(|| problem(S, DownloadErrorKind::Other, "the link was not taken", false))?;
    // TorBox fetches the file first (at once when it has it already): up to an hour.
    let mut backoff = Backoff::new(Duration::from_secs(3600));
    let item = loop {
        let d = first_of_list(
            req(
                Some(key),
                &format!("/webdl/mylist?id={id}&bypass_cache=true"),
                Body::None,
                options,
            )
            .await?,
        );
        if finished(&d) {
            break d;
        }
        let pct = d.get("progress").and_then(Value::as_f64).unwrap_or(0.0);
        waiting(format!("{:.0}% at TorBox", if pct <= 1.0 { pct * 100.0 } else { pct }));
        if !backoff.wait().await {
            return Err(problem(
                S,
                DownloadErrorKind::Timeout,
                "the file was not ready within an hour",
                true,
            ));
        }
    };
    let file = files_of(&item).into_iter().next();
    let file_id = file.as_ref().map(|f| f.locator.clone()).unwrap_or_default();
    let d = req(
        Some(key),
        &format!(
            "/webdl/requestdl?token={}&web_id={id}&file_id={}",
            enc(key),
            enc(&file_id)
        ),
        Body::None,
        options,
    )
    .await?;
    let url = d
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| problem(S, DownloadErrorKind::Other, "no link came back", true))?;
    Ok(Unlocked {
        filename: file
            .as_ref()
            .map(|f| f.path.clone())
            .filter(|n| !n.is_empty())
            .or_else(|| name_from_url(&url)),
        size: file.and_then(|f| f.size),
        url,
    })
}

pub(super) async fn device_start(options: &EngineOptions) -> Result<DeviceCode, EngineError> {
    let d = req(None, "/user/auth/device/start?app=Zendia", Body::None, options).await?;
    Ok(DeviceCode {
        user_code: str_of(&d, "code").unwrap_or_default(),
        verification_url: str_of(&d, "friendly_verification_url")
            .or_else(|| str_of(&d, "verification_url"))
            .unwrap_or_else(|| "https://tor.box/link".into()),
        poll: str_of(&d, "device_code").unwrap_or_default(),
        interval_secs: u64_of(&d, "interval").unwrap_or(5).max(3),
        expires_in_secs: 600,
    })
}

pub(super) async fn device_poll(code: &DeviceCode, options: &EngineOptions) -> Result<DevicePoll, EngineError> {
    let body = json!({ "device_code": code.poll });
    let (status, v) = call(S, options, "/v1/api/user/auth/device/token", None, Body::Json(&body)).await?;
    match str_of(&v, "error").as_deref() {
        Some("DEVICE_CODE_NOT_USED") => return Ok(DevicePoll::Pending),
        Some("DEVICE_CODE_USED") | Some("DEVICE_CODE_EXPIRED") => return Ok(DevicePoll::Expired),
        _ => {}
    }
    if status >= 400 {
        return Err(error(&v, status));
    }
    let d = v.get("data").cloned().unwrap_or(Value::Null);
    let key = d
        .as_str()
        .map(str::to_string)
        .or_else(|| str_of(&d, "access_token"))
        .or_else(|| str_of(&d, "api_key"))
        .or_else(|| str_of(&d, "token"));
    Ok(key.map(DevicePoll::Signed).unwrap_or(DevicePoll::Pending))
}

pub(super) async fn torrent_add(key: &str, magnet: &str, options: &EngineOptions) -> Result<String, EngineError> {
    let d = req(
        Some(key),
        "/torrents/createtorrent",
        Body::Form(&[("magnet", magnet.to_string())]),
        options,
    )
    .await?;
    str_of(&d, "torrent_id").ok_or_else(|| problem(S, DownloadErrorKind::Other, "the torrent was not taken", false))
}

pub(super) async fn torrent_state(key: &str, id: &str, options: &EngineOptions) -> Result<RemoteTorrent, EngineError> {
    let d = first_of_list(
        req(
            Some(key),
            &format!("/torrents/mylist?id={id}&bypass_cache=true"),
            Body::None,
            options,
        )
        .await?,
    );
    if matches!(str_of(&d, "download_state").as_deref(), Some(s) if s.starts_with("error") || s.contains("failed")) {
        return Ok(RemoteTorrent {
            error: Some("the service could not get the torrent".into()),
            ..RemoteTorrent::default()
        });
    }
    if finished(&d) {
        return Ok(RemoteTorrent {
            progress: 1.0,
            ready: true,
            error: None,
            files: files_of(&d),
        });
    }
    let pct = d.get("progress").and_then(Value::as_f64).unwrap_or(0.0) as f32;
    Ok(RemoteTorrent {
        progress: if pct > 1.0 { pct / 100.0 } else { pct },
        ..RemoteTorrent::default()
    })
}

pub(super) async fn torrent_file_link(
    key: &str,
    id: &str,
    file_id: &str,
    options: &EngineOptions,
) -> Result<String, EngineError> {
    let d = req(
        Some(key),
        &format!(
            "/torrents/requestdl?token={}&torrent_id={id}&file_id={}",
            enc(key),
            enc(file_id)
        ),
        Body::None,
        options,
    )
    .await?;
    d.as_str()
        .map(str::to_string)
        .ok_or_else(|| problem(S, DownloadErrorKind::Other, "no link came back", true))
}

pub(super) async fn torrent_delete(key: &str, id: &str, options: &EngineOptions) -> Result<(), EngineError> {
    let id_num: i64 = id.parse().unwrap_or(0);
    let body = json!({ "torrent_id": id_num, "operation": "delete" });
    req(Some(key), "/torrents/controltorrent", Body::Json(&body), options)
        .await
        .map(|_| ())
}
