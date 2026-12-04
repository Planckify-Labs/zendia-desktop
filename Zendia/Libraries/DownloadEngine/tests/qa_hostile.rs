// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! QA: hostile servers. Each must end in a clear error or a correct file, quickly, never a hang, a crash, unbounded
//! memory, or a wrong file kept as good.

use std::sync::Arc;
use std::time::{Duration, Instant};
use zendia_download_engine::{EngineOptions, TransferControl, TransferOutcome, run_download};
use zendia_download_lab::{LabServer, expected_virtual_bytes};
use zendia_download_protocol::DownloadSpec;

fn tmp(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("zdl-qa-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

async fn get(
    url: &str,
    dir: &std::path::Path,
    conns: u32,
) -> (Result<TransferOutcome, zendia_download_engine::EngineError>, Duration) {
    let spec = DownloadSpec::new(url, dir.to_string_lossy().into_owned()).with_max_connections(conns);
    let started = Instant::now();
    let r = tokio::time::timeout(
        Duration::from_secs(60),
        run_download(
            1,
            &spec,
            None,
            Arc::new(TransferControl::new()),
            &EngineOptions::default(),
            |_| {},
        ),
    )
    .await
    .expect("the download hung");
    (r, started.elapsed())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_endless_redirect_loop_stops_with_an_error() {
    let lab = LabServer::start("127.0.0.1:0", None).await.unwrap();
    lab.add_response("/loop", 302, vec![("Location".into(), "/loop".into())], "");
    let dir = tmp("loop");
    let (r, took) = get(&lab.url("/loop"), &dir, 1).await;
    let e = r.expect_err("a loop never ends in a file");
    assert!(took < Duration::from_secs(20), "took {took:?}");
    assert!(!e.message.is_empty());
    assert!(lab.requests().len() < 50, "followed {} redirects", lab.requests().len());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_huge_header_is_refused() {
    let lab = LabServer::start("127.0.0.1:0", None).await.unwrap();
    lab.add_response("/huge", 200, vec![("X-Junk".into(), "a".repeat(1024 * 1024))], "body");
    let dir = tmp("huge");
    let (r, _) = get(&lab.url("/huge"), &dir, 1).await;
    assert!(r.is_err(), "a 1 MiB header is not a normal answer");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_sending_the_wrong_range_never_leaves_a_wrong_file() {
    let lab = LabServer::start("127.0.0.1:0", None).await.unwrap();
    let dir = tmp("range");
    let size = 4 * 1024 * 1024;
    let (r, _) = get(&lab.url(&format!("/gen/{size}/w.bin?wrong_range=1")), &dir, 4).await;
    match r {
        Ok(TransferOutcome::Completed { target_path, .. }) => {
            // Taking it whole is fine; a file with the wrong bytes is not.
            assert_eq!(std::fs::read(target_path).unwrap(), expected_virtual_bytes(0, size, 0));
        }
        Ok(other) => panic!("{other:?}"),
        Err(e) => assert!(!e.message.is_empty()),
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn connections_dropped_mid_file_still_give_the_right_file() {
    let lab = LabServer::start("127.0.0.1:0", None).await.unwrap();
    let dir = tmp("drop");
    let size = 6 * 1024 * 1024;
    let (r, _) = get(
        &lab.url(&format!("/gen/{size}/d.bin?drop_after=300000&drop_times=5")),
        &dir,
        4,
    )
    .await;
    let Ok(TransferOutcome::Completed { target_path, .. }) = r else {
        panic!("{r:?}");
    };
    assert_eq!(std::fs::read(target_path).unwrap(), expected_virtual_bytes(0, size, 0));
    let _ = std::fs::remove_dir_all(&dir);
}
