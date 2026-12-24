/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Firefox Sync 1.5 collection engines (`clients`, `prefs`, `zendia-prefs`, `passwords`, `tabs`, `bookmarks`,
//! `addons`, `zendia-extensions`, `addresses`, `creditcards`, `forms`, `history`, `extension-storage`), all
//! implementing [`crate::engine::SyncEngine`].

use crate::engine::{
    ClientData, CollectionRequest, EngineSyncAssociation, EngineTelemetry, Guid, IncomingBso, OutgoingBso,
    RemoteClient, ServerTimestamp, SyncEngine,
};
use crate::engines::EngineSyncState;
use crate::fxa::is_filtered_tab_scheme;
use crate::storage_client::now_unix_secs;
use anyhow::Result;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use zendia_sync_protocol::{
    BOOKMARK_ROOT_MENU_GUID, BOOKMARK_ROOT_MOBILE_GUID, BOOKMARK_ROOT_TOOLBAR_GUID, BOOKMARK_ROOT_UNFILED_GUID,
    SyncDeviceType, SyncExtensionSource, SyncLocalSnapshot, SyncRemoteDelta, SyncedAddress, SyncedBookmarkFolder,
    SyncedBookmarkItem, SyncedCreditCard, SyncedDeviceTabs, SyncedExtension, SyncedFormHistory, SyncedHistoryPlace,
    SyncedLogin, SyncedRemoteTab, SyncedVisit, SyncedWebExtStorage,
};

/// Firefox desktop application ID used in `prefs` WBO ID and `addons` records (`Services.appinfo.ID`).
pub const FIREFOX_APP_ID: &str = "{ec8030f7-c20a-464f-9b0e-13a3a9e97384}";
const CLIENTS_TTL_SECS: u32 = 15_552_000; // 180 days
const FORMS_TTL_SECS: u32 = 94_608_000; // 3 years
const HISTORY_TTL_SECS: u32 = 5_184_000; // 60 days
const HISTORY_MAX_RECORDS: usize = 5000;
const VISITS_KEPT: usize = 20;

fn json_u64(val: Option<&Value>) -> Option<u64> {
    match val {
        Some(Value::Number(n)) => n.as_u64().or_else(|| {
            n.as_f64()
                .filter(|f| f.is_finite() && *f >= 0.0)
                .map(|f| f.round() as u64)
        }),
        _ => None,
    }
}

fn firefox_client_os() -> &'static str {
    match std::env::consts::OS {
        "windows" => "WINNT",
        "macos" => "Darwin",
        "linux" => "Linux",
        other => other,
    }
}

fn default_collection_request(
    collection: &'static str,
    last_sync: ServerTimestamp,
    server_timestamp: ServerTimestamp,
    limit: Option<usize>,
) -> Option<CollectionRequest> {
    if server_timestamp > ServerTimestamp::ZERO && server_timestamp <= last_sync {
        return None;
    }
    let mut req = CollectionRequest::new(collection).newer_than(last_sync);
    if let Some(lim) = limit {
        req = req.limit(lim);
    }
    Some(req)
}

// =====================================================================================================================
// 1. `clients` (v1, always synced first)

pub struct ClientsEngine<'a> {
    pub state: &'a mut EngineSyncState,
    pub local_client_id: String,
    pub device_name: String,
    pub fxa_device_id: Option<String>,
    pub out_clients: &'a mut ClientData,
    staged: Vec<IncomingBso>,
}

impl<'a> ClientsEngine<'a> {
    pub fn new(
        state: &'a mut EngineSyncState,
        local_client_id: String,
        device_name: String,
        fxa_device_id: Option<String>,
        out_clients: &'a mut ClientData,
    ) -> Self {
        Self {
            state,
            local_client_id,
            device_name,
            fxa_device_id,
            out_clients,
            staged: Vec::new(),
        }
    }
}

impl SyncEngine for ClientsEngine<'_> {
    fn collection_name(&self) -> &'static str {
        "clients"
    }

    fn sync_started(&mut self) -> Result<()> {
        self.staged.clear();
        Ok(())
    }

    fn stage_incoming(&mut self, inbound: Vec<IncomingBso>, _telem: &mut EngineTelemetry) -> Result<()> {
        self.staged.extend(inbound);
        Ok(())
    }

    fn apply(&mut self, timestamp: ServerTimestamp, telem: &mut EngineTelemetry) -> Result<Vec<OutgoingBso>> {
        self.out_clients.local_client_id = self.local_client_id.clone();
        for bso in self.staged.drain(..) {
            if bso.deleted {
                self.out_clients.recent_clients.remove(&bso.id);
                continue;
            }
            if bso.id == self.local_client_id {
                continue;
            }
            let name = bso
                .payload
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("Remote Device")
                .to_string();
            let dev_type = bso
                .payload
                .get("type")
                .and_then(|v| v.as_str())
                .map(SyncDeviceType::parse_fxa)
                .unwrap_or(SyncDeviceType::Desktop);
            let fxa_device_id = bso
                .payload
                .get("fxaDeviceId")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            self.out_clients.recent_clients.insert(
                bso.id,
                RemoteClient {
                    fxa_device_id,
                    device_name: name,
                    device_type: dev_type,
                },
            );
            telem.incoming_applied += 1;
        }
        self.state.last_sync = self.state.last_sync.max(timestamp);

        let local_record = json!({
            "id": self.local_client_id,
            "name": self.device_name,
            "type": "desktop",
            "commands": [],
            "version": "160.0",
            "protocols": ["1.5"],
            "os": firefox_client_os(),
            "application": "Zendia",
            "fxaDeviceId": self.fxa_device_id,
        });
        Ok(vec![
            OutgoingBso::from_cleartext(self.local_client_id.clone(), local_record).with_ttl(CLIENTS_TTL_SECS),
        ])
    }

    fn set_uploaded(&mut self, new_timestamp: ServerTimestamp, _ids: Vec<Guid>) -> Result<()> {
        self.state.last_sync = self.state.last_sync.max(new_timestamp);
        Ok(())
    }

    fn get_collection_request(&self, _server_timestamp: ServerTimestamp) -> Result<Option<CollectionRequest>> {
        // Always refresh full client records so remote names and types stay current.
        Ok(Some(CollectionRequest::new("clients")))
    }

    fn get_sync_assoc(&self) -> Result<EngineSyncAssociation> {
        Ok(self.state.assoc.clone())
    }

    fn reset(&mut self, assoc: &EngineSyncAssociation) -> Result<()> {
        self.state.assoc = assoc.clone();
        self.state.last_sync = ServerTimestamp::ZERO;
        Ok(())
    }

    fn wipe(&mut self) -> Result<()> {
        self.out_clients.recent_clients.clear();
        Ok(())
    }
}

// =====================================================================================================================
// 2. `prefs` (v2, Firefox/Zen synced prefs) & `zendia-prefs` (v1, Zendia-only prefs)

pub fn firefox_prefs_wbo_id() -> String {
    URL_SAFE_NO_PAD.encode(FIREFOX_APP_ID.as_bytes())
}

fn is_disallowed_pref_value(name: &str, value: &Value) -> bool {
    if name == "services.sync.prefs.dangerously_allow_arbitrary" {
        return true;
    }
    if let Some(s) = value.as_str() {
        let lower = s.to_ascii_lowercase();
        return lower.starts_with("moz-extension:")
            || lower.starts_with("blob:")
            || lower.starts_with("data:")
            || lower.starts_with("file:");
    }
    false
}

pub struct PrefsEngine<'a> {
    pub state: &'a mut EngineSyncState,
    pub local_prefs: &'a BTreeMap<String, Value>,
    pub out_prefs: &'a mut BTreeMap<String, Value>,
    pub collection: &'static str,
    pub version: u32,
    pub record_id: String,
    staged: Vec<IncomingBso>,
}

impl<'a> PrefsEngine<'a> {
    pub fn firefox(
        state: &'a mut EngineSyncState,
        local_prefs: &'a BTreeMap<String, Value>,
        out_prefs: &'a mut BTreeMap<String, Value>,
    ) -> Self {
        Self {
            state,
            local_prefs,
            out_prefs,
            collection: "prefs",
            version: 2,
            record_id: firefox_prefs_wbo_id(),
            staged: Vec::new(),
        }
    }

    pub fn zendia(
        state: &'a mut EngineSyncState,
        local_prefs: &'a BTreeMap<String, Value>,
        out_prefs: &'a mut BTreeMap<String, Value>,
    ) -> Self {
        Self {
            state,
            local_prefs,
            out_prefs,
            collection: "zendia-prefs",
            version: 1,
            record_id: "zendia-settings".to_string(),
            staged: Vec::new(),
        }
    }
}

