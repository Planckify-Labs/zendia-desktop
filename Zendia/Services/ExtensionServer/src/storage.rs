/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! On-disk persistence for extension storage blobs (`local`, `sync`, `permissions`, `menus`, `ui`, `dnr`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const LOCAL_WRITE_DEBOUNCE: Duration = Duration::from_millis(250);

/// Keeps one JSON file per `(extension_id, key)` inside `<root>/<sanitized_id>/<sanitized_key>.json`.
///
/// Large `local` storage blobs (such as uBlock Origin's compiled filter-list caches) are write-behind debounced for
/// 250 ms so bursty startup updates coalesce into a single atomic disk write instead of rewriting 10-20 MB repeatedly.
#[derive(Debug)]
pub struct ExtensionStorage {
    root: PathBuf,
    pending_writes: RefCell<HashMap<(String, String), (String, Instant)>>,
}

impl ExtensionStorage {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            pending_writes: RefCell::new(HashMap::new()),
        }
    }

    fn path_for(&self, extension_id: &str, key: &str) -> PathBuf {
        self.root
            .join(sanitize_component(extension_id))
            .join(format!("{}.json", sanitize_component(key)))
    }

    pub fn file_size(&self, extension_id: &str, key: &str) -> u64 {
        if let Some((staged, _)) = self
            .pending_writes
            .borrow()
            .get(&(extension_id.to_string(), key.to_string()))
        {
            return staged.len() as u64;
        }
        fs::metadata(self.path_for(extension_id, key))
            .map(|m| m.len())
            .unwrap_or(0)
    }

    pub fn read(&self, extension_id: &str, key: &str) -> Option<String> {
        if let Some((staged, _)) = self
            .pending_writes
            .borrow()
            .get(&(extension_id.to_string(), key.to_string()))
        {
            return Some(staged.clone());
        }
        let path = self.path_for(extension_id, key);
        // Hand the raw text straight to cgx-webext without building a throwaway serde_json::Value DOM tree here.
        let text = fs::read_to_string(&path).ok()?;
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return None;
        }
        Some(text)
    }

    pub fn write(&self, extension_id: &str, key: &str, json: &str) {
        if key == "local" {
            self.pending_writes.borrow_mut().insert(
                (extension_id.to_string(), key.to_string()),
                (json.to_string(), Instant::now()),
            );
            return;
        }
        self.write_now(extension_id, key, json);
    }

    fn write_now(&self, extension_id: &str, key: &str, json: &str) {
        let path = self.path_for(extension_id, key);
        if let Some(parent) = path.parent()
            && let Err(error) = fs::create_dir_all(parent)
        {
            eprintln!("zendia-extension-server: cannot create {}: {error}", parent.display());
            return;
        }
        let tmp = path.with_extension("json.part");
        if let Err(error) = fs::write(&tmp, json.as_bytes()).and_then(|()| fs::rename(&tmp, &path)) {
            eprintln!("zendia-extension-server: cannot persist {}: {error}", path.display());
            let _ = fs::remove_file(&tmp);
        }
    }

    /// Time until the earliest debounced `local` write should be flushed, if any are pending.
    pub fn next_flush_delay(&self) -> Option<Duration> {
        let now = Instant::now();
        self.pending_writes
            .borrow()
            .values()
            .map(|(_, at)| LOCAL_WRITE_DEBOUNCE.saturating_sub(now.saturating_duration_since(*at)))
            .min()
    }

    /// Flushes all debounced writes whose quiet window has elapsed.
    pub fn flush_due(&self) {
        let now = Instant::now();
        let due_keys: Vec<(String, String)> = self
            .pending_writes
            .borrow()
            .iter()
            .filter(|(_, (_, at))| now.saturating_duration_since(*at) >= LOCAL_WRITE_DEBOUNCE)
            .map(|(k, _)| k.clone())
            .collect();
        for key in due_keys {
            if let Some((json, _)) = self.pending_writes.borrow_mut().remove(&key) {
                self.write_now(&key.0, &key.1, &json);
            }
        }
    }

    /// Flushes all pending debounced writes immediately (called on shutdown).
    pub fn flush_all(&self) {
        let entries: Vec<((String, String), (String, Instant))> = self.pending_writes.borrow_mut().drain().collect();
        for ((ext_id, key), (json, _)) in entries {
            self.write_now(&ext_id, &key, &json);
        }
    }

    pub fn remove_all(&self, extension_id: &str) {
        self.pending_writes
            .borrow_mut()
            .retain(|(ext, _), _| ext != extension_id);
        let dir = self.root.join(sanitize_component(extension_id));
        if dir.is_dir()
            && let Err(error) = fs::remove_dir_all(&dir)
        {
            eprintln!("zendia-extension-server: cannot remove {}: {error}", dir.display());
        }
    }
}

/// Restricts extension-provided IDs and keys to a safe filename alphabet so they can never escape `root`.
pub fn sanitize_component(component: &str) -> String {
    let sanitized: String = component
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if sanitized.is_empty() || sanitized == "." || sanitized == ".." {
        "_".to_string()
    } else {
        sanitized
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_blocks_path_traversal() {
        assert_eq!(sanitize_component(".."), "_");
        assert_eq!(sanitize_component("."), "_");
        assert_eq!(sanitize_component(""), "_");
        assert_eq!(sanitize_component("../etc/passwd"), ".._etc_passwd");
        assert_eq!(sanitize_component("ublock@raymondhill.net"), "ublock_raymondhill.net");
    }

    #[test]
    fn storage_round_trips_and_removes() {
        let dir = std::env::temp_dir().join(format!("zendia-ext-storage-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = ExtensionStorage::new(dir.clone());
        assert_eq!(store.read("ext1", "local"), None);
        store.write("ext1", "local", r#"{"count":42}"#);
        assert_eq!(store.read("ext1", "local").as_deref(), Some(r#"{"count":42}"#));
        store.remove_all("ext1");
        assert_eq!(store.read("ext1", "local"), None);
        let _ = fs::remove_dir_all(&dir);
    }
}
