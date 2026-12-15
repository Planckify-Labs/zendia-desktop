// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Persistence of the per-site permission decisions the core owns, in `<profile>/site-settings.json`.
//!
//! The engine stores the kinds it enforces itself (location, microphone, notifications through its permission
//! manager; autoplay and Tracking Protection exceptions through its settings), so those never go in this file. Every
//! other kind the old fork lists is stored here, per origin, in the order the decisions were made.

use crate::profiles::active_profile_file;
use crate::site_info::{PermissionState, SiteInfo, SitePermission, SitePermissionKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const SITE_STORE_VERSION: u32 = 1;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteStoreRecord {
    #[serde(default)]
    pub version: u32,
    /// Origin (as [`crate::site_info::origin_for_url`] gives it) → decisions in the order they were made.
    #[serde(default)]
    pub sites: BTreeMap<String, Vec<StoredPermission>>,
    /// The site panel's extension tiles, in the order the user put them with Move Up / Move Down.
    #[serde(default)]
    pub extension_order: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredPermission {
    pub kind: String,
    pub state: String,
}

/// `<profile>/site-settings.json` for the active profile.
pub fn site_store_profile_path() -> Option<PathBuf> {
    active_profile_file("site-settings.json")
}

/// The decisions in `sites` that belong in the file: every kind the engine does not store itself.
pub fn record_from_sites<'a>(
    sites: impl IntoIterator<Item = &'a SiteInfo>,
    extension_order: &[crate::modules::ExtensionId],
) -> SiteStoreRecord {
    let mut record = SiteStoreRecord {
        version: SITE_STORE_VERSION,
        sites: BTreeMap::new(),
        extension_order: extension_order.iter().map(|id| id.0.clone()).collect(),
    };
    for info in sites {
        let mut stored: Vec<StoredPermission> = info
            .permissions
            .iter()
            .filter(|perm| is_core_stored(perm.kind) && perm.state != PermissionState::Prompt)
            .map(|perm| StoredPermission {
                kind: perm.kind.as_str().to_string(),
                state: perm.state.as_str().to_string(),
            })
            .collect();
        stored.extend(info.storage_access.iter().map(|site| StoredPermission {
            kind: format!("{STORAGE_ACCESS_KIND}{SCHEME_SEPARATOR}{site}"),
            state: PermissionState::Allow.as_str().to_string(),
        }));
        stored.extend(info.storage_access_blocked.iter().map(|site| StoredPermission {
            kind: format!("{STORAGE_ACCESS_KIND}{SCHEME_SEPARATOR}{site}"),
            state: PermissionState::Block.as_str().to_string(),
        }));
        stored.extend(info.open_schemes.iter().map(|scheme| StoredPermission {
            kind: format!(
                "{}{SCHEME_SEPARATOR}{scheme}",
                SitePermissionKind::OpenProtocolHandler.as_str()
            ),
            state: PermissionState::Allow.as_str().to_string(),
        }));
        if !stored.is_empty() {
            record.sites.insert(info.origin.clone(), stored);
        }
    }
    record
}

/// Separates a kind from the scheme it is for, as Firefox names its `open-protocol-handler^<scheme>` permissions. A
/// build that does not know such entries skips them.
const SCHEME_SEPARATOR: char = '^';

/// The link schemes `origin` may always open in their apps (`open_protocol_handler^<scheme>` entries).
pub fn open_schemes_for(record: &SiteStoreRecord, origin: &str) -> Vec<String> {
    let prefix = format!("{}{SCHEME_SEPARATOR}", SitePermissionKind::OpenProtocolHandler.as_str());
    record
        .sites
        .get(origin)
        .into_iter()
        .flatten()
        .filter(|entry| entry.state == PermissionState::Allow.as_str())
        .filter_map(|entry| entry.kind.strip_prefix(&prefix))
        .filter(|scheme| !scheme.is_empty())
        .map(str::to_string)
        .collect()
}

/// The Storage Access API's decisions, one per embedded site (`storage_access^<embedded origin>`), as Firefox keeps
/// `3rdPartyStorage^<origin>` on the top-level site.
pub const STORAGE_ACCESS_KIND: &str = "storage_access";

/// The embedded sites `origin` lets use their cookies, and those it refused (`storage_access^<site>` entries).
pub fn storage_access_for(record: &SiteStoreRecord, origin: &str) -> (Vec<String>, Vec<String>) {
    let prefix = format!("{STORAGE_ACCESS_KIND}{SCHEME_SEPARATOR}");
    let mut allowed = Vec::new();
    let mut blocked = Vec::new();
    for entry in record.sites.get(origin).into_iter().flatten() {
        let Some(site) = entry.kind.strip_prefix(&prefix).filter(|site| !site.is_empty()) else {
            continue;
        };
        if entry.state == PermissionState::Allow.as_str() {
            allowed.push(site.to_string());
        } else if entry.state == PermissionState::Block.as_str() {
            blocked.push(site.to_string());
        }
    }
    (allowed, blocked)
}

/// Whether the core, not the engine, keeps `kind`'s decisions.
pub fn is_core_stored(kind: SitePermissionKind) -> bool {
    !kind.is_engine_permission() && kind != SitePermissionKind::Autoplay
}

/// The decisions of `record` for `origin`, skipping entries this build does not know.
pub fn permissions_for(record: &SiteStoreRecord, origin: &str) -> Vec<SitePermission> {
    record
        .sites
        .get(origin)
        .map(|stored| {
            stored
                .iter()
                .filter_map(|entry| {
                    let kind = SitePermissionKind::parse(&entry.kind)?;
                    let state = PermissionState::parse(&entry.state)?;
                    (is_core_stored(kind) && state != PermissionState::Prompt).then_some(SitePermission { kind, state })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Writes `record` atomically (`.tmp`, sync, rename).
pub fn save_site_store_to(path: &Path, record: &SiteStoreRecord) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create `{}`: {e}", parent.display()))?;
    }
    let tmp = PathBuf::from(format!("{}.tmp", path.display()));
    let mut normalized = record.clone();
    normalized.version = SITE_STORE_VERSION;
    let bytes = serde_json::to_vec_pretty(&normalized).map_err(|e| format!("serialize site settings: {e}"))?;
    let mut file = File::create(&tmp).map_err(|e| format!("create `{}`: {e}", tmp.display()))?;
    file.write_all(&bytes)
        .map_err(|e| format!("write `{}`: {e}", tmp.display()))?;
    file.sync_all().map_err(|e| format!("sync `{}`: {e}", tmp.display()))?;
    drop(file);
    fs::rename(&tmp, path).map_err(|e| format!("rename `{}`: {e}", tmp.display()))
}

/// Reads `path`; a missing file is an empty store.
pub fn load_site_store_from(path: &Path) -> Result<SiteStoreRecord, String> {
    if !path.is_file() {
        return Ok(SiteStoreRecord::default());
    }
    let bytes = fs::read(path).map_err(|e| format!("read `{}`: {e}", path.display()))?;
    let record: SiteStoreRecord =
        serde_json::from_slice(&bytes).map_err(|e| format!("parse `{}`: {e}", path.display()))?;
    if record.version > SITE_STORE_VERSION {
        return Err(format!(
            "unsupported future site-settings.json version {}",
            record.version
        ));
    }
    Ok(record)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_core_kinds_in_order_and_round_trips() {
        let mut info = SiteInfo::for_url("https://example.com/page");
        info.set_permission(SitePermissionKind::Xr, PermissionState::Allow);
        info.set_permission(SitePermissionKind::Location, PermissionState::Block);
        info.set_permission(SitePermissionKind::Cookies, PermissionState::AllowSession);
        info.set_permission(SitePermissionKind::Autoplay, PermissionState::BlockAll);
        info.set_permission(SitePermissionKind::Camera, PermissionState::Block);
        info.set_permission(SitePermissionKind::Popups, PermissionState::Block);

        let record = record_from_sites([&info], &[]);
        let kinds: Vec<_> = permissions_for(&record, "https://example.com")
            .into_iter()
            .map(|perm| (perm.kind, perm.state))
            .collect();
        assert_eq!(
            kinds,
            vec![
                (SitePermissionKind::Xr, PermissionState::Allow),
                (SitePermissionKind::Cookies, PermissionState::AllowSession),
                (SitePermissionKind::Popups, PermissionState::Block),
            ],
            "engine kinds stay out; the rest keep their order"
        );

        let dir = std::env::temp_dir().join(format!("zendia-site-store-{}", std::process::id()));
        let path = dir.join("site-settings.json");
        save_site_store_to(&path, &record).unwrap();
        assert_eq!(load_site_store_from(&path).unwrap(), record);
        let _ = fs::remove_dir_all(dir);
    }
}
