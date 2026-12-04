// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Torrents in the download list: what a torrent row knows beyond a plain download, the add dialog's state, and the
//! pure helpers the stub backend and views share.

use crate::model::{Download, DownloadStatus};
use serde::{Deserialize, Serialize};
use zendia_download_protocol::torrent::{
    TorrentAddOptions, TorrentDetails, TorrentMeta, TorrentPhase, TorrentSource, TorrentStatus,
};

/// Where a torrent the user is adding comes from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TorrentOrigin {
    Magnet {
        uri: String,
    },
    /// An `http(s)` URL of a `.torrent` file.
    Url {
        url: String,
    },
    /// A `.torrent` file on disk (opened, dropped, or saved by Zendia).
    File {
        path: String,
    },
}

impl TorrentOrigin {
    /// Recognises a magnet link, a `.torrent` URL or a `.torrent` path. `None` for anything else.
    pub fn parse(input: &str) -> Option<Self> {
        let text = input.trim();
        let lower = text.to_ascii_lowercase();
        if lower.starts_with("magnet:?") {
            return Some(Self::Magnet { uri: text.to_string() });
        }
        if lower.starts_with("http://") || lower.starts_with("https://") {
            return Some(Self::Url { url: text.to_string() });
        }
        let path = text.strip_prefix("file://").unwrap_or(text);
        if lower.ends_with(".torrent") && (path.starts_with('/') || path.starts_with('~')) {
            return Some(Self::File { path: path.to_string() });
        }
        None
    }

    /// The message form, reading a file's bytes.
    pub fn to_source(&self) -> Result<TorrentSource, String> {
        Ok(match self {
            Self::Magnet { uri } => TorrentSource::Magnet { uri: uri.clone() },
            Self::Url { url } => TorrentSource::Url { url: url.clone() },
            Self::File { path } => {
                let bytes = std::fs::read(path).map_err(|e| format!("Could not read {path}: {e}"))?;
                if bytes.len() > 32 << 20 {
                    return Err("The .torrent file is larger than 32 MB".to_string());
                }
                TorrentSource::File { bytes }
            }
        })
    }

    /// A short label for the add dialog while the metadata loads.
    pub fn label(&self) -> String {
        match self {
            Self::Magnet { uri } => {
                zendia_download_protocol::torrent::magnet_display_name(uri).unwrap_or_else(|| "Magnet link".to_string())
            }
            Self::Url { url } => url.rsplit('/').next().unwrap_or(url).to_string(),
            Self::File { path } => std::path::Path::new(path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.clone()),
        }
    }
}

/// One file of a torrent row.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TorrentFileRow {
    pub path: String,
    pub length: u64,
    #[serde(default)]
    pub have: u64,
    /// Selected for download.
    #[serde(default = "yes")]
    pub wanted: bool,
}

fn yes() -> bool {
    true
}

/// What a torrent row knows beyond a plain download. Persisted with the row.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TorrentInfo {
    pub origin: Option<TorrentOrigin>,
    #[serde(default)]
    pub info_hash: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub files: Vec<TorrentFileRow>,
    #[serde(default)]
    pub piece_length: u64,
    #[serde(default)]
    pub piece_count: u32,
    #[serde(default)]
    pub trackers: Vec<String>,
    #[serde(default)]
    pub private: bool,
    #[serde(default)]
    pub phase: TorrentPhase,
    #[serde(default)]
    pub uploaded_bytes: u64,
    /// Uploaded / size, in thousandths (rows stay comparable for equality).
    #[serde(default)]
    pub ratio_milli: u32,
    #[serde(default)]
    pub peers_connected: u32,
    #[serde(default)]
    pub peers_known: u32,
    #[serde(default)]
    pub upload_bps: u64,
    #[serde(default)]
    pub seeding_secs: u64,
    #[serde(default)]
    pub sequential: bool,
    #[serde(default)]
    pub renames: Vec<(usize, String)>,
    #[serde(default)]
    pub download_limit_bps: Option<u32>,
    #[serde(default)]
    pub upload_limit_bps: Option<u32>,
    /// This torrent's own seeding ratio limit, in thousandths.
    #[serde(default)]
    pub ratio_limit_milli: Option<u32>,
    /// Why seeding stopped, when a limit stopped it.
    #[serde(default)]
    pub stopped_reason: Option<String>,
    /// Files this torrent created, which removing it with its files deletes.
    #[serde(default)]
    pub created_files: Vec<String>,
}

