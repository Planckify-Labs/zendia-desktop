// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The messages between the browser core and `zendia-torrent-server`.
//!
//! The core owns every torrent's settings and its row in the download list; the server runs one BitTorrent session
//! and reports what it sees. Torrent ids are the core's download ids.

use serde::{Deserialize, Serialize};

/// Protocol version spoken by `zendia-torrent-server`.
pub const TORRENT_PROTOCOL_VERSION: u32 = 2;

/// Where a torrent comes from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TorrentSource {
    /// A `magnet:` link; the server fetches the metadata from peers.
    Magnet { uri: String },
    /// The bytes of a `.torrent` file.
    File {
        #[serde(with = "bytes_as_hex")]
        bytes: Vec<u8>,
    },
    /// An `http(s)` URL of a `.torrent` file, fetched by the server.
    Url { url: String },
}

/// Which trackers a torrent may contact.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackerPolicy {
    /// Every tracker the torrent lists, plus the extra ones.
    #[default]
    All,
    /// Only trackers reached over HTTPS (plain HTTP and UDP trackers are left out).
    HttpsOnly,
    /// Only the trackers in the settings' list, none of the torrent's own.
    OnlyListed,
}

/// What happens when a torrent reaches its seeding ratio or time limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeedLimitAction {
    /// Stop seeding and keep the torrent in the list.
    #[default]
    Stop,
    /// Remove the torrent from the list (its files stay).
    Remove,
}

/// Session-wide settings. Changing the network part restarts the session; limits change live.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TorrentSettings {
    /// Port to listen on for peers; `None` picks one.
    #[serde(default)]
    pub listen_port: Option<u16>,
    #[serde(default = "yes")]
    pub upnp: bool,
    #[serde(default = "yes")]
    pub dht: bool,
    /// Local service discovery (peers on the same network).
    #[serde(default = "yes")]
    pub lsd: bool,
    #[serde(default = "yes")]
    pub utp: bool,
    /// Network adapter to bind every socket to (the same setting as HTTP downloads).
    #[serde(default)]
    pub bind_interface: Option<String>,
    #[serde(default)]
    pub download_bps: Option<u32>,
    #[serde(default)]
    pub upload_bps: Option<u32>,
    #[serde(default)]
    pub tracker_policy: TrackerPolicy,
    /// Trackers added to every torrent (and the only ones used with [`TrackerPolicy::OnlyListed`]).
    #[serde(default)]
    pub extra_trackers: Vec<String>,
    /// Text of a P2P/PeerGuardian blocklist (`name:first-last` lines or bare ranges).
    #[serde(default)]
    pub blocklist: Option<String>,
    /// URL of a P2P/PeerGuardian blocklist, plain or gzip; fetched by the server when the session starts.
    #[serde(default)]
    pub blocklist_url: Option<String>,
    /// URL of a public tracker list (one tracker per line), fetched and cached by the server and added to torrents
    /// that are not private.
    #[serde(default)]
    pub public_trackers_url: Option<String>,
    /// Raised to fetch the lists again (the session restarts).
    #[serde(default)]
    pub refresh_generation: u64,
    /// Stop or remove a finished torrent once uploaded / downloaded reaches this.
    #[serde(default)]
    pub ratio_limit: Option<f32>,
    /// Stop or remove a finished torrent after seeding this long.
    #[serde(default)]
    pub seed_time_limit_secs: Option<u64>,
    #[serde(default)]
    pub limit_action: SeedLimitAction,
    /// Peers per torrent.
    #[serde(default)]
    pub peer_limit: Option<u32>,
    /// Trackers announce every this many seconds at most (lab tests use a short one).
    #[serde(default)]
    pub force_tracker_interval_secs: Option<u64>,
}

fn yes() -> bool {
    true
}

