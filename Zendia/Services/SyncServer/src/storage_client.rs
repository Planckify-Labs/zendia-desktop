/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Firefox Sync 1.5 TokenServer and Storage HTTP client (`info/collections`, `meta/global`, `crypto/keys`, BSO GET and
//! batch POST) authenticated with Hawk and encrypted with AES-256-CBC + HMAC-SHA256.

use crate::crypto::{EncryptedBsoPayload, HawkCredentials, KeyBundle, random_sync_guid};
use crate::engine::{CollectionRequest, IncomingBso, OutgoingBso, ServerTimestamp};
use anyhow::{Context, Result, anyhow, bail};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use url::Url;

pub const SYNC_STORAGE_VERSION: u32 = 5;
const MAX_BATCH_RECORDS: usize = 100;
const MAX_COLLECTION_PAGES: usize = 50;

/// Token returned by Mozilla's TokenServer (`GET /1.0/sync/1.5`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SyncStorageToken {
    pub id: String,
    pub key: String,
    pub api_endpoint: String,
    #[serde(default)]
    pub uid: u64,
    #[serde(default = "default_token_duration")]
    pub duration: u64,
    #[serde(default)]
    pub hashed_fxa_uid: String,
    #[serde(default)]
    pub obtained_at_secs: u64,
}

fn default_token_duration() -> u64 {
    300
}

impl SyncStorageToken {
    /// Firefox caches tokens until 80% of their advertised duration (`SyncAuthManager._fetchTokenUsingOAuth`).
    pub fn is_valid(&self, now_secs: u64) -> bool {
        let usable = (self.duration as f64 * 0.8) as u64;
        now_secs < self.obtained_at_secs.saturating_add(usable)
    }
}

/// Decoded `meta/global` record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MetaGlobalRecord {
    #[serde(rename = "syncID")]
    pub sync_id: String,
    #[serde(rename = "storageVersion")]
    pub storage_version: u32,
    #[serde(default)]
    pub engines: HashMap<String, MetaGlobalEngine>,
    #[serde(default)]
    pub declined: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetaGlobalEngine {
    pub version: u32,
    #[serde(rename = "syncID")]
    pub sync_id: String,
}

/// Decrypted `crypto/keys` collection keys (`default` + per-collection overrides).
#[derive(Clone, Debug)]
pub struct CollectionKeys {
    pub default_key: KeyBundle,
    pub collections: HashMap<String, KeyBundle>,
}

impl CollectionKeys {
    pub fn new_random() -> Result<Self> {
        Ok(Self {
            default_key: KeyBundle::new_random()?,
            collections: HashMap::new(),
        })
    }

    pub fn key_for(&self, collection: &str) -> &KeyBundle {
        self.collections.get(collection).unwrap_or(&self.default_key)
    }

    pub fn to_cleartext_json(&self) -> serde_json::Value {
        let mut colls = serde_json::Map::new();
        for (name, kb) in &self.collections {
            colls.insert(name.clone(), serde_json::json!(kb.to_base64_pair()));
        }
        serde_json::json!({
            "id": "keys",
            "collection": "crypto",
            "default": self.default_key.to_base64_pair(),
            "collections": colls,
        })
    }

    pub fn from_cleartext_json(val: &serde_json::Value) -> Result<Self> {
        let default_arr = val
            .get("default")
            .and_then(|v| v.as_array())
            .filter(|a| a.len() == 2)
            .ok_or_else(|| anyhow!("crypto/keys missing 2-element default key array"))?;
        let enc = default_arr[0]
            .as_str()
            .ok_or_else(|| anyhow!("invalid default enc key"))?;
        let hmac = default_arr[1]
            .as_str()
            .ok_or_else(|| anyhow!("invalid default hmac key"))?;
        let default_key = KeyBundle::from_base64_pair(enc, hmac)?;

        let mut collections = HashMap::new();
        if let Some(obj) = val.get("collections").and_then(|v| v.as_object()) {
            for (name, arr) in obj {
                if let Some(pair) = arr.as_array().filter(|a| a.len() == 2)
                    && let (Some(e), Some(h)) = (pair[0].as_str(), pair[1].as_str())
                    && let Ok(kb) = KeyBundle::from_base64_pair(e, h)
                {
                    collections.insert(name.clone(), kb);
                }
            }
        }
        Ok(Self {
            default_key,
            collections,
        })
    }
}

