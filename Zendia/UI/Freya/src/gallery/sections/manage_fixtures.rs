// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Sample rows, queues and add dialogs for the gallery's D3 ("Managing") states.

use zendia_browser_core::downloads::add::{AddDialogState, AddMode, AddPhase, ProbeInfo};
use zendia_browser_core::downloads::queues::{LATER_QUEUE, MAIN_QUEUE, Queue, QueueState, Quota, UsageSample};
use zendia_browser_core::downloads::scheduler::{ClockTime, Schedule, WhenDone};
use zendia_browser_core::model::{Download, DownloadId, DownloadKind, DownloadStatus};

const MB: u64 = 1_000_000;

#[allow(clippy::too_many_arguments)]
fn row(
    id: u64,
    name: &str,
    host: &str,
    status: DownloadStatus,
    have: u64,
    total: u64,
    country: Option<&str>,
    queue: Option<&str>,
    category: &str,
    now: u64,
) -> Download {
    Download {
        id: DownloadId(id),
        filename: name.to_string(),
        url: format!("https://{host}/files/{name}"),
        bytes_received: have,
        total_bytes: Some(total),
        speed_bytes_per_sec: (status == DownloadStatus::InProgress).then_some(2_400_000),
        status,
        kind: DownloadKind::Http,
        file_exists: true,
        added_at_unix: now - 600 + id,
        updated_at_unix: now - 30,
        server_ip: country.map(|_| "203.0.113.9".to_string()),
        server_country: country.map(str::to_string),
        queue_id: queue.map(str::to_string),
        category: Some(category.to_string()),
        target_folder: Some("/home/me/Downloads".to_string()),
        target_path: Some(format!("/home/me/Downloads/{name}")),
        ..Download::default()
    }
}

/// Rows in several queues and categories, with server countries.
pub fn sample_rows(now: u64) -> Vec<Download> {
    vec![
        row(
            31,
            "ubuntu-24.04.2-desktop-amd64.iso",
            "releases.ubuntu.com",
            DownloadStatus::InProgress,
            2100 * MB,
            6200 * MB,
            Some("GB"),
            None,
            "compressed",
            now,
        ),
        row(
            32,
            "Holiday Video 4K.mp4",
            "videos.example.jp",
            DownloadStatus::InProgress,
            410 * MB,
            1800 * MB,
            Some("JP"),
            Some("q1"),
            "video",
            now,
        ),
        row(
            33,
            "Annual Report 2025.pdf",
            "docs.example.de",
            DownloadStatus::Completed,
            12 * MB,
            12 * MB,
            Some("DE"),
            None,
            "documents",
            now,
        ),
        row(
            34,
            "Album - Remastered.flac",
            "music.example.se",
            DownloadStatus::Queued,
            0,
            640 * MB,
            Some("SE"),
            Some("q1"),
            "music",
            now,
        ),
        row(
            35,
            "Setup-Tool-3.2.exe",
            "downloads.example.com",
            DownloadStatus::Queued,
            0,
            88 * MB,
            Some("US"),
            Some(LATER_QUEUE),
            "programs",
            now,
        ),
        row(
            36,
            "photos-batch-012.jpg",
            "cdn.example.fr",
            DownloadStatus::Paused,
            2 * MB,
            7 * MB,
            Some("FR"),
            Some("q2"),
            "images",
            now,
        ),
    ]
}

/// The two built-in queues plus a scheduled night queue and a quota-limited one.
pub fn sample_queues(now: u64) -> QueueState {
    let mut state = QueueState::default();
    state.queues.push(Queue {
        id: "q1".into(),
        name: "Night downloads".into(),
        max_active: 1,
        order: vec![32, 34],
        running: true,
        quota: None,
        schedule: Schedule {
            enabled: true,
            start: Some(ClockTime::new(23, 0)),
            stop: Some(ClockTime::new(7, 0)),
            days: vec![0, 1, 2, 3, 4],
            wake: true,
            ..Schedule::default()
        },
        retry_failed: 3,
        when_done: WhenDone::Sleep,
    });
    state.queues.push(Queue {
        id: "q2".into(),
        name: "Metered connection".into(),
        max_active: 2,
        order: Vec::new(),
        running: true,
        quota: Some(Quota {
            bytes: 500 * MB,
            hours: 24,
        }),
        schedule: Schedule::default(),
        retry_failed: 0,
        when_done: WhenDone::Notify,
    });
    state.usage.push((
        "q2".into(),
        UsageSample {
            at_unix: now - 3 * 3600,
            bytes: 520 * MB,
        },
    ));
    state.next_id = 3;
    let _ = MAIN_QUEUE;
    state
}

