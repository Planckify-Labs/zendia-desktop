// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Lab tests for reading a ZIP on a server and fetching only some of its files.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use zendia_download_engine::EngineOptions;
use zendia_download_engine::remote_zip::{fetch_remote_entries, list_remote_zip};
use zendia_download_extract::zip::build::{Item, zip};
use zendia_download_lab::LabServer;
use zendia_download_protocol::{DownloadErrorKind, DownloadSpec};

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("zdl-remote-zip-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn big(n: u8, len: usize) -> Vec<u8> {
    (0..len).map(|i| (i as u32 * 31 + u32::from(n)) as u8).collect()
}

async fn served(zip64: bool) -> (LabServer, Vec<u8>) {
    let lab = LabServer::start("127.0.0.1:0", None).await.unwrap();
    let (a, b, c) = (big(1, 400_000), big(2, 300_000), b"small".to_vec());
    let bytes = zip(
        &[
            Item {
                deflate: false,
                ..Item::file("set/a.bin", &a)
            },
            Item::file("set/b.bin", &b),
            Item::file("set/c.txt", &c),
        ],
        zip64,
    );
    lab.add_file("/set.zip", bytes.clone(), "application/zip");
    (lab, bytes)
}

#[tokio::test]
async fn only_the_chosen_entries_are_fetched_and_extracted() {
    for zip64 in [false, true] {
        let (lab, bytes) = served(zip64).await;
        let dir = Dir::new(if zip64 { "pick64" } else { "pick" });
        let spec = DownloadSpec::new(lab.url("/set.zip"), dir.0.to_string_lossy());
        let options = EngineOptions::default();
        let listed = list_remote_zip(&spec, &options).await.unwrap();
        let names: Vec<&str> = listed.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["set/a.bin", "set/b.bin", "set/c.txt"]);
        assert_eq!(listed.total_len, bytes.len() as u64);

        lab.clear_requests();
        let report = fetch_remote_entries(
            &spec,
            &options,
            &listed,
            &[1, 2],
            &dir.0.join("out"),
            Vec::new(),
            u64::MAX,
            Arc::new(AtomicBool::new(false)),
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(report.files, 2);
        assert_eq!(std::fs::read(dir.0.join("out/set/b.bin")).unwrap(), big(2, 300_000));
        assert_eq!(std::fs::read(dir.0.join("out/set/c.txt")).unwrap(), b"small");
        assert!(!dir.0.join("out/set/a.bin").exists());
        // One ranged request per chosen entry, and the large stored entry was never asked for.
        let ranges: Vec<String> = lab
            .requests()
            .iter()
            .filter_map(|r| r.header("range").map(str::to_string))
            .collect();
        assert_eq!(ranges.len(), 2, "{ranges:?}");
        let first_start = listed.entries[1].local_offset;
        assert!(ranges.iter().all(|r| {
            let start: u64 = r
                .trim_start_matches("bytes=")
                .split('-')
                .next()
                .unwrap()
                .parse()
                .unwrap();
            start >= first_start
        }));
        let leftovers: Vec<_> = std::fs::read_dir(dir.0.join("out"))
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert_eq!(leftovers.len(), 1, "only the extracted folder is left");
    }
}

#[tokio::test]
async fn a_server_without_ranges_is_refused() {
    let (lab, _) = served(false).await;
    let dir = Dir::new("noranges");
    let spec = DownloadSpec::new(lab.url("/set.zip?no_ranges=1"), dir.0.to_string_lossy());
    let err = list_remote_zip(&spec, &EngineOptions::default()).await.unwrap_err();
    assert_eq!(err.kind, DownloadErrorKind::RangeRejected);
}

#[tokio::test]
async fn overlapping_entries_and_junk_are_refused() {
    let lab = LabServer::start("127.0.0.1:0", None).await.unwrap();
    let mut bytes = zip(&[Item::file("a", &[1u8; 100]), Item::file("b", &[2u8; 100])], false);
    let cd = bytes.len() - 22 - 47 * 2;
    let second = cd + 47;
    bytes[second + 42..second + 46].copy_from_slice(&0u32.to_le_bytes());
    lab.add_file("/overlap.zip", bytes, "application/zip");
    lab.add_file("/junk.zip", b"<html>not a zip</html>".repeat(10), "application/zip");
    let dir = Dir::new("hostile");
    for path in ["/overlap.zip", "/junk.zip"] {
        let spec = DownloadSpec::new(lab.url(path), dir.0.to_string_lossy());
        let err = list_remote_zip(&spec, &EngineOptions::default()).await.unwrap_err();
        assert_eq!(err.kind, DownloadErrorKind::Damaged, "{path}: {}", err.message);
    }
}
