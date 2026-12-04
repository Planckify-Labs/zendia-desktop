// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Offline torrent tests: a lab tracker, seeds and a downloader, each a [`Torrents`] session on 127.0.0.1.

use librqbit::CreateTorrentOptions;
use librqbit::spawn_utils::BlockingSpawner;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;
use zendia_download_lab::tracker::LabTracker;
use zendia_download_protocol::torrent::{
    SeedLimitAction, TorrentAddOptions, TorrentPhase, TorrentServerToCore, TorrentSettings, TorrentSource,
};
use zendia_torrent_server::session::Torrents;

static COUNTER: AtomicUsize = AtomicUsize::new(1);

struct TestDir(PathBuf);

impl TestDir {
    fn new(label: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!("zt-{label}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn runtime() -> Arc<Runtime> {
    Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .unwrap(),
    )
}

fn bytes_for(seed: u8, len: usize) -> Vec<u8> {
    (0..len).map(|i| ((i * 31 + seed as usize * 7) % 251) as u8).collect()
}

const FILES: &[(&str, usize)] = &[("a.bin", 3 << 20), ("sub/b.bin", 2 << 20), ("c.txt", 100_000)];

/// A folder `multi/` with three files, and its `.torrent` announcing to `tracker`.
fn make_content(rt: &Runtime, root: &Path, tracker: &str) -> Vec<u8> {
    let folder = root.join("multi");
    for (i, (name, len)) in FILES.iter().enumerate() {
        let path = folder.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes_for(i as u8, *len)).unwrap();
    }
    rt.block_on(async {
        let created = librqbit::create_torrent(
            &folder,
            CreateTorrentOptions {
                name: Some("multi"),
                trackers: vec![tracker.to_string()],
                piece_length: Some(64 * 1024),
            },
            &BlockingSpawner::new(2),
        )
        .await
        .unwrap();
        created.as_bytes().unwrap().to_vec()
    })
}

struct Node {
    torrents: Arc<Torrents>,
    events: Receiver<TorrentServerToCore>,
    _state: TestDir,
}

fn settings() -> TorrentSettings {
    TorrentSettings {
        upnp: false,
        dht: false,
        lsd: false,
        utp: false,
        force_tracker_interval_secs: Some(1),
        ..TorrentSettings::default()
    }
}

fn node(rt: &Arc<Runtime>, folder: &Path, settings: TorrentSettings) -> Node {
    let state = TestDir::new("state");
    let (tx, rx): (Sender<TorrentServerToCore>, Receiver<TorrentServerToCore>) = channel();
    let tx = Mutex::new(tx);
    let torrents = Torrents::new(
        Arc::clone(rt),
        state.0.clone(),
        folder.to_path_buf(),
        Arc::new(move |event| {
            let _ = tx.lock().unwrap().send(event);
        }),
    );
    torrents.configure(settings);
    let node = Node {
        torrents,
        events: rx,
        _state: state,
    };
    node.wait(Duration::from_secs(20), |e| {
        matches!(e, TorrentServerToCore::Ready { .. })
    })
    .expect("session starts");
    node
}

impl Node {
    /// Waits for an event matching `want`, returning it; `None` on timeout.
    fn wait(
        &self,
        timeout: Duration,
        mut want: impl FnMut(&TorrentServerToCore) -> bool,
    ) -> Option<TorrentServerToCore> {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.checked_duration_since(Instant::now())?;
            match self.events.recv_timeout(left) {
                Ok(event) if want(&event) => return Some(event),
                Ok(_) => {}
                Err(_) => return None,
            }
        }
    }

    fn add(&self, id: u64, bytes: &[u8], folder: &Path, options: TorrentAddOptions) {
        self.torrents.add(
            id,
            TorrentSource::File { bytes: bytes.to_vec() },
            TorrentAddOptions {
                folder: folder.to_string_lossy().into_owned(),
                ..options
            },
        );
    }
}

fn seeds(rt: &Arc<Runtime>, content: &Path, torrent: &[u8], count: usize) -> Vec<Node> {
    (0..count)
        .map(|_| {
            let seed = node(rt, content, settings());
            seed.add(1, torrent, content, TorrentAddOptions::default());
            seed.wait(Duration::from_secs(30), |e| {
                matches!(e, TorrentServerToCore::Completed { .. })
            })
            .expect("the seed finds its files complete");
            seed
        })
        .collect()
}

fn assert_same_files(a: &Path, b: &Path) {
    for (name, _) in FILES {
        let left = std::fs::read(a.join("multi").join(name)).unwrap();
        let right = std::fs::read(b.join("multi").join(name)).unwrap();
        assert!(left == right, "{name} differs");
    }
}

