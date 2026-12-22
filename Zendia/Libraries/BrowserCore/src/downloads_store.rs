// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Atomic persistence and schema migration for `<profile>/downloads/downloads.json`.

use crate::downloads::current_unix_seconds;
use crate::model::{Download, DownloadOwner, DownloadStatus};
use crate::profiles::active_profile_dir;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Current schema version for `<profile>/downloads/downloads.json`.
pub const DOWNLOADS_STORE_VERSION: u32 = 1;

/// On-disk envelope persisted in `<profile>/downloads/downloads.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadsStoreRecord {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub next_download_id: u64,
    #[serde(default)]
    pub downloads: Vec<Download>,
}

fn default_version() -> u32 {
    DOWNLOADS_STORE_VERSION
}

impl Default for DownloadsStoreRecord {
    fn default() -> Self {
        Self {
            version: DOWNLOADS_STORE_VERSION,
            next_download_id: 1,
            downloads: Vec::new(),
        }
    }
}

/// Returns `<profile>/downloads/downloads.json` for the active profile.
pub fn downloads_store_profile_path() -> Option<PathBuf> {
    active_profile_dir().map(|dir| dir.join("downloads").join("downloads.json"))
}

/// Where Windows keeps one of the user's folders (`FOLDERID_Downloads`, `FOLDERID_Pictures`), moved or not.
#[cfg(target_os = "windows")]
pub(crate) fn known_folder(id: &windows_sys::core::GUID) -> Option<PathBuf> {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::SHGetKnownFolderPath;
    let mut raw: *mut u16 = std::ptr::null_mut();
    let hr = unsafe { SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut raw) };
    if hr != 0 || raw.is_null() {
        return None;
    }
    let mut len = 0usize;
    while unsafe { *raw.add(len) } != 0 {
        len += 1;
    }
    let path = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(raw, len) });
    unsafe { CoTaskMemFree(raw.cast()) };
    (!path.trim().is_empty()).then(|| PathBuf::from(path))
}

/// Returns the default destination directory for user downloads (`$ZENDIA_DOWNLOAD_DIR`, Windows Known Folder
/// `FOLDERID_Downloads`, or `$HOME/Downloads`).
pub fn default_user_downloads_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("ZENDIA_DOWNLOAD_DIR")
        && !custom.trim().is_empty()
    {
        return PathBuf::from(custom);
    }
    #[cfg(target_os = "windows")]
    if let Some(path) = known_folder(&windows_sys::Win32::UI::Shell::FOLDERID_Downloads) {
        return path;
    }
    if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE"))
        && !home.trim().is_empty()
    {
        return PathBuf::from(home).join("Downloads");
    }
    std::env::temp_dir().join("zendia-downloads")
}

/// Captures persistable downloads from `downloads` (excluding private-browsing and simulated gallery fixtures).
pub fn record_from_downloads(downloads: &[Download]) -> DownloadsStoreRecord {
    let persisted: Vec<Download> = downloads
        .iter()
        .filter(|d| !d.is_private && !d.simulated)
        .cloned()
        .collect();
    let next_download_id = persisted.iter().map(|d| d.id.0).max().unwrap_or(0) + 1;
    DownloadsStoreRecord {
        version: DOWNLOADS_STORE_VERSION,
        next_download_id,
        downloads: persisted,
    }
}

/// Saves `record` atomically via `downloads.json.tmp` + `sync_all()` + `fs::rename`.
pub fn save_downloads_store_to(path: &Path, record: &DownloadsStoreRecord) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("failed to create `{}`: {e}", parent.display()))?;
    }
    let tmp_path = PathBuf::from(format!("{}.tmp", path.display()));
    let mut normalized = record.clone();
    normalized.version = DOWNLOADS_STORE_VERSION;
    let bytes = serde_json::to_vec_pretty(&normalized).map_err(|e| format!("serialize downloads store: {e}"))?;

    let mut file = File::create(&tmp_path).map_err(|e| format!("create `{}`: {e}", tmp_path.display()))?;
    file.write_all(&bytes)
        .map_err(|e| format!("write `{}`: {e}", tmp_path.display()))?;
    file.sync_all()
        .map_err(|e| format!("sync `{}`: {e}", tmp_path.display()))?;
    drop(file);

    fs::rename(&tmp_path, path).map_err(|e| format!("rename `{}` -> `{}`: {e}", tmp_path.display(), path.display()))
}