impl Default for TorrentSettings {
    fn default() -> Self {
        Self {
            listen_port: None,
            upnp: true,
            dht: true,
            lsd: true,
            utp: true,
            bind_interface: None,
            download_bps: None,
            upload_bps: None,
            tracker_policy: TrackerPolicy::All,
            extra_trackers: Vec::new(),
            blocklist: None,
            blocklist_url: None,
            public_trackers_url: None,
            refresh_generation: 0,
            ratio_limit: None,
            seed_time_limit_secs: None,
            limit_action: SeedLimitAction::Stop,
            peer_limit: None,
            force_tracker_interval_secs: None,
        }
    }
}

/// How one torrent is added.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TorrentAddOptions {
    /// Folder the torrent's files go into.
    pub folder: String,
    /// Files to download (indexes into [`TorrentMeta::files`]); `None` takes all.
    #[serde(default)]
    pub only_files: Option<Vec<usize>>,
    #[serde(default)]
    pub paused: bool,
    /// Fetch pieces in file order, so media can be played while it arrives.
    #[serde(default)]
    pub sequential: bool,
    /// New names for files, by index. A name may not leave the torrent's folder.
    #[serde(default)]
    pub renames: Vec<(usize, String)>,
    #[serde(default)]
    pub download_bps: Option<u32>,
    #[serde(default)]
    pub upload_bps: Option<u32>,
    /// Overrides the session's ratio limit for this torrent.
    #[serde(default)]
    pub ratio_limit: Option<f32>,
    /// Bytes already uploaded and seconds already seeded in earlier sessions, so limits count across restarts.
    #[serde(default)]
    pub uploaded_before: u64,
    #[serde(default)]
    pub seeded_secs_before: u64,
    /// Files this torrent created in earlier sessions (absolute paths), so removing it with its files deletes them
    /// and nothing that was there before.
    #[serde(default)]
    pub created_files: Vec<String>,
}

/// One file of a torrent.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TorrentFileInfo {
    /// Path inside the torrent, with `/` between folders, made safe for this system.
    pub path: String,
    pub length: u64,
}

/// What a torrent's metadata says.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TorrentMeta {
    pub info_hash: String,
    pub name: String,
    pub files: Vec<TorrentFileInfo>,
    pub piece_length: u64,
    pub piece_count: u32,
    pub total_bytes: u64,
    #[serde(default)]
    pub trackers: Vec<String>,
    #[serde(default)]
    pub comment: Option<String>,
    #[serde(default)]
    pub private: bool,
}

/// The state of a torrent as the session sees it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TorrentPhase {
    /// Waiting for the metadata of a magnet link.
    #[default]
    FetchingMetadata,
    /// Checking the files already on disk.
    Checking,
    Downloading,
    Seeding,
    Paused,
    /// Stopped by a ratio or seeding time limit.
    Finished,
    Error,
}

/// Progress of one torrent, sent about once a second while it changes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TorrentStatus {
    pub phase: TorrentPhase,
    pub have_bytes: u64,
    /// Bytes of the selected files.
    pub wanted_bytes: u64,
    pub total_bytes: u64,
    pub uploaded_bytes: u64,
    pub download_bps: u64,
    pub upload_bps: u64,
    pub peers_connected: u32,
    pub peers_known: u32,
    /// Uploaded / downloaded so far (0 before anything arrived).
    pub ratio: f32,
    #[serde(default)]
    pub eta_secs: Option<u64>,
    /// Bytes present of each file, in file order.
    #[serde(default)]
    pub file_progress: Vec<u64>,
    #[serde(default)]
    pub seeding_secs: u64,
    #[serde(default)]
    pub error: Option<String>,
}

/// One connected or known peer.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TorrentPeer {
    pub address: String,
    /// Client name from the handshake, when the peer sent one.
    #[serde(default)]
    pub client: Option<String>,
    /// Short flags: `u` uTP, `t` TCP, `i` incoming, `o` outgoing.
    pub flags: String,
    pub state: String,
    pub downloaded_bytes: u64,
    pub uploaded_bytes: u64,
    pub download_bps: u64,
    pub upload_bps: u64,
}

