/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Firefox Accounts (FxA) client: OAuth + PKCE + `keys_jwk` flow, WebChannel protocol (`account_updates`), Profile
//! API with ETag caching, Device Registration v2, Send Tab (`open-uri`), and Close Tab (`close-uri/v1`).

use crate::crypto::{
    DeviceCommandKeyPair, EphemeralP256KeyPair, KeyBundle, derive_fxa_session_hawk, generate_pkce, random_bytes,
    sha256_base64,
};
use crate::storage_client::{now_unix_secs, validate_oldsync_scoped_key};
use anyhow::{Context, Result, anyhow, bail};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use url::Url;
use zendia_sync_protocol::{
    CMD_CLOSE_URI, CMD_OPEN_URI, FXA_CONTEXT_PARAM, ReceivedTab, SCOPE_OLD_SYNC, SCOPE_PROFILE, SyncDevice,
    SyncDeviceType, SyncEndpoints, SyncEnginesConfig, sanitize_device_name,
};

/// Standard Firefox Desktop User-Agent string used for FxA API requests (matching old Zendia's Firefox 160.0).
pub fn firefox_desktop_user_agent() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:160.0) Gecko/20100101 Firefox/160.0"
    }
    #[cfg(target_os = "macos")]
    {
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:160.0) Gecko/20100101 Firefox/160.0"
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        "Mozilla/5.0 (X11; Linux x86_64; rv:160.0) Gecko/20100101 Firefox/160.0"
    }
}

/// Firefox Sync 1.5 User-Agent string matching `services/sync/modules/util.sys.mjs` (`Utils.userAgent`).
pub fn firefox_sync_user_agent() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "Firefox/160.0 (Windows NT 10.0; Win64; x64) FxSync/1.162.0.20260101000000.desktop"
    }
    #[cfg(target_os = "macos")]
    {
        "Firefox/160.0 (Intel Mac OS X 10.15) FxSync/1.162.0.20260101000000.desktop"
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        "Firefox/160.0 (Linux x86_64) FxSync/1.162.0.20260101000000.desktop"
    }
}

/// OAuth access token TTL requested for Sync (`FxAccountsCommon.sys.mjs`: 6 hours).
pub const OAUTH_TOKEN_FOR_SYNC_TTL_SECS: u64 = 21_600;
/// Profile cache freshness threshold (2 minutes).
pub const PROFILE_FRESHNESS_SECS: u64 = 120;
/// Device list cache TTL (1 minute).
pub const DEVICES_FRESHNESS_SECS: u64 = 60;
/// Idle device filter window (21 days in milliseconds).
const FILTER_IDLE_DEVICES_MS: u64 = 21 * 24 * 60 * 60 * 1000;
/// Maximum incoming device command payload size (16 KiB).
const COMMAND_MAX_PAYLOAD_BYTES: usize = 16_384;

/// Active in-memory OAuth flow awaiting `fxaccounts:oauth_login` over WebChannel.
pub struct PendingOAuthFlow {
    pub state: String,
    pub code_verifier: String,
    pub ephemeral_key: EphemeralP256KeyPair,
}

/// Cached OAuth bearer token minted from `sessionToken`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CachedAccessToken {
    pub token: String,
    pub expires_at_secs: u64,
}

/// Non-secret account metadata saved in `<state_dir>/signedInUser.json`.
/// All secret tokens and keys live exclusively in the OS keyring via the UI broker (`SecretStore`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PersistedAccountMeta {
    pub version: u32,
    #[serde(default)]
    pub uid: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub auth_at: Option<u64>,
    #[serde(default)]
    pub sync_enabled: bool,
    #[serde(default)]
    pub needs_reauth: bool,
    #[serde(default)]
    pub has_ever_signed_in: bool,
    #[serde(default)]
    pub last_signed_in_uid_hash: Option<String>,
    #[serde(default)]
    pub last_signed_in_email_hash: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub avatar_data_url: Option<String>,
    #[serde(default = "default_true")]
    pub avatar_default: bool,
    #[serde(default)]
    pub profile_etag: Option<String>,
    #[serde(default)]
    pub profile_fetched_at: u64,
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub device_name: String,
    #[serde(default)]
    pub last_command_index: Option<u64>,
    /// The push subscription the device record carries (`pushCallback`, `pushPublicKey`, `pushAuthKey`).
    #[serde(default)]
    pub push_subscription: Option<DevicePushSubscription>,
    #[serde(default)]
    pub last_sync_unix: Option<u64>,
    #[serde(default)]
    pub engines: SyncEnginesConfig,
    #[serde(default)]
    pub requested_declined_engines: Vec<String>,
    #[serde(default)]
    pub requested_offered_engines: Vec<String>,
}

fn default_true() -> bool {
    true
}

