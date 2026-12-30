/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! IPC broker, scheduler, WebChannel dispatcher, and Sync 1.5 orchestrator for `zendia-sync-server`.

use crate::crypto::{random_sync_guid, sha256_base64};
use crate::engine::{ClientData, EngineSyncAssociation};
use crate::engines::spaces::{SPACES_STATE_FILE, SpacesEngine, ZenSpacesSyncStoreFile};
use crate::engines::standard::{
    AddressesEngine, BookmarksEngine, ClientsEngine, CreditCardsEngine, ExtensionStorageEngine, ExtensionsEngine,
    FormsEngine, HistoryEngine, PasswordsEngine, PrefsEngine, TabsEngine,
};
use crate::engines::{PersistedSyncState, sync_one_engine};
use crate::fxa::{
    AccountSecrets, CachedAccessToken, DEVICES_FRESHNESS_SECS, DecryptedDeviceCommand, FxaDeviceRecord,
    OAUTH_TOKEN_FOR_SYNC_TTL_SECS, PROFILE_FRESHNESS_SECS, PendingOAuthFlow, PersistedAccountMeta, begin_oauth_flow,
    build_close_uri_payload, build_fxa_content_url, build_fxa_status_response, build_open_uri_payload,
    complete_oauth_code_exchange, destroy_device, fetch_avatar_data_url, fetch_devices, fetch_profile,
    fetch_recovery_email_status, firefox_desktop_user_agent, invoke_device_command, is_filtered_tab_scheme,
    mint_scoped_access_token, needs_link_warning, poll_device_commands, register_device, webchannel_error,
    webchannel_reply,
};
use crate::storage_client::{
    StorageError, SyncStorageClient, SyncStorageToken, fetch_sync_token, new_meta_global, now_unix_secs,
};
use anyhow::{Result, anyhow};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex as AsyncMutex, mpsc as tokio_mpsc, oneshot};
use zendia_sandbox::{SandboxProfile, enter_sandbox};
use zendia_service::IpcStream;
use zendia_service::{Frame, FrameKind, ServiceConnection};
use zendia_sync_protocol::{
    CMD_CLOSE_URI, CMD_OPEN_URI, CoreToSync, FXA_WEBCHANNEL_ID, PendingRemoteSpaceDelete, SCOPE_OLD_SYNC,
    SCOPE_PROFILE, SYNC_PROTOCOL_VERSION, SYNC_SERVICE_NAME, SyncAccountStatus, SyncEndpoints, SyncEnginesConfig,
    SyncLocalSnapshot, SyncMergeWarning, SyncRemoteDelta, SyncState, SyncToCore, SyncedDeviceTabs, default_device_name,
    sanitize_device_name,
};

const ACCOUNT_META_FILE: &str = "signedInUser.json";
const SYNC_STATE_FILE: &str = "sync-state.json";
const KEYRING_CREDENTIALS_KEY: &str = "sync/credentials";
const KEYRING_CREDENTIALS_LABEL: &str = "Zendia Firefox Account and Sync keys";
const MAX_ERROR_COUNT_BEFORE_BACKOFF: u32 = 3;
const MIN_BACKOFF_SECS: u64 = 900;
const MAX_BACKOFF_SECS: u64 = 28_800;
const VERIFICATION_POLL_INTERVAL_SECS: u64 = 30;

type SecretWaiters = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Option<String>, String>>>>>;

struct PendingLinkConfirmation {
    tab_id: u64,
    origin: String,
    channel_id: String,
    message_id: Option<String>,
    email: String,
    uid: Option<String>,
}

struct SyncRuntime {
    conn: Arc<ServiceConnection>,
    http: reqwest::Client,
    state_dir: PathBuf,
    endpoints: SyncEndpoints,
    secret_storage_location: String,
    meta: PersistedAccountMeta,
    secrets: AccountSecrets,
    sync_state: PersistedSyncState,
    spaces_store: ZenSpacesSyncStoreFile,
    spaces_applied_stamps: HashMap<String, u64>,
    pending_space_deletes: Vec<PendingRemoteSpaceDelete>,
    approved_space_deletes: HashSet<String>,
    oauth_flows: HashMap<String, PendingOAuthFlow>,
    pending_links: HashMap<u64, PendingLinkConfirmation>,
    access_tokens: HashMap<String, CachedAccessToken>,
    storage_token: Option<SyncStorageToken>,
    raw_devices: Vec<FxaDeviceRecord>,
    devices_fetched_at: u64,
    synced_tabs: Vec<SyncedDeviceTabs>,
    syncing: bool,
    last_error: Option<String>,
    consecutive_errors: u32,
    backoff_until: Option<Instant>,
    next_scheduled_sync: Option<Instant>,
    last_verification_check: Option<Instant>,
    is_idle: bool,
    secret_waiters: SecretWaiters,
    next_req_id: AtomicU64,
}

