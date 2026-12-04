// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Debrid accounts between the core and DownloadServer: an account's state, and a torrent the service fetches.
//! Secrets travel only with the request that needs them; rows keep none.

use serde::{Deserialize, Serialize};

/// An account as its service describes it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DebridAccountInfo {
    pub name: String,
    /// `None` when the service does not say.
    pub premium: Option<bool>,
    /// Unix seconds.
    pub premium_until: Option<i64>,
    pub traffic_left: Option<u64>,
}

/// A torrent sent to a debrid account instead of to peers; its files then come over HTTP.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DebridTorrentJob {
    /// `real-debrid`, `alldebrid`, `premiumize`, `torbox`.
    pub service: String,
    /// Filled in only when the job is sent to DownloadServer; never kept with the row.
    pub secret: String,
    pub magnet: String,
    /// The Torrents folder; multi-file torrents get their own subfolder, named after the torrent.
    pub folder: String,
    pub name: String,
    /// The torrent's id at the service once sent, so a restart does not send it again.
    pub remote_id: Option<String>,
}

/// A magnet link from a torrent's hash, name and trackers.
pub fn magnet_of(info_hash: &str, name: &str, trackers: &[String]) -> String {
    // Form encoding: letters, digits and `-._~` as they are, a space as `+`, the rest as `%XX`.
    let enc = |s: &str| {
        s.bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
                b' ' => "+".to_string(),
                _ => format!("%{b:02X}"),
            })
            .collect::<String>()
    };
    let mut m = format!("magnet:?xt=urn:btih:{}", info_hash.to_ascii_lowercase());
    if !name.is_empty() {
        m.push_str(&format!("&dn={}", enc(name)));
    }
    for t in trackers.iter().take(20) {
        m.push_str(&format!("&tr={}", enc(t)));
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_torrent_becomes_its_magnet() {
        let m = magnet_of("ABCDEF0123", "My Album", &["udp://t.example:80/announce".into()]);
        assert_eq!(
            m,
            "magnet:?xt=urn:btih:abcdef0123&dn=My+Album&tr=udp%3A%2F%2Ft.example%3A80%2Fannounce"
        );
    }
}