/// Secret credentials held in memory and persisted ONLY in the OS keyring (`SecretStore`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AccountSecrets {
    pub session_token: Option<String>,
    pub oldsync_kid: Option<String>,
    /// 64-byte base64url unpadded `oldsync` `k` material.
    pub oldsync_k: Option<String>,
    pub send_tab_keys: Option<DeviceCommandKeyPair>,
    pub close_tab_keys: Option<DeviceCommandKeyPair>,
}

impl AccountSecrets {
    pub fn oldsync_key_bundle(&self) -> Result<KeyBundle> {
        let k = self
            .oldsync_k
            .as_deref()
            .ok_or_else(|| anyhow!("missing oldsync scoped key"))?;
        KeyBundle::from_ksync_base64url(k)
    }

    pub fn has_sync_key(&self) -> bool {
        self.oldsync_k.is_some() && self.oldsync_kid.is_some()
    }
}

/// Raw device record returned by `GET /v1/account/devices`.
#[derive(Clone, Debug, Deserialize)]
pub struct FxaDeviceRecord {
    pub id: String,
    pub name: String,
    #[serde(rename = "type", default)]
    pub device_type: String,
    #[serde(rename = "isCurrentDevice", default)]
    pub is_current_device: bool,
    #[serde(rename = "lastAccessTime", default)]
    pub last_access_time_ms: Option<u64>,
    #[serde(rename = "availableCommands", default)]
    pub available_commands: HashMap<String, String>,
}

impl FxaDeviceRecord {
    pub fn to_protocol_device(&self) -> SyncDevice {
        SyncDevice {
            id: self.id.clone(),
            name: self.name.clone(),
            device_type: SyncDeviceType::parse_fxa(&self.device_type),
            is_current_device: self.is_current_device,
            last_access_secs: self.last_access_time_ms.map(|ms| ms / 1000),
            send_tab_capable: self.available_commands.contains_key(CMD_OPEN_URI),
            close_tab_capable: self.available_commands.contains_key(CMD_CLOSE_URI),
        }
    }
}

/// Parameters generated when initiating a Phase 1 Firefox desktop OAuth + WebChannel flow.
#[derive(Clone, Debug, Serialize)]
pub struct OAuthFlowParams {
    pub client_id: String,
    pub action: String,
    pub response_type: String,
    pub access_type: String,
    pub scope: String,
    pub state: String,
    pub code_challenge: String,
    pub code_challenge_method: String,
    pub keys_jwk: String,
}

/// Begins a new PKCE + `keys_jwk` OAuth flow and returns `(PendingOAuthFlow, OAuthFlowParams, sign_in_url)`.
pub fn begin_oauth_flow(
    endpoints: &SyncEndpoints,
    entrypoint: &str,
    scopes: &[String],
    reauth_email: Option<&str>,
) -> Result<(PendingOAuthFlow, OAuthFlowParams, String)> {
    let scope_list: Vec<String> = if scopes.is_empty() {
        vec![SCOPE_OLD_SYNC.to_string(), SCOPE_PROFILE.to_string()]
    } else {
        scopes.to_vec()
    };
    let state = URL_SAFE_NO_PAD.encode(random_bytes::<16>()?);
    let (code_verifier, code_challenge) = generate_pkce()?;
    let ephemeral_key = EphemeralP256KeyPair::generate()?;
    let keys_jwk = ephemeral_key.keys_jwk_param()?;
    let scope_str = scope_list.join(" ");

    let params = OAuthFlowParams {
        client_id: endpoints.client_id.clone(),
        action: "email".to_string(),
        response_type: "code".to_string(),
        access_type: "offline".to_string(),
        scope: scope_str.clone(),
        state: state.clone(),
        code_challenge: code_challenge.clone(),
        code_challenge_method: "S256".to_string(),
        keys_jwk: keys_jwk.clone(),
    };

    let mut url = Url::parse(&endpoints.content_url).context("invalid FxA content_url")?;
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("context", FXA_CONTEXT_PARAM);
        q.append_pair("entrypoint", entrypoint);
        q.append_pair("service", "sync");
        q.append_pair("client_id", &params.client_id);
        q.append_pair("action", &params.action);
        q.append_pair("response_type", &params.response_type);
        q.append_pair("access_type", &params.access_type);
        q.append_pair("scope", &params.scope);
        q.append_pair("state", &params.state);
        q.append_pair("code_challenge", &params.code_challenge);
        q.append_pair("code_challenge_method", &params.code_challenge_method);
        q.append_pair("keys_jwk", &params.keys_jwk);
        if let Some(email) = reauth_email.filter(|e| !e.is_empty()) {
            q.append_pair("email", email);
        }
    }

    let flow = PendingOAuthFlow {
        state,
        code_verifier,
        ephemeral_key,
    };
    Ok((flow, params, url.to_string()))
}