impl SyncRuntime {
    fn new(conn: Arc<ServiceConnection>) -> Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .user_agent(firefox_desktop_user_agent())
            .build()?;
        let mut meta = PersistedAccountMeta {
            version: 1,
            device_name: default_device_name(),
            ..PersistedAccountMeta::default()
        };
        if meta.device_name.is_empty() {
            meta.device_name = "Zendia".to_string();
        }
        Ok(Self {
            conn,
            http,
            state_dir: PathBuf::new(),
            endpoints: SyncEndpoints::default(),
            secret_storage_location: String::new(),
            meta,
            secrets: AccountSecrets::default(),
            sync_state: PersistedSyncState {
                version: 1,
                local_client_id: random_sync_guid()?,
                engines: HashMap::new(),
            },
            spaces_store: ZenSpacesSyncStoreFile::default(),
            spaces_applied_stamps: HashMap::new(),
            pending_space_deletes: Vec::new(),
            approved_space_deletes: HashSet::new(),
            oauth_flows: HashMap::new(),
            pending_links: HashMap::new(),
            access_tokens: HashMap::new(),
            storage_token: None,
            raw_devices: Vec::new(),
            devices_fetched_at: 0,
            synced_tabs: Vec::new(),
            syncing: false,
            last_error: None,
            consecutive_errors: 0,
            backoff_until: None,
            next_scheduled_sync: None,
            last_verification_check: None,
            is_idle: false,
            secret_waiters: Arc::new(Mutex::new(HashMap::new())),
            next_req_id: AtomicU64::new(1),
        })
    }

    fn next_id(&self) -> u64 {
        self.next_req_id.fetch_add(1, Ordering::Relaxed)
    }

    fn emit(&self, event: SyncToCore) {
        if let Ok(val) = serde_json::to_value(&event) {
            let _ = self.conn.send(&Frame::event(json!({ "syncEvent": val })));
        }
    }

    fn emit_state(&self) {
        self.emit(SyncToCore::StateChanged {
            state: Box::new(self.build_public_state()),
        });
    }

    fn build_public_state(&self) -> SyncState {
        let status = if self.meta.uid.is_none() && self.meta.email.is_none() {
            if self.meta.has_ever_signed_in {
                SyncAccountStatus::SignedOut
            } else {
                SyncAccountStatus::NotConfigured
            }
        } else if self.meta.needs_reauth || self.secrets.session_token.is_none() {
            SyncAccountStatus::LoginFailed
        } else if !self.meta.verified {
            SyncAccountStatus::NotVerified
        } else {
            SyncAccountStatus::SignedIn
        };

        let pending_merge_warning = self.pending_links.iter().next().map(|(req_id, p)| SyncMergeWarning {
            request_id: *req_id,
            email: p.email.clone(),
            uid: p.uid.clone(),
            previous_email: self.meta.email.clone(),
        });

        SyncState {
            status,
            uid: self.meta.uid.clone(),
            email: self.meta.email.clone(),
            display_name: self.meta.display_name.clone(),
            avatar_url: self.meta.avatar_url.clone(),
            avatar_data_url: self.meta.avatar_data_url.clone(),
            avatar_default: self.meta.avatar_default,
            verified: self.meta.verified,
            sync_enabled: self.meta.sync_enabled,
            syncing: self.syncing,
            last_sync_unix: self.meta.last_sync_unix,
            last_error: self.last_error.clone(),
            device_id: self.meta.device_id.clone(),
            device_name: self.meta.device_name.clone(),
            secret_storage_location: self.secret_storage_location.clone(),
            engines: self.meta.engines,
            devices: self
                .raw_devices
                .iter()
                .map(FxaDeviceRecord::to_protocol_device)
                .collect(),
            synced_tabs: self.synced_tabs.clone(),
            pending_merge_warning,
            pending_remote_space_delete: self.pending_space_deletes.first().cloned(),
            has_ever_signed_in: self.meta.has_ever_signed_in,
        }
    }

    fn save_meta_and_state(&self) {
        if self.state_dir.as_os_str().is_empty() {
            return;
        }
        let _ = write_json_atomic(&self.state_dir.join(ACCOUNT_META_FILE), &self.meta);
        let _ = write_json_atomic(&self.state_dir.join(SYNC_STATE_FILE), &self.sync_state);
        let _ = self.spaces_store.save(&self.state_dir.join(SPACES_STATE_FILE));
    }

    async fn broker_secret_get(&self, key: &str) -> Result<Option<String>> {
        let req_id = self.next_id();
        let (tx, rx) = oneshot::channel();
        self.secret_waiters
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(req_id, tx);
        self.emit(SyncToCore::SecretGet {
            request_id: req_id,
            key: key.to_string(),
        });
        match tokio::time::timeout(Duration::from_secs(5), rx).await {
            Ok(Ok(Ok(val))) => Ok(val),
            Ok(Ok(Err(err))) => Err(anyhow!("secret get error: {err}")),
            _ => {
                self.secret_waiters
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&req_id);
                Ok(None)
            }
        }
    }

    async fn broker_secret_set(&self, key: &str, label: &str, value: &str) -> Result<()> {
        let req_id = self.next_id();
        let (tx, rx) = oneshot::channel();
        self.secret_waiters
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(req_id, tx);
        self.emit(SyncToCore::SecretSet {
            request_id: req_id,
            key: key.to_string(),
            label: label.to_string(),
            value: value.to_string(),
        });
        match tokio::time::timeout(Duration::from_secs(5), rx).await {
            Ok(Ok(Ok(_))) => Ok(()),
            Ok(Ok(Err(err))) => Err(anyhow!("secret set error: {err}")),
            _ => {
                self.secret_waiters
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&req_id);
                Err(anyhow!("secret broker timed out"))
            }
        }
    }

    async fn broker_secret_delete(&self, key: &str) -> Result<()> {
        let req_id = self.next_id();
        let (tx, rx) = oneshot::channel();
        self.secret_waiters
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(req_id, tx);
        self.emit(SyncToCore::SecretDelete {
            request_id: req_id,
            key: key.to_string(),
        });
        let _ = tokio::time::timeout(Duration::from_secs(5), rx).await;
        Ok(())
    }

    async fn load_secrets_from_keyring(&mut self) {
        if let Ok(Some(raw)) = self.broker_secret_get(KEYRING_CREDENTIALS_KEY).await
            && let Ok(parsed) = serde_json::from_str::<AccountSecrets>(&raw)
        {
            self.secrets = parsed;
        }
    }

    async fn save_secrets_to_keyring(&self) {
        if let Ok(json) = serde_json::to_string(&self.secrets) {
            let _ = self
                .broker_secret_set(KEYRING_CREDENTIALS_KEY, KEYRING_CREDENTIALS_LABEL, &json)
                .await;
        }
    }

    async fn init(
        &mut self,
        state_dir: String,
        endpoints: SyncEndpoints,
        secret_storage_location: String,
        enforce_sandbox: bool,
        pre_entered_sandbox_label: Option<String>,
    ) -> Result<String> {
        let dir = PathBuf::from(state_dir);
        fs::create_dir_all(&dir)?;
        self.state_dir = dir.clone();
        self.endpoints = endpoints;
        self.secret_storage_location = secret_storage_location;

        let sandbox_label = if let Some(label) = pre_entered_sandbox_label {
            label
        } else if enforce_sandbox {
            let outcome = enter_sandbox(&SandboxProfile::SyncServer { state_dir: dir.clone() })
                .map_err(|err| anyhow!("failed to enter SyncServer sandbox: {err}"))?;
            format!("{outcome:?}")
        } else {
            "DisabledForTest".to_string()
        };

        if let Ok(bytes) = fs::read(dir.join(ACCOUNT_META_FILE))
            && let Ok(mut loaded) = serde_json::from_slice::<PersistedAccountMeta>(&bytes)
        {
            if loaded.device_name.trim().is_empty() {
                loaded.device_name = default_device_name();
            }
            self.meta = loaded;
        }
        if let Ok(bytes) = fs::read(dir.join(SYNC_STATE_FILE))
            && let Ok(mut loaded) = serde_json::from_slice::<PersistedSyncState>(&bytes)
        {
            if loaded.local_client_id.is_empty() {
                loaded.local_client_id = random_sync_guid()?;
            }
            self.sync_state = loaded;
        }
        self.spaces_store = ZenSpacesSyncStoreFile::load(&dir.join(SPACES_STATE_FILE));
        self.load_secrets_from_keyring().await;

        if self.meta.sync_enabled && self.secrets.session_token.is_some() && !self.meta.needs_reauth {
            if self.meta.last_sync_unix.is_none() {
                self.next_scheduled_sync = Some(Instant::now() + Duration::from_secs(5));
            } else {
                self.schedule_next_sync_default();
            }
        }
        self.emit_state();
        Ok(sandbox_label)
    }

    fn schedule_next_sync_default(&mut self) {
        let remote_count = self.raw_devices.iter().filter(|d| !d.is_current_device).count();
        let secs = if remote_count == 0 {
            self.endpoints.single_device_interval_secs
        } else if self.is_idle {
            self.endpoints.idle_interval_secs
        } else {
            self.endpoints.active_interval_secs
        };
        self.next_scheduled_sync = Some(Instant::now() + Duration::from_secs(secs));
    }

    fn schedule_immediate_sync(&mut self, engine: &str) {
        if !self.meta.sync_enabled || self.meta.needs_reauth || self.secrets.session_token.is_none() {
            return;
        }
        let delay = if engine == "tabs" {
            Duration::from_millis(zendia_sync_protocol::DEFAULT_TAB_CHANGE_DEBOUNCE_MS)
        } else {
            Duration::from_secs(self.endpoints.immediate_interval_secs)
        };
        let target = Instant::now() + delay;
        match self.next_scheduled_sync {
            Some(existing) if existing <= target => {}
            _ => self.next_scheduled_sync = Some(target),
        }
    }

    async fn ensure_access_token(&mut self, scope: &str) -> Result<String> {
        let now = now_unix_secs();
        if let Some(cached) = self.access_tokens.get(scope)
            && now < cached.expires_at_secs
        {
            return Ok(cached.token.clone());
        }
        let session_token = self
            .secrets
            .session_token
            .clone()
            .ok_or_else(|| anyhow!("session_rejected_401"))?;
        match mint_scoped_access_token(
            &self.http,
            &self.endpoints,
            &session_token,
            scope,
            OAUTH_TOKEN_FOR_SYNC_TTL_SECS,
        )
        .await
        {
            Ok(tok) => {
                let s = tok.token.clone();
                self.access_tokens.insert(scope.to_string(), tok);
                Ok(s)
            }
            Err(err) if err.to_string().contains("session_rejected_401") => {
                self.enter_needs_reauth("Please sign in again to reconnect your account.")
                    .await;
                Err(err)
            }
            Err(err) => Err(err),
        }
    }

    async fn enter_needs_reauth(&mut self, reason: &str) {
        self.meta.needs_reauth = true;
        self.last_error = Some(reason.to_string());
        self.secrets.session_token = None;
        self.access_tokens.clear();
        self.storage_token = None;
        self.save_secrets_to_keyring().await;
        self.save_meta_and_state();
        self.emit_state();
    }

    async fn refresh_profile(&mut self, force: bool) {
        let now = now_unix_secs();
        if !force && now.saturating_sub(self.meta.profile_fetched_at) < PROFILE_FRESHNESS_SECS {
            return;
        }
        let Ok(token) = self.ensure_access_token(SCOPE_PROFILE).await else {
            return;
        };
        let etag = if force { None } else { self.meta.profile_etag.as_deref() };
        match fetch_profile(&self.http, &self.endpoints, &token, etag).await {
            Ok(Some((profile, new_etag))) => {
                if let Some(email) = profile.email {
                    self.meta.email = Some(email);
                }
                if let Some(uid) = profile.uid {
                    self.meta.uid = Some(uid);
                }
                self.meta.display_name = profile.display_name;
                let avatar_changed = self.meta.avatar_url != profile.avatar;
                self.meta.avatar_url = profile.avatar.clone();
                self.meta.avatar_default = profile.avatar_default.unwrap_or(true);
                self.meta.profile_etag = new_etag;
                self.meta.profile_fetched_at = now;
                if avatar_changed || self.meta.avatar_data_url.is_none() {
                    if let Some(url) = profile.avatar.as_deref().filter(|u| !u.is_empty())
                        && !self.meta.avatar_default
                    {
                        self.meta.avatar_data_url = fetch_avatar_data_url(&self.http, &self.endpoints, url).await;
                    } else {
                        self.meta.avatar_data_url = None;
                    }
                }
                self.save_meta_and_state();
            }
            Ok(None) => {
                self.meta.profile_fetched_at = now;
            }
            Err(err) if err.to_string().contains("profile_unauthorized_401") => {
                self.access_tokens.remove(SCOPE_PROFILE);
            }
            Err(err) => {
                eprintln!("zendia-sync-server: refresh_profile failed: {err}");
            }
        }
    }

    async fn ensure_device_registered(&mut self) {
        let Some(session_token) = self.secrets.session_token.clone() else {
            return;
        };
        let mut secrets_clone = self.secrets.clone();
        match register_device(
            &self.http,
            &self.endpoints,
            &session_token,
            self.meta.device_id.as_deref(),
            &self.meta.device_name,
            &mut secrets_clone,
            self.meta.push_subscription.as_ref(),
        )
        .await
        {
            Ok(dev) => {
                self.secrets = secrets_clone;
                self.meta.device_id = Some(dev.id);
                self.meta.device_name = dev.name;
                self.save_secrets_to_keyring().await;
                self.save_meta_and_state();
            }
            Err(err) if err.to_string().contains("session_rejected_401") => {
                self.enter_needs_reauth("Please sign in again to reconnect your account.")
                    .await;
            }
            Err(err) => {
                eprintln!("zendia-sync-server: ensure_device_registered failed: {err}");
            }
        }
    }

    async fn refresh_devices(&mut self, force: bool) {
        let now = now_unix_secs();
        if !force
            && !self.raw_devices.is_empty()
            && now.saturating_sub(self.devices_fetched_at) < DEVICES_FRESHNESS_SECS
        {
            return;
        }
        let Some(session_token) = self.secrets.session_token.clone() else {
            return;
        };
        match fetch_devices(&self.http, &self.endpoints, &session_token).await {
            Ok(devices) => {
                self.raw_devices = devices;
                self.devices_fetched_at = now;
                self.emit_state();
            }
            Err(err) if err.to_string().contains("session_rejected_401") => {
                self.enter_needs_reauth("Please sign in again to reconnect your account.")
                    .await;
            }
            Err(err) => {
                eprintln!("zendia-sync-server: refresh_devices failed: {err}");
            }
        }
    }

    /// A message the account server pushed (Firefox's `FxAccountsPushService`): fetch the commands sent to this
    /// device, sync what another device changed, follow the device list and the profile, or sign in again.
    async fn on_account_push(&mut self, payload: &str) {
        let message: serde_json::Value = serde_json::from_str(payload).unwrap_or(serde_json::Value::Null);
        let command = message
            .get("command")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        match command {
            "fxaccounts:command_received" => self.poll_and_dispatch_commands().await,
            "sync:collection_changed" => {
                let collections: Vec<String> = message
                    .pointer("/data/collections")
                    .and_then(serde_json::Value::as_array)
                    .map(|list| list.iter().filter_map(|c| c.as_str().map(str::to_string)).collect())
                    .unwrap_or_default();
                // NB: Another device synced; this one syncs now rather than at its next interval.
                self.schedule_immediate_sync(collections.first().map(String::as_str).unwrap_or("push"));
            }
            "fxaccounts:device_connected" | "fxaccounts:device_disconnected" => {
                // This device was disconnected elsewhere: it is signed out.
                let this_device = message.pointer("/data/id").and_then(serde_json::Value::as_str);
                if command == "fxaccounts:device_disconnected"
                    && this_device.is_some()
                    && this_device == self.meta.device_id.as_deref()
                {
                    self.enter_needs_reauth("This device was disconnected from your account.")
                        .await;
                    return;
                }
                self.refresh_devices(true).await;
                self.emit_state();
            }
            "fxaccounts:profile_updated" => {
                self.refresh_profile(true).await;
                self.emit_state();
            }
            "fxaccounts:password_changed" | "fxaccounts:password_reset" | "fxaccounts:account_destroyed" => {
                self.enter_needs_reauth("Please sign in again to reconnect your account.")
                    .await;
            }
            _ => {}
        }
    }

    async fn poll_and_dispatch_commands(&mut self) {
        let Some(session_token) = self.secrets.session_token.clone() else {
            return;
        };
        match poll_device_commands(
            &self.http,
            &self.endpoints,
            &session_token,
            &self.secrets,
            self.meta.last_command_index,
        )
        .await
        {
            Ok((commands, max_idx)) => {
                if max_idx != self.meta.last_command_index {
                    self.meta.last_command_index = max_idx;
                    self.save_meta_and_state();
                }
                for cmd in commands {
                    match cmd {
                        DecryptedDeviceCommand::OpenUri { sender_device_id, tabs } => {
                            let sender_name = sender_device_id
                                .as_deref()
                                .and_then(|sid| self.raw_devices.iter().find(|d| d.id == sid).map(|d| d.name.clone()));
                            self.emit(SyncToCore::IncomingTabs {
                                tabs,
                                sender_device_name: sender_name,
                            });
                        }
                        DecryptedDeviceCommand::CloseUri { sender_device_id, urls } => {
                            let sender_name = sender_device_id
                                .as_deref()
                                .and_then(|sid| self.raw_devices.iter().find(|d| d.id == sid).map(|d| d.name.clone()));
                            self.emit(SyncToCore::IncomingCloseTabs {
                                urls,
                                sender_device_name: sender_name,
                            });
                        }
                    }
                }
            }
            Err(err) if err.to_string().contains("session_rejected_401") => {
                self.enter_needs_reauth("Please sign in again to reconnect your account.")
                    .await;
            }
            Err(err) => {
                eprintln!("zendia-sync-server: poll_device_commands failed: {err}");
            }
        }
    }

    /// Reconciles local `NotVerified` state with Mozilla's `/v1/recovery_email/status` endpoint (matching Firefox
    /// `FxAccounts.checkEmailStatus`). Prevents getting stuck on "isn't confirmed yet" after email verification.
    async fn check_verification_status(&mut self) {
        if self.meta.verified || self.meta.needs_reauth || self.meta.uid.is_none() {
            return;
        }
        let Some(session_token) = self.secrets.session_token.clone() else {
            return;
        };
        self.last_verification_check = Some(Instant::now());
        match fetch_recovery_email_status(&self.http, &self.endpoints, &session_token).await {
            Ok(status) if status.is_verified() => {
                if self.secrets.has_sync_key() {
                    self.meta.verified = true;
                    self.meta.needs_reauth = false;
                    self.meta.sync_enabled = true;
                    self.last_error = None;
                    self.save_meta_and_state();
                    self.ensure_device_registered().await;
                    self.refresh_profile(true).await;
                    self.refresh_devices(true).await;
                    self.emit_state();
                    let req_id = self.next_id();
                    self.emit(SyncToCore::RequestLocalSnapshot {
                        request_id: req_id,
                        reason: "verified_reconcile".to_string(),
                    });
                } else {
                    // Email is confirmed on Mozilla's servers, but `fxaccounts:oauth_login` never delivered the
                    // `oldsync` key bundle. Prompt the user to sign in once via OAuth instead of saying "unconfirmed".
                    eprintln!(
                        "zendia-sync-server: recovery_email/status is verified but oldsync key is missing; prompting reconnect"
                    );
                    self.meta.needs_reauth = true;
                    self.last_error = Some(
                        "Your Mozilla account is confirmed, but Sync setup did not finish. Sign in again to connect Sync."
                            .to_string(),
                    );
                    self.save_meta_and_state();
                    self.emit_state();
                }
            }
            Ok(_) => {}
            Err(err) if err.to_string().contains("session_rejected_401") => {
                self.enter_needs_reauth("Please sign in again to reconnect your account.")
                    .await;
            }
            Err(err) => {
                eprintln!("zendia-sync-server: recovery_email/status check failed: {err}");
            }
        }
    }

    async fn handle_command(&mut self, cmd: CoreToSync) {
        match cmd {
            CoreToSync::Init { .. } => {}
            CoreToSync::BeginOAuthFlow {
                entrypoint,
                scopes,
                reauth_email,
            } => {
                let email = reauth_email.or_else(|| {
                    (self.meta.needs_reauth || !self.meta.verified)
                        .then(|| self.meta.email.clone())
                        .flatten()
                });
                match begin_oauth_flow(&self.endpoints, &entrypoint, &scopes, email.as_deref()) {
                    Ok((flow, _params, url)) => {
                        self.oauth_flows.insert(flow.state.clone(), flow);
                        self.emit(SyncToCore::OpenUrl { url, background: false });
                    }
                    Err(err) => {
                        self.last_error = Some(format!("Failed to start sign-in: {err}"));
                        self.emit_state();
                    }
                }
            }
            CoreToSync::WebChannelMessage {
                tab_id,
                origin,
                channel_id,
                command,
                message_id,
                data,
                is_private,
            } => {
                self.handle_webchannel(tab_id, origin, channel_id, command, message_id, data, is_private)
                    .await;
            }
            CoreToSync::ConfirmCanLinkAccount { request_id, allow } => {
                if let Some(pending) = self.pending_links.remove(&request_id) {
                    let reply = webchannel_reply(
                        "fxaccounts:can_link_account",
                        pending.message_id.as_deref(),
                        json!({ "ok": allow }),
                    );
                    self.emit(SyncToCore::WebChannelReply {
                        tab_id: pending.tab_id,
                        origin: pending.origin,
                        channel_id: pending.channel_id,
                        message: reply,
                    });
                    self.emit_state();
                }
            }
            CoreToSync::ConfirmRemoteSpaceDelete { space_uuid, delete } => {
                self.pending_space_deletes.retain(|p| p.space_uuid != space_uuid);
                if delete {
                    self.approved_space_deletes.insert(space_uuid);
                    let req_id = self.next_id();
                    self.emit(SyncToCore::RequestLocalSnapshot {
                        request_id: req_id,
                        reason: "confirm_space_delete".to_string(),
                    });
                } else {
                    // Declining keeps the space locally; clearing its uploaded digest causes next sync to revive it.
                    self.spaces_store.uploaded.remove(&space_uuid);
                    self.save_meta_and_state();
                }
                self.emit_state();
            }
            CoreToSync::SignOut {
                delete_local_data,
                local_only,
            } => {
                self.sign_out(delete_local_data, local_only).await;
            }
            CoreToSync::DisconnectSync => {
                self.disconnect_sync_only();
            }
            CoreToSync::TurnOnSync => {
                if self.meta.uid.is_some() && self.secrets.has_sync_key() && !self.meta.needs_reauth {
                    self.meta.sync_enabled = true;
                    self.last_error = None;
                    self.save_meta_and_state();
                    self.emit_state();
                    let req_id = self.next_id();
                    self.emit(SyncToCore::RequestLocalSnapshot {
                        request_id: req_id,
                        reason: "turn_on_sync".to_string(),
                    });
                } else {
                    // Start sign-in flow if not signed in or missing sync keys.
                    if let Ok((flow, _params, url)) =
                        begin_oauth_flow(&self.endpoints, "sync-settings", &[], self.meta.email.as_deref())
                    {
                        self.oauth_flows.insert(flow.state.clone(), flow);
                        self.emit(SyncToCore::OpenUrl { url, background: false });
                    }
                }
            }
            CoreToSync::SyncNow { reason, snapshot } => {
                self.backoff_until = None;
                self.run_sync_cycle(&reason, *snapshot).await;
            }
            CoreToSync::ProvideLocalSnapshot {
                request_id: _,
                snapshot,
            } => {
                self.run_sync_cycle("scheduled", *snapshot).await;
            }
            CoreToSync::SetEngines { engines } => {
                let changed = self.meta.engines != engines;
                self.meta.engines = engines;
                self.save_meta_and_state();
                self.emit_state();
                if changed && self.meta.sync_enabled {
                    self.schedule_immediate_sync("engines");
                }
            }
            CoreToSync::SetDeviceName { name } => {
                let clean = sanitize_device_name(&name);
                if !clean.is_empty() {
                    self.meta.device_name = clean;
                    self.save_meta_and_state();
                    self.ensure_device_registered().await;
                    self.refresh_devices(true).await;
                    self.emit_state();
                }
            }
            CoreToSync::RefreshDevices => {
                self.refresh_devices(true).await;
            }
            CoreToSync::SetPushSubscription {
                endpoint,
                public_key,
                auth_key,
            } => {
                let subscription = crate::fxa::DevicePushSubscription {
                    endpoint,
                    public_key,
                    auth_key,
                };
                if self.meta.push_subscription.as_ref() != Some(&subscription) {
                    self.meta.push_subscription = Some(subscription);
                    self.save_meta_and_state();
                    self.ensure_device_registered().await;
                }
            }
            CoreToSync::PushReceived { payload } => {
                self.on_account_push(&payload).await;
            }
            CoreToSync::SendTab {
                target_device_id,
                url,
                title,
                private,
            } => {
                self.handle_send_tab(target_device_id.as_deref(), &url, &title, private)
                    .await;
            }
            CoreToSync::CloseRemoteTab { target_device_id, url } => {
                self.handle_close_remote_tab(&target_device_id, &url).await;
            }
            CoreToSync::NotifyLocalChange { engine } => {
                self.schedule_immediate_sync(&engine);
            }
            CoreToSync::SetIdle { idle } => {
                self.is_idle = idle;
            }
            CoreToSync::ManageAccountUrl => {
                let url = build_fxa_content_url(
                    &self.endpoints,
                    "settings",
                    self.meta.uid.as_deref(),
                    self.meta.email.as_deref(),
                );
                self.emit(SyncToCore::OpenUrl { url, background: false });
            }
            CoreToSync::ManageDevicesUrl => {
                let url = build_fxa_content_url(
                    &self.endpoints,
                    "settings/clients",
                    self.meta.uid.as_deref(),
                    self.meta.email.as_deref(),
                );
                self.emit(SyncToCore::OpenUrl { url, background: false });
            }
            CoreToSync::GetStatus => {
                self.emit_state();
            }
            CoreToSync::SecretResponse { .. } | CoreToSync::Shutdown => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn handle_webchannel(
        &mut self,
        tab_id: u64,
        origin: String,
        channel_id: String,
        command: String,
        message_id: Option<String>,
        data: Value,
        is_private: bool,
    ) {
        let allowed_origin = self.endpoints.webchannel_origin();
        if origin != allowed_origin || channel_id != FXA_WEBCHANNEL_ID {
            self.emit(SyncToCore::WebChannelReply {
                tab_id,
                origin,
                channel_id,
                message: json!({ "errno": 2, "error": "No Such Channel" }),
            });
            return;
        }

        match command.as_str() {
            "fxaccounts:fxa_status" => {
                let service = data.get("service").and_then(|v| v.as_str());
                let payload =
                    build_fxa_status_response(&self.endpoints, &self.meta, &self.secrets, service, is_private);
                self.emit(SyncToCore::WebChannelReply {
                    tab_id,
                    origin,
                    channel_id,
                    message: webchannel_reply(&command, message_id.as_deref(), payload),
                });
            }
            "fxaccounts:can_link_account" => {
                let email = data
                    .get("email")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                let uid = data.get("uid").and_then(|v| v.as_str()).map(str::to_string);
                if needs_link_warning(&self.meta, uid.as_deref(), &email) {
                    let req_id = self.next_id();
                    let warning = SyncMergeWarning {
                        request_id: req_id,
                        email: email.clone(),
                        uid: uid.clone(),
                        previous_email: self.meta.email.clone(),
                    };
                    self.pending_links.insert(
                        req_id,
                        PendingLinkConfirmation {
                            tab_id,
                            origin,
                            channel_id,
                            message_id,
                            email,
                            uid,
                        },
                    );
                    self.emit(SyncToCore::ConfirmCanLinkAccount { warning });
                    self.emit_state();
                } else {
                    self.emit(SyncToCore::WebChannelReply {
                        tab_id,
                        origin,
                        channel_id,
                        message: webchannel_reply(&command, message_id.as_deref(), json!({ "ok": true })),
                    });
                }
            }
            "fxaccounts:login" => {
                let email = data.get("email").and_then(|v| v.as_str()).map(str::to_string);
                let uid = data.get("uid").and_then(|v| v.as_str()).map(str::to_string);
                let session_token = data.get("sessionToken").and_then(|v| v.as_str()).map(str::to_string);
                let verified_opt = data.get("verified").and_then(|v| v.as_bool());
                let auth_at = data.get("authAt").and_then(|v| v.as_u64());

                let same_user_and_session =
                    uid.is_some() && self.meta.uid == uid && self.secrets.session_token == session_token;

                if let (Some(new_uid), Some(old_uid)) = (&uid, &self.meta.uid)
                    && new_uid != old_uid
                {
                    self.reset_all_engine_states();
                    self.meta.device_id = None;
                    self.secrets.oldsync_kid = None;
                    self.secrets.oldsync_k = None;
                    self.secrets.send_tab_keys = None;
                    self.secrets.close_tab_keys = None;
                } else if self.secrets.session_token != session_token {
                    self.meta.device_id = None;
                    self.secrets.send_tab_keys = None;
                    self.secrets.close_tab_keys = None;
                }

                // Never downgrade an already-verified session back to unverified when FxA replays `fxaccounts:login`
                // for the same user & sessionToken without `verified: true`.
                let next_verified = match verified_opt {
                    Some(true) => true,
                    Some(false) | None if same_user_and_session && self.meta.verified => true,
                    Some(false) | None => false,
                };

                self.meta.email = email;
                self.meta.uid = uid;
                self.meta.verified = next_verified;
                self.meta.auth_at = auth_at;
                self.meta.needs_reauth = false;
                self.meta.has_ever_signed_in = true;
                self.last_error = None;
                self.secrets.session_token = session_token;
                if !same_user_and_session {
                    self.access_tokens.clear();
                    self.storage_token = None;
                }
                if !next_verified {
                    // Defer `/recovery_email/status` polling so normal signup -> confirm_signup_code completes first.
                    self.last_verification_check = Some(Instant::now());
                }

                // Match Firefox `FxAccountsWebChannel.login`: keep the initial signup engine choices if a subsequent
                // `fxaccounts:login` message carries an empty `services.sync` object.
                if let Some(sync_svc) = data.get("services").and_then(|s| s.get("sync")) {
                    if self.meta.requested_declined_engines.is_empty()
                        && let Some(declined) = sync_svc.get("declinedEngines").and_then(|v| v.as_array())
                        && !declined.is_empty()
                    {
                        self.meta.requested_declined_engines =
                            declined.iter().filter_map(|e| e.as_str().map(str::to_string)).collect();
                    }
                    if self.meta.requested_offered_engines.is_empty()
                        && let Some(offered) = sync_svc.get("offeredEngines").and_then(|v| v.as_array())
                        && !offered.is_empty()
                    {
                        self.meta.requested_offered_engines =
                            offered.iter().filter_map(|e| e.as_str().map(str::to_string)).collect();
                    }
                }

                self.save_secrets_to_keyring().await;
                self.save_meta_and_state();
                self.emit_state();
                self.emit(SyncToCore::WebChannelReply {
                    tab_id,
                    origin,
                    channel_id,
                    message: webchannel_reply(&command, message_id.as_deref(), json!({ "ok": true })),
                });
            }
            "fxaccounts:oauth_login" => {
                let code = data.get("code").and_then(|v| v.as_str()).unwrap_or_default();
                let state = data.get("state").and_then(|v| v.as_str()).unwrap_or_default();
                let Some(session_token) = self.secrets.session_token.clone() else {
                    eprintln!("zendia-sync-server: fxaccounts:oauth_login rejected: no signed-in sessionToken");
                    self.last_error = Some(
                        "Sign-in could not finish because no Mozilla session was active. Please sign in again."
                            .to_string(),
                    );
                    self.emit_state();
                    self.emit(SyncToCore::WebChannelReply {
                        tab_id,
                        origin,
                        channel_id,
                        message: webchannel_error(&command, message_id.as_deref(), "No signed-in sessionToken"),
                    });
                    return;
                };
                let Some(flow) = self.oauth_flows.remove(state) else {
                    eprintln!("zendia-sync-server: fxaccounts:oauth_login rejected: unknown OAuth state");
                    self.last_error = Some(
                        "Sign-in session expired before completion. Click Verify Account or Sign in to try again."
                            .to_string(),
                    );
                    self.emit_state();
                    self.emit(SyncToCore::WebChannelReply {
                        tab_id,
                        origin,
                        channel_id,
                        message: webchannel_error(&command, message_id.as_deref(), "Unknown OAuth state"),
                    });
                    return;
                };

                match complete_oauth_code_exchange(&self.http, &self.endpoints, &session_token, code, &flow).await {
                    Ok((_tok_resp, oldsync_pair)) => {
                        // Clear any other in-flight flows once one succeeds (matching `FxAccountsOAuth.completeOAuthFlow`).
                        self.oauth_flows.clear();
                        if let Some((kid, k)) = oldsync_pair {
                            self.secrets.oldsync_kid = Some(kid);
                            self.secrets.oldsync_k = Some(k);
                        }
                        // Like Firefox Desktop (`FxAccountsWebChannel.oauthLogin`), discard the multi-scope
                        // authorization_code access_token and always mint single-scope tokens via `fxa-credentials`
                        // (`scope: "https://identity.mozilla.com/apps/oldsync"` vs `"profile"`). TokenServer's native
                        // JWT verifier checks `scope.split(',')`, which rejects space-separated multi-scope JWTs!
                        self.access_tokens.clear();
                        self.storage_token = None;

                        // Apply requested offered/declined engines from `fxaccounts:login` (or `fxaccounts:oauth_login` fallback).
                        if self.meta.requested_offered_engines.is_empty() {
                            let from_services = data
                                .get("services")
                                .and_then(|s| s.get("sync"))
                                .and_then(|s| s.get("offeredEngines"))
                                .or_else(|| data.get("offeredSyncEngines"))
                                .and_then(|v| v.as_array());
                            if let Some(offered) = from_services {
                                self.meta.requested_offered_engines =
                                    offered.iter().filter_map(|e| e.as_str().map(str::to_string)).collect();
                            }
                        }
                        if self.meta.requested_declined_engines.is_empty() {
                            let from_services = data
                                .get("services")
                                .and_then(|s| s.get("sync"))
                                .and_then(|s| s.get("declinedEngines"))
                                .or_else(|| data.get("declinedSyncEngines"))
                                .and_then(|v| v.as_array());
                            if let Some(declined) = from_services {
                                self.meta.requested_declined_engines =
                                    declined.iter().filter_map(|e| e.as_str().map(str::to_string)).collect();
                            }
                        }
                        apply_requested_engines(
                            &mut self.meta.engines,
                            &self.meta.requested_offered_engines,
                            &self.meta.requested_declined_engines,
                        );
                        self.meta.requested_offered_engines.clear();
                        self.meta.requested_declined_engines.clear();
                        self.meta.verified = true;
                        self.meta.needs_reauth = false;
                        self.meta.has_ever_signed_in = true;
                        if let Some(uid) = &self.meta.uid {
                            self.meta.last_signed_in_uid_hash = Some(sha256_base64(uid.as_bytes()));
                        }
                        if let Some(email) = &self.meta.email {
                            self.meta.last_signed_in_email_hash =
                                Some(sha256_base64(email.trim().to_ascii_lowercase().as_bytes()));
                        }
                        if self.secrets.has_sync_key() {
                            self.meta.sync_enabled = true;
                            self.last_error = None;
                        } else {
                            eprintln!("zendia-sync-server: oauth_login completed without oldsync scoped key");
                            self.last_error = Some(
                                "Signed in, but Mozilla did not return a Sync encryption key. Please sign in again to enable Sync."
                                    .to_string(),
                            );
                        }
                        self.save_secrets_to_keyring().await;
                        self.save_meta_and_state();

                        self.ensure_device_registered().await;
                        self.refresh_profile(true).await;
                        self.refresh_devices(true).await;
                        self.emit_state();

                        self.emit(SyncToCore::WebChannelReply {
                            tab_id,
                            origin,
                            channel_id,
                            message: webchannel_reply(&command, message_id.as_deref(), json!({ "ok": true })),
                        });

                        if self.meta.sync_enabled {
                            let req_id = self.next_id();
                            self.emit(SyncToCore::RequestLocalSnapshot {
                                request_id: req_id,
                                reason: "initial_sign_in".to_string(),
                            });
                        }
                    }
                    Err(err) => {
                        eprintln!("zendia-sync-server: fxaccounts:oauth_login code exchange failed: {err}");
                        self.last_error = Some(format!("Sign-in failed: {err}"));
                        self.emit_state();
                        self.emit(SyncToCore::WebChannelReply {
                            tab_id,
                            origin,
                            channel_id,
                            message: webchannel_error(&command, message_id.as_deref(), &err.to_string()),
                        });
                    }
                }
            }
            "fxaccounts:oauth_flow_is_active" => {
                self.emit(SyncToCore::WebChannelReply {
                    tab_id,
                    origin,
                    channel_id,
                    message: webchannel_reply(
                        &command,
                        message_id.as_deref(),
                        json!({ "isActive": !self.oauth_flows.is_empty() }),
                    ),
                });
            }
            "fxaccounts:oauth_flow_begin" => {
                let scopes: Vec<String> = data
                    .get("scopes")
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().filter_map(|s| s.as_str().map(str::to_string)).collect())
                    .unwrap_or_default();
                match begin_oauth_flow(&self.endpoints, "webchannel", &scopes, None) {
                    Ok((flow, params, _url)) => {
                        self.oauth_flows.insert(flow.state.clone(), flow);
                        self.emit(SyncToCore::WebChannelReply {
                            tab_id,
                            origin,
                            channel_id,
                            message: webchannel_reply(
                                &command,
                                message_id.as_deref(),
                                serde_json::to_value(params).unwrap_or(Value::Null),
                            ),
                        });
                    }
                    Err(err) => {
                        self.emit(SyncToCore::WebChannelReply {
                            tab_id,
                            origin,
                            channel_id,
                            message: webchannel_error(&command, message_id.as_deref(), &err.to_string()),
                        });
                    }
                }
            }
            "fxaccounts:logout" | "fxaccounts:delete" => {
                let target_uid = data.get("uid").and_then(|v| v.as_str());
                if target_uid.is_none() || target_uid == self.meta.uid.as_deref() {
                    self.sign_out(false, true).await;
                }
                self.emit(SyncToCore::WebChannelReply {
                    tab_id,
                    origin,
                    channel_id,
                    message: webchannel_reply(&command, message_id.as_deref(), json!({ "ok": true })),
                });
            }
            "fxaccounts:change_password" => {
                if let Some(tok) = data.get("sessionToken").and_then(|v| v.as_str()) {
                    self.secrets.session_token = Some(tok.to_string());
                }
                if let Some(email) = data.get("email").and_then(|v| v.as_str()) {
                    self.meta.email = Some(email.to_string());
                }
                self.meta.device_id = None;
                self.secrets.send_tab_keys = None;
                self.secrets.close_tab_keys = None;
                self.access_tokens.clear();
                self.storage_token = None;
                self.save_secrets_to_keyring().await;
                self.save_meta_and_state();
                self.ensure_device_registered().await;
                self.emit_state();
                self.emit(SyncToCore::WebChannelReply {
                    tab_id,
                    origin,
                    channel_id,
                    message: webchannel_reply(&command, message_id.as_deref(), json!({ "ok": true })),
                });
            }
            "fxaccounts:sync_preferences" => {
                self.emit(SyncToCore::OpenSettingsSync);
                self.emit(SyncToCore::WebChannelReply {
                    tab_id,
                    origin,
                    channel_id,
                    message: webchannel_reply(&command, message_id.as_deref(), json!({ "ok": true })),
                });
            }
            "fxaccounts:firefox_view" => {
                self.emit(SyncToCore::OpenSyncedTabs);
                self.emit(SyncToCore::WebChannelReply {
                    tab_id,
                    origin,
                    channel_id,
                    message: webchannel_reply(&command, message_id.as_deref(), json!({ "ok": true })),
                });
            }
            "profile:change" => {
                // Per FxAccountsWebChannel, `profile:change` sends no WebChannel response.
                self.meta.profile_fetched_at = 0;
                self.refresh_profile(true).await;
                self.emit_state();
            }
            _ => {
                self.emit(SyncToCore::WebChannelReply {
                    tab_id,
                    origin,
                    channel_id,
                    message: webchannel_reply(
                        &command,
                        message_id.as_deref(),
                        json!({ "error": "Unrecognized FxAccountsWebChannel command" }),
                    ),
                });
            }
        }
    }

    fn reset_all_engine_states(&mut self) {
        for es in self.sync_state.engines.values_mut() {
            es.assoc = EngineSyncAssociation::Disconnected;
            es.last_sync = crate::engine::ServerTimestamp::ZERO;
        }
        self.spaces_store.uploaded.clear();
        self.spaces_applied_stamps.clear();
        self.synced_tabs.clear();
    }

    fn disconnect_sync_only(&mut self) {
        self.meta.sync_enabled = false;
        self.last_error = None;
        self.storage_token = None;
        self.next_scheduled_sync = None;
        self.reset_all_engine_states();
        self.save_meta_and_state();
        self.emit_state();
    }

    async fn sign_out(&mut self, delete_local_data: bool, local_only: bool) {
        if !local_only && let (Some(tok), Some(dev_id)) = (&self.secrets.session_token, &self.meta.device_id) {
            let _ = destroy_device(&self.http, &self.endpoints, tok, dev_id).await;
        }
        if delete_local_data {
            self.meta.last_signed_in_uid_hash = None;
            self.meta.last_signed_in_email_hash = None;
            self.emit(SyncToCore::WipeLocalData);
        }
        self.meta.uid = None;
        self.meta.email = None;
        self.meta.display_name = None;
        self.meta.avatar_url = None;
        self.meta.avatar_data_url = None;
        self.meta.avatar_default = true;
        self.meta.verified = false;
        self.meta.auth_at = None;
        self.meta.sync_enabled = false;
        self.meta.needs_reauth = false;
        self.meta.device_id = None;
        self.meta.last_command_index = None;
        self.meta.last_sync_unix = None;
        self.meta.profile_etag = None;
        self.meta.profile_fetched_at = 0;
        self.secrets = AccountSecrets::default();
        self.access_tokens.clear();
        self.storage_token = None;
        self.raw_devices.clear();
        self.synced_tabs.clear();
        self.pending_links.clear();
        self.pending_space_deletes.clear();
        self.approved_space_deletes.clear();
        self.last_error = None;
        self.consecutive_errors = 0;
        self.backoff_until = None;
        self.next_scheduled_sync = None;
        self.reset_all_engine_states();
        let _ = self.broker_secret_delete(KEYRING_CREDENTIALS_KEY).await;
        self.save_meta_and_state();
        self.emit_state();
    }

    async fn handle_send_tab(&mut self, target_device_id: Option<&str>, url: &str, title: &str, private: bool) {
        if is_filtered_tab_scheme(url) {
            return;
        }
        let Some(session_token) = self.secrets.session_token.clone() else {
            return;
        };
        if self.raw_devices.is_empty() {
            self.refresh_devices(true).await;
        }
        let targets: Vec<FxaDeviceRecord> = self
            .raw_devices
            .iter()
            .filter(|d| {
                !d.is_current_device
                    && d.available_commands.contains_key(CMD_OPEN_URI)
                    && target_device_id.is_none_or(|id| d.id == id)
            })
            .cloned()
            .collect();
        if targets.is_empty() {
            return;
        }
        let Ok(payload) = build_open_uri_payload(url, title, private) else {
            return;
        };
        let mut sent_names = Vec::new();
        for target in &targets {
            if invoke_device_command(
                &self.http,
                &self.endpoints,
                &session_token,
                &self.secrets,
                target,
                CMD_OPEN_URI,
                &payload,
            )
            .await
            .is_ok()
            {
                sent_names.push(target.name.clone());
            }
        }
        if !sent_names.is_empty() {
            let label = if sent_names.len() == 1 {
                sent_names[0].clone()
            } else {
                format!("{} devices", sent_names.len())
            };
            self.emit(SyncToCore::TabSentConfirmation { target_label: label });
        }
    }

    async fn handle_close_remote_tab(&mut self, target_device_id: &str, url: &str) {
        let Some(session_token) = self.secrets.session_token.clone() else {
            return;
        };
        if self.raw_devices.is_empty() {
            self.refresh_devices(true).await;
        }
        let Some(target) = self
            .raw_devices
            .iter()
            .find(|d| d.id == target_device_id && d.available_commands.contains_key(CMD_CLOSE_URI))
            .cloned()
        else {
            return;
        };
        let Ok(payload) = build_close_uri_payload(&[url.to_string()]) else {
            return;
        };
        if invoke_device_command(
            &self.http,
            &self.endpoints,
            &session_token,
            &self.secrets,
            &target,
            CMD_CLOSE_URI,
            &payload,
        )
        .await
        .is_ok()
        {
            // Optimistically remove the closed URL from the cached remote tab list.
            for dev in &mut self.synced_tabs {
                if dev.device_id == target_device_id {
                    dev.tabs.retain(|t| t.url != url);
                }
            }
            self.emit_state();
        }
    }

    async fn run_sync_cycle(&mut self, _reason: &str, snapshot: SyncLocalSnapshot) {
        if self.syncing || !self.meta.sync_enabled || self.meta.needs_reauth {
            return;
        }
        if let Some(until) = self.backoff_until
            && Instant::now() < until
        {
            return;
        }
        if self.secrets.session_token.is_none() || !self.secrets.has_sync_key() {
            return;
        }

        self.syncing = true;
        self.last_error = None;
        self.emit_state();

        let mut res = self.run_sync_cycle_inner(&snapshot).await;
        // If TokenServer or Sync storage returned 401 on a cached OAuth/storage token while our FxA sessionToken is
        // still present, clear cached tokens and retry once with freshly minted single-scope credentials before
        // forcing re-authentication (matching Firefox `SyncAuthManager._fetchTokenUsingOAuth`).
        if matches!(res, Err(StorageError::Unauthorized))
            && self.secrets.session_token.is_some()
            && !self.meta.needs_reauth
        {
            eprintln!("zendia-sync-server: storage/token 401; clearing cached tokens and retrying once");
            self.access_tokens.remove(SCOPE_OLD_SYNC);
            self.storage_token = None;
            res = self.run_sync_cycle_inner(&snapshot).await;
        }

        self.syncing = false;
        match res {
            Ok((delta, incoming_non_tabs, engine_warning)) => {
                self.meta.last_sync_unix = Some(now_unix_secs());
                self.last_error = engine_warning;
                self.consecutive_errors = 0;
                self.backoff_until = None;
                self.save_meta_and_state();

                if has_remote_delta(&delta) {
                    self.emit(SyncToCore::ApplyRemoteChanges { delta: Box::new(delta) });
                }
                if let Some(prompt) = self.pending_space_deletes.first().cloned() {
                    self.emit(SyncToCore::ConfirmRemoteSpaceDelete { prompt });
                }
                if incoming_non_tabs && self.raw_devices.iter().filter(|d| !d.is_current_device).count() > 0 {
                    self.next_scheduled_sync =
                        Some(Instant::now() + Duration::from_secs(self.endpoints.immediate_interval_secs));
                } else {
                    self.schedule_next_sync_default();
                }
            }
            Err(StorageError::Unauthorized) => {
                self.access_tokens.remove(SCOPE_OLD_SYNC);
                self.storage_token = None;
                self.enter_needs_reauth("Please sign in again to reconnect your account.")
                    .await;
                return;
            }
            Err(StorageError::Backoff { seconds }) => {
                let capped = seconds.clamp(60, MAX_BACKOFF_SECS);
                self.backoff_until = Some(Instant::now() + Duration::from_secs(capped));
                self.next_scheduled_sync = self.backoff_until;
                self.last_error = Some(format!("Sync server asked to retry in {capped}s"));
            }
            Err(err) => {
                eprintln!("zendia-sync-server: sync cycle failed: {err}");
                self.consecutive_errors = self.consecutive_errors.saturating_add(1);
                self.last_error = Some(err.to_string());
                if self.consecutive_errors >= MAX_ERROR_COUNT_BEFORE_BACKOFF {
                    let shift = (self.consecutive_errors - MAX_ERROR_COUNT_BEFORE_BACKOFF).min(5);
                    let secs = (MIN_BACKOFF_SECS << shift).min(MAX_BACKOFF_SECS);
                    self.backoff_until = Some(Instant::now() + Duration::from_secs(secs));
                    self.next_scheduled_sync = self.backoff_until;
                } else {
                    self.schedule_next_sync_default();
                }
            }
        }
        self.emit_state();
    }

    async fn run_sync_cycle_inner(
        &mut self,
        snapshot: &SyncLocalSnapshot,
    ) -> Result<(SyncRemoteDelta, bool, Option<String>), StorageError> {
        self.refresh_profile(false).await;
        if self.meta.device_id.is_none() {
            self.ensure_device_registered().await;
        }
        self.refresh_devices(false).await;
        self.poll_and_dispatch_commands().await;

        let oauth_token = self.ensure_access_token(SCOPE_OLD_SYNC).await.map_err(|err| {
            if err.to_string().contains("session_rejected_401") {
                StorageError::Unauthorized
            } else {
                StorageError::Other(err)
            }
        })?;
        let oldsync_kb = self.secrets.oldsync_key_bundle().map_err(StorageError::Other)?;
        let oldsync_kid = self
            .secrets
            .oldsync_kid
            .clone()
            .ok_or_else(|| StorageError::Other(anyhow!("missing oldsync kid")))?;

        let now = now_unix_secs();
        let token = match &self.storage_token {
            Some(tok) if tok.is_valid(now) => tok.clone(),
            _ => {
                let fresh = fetch_sync_token(
                    &self.http,
                    &self.endpoints.token_server_url,
                    &oauth_token,
                    &oldsync_kid,
                    self.endpoints.storage_url_override.as_deref(),
                )
                .await?;
                self.storage_token = Some(fresh.clone());
                fresh
            }
        };

        let mut storage = SyncStorageClient::new(&self.http, &token);
        let info_collections = storage.get_info_collections().await?;

        let mut meta_dirty = false;
        let mut meta_global = match storage.get_meta_global().await? {
            Some((mg, _)) => mg,
            None => {
                meta_dirty = true;
                new_meta_global(
                    &[
                        ("clients", 1),
                        ("prefs", 2),
                        ("passwords", 1),
                        ("tabs", 1),
                        ("bookmarks", 2),
                        ("addons", 1),
                        ("forms", 1),
                        ("history", 1),
                        ("spaces", 3),
                        ("extension-storage", 1),
                    ],
                    declined_engine_names(&self.meta.engines),
                )
                .map_err(StorageError::Other)?
            }
        };

        let keys = storage.fetch_or_create_collection_keys(&oldsync_kb).await?;
        let mut client_data = ClientData {
            local_client_id: self.sync_state.local_client_id.clone(),
            recent_clients: HashMap::new(),
        };
        let mut delta = SyncRemoteDelta::default();
        let mut incoming_non_tabs = false;
        let mut first_engine_error: Option<String> = None;

        // Isolate non-fatal per-engine errors (e.g. 412 or a bad BSO in one collection) just like Firefox
        // `EngineSynchronizer` so every other collection still downloads/uploads and applies its remote delta.
        macro_rules! run_engine {
            ($name:expr, $eng:expr, $clients_ref:expr, $count_non_tabs:expr) => {{
                match sync_one_engine(
                    &mut $eng,
                    &mut storage,
                    &mut meta_global,
                    &mut meta_dirty,
                    &info_collections,
                    &keys,
                    $clients_ref,
                )
                .await
                {
                    Ok(t) => {
                        if $count_non_tabs && t.incoming_applied > 0 {
                            incoming_non_tabs = true;
                        }
                    }
                    Err(err @ StorageError::Unauthorized) | Err(err @ StorageError::Backoff { .. }) => {
                        return Err(err);
                    }
                    Err(err) => {
                        eprintln!("zendia-sync-server: engine `{}` failed: {err}", $name);
                        if first_engine_error.is_none() {
                            first_engine_error = Some(format!("{} sync failed: {err}", $name));
                        }
                    }
                }
            }};
        }

        // Priority 0: `clients` (always first).
        {
            let es = self.sync_state.engines.entry("clients".to_string()).or_default();
            let mut eng = ClientsEngine::new(
                es,
                self.sync_state.local_client_id.clone(),
                self.meta.device_name.clone(),
                self.meta.device_id.clone(),
                &mut client_data,
            );
            run_engine!("clients", eng, &ClientData::default(), false);
        }

        // Priority 1: `prefs` + `zendia-prefs`.
        if self.meta.engines.prefs {
            let es = self.sync_state.engines.entry("prefs".to_string()).or_default();
            let mut eng = PrefsEngine::firefox(es, &snapshot.firefox_prefs, &mut delta.firefox_prefs);
            run_engine!("prefs", eng, &client_data, true);

            let zes = self.sync_state.engines.entry("zendia-prefs".to_string()).or_default();
            let mut zeng = PrefsEngine::zendia(zes, &snapshot.zendia_prefs, &mut delta.zendia_prefs);
            run_engine!("zendia-prefs", zeng, &client_data, true);
        }

        // Priority 2: `passwords`.
        if self.meta.engines.passwords {
            let es = self.sync_state.engines.entry("passwords".to_string()).or_default();
            let mut eng = PasswordsEngine::new(es, snapshot, &mut delta);
            run_engine!("passwords", eng, &client_data, true);
        }

        // Priority 3: `tabs`.
        if self.meta.engines.tabs {
            let close_ids: HashSet<String> = self
                .raw_devices
                .iter()
                .filter(|d| d.available_commands.contains_key(CMD_CLOSE_URI))
                .map(|d| d.id.clone())
                .collect();
            let es = self.sync_state.engines.entry("tabs".to_string()).or_default();
            let mut eng = TabsEngine::new(
                es,
                snapshot,
                self.meta.device_name.clone(),
                close_ids,
                &mut self.synced_tabs,
            );
            run_engine!("tabs", eng, &client_data, false);
        }

        // Priority 4: `bookmarks`.
        if self.meta.engines.bookmarks {
            let es = self.sync_state.engines.entry("bookmarks".to_string()).or_default();
            let mut eng = BookmarksEngine::new(es, snapshot, &mut delta);
            run_engine!("bookmarks", eng, &client_data, true);
        }

        // Priority 5: `addons` (Firefox Add-ons from addons.mozilla.org only — Chrome Web Store extensions are not synced).
        if self.meta.engines.addons {
            let es = self.sync_state.engines.entry("addons".to_string()).or_default();
            let mut eng = ExtensionsEngine::amo(es, snapshot, &mut delta);
            run_engine!("addons", eng, &client_data, true);
        }

        // Priority 5b: `addresses` and `creditcards`.
        if self.meta.engines.addresses {
            let es = self.sync_state.engines.entry("addresses".to_string()).or_default();
            let mut eng = AddressesEngine::new(es, snapshot, &mut delta);
            run_engine!("addresses", eng, &client_data, true);
        }
        if self.meta.engines.creditcards {
            let es = self.sync_state.engines.entry("creditcards".to_string()).or_default();
            let mut eng = CreditCardsEngine::new(es, snapshot, &mut delta);
            run_engine!("creditcards", eng, &client_data, true);
        }

        // Priority 6 & 7: `forms` + `history` (both governed by History engine toggle per Firefox).
        if self.meta.engines.history {
            let fes = self.sync_state.engines.entry("forms".to_string()).or_default();
            let mut feng = FormsEngine::new(fes, snapshot, &mut delta);
            run_engine!("forms", feng, &client_data, true);

            let hes = self.sync_state.engines.entry("history".to_string()).or_default();
            let mut heng = HistoryEngine::new(hes, snapshot, &mut delta);
            run_engine!("history", heng, &client_data, true);
        }

        // Priority 8: Zen `spaces` (version 3).
        if self.meta.engines.spaces {
            let es = self.sync_state.engines.entry("spaces".to_string()).or_default();
            let mut eng = SpacesEngine::new(
                es,
                &mut self.spaces_store,
                &snapshot.spaces,
                self.meta.engines.spaces_normal_tabs,
                &mut self.spaces_applied_stamps,
                &mut self.pending_space_deletes,
                &mut self.approved_space_deletes,
                &mut delta.spaces_apply,
            );
            run_engine!("spaces", eng, &client_data, true);
        }

        // Priority 10: `extension-storage` (`browser.storage.sync`, governed by Extensions switch).
        if self.meta.engines.addons {
            let es = self
                .sync_state
                .engines
                .entry("extension-storage".to_string())
                .or_default();
            let mut eng = ExtensionStorageEngine::new(es, snapshot, &mut delta);
            run_engine!("extension-storage", eng, &client_data, true);
        }

        if meta_dirty {
            meta_global.declined = declined_engine_names(&self.meta.engines);
            if let Err(err) = storage.put_meta_global(&meta_global).await {
                match err {
                    StorageError::Unauthorized | StorageError::Backoff { .. } => return Err(err),
                    other => eprintln!("zendia-sync-server: PUT meta/global failed: {other}"),
                }
            }
        }
        if let Some(backoff) = storage.server_backoff_secs {
            self.backoff_until = Some(Instant::now() + Duration::from_secs(backoff));
        }
        Ok((delta, incoming_non_tabs, first_engine_error))
    }
}