/// Wire representation of one Sync 1.5 BSO returned by the storage server.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WireBso {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sortindex: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl: Option<u32>,
    pub payload: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PostResponse {
    pub modified: f64,
    #[serde(default)]
    pub success: Vec<String>,
    #[serde(default)]
    pub failed: HashMap<String, serde_json::Value>,
}

/// Error variants distinguished by the Sync orchestrator for backoff and re-authentication.
#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("sync storage authentication rejected (401)")]
    Unauthorized,
    #[error("sync storage precondition failed (412)")]
    PreconditionFailed,
    #[error("sync storage backoff requested ({seconds}s)")]
    Backoff { seconds: u64 },
    #[error("{0}")]
    Other(#[from] anyhow::Error),
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs()
}

/// Fetches a Sync 1.5 storage token from TokenServer (`Authorization: Bearer` + `X-KeyId`).
pub async fn fetch_sync_token(
    http: &reqwest::Client,
    token_server_url: &str,
    oauth_access_token: &str,
    oldsync_kid: &str,
    storage_url_override: Option<&str>,
) -> Result<SyncStorageToken, StorageError> {
    let resp = http
        .get(token_server_url)
        .header("Accept", "application/json")
        .header("Authorization", format!("Bearer {oauth_access_token}"))
        .header("X-KeyId", oldsync_kid)
        .send()
        .await
        .map_err(|e| StorageError::Other(anyhow!("TokenServer request failed: {e}")))?;

    if let Some(secs) = parse_backoff_secs(resp.headers())
        && resp.status() == StatusCode::SERVICE_UNAVAILABLE
    {
        return Err(StorageError::Backoff { seconds: secs });
    }
    if resp.status() == StatusCode::UNAUTHORIZED {
        return Err(StorageError::Unauthorized);
    }
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(StorageError::Other(anyhow!("TokenServer returned {status}: {body}")));
    }
    let body = resp
        .bytes()
        .await
        .map_err(|e| StorageError::Other(anyhow!("read TokenServer body: {e}")))?;
    let mut token: SyncStorageToken =
        serde_json::from_slice(&body).map_err(|e| StorageError::Other(anyhow!("invalid TokenServer JSON: {e}")))?;
    token.obtained_at_secs = now_unix_secs();
    if let Some(override_url) = storage_url_override {
        token.api_endpoint = override_url.trim_end_matches('/').to_string();
    } else {
        token.api_endpoint = token.api_endpoint.trim_end_matches('/').to_string();
    }
    Ok(token)
}

/// Authenticated Sync 1.5 storage client bound to one `SyncStorageToken`.
pub struct SyncStorageClient<'a> {
    http: &'a reqwest::Client,
    endpoint: String,
    hawk: HawkCredentials,
    clock_offset_secs: i64,
    pub server_backoff_secs: Option<u64>,
}

impl<'a> SyncStorageClient<'a> {
    pub fn new(http: &'a reqwest::Client, token: &SyncStorageToken) -> Self {
        Self {
            http,
            endpoint: token.api_endpoint.trim_end_matches('/').to_string(),
            hawk: HawkCredentials::from_ascii_key(&token.id, token.key.as_bytes()),
            clock_offset_secs: 0,
            server_backoff_secs: None,
        }
    }

    fn url(&self, path: &str) -> Result<Url> {
        let full = format!("{}/{}", self.endpoint, path.trim_start_matches('/'));
        Url::parse(&full).with_context(|| format!("invalid sync storage URL: {full}"))
    }

