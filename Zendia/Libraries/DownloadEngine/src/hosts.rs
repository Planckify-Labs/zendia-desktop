// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Learned per-host concurrent connection caps, persisted atomically to `<state_dir>/host-limits.json` with decay.

use crate::http1::now_unix_secs;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Default TTL (`24 hours`) before a learned per-host cap decays so transient server overload does not permanently cap
/// future sessions.
pub const DEFAULT_HOST_LIMIT_TTL_SECS: u64 = 24 * 60 * 60;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LearnedHostEntry {
    pub limit: u32,
    pub learned_at_unix: u64,
    pub expires_at_unix: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct HostLimitsFile {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    hosts: HashMap<String, LearnedHostEntry>,
}

fn default_version() -> u32 {
    1
}

/// Thread-safe table of learned per-host connection caps shared across all downloads in `DownloadServer`.
pub struct HostLimits {
    persist_path: Option<PathBuf>,
    ttl_secs: u64,
    entries: Mutex<HashMap<String, LearnedHostEntry>>,
}

impl Default for HostLimits {
    fn default() -> Self {
        Self::new(None)
    }
}

impl HostLimits {
    /// Creates an in-memory or disk-backed `HostLimits` table, loading existing non-expired entries if `persist_path` exists.
    pub fn new(persist_path: Option<PathBuf>) -> Self {
        Self::with_ttl(persist_path, DEFAULT_HOST_LIMIT_TTL_SECS)
    }

    pub fn with_ttl(persist_path: Option<PathBuf>, ttl_secs: u64) -> Self {
        let now = now_unix_secs();
        let mut map = HashMap::new();
        if let Some(path) = &persist_path
            && let Ok(bytes) = fs::read(path)
            && let Ok(parsed) = serde_json::from_slice::<HostLimitsFile>(&bytes)
        {
            for (host, entry) in parsed.hosts {
                if entry.expires_at_unix > now && entry.limit >= 1 {
                    map.insert(normalize_host(&host), entry);
                }
            }
        }
        Self {
            persist_path,
            ttl_secs: ttl_secs.max(1),
            entries: Mutex::new(map),
        }
    }

    /// Returns the learned connection limit for `host`, if one is currently active (not expired).
    pub fn learned_limit(&self, host: &str) -> Option<u32> {
        self.learned_limit_at(host, now_unix_secs())
    }

    pub fn learned_limit_at(&self, host: &str, now_unix: u64) -> Option<u32> {
        let key = normalize_host(host);
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = guard.get(&key) {
            if entry.expires_at_unix > now_unix {
                return Some(entry.limit.max(1));
            }
            guard.remove(&key);
        }
        None
    }

    /// Clamps `requested` by any active learned limit for `host` (always `>= 1`).
    pub fn effective_limit(&self, host: &str, requested: u32) -> u32 {
        let req = requested.max(1);
        match self.learned_limit(host) {
            Some(cap) => req.min(cap).max(1),
            None => req,
        }
    }

    /// Records that `host` rejected an extra connection (HTTP `429`/`503`, TCP reset, or connection refused) while
    /// `working_connections` (`>= 1`) were already active. Returns `Some(new_cap)` if the learned cap decreased or was newly set.
    pub fn observe_extra_connection_refused(&self, host: &str, working_connections: u32) -> Option<u32> {
        self.observe_extra_connection_refused_at(host, working_connections, now_unix_secs())
    }

    pub fn observe_extra_connection_refused_at(
        &self,
        host: &str,
        working_connections: u32,
        now_unix: u64,
    ) -> Option<u32> {
        if working_connections == 0 {
            return None;
        }
        let key = normalize_host(host);
        if key.is_empty() {
            return None;
        }
        let cap = working_connections.max(1);
        let snapshot_to_save = {
            let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            guard.retain(|_, v| v.expires_at_unix > now_unix);
            let should_update = match guard.get(&key) {
                Some(existing) => cap < existing.limit,
                None => true,
            };
            if !should_update {
                return None;
            }
            guard.insert(
                key,
                LearnedHostEntry {
                    limit: cap,
                    learned_at_unix: now_unix,
                    expires_at_unix: now_unix.saturating_add(self.ttl_secs),
                },
            );
            self.persist_path.as_ref().map(|p| (p.clone(), guard.clone()))
        };

        if let Some((path, map)) = snapshot_to_save {
            let _ = save_host_limits_atomic(&path, map);
        }
        Some(cap)
    }
}

impl HostLimits {
    /// Returns every active learned cap as `(host, entry)`, sorted by host.
    pub fn snapshot(&self) -> Vec<(String, LearnedHostEntry)> {
        let now = now_unix_secs();
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|_, v| v.expires_at_unix > now);
        let mut out: Vec<_> = guard.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Forgets the learned cap for `host`, or every cap when `host` is `None`, and saves the table.
    pub fn clear(&self, host: Option<&str>) {
        let snapshot_to_save = {
            let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            match host {
                Some(h) => {
                    guard.remove(&normalize_host(h));
                }
                None => guard.clear(),
            }
            self.persist_path.as_ref().map(|p| (p.clone(), guard.clone()))
        };
        if let Some((path, map)) = snapshot_to_save {
            let _ = save_host_limits_atomic(&path, map);
        }
    }
}

fn normalize_host(host: &str) -> String {
    host.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase()
}

fn save_host_limits_atomic(path: &Path, hosts: HashMap<String, LearnedHostEntry>) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp_path = PathBuf::from(format!("{}.tmp", path.display()));
    let record = HostLimitsFile { version: 1, hosts };
    let bytes = serde_json::to_vec_pretty(&record).map_err(std::io::Error::other)?;
    let mut f = File::create(&tmp_path)?;
    f.write_all(&bytes)?;
    f.sync_all()?;
    drop(f);
    fs::rename(&tmp_path, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn learns_persists_reloads_and_decays_host_caps() {
        let dir = std::env::temp_dir().join(format!("zdl-hosts-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file_path = dir.join("host-limits.json");

        let base = now_unix_secs();
        let table = HostLimits::with_ttl(Some(file_path.clone()), 60);
        assert_eq!(table.learned_limit_at("CDN.Example.org", base), None);
        assert_eq!(table.effective_limit("cdn.example.org", 8), 8);

        // When 0 connections are working, a 503 is general server outage, not a per-host connection cap.
        assert_eq!(
            table.observe_extra_connection_refused_at("cdn.example.org", 0, base),
            None
        );

        // When 2 connections are working and the 3rd gets 429/503, cap becomes 2 and is persisted atomically.
        assert_eq!(
            table.observe_extra_connection_refused_at("CDN.Example.org", 2, base),
            Some(2)
        );
        assert_eq!(table.learned_limit_at("cdn.example.org", base + 10), Some(2));
        assert!(file_path.is_file());
        assert!(!PathBuf::from(format!("{}.tmp", file_path.display())).exists());

        // Reloading from disk preserves the cap before expiry and decays after TTL.
        let reloaded = HostLimits::with_ttl(Some(file_path), 60);
        assert_eq!(reloaded.learned_limit_at("cdn.example.org", base + 59), Some(2));
        assert_eq!(reloaded.learned_limit_at("cdn.example.org", base + 61), None);

        let _ = fs::remove_dir_all(&dir);
    }
}