impl SyncEngine for PrefsEngine<'_> {
    fn collection_name(&self) -> &'static str {
        self.collection
    }

    fn engine_version(&self) -> u32 {
        self.version
    }

    fn sync_started(&mut self) -> Result<()> {
        self.staged.clear();
        Ok(())
    }

    fn stage_incoming(&mut self, inbound: Vec<IncomingBso>, _telem: &mut EngineTelemetry) -> Result<()> {
        self.staged.extend(inbound);
        Ok(())
    }

    fn apply(&mut self, timestamp: ServerTimestamp, telem: &mut EngineTelemetry) -> Result<Vec<OutgoingBso>> {
        let mut merged = self.local_prefs.clone();
        for bso in self.staged.drain(..) {
            if bso.deleted || bso.id != self.record_id {
                continue;
            }
            if let Some(val_map) = bso.payload.get("value").and_then(|v| v.as_object()) {
                for (k, v) in val_map {
                    if k.starts_with("services.sync.prefs.sync.") || is_disallowed_pref_value(k, v) || v.is_null() {
                        continue;
                    }
                    if self.local_prefs.get(k) != Some(v) {
                        self.out_prefs.insert(k.clone(), v.clone());
                    }
                    merged.insert(k.clone(), v.clone());
                }
                telem.incoming_applied += 1;
            }
        }
        self.state.last_sync = self.state.last_sync.max(timestamp);

        let mut value_obj = Map::new();
        for (k, v) in &merged {
            if is_disallowed_pref_value(k, v) {
                continue;
            }
            value_obj.insert(k.clone(), v.clone());
            if self.collection == "prefs" {
                value_obj.insert(format!("services.sync.prefs.sync.{k}"), Value::Bool(true));
            }
        }
        if value_obj.is_empty() {
            return Ok(Vec::new());
        }
        Ok(vec![OutgoingBso::from_cleartext(
            self.record_id.clone(),
            json!({
                "id": self.record_id,
                "value": value_obj,
            }),
        )])
    }

    fn set_uploaded(&mut self, new_timestamp: ServerTimestamp, _ids: Vec<Guid>) -> Result<()> {
        self.state.last_sync = self.state.last_sync.max(new_timestamp);
        Ok(())
    }

    fn get_collection_request(&self, server_timestamp: ServerTimestamp) -> Result<Option<CollectionRequest>> {
        Ok(default_collection_request(
            self.collection,
            self.state.last_sync,
            server_timestamp,
            None,
        ))
    }

    fn get_sync_assoc(&self) -> Result<EngineSyncAssociation> {
        Ok(self.state.assoc.clone())
    }

    fn reset(&mut self, assoc: &EngineSyncAssociation) -> Result<()> {
        self.state.assoc = assoc.clone();
        self.state.last_sync = ServerTimestamp::ZERO;
        Ok(())
    }

    fn wipe(&mut self) -> Result<()> {
        Ok(())
    }
}

// =====================================================================================================================
// 3. `passwords` (v1)

pub struct PasswordsEngine<'a> {
    pub state: &'a mut EngineSyncState,
    pub snapshot: &'a SyncLocalSnapshot,
    pub delta: &'a mut SyncRemoteDelta,
    staged: Vec<IncomingBso>,
}

impl<'a> PasswordsEngine<'a> {
    pub fn new(
        state: &'a mut EngineSyncState,
        snapshot: &'a SyncLocalSnapshot,
        delta: &'a mut SyncRemoteDelta,
    ) -> Self {
        Self {
            state,
            snapshot,
            delta,
            staged: Vec::new(),
        }
    }
}

impl SyncEngine for PasswordsEngine<'_> {
    fn collection_name(&self) -> &'static str {
        "passwords"
    }

    fn sync_started(&mut self) -> Result<()> {
        self.staged.clear();
        Ok(())
    }

    fn stage_incoming(&mut self, inbound: Vec<IncomingBso>, _telem: &mut EngineTelemetry) -> Result<()> {
        self.staged.extend(inbound);
        Ok(())
    }

    fn apply(&mut self, timestamp: ServerTimestamp, telem: &mut EngineTelemetry) -> Result<Vec<OutgoingBso>> {
        if !self.snapshot.logins_unlocked {
            return Ok(Vec::new());
        }
        let local_by_guid: HashMap<&str, &SyncedLogin> =
            self.snapshot.logins.iter().map(|l| (l.guid.as_str(), l)).collect();
        let deleted_local: HashSet<&str> = self.snapshot.deleted_login_guids.iter().map(String::as_str).collect();
        let mut remote_won = HashSet::new();

        for bso in self.staged.drain(..) {
            if bso.deleted {
                if local_by_guid.contains_key(bso.id.as_str()) {
                    self.delta.delete_login_guids.push(bso.id.clone());
                }
                remote_won.insert(bso.id);
                telem.incoming_applied += 1;
                continue;
            }
            if deleted_local.contains(bso.id.as_str()) {
                continue;
            }
            let Some(origin) = bso
                .payload
                .get("hostname")
                .or_else(|| bso.payload.get("origin"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            else {
                telem.incoming_failed += 1;
                continue;
            };
            let remote = SyncedLogin {
                guid: bso.id.clone(),
                origin: origin.to_string(),
                form_action_origin: bso
                    .payload
                    .get("formSubmitURL")
                    .or_else(|| bso.payload.get("formActionOrigin"))
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
                http_realm: bso
                    .payload
                    .get("httpRealm")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
                username: bso
                    .payload
                    .get("username")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string(),
                password: bso
                    .payload
                    .get("password")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string(),
                username_field: bso
                    .payload
                    .get("usernameField")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string(),
                password_field: bso
                    .payload
                    .get("passwordField")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string(),
                time_created_ms: json_u64(bso.payload.get("timeCreated")).unwrap_or(0),
                time_last_used_ms: json_u64(bso.payload.get("timeLastUsed")).unwrap_or(0),
                time_password_changed_ms: json_u64(bso.payload.get("timePasswordChanged")).unwrap_or(0),
                times_used: json_u64(bso.payload.get("timesUsed")).unwrap_or(0),
                change_counter: 0,
            };

            let keep_local = local_by_guid.get(bso.id.as_str()).is_some_and(|local| {
                local.change_counter > 0 && local.time_password_changed_ms > remote.time_password_changed_ms
            });
            if !keep_local {
                self.delta.upsert_logins.push(remote);
                remote_won.insert(bso.id);
            }
            telem.incoming_applied += 1;
        }
        let first_sync = self.state.last_sync == ServerTimestamp::ZERO;
        self.state.last_sync = self.state.last_sync.max(timestamp);

        let mut outgoing = Vec::new();
        for login in &self.snapshot.logins {
            if remote_won.contains(&login.guid) {
                continue;
            }
            if login.change_counter == 0 && !first_sync {
                continue;
            }
            outgoing.push(OutgoingBso::from_cleartext(
                login.guid.clone(),
                json!({
                    "id": login.guid,
                    "hostname": login.origin,
                    "formSubmitURL": login.form_action_origin,
                    "httpRealm": login.http_realm,
                    "username": login.username,
                    "password": login.password,
                    "usernameField": login.username_field,
                    "passwordField": login.password_field,
                    "timeCreated": login.time_created_ms,
                    "timeLastUsed": login.time_last_used_ms,
                    "timePasswordChanged": login.time_password_changed_ms,
                    "timesUsed": login.times_used,
                }),
            ));
        }
        for guid in &self.snapshot.deleted_login_guids {
            outgoing.push(OutgoingBso::tombstone(guid.clone()));
        }
        Ok(outgoing)
    }

    fn set_uploaded(&mut self, new_timestamp: ServerTimestamp, ids: Vec<Guid>) -> Result<()> {
        self.state.last_sync = self.state.last_sync.max(new_timestamp);
        self.delta.uploaded_login_guids.extend(ids);
        Ok(())
    }

    fn get_collection_request(&self, server_timestamp: ServerTimestamp) -> Result<Option<CollectionRequest>> {
        Ok(default_collection_request(
            "passwords",
            self.state.last_sync,
            server_timestamp,
            None,
        ))
    }

    fn get_sync_assoc(&self) -> Result<EngineSyncAssociation> {
        Ok(self.state.assoc.clone())
    }

    fn reset(&mut self, assoc: &EngineSyncAssociation) -> Result<()> {
        self.state.assoc = assoc.clone();
        self.state.last_sync = ServerTimestamp::ZERO;
        Ok(())
    }

    fn wipe(&mut self) -> Result<()> {
        Ok(())
    }
}

// =====================================================================================================================
// 4. `tabs` (v1, open tabs across devices)

/// Unwraps `about:reader?url=...` before applying Firefox's `filteredSchemes` filter (`TabProvider`).
pub fn syncable_open_tab_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let effective = if let Some(rest) = trimmed.strip_prefix("about:reader?") {
        url::form_urlencoded::parse(rest.as_bytes())
            .find(|(k, _)| k == "url")
            .map(|(_, v)| v.into_owned())
            .unwrap_or_else(|| trimmed.to_string())
    } else {
        trimmed.to_string()
    };
    if is_filtered_tab_scheme(&effective) {
        None
    } else {
        Some(effective)
    }
}