fn declined_engine_names(e: &SyncEnginesConfig) -> Vec<String> {
    let mut out = Vec::new();
    if !e.bookmarks {
        out.push("bookmarks".to_string());
    }
    if !e.history {
        out.push("history".to_string());
        out.push("forms".to_string());
    }
    if !e.passwords {
        out.push("passwords".to_string());
    }
    if !e.addons {
        out.push("addons".to_string());
    }
    if !e.prefs {
        out.push("prefs".to_string());
    }
    if !e.tabs {
        out.push("tabs".to_string());
    }
    if !e.spaces {
        out.push("spaces".to_string());
    }
    if !e.addresses {
        out.push("addresses".to_string());
    }
    if !e.creditcards {
        out.push("creditcards".to_string());
    }
    out
}

fn apply_requested_engines(cfg: &mut SyncEnginesConfig, offered: &[String], declined: &[String]) {
    for name in offered {
        match name.as_str() {
            "addresses" => cfg.addresses = true,
            "creditcards" => cfg.creditcards = true,
            "spaces" => cfg.spaces = true,
            _ => {}
        }
    }
    for name in declined {
        match name.as_str() {
            "bookmarks" => cfg.bookmarks = false,
            "history" => cfg.history = false,
            "passwords" => cfg.passwords = false,
            "addons" => cfg.addons = false,
            "prefs" => cfg.prefs = false,
            "tabs" => cfg.tabs = false,
            "spaces" => cfg.spaces = false,
            "addresses" => cfg.addresses = false,
            "creditcards" => cfg.creditcards = false,
            _ => {}
        }
    }
}

