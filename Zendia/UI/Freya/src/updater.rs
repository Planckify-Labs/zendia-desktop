/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Live application updater driver for `UI/Freya`.
//!
//! Connects [`LinuxUpdateBackend`](zendia_browser_core::updater::LinuxUpdateBackend) (plus HTTPS transport via
//! `zendia-site-security`) to [`StubBackend`], runs the periodic 12-hour check scheduler (30 s first check delay,
//! matching old Zendia / Firefox 160), drives manual checks/downloads/restarts on background threads, and hands off
//! the [`RelaunchSpec`] to `main.rs` so the process exits cleanly, waits for Hub teardown, and `exec`s the newly
//! installed version with session restoration enabled.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zendia_browser_core::stub::StubBackend;
use zendia_browser_core::updater::{
    CHECKING_MIN_DISPLAY_MS, FIRST_CHECK_DELAY_SECS, LinuxUpdateBackend, RelaunchSpec, UpdateBackend,
    update_check_interval_secs,
};

static LIVE_UPDATER_ACTIVE: AtomicBool = AtomicBool::new(false);
static CHECK_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
static DOWNLOAD_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
static RESTART_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
static PENDING_RELAUNCH: Mutex<Option<RelaunchSpec>> = Mutex::new(None);
static RELAUNCH_ARGS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Whether the live updater driver has been initialized (false in `zendia-gallery` and standalone unit tests).
pub fn has_live_updater() -> bool {
    LIVE_UPDATER_ACTIVE.load(Ordering::Relaxed)
}

/// Records the CLI arguments that should be forwarded when relaunching into an updated version (for example
/// `--profile-path <dir> --skip-profile-picker`).
pub fn set_relaunch_args(args: Vec<String>) {
    *RELAUNCH_ARGS.lock().unwrap_or_else(|e| e.into_inner()) = args;
}

/// The arguments that open this browser again with the profile it has.
pub fn current_relaunch_args() -> Vec<String> {
    RELAUNCH_ARGS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Takes any pending [`RelaunchSpec`] queued by an update restart so `main.rs` can exec the updated binary after
/// Freya and Hub have exited cleanly.
pub fn take_pending_relaunch() -> Option<RelaunchSpec> {
    PENDING_RELAUNCH.lock().unwrap_or_else(|e| e.into_inner()).take()
}

fn https_fetch_bytes(url: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    let response = zendia_site_security::fetch::fetch(url, max_bytes)?;
    Ok(response.bytes)
}

/// Attaches the platform updater backend, evaluates the post-update `"Update Complete!"` sidebar notification, and
/// starts the background update-check scheduler (only when a feed URL is configured and updates are allowed).
pub fn start_updater(core: Arc<StubBackend>) {
    LIVE_UPDATER_ACTIVE.store(true, Ordering::Relaxed);

    let backend: Arc<dyn UpdateBackend> = Arc::new(LinuxUpdateBackend::from_env(Some(Arc::new(https_fetch_bytes))));
    let should_schedule =
        backend.feed_url().is_some() && !backend.is_disabled_by_policy() && !backend.install_kind().is_managed_by_os();

    core.attach_update_backend(Arc::clone(&backend));
    core.attach_update_restart_hook(Arc::new(|spec| {
        *PENDING_RELAUNCH.lock().unwrap_or_else(|e| e.into_inner()) = Some(spec);
    }));

    if let Some(profile_dir) = zendia_browser_core::profiles::active_profile_dir() {
        let simulated_prev = std::env::var("ZENDIA_SIMULATE_UPDATED_FROM")
            .ok()
            .filter(|v| !v.trim().is_empty());
        core.check_post_update_notification_for_profile(&profile_dir, simulated_prev.as_deref());
    }

    if !should_schedule {
        return;
    }

    let first_delay_ms = std::env::var("ZENDIA_UPDATE_FIRST_DELAY_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(FIRST_CHECK_DELAY_SECS * 1000);
    let interval_secs = update_check_interval_secs();

    let _ = std::thread::Builder::new()
        .name("zendia-update-scheduler".to_string())
        .spawn(move || {
            std::thread::sleep(Duration::from_millis(first_delay_ms));
            loop {
                run_check_worker(Arc::clone(&core), false);
                std::thread::sleep(Duration::from_secs(interval_secs));
            }
        });
}

/// Triggers a user-initiated update check on a background thread (enforcing `zen-about.js`'s 1500 ms floor).
pub fn trigger_check(core: Arc<StubBackend>) {
    let _ = std::thread::Builder::new()
        .name("zendia-update-check".to_string())
        .spawn(move || {
            run_check_worker(core, true);
        });
}

fn run_check_worker(core: Arc<StubBackend>, user_initiated: bool) {
    if CHECK_IN_FLIGHT.swap(true, Ordering::AcqRel) {
        return;
    }
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            CHECK_IN_FLIGHT.store(false, Ordering::Release);
        }
    }
    let _guard = Guard;

    let floor = user_initiated.then(|| {
        let ms = std::env::var("ZENDIA_UPDATE_CHECK_MIN_MS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(CHECKING_MIN_DISPLAY_MS);
        Duration::from_millis(ms)
    });

    let should_auto_download = core.run_update_check_sync_with_floor(user_initiated, floor);
    if should_auto_download {
        run_download_worker(core);
    }
}

/// Downloads, verifies (SHA-256), and stages the available release on a background thread.
pub fn trigger_download(core: Arc<StubBackend>) {
    let _ = std::thread::Builder::new()
        .name("zendia-update-download".to_string())
        .spawn(move || {
            run_download_worker(core);
        });
}

fn run_download_worker(core: Arc<StubBackend>) {
    if DOWNLOAD_IN_FLIGHT.swap(true, Ordering::AcqRel) {
        return;
    }
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            DOWNLOAD_IN_FLIGHT.store(false, Ordering::Release);
        }
    }
    let _guard = Guard;

    if let Err(err) = core.run_update_download_sync() {
        eprintln!("zendia: update download/stage failed: {err}");
    }
}

/// Applies the prepared update atomically and initiates a clean session-preserving restart.
pub fn trigger_restart(core: Arc<StubBackend>) {
    if RESTART_IN_FLIGHT.swap(true, Ordering::AcqRel) {
        return;
    }
    let args = current_relaunch_args();
    let _ = std::thread::Builder::new()
        .name("zendia-update-restart".to_string())
        .spawn(move || {
            if let Err(err) = core.apply_prepared_update_and_restart(&args) {
                eprintln!("zendia: update apply failed: {err}");
                RESTART_IN_FLIGHT.store(false, Ordering::Release);
            }
        });
}