    async fn send_hawk(
        &mut self,
        method: reqwest::Method,
        url: Url,
        body: Option<Vec<u8>>,
        if_unmodified_since: Option<ServerTimestamp>,
    ) -> Result<reqwest::Response, StorageError> {
        for attempt in 0..2 {
            let local_now = now_unix_secs() as i64;
            let ts = (local_now + self.clock_offset_secs).max(0) as u64;
            // Firefox Desktop (`sync_auth.sys.mjs`) and `sync15` do not include a Hawk payload hash on Sync 1.5 storage writes.
            let auth = self
                .hawk
                .authorization_header(method.as_str(), &url, None, ts, None)
                .map_err(StorageError::Other)?;

            let mut req = self
                .http
                .request(method.clone(), url.clone())
                .header("Accept", "application/json")
                .header("User-Agent", crate::fxa::firefox_sync_user_agent())
                .header("Authorization", auth);
            if let Some(ius) = if_unmodified_since {
                req = req.header("X-If-Unmodified-Since", format!("{:.2}", ius.as_float_seconds()));
            }
            if let Some(bytes) = &body {
                req = req.header("Content-Type", "application/json").body(bytes.clone());
            }
            let resp = req
                .send()
                .await
                .map_err(|e| StorageError::Other(anyhow!("Sync storage HTTP error: {e}")))?;

            let mut adjusted_clock = false;
            if let Some(server_ts) = parse_weave_timestamp(&resp) {
                let offset = server_ts.as_float_seconds().round() as i64 - local_now;
                if (offset - self.clock_offset_secs).abs() > 5 {
                    self.clock_offset_secs = offset;
                    adjusted_clock = true;
                }
            }
            if let Some(backoff) = parse_backoff_secs(resp.headers()) {
                self.server_backoff_secs = Some(backoff);
            }
            if resp.status() == StatusCode::UNAUTHORIZED && attempt == 0 && adjusted_clock {
                continue;
            }
            return match resp.status() {
                StatusCode::UNAUTHORIZED => Err(StorageError::Unauthorized),
                StatusCode::PRECONDITION_FAILED => Err(StorageError::PreconditionFailed),
                StatusCode::SERVICE_UNAVAILABLE | StatusCode::TOO_MANY_REQUESTS => Err(StorageError::Backoff {
                    seconds: self.server_backoff_secs.unwrap_or(900),
                }),
                _ => Ok(resp),
            };
        }
        Err(StorageError::Unauthorized)
    }

    /// `GET /info/collections` -> map of collection name to latest `ServerTimestamp`.
    pub async fn get_info_collections(&mut self) -> Result<HashMap<String, ServerTimestamp>, StorageError> {
        let url = self.url("info/collections").map_err(StorageError::Other)?;
        let resp = self.send_hawk(reqwest::Method::GET, url, None, None).await?;
        if resp.status() == StatusCode::NOT_FOUND {
            return Ok(HashMap::new());
        }
        if !resp.status().is_success() {
            return Err(StorageError::Other(anyhow!(
                "info/collections returned {}",
                resp.status()
            )));
        }
        let body = resp
            .bytes()
            .await
            .map_err(|e| StorageError::Other(anyhow!("read info/collections: {e}")))?;
        let raw: HashMap<String, f64> =
            serde_json::from_slice(&body).map_err(|e| StorageError::Other(anyhow!("parse info/collections: {e}")))?;
        Ok(raw
            .into_iter()
            .map(|(k, v)| (k, ServerTimestamp::from_float_seconds(v)))
            .collect())
    }

    /// `GET /storage/meta/global` (unencrypted JSON payload inside a BSO envelope).
    pub async fn get_meta_global(&mut self) -> Result<Option<(MetaGlobalRecord, ServerTimestamp)>, StorageError> {
        let url = self.url("storage/meta/global").map_err(StorageError::Other)?;
        let resp = self.send_hawk(reqwest::Method::GET, url, None, None).await?;
        if resp.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !resp.status().is_success() {
            return Err(StorageError::Other(anyhow!("meta/global returned {}", resp.status())));
        }
        let body = resp
            .bytes()
            .await
            .map_err(|e| StorageError::Other(anyhow!("read meta/global: {e}")))?;
        let bso: WireBso =
            serde_json::from_slice(&body).map_err(|e| StorageError::Other(anyhow!("parse meta/global BSO: {e}")))?;
        let modified = ServerTimestamp::from_float_seconds(bso.modified.unwrap_or(0.0));
        let meta: MetaGlobalRecord = serde_json::from_str(&bso.payload)
            .map_err(|e| StorageError::Other(anyhow!("parse meta/global payload: {e}")))?;
        Ok(Some((meta, modified)))
    }