/// Builds an authenticated FxA content URL (e.g. `settings`, `settings/clients`, `connect_another_device`).
pub fn build_fxa_content_url(endpoints: &SyncEndpoints, path: &str, uid: Option<&str>, email: Option<&str>) -> String {
    let base = endpoints.content_url.trim_end_matches('/');
    let full = format!("{base}/{}", path.trim_start_matches('/'));
    if let Ok(mut url) = Url::parse(&full) {
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("context", FXA_CONTEXT_PARAM);
            q.append_pair("service", "sync");
            if let Some(u) = uid.filter(|s| !s.is_empty()) {
                q.append_pair("uid", u);
            }
            if let Some(e) = email.filter(|s| !s.is_empty()) {
                q.append_pair("email", e);
            }
        }
        url.to_string()
    } else {
        full
    }
}

/// Checks if `can_link_account` requires a merge warning (`FxAccountsWebChannel.sys.mjs`).
pub fn needs_link_warning(meta: &PersistedAccountMeta, uid: Option<&str>, email: &str) -> bool {
    if let (Some(prev_uid_hash), Some(new_uid)) = (&meta.last_signed_in_uid_hash, uid.filter(|s| !s.is_empty())) {
        let new_hash = sha256_base64(new_uid.as_bytes());
        return prev_uid_hash != &new_hash;
    }
    if let Some(prev_email_hash) = &meta.last_signed_in_email_hash {
        let new_hash = sha256_base64(email.trim().to_ascii_lowercase().as_bytes());
        return prev_email_hash != &new_hash;
    }
    false
}

/// Builds the exact `fxaccounts:fxa_status` response payload (`FxAccountsWebChannel.sys.mjs`).
pub fn build_fxa_status_response(
    endpoints: &SyncEndpoints,
    meta: &PersistedAccountMeta,
    secrets: &AccountSecrets,
    service: Option<&str>,
    is_private: bool,
) -> serde_json::Value {
    let allow_user = !is_private || service == Some("sync");
    let signed_in_user = if allow_user
        && !meta.needs_reauth
        && let (Some(email), Some(uid), Some(session_token)) = (&meta.email, &meta.uid, &secrets.session_token)
    {
        serde_json::json!({
            "email": email,
            "sessionToken": session_token,
            "uid": uid,
            "verified": meta.verified,
            "hasSyncKey": secrets.has_sync_key(),
            "primaryPasswordLocked": false,
        })
    } else {
        serde_json::Value::Null
    };

    serde_json::json!({
        "signedInUser": signed_in_user,
        "clientId": endpoints.client_id,
        "capabilities": {
            "multiService": true,
            "pairing": false,
            "pairingVersion": 2,
            "choose_what_to_sync": true,
            "keys_optional": true,
            "can_link_account_uid": true,
            "engines": ["addons", "bookmarks", "history", "passwords", "prefs", "tabs", "addresses", "creditcards", "spaces"],
        }
    })
}

/// Formats a standard WebChannel reply message for `WebChannelMessageToContent`.
pub fn webchannel_reply(command: &str, message_id: Option<&str>, data: serde_json::Value) -> serde_json::Value {
    let mut obj = serde_json::Map::new();
    obj.insert("command".to_string(), serde_json::Value::String(command.to_string()));
    if let Some(id) = message_id {
        obj.insert("messageId".to_string(), serde_json::Value::String(id.to_string()));
    }
    obj.insert("data".to_string(), data);
    serde_json::Value::Object(obj)
}

/// Formats a WebChannel error reply (`FxAccountsWebChannel`).
pub fn webchannel_error(command: &str, message_id: Option<&str>, error_message: &str) -> serde_json::Value {
    webchannel_reply(
        command,
        message_id,
        serde_json::json!({
            "error": {
                "message": error_message,
                "stack": serde_json::Value::Null,
            }
        }),
    )
}

// =====================================================================================================================
// HTTP API calls to FxA Auth / OAuth / Profile servers

#[derive(Debug, Deserialize)]
pub struct OAuthTokenResponse {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[allow(dead_code)]
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub expires_in: Option<u64>,
    #[serde(default)]
    pub keys_jwe: Option<String>,
}

/// Account verification status returned by `GET <auth_url>/recovery_email/status`.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct RecoveryEmailStatus {
    #[serde(default)]
    pub verified: bool,
    #[serde(rename = "emailVerified", default)]
    pub email_verified: Option<bool>,
    #[serde(rename = "sessionVerified", default)]
    pub session_verified: Option<bool>,
}

impl RecoveryEmailStatus {
    /// Returns whether both the email and session are verified on Mozilla's FxA server.
    pub fn is_verified(&self) -> bool {
        self.verified && self.email_verified.unwrap_or(true) && self.session_verified.unwrap_or(true)
    }
}