fn has_remote_delta(d: &SyncRemoteDelta) -> bool {
    !d.upsert_bookmark_folders.is_empty()
        || !d.upsert_bookmarks.is_empty()
        || !d.delete_bookmark_guids.is_empty()
        || !d.upsert_history.is_empty()
        || !d.delete_history_guids.is_empty()
        || !d.upsert_logins.is_empty()
        || !d.delete_login_guids.is_empty()
        || !d.upsert_addresses.is_empty()
        || !d.delete_address_guids.is_empty()
        || !d.upsert_credit_cards.is_empty()
        || !d.delete_card_guids.is_empty()
        || !d.upsert_form_history.is_empty()
        || !d.delete_form_guids.is_empty()
        || !d.firefox_prefs.is_empty()
        || !d.zendia_prefs.is_empty()
        || !d.upsert_extensions.is_empty()
        || !d.remove_extension_ids.is_empty()
        || !d.upsert_webext_storage.is_empty()
        || d.spaces_apply.is_some()
        || !d.uploaded_bookmark_guids.is_empty()
        || !d.uploaded_history_guids.is_empty()
        || !d.uploaded_login_guids.is_empty()
        || !d.uploaded_address_guids.is_empty()
        || !d.uploaded_card_guids.is_empty()
        || !d.uploaded_form_guids.is_empty()
}

fn write_json_atomic<T: serde::Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(value)?;
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

enum QueuedCommand {
    Init {
        req_id: u64,
        is_req: bool,
        state_dir: String,
        endpoints: SyncEndpoints,
        secret_storage_location: String,
        enforce_sandbox: bool,
        pre_entered_sandbox_label: Option<String>,
    },
    Cmd(CoreToSync),
}