    /// `PUT /storage/meta/global`
    pub async fn put_meta_global(&mut self, meta: &MetaGlobalRecord) -> Result<ServerTimestamp, StorageError> {
        let url = self.url("storage/meta/global").map_err(StorageError::Other)?;
        let bso = WireBso {
            id: "global".to_string(),
            modified: None,
            sortindex: None,
            ttl: None,
            payload: serde_json::to_string(meta).map_err(|e| StorageError::Other(e.into()))?,
        };
        let body = serde_json::to_vec(&bso).map_err(|e| StorageError::Other(e.into()))?;
        let resp = self.send_hawk(reqwest::Method::PUT, url, Some(body), None).await?;
        if !resp.status().is_success() {
            return Err(StorageError::Other(anyhow!(
                "PUT meta/global returned {}",
                resp.status()
            )));
        }
        let ts =
            parse_weave_timestamp(&resp).unwrap_or_else(|| ServerTimestamp::from_float_seconds(now_unix_secs() as f64));
        Ok(ts)
    }

    /// Fetches and decrypts `storage/crypto/keys` using the account's `oldsync` `KeyBundle`; initializes fresh keys
    /// on 404.
    pub async fn fetch_or_create_collection_keys(
        &mut self,
        oldsync_key: &KeyBundle,
    ) -> Result<CollectionKeys, StorageError> {
        let url = self.url("storage/crypto/keys").map_err(StorageError::Other)?;
        let resp = self.send_hawk(reqwest::Method::GET, url.clone(), None, None).await?;
        if resp.status() == StatusCode::NOT_FOUND {
            let fresh = CollectionKeys::new_random().map_err(StorageError::Other)?;
            let cleartext =
                serde_json::to_string(&fresh.to_cleartext_json()).map_err(|e| StorageError::Other(e.into()))?;
            let enc = oldsync_key.encrypt_cleartext(&cleartext).map_err(StorageError::Other)?;
            let bso = WireBso {
                id: "keys".to_string(),
                modified: None,
                sortindex: None,
                ttl: None,
                payload: serde_json::to_string(&enc).map_err(|e| StorageError::Other(e.into()))?,
            };
            let body = serde_json::to_vec(&bso).map_err(|e| StorageError::Other(e.into()))?;
            let put_resp = self.send_hawk(reqwest::Method::PUT, url, Some(body), None).await?;
            if !put_resp.status().is_success() {
                return Err(StorageError::Other(anyhow!(
                    "PUT crypto/keys returned {}",
                    put_resp.status()
                )));
            }
            return Ok(fresh);
        }
        if !resp.status().is_success() {
            return Err(StorageError::Other(anyhow!(
                "GET crypto/keys returned {}",
                resp.status()
            )));
        }
        let body = resp
            .bytes()
            .await
            .map_err(|e| StorageError::Other(anyhow!("read crypto/keys: {e}")))?;
        let bso: WireBso =
            serde_json::from_slice(&body).map_err(|e| StorageError::Other(anyhow!("parse crypto/keys BSO: {e}")))?;
        let enc: EncryptedBsoPayload = serde_json::from_str(&bso.payload)
            .map_err(|e| StorageError::Other(anyhow!("parse crypto/keys payload: {e}")))?;
        let cleartext = oldsync_key.decrypt_cleartext(&enc).map_err(StorageError::Other)?;
        let val: serde_json::Value = serde_json::from_str(&cleartext)
            .map_err(|e| StorageError::Other(anyhow!("parse crypto/keys cleartext: {e}")))?;
        CollectionKeys::from_cleartext_json(&val).map_err(StorageError::Other)
    }