/// Sends a Hawk-authenticated request to the FxA auth server, retrying once if FxA reports `errno: 111`
/// (`Invalid timestamp`) with a `serverTime` correction.
async fn send_fxa_hawk_request(
    http: &reqwest::Client,
    method: reqwest::Method,
    url: &Url,
    session_token: &str,
    body: Option<Vec<u8>>,
) -> Result<(StatusCode, Vec<u8>)> {
    let hawk = derive_fxa_session_hawk(session_token)?;
    let mut ts = now_unix_secs();

    for attempt in 0..2 {
        let payload_ref = body.as_deref().map(|b| (b, "application/json"));
        let auth = hawk.authorization_header(method.as_str(), url, payload_ref, ts, None)?;
        let mut req = http.request(method.clone(), url.clone()).header("Authorization", auth);
        if let Some(ref bytes) = body {
            req = req.header("Content-Type", "application/json").body(bytes.clone());
        }
        let resp = req
            .send()
            .await
            .with_context(|| format!("FxA {} {} request failed", method, url.path()))?;
        let status = resp.status();
        let resp_bytes = resp
            .bytes()
            .await
            .with_context(|| format!("read FxA {} {} body", method, url.path()))?
            .to_vec();

        if status == StatusCode::UNAUTHORIZED
            && attempt == 0
            && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&resp_bytes)
            && val.get("errno").and_then(|v| v.as_u64()) == Some(111)
            && let Some(server_time) = val.get("serverTime").and_then(|v| v.as_u64())
        {
            ts = server_time;
            continue;
        }
        return Ok((status, resp_bytes));
    }
    unreachable!("Hawk retry loop always returns on attempt 1")
}

/// Checks whether the signed-in session's email is verified (`GET <auth_url>/recovery_email/status`, Hawk
/// `sessionToken`), matching `FxAccountsClient.recoveryEmailStatus`.
pub async fn fetch_recovery_email_status(
    http: &reqwest::Client,
    endpoints: &SyncEndpoints,
    session_token: &str,
) -> Result<RecoveryEmailStatus> {
    let url = Url::parse(&format!(
        "{}/recovery_email/status",
        endpoints.auth_url.trim_end_matches('/')
    ))
    .context("invalid /recovery_email/status URL")?;
    let (status, body) = send_fxa_hawk_request(http, reqwest::Method::GET, &url, session_token, None).await?;
    if status == StatusCode::UNAUTHORIZED {
        bail!("session_rejected_401");
    }
    if !status.is_success() {
        let txt = String::from_utf8_lossy(&body);
        bail!("FxA /recovery_email/status returned {status}: {txt}");
    }
    serde_json::from_slice(&body).context("parse /recovery_email/status JSON")
}

/// Completes the OAuth authorization_code exchange (`POST <auth_url>/oauth/token` with Hawk `sessionToken`), decrypts
/// `keys_jwe` if present, and revokes the unused `refresh_token` (`POST <auth_url>/oauth/destroy`) as Firefox desktop
/// does (`FxAccountsOAuth.completeOAuthFlow`).
pub async fn complete_oauth_code_exchange(
    http: &reqwest::Client,
    endpoints: &SyncEndpoints,
    session_token: &str,
    code: &str,
    flow: &PendingOAuthFlow,
) -> Result<(OAuthTokenResponse, Option<(String, String)>)> {
    let token_url = Url::parse(&format!("{}/oauth/token", endpoints.auth_url.trim_end_matches('/')))
        .context("invalid FxA oauth/token URL")?;
    let body_json = serde_json::json!({
        "grant_type": "authorization_code",
        "code": code,
        "client_id": endpoints.client_id,
        "code_verifier": flow.code_verifier,
    });
    let body_bytes = serde_json::to_vec(&body_json)?;
    let (status, body) =
        send_fxa_hawk_request(http, reqwest::Method::POST, &token_url, session_token, Some(body_bytes)).await?;
    if !status.is_success() {
        let text = String::from_utf8_lossy(&body);
        bail!("FxA /oauth/token returned {status}: {text}");
    }
    let token_resp: OAuthTokenResponse = serde_json::from_slice(&body).context("invalid /oauth/token JSON")?;

    // Firefox desktop revokes refresh_token right away and mints short-lived tokens via sessionToken.
    if let Some(refresh) = &token_resp.refresh_token {
        let destroy_url = format!("{}/oauth/destroy", endpoints.auth_url.trim_end_matches('/'));
        let _ = http
            .post(destroy_url)
            .header("Content-Type", "application/json")
            .body(serde_json::to_vec(&serde_json::json!({
                "client_id": endpoints.client_id,
                "refresh_token": refresh,
            }))?)
            .send()
            .await;
    }

    let mut oldsync_pair = None;
    if let Some(jwe) = &token_resp.keys_jwe {
        let plain = flow
            .ephemeral_key
            .decrypt_jwe(jwe)
            .context("failed to decrypt FxA keys_jwe")?;
        let bundle: serde_json::Value = serde_json::from_slice(&plain).context("invalid keys_jwe JSON")?;
        if let Some(oldsync_val) = bundle.get(SCOPE_OLD_SYNC) {
            oldsync_pair = Some(validate_oldsync_scoped_key(oldsync_val, SCOPE_OLD_SYNC)?);
        }
    }

    Ok((token_resp, oldsync_pair))
}