/// One tracker and what the session knows of it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TorrentTracker {
    pub url: String,
    /// `Used`, `Skipped (policy)`, or the last error.
    pub status: String,
}

/// The parts of the details view that are too large to send every second: sent while the details are open.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TorrentDetails {
    pub peers: Vec<TorrentPeer>,
    pub trackers: Vec<TorrentTracker>,
    /// One bit per piece, most significant bit first, as lowercase hex.
    pub pieces_hex: String,
    pub piece_count: u32,
}

/// Commands from the core.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TorrentCoreToServer {
    /// Applies session settings; the first one starts the session.
    Configure {
        settings: TorrentSettings,
    },
    /// Reads a source's metadata without adding it (the add dialog). Answered by `Metadata` or `InspectFailed`.
    Inspect {
        request_id: u64,
        source: TorrentSource,
    },
    /// Cancels an `Inspect` that is still fetching metadata.
    CancelInspect {
        request_id: u64,
    },
    Add {
        id: u64,
        source: TorrentSource,
        options: TorrentAddOptions,
    },
    Pause {
        id: u64,
    },
    Resume {
        id: u64,
    },
    /// Checks every piece on disk again.
    Recheck {
        id: u64,
    },
    /// Asks the trackers for peers now.
    Announce {
        id: u64,
    },
    /// Removes the torrent; with `delete_files`, deletes only files this torrent created.
    Remove {
        id: u64,
        delete_files: bool,
    },
    SetFiles {
        id: u64,
        only_files: Vec<usize>,
    },
    /// Speed limits apply by adding the torrent again (its files are checked, not fetched again); the ratio limit at
    /// once.
    SetLimits {
        id: u64,
        download_bps: Option<u32>,
        upload_bps: Option<u32>,
        #[serde(default)]
        ratio_limit: Option<f32>,
    },
    /// Sends `Details` for this torrent about once a second, or stops with `None`.
    WatchDetails {
        id: Option<u64>,
    },
    /// Fetches and parses an RSS or Atom feed. Answered by `FeedFetched` or `FeedFailed`.
    FetchFeed {
        feed_id: u64,
        url: String,
    },
    Shutdown,
}

/// One item of a feed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedItem {
    /// `guid`, or the link when there is none.
    pub id: String,
    pub title: String,
    /// The torrent: a magnet link or a `.torrent` URL (enclosure first, then link).
    pub torrent: Option<String>,
    /// The item's page.
    #[serde(default)]
    pub link: Option<String>,
    #[serde(default)]
    pub published_unix: Option<u64>,
    #[serde(default)]
    pub size: Option<u64>,
}

/// Events from the server.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TorrentServerToCore {
    Ready {
        version: u32,
        listen_port: Option<u16>,
    },
    Metadata {
        request_id: u64,
        meta: TorrentMeta,
    },
    InspectFailed {
        request_id: u64,
        message: String,
    },
    /// The torrent is in the session and its metadata is known.
    Added {
        id: u64,
        meta: TorrentMeta,
        folder: String,
        /// Absolute paths of the files this torrent created; the core keeps them with the row.
        #[serde(default)]
        created_files: Vec<String>,
    },
    Status {
        id: u64,
        status: TorrentStatus,
    },
    Details {
        id: u64,
        details: TorrentDetails,
    },
    /// Every selected file is complete.
    Completed {
        id: u64,
    },
    /// A ratio or seeding time limit was reached and the action was taken.
    LimitReached {
        id: u64,
        action: SeedLimitAction,
        reason: String,
    },
    Failed {
        id: u64,
        message: String,
    },
    Removed {
        id: u64,
    },
    Log {
        id: u64,
        message: String,
    },
    /// The session's listening port and the number of blocklist ranges in force.
    SessionInfo {
        listen_port: Option<u16>,
        blocklist_ranges: u32,
        dht_nodes: u32,
    },
    FeedFetched {
        feed_id: u64,
        title: String,
        items: Vec<FeedItem>,
    },
    FeedFailed {
        feed_id: u64,
        message: String,
    },
}