    /// Downloads and decrypts records for `request` using `key`, following `X-Weave-Next-Offset` pagination.
    pub async fn fetch_collection(
        &mut self,
        request: &CollectionRequest,
        key: &KeyBundle,
    ) -> Result<(Vec<IncomingBso>, ServerTimestamp), StorageError> {
        let mut max_ts = ServerTimestamp::ZERO;
        let mut out = Vec::new();
        let mut offset: Option<String> = None;

        for _page in 0..MAX_COLLECTION_PAGES {
            let mut url = self
                .url(&format!("storage/{}", request.collection))
                .map_err(StorageError::Other)?;
            {
                let mut pairs = url.query_pairs_mut();
                if request.full {
                    pairs.append_pair("full", "1");
                }
                if let Some(newer) = request.newer {
                    pairs.append_pair("newer", &format!("{:.2}", newer.as_float_seconds()));
                }
                if let Some(limit) = request.limit {
                    pairs.append_pair("limit", &limit.to_string());
                }
                if let Some(off) = &offset {
                    pairs.append_pair("offset", off);
                }
            }
            let resp = self.send_hawk(reqwest::Method::GET, url, None, None).await?;
            if let Some(header_ts) = parse_weave_timestamp(&resp) {
                max_ts = max_ts.max(header_ts);
            }
            if resp.status() == StatusCode::NOT_FOUND {
                return Ok((
                    out,
                    if max_ts == ServerTimestamp::ZERO {
                        ServerTimestamp::from_float_seconds(now_unix_secs() as f64)
                    } else {
                        max_ts
                    },
                ));
            }
            if !resp.status().is_success() {
                return Err(StorageError::Other(anyhow!(
                    "GET storage/{} returned {}",
                    request.collection,
                    resp.status()
                )));
            }
            let next_offset = resp
                .headers()
                .get("X-Weave-Next-Offset")
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let body = resp
                .bytes()
                .await
                .map_err(|e| StorageError::Other(anyhow!("read collection {} BSOs: {e}", request.collection)))?;
            let wire_bsos: Vec<WireBso> = serde_json::from_slice(&body)
                .map_err(|e| StorageError::Other(anyhow!("parse collection {} BSOs: {e}", request.collection)))?;
            for wire in wire_bsos {
                let modified = ServerTimestamp::from_float_seconds(wire.modified.unwrap_or(0.0));
                if modified > max_ts {
                    max_ts = modified;
                }
                let enc: EncryptedBsoPayload = match serde_json::from_str(&wire.payload) {
                    Ok(p) => p,
                    Err(_) => continue,
                };
                let cleartext = match key.decrypt_cleartext(&enc) {
                    Ok(c) => c,
                    Err(_) => continue,
                };
                let payload: serde_json::Value = match serde_json::from_str(&cleartext) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                let deleted = payload.get("deleted").and_then(|v| v.as_bool()).unwrap_or(false);
                out.push(IncomingBso {
                    id: wire.id,
                    modified,
                    sortindex: wire.sortindex,
                    ttl: wire.ttl,
                    payload,
                    deleted,
                });
            }
            if let Some(limit) = request.limit
                && out.len() >= limit
            {
                break;
            }
            match next_offset {
                Some(next) => offset = Some(next),
                None => break,
            }
        }
        if max_ts == ServerTimestamp::ZERO {
            max_ts = ServerTimestamp::from_float_seconds(now_unix_secs() as f64);
        }
        Ok((out, max_ts))
    }