/// Mints a scoped OAuth access token using `grant_type: "fxa-credentials"` and Hawk `sessionToken`.
pub async fn mint_scoped_access_token(
    http: &reqwest::Client,
    endpoints: &SyncEndpoints,
    session_token: &str,
    scope: &str,
    ttl_secs: u64,
) -> Result<CachedAccessToken> {
    let token_url = Url::parse(&format!("{}/oauth/token", endpoints.auth_url.trim_end_matches('/')))
        .context("invalid FxA oauth/token URL")?;
    let body_bytes = serde_json::to_vec(&serde_json::json!({
        "client_id": endpoints.client_id,
        "grant_type": "fxa-credentials",
        "scope": scope,
        "ttl": ttl_secs,
    }))?;
    let (status, body) =
        send_fxa_hawk_request(http, reqwest::Method::POST, &token_url, session_token, Some(body_bytes)).await?;
    if status == StatusCode::UNAUTHORIZED {
        bail!("session_rejected_401");
    }
    if !status.is_success() {
        let text = String::from_utf8_lossy(&body);
        bail!("FxA fxa-credentials /oauth/token returned {status}: {text}");
    }
    let parsed: OAuthTokenResponse = serde_json::from_slice(&body).context("parse /oauth/token response")?;
    let ttl = parsed.expires_in.unwrap_or(ttl_secs);
    Ok(CachedAccessToken {
        token: parsed.access_token,
        expires_at_secs: now_unix_secs().saturating_add(ttl.saturating_sub(30)),
    })
}

/// Profile JSON returned by `GET <profile_url>/profile`.
#[derive(Clone, Debug, Deserialize)]
pub struct FxaProfileResponse {
    #[serde(default)]
    pub uid: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(rename = "displayName", default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub avatar: Option<String>,
    #[serde(rename = "avatarDefault", default)]
    pub avatar_default: Option<bool>,
}

/// Fetches profile with `If-None-Match` ETag support (`Ok(None)` on HTTP `304 Not Modified`).
pub async fn fetch_profile(
    http: &reqwest::Client,
    endpoints: &SyncEndpoints,
    profile_access_token: &str,
    etag: Option<&str>,
) -> Result<Option<(FxaProfileResponse, Option<String>)>> {
    let url = format!("{}/profile", endpoints.profile_url.trim_end_matches('/'));
    let mut req = http
        .get(&url)
        .header("Accept", "application/json")
        .header("Authorization", format!("Bearer {profile_access_token}"));
    if let Some(tag) = etag {
        req = req.header("If-None-Match", tag);
    }
    let resp = req.send().await.context("FxA /profile request failed")?;
    if resp.status() == StatusCode::NOT_MODIFIED {
        return Ok(None);
    }
    if resp.status() == StatusCode::UNAUTHORIZED {
        bail!("profile_unauthorized_401");
    }
    if !resp.status().is_success() {
        let status = resp.status();
        bail!("FxA /profile returned {status}");
    }
    let new_etag = resp
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let body = resp.bytes().await.context("read FxA /profile body")?;
    let profile: FxaProfileResponse = serde_json::from_slice(&body).context("parse FxA /profile JSON")?;
    Ok(Some((profile, new_etag)))
}

fn is_disallowed_avatar_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_multicast()
                || v4.is_broadcast()
                || v4.is_documentation()
        }
        std::net::IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || v6.is_unique_local()
                || v6.is_unicast_link_local()
        }
    }
}

fn is_valid_raster_image(mime: &str, bytes: &[u8]) -> bool {
    match mime {
        "image/png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF,
        "image/gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "image/webp" => bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP",
        "image/avif" => {
            bytes.len() >= 12 && &bytes[4..8] == b"ftyp" && (&bytes[8..12] == b"avif" || &bytes[8..12] == b"avis")
        }
        _ => false,
    }
}

