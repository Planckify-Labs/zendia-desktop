// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! AllDebrid (`api.alldebrid.com`, API v4): an API key in the `Authorization` header, every request named by the
//! `agent` parameter, sign-in by a PIN typed on its page, and links it needs a while to prepare ("delayed").

use super::{
    Backoff, Body, DeviceCode, DevicePoll, RemoteFile, RemoteTorrent, Service, Unlocked, call, i64_of, problem, str_of,
    u64_of,
};
use crate::EngineOptions;
use crate::error::EngineError;
use serde_json::Value;
use std::time::Duration;
use zendia_download_protocol::DownloadErrorKind;

const S: Service = Service::AllDebrid;
const AGENT: &str = "zendia";

fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// AllDebrid's `{status: "error", error: {code, message}}`, worded for the person.
fn error(v: &Value) -> EngineError {
    let e = v.get("error").cloned().unwrap_or(Value::Null);
    let code = str_of(&e, "code").unwrap_or_default();
    let (kind, what, retry) = match code.as_str() {
        c if c.starts_with("AUTH_") => (
            DownloadErrorKind::AuthRequired,
            "sign in again (the key was refused)",
            false,
        ),
        "LINK_HOST_NOT_SUPPORTED" => (DownloadErrorKind::Other, "this host is not supported", false),
        "LINK_DOWN" | "LINK_NOT_FOUND" => (DownloadErrorKind::NotFound, "the file is gone from the host", false),
        "LINK_HOST_UNAVAILABLE" | "LINK_TEMPORARY_UNAVAILABLE" | "LINK_HOST_FULL" => (
            DownloadErrorKind::Network,
            "the host is down for now; trying again later",
            true,
        ),
        "MUST_BE_PREMIUM" | "FREE_TRIAL_LIMIT_REACHED" => (DownloadErrorKind::Forbidden, "premium needed", false),
        "LINK_HOST_LIMIT_REACHED" | "LINK_TOO_MANY_DOWNLOADS" => (
            DownloadErrorKind::Refused,
            "the account's limit for this host is reached for now",
            true,
        ),
        "MAGNET_NO_SERVER" | "MAGNET_MUST_BE_PREMIUM" => {
            (DownloadErrorKind::Forbidden, "premium needed for torrents", false)
        }
        _ => {
            return problem(
                S,
                DownloadErrorKind::Other,
                &str_of(&e, "message").unwrap_or_else(|| "unexpected answer".into()),
                false,
            );
        }
    };
    problem(S, kind, what, retry)
}

async fn get(key: Option<&str>, path: &str, query: &str, options: &EngineOptions) -> Result<Value, EngineError> {
    let sep = if query.is_empty() { "" } else { "&" };
    let (_, v) = call(
        S,
        options,
        &format!("{path}?agent={AGENT}{sep}{query}"),
        key,
        Body::None,
    )
    .await?;
    if str_of(&v, "status").as_deref() != Some("success") {
        return Err(error(&v));
    }
    Ok(v.get("data").cloned().unwrap_or(Value::Null))
}

pub(super) async fn account(key: &str, options: &EngineOptions) -> Result<super::AccountInfo, EngineError> {
    let d = get(Some(key), "/v4/user", "", options).await?;
    let u = d.get("user").cloned().unwrap_or(Value::Null);
    let until = i64_of(&u, "premiumUntil").filter(|t| *t > 0);
    Ok(super::AccountInfo {
        name: str_of(&u, "username").unwrap_or_default(),
        premium: u.get("isPremium").and_then(Value::as_bool),
        premium_until: until,
        traffic_left: None,
    })
}

pub(super) async fn hosts(key: &str, options: &EngineOptions) -> Result<Vec<String>, EngineError> {
    let d = get(Some(key), "/v4/user/hosts", "", options).await?;
    let mut out = Vec::new();
    if let Some(map) = d.get("hosts").and_then(Value::as_object) {
        for h in map.values() {
            if let Some(domains) = h.get("domains").and_then(Value::as_array) {
                out.extend(domains.iter().filter_map(|x| x.as_str().map(str::to_string)));
            }
        }
    }
    Ok(out)
}

pub(super) async fn unlock(
    key: &str,
    link: &str,
    options: &EngineOptions,
    waiting: &(dyn Fn(String) + Send + Sync),
) -> Result<Unlocked, EngineError> {
    let d = get(Some(key), "/v4/link/unlock", &format!("link={}", enc(link)), options).await?;
    let mut url = str_of(&d, "link").filter(|l| !l.is_empty());
    // A link it needs a while to prepare: asked again until it is ready, up to 10 minutes.
    if url.is_none()
        && let Some(id) = str_of(&d, "delayed")
    {
        let mut backoff = Backoff::new(Duration::from_secs(600));
        loop {
            let s = get(Some(key), "/v4/link/delayed", &format!("id={}", enc(&id)), options).await?;
            match i64_of(&s, "status") {
                Some(2) => {
                    url = str_of(&s, "link");
                    break;
                }
                Some(3) => {
                    return Err(problem(
                        S,
                        DownloadErrorKind::Other,
                        "could not prepare the link",
                        false,
                    ));
                }
                _ => {}
            }
            waiting(format!(
                "AllDebrid is preparing the link{}",
                i64_of(&s, "time_left")
                    .map(|t| format!(" (about {t} s)"))
                    .unwrap_or_default()
            ));
            if !backoff.wait().await {
                return Err(problem(
                    S,
                    DownloadErrorKind::Timeout,
                    "the link was not ready within 10 minutes",
                    true,
                ));
            }
        }
    }
    let url = url.ok_or_else(|| problem(S, DownloadErrorKind::Other, "no link came back", true))?;
    Ok(Unlocked {
        filename: str_of(&d, "filename"),
        size: u64_of(&d, "filesize"),
        url,
    })
}

