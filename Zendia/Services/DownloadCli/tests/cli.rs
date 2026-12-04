// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The command line against the lab server: a download with JSON progress and its exit code, a missing file, and a
//! wrong command line.

use std::process::Command;
use zendia_download_lab::LabServer;

fn cli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_zendia-download-cli"))
}

#[tokio::test(flavor = "multi_thread")]
async fn downloads_with_json_and_exit_codes() {
    let lab = LabServer::start("127.0.0.1:0", None).await.unwrap();
    let bytes: Vec<u8> = (0..2_000_000u32).map(|i| (i % 251) as u8).collect();
    lab.add_file("/files/big.bin", bytes.clone(), "application/octet-stream");
    let dir = std::env::temp_dir().join(format!("zdl-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let url = lab.url("/files/big.bin");
    let out = tokio::task::spawn_blocking({
        let (url, dir) = (url.clone(), dir.clone());
        move || {
            cli()
                .args(["get", &url, "-o", dir.to_str().unwrap(), "-c", "4", "--json"])
                .output()
                .unwrap()
        }
    })
    .await
    .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    let last: serde_json::Value = serde_json::from_str(stdout.lines().last().unwrap()).unwrap();
    assert_eq!(last["event"], "done");
    assert_eq!(last["bytes"], 2_000_000);
    assert_eq!(std::fs::read(dir.join("big.bin")).unwrap(), bytes);

    let missing = lab.url("/files/nothing.bin");
    let out = tokio::task::spawn_blocking({
        let dir = dir.clone();
        move || {
            cli()
                .args(["get", &missing, "-o", dir.to_str().unwrap(), "--json"])
                .output()
                .unwrap()
        }
    })
    .await
    .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stdout).contains("\"event\":\"error\""));

    let out = cli().args(["fetch"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("Usage:"));
    let _ = std::fs::remove_dir_all(&dir);
}