impl TorrentInfo {
    pub fn ratio(&self) -> f32 {
        self.ratio_milli as f32 / 1000.0
    }

    /// Indexes of the selected files, or `None` when all are selected.
    pub fn only_files(&self) -> Option<Vec<usize>> {
        if self.files.is_empty() || self.files.iter().all(|f| f.wanted) {
            return None;
        }
        Some(
            self.files
                .iter()
                .enumerate()
                .filter(|(_, f)| f.wanted)
                .map(|(i, _)| i)
                .collect(),
        )
    }

    /// Options to add this torrent to the session again (after a restart, or to resume it).
    pub fn add_options(&self, folder: &str, paused: bool) -> TorrentAddOptions {
        TorrentAddOptions {
            folder: folder.to_string(),
            only_files: self.only_files(),
            paused,
            sequential: self.sequential,
            renames: self.renames.clone(),
            download_bps: self.download_limit_bps,
            upload_bps: self.upload_limit_bps,
            ratio_limit: self.ratio_limit_milli.map(|r| r as f32 / 1000.0),
            uploaded_before: self.uploaded_bytes,
            seeded_secs_before: self.seeding_secs,
            created_files: self.created_files.clone(),
        }
    }

    /// Takes the metadata the server read.
    pub fn apply_meta(&mut self, meta: &TorrentMeta) {
        let previous: Vec<bool> = self.files.iter().map(|f| f.wanted).collect();
        self.info_hash = meta.info_hash.clone();
        if !meta.name.is_empty() {
            self.name = meta.name.clone();
        }
        self.files = meta
            .files
            .iter()
            .enumerate()
            .map(|(i, f)| TorrentFileRow {
                path: f.path.clone(),
                length: f.length,
                have: self.files.get(i).map(|r| r.have).unwrap_or(0),
                wanted: previous.get(i).copied().unwrap_or(true),
            })
            .collect();
        self.piece_length = meta.piece_length;
        self.piece_count = meta.piece_count;
        self.trackers = meta.trackers.clone();
        self.private = meta.private;
    }
}

/// The torrent add dialog.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TorrentAddState {
    pub request_id: u64,
    pub origin: TorrentOrigin,
    pub label: String,
    pub phase: TorrentAddPhase,
    /// The folder the files go into (a torrent of several files gets a folder of its name inside).
    pub folder: String,
    pub opened_at_unix: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum TorrentAddPhase {
    /// Reading the metadata (from peers, for a magnet).
    Loading,
    Ready {
        meta: TorrentMeta,
    },
    Failed {
        message: String,
    },
}

/// The torrent whose details are open, with the server's latest peers, trackers and pieces.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TorrentDetailsView {
    pub download_id: u64,
    pub details: TorrentDetails,
}

/// The torrent session as Settings shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TorrentSessionView {
    pub running: bool,
    pub listen_port: Option<u16>,
    pub blocklist_ranges: u32,
    #[serde(default)]
    pub last_error: Option<String>,
}

