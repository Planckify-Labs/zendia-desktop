/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Zen Spaces Sync v3 engine (`spaces` collection, version 3, priority 8), matching `ZenSpacesSync.sys.mjs`,
//! `ZenSpacesSyncModel.sys.mjs`, and `ZenSpacesSyncApplier.sys.mjs` record-for-record so one Mozilla account shares
//! spaces, pinned tabs, essentials, folders, and split views across Zendia, the old Zendia, and Zen Browser.

use crate::crypto::zen_record_digest;
use crate::engine::{
    CollectionRequest, EngineSyncAssociation, EngineTelemetry, Guid, IncomingBso, OutgoingBso, ServerTimestamp,
    SyncEngine,
};
use crate::engines::EngineSyncState;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use zendia_sync_protocol::{
    PendingRemoteSpaceDelete, SyncedContainer, SyncedSpace, SyncedSpaceFolder, SyncedSpaceSplit, SyncedSpaceTab,
    SyncedSpacesDelta, SyncedSpacesLayout, SyncedSpacesSnapshot,
};

pub const SPACES_COLLECTION: &str = "spaces";
pub const SPACES_ENGINE_VERSION: u32 = 3;
pub const SPACES_STORE_VERSION: u32 = 1;
pub const LAYOUT_RECORD_ID: &str = "layout";
pub const SPACES_STATE_FILE: &str = "zen-spaces-sync.json";

/// Persisted digest state matching `<profile>/zen-spaces-sync.json` (`ZenSpacesSyncModel.sys.mjs`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZenSpacesSyncStoreFile {
    #[serde(default = "default_store_version")]
    pub version: u32,
    /// `recordId -> base64(SHA-256(canonicalJSON({ kind, data })))`.
    #[serde(default)]
    pub uploaded: BTreeMap<String, String>,
    /// `numericUserContextId -> containerGuid` (for custom containers; built-ins map to `builtin-1..builtin-4`).
    #[serde(default)]
    pub containers: BTreeMap<String, String>,
    /// Tracks whether the first-sync window animation has played (`zen.spaces-sync.first-sync-animation-shown`).
    #[serde(default)]
    pub first_sync_animation_shown: bool,
    /// Remote container records preserved verbatim (Zendia knows containers by name, so it keeps their guids).
    #[serde(default)]
    pub passthrough_containers: BTreeMap<String, SyncedContainer>,
}

fn default_store_version() -> u32 {
    SPACES_STORE_VERSION
}

impl Default for ZenSpacesSyncStoreFile {
    fn default() -> Self {
        Self {
            version: SPACES_STORE_VERSION,
            uploaded: BTreeMap::new(),
            containers: BTreeMap::new(),
            first_sync_animation_shown: false,
            passthrough_containers: BTreeMap::new(),
        }
    }
}