    /// Encrypts and uploads outgoing BSOs in batches (`POST /storage/<collection>`).
    pub async fn upload_collection(
        &mut self,
        collection: &str,
        outgoing: &[OutgoingBso],
        key: &KeyBundle,
        mut last_modified: Option<ServerTimestamp>,
    ) -> Result<(Vec<String>, ServerTimestamp), StorageError> {
        if outgoing.is_empty() {
            return Ok((
                Vec::new(),
                last_modified.unwrap_or_else(|| ServerTimestamp::from_float_seconds(now_unix_secs() as f64)),
            ));
        }
        let mut uploaded_ids = Vec::new();
        let mut latest_ts = last_modified.unwrap_or(ServerTimestamp::ZERO);

        for chunk in outgoing.chunks(MAX_BATCH_RECORDS) {
            let mut wire_batch = Vec::with_capacity(chunk.len());
            for item in chunk {
                let cleartext = serde_json::to_string(&item.payload).map_err(|e| StorageError::Other(e.into()))?;
                let enc = key.encrypt_cleartext(&cleartext).map_err(StorageError::Other)?;
                wire_batch.push(WireBso {
                    id: item.id.clone(),
                    modified: None,
                    sortindex: item.sortindex,
                    ttl: item.ttl,
                    payload: serde_json::to_string(&enc).map_err(|e| StorageError::Other(e.into()))?,
                });
            }
            let url = self
                .url(&format!("storage/{collection}"))
                .map_err(StorageError::Other)?;
            let body = serde_json::to_vec(&wire_batch).map_err(|e| StorageError::Other(e.into()))?;
            let resp = self
                .send_hawk(reqwest::Method::POST, url, Some(body), last_modified)
                .await?;
            if !resp.status().is_success() {
                let status = resp.status();
                let txt = resp.text().await.unwrap_or_default();
                return Err(StorageError::Other(anyhow!(
                    "POST storage/{collection} returned {status}: {txt}"
                )));
            }
            let resp_bytes = resp
                .bytes()
                .await
                .map_err(|e| StorageError::Other(anyhow!("read POST storage/{collection}: {e}")))?;
            let post_resp: PostResponse = serde_json::from_slice(&resp_bytes)
                .map_err(|e| StorageError::Other(anyhow!("parse POST storage/{collection}: {e}")))?;
            if !post_resp.failed.is_empty() {
                eprintln!(
                    "zendia-sync-server: {} records failed to upload to {collection}",
                    post_resp.failed.len()
                );
            }
            latest_ts = ServerTimestamp::from_float_seconds(post_resp.modified);
            last_modified = Some(latest_ts);
            uploaded_ids.extend(post_resp.success);
        }
        Ok((uploaded_ids, latest_ts))
    }
}

/// Creates a fresh `meta/global` record seeded with our enabled engines.
pub fn new_meta_global(engines: &[(&str, u32)], declined: Vec<String>) -> Result<MetaGlobalRecord> {
    let mut map = HashMap::new();
    for (name, version) in engines {
        map.insert(
            (*name).to_string(),
            MetaGlobalEngine {
                version: *version,
                sync_id: random_sync_guid()?,
            },
        );
    }
    Ok(MetaGlobalRecord {
        sync_id: random_sync_guid()?,
        storage_version: SYNC_STORAGE_VERSION,
        engines: map,
        declined,
    })
}

fn parse_weave_timestamp(resp: &reqwest::Response) -> Option<ServerTimestamp> {
    resp.headers()
        .get("X-Weave-Timestamp")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<f64>().ok())
        .map(ServerTimestamp::from_float_seconds)
}

fn parse_backoff_secs(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    let mut max_s: Option<u64> = None;
    for name in ["X-Weave-Backoff", "X-Backoff", "Retry-After"] {
        if let Some(val) = headers.get(name).and_then(|v| v.to_str().ok())
            && let Ok(secs) = val.trim().parse::<u64>()
        {
            max_s = Some(max_s.map_or(secs, |prev| prev.max(secs)));
        }
    }
    max_s
}

/// Validates a Sync 1.5 `oldsync` scoped key per `FxAccountsKeys.validScopedKeys`.
pub fn validate_oldsync_scoped_key(key: &serde_json::Value, expected_scope: &str) -> Result<(String, String)> {
    let scope = key.get("scope").and_then(|v| v.as_str()).unwrap_or_default();
    if scope != expected_scope {
        bail!("scoped key scope mismatch: {scope}");
    }
    let kty = key.get("kty").and_then(|v| v.as_str()).unwrap_or_default();
    if kty != "oct" {
        bail!("scoped key kty must be 'oct', got {kty}");
    }
    let kid = key
        .get("kid")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("scoped key missing kid"))?;
    let (ts_str, fp) = kid
        .split_once('-')
        .ok_or_else(|| anyhow!("scoped key kid missing '-': {kid}"))?;
    let ts: u64 = ts_str.parse().context("scoped key kid timestamp not numeric")?;
    if ts == 0 || fp.is_empty() {
        bail!("invalid scoped key kid: {kid}");
    }
    let k = key
        .get("k")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("scoped key missing k"))?;
    // Verify k decodes to 64 bytes.
    let _ = KeyBundle::from_ksync_base64url(k)?;
    Ok((kid.to_string(), k.to_string()))
}
