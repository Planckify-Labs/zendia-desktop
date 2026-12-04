// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Sample torrents, add-dialog states, live details, torrent settings and feeds for the gallery's D6 states.

use zendia_browser_core::downloads::rss::{RssFeed, RssHistoryEntry, RssRule, RssState};
use zendia_browser_core::downloads::torrents::{
    TorrentAddPhase, TorrentAddState, TorrentDetailsView, TorrentFileRow, TorrentInfo, TorrentOrigin,
    TorrentSessionView,
};
use zendia_browser_core::model::{BrowserModel, Download, DownloadId, DownloadKind, DownloadStatus};
use zendia_download_protocol::torrent::{
    FeedItem, TorrentDetails, TorrentFileInfo, TorrentMeta, TorrentPeer, TorrentPhase, TorrentTracker, TrackerPolicy,
};

const MIB: u64 = 1024 * 1024;

/// A made-up info hash that looks like one.
fn sample_hash(id: u64) -> String {
    let mut x = id.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    (0..40)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            char::from_digit((x & 0xf) as u32, 16).unwrap_or('0')
        })
        .collect()
}

fn files(list: &[(&str, u64, u64, bool)]) -> Vec<TorrentFileRow> {
    list.iter()
        .map(|(path, length, have, wanted)| TorrentFileRow {
            path: path.to_string(),
            length: *length,
            have: *have,
            wanted: *wanted,
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn row(
    id: u64,
    name: &str,
    phase: TorrentPhase,
    status: DownloadStatus,
    have: u64,
    total: u64,
    speed: Option<u64>,
    files: Vec<TorrentFileRow>,
    ratio_milli: u32,
    peers: u32,
    now: u64,
) -> Download {
    Download {
        id: DownloadId(id),
        filename: name.to_string(),
        url: format!("magnet:?xt=urn:btih:{}", sample_hash(id)),
        bytes_received: have,
        total_bytes: Some(total),
        status,
        speed_bytes_per_sec: speed,
        eta_secs: speed.map(|s| (total - have) / s.max(1)),
        kind: DownloadKind::Torrent,
        target_folder: Some("/home/me/Downloads".to_string()),
        target_path: Some(format!("/home/me/Downloads/{name}")),
        file_exists: have > 0,
        added_at_unix: now - 3600,
        updated_at_unix: now - 60,
        connections_active: peers,
        torrent: Some(TorrentInfo {
            origin: Some(TorrentOrigin::Magnet {
                uri: format!("magnet:?xt=urn:btih:{}", sample_hash(id)),
            }),
            info_hash: sample_hash(id),
            name: name.to_string(),
            files,
            piece_length: 4 * MIB,
            piece_count: (total / (4 * MIB)).max(1) as u32,
            trackers: vec![
                "https://tracker.example.org/announce".to_string(),
                "udp://open.tracker.example:1337/announce".to_string(),
            ],
            phase,
            uploaded_bytes: total * u64::from(ratio_milli) / 1000,
            ratio_milli,
            peers_connected: peers,
            peers_known: peers * 4,
            upload_bps: if phase == TorrentPhase::Seeding {
                640 * 1024
            } else {
                96 * 1024
            },
            seeding_secs: if phase == TorrentPhase::Seeding { 5400 } else { 0 },
            ..TorrentInfo::default()
        }),
        ..Download::default()
    }
}

/// Torrent rows in every state, the multi-file seeding one first (the details states open it).
pub fn sample_torrent_rows(now: u64) -> Vec<Download> {
    let mut finished = row(
        14,
        "Linux Mint 22 Cinnamon",
        TorrentPhase::Finished,
        DownloadStatus::Completed,
        2900 * MIB,
        2900 * MIB,
        None,
        files(&[("linuxmint-22-cinnamon-64bit.iso", 2900 * MIB, 2900 * MIB, true)]),
        2010,
        0,
        now,
    );
    if let Some(info) = finished.torrent.as_mut() {
        info.stopped_reason = Some("Reached the seeding ratio 2.00".to_string());
    }
    let mut fetching = row(
        13,
        "Some.Show.S01E03.1080p",
        TorrentPhase::FetchingMetadata,
        DownloadStatus::Probing,
        0,
        0,
        None,
        Vec::new(),
        0,
        0,
        now,
    );
    fetching.total_bytes = None;
    vec![
        row(
            11,
            "Open Movie Collection",
            TorrentPhase::Seeding,
            DownloadStatus::Completed,
            1840 * MIB,
            1840 * MIB,
            None,
            files(&[
                (
                    "Open Movie Collection/Big Buck Bunny (2008).mkv",
                    820 * MIB,
                    820 * MIB,
                    true,
                ),
                ("Open Movie Collection/Sintel (2010).mkv", 690 * MIB, 690 * MIB, true),
                (
                    "Open Movie Collection/Tears of Steel (2012).mkv",
                    330 * MIB,
                    330 * MIB,
                    true,
                ),
                ("Open Movie Collection/Extras/Making of Sintel.mkv", 410 * MIB, 0, false),
                ("Open Movie Collection/readme.txt", 4096, 4096, true),
            ]),
            1420,
            8,
            now,
        ),
        row(
            12,
            "Debian 13.2 netinst amd64",
            TorrentPhase::Downloading,
            DownloadStatus::InProgress,
            301 * MIB,
            668 * MIB,
            Some(3_350_000),
            files(&[("debian-13.2.0-amd64-netinst.iso", 668 * MIB, 301 * MIB, true)]),
            120,
            12,
            now,
        ),
        fetching,
        finished,
        row(
            15,
            "Podcast Archive 2025",
            TorrentPhase::Paused,
            DownloadStatus::Paused,
            380 * MIB,
            1250 * MIB,
            None,
            files(&[("Podcast Archive 2025/episodes.zip", 1250 * MIB, 380 * MIB, true)]),
            60,
            0,
            now,
        ),
    ]
}

/// Live details of the seeding torrent: peers, trackers and a pieces map with gaps in the skipped file.
pub fn sample_torrent_details() -> TorrentDetailsView {
    let peers = [
        (
            "185.21.44.7:51413",
            Some("Transmission 4.0.6"),
            "to",
            "live",
            0u64,
            212 * MIB,
        ),
        (
            "[2a01:4f8::12]:6881",
            Some("qBittorrent 5.0.2"),
            "uo",
            "live",
            0,
            118 * MIB,
        ),
        (
            "91.134.2.55:49160",
            Some("libtorrent 2.0.10"),
            "ti",
            "live",
            0,
            64 * MIB,
        ),
        ("77.248.10.3:6881", Some("rqbit 9.1.0"), "uo", "live", 0, 22 * MIB),
        ("203.0.113.40:51000", None, "to", "connecting", 0, 0),
        ("198.51.100.9:6889", None, "to", "dead", 0, 0),
    ];
    let piece_count = 460u32;
    // Pieces of the skipped extra (the fourth file) are missing; everything else is present.
    let have: Vec<bool> = (0..piece_count).map(|i| !(378..=430).contains(&i)).collect();
    let mut hex = String::new();
    for chunk in have.chunks(4) {
        let mut nibble = 0u32;
        for (i, present) in chunk.iter().enumerate() {
            if *present {
                nibble |= 8 >> i;
            }
        }
        hex.push(char::from_digit(nibble, 16).unwrap_or('0'));
    }
    TorrentDetailsView {
        download_id: 11,
        details: TorrentDetails {
            peers: peers
                .iter()
                .map(|(address, client, flags, state, down, up)| TorrentPeer {
                    address: address.to_string(),
                    client: client.map(str::to_string),
                    flags: flags.to_string(),
                    state: state.to_string(),
                    downloaded_bytes: *down,
                    uploaded_bytes: *up,
                    ..TorrentPeer::default()
                })
                .collect(),
            trackers: vec![
                TorrentTracker {
                    url: "https://tracker.example.org/announce".to_string(),
                    status: "Used".to_string(),
                },
                TorrentTracker {
                    url: "udp://open.tracker.example:1337/announce".to_string(),
                    status: "Skipped (tracker policy)".to_string(),
                },
            ],
            pieces_hex: hex,
            piece_count,
        },
    }
}

fn sample_meta() -> TorrentMeta {
    let f = |path: &str, length: u64| TorrentFileInfo {
        path: path.to_string(),
        length,
    };
    TorrentMeta {
        info_hash: "c9e15763f722f23e98a29decdfae341b98d53056".to_string(),
        name: "Some Show Season 1".to_string(),
        files: vec![
            f("Some Show Season 1/S01E01 Pilot.mkv", 1210 * MIB),
            f("Some Show Season 1/S01E02 The Return.mkv", 1180 * MIB),
            f("Some Show Season 1/S01E03 Crossing.mkv", 1240 * MIB),
            f("Some Show Season 1/Subtitles/S01E01.en.srt", 48 * 1024),
            f("Some Show Season 1/Subtitles/S01E02.en.srt", 51 * 1024),
            f("Some Show Season 1/Subtitles/S01E03.en.srt", 46 * 1024),
            f("Some Show Season 1/cover.jpg", 320 * 1024),
        ],
        piece_length: 4 * MIB,
        piece_count: 906,
        total_bytes: 3630 * MIB + 465 * 1024,
        trackers: vec!["https://tracker.example.org/announce".to_string()],
        ..TorrentMeta::default()
    }
}

/// The add dialog in a state: `loading`, `ready` or `failed`.
pub fn sample_add_dialog(phase: &str, now: u64) -> TorrentAddState {
    TorrentAddState {
        request_id: 1,
        origin: TorrentOrigin::Magnet {
            uri: "magnet:?xt=urn:btih:c9e15763f722f23e98a29decdfae341b98d53056&dn=Some+Show+Season+1".to_string(),
        },
        label: "Some Show Season 1".to_string(),
        phase: match phase {
            "ready" => TorrentAddPhase::Ready { meta: sample_meta() },
            "failed" => TorrentAddPhase::Failed {
                message: "The torrent file is damaged: its piece list does not match its size".to_string(),
            },
            _ => TorrentAddPhase::Loading,
        },
        folder: "/home/me/Downloads".to_string(),
        opened_at_unix: now - 14,
    }
}

/// Torrent settings and a session for the Torrents page.
pub fn fill_torrent_settings(model: &mut BrowserModel) {
    let t = &mut model.download_prefs.torrents;
    t.listen_port = Some(51413);
    t.upload_bps = Some(512 * 1024);
    t.ratio_limit = Some(2.0);
    t.seed_time_limit_secs = Some(24 * 3600);
    t.tracker_policy = TrackerPolicy::HttpsOnly;
    t.extra_trackers = vec!["https://tracker.example.org/announce".to_string()];
    t.blocklist_url = Some("https://lists.example.org/level1.p2p.gz".to_string());
    t.peer_limit = Some(100);
    model.torrent_session = TorrentSessionView {
        running: true,
        listen_port: Some(51413),
        blocklist_ranges: 238_114,
        last_error: None,
    };
}

/// Two feeds (one failing), two rules and what they took, for the Feeds page.
pub fn sample_rss(now: u64) -> RssState {
    let item = |id: &str, title: &str| FeedItem {
        id: id.to_string(),
        title: title.to_string(),
        torrent: Some(format!("magnet:?xt=urn:btih:{id}")),
        ..FeedItem::default()
    };
    RssState {
        feeds: vec![
            RssFeed {
                id: 1,
                url: "https://feeds.example.org/shows.rss".to_string(),
                title: "Example Shows".to_string(),
                enabled: true,
                interval_mins: 30,
                last_fetch_unix: Some(now - 420),
                last_error: None,
                items: vec![
                    item("s01e03", "Some Show S01E03 1080p WEB"),
                    item("s01e02p", "Some Show S01E02 PROPER 1080p"),
                    item("s01e02", "Some Show S01E02 1080p WEB"),
                    item("other", "Other Show S04E10 720p"),
                ],
            },
            RssFeed {
                id: 2,
                url: "https://releases.example.net/atom".to_string(),
                title: String::new(),
                enabled: true,
                interval_mins: 60,
                last_fetch_unix: Some(now - 1800),
                last_error: Some("The feed answered HTTP 503".to_string()),
                items: Vec::new(),
            },
        ],
        rules: vec![
            RssRule {
                id: 3,
                name: "Some Show".to_string(),
                enabled: true,
                feed_ids: vec![1],
                must_contain: "some show 1080p".to_string(),
                must_not_contain: "cam".to_string(),
                episode_filter: "S01".to_string(),
                smart_episodes: true,
                folder: Some("/home/me/TV/Some Show".to_string()),
                ..RssRule::default()
            },
            RssRule {
                id: 4,
                name: "Distro releases".to_string(),
                enabled: false,
                must_contain: "amd64".to_string(),
                smart_episodes: false,
                ..RssRule::default()
            },
        ],
        history: vec![
            RssHistoryEntry {
                rule_id: 3,
                feed_id: 1,
                item_id: "s01e02".to_string(),
                title: "Some Show S01E02 1080p WEB".to_string(),
                episode: Some("S01E02".to_string()),
                taken_at_unix: now - 86_400,
            },
            RssHistoryEntry {
                rule_id: 3,
                feed_id: 1,
                item_id: "s01e03".to_string(),
                title: "Some Show S01E03 1080p WEB".to_string(),
                episode: Some("S01E03".to_string()),
                taken_at_unix: now - 400,
            },
        ],
        next_id: 5,
    }
}