impl ZenSpacesSyncStoreFile {
    pub fn load(path: &Path) -> Self {
        let Ok(bytes) = std::fs::read(path) else {
            return Self::default();
        };
        let mut parsed: Self = serde_json::from_slice(&bytes).unwrap_or_default();
        if parsed.version != SPACES_STORE_VERSION {
            parsed.version = SPACES_STORE_VERSION;
            parsed.uploaded.clear();
        }
        parsed
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}

/// Filters favicon URLs per `ZenSpacesSyncModel.syncableIconUrl`.
pub fn syncable_icon_url(icon: &str) -> String {
    let trimmed = icon.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let effective = if let Some(rest) = trimmed.strip_prefix("moz-remote-image:") {
        let query = rest.split_once('?').map(|(_, q)| q).unwrap_or(rest);
        url::form_urlencoded::parse(query.as_bytes())
            .find(|(k, _)| k == "url")
            .map(|(_, v)| v.into_owned())
            .unwrap_or_default()
    } else {
        trimmed.to_string()
    };
    let lower = effective.to_ascii_lowercase();
    if lower.starts_with("data:")
        || lower.starts_with("chrome:")
        || lower.starts_with("about:")
        || lower.starts_with("resource:")
    {
        effective
    } else {
        String::new()
    }
}

type ProjectedSpaces = (BTreeMap<String, (String, Value, String)>, HashSet<String>);

/// Projects the local `SyncedSpacesSnapshot` into Zen Spaces v3 records `(id -> (kind, data, digest))` and a `held`
/// set of IDs that must not be tombstoned when `sync_normal_tabs` is `false`.
pub fn project_local_records(
    snapshot: &SyncedSpacesSnapshot,
    passthrough_containers: &BTreeMap<String, SyncedContainer>,
    sync_normal_tabs: bool,
) -> ProjectedSpaces {
    let mut records = BTreeMap::new();
    let mut held = HashSet::new();

    // Sidebar readiness guard: never tombstone everything before spaces are loaded.
    if snapshot.spaces.is_empty() {
        return (records, held);
    }

    // 1. Containers (local + preserved remote passthrough containers).
    let mut all_containers: BTreeMap<String, SyncedContainer> = passthrough_containers.clone();
    for c in &snapshot.containers {
        if !c.guid.is_empty() && !c.name.is_empty() {
            all_containers.insert(c.guid.clone(), c.clone());
        }
    }
    for (guid, c) in all_containers {
        let data = json!({
            "guid": c.guid,
            "name": c.name,
            "icon": c.icon,
            "color": c.color,
        });
        let digest = zen_record_digest("container", &data);
        records.insert(guid, ("container".to_string(), data, digest));
    }

    // 2. Tabs (filter normal tabs when `zen.spaces-sync.normal-tabs` is false; hold back excluded IDs).
    let mut syncable_tab_ids = HashSet::new();
    for tab in &snapshot.tabs {
        if tab.tab_id.is_empty() || tab.url.is_empty() || tab.url == "about:blank" {
            continue;
        }
        let is_pinned_or_essential = tab.pinned || tab.essential;
        if !is_pinned_or_essential && !sync_normal_tabs {
            held.insert(tab.tab_id.clone());
            continue;
        }
        syncable_tab_ids.insert(tab.tab_id.clone());
        let data = json!({
            "tabId": tab.tab_id,
            "url": tab.url,
            "title": tab.title,
            "icon": syncable_icon_url(&tab.icon),
            "containerGuid": tab.container_guid,
            "essential": tab.essential,
            "pinned": is_pinned_or_essential,
            "workspaceUuid": if tab.essential { Value::Null } else { tab.workspace_uuid.clone().map(Value::String).unwrap_or(Value::Null) },
            "folderId": tab.folder_id,
            "staticLabel": tab.static_label,
            "hasStaticIcon": tab.has_static_icon,
            "defaultContainer": tab.default_container,
        });
        let digest = zen_record_digest("tab", &data);
        records.insert(tab.tab_id.clone(), ("tab".to_string(), data, digest));
    }

    // 3. Splits (only splits with >= 2 syncable member tabs; hold back splits containing excluded normal tabs).
    let mut syncable_split_ids = HashSet::new();
    for split in &snapshot.splits {
        if split.split_id.is_empty() || split.tabs.len() < 2 {
            continue;
        }
        if !split.tabs.iter().all(|id| syncable_tab_ids.contains(id)) {
            if !sync_normal_tabs {
                held.insert(split.split_id.clone());
            }
            continue;
        }
        syncable_split_ids.insert(split.split_id.clone());
        let data = json!({
            "splitId": split.split_id,
            "gridType": if split.grid_type.is_empty() { "grid" } else { &split.grid_type },
            "pinned": split.pinned,
            "tabs": split.tabs,
            "workspaceUuid": split.workspace_uuid,
            "folderId": split.folder_id,
        });
        let digest = zen_record_digest("split", &data);
        records.insert(split.split_id.clone(), ("split".to_string(), data, digest));
    }

    // 4. Folders.
    let folder_ids: HashSet<&str> = snapshot.folders.iter().map(|f| f.folder_id.as_str()).collect();
    for folder in &snapshot.folders {
        if folder.folder_id.is_empty() {
            continue;
        }
        let children: Vec<&String> = folder
            .children
            .iter()
            .filter(|id| {
                syncable_tab_ids.contains(*id) || syncable_split_ids.contains(*id) || folder_ids.contains(id.as_str())
            })
            .collect();
        let data = json!({
            "folderId": folder.folder_id,
            "name": folder.name,
            "icon": folder.icon,
            "workspaceUuid": folder.workspace_uuid,
            "parentFolderId": folder.parent_folder_id,
            "live": folder.live,
            "children": children,
        });
        let digest = zen_record_digest("folder", &data);
        records.insert(folder.folder_id.clone(), ("folder".to_string(), data, digest));
    }

    // 5. Spaces.
    for space in &snapshot.spaces {
        if space.uuid.is_empty() {
            continue;
        }
        let children: Vec<&String> = space
            .children
            .iter()
            .filter(|id| {
                syncable_tab_ids.contains(*id) || syncable_split_ids.contains(*id) || folder_ids.contains(id.as_str())
            })
            .collect();
        let data = json!({
            "uuid": space.uuid,
            "name": space.name,
            "icon": space.icon,
            "theme": space.theme,
            "containerGuid": space.container_guid,
            "children": children,
        });
        let digest = zen_record_digest("space", &data);
        records.insert(space.uuid.clone(), ("space".to_string(), data, digest));
    }

    // 6. Layout (`id = "layout"`).
    let layout = snapshot.layout.clone().unwrap_or_else(|| SyncedSpacesLayout {
        spaces: snapshot.spaces.iter().map(|s| s.uuid.clone()).collect(),
        essentials: BTreeMap::new(),
    });
    let filtered_essentials: BTreeMap<String, Vec<String>> = layout
        .essentials
        .into_iter()
        .map(|(k, ids)| (k, ids.into_iter().filter(|id| syncable_tab_ids.contains(id)).collect()))
        .collect();
    let layout_data = json!({
        "spaces": layout.spaces,
        "essentials": filtered_essentials,
    });
    let layout_digest = zen_record_digest("layout", &layout_data);
    records.insert(
        LAYOUT_RECORD_ID.to_string(),
        ("layout".to_string(), layout_data, layout_digest),
    );

    (records, held)
}

pub struct SpacesEngine<'a> {
    pub state: &'a mut EngineSyncState,
    pub store_file: &'a mut ZenSpacesSyncStoreFile,
    pub snapshot: &'a SyncedSpacesSnapshot,
    pub sync_normal_tabs: bool,
    pub applied_stamps: &'a mut HashMap<String, u64>,
    pub pending_space_deletes: &'a mut Vec<PendingRemoteSpaceDelete>,
    pub approved_space_deletes: &'a mut HashSet<String>,
    pub out_delta: &'a mut Option<SyncedSpacesDelta>,
    staged: Vec<IncomingBso>,
    pending_uploaded_digests: HashMap<String, Option<String>>,
}