/// Runs the `zendia-sync-server` IPC loop and scheduler until the UI disconnects or sends `Shutdown`.
pub fn run(mut ui_stream: IpcStream, enforce_sandbox: bool) -> Result<(), String> {
    // Bootstrap `hello` + `Init` while single-threaded so Landlock and seccomp lock down the entire process
    // BEFORE Tokio worker threads or the IPC reader thread are spawned.
    let mut early_frames: Vec<Frame> = Vec::new();
    let initial_init = loop {
        let frame = match zendia_service::read_frame(&mut ui_stream) {
            Ok(Some(f)) => f,
            Ok(None) => return Ok(()),
            Err(err) => return Err(format!("failed reading sync bootstrap frame: {err}")),
        };
        if frame.kind != FrameKind::Request && frame.kind != FrameKind::Event {
            continue;
        }
        let op = frame.op().unwrap_or_default();
        match op {
            "hello" => {
                let _ = zendia_service::write_frame(
                    &mut ui_stream,
                    &Frame::response_ok(
                        frame.id,
                        json!({
                            "service": SYNC_SERVICE_NAME,
                            "protocolVersion": SYNC_PROTOCOL_VERSION,
                        }),
                    ),
                );
            }
            "cmd" => {
                let Some(cmd_val) = frame.json.get("cmd").cloned() else {
                    if frame.kind == FrameKind::Request {
                        let _ = zendia_service::write_frame(
                            &mut ui_stream,
                            &Frame::response_err(frame.id, "missing `cmd` field"),
                        );
                    }
                    continue;
                };
                let cmd: CoreToSync = match serde_json::from_value(cmd_val) {
                    Ok(c) => c,
                    Err(err) => {
                        if frame.kind == FrameKind::Request {
                            let _ = zendia_service::write_frame(
                                &mut ui_stream,
                                &Frame::response_err(frame.id, format!("invalid cmd: {err}")),
                            );
                        }
                        continue;
                    }
                };
                if matches!(cmd, CoreToSync::Shutdown) {
                    if frame.kind == FrameKind::Request {
                        let _ = zendia_service::write_frame(&mut ui_stream, &Frame::response_ok(frame.id, json!({})));
                    }
                    return Ok(());
                }
                if let CoreToSync::Init {
                    state_dir,
                    endpoints,
                    secret_storage_location,
                } = cmd
                {
                    let dir = PathBuf::from(&state_dir);
                    if let Err(err) = fs::create_dir_all(&dir) {
                        let msg = format!("failed to create sync state_dir: {err}");
                        if frame.kind == FrameKind::Request {
                            let _ = zendia_service::write_frame(&mut ui_stream, &Frame::response_err(frame.id, &msg));
                        }
                        return Err(msg);
                    }
                    let sandbox_label = if enforce_sandbox {
                        match enter_sandbox(&SandboxProfile::SyncServer { state_dir: dir }) {
                            Ok(outcome) => format!("{outcome:?}"),
                            Err(err) => {
                                let msg = format!("failed to enter SyncServer sandbox: {err}");
                                if frame.kind == FrameKind::Request {
                                    let _ = zendia_service::write_frame(
                                        &mut ui_stream,
                                        &Frame::response_err(frame.id, &msg),
                                    );
                                }
                                return Err(msg);
                            }
                        }
                    } else {
                        "DisabledForTest".to_string()
                    };
                    break QueuedCommand::Init {
                        req_id: frame.id,
                        is_req: frame.kind == FrameKind::Request,
                        state_dir,
                        endpoints,
                        secret_storage_location,
                        enforce_sandbox,
                        pre_entered_sandbox_label: Some(sandbox_label),
                    };
                }
                early_frames.push(frame);
            }
            _ => {
                if frame.kind == FrameKind::Request {
                    let _ = zendia_service::write_frame(
                        &mut ui_stream,
                        &Frame::response_err(frame.id, format!("unknown op: {op}")),
                    );
                }
            }
        }
    };

    let runtime = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|e| format!("failed to start tokio runtime: {e}"))?,
    );

    let (done_tx, done_rx) = mpsc::channel::<()>();
    let (cmd_tx, mut cmd_rx) = tokio_mpsc::unbounded_channel::<QueuedCommand>();
    type ReadyState = (
        Arc<ServiceConnection>,
        tokio_mpsc::UnboundedSender<QueuedCommand>,
        SecretWaiters,
    );
    let ready: Arc<(Mutex<Option<ReadyState>>, Condvar)> = Arc::new((Mutex::new(None), Condvar::new()));

    let ready_for_cb = Arc::clone(&ready);
    let done_for_cb = done_tx.clone();
    let done_for_early = done_tx.clone();

    let conn = ServiceConnection::start(
        ui_stream,
        "zendia-sync-server-ipc",
        move |frame| {
            let (conn, cmd_tx, waiters) = {
                let (lock, cvar) = &*ready_for_cb;
                let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                while guard.is_none() {
                    guard = cvar.wait(guard).unwrap_or_else(|e| e.into_inner());
                }
                guard.as_ref().cloned().unwrap()
            };
            handle_frame(&conn, &cmd_tx, Some(waiters), &done_for_cb, enforce_sandbox, frame);
        },
        move || {
            let _ = done_tx.send(());
        },
    )
    .map_err(|e| format!("failed to start sync IPC reader: {e}"))?;

    let sync_rt = Arc::new(AsyncMutex::new(
        SyncRuntime::new(Arc::clone(&conn)).map_err(|e| format!("failed to create sync runtime: {e}"))?,
    ));
    let waiters = runtime.block_on(async { Arc::clone(&sync_rt.lock().await.secret_waiters) });

    let _ = cmd_tx.send(initial_init);
    for frame in early_frames {
        handle_frame(
            &conn,
            &cmd_tx,
            Some(Arc::clone(&waiters)),
            &done_for_early,
            enforce_sandbox,
            frame,
        );
    }

    // Single FIFO command worker so WebChannel messages (`fxaccounts:login` -> `fxaccounts:oauth_login`) and
    // `CoreToSync` commands never execute out of order (matching Firefox `FxAccountsWebChannel._lastPromise`).
    let worker_conn = Arc::clone(&conn);
    let worker_sync = Arc::clone(&sync_rt);
    runtime.spawn(async move {
        while let Some(item) = cmd_rx.recv().await {
            let mut guard = worker_sync.lock().await;
            match item {
                QueuedCommand::Init {
                    req_id,
                    is_req,
                    state_dir,
                    endpoints,
                    secret_storage_location,
                    enforce_sandbox,
                    pre_entered_sandbox_label,
                } => match guard
                    .init(
                        state_dir,
                        endpoints,
                        secret_storage_location,
                        enforce_sandbox,
                        pre_entered_sandbox_label,
                    )
                    .await
                {
                    Ok(sandbox) => {
                        if is_req {
                            let _ = worker_conn.send(&Frame::response_ok(req_id, json!({ "sandbox": sandbox })));
                        }
                    }
                    Err(err) => {
                        if is_req {
                            let _ = worker_conn.send(&Frame::response_err(req_id, err.to_string()));
                        }
                    }
                },
                QueuedCommand::Cmd(cmd) => {
                    guard.handle_command(cmd).await;
                }
            }
        }
    });

    {
        let (lock, cvar) = &*ready;
        *lock.lock().unwrap_or_else(|e| e.into_inner()) = Some((Arc::clone(&conn), cmd_tx, waiters));
        cvar.notify_all();
    }

    // Periodic scheduler task (checks every 1s whether a scheduled sync or verification check is due).
    let sched_sync = Arc::clone(&sync_rt);
    runtime.spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        loop {
            interval.tick().await;
            let mut guard = sched_sync.lock().await;
            let now = Instant::now();

            if !guard.meta.verified
                && !guard.meta.needs_reauth
                && guard.meta.uid.is_some()
                && guard.secrets.session_token.is_some()
            {
                let due = match guard.last_verification_check {
                    None => true,
                    Some(prev) => {
                        now.saturating_duration_since(prev) >= Duration::from_secs(VERIFICATION_POLL_INTERVAL_SECS)
                    }
                };
                if due {
                    guard.check_verification_status().await;
                }
            }

            if guard.syncing || !guard.meta.sync_enabled || guard.meta.needs_reauth {
                continue;
            }
            if let Some(until) = guard.backoff_until
                && now < until
            {
                continue;
            }
            if let Some(due) = guard.next_scheduled_sync
                && now >= due
            {
                guard.next_scheduled_sync = None;
                let req_id = guard.next_id();
                guard.emit(SyncToCore::RequestLocalSnapshot {
                    request_id: req_id,
                    reason: "scheduled".to_string(),
                });
            }
        }
    });

    let _ = done_rx.recv();
    Ok(())
}

