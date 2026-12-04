// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Premiumize (`www.premiumize.me/api`): the API key from the person's Account page as a bearer token; links through
//! `transfer/directdl`; torrents as transfers whose finished files are listed in their folder (or the single item).
//! Errors come with HTTP 200 and `status: "error"`.

use super::{Body, RemoteFile, RemoteTorrent, Service, Unlocked, call, i64_of, name_from_url, problem, str_of, u64_of};
use crate::EngineOptions;
use crate::error::EngineError;
use serde_json::Value;
use zendia_download_protocol::DownloadErrorKind;

const S: Service = Service::Premiumize;

fn error(v: &Value) -> EngineError {
    let code = str_of(v, "code").unwrap_or_default();
    let message = str_of(v, "message").unwrap_or_else(|| "unexpected answer".into());
    let (kind, what, retry): (DownloadErrorKind, String, bool) = match code.as_str() {
        "authentication_failed" | "permission_denied" => (
            DownloadErrorKind::AuthRequired,
            "sign in again (the key was refused)".into(),
            false,
        ),
        "service_unsupported" => (DownloadErrorKind::Other, "this host is not supported".into(), false),
        "not_found" => (DownloadErrorKind::NotFound, "the file is gone".into(), false),
        "service_down" | "transient_error" => (
            DownloadErrorKind::Network,
            "the host is down for now; trying again later".into(),
            true,
        ),
        "service_limit_reached" | "account_limit_reached" | "rate_limit_reached" => (
            DownloadErrorKind::Refused,
            "the account's limit is reached for now".into(),
            true,
        ),
        _ => (DownloadErrorKind::Other, message, false),
    };
    problem(S, kind, &what, retry)
}

async fn get(key: &str, path: &str, options: &EngineOptions) -> Result<Value, EngineError> {
    let (_, v) = call(S, options, &format!("/api{path}"), Some(key), Body::None).await?;
    if str_of(&v, "status").as_deref() != Some("success") {
        return Err(error(&v));
    }
    Ok(v)
}

async fn post(key: &str, path: &str, fields: &[(&str, String)], options: &EngineOptions) -> Result<Value, EngineError> {
    let (_, v) = call(S, options, &format!("/api{path}"), Some(key), Body::Form(fields)).await?;
    if str_of(&v, "status").as_deref() != Some("success") {
        return Err(error(&v));
    }
    Ok(v)
}

pub(super) async fn account(key: &str, options: &EngineOptions) -> Result<super::AccountInfo, EngineError> {
    let v = get(key, "/account/info", options).await?;
    let until = i64_of(&v, "premium_until").filter(|t| *t > 0);
    Ok(super::AccountInfo {
        name: str_of(&v, "customer_id")
            .map(|c| format!("Customer {c}"))
            .unwrap_or_default(),
        premium: Some(until.is_some()),
        premium_until: until,
        traffic_left: None,
    })
}

pub(super) async fn hosts(key: &str, options: &EngineOptions) -> Result<Vec<String>, EngineError> {
    let v = get(key, "/services/list", options).await?;
    Ok(v.get("directdl")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default())
}

pub(super) async fn unlock(key: &str, link: &str, options: &EngineOptions) -> Result<Unlocked, EngineError> {
    let v = post(key, "/transfer/directdl", &[("src", link.to_string())], options).await?;
    let first = v
        .get("content")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .cloned()
        .unwrap_or(Value::Null);
    let url = str_of(&first, "link").ok_or_else(|| problem(S, DownloadErrorKind::Other, "no link came back", true))?;
    Ok(Unlocked {
        filename: str_of(&first, "path")
            .and_then(|p| p.rsplit('/').next().map(str::to_string))
            .filter(|n| !n.is_empty())
            .or_else(|| name_from_url(&url)),
        size: u64_of(&first, "size"),
        url,
    })
}

pub(super) async fn torrent_add(key: &str, magnet: &str, options: &EngineOptions) -> Result<String, EngineError> {
    let v = post(key, "/transfer/create", &[("src", magnet.to_string())], options).await?;
    str_of(&v, "id").ok_or_else(|| problem(S, DownloadErrorKind::Other, "the torrent was not taken", false))
}

fn walk_folder<'a>(
    key: &'a str,
    folder: String,
    prefix: String,
    options: &'a EngineOptions,
    out: &'a mut Vec<RemoteFile>,
    depth: u32,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), EngineError>> + Send + 'a>> {
    Box::pin(async move {
        if depth > 8 {
            return Ok(());
        }
        let v = get(
            key,
            &format!(
                "/folder/list?id={}",
                url::form_urlencoded::byte_serialize(folder.as_bytes()).collect::<String>()
            ),
            options,
        )
        .await?;
        for item in v.get("content").and_then(Value::as_array).cloned().unwrap_or_default() {
            let name = str_of(&item, "name").unwrap_or_default();
            let path = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            match str_of(&item, "type").as_deref() {
                Some("folder") => {
                    if let Some(id) = str_of(&item, "id") {
                        walk_folder(key, id, path, options, out, depth + 1).await?;
                    }
                }
                _ => {
                    if let Some(link) = str_of(&item, "link") {
                        out.push(RemoteFile {
                            path,
                            size: u64_of(&item, "size"),
                            locator: link,
                        });
                    }
                }
            }
        }
        Ok(())
    })
}

pub(super) async fn torrent_state(key: &str, id: &str, options: &EngineOptions) -> Result<RemoteTorrent, EngineError> {
    let v = get(key, "/transfer/list", options).await?;
    let t = v
        .get("transfers")
        .and_then(Value::as_array)
        .and_then(|a| a.iter().find(|t| str_of(t, "id").as_deref() == Some(id)))
        .cloned()
        .ok_or_else(|| {
            problem(
                S,
                DownloadErrorKind::NotFound,
                "the transfer is gone from the account",
                false,
            )
        })?;
    match str_of(&t, "status").as_deref() {
        Some("finished") | Some("seeding") => {
            let mut files = Vec::new();
            if let Some(file) = str_of(&t, "file_id") {
                let item = get(key, &format!("/item/details?id={file}"), options).await?;
                if let Some(link) = str_of(&item, "link") {
                    files.push(RemoteFile {
                        path: str_of(&item, "name").unwrap_or_default(),
                        size: u64_of(&item, "size"),
                        locator: link,
                    });
                }
            } else if let Some(folder) = str_of(&t, "folder_id") {
                walk_folder(key, folder, String::new(), options, &mut files, 0).await?;
            }
            Ok(RemoteTorrent {
                progress: 1.0,
                ready: true,
                error: None,
                files,
            })
        }
        Some("error") => Ok(RemoteTorrent {
            error: Some(
                str_of(&t, "message")
                    .filter(|m| !m.is_empty())
                    .unwrap_or_else(|| "the service could not get the torrent".into()),
            ),
            ..RemoteTorrent::default()
        }),
        _ => Ok(RemoteTorrent {
            progress: t.get("progress").and_then(Value::as_f64).unwrap_or(0.0) as f32,
            ..RemoteTorrent::default()
        }),
    }
}

pub(super) async fn torrent_delete(key: &str, id: &str, options: &EngineOptions) -> Result<(), EngineError> {
    post(key, "/transfer/delete", &[("id", id.to_string())], options)
        .await
        .map(|_| ())
}