impl<'a> SpacesEngine<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        state: &'a mut EngineSyncState,
        store_file: &'a mut ZenSpacesSyncStoreFile,
        snapshot: &'a SyncedSpacesSnapshot,
        sync_normal_tabs: bool,
        applied_stamps: &'a mut HashMap<String, u64>,
        pending_space_deletes: &'a mut Vec<PendingRemoteSpaceDelete>,
        approved_space_deletes: &'a mut HashSet<String>,
        out_delta: &'a mut Option<SyncedSpacesDelta>,
    ) -> Self {
        Self {
            state,
            store_file,
            snapshot,
            sync_normal_tabs,
            applied_stamps,
            pending_space_deletes,
            approved_space_deletes,
            out_delta,
            staged: Vec::new(),
            pending_uploaded_digests: HashMap::new(),
        }
    }
}

impl SyncEngine for SpacesEngine<'_> {
    fn collection_name(&self) -> &'static str {
        SPACES_COLLECTION
    }

    fn engine_version(&self) -> u32 {
        SPACES_ENGINE_VERSION
    }

    fn sync_started(&mut self) -> Result<()> {
        self.staged.clear();
        self.pending_uploaded_digests.clear();
        Ok(())
    }

    fn stage_incoming(&mut self, inbound: Vec<IncomingBso>, _telem: &mut EngineTelemetry) -> Result<()> {
        self.staged.extend(inbound);
        Ok(())
    }

    fn apply(&mut self, timestamp: ServerTimestamp, telem: &mut EngineTelemetry) -> Result<Vec<OutgoingBso>> {
        let local_space_ids: HashMap<&str, &str> = self
            .snapshot
            .spaces
            .iter()
            .map(|s| (s.uuid.as_str(), s.name.as_str()))
            .collect();
        let local_tab_ids: HashSet<&str> = self.snapshot.tabs.iter().map(|t| t.tab_id.as_str()).collect();
        let local_folder_ids: HashSet<&str> = self.snapshot.folders.iter().map(|f| f.folder_id.as_str()).collect();
        let local_split_ids: HashSet<&str> = self.snapshot.splits.iter().map(|s| s.split_id.as_str()).collect();
        let current_stamp = self.snapshot.collection_stamp;

        let mut delta = SyncedSpacesDelta {
            first_sync: !self.store_file.first_sync_animation_shown && !self.staged.is_empty(),
            ..SyncedSpacesDelta::default()
        };
        let mut has_delta = false;

        for bso in self.staged.drain(..) {
            if bso.deleted {
                if bso.id == LAYOUT_RECORD_ID {
                    continue;
                }
                if self.store_file.passthrough_containers.remove(&bso.id).is_some() {
                    delta.delete_container_guids.push(bso.id.clone());
                    has_delta = true;
                } else if local_tab_ids.contains(bso.id.as_str()) {
                    delta.delete_tab_ids.push(bso.id.clone());
                    has_delta = true;
                } else if local_split_ids.contains(bso.id.as_str()) {
                    delta.delete_split_ids.push(bso.id.clone());
                    has_delta = true;
                } else if local_folder_ids.contains(bso.id.as_str()) {
                    delta.delete_folder_ids.push(bso.id.clone());
                    has_delta = true;
                } else if let Some(space_name) = local_space_ids.get(bso.id.as_str()) {
                    // Zen rule: NEVER delete the last remaining space; otherwise ask the user first.
                    if self.snapshot.spaces.len() > 1 {
                        if self.approved_space_deletes.remove(&bso.id) {
                            delta.delete_space_uuids.push(bso.id.clone());
                            has_delta = true;
                        } else if !self.pending_space_deletes.iter().any(|p| p.space_uuid == bso.id) {
                            self.pending_space_deletes.push(PendingRemoteSpaceDelete {
                                space_uuid: bso.id.clone(),
                                space_name: if space_name.is_empty() {
                                    bso.id.clone()
                                } else {
                                    (*space_name).to_string()
                                },
                            });
                            // Leave unacknowledged until user confirms or declines.
                            continue;
                        }
                    }
                }
                self.store_file.uploaded.remove(&bso.id);
                self.applied_stamps.insert(bso.id, current_stamp);
                telem.incoming_applied += 1;
                continue;
            }

            let Some(kind) = bso.payload.get("kind").and_then(|v| v.as_str()) else {
                continue;
            };
            let Some(data) = bso.payload.get("data") else {
                continue;
            };

            let mut ack = true;
            match kind {
                "container" => {
                    if let Ok(c) = serde_json::from_value::<SyncedContainer>(data.clone())
                        && !c.guid.is_empty()
                        && !c.name.is_empty()
                    {
                        // Keep remote container records verbatim for passthrough (Zendia has no cookie containers yet).
                        self.store_file.passthrough_containers.insert(c.guid.clone(), c.clone());
                        delta.upsert_containers.push(c);
                        has_delta = true;
                    }
                }
                "space" => {
                    if let Ok(space) = serde_json::from_value::<SyncedSpace>(data.clone())
                        && !space.uuid.is_empty()
                    {
                        delta.upsert_spaces.push(space);
                        has_delta = true;
                    }
                }
                "tab" => {
                    if let Ok(tab) = serde_json::from_value::<SyncedSpaceTab>(data.clone()) {
                        if tab.url.is_empty() || tab.url == "about:blank" {
                            continue;
                        }
                        // Zen rule: ignore & leave unacknowledged when `pinned == false` and normal-tabs sync is off.
                        if !tab.pinned && !tab.essential && !self.sync_normal_tabs {
                            ack = false;
                        } else {
                            delta.upsert_tabs.push(tab);
                            has_delta = true;
                        }
                    }
                }
                "folder" => {
                    if let Ok(folder) = serde_json::from_value::<SyncedSpaceFolder>(data.clone())
                        && !folder.folder_id.is_empty()
                    {
                        delta.upsert_folders.push(folder);
                        has_delta = true;
                    }
                }
                "split" => {
                    if let Ok(split) = serde_json::from_value::<SyncedSpaceSplit>(data.clone()) {
                        if !split.pinned && !self.sync_normal_tabs {
                            ack = false;
                        } else if split.tabs.len() >= 2 {
                            delta.upsert_splits.push(split);
                            has_delta = true;
                        }
                    }
                }
                "layout" => {
                    if let Ok(layout) = serde_json::from_value::<SyncedSpacesLayout>(data.clone()) {
                        delta.layout = Some(layout);
                        has_delta = true;
                    }
                }
                _ => {
                    // Unknown future kind: skip and leave unacknowledged.
                    ack = false;
                }
            }

            if ack {
                let digest = zen_record_digest(kind, data);
                self.store_file.uploaded.insert(bso.id.clone(), digest);
                self.applied_stamps.insert(bso.id, current_stamp);
                telem.incoming_applied += 1;
            }
        }

        if has_delta {
            if delta.first_sync {
                self.store_file.first_sync_animation_shown = true;
            }
            *self.out_delta = Some(delta);
        }
        self.state.last_sync = self.state.last_sync.max(timestamp);

        // Compute outgoing diff against `zen-spaces-sync.json` digests (with Zen's skew-window guard).
        let (projected, held) = project_local_records(
            self.snapshot,
            &self.store_file.passthrough_containers,
            self.sync_normal_tabs,
        );
        if projected.is_empty() {
            return Ok(Vec::new());
        }

        let mut outgoing = Vec::new();
        for (id, (kind, data, digest)) in &projected {
            if self.applied_stamps.get(id).copied() == Some(current_stamp) {
                continue;
            }
            if self.store_file.uploaded.get(id) != Some(digest) {
                self.pending_uploaded_digests.insert(id.clone(), Some(digest.clone()));
                outgoing.push(OutgoingBso::from_cleartext(
                    id.clone(),
                    json!({
                        "id": id,
                        "kind": kind,
                        "data": data,
                    }),
                ));
            }
        }
        for id in self.store_file.uploaded.keys() {
            if projected.contains_key(id)
                || held.contains(id)
                || id == LAYOUT_RECORD_ID
                || self.applied_stamps.get(id).copied() == Some(current_stamp)
            {
                continue;
            }
            self.pending_uploaded_digests.insert(id.clone(), None);
            outgoing.push(OutgoingBso::tombstone(id.clone()));
        }

        Ok(outgoing)
    }

    fn set_uploaded(&mut self, new_timestamp: ServerTimestamp, ids: Vec<Guid>) -> Result<()> {
        self.state.last_sync = self.state.last_sync.max(new_timestamp);
        for id in ids {
            if let Some(entry) = self.pending_uploaded_digests.remove(&id) {
                match entry {
                    Some(digest) => {
                        self.store_file.uploaded.insert(id, digest);
                    }
                    None => {
                        self.store_file.uploaded.remove(&id);
                    }
                }
            }
        }
        Ok(())
    }

    fn get_collection_request(&self, server_timestamp: ServerTimestamp) -> Result<Option<CollectionRequest>> {
        if server_timestamp > ServerTimestamp::ZERO && server_timestamp <= self.state.last_sync {
            return Ok(None);
        }
        Ok(Some(
            CollectionRequest::new(SPACES_COLLECTION).newer_than(self.state.last_sync),
        ))
    }

    fn get_sync_assoc(&self) -> Result<EngineSyncAssociation> {
        Ok(self.state.assoc.clone())
    }

    fn reset(&mut self, assoc: &EngineSyncAssociation) -> Result<()> {
        self.state.assoc = assoc.clone();
        self.state.last_sync = ServerTimestamp::ZERO;
        self.store_file.uploaded.clear();
        self.applied_stamps.clear();
        Ok(())
    }

    /// Zen Spaces Sync rule: NEVER delete user workspaces on an engine wipe (`ZenSpacesSyncStore.wipe`).
    fn wipe(&mut self) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_snapshot() -> SyncedSpacesSnapshot {
        SyncedSpacesSnapshot {
            containers: vec![],
            spaces: vec![
                SyncedSpace {
                    uuid: "space-work".to_string(),
                    name: "Work".to_string(),
                    icon: Some("briefcase".to_string()),
                    theme: Some(json!({"type": "gradient", "rotation": 45})),
                    container_guid: Some("builtin-2".to_string()),
                    children: vec!["tab-pin".to_string(), "tab-normal".to_string()],
                },
                SyncedSpace {
                    uuid: "space-personal".to_string(),
                    name: "Personal".to_string(),
                    icon: None,
                    theme: None,
                    container_guid: None,
                    children: vec![],
                },
            ],
            tabs: vec![
                SyncedSpaceTab {
                    tab_id: "tab-pin".to_string(),
                    url: "https://example.org/".to_string(),
                    title: "Example".to_string(),
                    icon: "data:image/png;base64,AA==".to_string(),
                    container_guid: Some("builtin-2".to_string()),
                    essential: false,
                    pinned: true,
                    workspace_uuid: Some("space-work".to_string()),
                    folder_id: None,
                    static_label: None,
                    has_static_icon: false,
                    default_container: false,
                },
                SyncedSpaceTab {
                    tab_id: "tab-normal".to_string(),
                    url: "https://news.example/".to_string(),
                    title: "News".to_string(),
                    icon: "https://remote.example/fav.ico".to_string(),
                    container_guid: None,
                    essential: false,
                    pinned: false,
                    workspace_uuid: Some("space-work".to_string()),
                    folder_id: None,
                    static_label: None,
                    has_static_icon: false,
                    default_container: false,
                },
            ],
            folders: vec![],
            splits: vec![],
            layout: Some(SyncedSpacesLayout {
                spaces: vec!["space-work".to_string(), "space-personal".to_string()],
                essentials: BTreeMap::new(),
            }),
            collection_stamp: 1,
        }
    }

    #[test]
    fn normal_tabs_held_back_when_pref_disabled_and_no_tombstone_uploaded() {
        let snap = sample_snapshot();
        let (proj_off, held) = project_local_records(&snap, &BTreeMap::new(), false);
        assert!(proj_off.contains_key("tab-pin"));
        assert!(!proj_off.contains_key("tab-normal"));
        assert!(held.contains("tab-normal"));

        let (proj_on, held_on) = project_local_records(&snap, &BTreeMap::new(), true);
        assert!(proj_on.contains_key("tab-normal"));
        assert!(held_on.is_empty());
        // Remote http/https icons are stripped per Zen's syncableIconUrl.
        assert_eq!(proj_on["tab-normal"].1["icon"], json!(""));
        assert_eq!(proj_off["tab-pin"].1["icon"], json!("data:image/png;base64,AA=="));
    }

    #[test]
    fn remote_space_delete_asks_confirmation_and_never_deletes_last_space() {
        let mut snap = sample_snapshot();
        let mut engine_state = EngineSyncState::default();
        let mut store_file = ZenSpacesSyncStoreFile::default();
        let mut stamps = HashMap::new();
        let mut pending = Vec::new();
        let mut approved = HashSet::new();
        let mut out_delta = None;

        // 2 spaces: remote delete prompts confirmation instead of deleting immediately.
        {
            let mut eng = SpacesEngine::new(
                &mut engine_state,
                &mut store_file,
                &snap,
                false,
                &mut stamps,
                &mut pending,
                &mut approved,
                &mut out_delta,
            );
            let mut telem = EngineTelemetry::default();
            eng.stage_incoming(
                vec![IncomingBso {
                    id: "space-personal".to_string(),
                    modified: ServerTimestamp(1000),
                    sortindex: None,
                    ttl: None,
                    payload: json!({"id": "space-personal", "deleted": true}),
                    deleted: true,
                }],
                &mut telem,
            )
            .unwrap();
            let _ = eng.apply(ServerTimestamp(1000), &mut telem).unwrap();
        }
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].space_uuid, "space-personal");
        assert!(out_delta.is_none());

        // 1 space left: never deletes or prompts for last space.
        snap.spaces.truncate(1);
        pending.clear();
        {
            let mut eng = SpacesEngine::new(
                &mut engine_state,
                &mut store_file,
                &snap,
                false,
                &mut stamps,
                &mut pending,
                &mut approved,
                &mut out_delta,
            );
            let mut telem = EngineTelemetry::default();
            eng.stage_incoming(
                vec![IncomingBso {
                    id: "space-work".to_string(),
                    modified: ServerTimestamp(2000),
                    sortindex: None,
                    ttl: None,
                    payload: json!({"id": "space-work", "deleted": true}),
                    deleted: true,
                }],
                &mut telem,
            )
            .unwrap();
            let _ = eng.apply(ServerTimestamp(2000), &mut telem).unwrap();
        }
        assert!(pending.is_empty());
        assert!(out_delta.is_none());
    }

    #[test]
    fn remote_containers_are_passed_through_verbatim() {
        let snap = sample_snapshot();
        let mut engine_state = EngineSyncState::default();
        let mut store_file = ZenSpacesSyncStoreFile::default();
        let mut stamps = HashMap::new();
        let mut pending = Vec::new();
        let mut approved = HashSet::new();
        let mut out_delta = None;

        let mut eng = SpacesEngine::new(
            &mut engine_state,
            &mut store_file,
            &snap,
            false,
            &mut stamps,
            &mut pending,
            &mut approved,
            &mut out_delta,
        );
        let mut telem = EngineTelemetry::default();
        eng.stage_incoming(
            vec![IncomingBso {
                id: "builtin-1".to_string(),
                modified: ServerTimestamp(1000),
                sortindex: None,
                ttl: None,
                payload: json!({
                    "id": "builtin-1",
                    "kind": "container",
                    "data": { "guid": "builtin-1", "name": "Personal", "icon": "fingerprint", "color": "blue" }
                }),
                deleted: false,
            }],
            &mut telem,
        )
        .unwrap();
        let _ = eng.apply(ServerTimestamp(1000), &mut telem).unwrap();
        assert!(store_file.passthrough_containers.contains_key("builtin-1"));
        assert_eq!(out_delta.unwrap().upsert_containers.len(), 1);
    }
}