/// Applies a status report to a torrent row.
pub fn apply_status(download: &mut Download, status: &TorrentStatus) {
    download.bytes_received = status.have_bytes;
    download.total_bytes = (status.wanted_bytes > 0).then_some(status.wanted_bytes);
    download.speed_bytes_per_sec = (status.download_bps > 0).then_some(status.download_bps);
    download.eta_secs = status.eta_secs;
    download.connections_active = status.peers_connected;
    download.status = match status.phase {
        TorrentPhase::FetchingMetadata | TorrentPhase::Checking => DownloadStatus::Probing,
        TorrentPhase::Downloading => DownloadStatus::InProgress,
        TorrentPhase::Seeding | TorrentPhase::Finished => DownloadStatus::Completed,
        TorrentPhase::Paused if status.wanted_bytes > 0 && status.have_bytes >= status.wanted_bytes => {
            DownloadStatus::Completed
        }
        TorrentPhase::Paused => DownloadStatus::Paused,
        TorrentPhase::Error => DownloadStatus::Failed {
            reason: status
                .error
                .clone()
                .unwrap_or_else(|| "The torrent stopped with an error".to_string()),
        },
    };
    download.file_exists = status.have_bytes > 0;
    if let Some(info) = download.torrent.as_mut() {
        info.phase = status.phase;
        info.uploaded_bytes = status.uploaded_bytes;
        info.ratio_milli = (status.ratio.max(0.0) * 1000.0).round() as u32;
        info.peers_connected = status.peers_connected;
        info.peers_known = status.peers_known;
        info.upload_bps = status.upload_bps;
        info.seeding_secs = status.seeding_secs;
        for (row, have) in info.files.iter_mut().zip(&status.file_progress) {
            row.have = *have;
        }
    }
}

/// What a torrent row says under its name.
pub fn row_status_text(download: &Download) -> Option<String> {
    let info = download.torrent.as_ref()?;
    let peers = |n: u32| {
        if n == 1 {
            "1 peer".to_string()
        } else {
            format!("{n} peers")
        }
    };
    Some(match info.phase {
        TorrentPhase::FetchingMetadata => "Getting the file list from peers".to_string(),
        TorrentPhase::Checking => "Checking pieces".to_string(),
        TorrentPhase::Downloading => peers(info.peers_connected),
        TorrentPhase::Seeding => format!("Seeding · ratio {:.2} · {}", info.ratio(), peers(info.peers_connected)),
        TorrentPhase::Finished => format!(
            "{} · ratio {:.2}",
            info.stopped_reason.as_deref().unwrap_or("Finished seeding"),
            info.ratio()
        ),
        TorrentPhase::Paused => format!("Paused · ratio {:.2}", info.ratio()),
        TorrentPhase::Error => "Error".to_string(),
    })
}

/// One line of the add dialog's file tree: a folder or a file, indented by depth.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileTreeRow {
    pub depth: usize,
    pub name: String,
    /// Total bytes of the file, or of every file under the folder.
    pub size: u64,
    /// The file's index; `None` for a folder.
    pub file_index: Option<usize>,
    /// Indexes of every file at or under this row.
    pub covers: Vec<usize>,
}

/// The files as a tree, folders first then files, each level sorted by name.
pub fn file_tree(paths: &[(String, u64)]) -> Vec<FileTreeRow> {
    #[derive(Default)]
    struct Node {
        dirs: std::collections::BTreeMap<String, Node>,
        files: Vec<(String, usize, u64)>,
    }
    let mut root = Node::default();
    for (index, (path, size)) in paths.iter().enumerate() {
        let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
        let Some((leaf, dirs)) = parts.split_last() else {
            continue;
        };
        let mut node = &mut root;
        for dir in dirs {
            node = node.dirs.entry((*dir).to_string()).or_default();
        }
        node.files.push(((*leaf).to_string(), index, *size));
    }
    fn walk(node: &Node, depth: usize, out: &mut Vec<FileTreeRow>) -> (u64, Vec<usize>) {
        let mut total = 0;
        let mut covers = Vec::new();
        for (name, child) in &node.dirs {
            let at = out.len();
            out.push(FileTreeRow {
                depth,
                name: name.clone(),
                size: 0,
                file_index: None,
                covers: Vec::new(),
            });
            let (size, under) = walk(child, depth + 1, out);
            out[at].size = size;
            out[at].covers = under.clone();
            total += size;
            covers.extend(under);
        }
        let mut files = node.files.clone();
        files.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, index, size) in files {
            out.push(FileTreeRow {
                depth,
                name,
                size,
                file_index: Some(index),
                covers: vec![index],
            });
            total += size;
            covers.push(index);
        }
        (total, covers)
    }
    let mut out = Vec::new();
    walk(&root, 0, &mut out);
    out
}