/// The add dialog in a state: `probing`, `info`, `batch`, `list` or `duplicate`.
pub fn sample_add(state: &str) -> AddDialogState {
    let single = |phase| AddDialogState {
        request_id: 7,
        mode: AddMode::Single,
        input: "https://releases.example.org/tools/zendia-tools-1.4.tar.gz".into(),
        phase,
        folder: "/home/me/Downloads".into(),
        category: Some("compressed".into()),
        expanded: Vec::new(),
        problem: None,
    };
    match state {
        "probing" => single(AddPhase::Probing),
        "duplicate" => single(AddPhase::Duplicate {
            existing: DownloadId(33),
            existing_name: "zendia-tools-1.4.tar.gz".into(),
            finished: true,
        }),
        "batch" => AddDialogState {
            request_id: 8,
            mode: AddMode::Batch,
            input: "https://photos.example.org/trip/img[001-120].jpg".into(),
            phase: AddPhase::Editing,
            folder: "/home/me/Downloads/Images".into(),
            category: Some("images".into()),
            expanded: (1..=120).map(|i| format!("https://photos.example.org/trip/img{i:03}.jpg")).collect(),
            problem: None,
        },
        "list" => AddDialogState {
            request_id: 9,
            mode: AddMode::List,
            input: "Mirrors: https://a.example.net/x.iso https://b.example.net/x.iso\nNotes: https://a.example.net/x.iso.sha256".into(),
            phase: AddPhase::Editing,
            folder: "/home/me/Downloads".into(),
            category: None,
            expanded: vec![
                "https://a.example.net/x.iso".into(),
                "https://b.example.net/x.iso".into(),
                "https://a.example.net/x.iso.sha256".into(),
            ],
            problem: None,
        },
        _ => single(AddPhase::Info {
            probe: ProbeInfo {
                final_url: "https://cdn.example.org/zendia-tools-1.4.tar.gz".into(),
                filename: "zendia-tools-1.4.tar.gz".into(),
                total_bytes: Some(48_200_000),
                mime_type: Some("application/gzip".into()),
                accepts_ranges: true,
                server_ip: Some("1.0.0.7".into()),
                server_country: Some("AU".into()),
            },
        }),
    }
}

/// Finished archives in each state: testing, extracting, damaged, locked, waiting for a part, extracted.
pub fn sample_archive_rows(now: u64) -> Vec<Download> {
    use zendia_browser_core::downloads::archives::{ArchivePhase, ArchiveStatus};
    use zendia_download_protocol::archive::DamagedRange;
    let finished = |id, name: &str, host: &str, size: u64, phase: ArchivePhase| {
        let mut d = row(
            id,
            name,
            host,
            DownloadStatus::Completed,
            size,
            size,
            Some("NL"),
            None,
            "compressed",
            now,
        );
        d.archive = Some(ArchiveStatus::new(phase, false));
        d
    };
    vec![
        finished(
            41,
            "dataset-2025.tar.xz",
            "data.example.nl",
            2_400 * MB,
            ArchivePhase::Extracting {
                done: 1_100 * MB,
                total: Some(2_400 * MB),
                current: "dataset/part-0042.parquet".into(),
            },
        ),
        finished(42, "fonts.zip", "cdn.example.nl", 18 * MB, ArchivePhase::Testing),
        finished(
            43,
            "photos-raw.zip",
            "share.example.nl",
            640 * MB,
            ArchivePhase::Damaged {
                entries: vec![
                    DamagedRange {
                        name: "IMG_0412.CR3".into(),
                        reason: "CRC mismatch".into(),
                        start: 120 * MB,
                        end: 146 * MB,
                    },
                    DamagedRange {
                        name: "IMG_0413.CR3".into(),
                        reason: "CRC mismatch".into(),
                        start: 146 * MB,
                        end: 171 * MB,
                    },
                ],
            },
        ),
        finished(
            44,
            "project-backup.7z",
            "files.example.nl",
            92 * MB,
            ArchivePhase::NeedPassword { wrong: false },
        ),
        finished(
            45,
            "Season.Pack.part1.rar",
            "mirror.example.nl",
            1_000 * MB,
            ArchivePhase::WaitingForParts {
                missing: "Season.Pack.part2.rar".into(),
            },
        ),
        finished(
            46,
            "zendia-tools-1.4.tar.gz",
            "releases.example.org",
            48 * MB,
            ArchivePhase::Extracted {
                placed: vec!["/home/me/Downloads/zendia-tools-1.4".into()],
                files: 214,
                skipped_links: 2,
            },
        ),
    ]
}