/// Downloads the profile avatar bytes and encodes them as a `data:<mime>;base64,...` URI (capped at 512 KiB).
pub async fn fetch_avatar_data_url(
    http: &reqwest::Client,
    endpoints: &SyncEndpoints,
    avatar_url: &str,
) -> Option<String> {
    const MAX_AVATAR_BYTES: usize = 512 * 1024;
    let parsed = reqwest::Url::parse(avatar_url).ok()?;
    let same_configured_origin = reqwest::Url::parse(&endpoints.profile_url)
        .ok()
        .is_some_and(|base| base.origin() == parsed.origin());
    if !same_configured_origin {
        if parsed.scheme() != "https" {
            return None;
        }
        match parsed.host()? {
            url::Host::Ipv4(ip) if is_disallowed_avatar_ip(std::net::IpAddr::V4(ip)) => return None,
            url::Host::Ipv6(ip) if is_disallowed_avatar_ip(std::net::IpAddr::V6(ip)) => return None,
            url::Host::Domain(domain) => {
                let lower = domain.to_ascii_lowercase();
                if lower == "localhost"
                    || lower.ends_with(".localhost")
                    || lower.ends_with(".local")
                    || lower.ends_with(".internal")
                {
                    return None;
                }
            }
            _ => {}
        }
    }

    let mut resp = http.get(parsed).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    if resp.content_length().is_some_and(|len| len > MAX_AVATAR_BYTES as u64) {
        return None;
    }
    let mime = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(';').next())
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_else(|| "image/png".to_string());
    if !matches!(
        mime.as_str(),
        "image/png" | "image/jpeg" | "image/webp" | "image/gif" | "image/avif"
    ) {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = resp.chunk().await.ok()? {
        if bytes.len().saturating_add(chunk.len()) > MAX_AVATAR_BYTES {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.is_empty() || !is_valid_raster_image(&mime, &bytes) {
        return None;
    }
    Some(format!("data:{mime};base64,{}", STANDARD.encode(&bytes)))
}

/// The browser's push subscription for the account, which the device record carries.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DevicePushSubscription {
    pub endpoint: String,
    pub public_key: String,
    pub auth_key: String,
}

/// Registers or updates this device (`POST <auth_url>/account/device`, Hawk `sessionToken`), advertising E2E
/// `availableCommands` for Send Tab and Close Tab when `oldsync` keys are available.
pub async fn register_device(
    http: &reqwest::Client,
    endpoints: &SyncEndpoints,
    session_token: &str,
    existing_device_id: Option<&str>,
    device_name: &str,
    secrets: &mut AccountSecrets,
    push: Option<&DevicePushSubscription>,
) -> Result<FxaDeviceRecord> {
    let url = Url::parse(&format!("{}/account/device", endpoints.auth_url.trim_end_matches('/')))
        .context("invalid /account/device URL")?;
    let clean_name = sanitize_device_name(device_name);
    let mut available_commands = HashMap::new();
    if let (Ok(oldsync_kb), Some(kid)) = (secrets.oldsync_key_bundle(), secrets.oldsync_kid.as_deref()) {
        if secrets.send_tab_keys.is_none() {
            secrets.send_tab_keys = Some(DeviceCommandKeyPair::generate()?);
        }
        if secrets.close_tab_keys.is_none() {
            secrets.close_tab_keys = Some(DeviceCommandKeyPair::generate()?);
        }
        if let Some(sk) = &secrets.send_tab_keys {
            available_commands.insert(
                CMD_OPEN_URI.to_string(),
                sk.encrypt_public_bundle_for_fxa(&oldsync_kb, kid)?,
            );
        }
        if let Some(ck) = &secrets.close_tab_keys {
            available_commands.insert(
                CMD_CLOSE_URI.to_string(),
                ck.encrypt_public_bundle_for_fxa(&oldsync_kb, kid)?,
            );
        }
    }

    let mut payload = serde_json::json!({
        "name": clean_name,
        "type": "desktop",
        "availableCommands": available_commands,
    });
    if let Some(id) = existing_device_id.filter(|s| !s.is_empty()) {
        payload["id"] = serde_json::Value::String(id.to_string());
    }
    if let Some(push) = push {
        payload["pushCallback"] = serde_json::Value::String(push.endpoint.clone());
        payload["pushPublicKey"] = serde_json::Value::String(push.public_key.clone());
        payload["pushAuthKey"] = serde_json::Value::String(push.auth_key.clone());
    }
    let body_bytes = serde_json::to_vec(&payload)?;
    let (status, body) =
        send_fxa_hawk_request(http, reqwest::Method::POST, &url, session_token, Some(body_bytes)).await?;
    if status == StatusCode::UNAUTHORIZED {
        bail!("session_rejected_401");
    }
    if !status.is_success() {
        let txt = String::from_utf8_lossy(&body);
        bail!("FxA /account/device returned {status}: {txt}");
    }
    serde_json::from_slice(&body).context("parse /account/device response")
}

/// Fetches the device list (`GET <auth_url>/account/devices?filterIdleDevicesTimestamp=...`).
pub async fn fetch_devices(
    http: &reqwest::Client,
    endpoints: &SyncEndpoints,
    session_token: &str,
) -> Result<Vec<FxaDeviceRecord>> {
    let cutoff_ms = now_unix_secs()
        .saturating_mul(1000)
        .saturating_sub(FILTER_IDLE_DEVICES_MS);
    let url = Url::parse(&format!(
        "{}/account/devices?filterIdleDevicesTimestamp={cutoff_ms}",
        endpoints.auth_url.trim_end_matches('/')
    ))
    .context("invalid /account/devices URL")?;
    let (status, body) = send_fxa_hawk_request(http, reqwest::Method::GET, &url, session_token, None).await?;
    if status == StatusCode::UNAUTHORIZED {
        bail!("session_rejected_401");
    }
    if !status.is_success() {
        bail!("FxA /account/devices returned {status}");
    }
    serde_json::from_slice(&body).context("parse /account/devices JSON")
}

/// Destroys the current device registration on sign-out (`POST /account/device/destroy`).
pub async fn destroy_device(
    http: &reqwest::Client,
    endpoints: &SyncEndpoints,
    session_token: &str,
    device_id: &str,
) -> Result<()> {
    let url = Url::parse(&format!(
        "{}/account/device/destroy",
        endpoints.auth_url.trim_end_matches('/')
    ))?;
    let body_bytes = serde_json::to_vec(&serde_json::json!({ "id": device_id }))?;
    let hawk = derive_fxa_session_hawk(session_token)?;
    let auth = hawk.authorization_header(
        "POST",
        &url,
        Some((&body_bytes, "application/json")),
        now_unix_secs(),
        None,
    )?;
    let _ = http
        .post(url)
        .header("Authorization", auth)
        .header("Content-Type", "application/json")
        .body(body_bytes)
        .send()
        .await;
    Ok(())
}

/// Sends an E2E-encrypted FxA device command (`open-uri` or `close-uri/v1`) to `target_device`.
pub async fn invoke_device_command(
    http: &reqwest::Client,
    endpoints: &SyncEndpoints,
    session_token: &str,
    secrets: &AccountSecrets,
    target_device: &FxaDeviceRecord,
    command_url: &str,
    cleartext_payload: &serde_json::Value,
) -> Result<()> {
    let enc_pub_bundle = target_device
        .available_commands
        .get(command_url)
        .ok_or_else(|| anyhow!("device '{}' does not advertise {command_url}", target_device.name))?;
    let oldsync_kb = secrets.oldsync_key_bundle()?;
    let oldsync_kid = secrets
        .oldsync_kid
        .as_deref()
        .ok_or_else(|| anyhow!("missing oldsync kid"))?;
    let pub_bundle = DeviceCommandKeyPair::decrypt_remote_public_bundle(enc_pub_bundle, &oldsync_kb, oldsync_kid)?;
    let plain_bytes = serde_json::to_vec(cleartext_payload)?;
    let encrypted = DeviceCommandKeyPair::encrypt_command_payload(&pub_bundle, &plain_bytes)?;

    let url = Url::parse(&format!(
        "{}/account/devices/invoke_command",
        endpoints.auth_url.trim_end_matches('/')
    ))?;
    let body_bytes = serde_json::to_vec(&serde_json::json!({
        "command": command_url,
        "target": target_device.id,
        "payload": { "encrypted": encrypted },
    }))?;
    let hawk = derive_fxa_session_hawk(session_token)?;
    let auth = hawk.authorization_header(
        "POST",
        &url,
        Some((&body_bytes, "application/json")),
        now_unix_secs(),
        None,
    )?;
    let resp = http
        .post(url)
        .header("Authorization", auth)
        .header("Content-Type", "application/json")
        .body(body_bytes)
        .send()
        .await
        .context("FxA /account/devices/invoke_command failed")?;
    if !resp.status().is_success() {
        let status = resp.status();
        let txt = resp.text().await.unwrap_or_default();
        bail!("invoke_command returned {status}: {txt}");
    }
    Ok(())
}

/// Incoming FxA command envelope returned by `GET /account/device/commands`.
#[derive(Debug, Deserialize)]
struct CommandsResponse {
    #[serde(default)]
    index: Option<u64>,
    #[serde(default)]
    messages: Vec<CommandEnvelope>,
}

#[derive(Debug, Deserialize)]
struct CommandEnvelope {
    index: u64,
    data: CommandEnvelopeData,
}

#[derive(Debug, Deserialize)]
struct CommandEnvelopeData {
    command: String,
    #[serde(default)]
    sender: Option<String>,
    payload: serde_json::Value,
}

/// Decrypted incoming device command ready for execution by the UI process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecryptedDeviceCommand {
    OpenUri {
        sender_device_id: Option<String>,
        tabs: Vec<ReceivedTab>,
    },
    CloseUri {
        sender_device_id: Option<String>,
        urls: Vec<String>,
    },
}