pub struct TabsEngine<'a> {
    pub state: &'a mut EngineSyncState,
    pub snapshot: &'a SyncLocalSnapshot,
    pub local_device_name: String,
    pub close_capable_fxa_ids: HashSet<String>,
    pub out_synced_tabs: &'a mut Vec<SyncedDeviceTabs>,
    clients: ClientData,
    staged: Vec<IncomingBso>,
}

impl<'a> TabsEngine<'a> {
    pub fn new(
        state: &'a mut EngineSyncState,
        snapshot: &'a SyncLocalSnapshot,
        local_device_name: String,
        close_capable_fxa_ids: HashSet<String>,
        out_synced_tabs: &'a mut Vec<SyncedDeviceTabs>,
    ) -> Self {
        Self {
            state,
            snapshot,
            local_device_name,
            close_capable_fxa_ids,
            out_synced_tabs,
            clients: ClientData::default(),
            staged: Vec::new(),
        }
    }
}

impl SyncEngine for TabsEngine<'_> {
    fn collection_name(&self) -> &'static str {
        "tabs"
    }

    fn sync_started(&mut self) -> Result<()> {
        self.staged.clear();
        Ok(())
    }

    fn set_clients(&mut self, clients: &ClientData) -> Result<()> {
        self.clients = clients.clone();
        Ok(())
    }

    fn stage_incoming(&mut self, inbound: Vec<IncomingBso>, _telem: &mut EngineTelemetry) -> Result<()> {
        self.staged.extend(inbound);
        Ok(())
    }

    fn apply(&mut self, timestamp: ServerTimestamp, telem: &mut EngineTelemetry) -> Result<Vec<OutgoingBso>> {
        let mut by_device: BTreeMap<String, SyncedDeviceTabs> = self
            .out_synced_tabs
            .drain(..)
            .map(|d| (d.device_id.clone(), d))
            .collect();

        for bso in self.staged.drain(..) {
            if bso.id == self.clients.local_client_id {
                continue;
            }
            if bso.deleted {
                by_device.remove(&bso.id);
                telem.incoming_applied += 1;
                continue;
            }
            let client_info = self.clients.recent_clients.get(&bso.id);
            let device_name = bso
                .payload
                .get("clientName")
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .or_else(|| client_info.map(|c| c.device_name.clone()))
                .unwrap_or_else(|| "Other device".to_string());
            let device_type = client_info.map(|c| c.device_type).unwrap_or(SyncDeviceType::Desktop);
            let fxa_id = client_info.and_then(|c| c.fxa_device_id.clone());
            let close_tab_capable = fxa_id
                .as_ref()
                .is_some_and(|id| self.close_capable_fxa_ids.contains(id));
            let device_key = fxa_id.unwrap_or_else(|| bso.id.clone());

            let mut tabs = Vec::new();
            if let Some(arr) = bso.payload.get("tabs").and_then(|v| v.as_array()) {
                for item in arr {
                    let url = item
                        .get("urlHistory")
                        .and_then(|v| v.as_array())
                        .and_then(|u| u.first())
                        .and_then(|v| v.as_str())
                        .and_then(syncable_open_tab_url);
                    let Some(url) = url else { continue };
                    let title = item.get("title").and_then(|v| v.as_str()).unwrap_or(&url).to_string();
                    let icon = item
                        .get("icon")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let last_used_secs = json_u64(item.get("lastUsed")).unwrap_or(0);
                    let inactive = item.get("inactive").and_then(|v| v.as_bool()).unwrap_or(false);
                    tabs.push(SyncedRemoteTab {
                        title,
                        url,
                        icon,
                        last_used_secs,
                        inactive,
                    });
                }
            }
            tabs.sort_by_key(|a| std::cmp::Reverse(a.last_used_secs));
            by_device.insert(
                device_key.clone(),
                SyncedDeviceTabs {
                    device_id: device_key,
                    device_name,
                    device_type,
                    last_modified_secs: (bso.modified.0 / 1000).max(0) as u64,
                    close_tab_capable,
                    tabs,
                },
            );
            telem.incoming_applied += 1;
        }
        *self.out_synced_tabs = by_device.into_values().collect();
        self.out_synced_tabs
            .sort_by_key(|a| std::cmp::Reverse(a.last_modified_secs));
        self.state.last_sync = self.state.last_sync.max(timestamp);

        let now = now_unix_secs();
        let local_tabs: Vec<Value> = self
            .snapshot
            .open_tabs
            .iter()
            .filter_map(|t| {
                let url = syncable_open_tab_url(&t.url)?;
                Some(json!({
                    "title": t.title,
                    "urlHistory": [url],
                    "icon": t.icon.as_deref().unwrap_or(""),
                    "lastUsed": if t.last_used_secs > 0 { t.last_used_secs } else { now },
                    "inactive": t.inactive,
                    "pinned": t.pinned,
                }))
            })
            .collect();

        let local_id = self.clients.local_client_id.clone();
        if local_id.is_empty() {
            return Ok(Vec::new());
        }
        Ok(vec![OutgoingBso::from_cleartext(
            local_id.clone(),
            json!({
                "id": local_id,
                "clientName": self.local_device_name,
                "tabs": local_tabs,
            }),
        )])
    }

    fn set_uploaded(&mut self, new_timestamp: ServerTimestamp, _ids: Vec<Guid>) -> Result<()> {
        self.state.last_sync = self.state.last_sync.max(new_timestamp);
        Ok(())
    }

    fn get_collection_request(&self, server_timestamp: ServerTimestamp) -> Result<Option<CollectionRequest>> {
        Ok(default_collection_request(
            "tabs",
            self.state.last_sync,
            server_timestamp,
            None,
        ))
    }

    fn get_sync_assoc(&self) -> Result<EngineSyncAssociation> {
        Ok(self.state.assoc.clone())
    }

    fn reset(&mut self, assoc: &EngineSyncAssociation) -> Result<()> {
        self.state.assoc = assoc.clone();
        self.state.last_sync = ServerTimestamp::ZERO;
        Ok(())
    }

    fn wipe(&mut self) -> Result<()> {
        self.out_synced_tabs.clear();
        Ok(())
    }
}

// =====================================================================================================================
// 5. `bookmarks` (v2, Places root GUIDs: toolbar_____, menu________, unfiled_____, mobile______)

pub struct BookmarksEngine<'a> {
    pub state: &'a mut EngineSyncState,
    pub snapshot: &'a SyncLocalSnapshot,
    pub delta: &'a mut SyncRemoteDelta,
    staged: Vec<IncomingBso>,
}

impl<'a> BookmarksEngine<'a> {
    pub fn new(
        state: &'a mut EngineSyncState,
        snapshot: &'a SyncLocalSnapshot,
        delta: &'a mut SyncRemoteDelta,
    ) -> Self {
        Self {
            state,
            snapshot,
            delta,
            staged: Vec::new(),
        }
    }
}

fn is_places_root_guid(guid: &str) -> bool {
    matches!(
        guid,
        "root________"
            | BOOKMARK_ROOT_TOOLBAR_GUID
            | BOOKMARK_ROOT_MENU_GUID
            | BOOKMARK_ROOT_UNFILED_GUID
            | BOOKMARK_ROOT_MOBILE_GUID
    )
}