/// The link grabber with packages in several states; `zip` opens a ZIP's files, `offer` a Click'n'Load question.
pub fn sample_grabber(state: &str) -> zendia_browser_core::downloads::grabber::GrabberState {
    use zendia_browser_core::downloads::grabber::{
        ClickNLoadOffer, GrabItem, GrabPackage, GrabberState, Lookup, ZipPick,
    };
    use zendia_download_protocol::grabber::{ClickNLoadPackage, ZipListing};
    let item = |id: u64, url: &str, size: Option<u64>, lookup: Lookup, checked: bool| {
        let name = url.rsplit('/').next().unwrap_or(url).to_string();
        GrabItem {
            id,
            url: url.to_string(),
            path: name.clone(),
            name,
            size,
            sha256: None,
            cookie: None,
            checked,
            lookup,
        }
    };
    let mut g = GrabberState {
        packages: vec![
            GrabPackage {
                id: 1,
                name: "Season.Pack".into(),
                expanded: true,
                source: "files.example.net".into(),
                items: vec![
                    item(
                        11,
                        "https://files.example.net/Season.Pack.part1.rar",
                        Some(1_000 * MB),
                        Lookup::Online,
                        true,
                    ),
                    item(
                        12,
                        "https://files.example.net/Season.Pack.part2.rar",
                        Some(1_000 * MB),
                        Lookup::Online,
                        true,
                    ),
                    item(
                        13,
                        "https://files.example.net/Season.Pack.part3.rar",
                        None,
                        Lookup::Checking,
                        true,
                    ),
                    item(
                        14,
                        "https://files.example.net/Season.Pack.part4.rar",
                        None,
                        Lookup::Offline {
                            reason: "File not found on server (HTTP 404)".into(),
                        },
                        false,
                    ),
                ],
                passwords: Vec::new(),
                expanding: None,
                note: None,
            },
            GrabPackage {
                id: 2,
                name: "zendia/tools v1.4".into(),
                expanded: true,
                source: "github.com".into(),
                items: vec![
                    item(
                        21,
                        "https://github.com/zendia/tools/releases/download/v1.4/tools-linux.tar.gz",
                        Some(18 * MB),
                        Lookup::Online,
                        true,
                    ),
                    item(
                        22,
                        "https://github.com/zendia/tools/releases/download/v1.4/tools-windows.zip",
                        Some(21 * MB),
                        Lookup::Online,
                        false,
                    ),
                ],
                passwords: Vec::new(),
                expanding: None,
                note: None,
            },
            GrabPackage {
                id: 3,
                name: "pub/iso".into(),
                expanded: false,
                source: "https://mirror.example.org/pub/iso/".into(),
                items: Vec::new(),
                passwords: Vec::new(),
                expanding: Some(9),
                note: None,
            },
            GrabPackage {
                id: 4,
                name: "Links from Wikipedia".into(),
                expanded: false,
                source: "List of open-source software".into(),
                items: (0..40)
                    .map(|n| {
                        item(
                            100 + n,
                            &format!("https://example.org/page-{n}.html"),
                            Some(40_000),
                            Lookup::Online,
                            false,
                        )
                    })
                    .collect(),
                passwords: Vec::new(),
                expanding: None,
                note: Some("Pages of a site: untick what you do not want".into()),
            },
        ],
        click_n_load: Some(true),
        next_id: 200,
        ..GrabberState::default()
    };
    if state == "zip" {
        let entry = |index, name: &str, size, supported| ZipListing {
            index,
            name: name.into(),
            size,
            compressed: size / 2,
            is_dir: false,
            encrypted: false,
            supported,
        };
        g.zip = Some(ZipPick {
            request_id: 5,
            url: "https://github.com/zendia/tools/releases/download/v1.4/tools-windows.zip".into(),
            name: "tools-windows.zip".into(),
            entries: vec![
                entry(0, "tools/bin/zendia-tool.exe", 9 * MB, true),
                entry(1, "tools/README.md", 12_000, true),
                entry(2, "tools/docs/manual.pdf", 6 * MB, true),
                entry(3, "tools/extra/locked.bin", 2 * MB, false),
            ],
            chosen: vec![0, 1],
            loading: false,
            error: None,
            total_bytes: 21 * MB,
        });
    }
    if state == "offer" {
        g.offers.push(ClickNLoadOffer {
            id: 77,
            package: ClickNLoadPackage {
                name: "Documentary 4K".into(),
                links: (1..=9)
                    .map(|n| format!("https://host.example/files/doc.4k.part{n}.rar"))
                    .collect(),
                source: "https://links.example".into(),
                passwords: vec!["example".into()],
            },
        });
    }
    g
}