/// Pieces map from the server's hex bitfield: whether each piece is present.
pub fn pieces_from_hex(hex: &str, count: u32) -> Vec<bool> {
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count as usize {
        let nibble = hex
            .as_bytes()
            .get(i / 4)
            .and_then(|c| (*c as char).to_digit(16))
            .unwrap_or(0);
        out.push(nibble & (8 >> (i % 4)) != 0);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use zendia_download_protocol::torrent::TorrentFileInfo;

    #[test]
    fn origins_are_recognised() {
        assert!(matches!(
            TorrentOrigin::parse(" magnet:?xt=urn:btih:abc "),
            Some(TorrentOrigin::Magnet { .. })
        ));
        assert!(matches!(
            TorrentOrigin::parse("https://x.org/a.torrent"),
            Some(TorrentOrigin::Url { .. })
        ));
        assert_eq!(
            TorrentOrigin::parse("file:///home/me/a.torrent"),
            Some(TorrentOrigin::File {
                path: "/home/me/a.torrent".to_string()
            })
        );
        assert_eq!(TorrentOrigin::parse("hello.torrent"), None);
        assert_eq!(
            TorrentOrigin::Magnet {
                uri: "magnet:?xt=urn:btih:abc&dn=My+Show".to_string()
            }
            .label(),
            "My Show"
        );
    }

    #[test]
    fn the_file_tree_puts_folders_first_and_sums_sizes() {
        let rows = file_tree(&[
            ("Show/S01/e02.mkv".to_string(), 20),
            ("Show/S01/e01.mkv".to_string(), 10),
            ("Show/readme.txt".to_string(), 1),
            ("Show/S02/e01.mkv".to_string(), 30),
        ]);
        let names: Vec<(usize, &str, u64)> = rows.iter().map(|r| (r.depth, r.name.as_str(), r.size)).collect();
        assert_eq!(
            names,
            vec![
                (0, "Show", 61),
                (1, "S01", 30),
                (2, "e01.mkv", 10),
                (2, "e02.mkv", 20),
                (1, "S02", 30),
                (2, "e01.mkv", 30),
                (1, "readme.txt", 1),
            ]
        );
        assert_eq!(rows[1].covers, vec![1, 0]);
        assert_eq!(rows[0].covers.len(), 4);
    }

    #[test]
    fn status_maps_onto_the_row_and_selection_onto_options() {
        let mut download = Download {
            torrent: Some(TorrentInfo::default()),
            ..Download::default()
        };
        let meta = TorrentMeta {
            info_hash: "ab".into(),
            name: "Show".into(),
            files: vec![
                TorrentFileInfo {
                    path: "a".into(),
                    length: 5,
                },
                TorrentFileInfo {
                    path: "b".into(),
                    length: 7,
                },
            ],
            ..TorrentMeta::default()
        };
        download.torrent.as_mut().unwrap().apply_meta(&meta);
        download.torrent.as_mut().unwrap().files[1].wanted = false;
        assert_eq!(download.torrent.as_ref().unwrap().only_files(), Some(vec![0]));
        apply_status(
            &mut download,
            &TorrentStatus {
                phase: TorrentPhase::Seeding,
                have_bytes: 5,
                wanted_bytes: 5,
                ratio: 1.5,
                peers_connected: 2,
                file_progress: vec![5, 0],
                ..TorrentStatus::default()
            },
        );
        assert_eq!(download.status, DownloadStatus::Completed);
        assert_eq!(download.torrent.as_ref().unwrap().files[0].have, 5);
        assert_eq!(row_status_text(&download).unwrap(), "Seeding · ratio 1.50 · 2 peers");
        let options = download.torrent.as_ref().unwrap().add_options("/dl", true);
        assert_eq!(options.only_files, Some(vec![0]));
        assert!(options.paused);
    }

    #[test]
    fn pieces_read_most_significant_bit_first() {
        assert_eq!(pieces_from_hex("a0", 5), vec![true, false, true, false, false]);
        assert_eq!(pieces_from_hex("", 2), vec![false, false]);
    }
}
