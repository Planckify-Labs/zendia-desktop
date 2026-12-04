// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! A real download from the network with N connections, printing what the engine says (connections, warnings,
//! the end). Run with `--ignored` and ZENDIA_URL (and ZENDIA_CONNS, default 8).

use std::sync::Arc;
use std::time::Instant;
use zendia_download_engine::{EngineOptions, TransferControl, TransferOutcome, run_download};
use zendia_download_protocol::{DownloadSpec, ServerToCore};

#[tokio::test(flavor = "multi_thread")]
#[ignore = "uses the network"]
async fn a_real_url() {
    let url = std::env::var("ZENDIA_URL").expect("ZENDIA_URL");
    let conns: u32 = std::env::var("ZENDIA_CONNS")
        .ok()
        .and_then(|c| c.parse().ok())
        .unwrap_or(8);
    let dir = std::env::temp_dir().join(format!("zendia-real-url-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let spec = DownloadSpec::new(url, dir.to_string_lossy().into_owned()).with_max_connections(conns);
    let started = Instant::now();
    let mut last_mb = 0;
    let out = run_download(
        1,
        &spec,
        None,
        Arc::new(TransferControl::new()),
        &EngineOptions::default(),
        move |e| match e {
            ServerToCore::Progress {
                bytes_received,
                active_connections,
                ..
            } => {
                if bytes_received / 20_000_000 != last_mb {
                    last_mb = bytes_received / 20_000_000;
                    eprintln!("  {} MB, {active_connections} connections", bytes_received / 1_000_000);
                }
            }
            ServerToCore::Log { entry, .. } => eprintln!("  log: {:?} {}", entry.level, entry.message),
            _ => {}
        },
    )
    .await;
    let secs = started.elapsed().as_secs_f64();
    match out {
        Ok(TransferOutcome::Completed { target_path, .. }) => {
            let len = std::fs::metadata(&target_path).map(|m| m.len()).unwrap_or(0);
            eprintln!("done: {len} bytes in {secs:.1}s, {:.2} MB/s", len as f64 / secs / 1e6);
        }
        other => eprintln!("ended: {other:?} after {secs:.1}s"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}