impl SyncEngine for BookmarksEngine<'_> {
    fn collection_name(&self) -> &'static str {
        "bookmarks"
    }

    fn engine_version(&self) -> u32 {
        2
    }

    fn sync_started(&mut self) -> Result<()> {
        self.staged.clear();
        Ok(())
    }

    fn stage_incoming(&mut self, inbound: Vec<IncomingBso>, _telem: &mut EngineTelemetry) -> Result<()> {
        self.staged.extend(inbound);
        Ok(())
    }

    fn apply(&mut self, timestamp: ServerTimestamp, telem: &mut EngineTelemetry) -> Result<Vec<OutgoingBso>> {
        let deleted_local: HashSet<&str> = self
            .snapshot
            .deleted_bookmark_guids
            .iter()
            .map(String::as_str)
            .collect();
        let mut remote_seen = HashSet::new();

        for bso in self.staged.drain(..) {
            if bso.deleted {
                if !is_places_root_guid(&bso.id) {
                    self.delta.delete_bookmark_guids.push(bso.id.clone());
                }
                remote_seen.insert(bso.id);
                telem.incoming_applied += 1;
                continue;
            }
            if deleted_local.contains(bso.id.as_str()) {
                continue;
            }
            let kind = bso.payload.get("type").and_then(|v| v.as_str()).unwrap_or("");
            match kind {
                "folder" => {
                    if bso.id == "root________" {
                        continue;
                    }
                    let title = bso
                        .payload
                        .get("title")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let parent_guid = bso
                        .payload
                        .get("parentid")
                        .and_then(|v| v.as_str())
                        .filter(|p| *p != "root________")
                        .map(str::to_string);
                    let child_guids = bso
                        .payload
                        .get("children")
                        .and_then(|v| v.as_array())
                        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                        .unwrap_or_default();
                    self.delta.upsert_bookmark_folders.push(SyncedBookmarkFolder {
                        guid: bso.id.clone(),
                        title,
                        parent_guid,
                        child_guids,
                        change_counter: 0,
                    });
                    remote_seen.insert(bso.id);
                    telem.incoming_applied += 1;
                }
                "bookmark" => {
                    let Some(url) = bso
                        .payload
                        .get("bmkUri")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                    else {
                        telem.incoming_failed += 1;
                        continue;
                    };
                    let title = bso
                        .payload
                        .get("title")
                        .and_then(|v| v.as_str())
                        .unwrap_or(url)
                        .to_string();
                    let parent_guid = bso
                        .payload
                        .get("parentid")
                        .and_then(|v| v.as_str())
                        .unwrap_or(BOOKMARK_ROOT_UNFILED_GUID)
                        .to_string();
                    let date_added_ms = json_u64(bso.payload.get("dateAdded")).unwrap_or(0);
                    self.delta.upsert_bookmarks.push(SyncedBookmarkItem {
                        guid: bso.id.clone(),
                        url: url.to_string(),
                        title,
                        parent_guid,
                        date_added_ms,
                        position: 0,
                        change_counter: 0,
                    });
                    remote_seen.insert(bso.id);
                    telem.incoming_applied += 1;
                }
                _ => {}
            }
        }
        let first_sync = self.state.last_sync == ServerTimestamp::ZERO;
        self.state.last_sync = self.state.last_sync.max(timestamp);

        let mut outgoing = Vec::new();
        for folder in &self.snapshot.bookmark_folders {
            if remote_seen.contains(&folder.guid) && folder.change_counter == 0 {
                continue;
            }
            if folder.change_counter == 0 && !first_sync && !is_places_root_guid(&folder.guid) {
                continue;
            }
            let parentid = folder.parent_guid.as_deref().unwrap_or("root________");
            outgoing.push(OutgoingBso::from_cleartext(
                folder.guid.clone(),
                json!({
                    "id": folder.guid,
                    "type": "folder",
                    "title": folder.title,
                    "parentid": parentid,
                    "children": folder.child_guids,
                }),
            ));
        }
        for bmk in &self.snapshot.bookmarks {
            if remote_seen.contains(&bmk.guid) && bmk.change_counter == 0 {
                continue;
            }
            if bmk.change_counter == 0 && !first_sync {
                continue;
            }
            outgoing.push(OutgoingBso::from_cleartext(
                bmk.guid.clone(),
                json!({
                    "id": bmk.guid,
                    "type": "bookmark",
                    "title": bmk.title,
                    "bmkUri": bmk.url,
                    "parentid": bmk.parent_guid,
                    "dateAdded": bmk.date_added_ms,
                }),
            ));
        }
        for guid in &self.snapshot.deleted_bookmark_guids {
            if !is_places_root_guid(guid) {
                outgoing.push(OutgoingBso::tombstone(guid.clone()));
            }
        }
        Ok(outgoing)
    }

    fn set_uploaded(&mut self, new_timestamp: ServerTimestamp, ids: Vec<Guid>) -> Result<()> {
        self.state.last_sync = self.state.last_sync.max(new_timestamp);
        self.delta.uploaded_bookmark_guids.extend(ids);
        Ok(())
    }

    fn get_collection_request(&self, server_timestamp: ServerTimestamp) -> Result<Option<CollectionRequest>> {
        Ok(default_collection_request(
            "bookmarks",
            self.state.last_sync,
            server_timestamp,
            None,
        ))
    }

    fn get_sync_assoc(&self) -> Result<EngineSyncAssociation> {
        Ok(self.state.assoc.clone())
    }

    fn reset(&mut self, assoc: &EngineSyncAssociation) -> Result<()> {
        self.state.assoc = assoc.clone();
        self.state.last_sync = ServerTimestamp::ZERO;
        Ok(())
    }

    fn wipe(&mut self) -> Result<()> {
        Ok(())
    }
}

// =====================================================================================================================
// 6. `addons` (v1, AMO) & `zendia-extensions` (v1, CWS)

pub struct ExtensionsEngine<'a> {
    pub state: &'a mut EngineSyncState,
    pub snapshot: &'a SyncLocalSnapshot,
    pub delta: &'a mut SyncRemoteDelta,
    pub source_filter: SyncExtensionSource,
    pub collection: &'static str,
    staged: Vec<IncomingBso>,
}

impl<'a> ExtensionsEngine<'a> {
    pub fn amo(
        state: &'a mut EngineSyncState,
        snapshot: &'a SyncLocalSnapshot,
        delta: &'a mut SyncRemoteDelta,
    ) -> Self {
        Self {
            state,
            snapshot,
            delta,
            source_filter: SyncExtensionSource::Amo,
            collection: "addons",
            staged: Vec::new(),
        }
    }

    #[allow(dead_code)]
    pub fn cws(
        state: &'a mut EngineSyncState,
        snapshot: &'a SyncLocalSnapshot,
        delta: &'a mut SyncRemoteDelta,
    ) -> Self {
        Self {
            state,
            snapshot,
            delta,
            source_filter: SyncExtensionSource::Cws,
            collection: "zendia-extensions",
            staged: Vec::new(),
        }
    }
}

fn extension_record_guid(source: SyncExtensionSource, id: &str) -> String {
    let prefix = match source {
        SyncExtensionSource::Amo => "amo:",
        SyncExtensionSource::Cws => "cws:",
        SyncExtensionSource::Other => "ext:",
    };
    let hash = crate::crypto::sha256_base64(format!("{prefix}{id}").as_bytes());
    hash.chars().filter(|c| c.is_ascii_alphanumeric()).take(12).collect()
}

impl SyncEngine for ExtensionsEngine<'_> {
    fn collection_name(&self) -> &'static str {
        self.collection
    }

    fn sync_started(&mut self) -> Result<()> {
        self.staged.clear();
        Ok(())
    }

    fn stage_incoming(&mut self, inbound: Vec<IncomingBso>, _telem: &mut EngineTelemetry) -> Result<()> {
        self.staged.extend(inbound);
        Ok(())
    }

    fn apply(&mut self, timestamp: ServerTimestamp, telem: &mut EngineTelemetry) -> Result<Vec<OutgoingBso>> {
        let local_by_id: HashMap<&str, &SyncedExtension> = self
            .snapshot
            .extensions
            .iter()
            .filter(|e| e.source == self.source_filter)
            .map(|e| (e.id.as_str(), e))
            .collect();
        let mut remote_ids = HashSet::new();

        for bso in self.staged.drain(..) {
            if bso.deleted {
                if let Some(ext) = self.snapshot.extensions.iter().find(|e| {
                    e.source == self.source_filter && extension_record_guid(self.source_filter, &e.id) == bso.id
                }) {
                    self.delta.remove_extension_ids.push(ext.id.clone());
                }
                telem.incoming_applied += 1;
                continue;
            }
            if self.source_filter == SyncExtensionSource::Amo {
                let app_id = bso.payload.get("applicationID").and_then(|v| v.as_str()).unwrap_or("");
                let source = bso.payload.get("source").and_then(|v| v.as_str()).unwrap_or("");
                if app_id != FIREFOX_APP_ID || source != "amo" {
                    continue;
                }
            }
            let Some(ext_id) = bso
                .payload
                .get("addonID")
                .or_else(|| bso.payload.get("extensionId"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let enabled = bso.payload.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
            let name = bso
                .payload
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or(ext_id)
                .to_string();
            let store_url = bso.payload.get("storeUrl").and_then(|v| v.as_str()).map(str::to_string);
            let needs_upsert = local_by_id.get(ext_id).is_none_or(|local| local.enabled != enabled);
            if needs_upsert {
                self.delta.upsert_extensions.push(SyncedExtension {
                    id: ext_id.to_string(),
                    source: self.source_filter,
                    enabled,
                    name,
                    store_url,
                });
            }
            remote_ids.insert(ext_id.to_string());
            telem.incoming_applied += 1;
        }
        self.state.last_sync = self.state.last_sync.max(timestamp);

        let mut outgoing = Vec::new();
        for ext in self
            .snapshot
            .extensions
            .iter()
            .filter(|e| e.source == self.source_filter)
        {
            let guid = extension_record_guid(self.source_filter, &ext.id);
            let payload = match self.source_filter {
                SyncExtensionSource::Amo => json!({
                    "id": guid,
                    "addonID": ext.id,
                    "applicationID": FIREFOX_APP_ID,
                    "enabled": ext.enabled,
                    "source": "amo",
                }),
                _ => json!({
                    "id": guid,
                    "extensionId": ext.id,
                    "name": ext.name,
                    "enabled": ext.enabled,
                    "source": "cws",
                    "storeUrl": ext.store_url,
                }),
            };
            outgoing.push(OutgoingBso::from_cleartext(guid, payload));
        }
        for removed in &self.snapshot.deleted_extension_ids {
            if !remote_ids.contains(removed) {
                outgoing.push(OutgoingBso::tombstone(extension_record_guid(
                    self.source_filter,
                    removed,
                )));
            }
        }
        Ok(outgoing)
    }

    fn set_uploaded(&mut self, new_timestamp: ServerTimestamp, _ids: Vec<Guid>) -> Result<()> {
        self.state.last_sync = self.state.last_sync.max(new_timestamp);
        Ok(())
    }

    fn get_collection_request(&self, server_timestamp: ServerTimestamp) -> Result<Option<CollectionRequest>> {
        Ok(default_collection_request(
            self.collection,
            self.state.last_sync,
            server_timestamp,
            None,
        ))
    }

    fn get_sync_assoc(&self) -> Result<EngineSyncAssociation> {
        Ok(self.state.assoc.clone())
    }

    fn reset(&mut self, assoc: &EngineSyncAssociation) -> Result<()> {
        self.state.assoc = assoc.clone();
        self.state.last_sync = ServerTimestamp::ZERO;
        Ok(())
    }

    fn wipe(&mut self) -> Result<()> {
        Ok(())
    }
}

// =====================================================================================================================
// 7. `addresses`, `creditcards`, `forms` (autofill & form history)

pub struct AddressesEngine<'a> {
    pub state: &'a mut EngineSyncState,
    pub snapshot: &'a SyncLocalSnapshot,
    pub delta: &'a mut SyncRemoteDelta,
    staged: Vec<IncomingBso>,
}