/// Polls `GET /account/device/commands` (used on each sync since autopush is not connected yet) and decrypts incoming
/// Send Tab / Close Tab commands.
pub async fn poll_device_commands(
    http: &reqwest::Client,
    endpoints: &SyncEndpoints,
    session_token: &str,
    secrets: &AccountSecrets,
    last_command_index: Option<u64>,
) -> Result<(Vec<DecryptedDeviceCommand>, Option<u64>)> {
    let mut url = Url::parse(&format!(
        "{}/account/device/commands",
        endpoints.auth_url.trim_end_matches('/')
    ))?;
    if let Some(last) = last_command_index {
        url.query_pairs_mut().append_pair("index", &(last + 1).to_string());
    }
    let hawk = derive_fxa_session_hawk(session_token)?;
    let auth = hawk.authorization_header("GET", &url, None, now_unix_secs(), None)?;
    let resp = http
        .get(url)
        .header("Authorization", auth)
        .send()
        .await
        .context("FxA /account/device/commands failed")?;
    if resp.status() == StatusCode::UNAUTHORIZED {
        bail!("session_rejected_401");
    }
    if resp.status() == StatusCode::NOT_FOUND {
        return Ok((Vec::new(), last_command_index));
    }
    if !resp.status().is_success() {
        bail!("FxA /account/device/commands returned {}", resp.status());
    }
    let body = resp.bytes().await.context("read /account/device/commands body")?;
    let parsed: CommandsResponse = serde_json::from_slice(&body).context("parse /account/device/commands JSON")?;
    let mut max_index = last_command_index.max(parsed.index);
    let mut commands = Vec::new();

    for msg in parsed.messages {
        max_index = Some(max_index.map_or(msg.index, |prev| prev.max(msg.index)));
        let Some(enc) = msg.data.payload.get("encrypted").and_then(|v| v.as_str()) else {
            continue;
        };
        if enc.len() > COMMAND_MAX_PAYLOAD_BYTES * 2 {
            continue;
        }
        match msg.data.command.as_str() {
            CMD_OPEN_URI => {
                if let Some(keys) = &secrets.send_tab_keys
                    && let Ok(plain) = keys.decrypt_command_payload(enc)
                    && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&plain)
                {
                    let tabs = parse_open_uri_payload(&val);
                    if !tabs.is_empty() {
                        commands.push(DecryptedDeviceCommand::OpenUri {
                            sender_device_id: msg.data.sender,
                            tabs,
                        });
                    }
                }
            }
            CMD_CLOSE_URI => {
                if let Some(keys) = &secrets.close_tab_keys
                    && let Ok(plain) = keys.decrypt_command_payload(enc)
                    && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&plain)
                {
                    let urls: Vec<String> = val
                        .get("urls")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|u| u.as_str().map(str::to_string))
                                .filter(|u| !is_filtered_tab_scheme(u))
                                .collect()
                        })
                        .unwrap_or_default();
                    if !urls.is_empty() {
                        commands.push(DecryptedDeviceCommand::CloseUri {
                            sender_device_id: msg.data.sender,
                            urls,
                        });
                    }
                }
            }
            _ => {}
        }
    }

    Ok((commands, max_index))
}