/// Loads and migrates `<profile>/downloads/downloads.json` if present.
pub fn load_downloads_store_from(path: &Path) -> Result<Option<DownloadsStoreRecord>, String> {
    if !path.is_file() {
        return Ok(None);
    }
    let bytes = fs::read(path).map_err(|e| format!("read `{}`: {e}", path.display()))?;
    let raw: Value = serde_json::from_slice(&bytes).map_err(|e| format!("parse `{}`: {e}", path.display()))?;
    migrate_downloads_store_value(raw).map(Some)
}

/// Migrates unversioned (`v0` bare array or unversioned object) payloads to [`DOWNLOADS_STORE_VERSION`].
pub fn migrate_downloads_store_value(raw: Value) -> Result<DownloadsStoreRecord, String> {
    match raw {
        Value::Array(items) => {
            let downloads: Vec<Download> =
                serde_json::from_value(Value::Array(items)).map_err(|e| format!("v0 array migration: {e}"))?;
            let next_download_id = downloads.iter().map(|d| d.id.0).max().unwrap_or(0) + 1;
            Ok(DownloadsStoreRecord {
                version: DOWNLOADS_STORE_VERSION,
                next_download_id,
                downloads,
            })
        }
        mut obj @ Value::Object(_) => {
            let version = obj.get("version").and_then(Value::as_u64).unwrap_or(0) as u32;
            if version > DOWNLOADS_STORE_VERSION {
                return Err(format!("unsupported future downloads.json version {version}"));
            }
            if version == 0
                && let Some(map) = obj.as_object_mut()
            {
                map.insert("version".to_string(), Value::from(DOWNLOADS_STORE_VERSION));
            }
            let mut rec: DownloadsStoreRecord =
                serde_json::from_value(obj).map_err(|e| format!("invalid downloads.json schema: {e}"))?;
            let min_next = rec.downloads.iter().map(|d| d.id.0).max().unwrap_or(0) + 1;
            if rec.next_download_id < min_next {
                rec.next_download_id = min_next;
            }
            Ok(rec)
        }
        _ => Err("downloads.json root must be an object or array".to_string()),
    }
}