#[test]
fn a_multi_file_torrent_downloads_from_two_seeds_through_the_tracker() {
    let rt = runtime();
    let tracker = rt.block_on(LabTracker::start()).unwrap();
    let content = TestDir::new("content");
    let torrent = make_content(&rt, &content.0, &tracker.announce_url());
    let _seeds = seeds(&rt, &content.0, &torrent, 2);

    let out = TestDir::new("out");
    let leecher = node(&rt, &out.0, settings());
    leecher.add(7, &torrent, &out.0, TorrentAddOptions::default());
    let added = leecher
        .wait(Duration::from_secs(20), |e| {
            matches!(e, TorrentServerToCore::Added { .. })
        })
        .expect("added");
    let TorrentServerToCore::Added { meta, .. } = added else {
        unreachable!()
    };
    assert_eq!(meta.files.len(), 3);
    assert_eq!(meta.total_bytes, FILES.iter().map(|(_, l)| *l as u64).sum::<u64>());
    assert!(meta.trackers.contains(&tracker.announce_url()));

    leecher
        .wait(Duration::from_secs(60), |e| {
            matches!(e, TorrentServerToCore::Completed { id: 7 })
        })
        .expect("the download completes");
    assert_same_files(&content.0, &out.0);
    assert!(tracker.announces() >= 3);
}

#[test]
fn pieces_arrive_in_file_order_and_pause_resume_and_recheck_work() {
    let rt = runtime();
    let tracker = rt.block_on(LabTracker::start()).unwrap();
    let content = TestDir::new("content");
    let torrent = make_content(&rt, &content.0, &tracker.announce_url());
    let first_seeds = seeds(&rt, &content.0, &torrent, 1);

    let out = TestDir::new("out");
    let leecher = node(&rt, &out.0, settings());
    leecher.add(
        3,
        &torrent,
        &out.0,
        TorrentAddOptions {
            sequential: true,
            download_bps: Some(512 << 10),
            ..TorrentAddOptions::default()
        },
    );

    // In order: files by name (the order a season's episodes sort in), each file's pieces in order after its first
    // and last. Status comes once a second, so when the first file shows complete the last may have a second's worth.
    let added = leecher
        .wait(Duration::from_secs(20), |e| {
            matches!(e, TorrentServerToCore::Added { .. })
        })
        .expect("added");
    let TorrentServerToCore::Added { meta, .. } = added else {
        unreachable!()
    };
    let mut order: Vec<usize> = (0..meta.files.len()).collect();
    order.sort_by(|a, b| meta.files[*a].path.cmp(&meta.files[*b].path));
    let (first, last) = (order[0], order[order.len() - 1]);
    let first_len = meta.files[first].length;
    let status = leecher
        .wait(Duration::from_secs(60), |e| {
            matches!(e, TorrentServerToCore::Status { status, .. }
                if status.file_progress.get(first).copied() == Some(first_len))
        })
        .expect("the first file completes");
    let TorrentServerToCore::Status { status, .. } = status else {
        unreachable!()
    };
    assert!(
        status.file_progress[last] < meta.files[last].length / 2,
        "{} had {} of {} bytes when {} finished",
        meta.files[last].path,
        status.file_progress[last],
        meta.files[last].length,
        meta.files[first].path
    );

    // Pause: the amount stops growing. Resume: it completes.
    leecher.torrents.pause(3);
    leecher
        .wait(
            Duration::from_secs(10),
            |e| matches!(e, TorrentServerToCore::Status { status, .. } if status.phase == TorrentPhase::Paused),
        )
        .expect("paused");
    std::thread::sleep(Duration::from_secs(2));
    let paused_have = leecher
        .wait(Duration::from_secs(3), |e| {
            matches!(e, TorrentServerToCore::Status { .. })
        })
        .map(|e| match e {
            TorrentServerToCore::Status { status, .. } => status.have_bytes,
            _ => 0,
        });
    assert!(paused_have.is_none(), "no progress while paused");
    leecher.torrents.resume(3);
    leecher
        .wait(Duration::from_secs(60), |e| {
            matches!(e, TorrentServerToCore::Completed { id: 3 })
        })
        .expect("completes after resuming");
    assert_same_files(&content.0, &out.0);

    // Corrupt a piece on disk with no seed around: a recheck finds it missing. A new seed brings it back.
    for seed in &first_seeds {
        seed.torrents.shutdown();
    }
    let victim = out.0.join("multi/sub/b.bin");
    let mut bytes = std::fs::read(&victim).unwrap();
    for b in &mut bytes[300_000..300_100] {
        *b ^= 0xff;
    }
    std::fs::write(&victim, &bytes).unwrap();
    leecher.torrents.recheck(3);
    leecher
        .wait(Duration::from_secs(30), |e| {
            matches!(e, TorrentServerToCore::Status { status, .. }
                if status.phase != TorrentPhase::Checking && status.wanted_bytes > 0 && status.have_bytes < status.wanted_bytes)
        })
        .expect("the recheck finds a missing piece");
    let _new_seed = seeds(&rt, &content.0, &torrent, 1);
    leecher
        .wait(Duration::from_secs(60), |e| {
            matches!(e, TorrentServerToCore::Status { status, .. }
                if status.wanted_bytes > 0 && status.have_bytes == status.wanted_bytes)
        })
        .expect("the piece is fetched again");
    assert_same_files(&content.0, &out.0);
}