pub(super) async fn device_start(options: &EngineOptions) -> Result<DeviceCode, EngineError> {
    let d = get(None, "/v4.1/pin/get", "", options).await?;
    let pin = str_of(&d, "pin").unwrap_or_default();
    let check = str_of(&d, "check").unwrap_or_default();
    Ok(DeviceCode {
        // Its page already carries the PIN.
        verification_url: str_of(&d, "user_url").unwrap_or_else(|| format!("https://alldebrid.com/pin/?pin={pin}")),
        user_code: pin.clone(),
        poll: format!("{check}\n{pin}"),
        interval_secs: 5,
        expires_in_secs: u64_of(&d, "expires_in").unwrap_or(600),
    })
}

pub(super) async fn device_poll(code: &DeviceCode, options: &EngineOptions) -> Result<DevicePoll, EngineError> {
    let (check, pin) = code.poll.split_once('\n').unwrap_or((&code.poll, ""));
    let d = match get(
        None,
        "/v4/pin/check",
        &format!("check={}&pin={}", enc(check), enc(pin)),
        options,
    )
    .await
    {
        Ok(d) => d,
        Err(e) if e.message.contains("unexpected") => return Ok(DevicePoll::Expired),
        Err(e) => return Err(e),
    };
    if d.get("activated").and_then(Value::as_bool) == Some(true)
        && let Some(key) = str_of(&d, "apikey")
    {
        return Ok(DevicePoll::Signed(key));
    }
    Ok(if u64_of(&d, "expires_in") == Some(0) {
        DevicePoll::Expired
    } else {
        DevicePoll::Pending
    })
}

pub(super) async fn torrent_add(key: &str, magnet: &str, options: &EngineOptions) -> Result<String, EngineError> {
    let d = get(
        Some(key),
        "/v4/magnet/upload",
        &format!("magnets[]={}", enc(magnet)),
        options,
    )
    .await?;
    let m = d
        .get("magnets")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .cloned()
        .unwrap_or(Value::Null);
    if m.get("error").is_some() {
        return Err(error(&m));
    }
    str_of(&m, "id").ok_or_else(|| problem(S, DownloadErrorKind::Other, "the torrent was not taken", false))
}

/// Files of a magnet's file tree (`n` name, `s` size, `l` link, `e` entries of a folder).
fn walk(nodes: &[Value], prefix: &str, out: &mut Vec<RemoteFile>) {
    for n in nodes {
        let name = str_of(n, "n").or_else(|| str_of(n, "filename")).unwrap_or_default();
        let path = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        if let Some(children) = n.get("e").and_then(Value::as_array) {
            walk(children, &path, out);
        } else if let Some(link) = str_of(n, "l").or_else(|| str_of(n, "link")) {
            out.push(RemoteFile {
                path,
                size: u64_of(n, "s").or_else(|| u64_of(n, "size")),
                locator: link,
            });
        }
    }
}

pub(super) async fn torrent_state(key: &str, id: &str, options: &EngineOptions) -> Result<RemoteTorrent, EngineError> {
    let d = get(Some(key), "/v4.1/magnet/status", &format!("id={}", enc(id)), options).await?;
    let m = match d.get("magnets") {
        Some(Value::Array(a)) => a.first().cloned().unwrap_or(Value::Null),
        Some(v) => v.clone(),
        None => Value::Null,
    };
    let code = i64_of(&m, "statusCode").unwrap_or(0);
    if code >= 5 {
        return Ok(RemoteTorrent {
            error: Some(str_of(&m, "status").unwrap_or_else(|| "the service could not get the torrent".into())),
            ..RemoteTorrent::default()
        });
    }
    if code == 4 {
        let mut files = Vec::new();
        if let Some(links) = m.get("links").and_then(Value::as_array) {
            walk(links, "", &mut files);
        }
        if files.is_empty() {
            let f = get(Some(key), "/v4/magnet/files", &format!("id[]={}", enc(id)), options).await?;
            if let Some(entry) = f.get("magnets").and_then(Value::as_array).and_then(|a| a.first())
                && let Some(tree) = entry.get("files").and_then(Value::as_array)
            {
                walk(tree, "", &mut files);
            }
        }
        return Ok(RemoteTorrent {
            progress: 1.0,
            ready: true,
            error: None,
            files,
        });
    }
    let (done, size) = (u64_of(&m, "downloaded").unwrap_or(0), u64_of(&m, "size").unwrap_or(0));
    Ok(RemoteTorrent {
        progress: if size > 0 { done as f32 / size as f32 } else { 0.0 },
        ..RemoteTorrent::default()
    })
}

pub(super) async fn torrent_delete(key: &str, id: &str, options: &EngineOptions) -> Result<(), EngineError> {
    get(Some(key), "/v4/magnet/delete", &format!("id={}", enc(id)), options)
        .await
        .map(|_| ())
}