/// Normalizes persisted downloads at startup according to `resume_on_start`, returning `(normalized_list, to_resume)`.
pub fn prepare_startup_downloads(
    mut downloads: Vec<Download>,
    resume_on_start: bool,
) -> (Vec<Download>, Vec<Download>) {
    let now = current_unix_seconds();
    let mut to_resume = Vec::new();

    for dl in &mut downloads {
        dl.speed_bytes_per_sec = None;
        dl.eta_secs = None;
        dl.connections_active = 0;

        match dl.status {
            DownloadStatus::Completed => {
                if let Some(path) = dl.target_path.as_deref() {
                    dl.file_exists = Path::new(path).is_file();
                }
            }
            // Waiting in a queue: the queue starts it when its turn and its schedule come.
            DownloadStatus::Queued if dl.owner == DownloadOwner::Engine => {}
            // A video or gallery that was running waits in its queue again, which starts a few at a time (a playlist
            // of hundreds must not all start at once on the next launch).
            DownloadStatus::Probing
            | DownloadStatus::InProgress
            | DownloadStatus::Verifying
            | DownloadStatus::WaitingToRetry { .. }
                if dl.owner == DownloadOwner::Engine
                    && resume_on_start
                    && matches!(
                        dl.kind,
                        crate::model::DownloadKind::Video | crate::model::DownloadKind::Gallery
                    ) =>
            {
                dl.status = DownloadStatus::Queued;
                dl.updated_at_unix = now;
            }
            DownloadStatus::Queued
            | DownloadStatus::Probing
            | DownloadStatus::InProgress
            | DownloadStatus::Verifying
            | DownloadStatus::WaitingToRetry { .. } => {
                if dl.owner == DownloadOwner::Engine {
                    if resume_on_start {
                        dl.status = DownloadStatus::InProgress;
                        dl.updated_at_unix = now;
                        to_resume.push(dl.clone());
                    } else {
                        dl.status = DownloadStatus::Paused;
                    }
                } else {
                    // Page-owned downloads from a prior process are reconciled if Hub still tracks them, else paused.
                    dl.status = DownloadStatus::Paused;
                }
            }
            DownloadStatus::Paused
            | DownloadStatus::Failed { .. }
            | DownloadStatus::Damaged { .. }
            | DownloadStatus::Cancelled => {}
        }
    }

    (downloads, to_resume)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::DownloadId;
    use serde_json::json;

    /// Videos that were running when Zendia closed wait in their queue on the next launch instead of all resuming.
    #[test]
    fn running_videos_go_back_to_their_queue_on_launch() {
        let rows: Vec<Download> = (1..=500)
            .map(|i| Download {
                id: DownloadId(i),
                kind: crate::model::DownloadKind::Video,
                status: DownloadStatus::Probing,
                ..Download::default()
            })
            .chain(std::iter::once(Download {
                id: DownloadId(900),
                status: DownloadStatus::InProgress,
                ..Download::default()
            }))
            .collect();
        let (rows, resume) = prepare_startup_downloads(rows, true);
        assert_eq!(resume.len(), 1, "only the plain file resumes at once");
        assert_eq!(resume[0].id, DownloadId(900));
        assert!(
            rows.iter()
                .filter(|d| d.id.0 <= 500)
                .all(|d| d.status == DownloadStatus::Queued)
        );
    }

    #[test]
    fn store_round_trip_excludes_private_and_simulated_and_honors_resume_on_start() {
        let dir = std::env::temp_dir().join(format!("zdl-core-store-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("downloads").join("downloads.json");

        let running = Download {
            id: DownloadId(1),
            filename: "ubuntu.iso".to_string(),
            url: "https://releases.example.org/ubuntu.iso".to_string(),
            bytes_received: 50_000_000,
            total_bytes: Some(200_000_000),
            status: DownloadStatus::InProgress,
            target_folder: Some("/tmp".to_string()),
            owner: DownloadOwner::Engine,
            ..Download::default()
        };
        let private_dl = Download {
            id: DownloadId(2),
            filename: "secret.pdf".to_string(),
            url: "https://example.org/secret.pdf".to_string(),
            status: DownloadStatus::Completed,
            is_private: true,
            ..Download::default()
        };
        let simulated_dl = Download {
            id: DownloadId(3),
            filename: "sample.zip".to_string(),
            url: "https://example.org/sample.zip".to_string(),
            status: DownloadStatus::InProgress,
            simulated: true,
            ..Download::default()
        };

        let record = record_from_downloads(&[running, private_dl, simulated_dl]);
        assert_eq!(record.downloads.len(), 1);
        save_downloads_store_to(&path, &record).unwrap();

        let loaded = load_downloads_store_from(&path).unwrap().unwrap();
        assert_eq!(loaded.version, DOWNLOADS_STORE_VERSION);
        assert_eq!(loaded.downloads.len(), 1);

        let (resumed_list, auto_resume) = prepare_startup_downloads(loaded.downloads.clone(), true);
        assert_eq!(resumed_list[0].status, DownloadStatus::InProgress);
        assert_eq!(auto_resume.len(), 1);

        let (paused_list, no_resume) = prepare_startup_downloads(loaded.downloads, false);
        assert_eq!(paused_list[0].status, DownloadStatus::Paused);
        assert!(no_resume.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rows_waiting_in_a_queue_stay_queued_at_startup() {
        let waiting = Download {
            id: DownloadId(1),
            status: DownloadStatus::Queued,
            owner: DownloadOwner::Engine,
            ..Download::default()
        };
        let running = Download {
            id: DownloadId(2),
            status: DownloadStatus::InProgress,
            owner: DownloadOwner::Engine,
            ..Download::default()
        };
        let (rows, resume) = prepare_startup_downloads(vec![waiting, running], true);
        assert_eq!(rows[0].status, DownloadStatus::Queued);
        assert_eq!(resume.iter().map(|d| d.id).collect::<Vec<_>>(), vec![DownloadId(2)]);
    }

    #[test]
    fn migrates_legacy_array_downloads_json() {
        let v0 = json!([
            {
                "id": 9,
                "filename": "legacy.tar.gz",
                "url": "https://example.org/legacy.tar.gz",
                "bytes_received": 1024,
                "total_bytes": 2048,
                "status": "Paused",
                "updated_at_unix": 1700000000,
                "file_exists": false,
                "open_when_done": false
            }
        ]);
        let migrated = migrate_downloads_store_value(v0).unwrap();
        assert_eq!(migrated.version, DOWNLOADS_STORE_VERSION);
        assert_eq!(migrated.next_download_id, 10);
        assert_eq!(migrated.downloads.len(), 1);
        assert_eq!(migrated.downloads[0].filename, "legacy.tar.gz");
        assert_eq!(migrated.downloads[0].status, DownloadStatus::Paused);
    }
}
