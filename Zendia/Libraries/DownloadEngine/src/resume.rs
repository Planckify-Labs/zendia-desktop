// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Atomic `<name>.zdl.json` sidecar resume state and schema migration.

use crate::error::EngineError;
use crate::fault::StoredCookie;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use zendia_download_protocol::SegmentSnapshot;

/// Current schema version written to `<name>.zdl.json`.
pub const RESUME_STATE_VERSION: u32 = 1;

/// On-disk metadata persisted beside `<name>.zdl.part` so interrupted multi-segment downloads resume safely.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumeState {
    #[serde(default = "default_version")]
    pub version: u32,
    pub url: String,
    pub final_url: String,
    pub filename: String,
    #[serde(default)]
    pub total_bytes: Option<u64>,
    pub bytes_received: u64,
    #[serde(default)]
    pub accepts_ranges: bool,
    #[serde(default)]
    pub is_endless: bool,
    #[serde(default)]
    pub etag: Option<String>,
    #[serde(default)]
    pub last_modified: Option<String>,
    #[serde(default)]
    pub mime_type: Option<String>,
    #[serde(default)]
    pub server_ip: Option<String>,
    #[serde(default)]
    pub segments: Vec<SegmentSnapshot>,
    /// Coalesced half-open `[start, end)` byte intervals committed into `<name>.zdl.part` (used for 64-byte overlap checks).
    #[serde(default)]
    pub present_ranges: Vec<(u64, u64)>,
    #[serde(default)]
    pub cookies: Vec<StoredCookie>,
    #[serde(default)]
    pub updated_at_unix: u64,
}

fn default_version() -> u32 {
    RESUME_STATE_VERSION
}

/// Returns `<target_dir>/<filename>.zdl.part`.
pub fn part_file_path(target_dir: &Path, filename: &str) -> PathBuf {
    target_dir.join(format!("{filename}.zdl.part"))
}

/// Returns `<target_dir>/<filename>.zdl.json`.
pub fn resume_file_path(target_dir: &Path, filename: &str) -> PathBuf {
    target_dir.join(format!("{filename}.zdl.json"))
}

/// Writes `state` atomically via `<path>.tmp`, `sync_all()`, and `fs::rename`.
pub fn save_resume_state_sync(path: &Path, state: &ResumeState) -> Result<(), EngineError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| EngineError::io("creating download directory", &e))?;
    }
    let tmp_path = PathBuf::from(format!("{}.tmp", path.display()));
    let mut normalized = state.clone();
    normalized.version = RESUME_STATE_VERSION;
    let payload = serde_json::to_vec_pretty(&normalized)
        .map_err(|e| EngineError::protocol(format!("serializing resume state failed: {e}")))?;

    let mut file = File::create(&tmp_path).map_err(|e| EngineError::io("creating temp resume state", &e))?;
    file.write_all(&payload)
        .map_err(|e| EngineError::io("writing temp resume state", &e))?;
    file.sync_all()
        .map_err(|e| EngineError::io("syncing temp resume state", &e))?;
    drop(file);

    fs::rename(&tmp_path, path).map_err(|e| EngineError::io("renaming resume state into place", &e))
}

/// Loads and migrates a `<name>.zdl.json` file from disk.
pub fn load_resume_state_sync(path: &Path) -> Result<ResumeState, EngineError> {
    let bytes = fs::read(path).map_err(|e| EngineError::io("reading resume state", &e))?;
    let raw: Value =
        serde_json::from_slice(&bytes).map_err(|e| EngineError::protocol(format!("corrupt resume JSON: {e}")))?;
    migrate_resume_value(raw)
}

/// Migrates older/unversioned resume JSON values to [`RESUME_STATE_VERSION`].
pub fn migrate_resume_value(mut raw: Value) -> Result<ResumeState, EngineError> {
    let version = raw.get("version").and_then(Value::as_u64).unwrap_or(0) as u32;
    if version > RESUME_STATE_VERSION {
        return Err(EngineError::protocol(format!(
            "unsupported future resume state version {version}"
        )));
    }
    if version == 0
        && let Some(obj) = raw.as_object_mut()
    {
        if !obj.contains_key("final_url")
            && let Some(url) = obj.get("url").cloned()
        {
            obj.insert("final_url".to_string(), url);
        }
        let received = obj.get("bytes_received").and_then(Value::as_u64).unwrap_or(0);
        let total = obj.get("total_bytes").and_then(Value::as_u64);
        if !obj.contains_key("segments") {
            obj.insert(
                "segments".to_string(),
                serde_json::to_value(vec![SegmentSnapshot {
                    index: 0,
                    start: 0,
                    end: total.and_then(|t| t.checked_sub(1)),
                    received,
                    active: false,
                    worker_id: None,
                }])
                .unwrap_or(Value::Array(Vec::new())),
            );
        }
        obj.insert("version".to_string(), Value::from(RESUME_STATE_VERSION));
    }
    serde_json::from_value(raw).map_err(|e| EngineError::protocol(format!("invalid resume state schema: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn atomic_save_and_load_round_trip() {
        let dir = std::env::temp_dir().join(format!("zdl-resume-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let state = ResumeState {
            version: RESUME_STATE_VERSION,
            url: "https://example.org/file.iso".to_string(),
            final_url: "https://cdn.example.org/file.iso".to_string(),
            filename: "file.iso".to_string(),
            total_bytes: Some(1_048_576),
            bytes_received: 524_288,
            accepts_ranges: true,
            is_endless: false,
            etag: Some("\"etag-1\"".to_string()),
            last_modified: Some("Wed, 01 Dec 2026 00:00:00 GMT".to_string()),
            mime_type: Some("application/octet-stream".to_string()),
            server_ip: Some("93.184.216.34".to_string()),
            segments: vec![SegmentSnapshot {
                index: 0,
                start: 0,
                end: Some(1_048_575),
                received: 524_288,
                active: false,
                worker_id: None,
            }],
            present_ranges: vec![(0, 524_288)],
            cookies: Vec::new(),
            updated_at_unix: 1_800_000_000,
        };

        let path = resume_file_path(&dir, "file.iso");
        save_resume_state_sync(&path, &state).unwrap();
        assert!(!PathBuf::from(format!("{}.tmp", path.display())).exists());
        let loaded = load_resume_state_sync(&path).unwrap();
        assert_eq!(loaded, state);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn migrates_v0_unversioned_resume_json() {
        let v0 = json!({
            "url": "https://example.org/data.bin",
            "filename": "data.bin",
            "total_bytes": 4096,
            "bytes_received": 1024,
            "accepts_ranges": true,
            "etag": "\"abc\""
        });
        let migrated = migrate_resume_value(v0).unwrap();
        assert_eq!(migrated.version, RESUME_STATE_VERSION);
        assert_eq!(migrated.final_url, "https://example.org/data.bin");
        assert_eq!(migrated.segments.len(), 1);
        assert_eq!(migrated.segments[0].received, 1024);
        assert_eq!(migrated.segments[0].end, Some(4095));
    }
}