/// Exact Firefox `services.sync.engine.tabs.filteredSchemes` check (`about|resource|chrome|file|blob|moz-extension|data`).
pub fn is_filtered_tab_scheme(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.len() > 65_536 {
        return true;
    }
    let Some((scheme, _)) = trimmed.split_once(':') else {
        return true;
    };
    matches!(
        scheme.to_ascii_lowercase().as_str(),
        "about"
            | "resource"
            | "chrome"
            | "file"
            | "blob"
            | "moz-extension"
            | "chrome-extension"
            | "data"
            | "javascript"
    )
}

/// Builds the Send Tab (`open-uri`) cleartext JSON payload matching Firefox `FxAccountsCommands.sys.mjs`.
pub fn build_open_uri_payload(url: &str, title: &str, private: bool) -> Result<serde_json::Value> {
    let flow_id = hex::encode(random_bytes::<16>()?);
    let stream_id = hex::encode(random_bytes::<16>()?);
    Ok(serde_json::json!({
        "flowID": flow_id,
        "streamID": stream_id,
        "entries": [{
            "title": title,
            "url": url,
            "private": private,
        }],
        "current": 0,
    }))
}

/// Builds the Close Tab (`close-uri/v1`) cleartext JSON payload matching Firefox `FxAccountsCommands.sys.mjs`.
pub fn build_close_uri_payload(urls: &[String]) -> Result<serde_json::Value> {
    let flow_id = hex::encode(random_bytes::<16>()?);
    let stream_id = hex::encode(random_bytes::<16>()?);
    Ok(serde_json::json!({
        "flowID": flow_id,
        "streamID": stream_id,
        "urls": urls,
    }))
}

fn parse_open_uri_payload(val: &serde_json::Value) -> Vec<ReceivedTab> {
    let Some(entries) = val.get("entries").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    if entries.is_empty() {
        return Vec::new();
    }
    let idx = val
        .get("current")
        .and_then(|v| v.as_u64())
        .map(|i| (i as usize).min(entries.len() - 1))
        .unwrap_or(entries.len() - 1);
    let entry = &entries[idx];
    let Some(url) = entry.get("url").and_then(|v| v.as_str()) else {
        return Vec::new();
    };
    if is_filtered_tab_scheme(url) {
        return Vec::new();
    }
    let title = entry.get("title").and_then(|v| v.as_str()).unwrap_or(url).to_string();
    let private = entry.get("private").and_then(|v| v.as_bool()).unwrap_or(false);
    vec![ReceivedTab {
        title,
        url: url.to_string(),
        private,
    }]
}