#[test]
fn a_seed_stops_at_its_ratio_limit() {
    let rt = runtime();
    let tracker = rt.block_on(LabTracker::start()).unwrap();
    let content = TestDir::new("content");
    let torrent = make_content(&rt, &content.0, &tracker.announce_url());
    let seed = node(
        &rt,
        &content.0,
        TorrentSettings {
            ratio_limit: Some(0.5),
            limit_action: SeedLimitAction::Stop,
            ..settings()
        },
    );
    seed.add(1, &torrent, &content.0, TorrentAddOptions::default());
    seed.wait(Duration::from_secs(30), |e| {
        matches!(e, TorrentServerToCore::Completed { .. })
    })
    .expect("seeding");

    let out = TestDir::new("out");
    let leecher = node(&rt, &out.0, settings());
    leecher.add(2, &torrent, &out.0, TorrentAddOptions::default());
    let reached = seed
        .wait(Duration::from_secs(60), |e| {
            matches!(e, TorrentServerToCore::LimitReached { .. })
        })
        .expect("the seed reaches its ratio");
    let TorrentServerToCore::LimitReached { action, reason, .. } = reached else {
        unreachable!()
    };
    assert_eq!(action, SeedLimitAction::Stop);
    assert!(reason.contains("ratio"), "{reason}");
    seed.wait(
        Duration::from_secs(10),
        |e| matches!(e, TorrentServerToCore::Status { status, .. } if status.phase == TorrentPhase::Finished),
    )
    .expect("shown as finished");
}

#[test]
fn a_blocklist_keeps_a_peer_out() {
    let rt = runtime();
    let tracker = rt.block_on(LabTracker::start()).unwrap();
    let content = TestDir::new("content");
    let torrent = make_content(&rt, &content.0, &tracker.announce_url());
    let _seeds = seeds(&rt, &content.0, &torrent, 1);

    let out = TestDir::new("out");
    let blocked = node(
        &rt,
        &out.0,
        TorrentSettings {
            blocklist: Some("lab seeds:127.0.0.0-127.255.255.255\n".to_string()),
            ..settings()
        },
    );
    let info = blocked
        .wait(Duration::from_secs(5), |e| {
            matches!(e, TorrentServerToCore::SessionInfo { .. })
        })
        .expect("session info");
    assert!(matches!(
        info,
        TorrentServerToCore::SessionInfo {
            blocklist_ranges: 1,
            ..
        }
    ));
    blocked.add(5, &torrent, &out.0, TorrentAddOptions::default());
    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline {
        if let Some(TorrentServerToCore::Status { status, .. }) = blocked.wait(Duration::from_secs(1), |e| {
            matches!(e, TorrentServerToCore::Status { .. })
        }) {
            assert_eq!(status.have_bytes, 0, "nothing arrives from a blocked peer");
            assert_eq!(status.peers_connected, 0);
        }
    }
}

#[test]
fn removing_with_files_after_a_restart_deletes_only_what_the_torrent_created() {
    let rt = runtime();
    let tracker = rt.block_on(LabTracker::start()).unwrap();
    let content = TestDir::new("content");
    let torrent = make_content(&rt, &content.0, &tracker.announce_url());
    let _seeds = seeds(&rt, &content.0, &torrent, 1);

    let out = TestDir::new("out");
    // Something of the user's already in the folder the torrent will use.
    std::fs::create_dir_all(out.0.join("multi")).unwrap();
    std::fs::write(out.0.join("multi/notes.txt"), b"mine").unwrap();

    let first = node(&rt, &out.0, settings());
    first.add(9, &torrent, &out.0, TorrentAddOptions::default());
    let added = first
        .wait(Duration::from_secs(20), |e| {
            matches!(e, TorrentServerToCore::Added { .. })
        })
        .expect("added");
    let TorrentServerToCore::Added { created_files, .. } = added else {
        unreachable!()
    };
    assert_eq!(created_files.len(), FILES.len());
    first
        .wait(Duration::from_secs(60), |e| {
            matches!(e, TorrentServerToCore::Completed { id: 9 })
        })
        .expect("completes");
    first.torrents.shutdown();

    // A new session (the browser restarted): the core hands back the list it kept.
    let second = node(&rt, &out.0, settings());
    second.add(
        9,
        &torrent,
        &out.0,
        TorrentAddOptions {
            created_files,
            ..TorrentAddOptions::default()
        },
    );
    second
        .wait(Duration::from_secs(20), |e| {
            matches!(e, TorrentServerToCore::Added { .. })
        })
        .expect("added again");
    second.torrents.remove(9, true);
    second
        .wait(Duration::from_secs(20), |e| {
            matches!(e, TorrentServerToCore::Removed { id: 9 })
        })
        .expect("removed");
    for (name, _) in FILES {
        assert!(!out.0.join("multi").join(name).exists(), "{name} was left");
    }
    assert_eq!(std::fs::read(out.0.join("multi/notes.txt")).unwrap(), b"mine");
}