impl<'a> AddressesEngine<'a> {
    pub fn new(
        state: &'a mut EngineSyncState,
        snapshot: &'a SyncLocalSnapshot,
        delta: &'a mut SyncRemoteDelta,
    ) -> Self {
        Self {
            state,
            snapshot,
            delta,
            staged: Vec::new(),
        }
    }
}

impl SyncEngine for AddressesEngine<'_> {
    fn collection_name(&self) -> &'static str {
        "addresses"
    }

    fn sync_started(&mut self) -> Result<()> {
        self.staged.clear();
        Ok(())
    }

    fn stage_incoming(&mut self, inbound: Vec<IncomingBso>, _telem: &mut EngineTelemetry) -> Result<()> {
        self.staged.extend(inbound);
        Ok(())
    }

    fn apply(&mut self, timestamp: ServerTimestamp, telem: &mut EngineTelemetry) -> Result<Vec<OutgoingBso>> {
        let mut remote_seen = HashSet::new();
        for bso in self.staged.drain(..) {
            if bso.deleted {
                self.delta.delete_address_guids.push(bso.id.clone());
                remote_seen.insert(bso.id);
                telem.incoming_applied += 1;
                continue;
            }
            let entry = bso.payload.get("entry").unwrap_or(&bso.payload);
            let s = |k: &str| entry.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();
            self.delta.upsert_addresses.push(SyncedAddress {
                guid: bso.id.clone(),
                name: s("name"),
                organization: s("organization"),
                street_address: s("street-address"),
                city: s("address-level2"),
                region: s("address-level1"),
                postal_code: s("postal-code"),
                country: s("country"),
                tel: s("tel"),
                email: s("email"),
                time_created_ms: json_u64(entry.get("timeCreated")).unwrap_or(0),
                time_last_used_ms: json_u64(entry.get("timeLastUsed")).unwrap_or(0),
                times_used: json_u64(entry.get("timesUsed")).unwrap_or(0),
                change_counter: 0,
            });
            remote_seen.insert(bso.id);
            telem.incoming_applied += 1;
        }
        let first_sync = self.state.last_sync == ServerTimestamp::ZERO;
        self.state.last_sync = self.state.last_sync.max(timestamp);

        let mut outgoing = Vec::new();
        for addr in &self.snapshot.addresses {
            if remote_seen.contains(&addr.guid) && addr.change_counter == 0 {
                continue;
            }
            if addr.change_counter == 0 && !first_sync {
                continue;
            }
            outgoing.push(OutgoingBso::from_cleartext(
                addr.guid.clone(),
                json!({
                    "id": addr.guid,
                    "entry": {
                        "version": 1,
                        "name": addr.name,
                        "organization": addr.organization,
                        "street-address": addr.street_address,
                        "address-level2": addr.city,
                        "address-level1": addr.region,
                        "postal-code": addr.postal_code,
                        "country": addr.country,
                        "tel": addr.tel,
                        "email": addr.email,
                        "timeCreated": addr.time_created_ms,
                        "timeLastUsed": addr.time_last_used_ms,
                        "timesUsed": addr.times_used,
                    }
                }),
            ));
        }
        for guid in &self.snapshot.deleted_address_guids {
            outgoing.push(OutgoingBso::tombstone(guid.clone()));
        }
        Ok(outgoing)
    }

    fn set_uploaded(&mut self, new_timestamp: ServerTimestamp, ids: Vec<Guid>) -> Result<()> {
        self.state.last_sync = self.state.last_sync.max(new_timestamp);
        self.delta.uploaded_address_guids.extend(ids);
        Ok(())
    }

    fn get_collection_request(&self, server_timestamp: ServerTimestamp) -> Result<Option<CollectionRequest>> {
        Ok(default_collection_request(
            "addresses",
            self.state.last_sync,
            server_timestamp,
            None,
        ))
    }

    fn get_sync_assoc(&self) -> Result<EngineSyncAssociation> {
        Ok(self.state.assoc.clone())
    }

    fn reset(&mut self, assoc: &EngineSyncAssociation) -> Result<()> {
        self.state.assoc = assoc.clone();
        self.state.last_sync = ServerTimestamp::ZERO;
        Ok(())
    }

    fn wipe(&mut self) -> Result<()> {
        Ok(())
    }
}

pub struct CreditCardsEngine<'a> {
    pub state: &'a mut EngineSyncState,
    pub snapshot: &'a SyncLocalSnapshot,
    pub delta: &'a mut SyncRemoteDelta,
    staged: Vec<IncomingBso>,
}

impl<'a> CreditCardsEngine<'a> {
    pub fn new(
        state: &'a mut EngineSyncState,
        snapshot: &'a SyncLocalSnapshot,
        delta: &'a mut SyncRemoteDelta,
    ) -> Self {
        Self {
            state,
            snapshot,
            delta,
            staged: Vec::new(),
        }
    }
}

impl SyncEngine for CreditCardsEngine<'_> {
    fn collection_name(&self) -> &'static str {
        "creditcards"
    }

    fn sync_started(&mut self) -> Result<()> {
        self.staged.clear();
        Ok(())
    }

    fn stage_incoming(&mut self, inbound: Vec<IncomingBso>, _telem: &mut EngineTelemetry) -> Result<()> {
        self.staged.extend(inbound);
        Ok(())
    }

    fn apply(&mut self, timestamp: ServerTimestamp, telem: &mut EngineTelemetry) -> Result<Vec<OutgoingBso>> {
        if !self.snapshot.logins_unlocked {
            return Ok(Vec::new());
        }
        let mut remote_seen = HashSet::new();
        for bso in self.staged.drain(..) {
            if bso.deleted {
                self.delta.delete_card_guids.push(bso.id.clone());
                remote_seen.insert(bso.id);
                telem.incoming_applied += 1;
                continue;
            }
            let entry = bso.payload.get("entry").unwrap_or(&bso.payload);
            let s = |k: &str| entry.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();
            self.delta.upsert_credit_cards.push(SyncedCreditCard {
                guid: bso.id.clone(),
                name: s("cc-name"),
                number: s("cc-number"),
                exp_month: json_u64(entry.get("cc-exp-month")).unwrap_or(0) as u32,
                exp_year: json_u64(entry.get("cc-exp-year")).unwrap_or(0) as u32,
                network: s("cc-type"),
                time_created_ms: json_u64(entry.get("timeCreated")).unwrap_or(0),
                time_last_used_ms: json_u64(entry.get("timeLastUsed")).unwrap_or(0),
                times_used: json_u64(entry.get("timesUsed")).unwrap_or(0),
                change_counter: 0,
            });
            remote_seen.insert(bso.id);
            telem.incoming_applied += 1;
        }
        let first_sync = self.state.last_sync == ServerTimestamp::ZERO;
        self.state.last_sync = self.state.last_sync.max(timestamp);

        let mut outgoing = Vec::new();
        for card in &self.snapshot.credit_cards {
            if remote_seen.contains(&card.guid) && card.change_counter == 0 {
                continue;
            }
            if card.change_counter == 0 && !first_sync {
                continue;
            }
            outgoing.push(OutgoingBso::from_cleartext(
                card.guid.clone(),
                json!({
                    "id": card.guid,
                    "entry": {
                        "version": 3,
                        "cc-name": card.name,
                        "cc-number": card.number,
                        "cc-exp-month": card.exp_month,
                        "cc-exp-year": card.exp_year,
                        "cc-type": card.network,
                        "timeCreated": card.time_created_ms,
                        "timeLastUsed": card.time_last_used_ms,
                        "timesUsed": card.times_used,
                    }
                }),
            ));
        }
        for guid in &self.snapshot.deleted_card_guids {
            outgoing.push(OutgoingBso::tombstone(guid.clone()));
        }
        Ok(outgoing)
    }

    fn set_uploaded(&mut self, new_timestamp: ServerTimestamp, ids: Vec<Guid>) -> Result<()> {
        self.state.last_sync = self.state.last_sync.max(new_timestamp);
        self.delta.uploaded_card_guids.extend(ids);
        Ok(())
    }

    fn get_collection_request(&self, server_timestamp: ServerTimestamp) -> Result<Option<CollectionRequest>> {
        Ok(default_collection_request(
            "creditcards",
            self.state.last_sync,
            server_timestamp,
            None,
        ))
    }

    fn get_sync_assoc(&self) -> Result<EngineSyncAssociation> {
        Ok(self.state.assoc.clone())
    }

    fn reset(&mut self, assoc: &EngineSyncAssociation) -> Result<()> {
        self.state.assoc = assoc.clone();
        self.state.last_sync = ServerTimestamp::ZERO;
        Ok(())
    }

    fn wipe(&mut self) -> Result<()> {
        Ok(())
    }
}