/// Info hash of a magnet link (`xt=urn:btih:<40 hex or 32 base32>`), as 40 lowercase hex digits.
pub fn magnet_info_hash(uri: &str) -> Option<String> {
    let query = uri.strip_prefix("magnet:?")?;
    for part in query.split('&') {
        let (key, value) = part.split_once('=')?;
        if key != "xt" {
            continue;
        }
        let hash = value.strip_prefix("urn:btih:")?;
        if hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(hash.to_ascii_lowercase());
        }
        if hash.len() == 32 {
            return base32_to_hex(hash);
        }
    }
    None
}

/// Display name of a magnet link (`dn=`), percent-decoded.
pub fn magnet_display_name(uri: &str) -> Option<String> {
    let query = uri.strip_prefix("magnet:?")?;
    query.split('&').find_map(|part| {
        let (key, value) = part.split_once('=')?;
        (key == "dn").then(|| percent_decode(value))
    })
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
                if let Some(byte) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    out.push(byte);
                    i += 3;
                    continue;
                }
                out.push(b'%');
            }
            other => out.push(other),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn base32_to_hex(text: &str) -> Option<String> {
    let mut bits: u64 = 0;
    let mut bit_count = 0;
    let mut out = String::with_capacity(40);
    for c in text.bytes() {
        let value = match c.to_ascii_uppercase() {
            b'A'..=b'Z' => c.to_ascii_uppercase() - b'A',
            b'2'..=b'7' => c - b'2' + 26,
            _ => return None,
        };
        bits = (bits << 5) | u64::from(value);
        bit_count += 5;
        while bit_count >= 4 {
            bit_count -= 4;
            out.push(char::from_digit(((bits >> bit_count) & 0xf) as u32, 16)?);
        }
    }
    (out.len() == 40).then_some(out)
}

/// Bytes as a lowercase hex string on the wire, which JSON carries far more compactly than an array of numbers.
mod bytes_as_hex {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        let mut text = String::with_capacity(bytes.len() * 2);
        for byte in bytes {
            text.push(char::from_digit(u32::from(byte >> 4), 16).unwrap_or('0'));
            text.push(char::from_digit(u32::from(byte & 0xf), 16).unwrap_or('0'));
        }
        serializer.serialize_str(&text)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(deserializer)?;
        if !text.len().is_multiple_of(2) {
            return Err(serde::de::Error::custom("odd hex length"));
        }
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).map_err(serde::de::Error::custom))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magnet_links_give_their_hash_and_name() {
        let hex = "magnet:?xt=urn:btih:C9E15763F722F23E98A29DECDFAE341B98D53056&dn=Some%20Show+S01E02";
        assert_eq!(
            magnet_info_hash(hex).as_deref(),
            Some("c9e15763f722f23e98a29decdfae341b98d53056")
        );
        assert_eq!(magnet_display_name(hex).as_deref(), Some("Some Show S01E02"));
        let b32 = "magnet:?xt=urn:btih:ZHQVOY7XELZD5GFCTXWN7LRUDOMNKMCW";
        assert_eq!(
            magnet_info_hash(b32).as_deref(),
            Some("c9e15763f722f23e98a29decdfae341b98d53056")
        );
        assert_eq!(magnet_info_hash("magnet:?dn=x"), None);
        assert_eq!(magnet_info_hash("https://x"), None);
    }

    #[test]
    fn torrent_bytes_travel_as_hex() {
        let source = TorrentSource::File {
            bytes: vec![0, 1, 0xab, 0xff],
        };
        let json = serde_json::to_string(&source).unwrap();
        assert!(json.contains("\"0001abff\""), "{json}");
        assert_eq!(serde_json::from_str::<TorrentSource>(&json).unwrap(), source);
    }
}
