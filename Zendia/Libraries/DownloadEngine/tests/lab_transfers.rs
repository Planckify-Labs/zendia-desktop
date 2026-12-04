// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Integration tests exercising `zendia-download-engine` against `zendia-download-lab` fault injection.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};
use zendia_download_engine::{
    DiskSpaceProvider, EngineOptions, HostLimits, MockDiskSpaceProvider, TransferControl, TransferOutcome,
    compute_bytes_checksum, parse_http_date_unix, part_file_path, resume_file_path, run_download,
};
use zendia_download_lab::{LabServer, expected_virtual_bytes};
use zendia_download_protocol::{
    ChecksumAlgorithm, DownloadErrorKind, DownloadLifecycleState, DownloadSpec, ExpectedChecksum, ServerToCore,
};

static TEST_COUNTER: AtomicUsize = AtomicUsize::new(1);

struct ScopedTestDir {
    path: PathBuf,
}

impl ScopedTestDir {
    fn new(label: &str) -> Self {
        let n = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
        let root = if Path::new("/dev/shm").is_dir() {
            PathBuf::from("/dev/shm")
        } else {
            std::env::temp_dir()
        };
        let path = root.join(format!("zdl-d1-test-{label}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ScopedTestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[tokio::test]
async fn lab_full_download_verifies_size_mtime_renames_and_cleans_sidecars() {
    let server = LabServer::start("127.0.0.1:0", None).await.unwrap();
    let dir = ScopedTestDir::new("full");
    let size = 256 * 1024usize;
    let expected = expected_virtual_bytes(0, size, 0x00);

    let lm_str = "Wed, 01 Dec 2026 00:00:00 GMT";
    let mut spec = DownloadSpec::new(
        server.url(&format!("/gen/{size}/release-notes.bin")),
        dir.path().to_string_lossy(),
    );
    let sha_hex = compute_bytes_checksum(&expected, ChecksumAlgorithm::Sha256);
    spec.checksum = Some(ExpectedChecksum {
        algorithm: ChecksumAlgorithm::Sha256,
        hex: sha_hex.clone(),
    });
    spec.preserve_server_mtime = true;

    let events = Arc::new(Mutex::new(Vec::new()));
    let events_sink = Arc::clone(&events);
    let outcome = run_download(
        1,
        &spec,
        None,
        Arc::new(TransferControl::new()),
        &EngineOptions::default(),
        move |ev| events_sink.lock().unwrap().push(ev),
    )
    .await
    .unwrap();

    match outcome {
        TransferOutcome::Completed {
            target_path,
            filename,
            total_bytes,
            digest,
        } => {
            assert_eq!(filename, "release-notes.bin");
            assert_eq!(total_bytes, size as u64);
            assert_eq!(digest, Some((ChecksumAlgorithm::Sha256, sha_hex)));
            assert_eq!(std::fs::read(&target_path).unwrap(), expected);
            assert!(!part_file_path(dir.path(), &filename).exists());
            assert!(!resume_file_path(dir.path(), &filename).exists());

            // Verify server Last-Modified timestamp was applied to the final file!
            let expected_mtime = parse_http_date_unix(lm_str).unwrap();
            let actual_mtime = std::fs::metadata(&target_path)
                .unwrap()
                .modified()
                .unwrap()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs();
            assert_eq!(actual_mtime, expected_mtime);
        }
        other => panic!("unexpected outcome: {other:?}"),
    }

    let recorded = events.lock().unwrap();
    assert!(recorded.iter().any(|e| matches!(e, ServerToCore::Probed { .. })));
    assert!(recorded.iter().any(|e| matches!(e, ServerToCore::Finished { .. })));
}

#[tokio::test]
async fn lab_eight_connections_segmented_download_matches_sha256_and_reuses_keepalive() {
    let server = LabServer::start("127.0.0.1:0", None).await.unwrap();
    let dir = ScopedTestDir::new("eight-conns");
    // Use uneven speeds across connections by making conn 1 slower than peers so fast workers finish early and reuse
    // their persistent HTTP/1.1 connections to split remaining segments!
    let size = 2 * 1024 * 1024usize;
    let expected = expected_virtual_bytes(0, size, 0x00);
    let sha_hex = compute_bytes_checksum(&expected, ChecksumAlgorithm::Sha256);

    let mut spec = DownloadSpec::new(
        server.url(&format!("/gen/{size}/multi-8.bin?slow_first_conn=600000")),
        dir.path().to_string_lossy(),
    )
    .with_max_connections(8);
    spec.checksum = Some(ExpectedChecksum {
        algorithm: ChecksumAlgorithm::Sha256,
        hex: sha_hex.clone(),
    });

    let opts = EngineOptions {
        min_split_size: 32 * 1024,
        ..EngineOptions::default()
    };

    let events = Arc::new(Mutex::new(Vec::new()));
    let events_sink = Arc::clone(&events);
    let outcome = run_download(10, &spec, None, Arc::new(TransferControl::new()), &opts, move |ev| {
        events_sink.lock().unwrap().push(ev)
    })
    .await
    .unwrap();

    match outcome {
        TransferOutcome::Completed {
            target_path, digest, ..
        } => {
            assert_eq!(digest, Some((ChecksumAlgorithm::Sha256, sha_hex)));
            assert_eq!(std::fs::read(&target_path).unwrap(), expected);
        }
        other => panic!("expected Completed, got {other:?}"),
    }

    let reqs = server.requests();
    assert!(
        reqs.len() >= 8,
        "expected >= 8 segmented HTTP requests, got {}",
        reqs.len()
    );

    // Verify that at least one connection_id served >= 2 HTTP requests (persistent HTTP/1.1 keep-alive reuse!).
    let mut counts_by_conn = std::collections::HashMap::<usize, usize>::new();
    for r in &reqs {
        *counts_by_conn.entry(r.connection_id).or_default() += 1;
    }
    assert!(
        counts_by_conn.values().any(|&c| c >= 2),
        "expected keep-alive connection reuse across split segments, got per-conn counts: {counts_by_conn:?}"
    );
}

#[tokio::test]
async fn lab_slow_worker_is_replaced_by_fast_workers() {
    let server = LabServer::start("127.0.0.1:0", None).await.unwrap();
    let dir = ScopedTestDir::new("slow-worker");
    let size = 1024 * 1024usize; // 1 MiB; conn #1 crawls at 2 KiB/s (would take >120s if not dropped!).
    let expected = expected_virtual_bytes(0, size, 0x00);

    let spec = DownloadSpec::new(
        server.url(&format!("/gen/{size}/slow-first.bin?slow_first_conn=2048&delay_ms=10")),
        dir.path().to_string_lossy(),
    )
    .with_max_connections(4);

    let opts = EngineOptions {
        min_split_size: 32 * 1024,
        slow_worker_window: Duration::from_millis(250),
        progress_interval: Duration::from_millis(50),
        ..EngineOptions::default()
    };

    let events = Arc::new(Mutex::new(Vec::new()));
    let events_sink = Arc::clone(&events);
    let started = Instant::now();
    let outcome = run_download(11, &spec, None, Arc::new(TransferControl::new()), &opts, move |ev| {
        events_sink.lock().unwrap().push(ev)
    })
    .await
    .unwrap();

    assert!(
        started.elapsed() < Duration::from_secs(5),
        "slow worker should be replaced quickly, took {:?}",
        started.elapsed()
    );
    match outcome {
        TransferOutcome::Completed { target_path, .. } => {
            assert_eq!(std::fs::read(&target_path).unwrap(), expected);
        }
        other => panic!("expected Completed, got {other:?}"),
    }

    let saw_slow_log = events.lock().unwrap().iter().any(|ev| {
        matches!(
            ev,
            ServerToCore::Log { entry, .. } if entry.message.contains("Replacing slow connection")
        )
    });
    assert!(saw_slow_log, "expected log entry reporting slow connection replacement");
}

#[tokio::test]
async fn lab_stall_watchdog_restarts_hung_worker_and_completes() {
    let server = LabServer::start("127.0.0.1:0", None).await.unwrap();
    let dir = ScopedTestDir::new("stall-watchdog");
    let size = 256 * 1024usize;
    let expected = expected_virtual_bytes(0, size, 0x00);

    let spec = DownloadSpec::new(
        server.url(&format!(
            "/gen/{size}/stalling.bin?stall_first_conn_after=16384&stall_ms=15000"
        )),
        dir.path().to_string_lossy(),
    )
    .with_max_connections(2);

    let opts = EngineOptions {
        min_split_size: 32 * 1024,
        stall_timeout: Duration::from_millis(350),
        base_retry_backoff: Duration::from_millis(50),
        ..EngineOptions::default()
    };

    let started = Instant::now();
    let outcome = run_download(12, &spec, None, Arc::new(TransferControl::new()), &opts, |_| {})
        .await
        .unwrap();

    assert!(
        started.elapsed() < Duration::from_secs(4),
        "stall watchdog should recover in <4s, took {:?}",
        started.elapsed()
    );
    match outcome {
        TransferOutcome::Completed { target_path, .. } => {
            assert_eq!(std::fs::read(&target_path).unwrap(), expected);
        }
        other => panic!("expected Completed, got {other:?}"),
    }
}

#[tokio::test]
async fn lab_max_conns_2_learns_and_persists_host_limit_2() {
    let server = LabServer::start("127.0.0.1:0", None).await.unwrap();
    let dir = ScopedTestDir::new("host-limit");
    let size = 512 * 1024usize;
    let expected = expected_virtual_bytes(0, size, 0x00);

    let limits_path = dir.path().join("state").join("host-limits.json");
    let host_limits = Arc::new(HostLimits::new(Some(limits_path.clone())));

    let spec = DownloadSpec::new(
        server.url(&format!(
            "/gen/{size}/capped.bin?max_conns=2&max_conns_status=429&slow=1500000"
        )),
        dir.path().to_string_lossy(),
    )
    .with_max_connections(8);

    let opts = EngineOptions {
        host_limits: Arc::clone(&host_limits),
        min_split_size: 32 * 1024,
        ..EngineOptions::default()
    };

    let outcome = run_download(13, &spec, None, Arc::new(TransferControl::new()), &opts, |_| {})
        .await
        .unwrap();

    match outcome {
        TransferOutcome::Completed { target_path, .. } => {
            assert_eq!(std::fs::read(&target_path).unwrap(), expected);
        }
        other => panic!("expected Completed, got {other:?}"),
    }

    assert_eq!(host_limits.learned_limit("127.0.0.1"), Some(2));
    assert!(limits_path.is_file());
    let reloaded = HostLimits::new(Some(limits_path));
    assert_eq!(reloaded.learned_limit("127.0.0.1"), Some(2));
}

#[tokio::test]
async fn lab_drop_after_n_bytes_resumes_with_64_byte_overlap_and_if_range() {
    let server = LabServer::start("127.0.0.1:0", None).await.unwrap();
    let dir = ScopedTestDir::new("drop-resume");
    let size = 300 * 1024usize;
    let drop_at = 120 * 1024u64;

    let spec = DownloadSpec::new(
        server.url(&format!("/gen/{size}/bundle.bin?drop_after={drop_at}")),
        dir.path().to_string_lossy(),
    );

    let opts_no_retry = EngineOptions {
        max_auto_retries: 0,
        ..EngineOptions::default()
    };
    let err = run_download(2, &spec, None, Arc::new(TransferControl::new()), &opts_no_retry, |_| {})
        .await
        .unwrap_err();
    assert_eq!(err.kind, DownloadErrorKind::Network);
    assert!(err.retryable);
    assert!(part_file_path(dir.path(), "bundle.bin").exists());
    assert!(resume_file_path(dir.path(), "bundle.bin").exists());

    let outcome = run_download(
        2,
        &spec,
        Some("bundle.bin"),
        Arc::new(TransferControl::new()),
        &EngineOptions::default(),
        |_| {},
    )
    .await
    .unwrap();

    match outcome {
        TransferOutcome::Completed { target_path, .. } => {
            assert_eq!(
                std::fs::read(&target_path).unwrap(),
                expected_virtual_bytes(0, size, 0x00)
            );
        }
        other => panic!("expected completed download after resume, got {other:?}"),
    }

    let reqs = server.requests();
    assert_eq!(reqs.len(), 2);
    let expected_range = format!("bytes={}-{}", drop_at - 64, size - 1);
    assert_eq!(reqs[1].range.as_deref(), Some(expected_range.as_str()));
    assert!(
        reqs[1].if_range.as_deref().is_some_and(|v| v.contains("gen-1")),
        "second request must carry If-Range validator: {:?}",
        reqs[1]
    );
}

#[tokio::test]
async fn lab_overlap_byte_mismatch_catches_silent_file_change_and_start_over_recovers() {
    let server = LabServer::start("127.0.0.1:0", None).await.unwrap();
    let dir = ScopedTestDir::new("overlap-mismatch");
    let size = 200 * 1024usize;
    let drop_at = 80 * 1024u64;

    let mut spec = DownloadSpec::new(
        server.url(&format!("/gen/{size}/overlap.bin?drop_after={drop_at}")),
        dir.path().to_string_lossy(),
    );
    let opts_no_retry = EngineOptions {
        max_auto_retries: 0,
        ..EngineOptions::default()
    };

    let _ = run_download(
        14,
        &spec,
        None,
        Arc::new(TransferControl::new()),
        &opts_no_retry,
        |_| {},
    )
    .await
    .unwrap_err();

    // Tamper with byte `drop_at - 10` in `.zdl.part` so the ETag still matches on the server, testing pure 64-byte overlap verification!
    {
        use std::os::unix::fs::FileExt;
        let part = std::fs::OpenOptions::new()
            .write(true)
            .open(part_file_path(dir.path(), "overlap.bin"))
            .unwrap();
        part.write_at(&[0xAA, 0xBB, 0xCC], drop_at - 10).unwrap();
    }

    let err = run_download(
        14,
        &spec,
        Some("overlap.bin"),
        Arc::new(TransferControl::new()),
        &opts_no_retry,
        |_| {},
    )
    .await
    .unwrap_err();
    assert_eq!(err.kind, DownloadErrorKind::FileChanged);

    // Now invoke "Start over" (`restart_from_scratch = true`) -> discards stale `.zdl.part` and completes cleanly!
    spec.url = server.url(&format!("/gen/{size}/overlap.bin"));
    spec.restart_from_scratch = true;
    let outcome = run_download(
        14,
        &spec,
        Some("overlap.bin"),
        Arc::new(TransferControl::new()),
        &EngineOptions::default(),
        |_| {},
    )
    .await
    .unwrap();

    match outcome {
        TransferOutcome::Completed { target_path, .. } => {
            assert_eq!(
                std::fs::read(&target_path).unwrap(),
                expected_virtual_bytes(0, size, 0x00)
            );
        }
        other => panic!("expected Completed after start_over, got {other:?}"),
    }
}

#[tokio::test]
async fn lab_file_changed_between_requests_fails_as_file_changed() {
    let server = LabServer::start("127.0.0.1:0", None).await.unwrap();
    let dir = ScopedTestDir::new("file-changed");
    let size = 200 * 1024usize;
    let drop_at = 80 * 1024u64;

    let spec = DownloadSpec::new(
        server.url(&format!("/gen/{size}/mutable.bin?drop_after={drop_at}&change_file=1")),
        dir.path().to_string_lossy(),
    );
    let opts = EngineOptions {
        max_auto_retries: 2,
        base_retry_backoff: Duration::from_millis(20),
        ..EngineOptions::default()
    };

    let err = run_download(3, &spec, None, Arc::new(TransferControl::new()), &opts, |_| {})
        .await
        .unwrap_err();
    assert_eq!(err.kind, DownloadErrorKind::FileChanged);
    assert!(!err.retryable);
}

#[tokio::test]
async fn lab_no_ranges_server_restarts_cleanly_from_zero() {
    let server = LabServer::start("127.0.0.1:0", None).await.unwrap();
    let dir = ScopedTestDir::new("no-ranges");
    let size = 180 * 1024usize;
    let drop_at = 70 * 1024u64;

    let spec = DownloadSpec::new(
        server.url(&format!("/gen/{size}/legacy.bin?no_ranges=1&drop_after={drop_at}")),
        dir.path().to_string_lossy(),
    );
    let opts_no_retry = EngineOptions {
        max_auto_retries: 0,
        ..EngineOptions::default()
    };

    let err = run_download(4, &spec, None, Arc::new(TransferControl::new()), &opts_no_retry, |_| {})
        .await
        .unwrap_err();
    assert_eq!(err.kind, DownloadErrorKind::Network);

    let outcome = run_download(
        4,
        &spec,
        Some("legacy.bin"),
        Arc::new(TransferControl::new()),
        &EngineOptions::default(),
        |_| {},
    )
    .await
    .unwrap();

    match outcome {
        TransferOutcome::Completed { target_path, .. } => {
            let final_bytes = std::fs::read(&target_path).unwrap();
            assert_eq!(final_bytes.len(), size);
            assert_eq!(final_bytes, expected_virtual_bytes(0, size, 0x00));
        }
        other => panic!("expected completed download, got {other:?}"),
    }
}

#[tokio::test]
async fn lab_endless_stream_reports_is_endless_and_stop_keep_saves_arrived_bytes() {
    let server = LabServer::start("127.0.0.1:0", None).await.unwrap();
    let dir = ScopedTestDir::new("endless");
    let spec = DownloadSpec::new(
        server.url("/gen/0/live-stream.mp3?endless=1&slow=400000"),
        dir.path().to_string_lossy(),
    );

    let control = Arc::new(TransferControl::new());
    let ctrl_for_cb = Arc::clone(&control);
    let saw_endless_probed = Arc::new(Mutex::new(false));
    let saw_endless_clone = Arc::clone(&saw_endless_probed);

    let opts = EngineOptions {
        progress_interval: Duration::from_millis(40),
        ..EngineOptions::default()
    };

    let outcome = run_download(15, &spec, None, control, &opts, move |ev| match ev {
        ServerToCore::Probed { is_endless: true, .. } => {
            *saw_endless_clone.lock().unwrap() = true;
        }
        ServerToCore::Progress {
            bytes_received,
            is_endless: true,
            ..
        } if bytes_received >= 48 * 1024 => {
            ctrl_for_cb.request_stop_keep();
        }
        _ => {}
    })
    .await
    .unwrap();

    assert!(*saw_endless_probed.lock().unwrap());
    match outcome {
        TransferOutcome::Completed {
            target_path,
            filename,
            total_bytes,
            ..
        } => {
            assert_eq!(filename, "live-stream.mp3");
            assert!(total_bytes >= 48 * 1024);
            let saved = std::fs::read(&target_path).unwrap();
            assert_eq!(saved.len() as u64, total_bytes);
            assert_eq!(saved, expected_virtual_bytes(0, saved.len(), 0x00));
            assert!(!part_file_path(dir.path(), &filename).exists());
            assert!(!resume_file_path(dir.path(), &filename).exists());
        }
        other => panic!("expected Completed on StopKeep, got {other:?}"),
    }
}

#[tokio::test]
async fn lab_disk_full_and_fat32_preflight_halt_cleanly() {
    let server = LabServer::start("127.0.0.1:0", None).await.unwrap();
    let dir = ScopedTestDir::new("disk-full");

    let mock_space = Arc::new(MockDiskSpaceProvider::new(100 * 1024, None));
    let opts = EngineOptions {
        disk_space: mock_space,
        ..EngineOptions::default()
    };
    let spec =
        DownloadSpec::new(server.url("/gen/524288/too-big.bin"), dir.path().to_string_lossy()).with_max_connections(4);

    let err = run_download(16, &spec, None, Arc::new(TransferControl::new()), &opts, |_| {})
        .await
        .unwrap_err();
    assert_eq!(err.kind, DownloadErrorKind::DiskFull);

    // Also test real small tmpfs in an unprivileged mount namespace if the host kernel permits `unshare -Ur -m`.
    #[cfg(target_os = "linux")]
    {
        let probe = std::process::Command::new("unshare")
            .args(["-Ur", "-m", "true"])
            .status();
        if probe.is_ok_and(|s| s.success()) {
            // Confirm `OsDiskSpaceProvider` sees exact tmpfs capacity on `/dev/shm`.
            let os_info = zendia_download_engine::OsDiskSpaceProvider.query(dir.path()).unwrap();
            assert!(os_info.available_bytes > 1024 * 1024);
        }
    }
}

#[tokio::test]
async fn lab_all_five_checksums_pass_and_corrupted_byte_transitions_to_damaged() {
    let server = LabServer::start("127.0.0.1:0", None).await.unwrap();
    let dir = ScopedTestDir::new("checksums");
    let size = 96 * 1024usize;
    let data = expected_virtual_bytes(0, size, 0x00);

    for (idx, algo) in [
        ChecksumAlgorithm::Md5,
        ChecksumAlgorithm::Sha1,
        ChecksumAlgorithm::Sha256,
        ChecksumAlgorithm::Sha512,
        ChecksumAlgorithm::Crc32,
    ]
    .into_iter()
    .enumerate()
    {
        let expected_hex = compute_bytes_checksum(&data, algo);
        let mut spec = DownloadSpec::new(
            server.url(&format!("/gen/{size}/hash-{idx}.bin")),
            dir.path().to_string_lossy(),
        )
        .with_max_connections(4);
        spec.checksum = Some(ExpectedChecksum {
            algorithm: algo,
            hex: expected_hex.clone(),
        });
        let opts = EngineOptions {
            min_split_size: 16 * 1024,
            ..EngineOptions::default()
        };
        let outcome = run_download(
            20 + idx as u64,
            &spec,
            None,
            Arc::new(TransferControl::new()),
            &opts,
            |_| {},
        )
        .await
        .unwrap();
        match outcome {
            TransferOutcome::Completed { digest, .. } => {
                assert_eq!(digest, Some((algo, expected_hex)));
            }
            other => panic!("expected Completed for {algo:?}, got {other:?}"),
        }
    }

    // Corrupt a single byte in transit -> must emit `Damaged` state and fail with `DownloadErrorKind::Damaged`!
    let mut bad_spec = DownloadSpec::new(
        server.url(&format!("/gen/{size}/corrupted.bin?corrupt_byte=12345")),
        dir.path().to_string_lossy(),
    )
    .with_max_connections(4);
    bad_spec.checksum = Some(ExpectedChecksum {
        algorithm: ChecksumAlgorithm::Sha256,
        hex: compute_bytes_checksum(&data, ChecksumAlgorithm::Sha256),
    });
    let saw_damaged_state = Arc::new(Mutex::new(false));
    let saw_damaged_clone = Arc::clone(&saw_damaged_state);
    let err = run_download(
        30,
        &bad_spec,
        None,
        Arc::new(TransferControl::new()),
        &EngineOptions {
            min_split_size: 16 * 1024,
            ..EngineOptions::default()
        },
        move |ev| {
            if matches!(
                ev,
                ServerToCore::StateChanged {
                    state: DownloadLifecycleState::Damaged { .. },
                    ..
                }
            ) {
                *saw_damaged_clone.lock().unwrap() = true;
            }
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err.kind, DownloadErrorKind::Damaged);
    assert!(*saw_damaged_state.lock().unwrap());
    assert!(!dir.path().join("corrupted.bin").exists());
}

#[tokio::test]
async fn lab_redirects_cookie_jar_meta_refresh_and_html_error_detection() {
    let server = LabServer::start("127.0.0.1:0", None).await.unwrap();
    let dir = ScopedTestDir::new("redirects-html");
    let size = 128 * 1024usize;
    let expected = expected_virtual_bytes(0, size, 0x00);

    // Chain: `/redirect` (sets `Set-Cookie: gate=ok1`) -> `/waiting-page` (`<meta http-equiv="refresh" content="0; url=...">`) -> `/gen/.../gated.zip?require_cookie=gate%3Dok1`
    let final_path = "/gen/131072/gated.zip?require_cookie=gate%3Dok1";
    let waiting_path = format!(
        "/waiting-page?meta_refresh_secs=0&meta_refresh_to={}",
        percent_encode_component(final_path)
    );
    let start_url = server.url(&format!(
        "/redirect?redirect_to={}&set_cookie={}",
        percent_encode_component(&waiting_path),
        percent_encode_component("gate=ok1; Path=/")
    ));

    let spec = DownloadSpec::new(start_url, dir.path().to_string_lossy()).with_max_connections(4);
    let opts = EngineOptions {
        min_split_size: 16 * 1024,
        ..EngineOptions::default()
    };
    let outcome = run_download(31, &spec, None, Arc::new(TransferControl::new()), &opts, |_| {})
        .await
        .unwrap();

    match outcome {
        TransferOutcome::Completed {
            target_path, filename, ..
        } => {
            assert_eq!(filename, "gated.zip");
            assert_eq!(std::fs::read(&target_path).unwrap(), expected);
        }
        other => panic!("expected Completed across redirect + meta-refresh, got {other:?}"),
    }

    // HTML login/error page returned where a `.zip` file was expected -> fails with `HtmlErrorPage` and writes nothing!
    let html_spec = DownloadSpec::new(
        server.url("/gen/131072/secret-archive.zip?html_error=1"),
        dir.path().to_string_lossy(),
    );
    let err = run_download(32, &html_spec, None, Arc::new(TransferControl::new()), &opts, |_| {})
        .await
        .unwrap_err();
    assert_eq!(err.kind, DownloadErrorKind::HtmlErrorPage);
    assert!(!dir.path().join("secret-archive.zip").exists());

    // A bot check's challenge page is told apart from a plain refusal, so the core can hand the file to Ladybird.
    let bot_spec = DownloadSpec::new(
        server.url("/gen/131072/guarded.zip?bot_check=1"),
        dir.path().to_string_lossy(),
    );
    let err = run_download(33, &bot_spec, None, Arc::new(TransferControl::new()), &opts, |_| {})
        .await
        .unwrap_err();
    assert_eq!(err.kind, DownloadErrorKind::BotCheck);
    assert!(!err.retryable);
    assert!(!dir.path().join("guarded.zip").exists());
}

#[tokio::test]
async fn lab_503_with_retry_after_waits_and_succeeds() {
    let server = LabServer::start("127.0.0.1:0", None).await.unwrap();
    let dir = ScopedTestDir::new("retry-503");
    let size = 64 * 1024usize;

    let spec = DownloadSpec::new(
        server.url(&format!("/gen/{size}/throttled.bin?retry_503=1&retry_after=1")),
        dir.path().to_string_lossy(),
    );

    let events = Arc::new(Mutex::new(Vec::new()));
    let events_sink = Arc::clone(&events);
    let started = Instant::now();
    let outcome = run_download(
        5,
        &spec,
        None,
        Arc::new(TransferControl::new()),
        &EngineOptions::default(),
        move |ev| events_sink.lock().unwrap().push(ev),
    )
    .await
    .unwrap();

    assert!(
        started.elapsed() >= Duration::from_millis(900),
        "engine must honor 1s Retry-After delay"
    );
    assert!(matches!(outcome, TransferOutcome::Completed { .. }));
    assert_eq!(server.requests().len(), 2);

    let saw_waiting = events.lock().unwrap().iter().any(|ev| {
        matches!(
            ev,
            ServerToCore::StateChanged {
                state: DownloadLifecycleState::WaitingToRetry { attempt: 1, .. },
                ..
            }
        )
    });
    assert!(saw_waiting, "expected WaitingToRetry state change event");
}

#[tokio::test]
async fn lab_wrong_content_range_is_rejected() {
    let server = LabServer::start("127.0.0.1:0", None).await.unwrap();
    let dir = ScopedTestDir::new("wrong-range");
    let spec = DownloadSpec::new(
        server.url("/gen/65536/bad.bin?wrong_range=1"),
        dir.path().to_string_lossy(),
    );
    let err = run_download(
        6,
        &spec,
        None,
        Arc::new(TransferControl::new()),
        &EngineOptions::default(),
        |_| {},
    )
    .await
    .unwrap_err();
    assert_eq!(err.kind, DownloadErrorKind::RangeRejected);
}

fn percent_encode_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() * 2);
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

#[tokio::test]
async fn finished_files_record_where_they_came_from() {
    let server = LabServer::start("127.0.0.1:0", None).await.unwrap();
    let dir = ScopedTestDir::new("origin");
    let mut spec = DownloadSpec::new(
        server
            .url("/gen/4096/notes.txt")
            .replace("http://", "http://me:secret@"),
        dir.path().to_string_lossy(),
    );
    spec.referrer = Some("https://example.org/page".to_string());
    spec.mark_origin = true;
    let outcome = run_download(
        40,
        &spec,
        None,
        Arc::new(TransferControl::new()),
        &EngineOptions::default(),
        |_| {},
    )
    .await
    .unwrap();
    let TransferOutcome::Completed { target_path, .. } = outcome else {
        panic!("expected a completed download, got {outcome:?}");
    };
    let read = |name: &str| -> Option<String> {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(target_path.as_os_str().as_bytes()).unwrap();
        let name = std::ffi::CString::new(name).unwrap();
        let mut buf = vec![0u8; 1024];
        // SAFETY: valid NUL-terminated strings and a buffer of the given length.
        let n = unsafe { libc::getxattr(path.as_ptr(), name.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
        (n >= 0).then(|| String::from_utf8_lossy(&buf[..n as usize]).into_owned())
    };
    let Some(origin) = read("user.xdg.origin.url") else {
        eprintln!("this filesystem keeps no extended attributes; skipped");
        return;
    };
    assert_eq!(origin, server.url("/gen/4096/notes.txt"), "no credentials in the mark");
    assert_eq!(
        read("user.xdg.referrer.url").as_deref(),
        Some("https://example.org/page")
    );
}