pub struct FormsEngine<'a> {
    pub state: &'a mut EngineSyncState,
    pub snapshot: &'a SyncLocalSnapshot,
    pub delta: &'a mut SyncRemoteDelta,
    staged: Vec<IncomingBso>,
}

impl<'a> FormsEngine<'a> {
    pub fn new(
        state: &'a mut EngineSyncState,
        snapshot: &'a SyncLocalSnapshot,
        delta: &'a mut SyncRemoteDelta,
    ) -> Self {
        Self {
            state,
            snapshot,
            delta,
            staged: Vec::new(),
        }
    }
}

impl SyncEngine for FormsEngine<'_> {
    fn collection_name(&self) -> &'static str {
        "forms"
    }

    fn sync_started(&mut self) -> Result<()> {
        self.staged.clear();
        Ok(())
    }

    fn stage_incoming(&mut self, inbound: Vec<IncomingBso>, _telem: &mut EngineTelemetry) -> Result<()> {
        self.staged.extend(inbound);
        Ok(())
    }

    fn apply(&mut self, timestamp: ServerTimestamp, telem: &mut EngineTelemetry) -> Result<Vec<OutgoingBso>> {
        let mut remote_seen = HashSet::new();
        for bso in self.staged.drain(..) {
            if bso.deleted {
                self.delta.delete_form_guids.push(bso.id.clone());
                remote_seen.insert(bso.id);
                telem.incoming_applied += 1;
                continue;
            }
            let (Some(field), Some(value)) = (
                bso.payload.get("name").and_then(|v| v.as_str()),
                bso.payload.get("value").and_then(|v| v.as_str()),
            ) else {
                continue;
            };
            self.delta.upsert_form_history.push(SyncedFormHistory {
                guid: bso.id.clone(),
                field: field.to_string(),
                value: value.to_string(),
                times_used: 1,
                first_used_ms: now_unix_secs() * 1000,
                last_used_ms: now_unix_secs() * 1000,
                change_counter: 0,
            });
            remote_seen.insert(bso.id);
            telem.incoming_applied += 1;
        }
        let first_sync = self.state.last_sync == ServerTimestamp::ZERO;
        self.state.last_sync = self.state.last_sync.max(timestamp);

        let mut outgoing = Vec::new();
        for form in &self.snapshot.form_history {
            if remote_seen.contains(&form.guid) && form.change_counter == 0 {
                continue;
            }
            if form.change_counter == 0 && !first_sync {
                continue;
            }
            outgoing.push(
                OutgoingBso::from_cleartext(
                    form.guid.clone(),
                    json!({
                        "id": form.guid,
                        "name": form.field,
                        "value": form.value,
                    }),
                )
                .with_ttl(FORMS_TTL_SECS),
            );
        }
        for guid in &self.snapshot.deleted_form_guids {
            outgoing.push(OutgoingBso::tombstone(guid.clone()));
        }
        Ok(outgoing)
    }

    fn set_uploaded(&mut self, new_timestamp: ServerTimestamp, ids: Vec<Guid>) -> Result<()> {
        self.state.last_sync = self.state.last_sync.max(new_timestamp);
        self.delta.uploaded_form_guids.extend(ids);
        Ok(())
    }

    fn get_collection_request(&self, server_timestamp: ServerTimestamp) -> Result<Option<CollectionRequest>> {
        Ok(default_collection_request(
            "forms",
            self.state.last_sync,
            server_timestamp,
            None,
        ))
    }

    fn get_sync_assoc(&self) -> Result<EngineSyncAssociation> {
        Ok(self.state.assoc.clone())
    }

    fn reset(&mut self, assoc: &EngineSyncAssociation) -> Result<()> {
        self.state.assoc = assoc.clone();
        self.state.last_sync = ServerTimestamp::ZERO;
        Ok(())
    }

    fn wipe(&mut self) -> Result<()> {
        Ok(())
    }
}

// =====================================================================================================================
// 8. `history` (v1, microsecond visits, skips `file:`, TTL 60 days)

pub struct HistoryEngine<'a> {
    pub state: &'a mut EngineSyncState,
    pub snapshot: &'a SyncLocalSnapshot,
    pub delta: &'a mut SyncRemoteDelta,
    staged: Vec<IncomingBso>,
}

impl<'a> HistoryEngine<'a> {
    pub fn new(
        state: &'a mut EngineSyncState,
        snapshot: &'a SyncLocalSnapshot,
        delta: &'a mut SyncRemoteDelta,
    ) -> Self {
        Self {
            state,
            snapshot,
            delta,
            staged: Vec::new(),
        }
    }
}

fn is_syncable_history_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    !url.is_empty() && !lower.starts_with("file:") && !lower.starts_with("about:")
}

impl SyncEngine for HistoryEngine<'_> {
    fn collection_name(&self) -> &'static str {
        "history"
    }

    fn sync_started(&mut self) -> Result<()> {
        self.staged.clear();
        Ok(())
    }

    fn stage_incoming(&mut self, inbound: Vec<IncomingBso>, _telem: &mut EngineTelemetry) -> Result<()> {
        self.staged.extend(inbound);
        Ok(())
    }

    fn apply(&mut self, timestamp: ServerTimestamp, telem: &mut EngineTelemetry) -> Result<Vec<OutgoingBso>> {
        let mut remote_seen = HashSet::new();
        for bso in self.staged.drain(..) {
            if bso.deleted {
                self.delta.delete_history_guids.push(bso.id.clone());
                remote_seen.insert(bso.id);
                telem.incoming_applied += 1;
                continue;
            }
            let Some(url) = bso
                .payload
                .get("histUri")
                .and_then(|v| v.as_str())
                .filter(|u| is_syncable_history_url(u))
            else {
                continue;
            };
            let title = bso
                .payload
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let mut visits: Vec<SyncedVisit> = bso
                .payload
                .get("visits")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| {
                            let date_us = json_u64(v.get("date"))?;
                            let visit_type = json_u64(v.get("type")).unwrap_or(1) as u8;
                            Some(SyncedVisit { date_us, visit_type })
                        })
                        .take(VISITS_KEPT)
                        .collect()
                })
                .unwrap_or_default();
            visits.sort_by_key(|a| std::cmp::Reverse(a.date_us));
            self.delta.upsert_history.push(SyncedHistoryPlace {
                guid: bso.id.clone(),
                url: url.to_string(),
                title,
                visits,
                change_counter: 0,
            });
            remote_seen.insert(bso.id);
            telem.incoming_applied += 1;
        }
        let first_sync = self.state.last_sync == ServerTimestamp::ZERO;
        self.state.last_sync = self.state.last_sync.max(timestamp);

        let mut outgoing = Vec::new();
        for place in self.snapshot.history.iter().take(HISTORY_MAX_RECORDS) {
            if !is_syncable_history_url(&place.url) {
                continue;
            }
            if remote_seen.contains(&place.guid) && place.change_counter == 0 {
                continue;
            }
            if place.change_counter == 0 && !first_sync {
                continue;
            }
            let visits_json: Vec<Value> = place
                .visits
                .iter()
                .take(VISITS_KEPT)
                .map(|v| json!({ "date": v.date_us, "type": v.visit_type }))
                .collect();
            outgoing.push(
                OutgoingBso::from_cleartext(
                    place.guid.clone(),
                    json!({
                        "id": place.guid,
                        "histUri": place.url,
                        "title": place.title,
                        "visits": visits_json,
                    }),
                )
                .with_ttl(HISTORY_TTL_SECS),
            );
        }
        for guid in &self.snapshot.deleted_history_guids {
            outgoing.push(OutgoingBso::tombstone(guid.clone()));
        }
        Ok(outgoing)
    }

    fn set_uploaded(&mut self, new_timestamp: ServerTimestamp, ids: Vec<Guid>) -> Result<()> {
        self.state.last_sync = self.state.last_sync.max(new_timestamp);
        self.delta.uploaded_history_guids.extend(ids);
        Ok(())
    }

    fn get_collection_request(&self, server_timestamp: ServerTimestamp) -> Result<Option<CollectionRequest>> {
        Ok(default_collection_request(
            "history",
            self.state.last_sync,
            server_timestamp,
            Some(HISTORY_MAX_RECORDS),
        ))
    }

    fn get_sync_assoc(&self) -> Result<EngineSyncAssociation> {
        Ok(self.state.assoc.clone())
    }

    fn reset(&mut self, assoc: &EngineSyncAssociation) -> Result<()> {
        self.state.assoc = assoc.clone();
        self.state.last_sync = ServerTimestamp::ZERO;
        Ok(())
    }

    fn wipe(&mut self) -> Result<()> {
        Ok(())
    }
}