fn handle_frame(
    conn: &Arc<ServiceConnection>,
    cmd_tx: &tokio_mpsc::UnboundedSender<QueuedCommand>,
    secret_waiters: Option<SecretWaiters>,
    done_tx: &mpsc::Sender<()>,
    enforce_sandbox: bool,
    frame: Frame,
) {
    if frame.kind != FrameKind::Request && frame.kind != FrameKind::Event {
        return;
    }
    let op = frame.op().unwrap_or_default();
    match op {
        "hello" => {
            let _ = conn.send(&Frame::response_ok(
                frame.id,
                json!({
                    "service": SYNC_SERVICE_NAME,
                    "protocolVersion": SYNC_PROTOCOL_VERSION,
                }),
            ));
        }
        "cmd" => {
            let Some(cmd_val) = frame.json.get("cmd").cloned() else {
                if frame.kind == FrameKind::Request {
                    let _ = conn.send(&Frame::response_err(frame.id, "missing `cmd` field"));
                }
                return;
            };
            let cmd: CoreToSync = match serde_json::from_value(cmd_val) {
                Ok(c) => c,
                Err(err) => {
                    if frame.kind == FrameKind::Request {
                        let _ = conn.send(&Frame::response_err(frame.id, format!("invalid cmd: {err}")));
                    }
                    return;
                }
            };

            // Deliver secret broker responses immediately without waiting for the FIFO command queue!
            if let CoreToSync::SecretResponse {
                request_id,
                value,
                error,
            } = cmd
            {
                if let Some(waiters) = secret_waiters
                    && let Some(tx) = waiters.lock().unwrap_or_else(|e| e.into_inner()).remove(&request_id)
                {
                    let res = match error {
                        Some(e) => Err(e),
                        None => Ok(value),
                    };
                    let _ = tx.send(res);
                }
                if frame.kind == FrameKind::Request {
                    let _ = conn.send(&Frame::response_ok(frame.id, json!({})));
                }
                return;
            }

            if matches!(cmd, CoreToSync::Shutdown) {
                if frame.kind == FrameKind::Request {
                    let _ = conn.send(&Frame::response_ok(frame.id, json!({})));
                }
                let _ = done_tx.send(());
                return;
            }

            let is_req = frame.kind == FrameKind::Request;
            let req_id = frame.id;

            if let CoreToSync::Init {
                state_dir,
                endpoints,
                secret_storage_location,
            } = cmd
            {
                let _ = cmd_tx.send(QueuedCommand::Init {
                    req_id,
                    is_req,
                    state_dir,
                    endpoints,
                    secret_storage_location,
                    enforce_sandbox,
                    pre_entered_sandbox_label: None,
                });
                return;
            }

            if is_req {
                let _ = conn.send(&Frame::response_ok(req_id, json!({})));
            }
            let _ = cmd_tx.send(QueuedCommand::Cmd(cmd));
        }
        _ => {
            if frame.kind == FrameKind::Request {
                let _ = conn.send(&Frame::response_err(frame.id, format!("unknown op: {op}")));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{DeviceCommandKeyPair, EcPublicJwk, KeyBundle, encrypt_jwe_ecdh_es_a256gcm};
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use zendia_sync_protocol::{
        BOOKMARK_ROOT_TOOLBAR_GUID, SyncDeviceType, SyncedBookmarkItem, SyncedLogin, SyncedOpenTab,
    };

    #[derive(Default)]
    struct FakeServerState {
        /// The `keys_jwk` from the sign-in URL: the account server keeps it from the authorize step, not the token request.
        keys_jwk: String,
        oldsync_kb: Option<KeyBundle>,
        oldsync_kid: String,
        remote_dev_keys: Option<DeviceCommandKeyPair>,
        registered_devices: Vec<Value>,
        invoked_commands: Vec<Value>,
        pending_incoming_commands: Vec<Value>,
        storage: HashMap<String, HashMap<String, Value>>,
        collection_ts: HashMap<String, f64>,
        meta_global: Option<Value>,
        crypto_keys: Option<Value>,
        destroyed_tokens: Vec<String>,
        recorded_requests: Vec<(String, String, String, String)>,
        tick: f64,
    }

    async fn read_http_request(
        stream: &mut tokio::net::TcpStream,
    ) -> Option<(String, String, HashMap<String, String>, Vec<u8>)> {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        let header_end = loop {
            let n = stream.read(&mut tmp).await.ok()?;
            if n == 0 {
                return None;
            }
            buf.extend_from_slice(&tmp[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let header_text = String::from_utf8_lossy(&buf[..header_end]).to_string();
        let mut lines = header_text.lines();
        let first = lines.next()?.to_string();
        let mut parts = first.split_whitespace();
        let method = parts.next()?.to_string();
        let path = parts.next()?.to_string();
        let mut content_len = 0usize;
        let mut headers = HashMap::new();
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                let key = k.trim().to_ascii_lowercase();
                let val = v.trim().to_string();
                if key == "content-length" {
                    content_len = val.parse().unwrap_or(0);
                }
                headers.insert(key, val);
            }
        }
        while buf.len() < header_end + content_len {
            let n = stream.read(&mut tmp).await.ok()?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
        }
        let body = buf[header_end..buf.len().min(header_end + content_len)].to_vec();
        Some((method, path, headers, body))
    }

    async fn write_http_response(
        stream: &mut tokio::net::TcpStream,
        status: u16,
        content_type: &str,
        extra_headers: &[(&str, String)],
        body: &[u8],
    ) {
        let reason = match status {
            200 => "OK",
            304 => "Not Modified",
            404 => "Not Found",
            _ => "Error",
        };
        let mut head = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n",
            body.len()
        );
        for (k, v) in extra_headers {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        head.push_str("\r\n");
        let _ = stream.write_all(head.as_bytes()).await;
        let _ = stream.write_all(body).await;
    }

    fn spawn_fake_sync_http(state: Arc<Mutex<FakeServerState>>) -> (String, std::thread::JoinHandle<()>) {
        let (addr_tx, addr_rx) = mpsc::channel::<String>();
        let handle = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async move {
                let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let addr = listener.local_addr().unwrap();
                let base = format!("http://127.0.0.1:{}", addr.port());
                let _ = addr_tx.send(base.clone());
                loop {
                    let Ok((mut stream, _)) = listener.accept().await else {
                        break;
                    };
                    let st = Arc::clone(&state);
                    let base_c = base.clone();
                    tokio::spawn(async move {
                        let Some((method, full_path, req_headers, body)) = read_http_request(&mut stream).await else {
                            return;
                        };
                        let path = full_path.split('?').next().unwrap_or(&full_path);
                        let (status, ctype, headers, resp_bytes) = {
                            let mut g = st.lock().unwrap_or_else(|e| e.into_inner());
                            g.recorded_requests.push((
                                method.clone(),
                                path.to_string(),
                                req_headers.get("user-agent").cloned().unwrap_or_default(),
                                req_headers.get("authorization").cloned().unwrap_or_default(),
                            ));
                            g.tick += 1.0;
                            let now_ts = 1_765_000_000.0 + g.tick;
                            let ts_hdr = vec![("X-Weave-Timestamp", format!("{now_ts:.2}"))];
                            match (method.as_str(), path) {
                                ("POST", "/v1/oauth/token") => {
                                    let req: Value = serde_json::from_slice(&body).unwrap_or_default();
                                    let grant = req.get("grant_type").and_then(|v| v.as_str()).unwrap_or("");
                                    if grant == "authorization_code" {
                                        let jwk_b64 = g.keys_jwk.clone();
                                        let jwk: EcPublicJwk =
                                            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(&jwk_b64).unwrap()).unwrap();
                                        let kb = g.oldsync_kb.as_ref().unwrap();
                                        let [enc_b64, hmac_b64] = kb.to_base64_pair();
                                        let mut raw_k = Vec::with_capacity(64);
                                        raw_k.extend_from_slice(
                                            &base64::engine::general_purpose::STANDARD.decode(&enc_b64).unwrap(),
                                        );
                                        raw_k.extend_from_slice(
                                            &base64::engine::general_purpose::STANDARD.decode(&hmac_b64).unwrap(),
                                        );
                                        let scoped = json!({
                                            SCOPE_OLD_SYNC: {
                                                "kid": g.oldsync_kid,
                                                "k": URL_SAFE_NO_PAD.encode(&raw_k),
                                                "kty": "oct",
                                                "scope": SCOPE_OLD_SYNC,
                                            }
                                        });
                                        let jwe =
                                            encrypt_jwe_ecdh_es_a256gcm(&jwk, scoped.to_string().as_bytes()).unwrap();
                                        let resp = json!({
                                            "access_token": "tok-access-initial",
                                            "refresh_token": "tok-refresh-1",
                                            "expires_in": 3600,
                                            "scope": format!("{SCOPE_OLD_SYNC} {SCOPE_PROFILE}"),
                                            "keys_jwe": jwe,
                                        });
                                        (200, "application/json", vec![], serde_json::to_vec(&resp).unwrap())
                                    } else {
                                        let scope = req.get("scope").and_then(|v| v.as_str()).unwrap_or(SCOPE_PROFILE);
                                        let resp = json!({
                                            "access_token": format!("tok-scoped-{scope}"),
                                            "expires_in": 3600,
                                            "scope": scope,
                                        });
                                        (200, "application/json", vec![], serde_json::to_vec(&resp).unwrap())
                                    }
                                }
                                ("POST", "/v1/oauth/destroy") => {
                                    let req: Value = serde_json::from_slice(&body).unwrap_or_default();
                                    if let Some(t) = req
                                        .get("refresh_token")
                                        .or_else(|| req.get("token"))
                                        .and_then(|v| v.as_str())
                                    {
                                        g.destroyed_tokens.push(t.to_string());
                                    }
                                    (200, "application/json", vec![], b"{}".to_vec())
                                }
                                ("GET", "/v1/profile") => {
                                    let resp = json!({
                                        "uid": "uid-test-1",
                                        "email": "ada@zendia.test",
                                        "displayName": "Ada Test",
                                        "avatar": format!("{base_c}/avatar.png"),
                                        "avatarDefault": false,
                                    });
                                    (
                                        200,
                                        "application/json",
                                        vec![("ETag", "\"etag-v1\"".to_string())],
                                        serde_json::to_vec(&resp).unwrap(),
                                    )
                                }
                                ("GET", "/avatar.png") => {
                                    // Minimal valid 1x1 PNG
                                    let png: Vec<u8> = vec![
                                        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0,
                                        0, 1, 8, 6, 0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 10, 73, 68, 65, 84, 120, 156,
                                        99, 0, 1, 0, 0, 5, 0, 1, 13, 10, 45, 180, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66,
                                        96, 130,
                                    ];
                                    (200, "image/png", vec![], png)
                                }
                                ("POST", "/v1/account/device") => {
                                    let req: Value = serde_json::from_slice(&body).unwrap_or_default();
                                    let dev = json!({
                                        "id": "dev-local-1",
                                        "name": req.get("name").and_then(|v| v.as_str()).unwrap_or("Zendia"),
                                        "type": "desktop",
                                        "isCurrentDevice": true,
                                        "lastAccessTime": 1_765_000_000_000u64,
                                        "availableCommands": req.get("availableCommands").cloned().unwrap_or(json!({})),
                                    });
                                    let mut dev = dev;
                                    for key in ["pushCallback", "pushPublicKey", "pushAuthKey"] {
                                        if let Some(value) = req.get(key) {
                                            dev[key] = value.clone();
                                        }
                                    }
                                    g.registered_devices
                                        .retain(|d| d.get("id").and_then(|v| v.as_str()) != Some("dev-local-1"));
                                    g.registered_devices.push(dev.clone());
                                    (200, "application/json", vec![], serde_json::to_vec(&dev).unwrap())
                                }
                                ("GET", "/v1/account/devices") => (
                                    200,
                                    "application/json",
                                    vec![],
                                    serde_json::to_vec(&g.registered_devices).unwrap(),
                                ),
                                ("POST", "/v1/account/device/destroy") => {
                                    (200, "application/json", vec![], b"{}".to_vec())
                                }
                                ("POST", "/v1/account/devices/invoke_command") => {
                                    let req: Value = serde_json::from_slice(&body).unwrap_or_default();
                                    g.invoked_commands.push(req);
                                    (200, "application/json", vec![], b"{}".to_vec())
                                }
                                ("GET", "/v1/account/device/commands") => {
                                    let msgs = std::mem::take(&mut g.pending_incoming_commands);
                                    let resp = json!({ "index": 1, "last": true, "messages": msgs });
                                    (200, "application/json", vec![], serde_json::to_vec(&resp).unwrap())
                                }
                                ("GET", "/1.0/sync/1.5") => {
                                    // Match Mozilla TokenServer (`tokenserver-auth`): reject the multi-scope
                                    // authorization_code token and require a single-scope `oldsync` token minted via
                                    // `grant_type: "fxa-credentials"`.
                                    let auth = req_headers.get("authorization").map(String::as_str).unwrap_or("");
                                    let expected = format!("Bearer tok-scoped-{SCOPE_OLD_SYNC}");
                                    if auth != expected {
                                        (
                                            401,
                                            "application/json",
                                            vec![],
                                            b"{\"status\":\"error\",\"errors\":[{\"description\":\"Unauthorized\"}]}"
                                                .to_vec(),
                                        )
                                    } else {
                                        let resp = json!({
                                            "id": "sync-hawk-id",
                                            "key": "sync-hawk-key",
                                            "api_endpoint": format!("{base_c}/storage/1.5/1"),
                                            "uid": 1,
                                            "duration": 300,
                                            "hashed_fxa_uid": "hashed-uid-1",
                                        });
                                        (200, "application/json", vec![], serde_json::to_vec(&resp).unwrap())
                                    }
                                }
                                ("GET", "/storage/1.5/1/info/collections") => (
                                    200,
                                    "application/json",
                                    ts_hdr,
                                    serde_json::to_vec(&g.collection_ts).unwrap(),
                                ),
                                ("GET", "/storage/1.5/1/storage/meta/global") => {
                                    if let Some(m) = &g.meta_global {
                                        (200, "application/json", ts_hdr, serde_json::to_vec(m).unwrap())
                                    } else {
                                        (404, "application/json", ts_hdr, b"{}".to_vec())
                                    }
                                }
                                ("PUT", "/storage/1.5/1/storage/meta/global") => {
                                    let mut v: Value = serde_json::from_slice(&body).unwrap_or_default();
                                    v["modified"] = json!(now_ts);
                                    g.meta_global = Some(v);
                                    g.collection_ts.insert("meta".to_string(), now_ts);
                                    (200, "application/json", ts_hdr, serde_json::to_vec(&now_ts).unwrap())
                                }
                                ("GET", "/storage/1.5/1/storage/crypto/keys") => {
                                    if let Some(k) = &g.crypto_keys {
                                        (200, "application/json", ts_hdr, serde_json::to_vec(k).unwrap())
                                    } else {
                                        (404, "application/json", ts_hdr, b"{}".to_vec())
                                    }
                                }
                                ("PUT", "/storage/1.5/1/storage/crypto/keys") => {
                                    let mut v: Value = serde_json::from_slice(&body).unwrap_or_default();
                                    v["modified"] = json!(now_ts);
                                    g.crypto_keys = Some(v);
                                    g.collection_ts.insert("crypto".to_string(), now_ts);
                                    (200, "application/json", ts_hdr, serde_json::to_vec(&now_ts).unwrap())
                                }
                                ("GET", p) if p.starts_with("/storage/1.5/1/storage/") => {
                                    let col = p.trim_start_matches("/storage/1.5/1/storage/");
                                    let items: Vec<Value> = g
                                        .storage
                                        .get(col)
                                        .map(|m| m.values().cloned().collect())
                                        .unwrap_or_default();
                                    (200, "application/json", ts_hdr, serde_json::to_vec(&items).unwrap())
                                }
                                ("POST", p) if p.starts_with("/storage/1.5/1/storage/") => {
                                    let col = p.trim_start_matches("/storage/1.5/1/storage/").to_string();
                                    let incoming: Vec<Value> = serde_json::from_slice(&body).unwrap_or_default();
                                    let mut success = Vec::new();
                                    let entry = g.storage.entry(col.clone()).or_default();
                                    for mut bso in incoming {
                                        if let Some(id) = bso.get("id").and_then(|v| v.as_str()).map(str::to_string) {
                                            bso["modified"] = json!(now_ts);
                                            entry.insert(id.clone(), bso);
                                            success.push(id);
                                        }
                                    }
                                    g.collection_ts.insert(col, now_ts);
                                    let resp = json!({ "modified": now_ts, "success": success, "failed": {} });
                                    (200, "application/json", ts_hdr, serde_json::to_vec(&resp).unwrap())
                                }
                                _ => (404, "application/json", vec![], b"{}".to_vec()),
                            }
                        };
                        write_http_response(&mut stream, status, ctype, &headers, &resp_bytes).await;
                    });
                }
            });
        });
        let base = addr_rx.recv().unwrap();
        (base, handle)
    }

    #[test]
    fn full_loopback_oauth_sync_send_tab_and_sign_out_flow() {
        let oldsync_kb = KeyBundle::new_random().unwrap();
        let oldsync_kid = format!("1765000000000-{}", URL_SAFE_NO_PAD.encode([42u8; 16]));
        let remote_dev_keys = DeviceCommandKeyPair::generate().unwrap();
        let enc_open_uri = remote_dev_keys
            .encrypt_public_bundle_for_fxa(&oldsync_kb, &oldsync_kid)
            .unwrap();
        let enc_close_uri = remote_dev_keys
            .encrypt_public_bundle_for_fxa(&oldsync_kb, &oldsync_kid)
            .unwrap();

        let fake_state = Arc::new(Mutex::new(FakeServerState {
            oldsync_kb: Some(oldsync_kb),
            oldsync_kid,
            remote_dev_keys: Some(remote_dev_keys),
            registered_devices: vec![json!({
                "id": "dev-pixel-remote",
                "name": "Pixel Phone",
                "type": "mobile",
                "isCurrentDevice": false,
                "lastAccessTime": 1_765_000_000_000u64,
                "availableCommands": {
                    CMD_OPEN_URI: enc_open_uri,
                    CMD_CLOSE_URI: enc_close_uri,
                }
            })],
            ..FakeServerState::default()
        }));

        let (base_url, _http_thread) = spawn_fake_sync_http(Arc::clone(&fake_state));
        let (ui_sock, svc_sock) = zendia_service::ipc_pair().unwrap();
        let svc_thread = std::thread::spawn(move || {
            let _ = run(svc_sock, false);
        });

        let (ev_tx, ev_rx) = mpsc::channel::<SyncToCore>();
        let keyring: Arc<Mutex<HashMap<String, String>>> = Arc::new(Mutex::new(HashMap::new()));
        let ui_conn_slot: Arc<Mutex<Option<Arc<ServiceConnection>>>> = Arc::new(Mutex::new(None));
        let keyring_cb = Arc::clone(&keyring);
        let ui_conn_cb = Arc::clone(&ui_conn_slot);

        let ui_conn = ServiceConnection::start(
            ui_sock,
            "test-sync-ui",
            move |frame| {
                if frame.kind == FrameKind::Event
                    && let Some(ev_val) = frame.json.get("syncEvent").cloned()
                    && let Ok(ev) = serde_json::from_value::<SyncToCore>(ev_val)
                {
                    // Auto-broker keyring requests right from the IPC callback just like SyncAdapter does!
                    match &ev {
                        SyncToCore::SecretGet { request_id, key } => {
                            let val = keyring_cb.lock().unwrap().get(key).cloned();
                            if let Some(c) = ui_conn_cb.lock().unwrap().as_ref() {
                                let _ = c.send_event(json!({
                                    "op": "cmd",
                                    "cmd": CoreToSync::SecretResponse { request_id: *request_id, value: val, error: None },
                                }));
                            }
                            return;
                        }
                        SyncToCore::SecretSet { request_id, key, value, .. } => {
                            keyring_cb.lock().unwrap().insert(key.clone(), value.clone());
                            if let Some(c) = ui_conn_cb.lock().unwrap().as_ref() {
                                let _ = c.send_event(json!({
                                    "op": "cmd",
                                    "cmd": CoreToSync::SecretResponse { request_id: *request_id, value: None, error: None },
                                }));
                            }
                            return;
                        }
                        SyncToCore::SecretDelete { request_id, key } => {
                            keyring_cb.lock().unwrap().remove(key);
                            if let Some(c) = ui_conn_cb.lock().unwrap().as_ref() {
                                let _ = c.send_event(json!({
                                    "op": "cmd",
                                    "cmd": CoreToSync::SecretResponse { request_id: *request_id, value: None, error: None },
                                }));
                            }
                            return;
                        }
                        _ => {}
                    }
                    let _ = ev_tx.send(ev);
                }
            },
            || {},
        )
        .unwrap();
        *ui_conn_slot.lock().unwrap() = Some(Arc::clone(&ui_conn));

        let send_cmd = |cmd: CoreToSync| {
            let _ = ui_conn.send_event(json!({ "op": "cmd", "cmd": cmd }));
        };

        let tmp_dir = std::env::temp_dir().join(format!(
            "zendia-sync-e2e-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let endpoints = SyncEndpoints {
            content_url: format!("{base_url}/content"),
            auth_url: format!("{base_url}/v1"),
            oauth_url: format!("{base_url}/v1"),
            profile_url: format!("{base_url}/v1"),
            token_server_url: format!("{base_url}/1.0/sync/1.5"),
            client_id: zendia_sync_protocol::FX_DESKTOP_CLIENT_ID.to_string(),
            ..SyncEndpoints::default()
        };

        // 1. Init
        send_cmd(CoreToSync::Init {
            state_dir: tmp_dir.to_string_lossy().to_string(),
            endpoints: endpoints.clone(),
            secret_storage_location: "in-memory test keyring".to_string(),
        });

        // 2. Begin sign-in -> capture OAuth URL and state
        send_cmd(CoreToSync::BeginOAuthFlow {
            entrypoint: "toolbar".to_string(),
            scopes: vec![SCOPE_OLD_SYNC.to_string(), SCOPE_PROFILE.to_string()],
            reauth_email: None,
        });
        let oauth_url = loop {
            match ev_rx.recv_timeout(Duration::from_secs(5)).unwrap() {
                SyncToCore::OpenUrl { url, .. } => break url,
                _ => continue,
            }
        };
        let parsed = url::Url::parse(&oauth_url).unwrap();
        let oauth_state = parsed
            .query_pairs()
            .find(|(k, _)| k == "state")
            .map(|(_, v)| v.to_string())
            .expect("missing OAuth state");
        fake_state.lock().unwrap().keys_jwk = parsed
            .query_pairs()
            .find(|(k, _)| k == "keys_jwk")
            .map(|(_, v)| v.to_string())
            .expect("missing keys_jwk");

        // 3. Simulate WebChannel handshake: fxa_status -> oauth_login
        let origin = base_url.clone();
        send_cmd(CoreToSync::WebChannelMessage {
            tab_id: 1,
            origin: origin.clone(),
            channel_id: FXA_WEBCHANNEL_ID.to_string(),
            command: "fxaccounts:fxa_status".to_string(),
            message_id: Some("m1".to_string()),
            data: json!({ "service": "sync" }),
            is_private: false,
        });
        let status_reply = loop {
            match ev_rx.recv_timeout(Duration::from_secs(5)).unwrap() {
                SyncToCore::WebChannelReply { message, .. } => break message,
                _ => continue,
            }
        };
        assert_eq!(status_reply["command"], "fxaccounts:fxa_status");
        assert!(
            status_reply["data"]["capabilities"]["engines"]
                .as_array()
                .unwrap()
                .len()
                >= 5
        );

        // As in Firefox, the account page sends the session with `fxaccounts:login` before the OAuth code.
        send_cmd(CoreToSync::WebChannelMessage {
            tab_id: 1,
            origin: origin.clone(),
            channel_id: FXA_WEBCHANNEL_ID.to_string(),
            command: "fxaccounts:login".to_string(),
            message_id: Some("m1b".to_string()),
            data: json!({
                "uid": "uid-test-1",
                "email": "ada@zendia.test",
                "sessionToken": "aa".repeat(32),
                "verified": true,
            }),
            is_private: false,
        });
        loop {
            match ev_rx.recv_timeout(Duration::from_secs(5)).unwrap() {
                SyncToCore::WebChannelReply { message, .. } if message["command"] == "fxaccounts:login" => {
                    assert_eq!(message["data"]["ok"], true);
                    break;
                }
                _ => continue,
            }
        }

        send_cmd(CoreToSync::WebChannelMessage {
            tab_id: 1,
            origin: origin.clone(),
            channel_id: FXA_WEBCHANNEL_ID.to_string(),
            command: "fxaccounts:oauth_login".to_string(),
            message_id: Some("m2".to_string()),
            data: json!({
                "code": "auth-code-123",
                "state": oauth_state,
                "action": "signin",
                "uid": "uid-test-1",
                "email": "ada@zendia.test",
                "sessionToken": "aa".repeat(32),
                "verified": true,
            }),
            is_private: false,
        });

        // Wait for initial RequestLocalSnapshot (proves OAuth exchange + JWE oldsync key decrypt + profile + devices succeeded!)
        let snap_req_id = loop {
            match ev_rx.recv_timeout(Duration::from_secs(5)).unwrap() {
                SyncToCore::RequestLocalSnapshot { request_id, .. } => break request_id,
                _ => continue,
            }
        };

        // Verify secrets were stored via keyring broker and NOT in signedInUser.json!
        assert!(keyring.lock().unwrap().contains_key(KEYRING_CREDENTIALS_KEY));
        let meta_text = fs::read_to_string(tmp_dir.join(ACCOUNT_META_FILE)).unwrap();
        assert!(
            !meta_text.contains("tok-refresh-1"),
            "refresh token leaked to signedInUser.json!"
        );
        assert!(
            !meta_text.contains(&"aa".repeat(32)),
            "sessionToken leaked to signedInUser.json!"
        );

        // 4. Supply a local snapshot with a bookmark, password, and open tab -> run full Sync 1.5 cycle
        let snapshot = SyncLocalSnapshot {
            bookmarks: vec![SyncedBookmarkItem {
                guid: "bm-local-111".to_string(),
                parent_guid: BOOKMARK_ROOT_TOOLBAR_GUID.to_string(),
                title: "Zendia Local Bookmark".to_string(),
                url: "https://zendia.example/docs".to_string(),
                position: 0,
                date_added_ms: 1_765_000_000_000,
                change_counter: 1,
            }],
            logins_unlocked: true,
            logins: vec![SyncedLogin {
                guid: "login-guid-1".to_string(),
                origin: "https://login.example".to_string(),
                form_action_origin: None,
                http_realm: None,
                username_field: "user".to_string(),
                password_field: "pass".to_string(),
                username: "ada".to_string(),
                password: "secret-password".to_string(),
                time_created_ms: 1_765_000_000_000,
                time_last_used_ms: 1_765_000_000_000,
                time_password_changed_ms: 1_765_000_000_000,
                times_used: 1,
                change_counter: 1,
            }],
            open_tabs: vec![SyncedOpenTab {
                title: "Zendia Active Tab".to_string(),
                url: "https://zendia.example/active".to_string(),
                icon: None,
                last_used_secs: 1_765_000_000,
                inactive: false,
                pinned: false,
                window_id: "w1".to_string(),
            }],
            ..SyncLocalSnapshot::default()
        };
        send_cmd(CoreToSync::ProvideLocalSnapshot {
            request_id: snap_req_id,
            snapshot: Box::new(snapshot),
        });

        // Wait for StateChanged with last_sync_unix
        let mut saw_synced_state = false;
        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline {
            if let Ok(ev) = ev_rx.recv_timeout(Duration::from_millis(200))
                && let SyncToCore::StateChanged { state } = ev
                && state.status == SyncAccountStatus::SignedIn
                && state.last_sync_unix.is_some()
                && !state.syncing
            {
                assert_eq!(state.email.as_deref(), Some("ada@zendia.test"));
                assert_eq!(state.display_name.as_deref(), Some("Ada Test"));
                assert!(
                    state
                        .avatar_data_url
                        .as_deref()
                        .unwrap_or("")
                        .starts_with("data:image/png;base64,")
                );
                assert!(
                    state
                        .devices
                        .iter()
                        .any(|d| d.id == "dev-pixel-remote" && d.device_type == SyncDeviceType::Mobile)
                );
                saw_synced_state = true;
                break;
            }
        }
        assert!(saw_synced_state, "initial sync did not complete with last_sync_unix");

        // Verify encrypted BSOs were uploaded to fake Sync Storage (ciphertext/IV/hmac present, cleartext NOT present!)
        {
            let g = fake_state.lock().unwrap();
            assert!(g.meta_global.is_some());
            assert!(g.crypto_keys.is_some());
            let bm_col = g.storage.get("bookmarks").expect("bookmarks collection uploaded");
            let bm_bso = bm_col.get("bm-local-111").expect("local bookmark BSO uploaded");
            let payload_str = bm_bso["payload"].as_str().unwrap();
            assert!(payload_str.contains("ciphertext") && payload_str.contains("hmac"));
            assert!(!payload_str.contains("Zendia Local Bookmark"), "BSO was not encrypted!");

            let pw_col = g.storage.get("passwords").expect("passwords collection uploaded");
            assert!(pw_col.contains_key("login-guid-1"));
            let pw_payload = pw_col["login-guid-1"]["payload"].as_str().unwrap();
            assert!(!pw_payload.contains("secret-password"), "password leaked in cleartext!");

            assert!(g.storage.contains_key("tabs"), "tabs collection uploaded");
            assert!(g.storage.contains_key("clients"), "clients collection uploaded");

            let fxa_token_req = g
                .recorded_requests
                .iter()
                .find(|(m, p, _, _)| m == "POST" && p == "/v1/oauth/token")
                .expect("recorded FxA /oauth/token POST");
            assert_eq!(fxa_token_req.2, crate::fxa::firefox_desktop_user_agent());
            assert!(
                fxa_token_req.3.contains("hash=\""),
                "FxA auth POST must keep Hawk payload hash"
            );

            let storage_post = g
                .recorded_requests
                .iter()
                .find(|(m, p, _, _)| m == "POST" && p == "/storage/1.5/1/storage/bookmarks")
                .expect("recorded Sync storage POST");
            assert_eq!(storage_post.2, crate::fxa::firefox_sync_user_agent());
            assert!(
                !storage_post.3.contains("hash=\""),
                "Sync 1.5 storage POST must omit Hawk payload hash"
            );
            let storage_put = g
                .recorded_requests
                .iter()
                .find(|(m, p, _, _)| m == "PUT" && p == "/storage/1.5/1/storage/meta/global")
                .expect("recorded Sync storage PUT");
            assert_eq!(storage_put.2, crate::fxa::firefox_sync_user_agent());
            assert!(
                !storage_put.3.contains("hash=\""),
                "Sync 1.5 storage PUT must omit Hawk payload hash"
            );
        }

        // 5. Send Tab & Close Tab to remote device (E2E aes128gcm encrypted!)
        send_cmd(CoreToSync::SendTab {
            url: "https://ladybird.org/".to_string(),
            title: "Ladybird".to_string(),
            target_device_id: Some("dev-pixel-remote".to_string()),
            private: false,
        });
        send_cmd(CoreToSync::CloseRemoteTab {
            target_device_id: "dev-pixel-remote".to_string(),
            url: "https://example.org/close-me".to_string(),
        });
        let wait_cmds_end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < wait_cmds_end {
            if fake_state.lock().unwrap().invoked_commands.len() >= 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        {
            let g = fake_state.lock().unwrap();
            assert_eq!(
                g.invoked_commands.len(),
                2,
                "expected open-uri and close-uri/v1 invokes"
            );
            let dev_keys = g.remote_dev_keys.as_ref().unwrap();
            let open_enc = g.invoked_commands[0]["payload"]["encrypted"].as_str().unwrap();
            let open_plain: Value =
                serde_json::from_slice(&dev_keys.decrypt_command_payload(open_enc).unwrap()).unwrap();
            assert_eq!(open_plain["entries"][0]["url"], "https://ladybird.org/");
            let close_enc = g.invoked_commands[1]["payload"]["encrypted"].as_str().unwrap();
            let close_plain: Value =
                serde_json::from_slice(&dev_keys.decrypt_command_payload(close_enc).unwrap()).unwrap();
            assert_eq!(close_plain["urls"][0], "https://example.org/close-me");
        }

        // 5b. Push: the device record carries the push subscription, and a pushed `command_received` fetches the
        //     tab another device sent at once.
        send_cmd(CoreToSync::SetPushSubscription {
            endpoint: "https://push.test/wpush/v2/abc".to_string(),
            public_key: "BPUBKEY".to_string(),
            auth_key: "AUTH".to_string(),
        });
        let push_end = Instant::now() + Duration::from_secs(5);
        let mut local_device = None;
        while Instant::now() < push_end {
            local_device = fake_state
                .lock()
                .unwrap()
                .registered_devices
                .iter()
                .find(|d| d["id"] == "dev-local-1" && d.get("pushCallback").is_some())
                .cloned();
            if local_device.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let local_device = local_device.expect("the device record carries the push subscription");
        assert_eq!(local_device["pushCallback"], "https://push.test/wpush/v2/abc");
        assert_eq!(local_device["pushPublicKey"], "BPUBKEY");
        assert_eq!(local_device["pushAuthKey"], "AUTH");
        {
            let mut g = fake_state.lock().unwrap();
            let bundle = DeviceCommandKeyPair::decrypt_remote_public_bundle(
                local_device["availableCommands"][CMD_OPEN_URI].as_str().unwrap(),
                g.oldsync_kb.as_ref().unwrap(),
                &g.oldsync_kid,
            )
            .unwrap();
            let plain = json!({ "entries": [{ "title": "Pushed", "url": "https://pushed.example/" }] });
            let encrypted =
                DeviceCommandKeyPair::encrypt_command_payload(&bundle, plain.to_string().as_bytes()).unwrap();
            g.pending_incoming_commands.push(json!({
                "index": 7,
                "data": {
                    "command": CMD_OPEN_URI,
                    "sender": "dev-pixel-remote",
                    "payload": { "encrypted": encrypted },
                },
            }));
        }
        send_cmd(CoreToSync::PushReceived {
            payload: json!({ "version": 1, "command": "fxaccounts:command_received", "data": { "index": 7 } })
                .to_string(),
        });
        let pushed_end = Instant::now() + Duration::from_secs(5);
        let mut pushed_tab = None;
        while Instant::now() < pushed_end {
            if let Ok(SyncToCore::IncomingTabs { tabs, .. }) = ev_rx.recv_timeout(Duration::from_millis(200)) {
                pushed_tab = tabs.first().map(|tab| tab.url.clone());
                break;
            }
        }
        assert_eq!(pushed_tab.as_deref(), Some("https://pushed.example/"));

        // 6. Sign Out -> destroys refresh token and wipes keyring entry
        send_cmd(CoreToSync::SignOut {
            delete_local_data: false,
            local_only: false,
        });
        let signed_out_end = Instant::now() + Duration::from_secs(5);
        let mut saw_signed_out = false;
        while Instant::now() < signed_out_end {
            if let Ok(SyncToCore::StateChanged { state }) = ev_rx.recv_timeout(Duration::from_millis(200))
                && state.status == SyncAccountStatus::SignedOut
            {
                saw_signed_out = true;
                break;
            }
        }
        assert!(saw_signed_out, "did not transition to SignedOut");
        assert!(!keyring.lock().unwrap().contains_key(KEYRING_CREDENTIALS_KEY));
        assert!(
            fake_state
                .lock()
                .unwrap()
                .destroyed_tokens
                .contains(&"tok-refresh-1".to_string())
        );

        send_cmd(CoreToSync::Shutdown);
        let _ = svc_thread.join();
        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn fetch_collection_follows_weave_next_offset_pagination() {
        let key = KeyBundle::new_random().unwrap();
        let bso1_payload = serde_json::to_string(&key.encrypt_cleartext(r#"{"id":"p1","val":1}"#).unwrap()).unwrap();
        let bso2_payload = serde_json::to_string(&key.encrypt_cleartext(r#"{"id":"p2","val":2}"#).unwrap()).unwrap();

        let (addr_tx, addr_rx) = mpsc::channel::<String>();
        let server = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async move {
                let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
                let _ = addr_tx.send(base);
                for _ in 0..2 {
                    let (mut stream, _) = listener.accept().await.unwrap();
                    let Some((_method, full_path, _headers, _body)) = read_http_request(&mut stream).await else {
                        break;
                    };
                    if full_path.contains("offset=page2") {
                        let body = serde_json::to_vec(&json!([
                            { "id": "p2", "modified": 1765000002.0, "payload": bso2_payload }
                        ]))
                        .unwrap();
                        write_http_response(
                            &mut stream,
                            200,
                            "application/json",
                            &[("X-Weave-Timestamp", "1765000002.00".to_string())],
                            &body,
                        )
                        .await;
                    } else {
                        let body = serde_json::to_vec(&json!([
                            { "id": "p1", "modified": 1765000001.0, "payload": bso1_payload }
                        ]))
                        .unwrap();
                        write_http_response(
                            &mut stream,
                            200,
                            "application/json",
                            &[
                                ("X-Weave-Timestamp", "1765000002.00".to_string()),
                                ("X-Weave-Next-Offset", "page2".to_string()),
                            ],
                            &body,
                        )
                        .await;
                    }
                }
            });
        });

        let base = addr_rx.recv().unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (items, max_ts) = rt.block_on(async move {
            let http = reqwest::Client::new();
            let token = SyncStorageToken {
                id: "id".to_string(),
                key: "key".to_string(),
                api_endpoint: format!("{base}/storage/1.5/1"),
                uid: 1,
                duration: 300,
                hashed_fxa_uid: String::new(),
                obtained_at_secs: now_unix_secs(),
            };
            let mut client = SyncStorageClient::new(&http, &token);
            client
                .fetch_collection(&crate::engine::CollectionRequest::new("bookmarks"), &key)
                .await
                .unwrap()
        });
        let _ = server.join();
        let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, vec!["p1", "p2"]);
        assert_eq!(max_ts.as_float_seconds(), 1_765_000_002.0);
    }

    #[test]
    fn signup_fifo_login_then_oauth_login_does_not_get_stuck_unverified() {
        let oldsync_kb = KeyBundle::new_random().unwrap();
        let oldsync_kid = format!("1765000000000-{}", URL_SAFE_NO_PAD.encode([9u8; 16]));
        let state = Arc::new(Mutex::new(FakeServerState {
            oldsync_kb: Some(oldsync_kb),
            oldsync_kid,
            ..FakeServerState::default()
        }));
        let (base_url, _http_thread) = spawn_fake_sync_http(Arc::clone(&state));
        let tmp_dir = std::env::temp_dir().join(format!(
            "zendia-sync-signup-test-{}-{}",
            std::process::id(),
            now_unix_secs()
        ));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).unwrap();

        let (ui_stream, svc_stream) = zendia_service::ipc_pair().unwrap();
        let svc_thread = std::thread::spawn(move || {
            let _ = run(svc_stream, false);
        });

        let keyring: Arc<Mutex<HashMap<String, String>>> = Arc::new(Mutex::new(HashMap::new()));
        let (ev_tx, ev_rx) = mpsc::channel::<SyncToCore>();
        let ui_conn_holder: Arc<Mutex<Option<Arc<ServiceConnection>>>> = Arc::new(Mutex::new(None));
        let ui_conn_ref = Arc::clone(&ui_conn_holder);
        let keyring_cb = Arc::clone(&keyring);

        let ui_conn = ServiceConnection::start(
            ui_stream,
            "test-sync-signup-ui",
            move |frame| {
                let Some(val) = frame.json.get("syncEvent").cloned() else {
                    return;
                };
                let Ok(ev) = serde_json::from_value::<SyncToCore>(val) else {
                    return;
                };
                match &ev {
                    SyncToCore::SecretGet { request_id, key } => {
                        let val = keyring_cb.lock().unwrap().get(key).cloned();
                        if let Some(c) = ui_conn_ref.lock().unwrap().as_ref() {
                            let _ = c.send_event(json!({
                                "op": "cmd",
                                "cmd": CoreToSync::SecretResponse {
                                    request_id: *request_id,
                                    value: val,
                                    error: None,
                                }
                            }));
                        }
                    }
                    SyncToCore::SecretSet {
                        request_id, key, value, ..
                    } => {
                        keyring_cb.lock().unwrap().insert(key.clone(), value.clone());
                        if let Some(c) = ui_conn_ref.lock().unwrap().as_ref() {
                            let _ = c.send_event(json!({
                                "op": "cmd",
                                "cmd": CoreToSync::SecretResponse {
                                    request_id: *request_id,
                                    value: None,
                                    error: None,
                                }
                            }));
                        }
                    }
                    _ => {}
                }
                let _ = ev_tx.send(ev);
            },
            || {},
        )
        .unwrap();
        *ui_conn_holder.lock().unwrap() = Some(Arc::clone(&ui_conn));

        let endpoints = SyncEndpoints {
            content_url: format!("{base_url}/content/"),
            auth_url: format!("{base_url}/v1"),
            oauth_url: format!("{base_url}/v1"),
            profile_url: format!("{base_url}/v1"),
            token_server_url: format!("{base_url}/1.0/sync/1.5"),
            storage_url_override: None,
            ..SyncEndpoints::default()
        };
        ui_conn
            .request_sync(
                json!({
                    "op": "cmd",
                    "cmd": CoreToSync::Init {
                        state_dir: tmp_dir.to_string_lossy().into_owned(),
                        endpoints: endpoints.clone(),
                        secret_storage_location: "TestKeyring".to_string(),
                    }
                }),
                Vec::new(),
                Duration::from_secs(5),
            )
            .unwrap();

        let _ = ui_conn.send_event(json!({
            "op": "cmd",
            "cmd": CoreToSync::BeginOAuthFlow {
                entrypoint: "settings".to_string(),
                scopes: vec![],
                reauth_email: None,
            }
        }));
        let open_url = loop {
            match ev_rx.recv_timeout(Duration::from_secs(5)).unwrap() {
                SyncToCore::OpenUrl { url, .. } => break url,
                _ => continue,
            }
        };
        let parsed = url::Url::parse(&open_url).unwrap();
        let oauth_state = parsed.query_pairs().find(|(k, _)| k == "state").unwrap().1.into_owned();
        let keys_jwk = parsed
            .query_pairs()
            .find(|(k, _)| k == "keys_jwk")
            .unwrap()
            .1
            .into_owned();
        state.lock().unwrap().keys_jwk = keys_jwk;

        let origin = endpoints.webchannel_origin();
        // Send `fxaccounts:login` (verified: false from /signup) and `fxaccounts:oauth_login` (from /confirm_signup_code)
        // back-to-back without waiting in between to exercise FIFO IPC ordering.
        let _ = ui_conn.send_event(json!({
            "op": "cmd",
            "cmd": CoreToSync::WebChannelMessage {
                tab_id: 1,
                origin: origin.clone(),
                channel_id: FXA_WEBCHANNEL_ID.to_string(),
                command: "fxaccounts:login".to_string(),
                message_id: Some("m-login-1".to_string()),
                data: json!({
                    "uid": "uid-signup-1",
                    "email": "newuser@example.org",
                    "sessionToken": "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff",
                    "verified": false,
                    "services": { "sync": { "offeredEngines": ["bookmarks"], "declinedEngines": [] } }
                }),
                is_private: false,
            }
        }));
        let _ = ui_conn.send_event(json!({
            "op": "cmd",
            "cmd": CoreToSync::WebChannelMessage {
                tab_id: 1,
                origin: origin.clone(),
                channel_id: FXA_WEBCHANNEL_ID.to_string(),
                command: "fxaccounts:oauth_login".to_string(),
                message_id: Some("m-oauth-1".to_string()),
                data: json!({
                    "code": "signup-code-123",
                    "state": oauth_state,
                    "action": "signup",
                }),
                is_private: false,
            }
        }));

        // Must transition to SignedIn (verified: true, sync_enabled: true).
        let signed_in_state = loop {
            if let SyncToCore::StateChanged { state: s } = ev_rx.recv_timeout(Duration::from_secs(5)).unwrap()
                && s.status == SyncAccountStatus::SignedIn
            {
                break *s;
            }
        };
        assert!(signed_in_state.verified);
        assert!(signed_in_state.sync_enabled);

        // Replaying `fxaccounts:login` with `verified: false` for the same uid & sessionToken must NOT downgrade!
        let _ = ui_conn.send_event(json!({
            "op": "cmd",
            "cmd": CoreToSync::WebChannelMessage {
                tab_id: 1,
                origin: origin.clone(),
                channel_id: FXA_WEBCHANNEL_ID.to_string(),
                command: "fxaccounts:login".to_string(),
                message_id: Some("m-login-replay".to_string()),
                data: json!({
                    "uid": "uid-signup-1",
                    "email": "newuser@example.org",
                    "sessionToken": "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff",
                    "verified": false,
                }),
                is_private: false,
            }
        }));
        let replayed = loop {
            if let SyncToCore::StateChanged { state: s } = ev_rx.recv_timeout(Duration::from_secs(5)).unwrap() {
                break *s;
            }
        };
        assert_eq!(replayed.status, SyncAccountStatus::SignedIn);
        assert!(replayed.verified);

        // Unknown OAuth state must surface `last_error` instead of failing silently.
        let _ = ui_conn.send_event(json!({
            "op": "cmd",
            "cmd": CoreToSync::WebChannelMessage {
                tab_id: 1,
                origin,
                channel_id: FXA_WEBCHANNEL_ID.to_string(),
                command: "fxaccounts:oauth_login".to_string(),
                message_id: Some("m-oauth-bad".to_string()),
                data: json!({
                    "code": "bad-code",
                    "state": "nonexistent-state",
                }),
                is_private: false,
            }
        }));
        let err_state = loop {
            if let SyncToCore::StateChanged { state: s } = ev_rx.recv_timeout(Duration::from_secs(5)).unwrap()
                && s.last_error.is_some()
            {
                break *s;
            }
        };
        assert!(err_state.last_error.as_deref().unwrap().contains("expired"));

        let _ = ui_conn.send_event(json!({ "op": "cmd", "cmd": CoreToSync::Shutdown }));
        drop(ui_conn);
        let _ = svc_thread.join();
        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn recovery_email_status_reconciles_verified_account_without_sync_key() {
        let (addr_tx, addr_rx) = mpsc::channel::<String>();
        let server = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async move {
                let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
                let _ = addr_tx.send(base);
                let mut attempts = 0;
                while attempts < 2 {
                    let Ok((mut stream, _)) = listener.accept().await else {
                        break;
                    };
                    let Some((_method, full_path, _headers, _body)) = read_http_request(&mut stream).await else {
                        continue;
                    };
                    if full_path.starts_with("/v1/recovery_email/status") {
                        attempts += 1;
                        if attempts == 1 {
                            // First attempt simulates Hawk clock skew (errno 111) to test automatic retry.
                            let body = serde_json::to_vec(&json!({
                                "code": 401,
                                "errno": 111,
                                "error": "Unauthorized",
                                "serverTime": now_unix_secs(),
                            }))
                            .unwrap();
                            write_http_response(&mut stream, 401, "application/json", &[], &body).await;
                        } else {
                            let body = serde_json::to_vec(&json!({
                                "email": "dmi5692@fatub.org",
                                "verified": true,
                                "emailVerified": true,
                                "sessionVerified": true,
                            }))
                            .unwrap();
                            write_http_response(&mut stream, 200, "application/json", &[], &body).await;
                        }
                    } else {
                        write_http_response(&mut stream, 404, "application/json", &[], b"{}").await;
                    }
                }
            });
        });

        let base_url = addr_rx.recv().unwrap();
        let tmp_dir = std::env::temp_dir().join(format!(
            "zendia-sync-reconcile-test-{}-{}",
            std::process::id(),
            now_unix_secs()
        ));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).unwrap();

        // Seed persisted unverified account without oldsync key (the exact stuck NotVerified state).
        let persisted = PersistedAccountMeta {
            version: 1,
            uid: Some("uid-stuck-1".to_string()),
            email: Some("dmi5692@fatub.org".to_string()),
            verified: false,
            sync_enabled: false,
            needs_reauth: false,
            has_ever_signed_in: true,
            device_name: "Test Device".to_string(),
            ..PersistedAccountMeta::default()
        };
        write_json_atomic(&tmp_dir.join(ACCOUNT_META_FILE), &persisted).unwrap();

        let (ui_stream, svc_stream) = zendia_service::ipc_pair().unwrap();
        let svc_thread = std::thread::spawn(move || {
            let _ = run(svc_stream, false);
        });

        let secrets_json = serde_json::to_string(&AccountSecrets {
            session_token: Some("00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff".to_string()),
            ..AccountSecrets::default()
        })
        .unwrap();
        let (ev_tx, ev_rx) = mpsc::channel::<SyncToCore>();
        let ui_conn_holder: Arc<Mutex<Option<Arc<ServiceConnection>>>> = Arc::new(Mutex::new(None));
        let ui_conn_ref = Arc::clone(&ui_conn_holder);

        let ui_conn = ServiceConnection::start(
            ui_stream,
            "test-sync-reconcile-ui",
            move |frame| {
                let Some(val) = frame.json.get("syncEvent").cloned() else {
                    return;
                };
                let Ok(ev) = serde_json::from_value::<SyncToCore>(val) else {
                    return;
                };
                match &ev {
                    SyncToCore::SecretGet { request_id, .. } => {
                        if let Some(c) = ui_conn_ref.lock().unwrap().as_ref() {
                            let _ = c.send_event(json!({
                                "op": "cmd",
                                "cmd": CoreToSync::SecretResponse {
                                    request_id: *request_id,
                                    value: Some(secrets_json.clone()),
                                    error: None,
                                }
                            }));
                        }
                    }
                    SyncToCore::SecretSet { request_id, .. } => {
                        if let Some(c) = ui_conn_ref.lock().unwrap().as_ref() {
                            let _ = c.send_event(json!({
                                "op": "cmd",
                                "cmd": CoreToSync::SecretResponse {
                                    request_id: *request_id,
                                    value: None,
                                    error: None,
                                }
                            }));
                        }
                    }
                    _ => {}
                }
                let _ = ev_tx.send(ev);
            },
            || {},
        )
        .unwrap();
        *ui_conn_holder.lock().unwrap() = Some(Arc::clone(&ui_conn));

        let endpoints = SyncEndpoints {
            content_url: format!("{base_url}/content/"),
            auth_url: format!("{base_url}/v1"),
            oauth_url: format!("{base_url}/v1"),
            profile_url: format!("{base_url}/v1"),
            token_server_url: format!("{base_url}/1.0/sync/1.5"),
            storage_url_override: None,
            ..SyncEndpoints::default()
        };
        ui_conn
            .request_sync(
                json!({
                    "op": "cmd",
                    "cmd": CoreToSync::Init {
                        state_dir: tmp_dir.to_string_lossy().into_owned(),
                        endpoints,
                        secret_storage_location: "TestKeyring".to_string(),
                    }
                }),
                Vec::new(),
                Duration::from_secs(5),
            )
            .unwrap();

        // Scheduler runs check_verification_status() within ~1s, retries errno 111, sees verified: true without sync key,
        // and transitions cleanly from NotVerified -> LoginFailed with actionable last_error.
        let reconciled = loop {
            if let SyncToCore::StateChanged { state: s } = ev_rx.recv_timeout(Duration::from_secs(5)).unwrap()
                && s.status == SyncAccountStatus::LoginFailed
            {
                break *s;
            }
        };
        assert!(
            reconciled
                .last_error
                .as_deref()
                .unwrap_or_default()
                .contains("confirmed")
        );

        // Starting an OAuth flow from this state must prefill the account email.
        let _ = ui_conn.send_event(json!({
            "op": "cmd",
            "cmd": CoreToSync::BeginOAuthFlow {
                entrypoint: "reauth".to_string(),
                scopes: vec![],
                reauth_email: None,
            }
        }));
        let open_url = loop {
            match ev_rx.recv_timeout(Duration::from_secs(5)).unwrap() {
                SyncToCore::OpenUrl { url, .. } => break url,
                _ => continue,
            }
        };
        assert!(open_url.contains("email=dmi5692%40fatub.org"));
        assert!(open_url.contains("keys_jwk="));
        assert!(open_url.contains("code_challenge="));

        let _ = ui_conn.send_event(json!({ "op": "cmd", "cmd": CoreToSync::Shutdown }));
        drop(ui_conn);
        let _ = svc_thread.join();
        let _ = server.join();
        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn fresh_profile_downloads_history_passwords_and_amo_addons_via_single_scope_token() {
        let oldsync_kb = KeyBundle::new_random().unwrap();
        let oldsync_kid = format!("1765000000000-{}", URL_SAFE_NO_PAD.encode([7u8; 16]));
        let coll_keys = crate::storage_client::CollectionKeys::new_random().unwrap();

        // Pre-populate server storage with meta/global, crypto/keys, history, passwords, and an AMO add-on
        // as if a previous profile had already synced them.
        let mg = new_meta_global(
            &[
                ("clients", 1),
                ("prefs", 2),
                ("passwords", 1),
                ("tabs", 1),
                ("bookmarks", 2),
                ("addons", 1),
                ("forms", 1),
                ("history", 1),
                ("spaces", 3),
                ("extension-storage", 1),
            ],
            Vec::new(),
        )
        .unwrap();
        let mg_bso = json!({
            "id": "global",
            "modified": 1_765_000_000.0,
            "payload": serde_json::to_string(&mg).unwrap(),
        });
        let keys_enc = oldsync_kb
            .encrypt_cleartext(&serde_json::to_string(&coll_keys.to_cleartext_json()).unwrap())
            .unwrap();
        let keys_bso = json!({
            "id": "keys",
            "modified": 1_765_000_000.0,
            "payload": serde_json::to_string(&keys_enc).unwrap(),
        });

        let hist_enc = coll_keys
            .default_key
            .encrypt_cleartext(
                &json!({
                    "id": "hist-prev-01",
                    "histUri": "https://example.org/previous-visit",
                    "title": "Previous Visit",
                    "visits": [{ "date": 1_765_000_000_000_000u64, "type": 1 }]
                })
                .to_string(),
            )
            .unwrap();
        let pwd_enc = coll_keys
            .default_key
            .encrypt_cleartext(
                &json!({
                    "id": "pwd-prev-01",
                    "hostname": "https://login.example.org",
                    "formSubmitURL": "https://login.example.org",
                    "username": "dmi5692",
                    "password": "secret-password",
                    "usernameField": "user",
                    "passwordField": "pass",
                    "timeCreated": 1_765_000_000_000u64,
                    "timeLastUsed": 1_765_000_000_000u64,
                    "timePasswordChanged": 1_765_000_000_000u64,
                    "timesUsed": 3
                })
                .to_string(),
            )
            .unwrap();
        let addon_enc = coll_keys
            .default_key
            .encrypt_cleartext(
                &json!({
                    "id": "addon-prev-1",
                    "addonID": "uBlock0@raymondhill.net",
                    "applicationID": crate::engines::standard::FIREFOX_APP_ID,
                    "enabled": true,
                    "source": "amo"
                })
                .to_string(),
            )
            .unwrap();

        let mut storage: HashMap<String, HashMap<String, Value>> = HashMap::new();
        storage.entry("history".to_string()).or_default().insert(
            "hist-prev-01".to_string(),
            json!({
                "id": "hist-prev-01",
                "modified": 1_765_000_001.0,
                "payload": serde_json::to_string(&hist_enc).unwrap(),
            }),
        );
        storage.entry("passwords".to_string()).or_default().insert(
            "pwd-prev-01".to_string(),
            json!({
                "id": "pwd-prev-01",
                "modified": 1_765_000_001.0,
                "payload": serde_json::to_string(&pwd_enc).unwrap(),
            }),
        );
        storage.entry("addons".to_string()).or_default().insert(
            "addon-prev-1".to_string(),
            json!({
                "id": "addon-prev-1",
                "modified": 1_765_000_001.0,
                "payload": serde_json::to_string(&addon_enc).unwrap(),
            }),
        );
        let mut collection_ts = HashMap::new();
        collection_ts.insert("meta".to_string(), 1_765_000_000.0);
        collection_ts.insert("crypto".to_string(), 1_765_000_000.0);
        collection_ts.insert("history".to_string(), 1_765_000_001.0);
        collection_ts.insert("passwords".to_string(), 1_765_000_001.0);
        collection_ts.insert("addons".to_string(), 1_765_000_001.0);

        let fake_state = Arc::new(Mutex::new(FakeServerState {
            oldsync_kb: Some(oldsync_kb),
            oldsync_kid,
            meta_global: Some(mg_bso),
            crypto_keys: Some(keys_bso),
            storage,
            collection_ts,
            ..FakeServerState::default()
        }));
        let (base_url, _http_thread) = spawn_fake_sync_http(Arc::clone(&fake_state));

        let tmp_dir = std::env::temp_dir().join(format!(
            "zendia-sync-fresh-dl-{}-{}",
            std::process::id(),
            now_unix_secs()
        ));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).unwrap();

        let (ui_stream, svc_stream) = zendia_service::ipc_pair().unwrap();
        let svc_thread = std::thread::spawn(move || {
            let _ = run(svc_stream, false);
        });

        let keyring: Arc<Mutex<HashMap<String, String>>> = Arc::new(Mutex::new(HashMap::new()));
        let (ev_tx, ev_rx) = mpsc::channel::<SyncToCore>();
        let ui_conn_holder: Arc<Mutex<Option<Arc<ServiceConnection>>>> = Arc::new(Mutex::new(None));
        let ui_conn_ref = Arc::clone(&ui_conn_holder);
        let keyring_cb = Arc::clone(&keyring);

        let ui_conn = ServiceConnection::start(
            ui_stream,
            "test-sync-fresh-dl-ui",
            move |frame| {
                let Some(val) = frame.json.get("syncEvent").cloned() else {
                    return;
                };
                let Ok(ev) = serde_json::from_value::<SyncToCore>(val) else {
                    return;
                };
                match &ev {
                    SyncToCore::SecretGet { request_id, key } => {
                        let val = keyring_cb.lock().unwrap().get(key).cloned();
                        if let Some(c) = ui_conn_ref.lock().unwrap().as_ref() {
                            let _ = c.send_event(json!({
                                "op": "cmd",
                                "cmd": CoreToSync::SecretResponse { request_id: *request_id, value: val, error: None }
                            }));
                        }
                    }
                    SyncToCore::SecretSet {
                        request_id, key, value, ..
                    } => {
                        keyring_cb.lock().unwrap().insert(key.clone(), value.clone());
                        if let Some(c) = ui_conn_ref.lock().unwrap().as_ref() {
                            let _ = c.send_event(json!({
                                "op": "cmd",
                                "cmd": CoreToSync::SecretResponse { request_id: *request_id, value: None, error: None }
                            }));
                        }
                    }
                    SyncToCore::RequestLocalSnapshot { request_id, .. } => {
                        // Fresh empty profile with logins unlocked.
                        let snap = SyncLocalSnapshot {
                            logins_unlocked: true,
                            ..SyncLocalSnapshot::default()
                        };
                        if let Some(c) = ui_conn_ref.lock().unwrap().as_ref() {
                            let _ = c.send_event(json!({
                                "op": "cmd",
                                "cmd": CoreToSync::ProvideLocalSnapshot {
                                    request_id: *request_id,
                                    snapshot: Box::new(snap),
                                }
                            }));
                        }
                    }
                    _ => {}
                }
                let _ = ev_tx.send(ev);
            },
            || {},
        )
        .unwrap();
        *ui_conn_holder.lock().unwrap() = Some(Arc::clone(&ui_conn));

        let endpoints = SyncEndpoints {
            content_url: format!("{base_url}/content/"),
            auth_url: format!("{base_url}/v1"),
            oauth_url: format!("{base_url}/v1"),
            profile_url: format!("{base_url}/v1"),
            token_server_url: format!("{base_url}/1.0/sync/1.5"),
            storage_url_override: None,
            ..SyncEndpoints::default()
        };
        ui_conn
            .request_sync(
                json!({
                    "op": "cmd",
                    "cmd": CoreToSync::Init {
                        state_dir: tmp_dir.to_string_lossy().into_owned(),
                        endpoints: endpoints.clone(),
                        secret_storage_location: "TestKeyring".to_string(),
                    }
                }),
                Vec::new(),
                Duration::from_secs(5),
            )
            .unwrap();

        let _ = ui_conn.send_event(json!({
            "op": "cmd",
            "cmd": CoreToSync::BeginOAuthFlow {
                entrypoint: "settings".to_string(),
                scopes: vec![],
                reauth_email: None,
            }
        }));
        let open_url = loop {
            if let SyncToCore::OpenUrl { url, .. } = ev_rx.recv_timeout(Duration::from_secs(5)).unwrap() {
                break url;
            }
        };
        let parsed = url::Url::parse(&open_url).unwrap();
        let oauth_state = parsed.query_pairs().find(|(k, _)| k == "state").unwrap().1.into_owned();
        let keys_jwk = parsed
            .query_pairs()
            .find(|(k, _)| k == "keys_jwk")
            .unwrap()
            .1
            .into_owned();
        fake_state.lock().unwrap().keys_jwk = keys_jwk;

        let origin = endpoints.webchannel_origin();
        let _ = ui_conn.send_event(json!({
            "op": "cmd",
            "cmd": CoreToSync::WebChannelMessage {
                tab_id: 1,
                origin: origin.clone(),
                channel_id: FXA_WEBCHANNEL_ID.to_string(),
                command: "fxaccounts:login".to_string(),
                message_id: Some("m-login".to_string()),
                data: json!({
                    "uid": "uid-fresh-1",
                    "email": "fresh@example.org",
                    "sessionToken": "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff",
                    "verified": true,
                }),
                is_private: false,
            }
        }));
        let _ = ui_conn.send_event(json!({
            "op": "cmd",
            "cmd": CoreToSync::WebChannelMessage {
                tab_id: 1,
                origin,
                channel_id: FXA_WEBCHANNEL_ID.to_string(),
                command: "fxaccounts:oauth_login".to_string(),
                message_id: Some("m-oauth".to_string()),
                data: json!({ "code": "code-fresh", "state": oauth_state }),
                is_private: false,
            }
        }));

        let mut downloaded_delta = None;
        let mut saw_last_sync = false;
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && (downloaded_delta.is_none() || !saw_last_sync) {
            if let Ok(ev) = ev_rx.recv_timeout(Duration::from_millis(500)) {
                match ev {
                    SyncToCore::ApplyRemoteChanges { delta } => downloaded_delta = Some(*delta),
                    SyncToCore::StateChanged { state } if state.last_sync_unix.is_some() => {
                        saw_last_sync = true;
                    }
                    _ => {}
                }
            }
        }

        assert!(
            saw_last_sync,
            "fresh profile must record last_sync_unix after initial sync"
        );
        let delta = downloaded_delta.expect("fresh profile must receive downloaded SyncRemoteDelta");
        assert!(
            delta
                .upsert_history
                .iter()
                .any(|h| h.url == "https://example.org/previous-visit"),
            "previous history must be downloaded"
        );
        assert!(
            delta
                .upsert_logins
                .iter()
                .any(|l| l.username == "dmi5692" && l.password == "secret-password"),
            "previous saved passwords must be downloaded"
        );
        assert!(
            delta
                .upsert_extensions
                .iter()
                .any(|e| e.id == "uBlock0@raymondhill.net" && e.enabled),
            "previous AMO add-ons must be downloaded for auto-install"
        );
        // Verify Chrome Web Store `zendia-extensions` was NOT queried/uploaded.
        {
            let g = fake_state.lock().unwrap();
            assert!(
                !g.recorded_requests
                    .iter()
                    .any(|(_, p, _, _)| p.contains("zendia-extensions")),
                "Chrome Web Store zendia-extensions collection must not be synced"
            );
        }

        let _ = ui_conn.send_event(json!({ "op": "cmd", "cmd": CoreToSync::Shutdown }));
        drop(ui_conn);
        let _ = svc_thread.join();
        let _ = fs::remove_dir_all(&tmp_dir);
    }
}