// =====================================================================================================================
// 9. `extension-storage` (v1, WebExtension `browser.storage.sync`)

pub struct ExtensionStorageEngine<'a> {
    pub state: &'a mut EngineSyncState,
    pub snapshot: &'a SyncLocalSnapshot,
    pub delta: &'a mut SyncRemoteDelta,
    staged: Vec<IncomingBso>,
}

impl<'a> ExtensionStorageEngine<'a> {
    pub fn new(
        state: &'a mut EngineSyncState,
        snapshot: &'a SyncLocalSnapshot,
        delta: &'a mut SyncRemoteDelta,
    ) -> Self {
        Self {
            state,
            snapshot,
            delta,
            staged: Vec::new(),
        }
    }
}

impl SyncEngine for ExtensionStorageEngine<'_> {
    fn collection_name(&self) -> &'static str {
        "extension-storage"
    }

    fn sync_started(&mut self) -> Result<()> {
        self.staged.clear();
        Ok(())
    }

    fn stage_incoming(&mut self, inbound: Vec<IncomingBso>, _telem: &mut EngineTelemetry) -> Result<()> {
        self.staged.extend(inbound);
        Ok(())
    }

    fn apply(&mut self, timestamp: ServerTimestamp, telem: &mut EngineTelemetry) -> Result<Vec<OutgoingBso>> {
        let local_by_ext: HashMap<&str, &SyncedWebExtStorage> = self
            .snapshot
            .webext_storage
            .iter()
            .map(|s| (s.extension_id.as_str(), s))
            .collect();
        let mut merged_by_ext: HashMap<String, Map<String, Value>> = self
            .snapshot
            .webext_storage
            .iter()
            .map(|s| (s.extension_id.clone(), s.data.clone()))
            .collect();

        for bso in self.staged.drain(..) {
            if bso.deleted {
                continue;
            }
            let Some(ext_id) = bso.payload.get("extId").and_then(|v| v.as_str()) else {
                continue;
            };
            let remote_data: Map<String, Value> = match bso.payload.get("data") {
                Some(Value::String(raw)) => serde_json::from_str(raw).unwrap_or_default(),
                Some(Value::Object(obj)) => obj.clone(),
                _ => continue,
            };
            let entry = merged_by_ext.entry(ext_id.to_string()).or_default();
            let mut changed = !local_by_ext.contains_key(ext_id);
            for (k, v) in remote_data {
                if entry.get(&k) != Some(&v) {
                    entry.insert(k, v);
                    changed = true;
                }
            }
            if changed {
                self.delta.upsert_webext_storage.push(SyncedWebExtStorage {
                    extension_id: ext_id.to_string(),
                    data: entry.clone(),
                });
            }
            telem.incoming_applied += 1;
        }
        self.state.last_sync = self.state.last_sync.max(timestamp);

        let mut outgoing = Vec::new();
        for (ext_id, data) in merged_by_ext {
            if data.is_empty() {
                continue;
            }
            let guid = format!("ext-{}", extension_record_guid(SyncExtensionSource::Other, &ext_id));
            let data_str = serde_json::to_string(&data)?;
            outgoing.push(OutgoingBso::from_cleartext(
                guid.clone(),
                json!({
                    "id": guid,
                    "extId": ext_id,
                    "data": data_str,
                }),
            ));
        }
        Ok(outgoing)
    }

    fn set_uploaded(&mut self, new_timestamp: ServerTimestamp, _ids: Vec<Guid>) -> Result<()> {
        self.state.last_sync = self.state.last_sync.max(new_timestamp);
        Ok(())
    }

    fn get_collection_request(&self, server_timestamp: ServerTimestamp) -> Result<Option<CollectionRequest>> {
        Ok(default_collection_request(
            "extension-storage",
            self.state.last_sync,
            server_timestamp,
            None,
        ))
    }

    fn get_sync_assoc(&self) -> Result<EngineSyncAssociation> {
        Ok(self.state.assoc.clone())
    }

    fn reset(&mut self, assoc: &EngineSyncAssociation) -> Result<()> {
        self.state.assoc = assoc.clone();
        self.state.last_sync = ServerTimestamp::ZERO;
        Ok(())
    }

    fn wipe(&mut self) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zendia_sync_protocol::SyncedOpenTab;

    fn bso(id: &str, ts_ms: i64, payload: Value) -> IncomingBso {
        IncomingBso {
            id: id.to_string(),
            modified: ServerTimestamp(ts_ms),
            sortindex: None,
            ttl: None,
            payload,
            deleted: false,
        }
    }

    #[test]
    fn first_sync_uploads_local_records_even_when_server_already_has_data() {
        let snapshot = SyncLocalSnapshot {
            bookmarks: vec![SyncedBookmarkItem {
                guid: "bm-local-001".to_string(),
                parent_guid: BOOKMARK_ROOT_TOOLBAR_GUID.to_string(),
                title: "Local Bookmark".to_string(),
                url: "https://local.example/bm".to_string(),
                position: 0,
                date_added_ms: 1000,
                change_counter: 0,
            }],
            logins_unlocked: true,
            logins: vec![SyncedLogin {
                guid: "pw-local-001".to_string(),
                origin: "https://local.example".to_string(),
                form_action_origin: None,
                http_realm: None,
                username_field: "u".to_string(),
                password_field: "p".to_string(),
                username: "alice".to_string(),
                password: "pw".to_string(),
                time_created_ms: 1000,
                time_last_used_ms: 1000,
                time_password_changed_ms: 1000,
                times_used: 1,
                change_counter: 0,
            }],
            addresses: vec![SyncedAddress {
                guid: "addr-local-1".to_string(),
                name: "Alice".to_string(),
                organization: String::new(),
                street_address: "1 Main St".to_string(),
                city: "Boston".to_string(),
                region: "MA".to_string(),
                postal_code: "02101".to_string(),
                country: "US".to_string(),
                tel: String::new(),
                email: "alice@example.com".to_string(),
                time_created_ms: 1000,
                time_last_used_ms: 1000,
                times_used: 1,
                change_counter: 0,
            }],
            credit_cards: vec![SyncedCreditCard {
                guid: "cc-local-001".to_string(),
                name: "Alice".to_string(),
                number: "4111111111111111".to_string(),
                exp_month: 12,
                exp_year: 2029,
                network: "visa".to_string(),
                time_created_ms: 1000,
                time_last_used_ms: 1000,
                times_used: 1,
                change_counter: 0,
            }],
            form_history: vec![SyncedFormHistory {
                guid: "frm-local-01".to_string(),
                field: "q".to_string(),
                value: "rust sync".to_string(),
                times_used: 1,
                first_used_ms: 1000,
                last_used_ms: 1000,
                change_counter: 0,
            }],
            history: vec![SyncedHistoryPlace {
                guid: "his-local-01".to_string(),
                url: "https://local.example/page".to_string(),
                title: "Local Page".to_string(),
                visits: vec![SyncedVisit {
                    date_us: 1_700_000_000_000_000,
                    visit_type: 1,
                }],
                change_counter: 0,
            }],
            ..SyncLocalSnapshot::default()
        };

        let server_ts = ServerTimestamp(1_765_000_000_000);

        // 1. Bookmarks
        let mut bm_state = EngineSyncState::default();
        let mut delta = SyncRemoteDelta::default();
        let mut bm_eng = BookmarksEngine::new(&mut bm_state, &snapshot, &mut delta);
        bm_eng
            .stage_incoming(
                vec![bso(
                    "bm-remote-01",
                    server_ts.0,
                    json!({"id":"bm-remote-01","type":"bookmark","title":"Remote","bmkUri":"https://remote.example","parentid":BOOKMARK_ROOT_TOOLBAR_GUID}),
                )],
                &mut EngineTelemetry::default(),
            )
            .unwrap();
        let out = bm_eng.apply(server_ts, &mut EngineTelemetry::default()).unwrap();
        assert!(
            out.iter().any(|b| b.id == "bm-local-001"),
            "local bookmark must upload on first sync"
        );
        assert!(delta.upsert_bookmarks.iter().any(|b| b.guid == "bm-remote-01"));

        // 2. Passwords
        let mut pw_state = EngineSyncState::default();
        let mut delta = SyncRemoteDelta::default();
        let mut pw_eng = PasswordsEngine::new(&mut pw_state, &snapshot, &mut delta);
        pw_eng
            .stage_incoming(
                vec![bso(
                    "pw-remote-01",
                    server_ts.0,
                    json!({"id":"pw-remote-01","hostname":"https://remote.example","username":"bob","password":"secret"}),
                )],
                &mut EngineTelemetry::default(),
            )
            .unwrap();
        let out = pw_eng.apply(server_ts, &mut EngineTelemetry::default()).unwrap();
        assert!(
            out.iter().any(|b| b.id == "pw-local-001"),
            "local login must upload on first sync"
        );
        assert!(delta.upsert_logins.iter().any(|l| l.guid == "pw-remote-01"));

        // 3. Addresses
        let mut addr_state = EngineSyncState::default();
        let mut delta = SyncRemoteDelta::default();
        let mut addr_eng = AddressesEngine::new(&mut addr_state, &snapshot, &mut delta);
        addr_eng
            .stage_incoming(
                vec![bso(
                    "addr-remote1",
                    server_ts.0,
                    json!({"id":"addr-remote1","entry":{"name":"Bob","street-address":"2 Oak"}}),
                )],
                &mut EngineTelemetry::default(),
            )
            .unwrap();
        let out = addr_eng.apply(server_ts, &mut EngineTelemetry::default()).unwrap();
        assert!(
            out.iter().any(|b| b.id == "addr-local-1"),
            "local address must upload on first sync"
        );

        // 4. Credit cards
        let mut cc_state = EngineSyncState::default();
        let mut delta = SyncRemoteDelta::default();
        let mut cc_eng = CreditCardsEngine::new(&mut cc_state, &snapshot, &mut delta);
        cc_eng
            .stage_incoming(
                vec![bso(
                    "cc-remote-01",
                    server_ts.0,
                    json!({"id":"cc-remote-01","entry":{"cc-name":"Bob","cc-number":"4222222222222","cc-exp-month":1,"cc-exp-year":2030}}),
                )],
                &mut EngineTelemetry::default(),
            )
            .unwrap();
        let out = cc_eng.apply(server_ts, &mut EngineTelemetry::default()).unwrap();
        assert!(
            out.iter().any(|b| b.id == "cc-local-001"),
            "local card must upload on first sync"
        );

        // 5. Forms
        let mut form_state = EngineSyncState::default();
        let mut delta = SyncRemoteDelta::default();
        let mut form_eng = FormsEngine::new(&mut form_state, &snapshot, &mut delta);
        form_eng
            .stage_incoming(
                vec![bso(
                    "frm-remote-1",
                    server_ts.0,
                    json!({"id":"frm-remote-1","name":"search","value":"ladybird"}),
                )],
                &mut EngineTelemetry::default(),
            )
            .unwrap();
        let out = form_eng.apply(server_ts, &mut EngineTelemetry::default()).unwrap();
        assert!(
            out.iter().any(|b| b.id == "frm-local-01"),
            "local form history must upload on first sync"
        );

        // 6. History
        let mut his_state = EngineSyncState::default();
        let mut delta = SyncRemoteDelta::default();
        let mut his_eng = HistoryEngine::new(&mut his_state, &snapshot, &mut delta);
        his_eng
            .stage_incoming(
                vec![bso(
                    "his-remote-1",
                    server_ts.0,
                    json!({"id":"his-remote-1","histUri":"https://remote.example/h","title":"Remote H","visits":[{"date":1700000000000000u64,"type":1}]}),
                )],
                &mut EngineTelemetry::default(),
            )
            .unwrap();
        let out = his_eng.apply(server_ts, &mut EngineTelemetry::default()).unwrap();
        assert!(
            out.iter().any(|b| b.id == "his-local-01"),
            "local history must upload on first sync"
        );
    }

    #[test]
    fn tabs_engine_filters_internal_schemes_and_collects_remote_devices() {
        let mut state = EngineSyncState::default();
        let snapshot = SyncLocalSnapshot {
            open_tabs: vec![
                SyncedOpenTab {
                    title: "Public".to_string(),
                    url: "https://example.org/".to_string(),
                    icon: None,
                    last_used_secs: 100,
                    inactive: false,
                    pinned: false,
                    window_id: "w1".to_string(),
                },
                SyncedOpenTab {
                    title: "About".to_string(),
                    url: "about:config".to_string(),
                    icon: None,
                    last_used_secs: 100,
                    inactive: false,
                    pinned: false,
                    window_id: "w1".to_string(),
                },
                SyncedOpenTab {
                    title: "Local File".to_string(),
                    url: "file:///etc/passwd".to_string(),
                    icon: None,
                    last_used_secs: 100,
                    inactive: false,
                    pinned: false,
                    window_id: "w1".to_string(),
                },
            ],
            ..SyncLocalSnapshot::default()
        };
        let clients = ClientData {
            local_client_id: "local-cid".to_string(),
            recent_clients: HashMap::from([(
                "remote-cid".to_string(),
                RemoteClient {
                    fxa_device_id: Some("fxa-dev-2".to_string()),
                    device_name: "Phone".to_string(),
                    device_type: SyncDeviceType::Mobile,
                },
            )]),
        };
        let mut synced_tabs = Vec::new();
        let mut eng = TabsEngine::new(
            &mut state,
            &snapshot,
            "Zendia".to_string(),
            HashSet::from(["fxa-dev-2".to_string()]),
            &mut synced_tabs,
        );
        eng.set_clients(&clients).unwrap();
        eng.stage_incoming(
            vec![bso(
                "remote-cid",
                1_765_000_000_000,
                json!({
                    "id": "remote-cid",
                    "clientName": "Phone",
                    "tabs": [{"title": "Remote Tab", "urlHistory": ["https://remote.example/tab"], "lastUsed": 1765000000}]
                }),
            )],
            &mut EngineTelemetry::default(),
        )
        .unwrap();
        let out = eng
            .apply(ServerTimestamp(1_765_000_000_000), &mut EngineTelemetry::default())
            .unwrap();
        assert_eq!(out.len(), 1);
        let tabs_arr = out[0].payload["tabs"].as_array().unwrap();
        assert_eq!(tabs_arr.len(), 1, "about: and file: tabs must be filtered out");
        assert_eq!(tabs_arr[0]["urlHistory"][0], "https://example.org/");
        assert_eq!(synced_tabs.len(), 1);
        assert_eq!(synced_tabs[0].device_id, "fxa-dev-2");
        assert!(synced_tabs[0].close_tab_capable);
    }

    #[test]
    fn history_engine_parses_float_microsecond_visit_dates() {
        let mut state = EngineSyncState::default();
        let snapshot = SyncLocalSnapshot::default();
        let mut delta = SyncRemoteDelta::default();
        let mut eng = HistoryEngine::new(&mut state, &snapshot, &mut delta);
        eng.stage_incoming(
            vec![bso(
                "his-float-01",
                1_765_000_000_000,
                json!({
                    "id": "his-float-01",
                    "histUri": "https://float.example/page",
                    "title": "Float Visit",
                    "visits": [{ "date": 1700000000123456.0, "type": 2.0 }],
                }),
            )],
            &mut EngineTelemetry::default(),
        )
        .unwrap();
        let _ = eng
            .apply(ServerTimestamp(1_765_000_000_000), &mut EngineTelemetry::default())
            .unwrap();
        assert_eq!(delta.upsert_history.len(), 1);
        assert_eq!(delta.upsert_history[0].visits.len(), 1);
        assert_eq!(delta.upsert_history[0].visits[0].date_us, 1_700_000_000_123_456);
        assert_eq!(delta.upsert_history[0].visits[0].visit_type, 2);
    }
}
