/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Widevine CDM download, update, Hub synchronization, and `widevine.access` embedder driver.
//!
//! Fetches Google's published Widevine CDM via the official Omaha v3 JSON endpoint (or `ZENDIA_WIDEVINE_UPDATE_URL`
//! for tests), verifies SHA-256, unpacks CRX3/ZIP into `<profile>/widevine/<version>/`, pushes the binary path to
//! Ladybird's Hub (`zendia_set_widevine_cdm`), and drives tab-level `Installing` / `EnableDrm` / `Crashed` bars.

use crate::hub;
use crate::hub_adapter::web_apis::send_page_request_answer;
use hub_protocol::ipc_types::hub_server::messages as server;
use libipc_rust::wire::{ByteString, Utf8String};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use zendia_browser_core::BrowserCore;
use zendia_browser_core::commands::Command;
use zendia_browser_core::drm::{
    DrmBarKind, OmahaCheckResult, WIDEVINE_MAX_ARCHIVE_BYTES, WidevineActivation, WidevineCapabilities,
    WidevineInstallStatus, WidevineState, access_denied_json, find_installed_cdm_in_root,
    install_cdm_archive_into_root, load_widevine_state, needs_auto_update_check, now_epoch_secs, omaha_request_body,
    parse_omaha_response, parse_widevine_manifest, shared_widevine_root_dir, widevine_update_url,
};
use zendia_browser_core::model::TabId;
use zendia_browser_core::stub::StubBackend;

static WIDEVINE_LIVE_ACTIVE: AtomicBool = AtomicBool::new(false);
static INSTALL_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

struct PendingAccessWaiter {
    tab_id: TabId,
    view_id: u64,
    answer_id: u64,
    is_private: bool,
}

fn pending_waiters() -> &'static Mutex<Vec<PendingAccessWaiter>> {
    static WAITERS: OnceLock<Mutex<Vec<PendingAccessWaiter>>> = OnceLock::new();
    WAITERS.get_or_init(Default::default)
}

fn reload_after_install_tabs() -> &'static Mutex<HashSet<TabId>> {
    static TABS: OnceLock<Mutex<HashSet<TabId>>> = OnceLock::new();
    TABS.get_or_init(Default::default)
}

fn active_profile_dir() -> PathBuf {
    zendia_browser_core::profiles::active_profile_dir().unwrap_or_else(|| {
        let base = std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("LOCALAPPDATA")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
            })
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .unwrap_or_else(std::env::temp_dir);
        base.join("zendia")
    })
}

/// Loads persisted Widevine metadata from the active profile, pushes ready CDM config to Hub, and starts the
/// background 24-hour update scheduler (matching old Zendia / Firefox's GMP manager).
pub fn start_widevine(core: Arc<StubBackend>) {
    WIDEVINE_LIVE_ACTIVE.store(true, Ordering::Release);
    if !cfg!(feature = "widevine") {
        let state = WidevineState {
            compiled_in: false,
            ..WidevineState::default()
        };
        core.feed_widevine_state(state);
        sync_cdm_to_hub(&core);
        return;
    }

    let profile_dir = active_profile_dir();
    let shared_root = shared_widevine_root_dir();
    let mut state = load_widevine_state(&profile_dir);

    // Reuse an already-downloaded Widevine CDM from the shared per-user cache (`$XDG_DATA_HOME/zendia/widevine`) so
    // creating new profiles does not re-download the ~15 MB CDM binary.
    if state.cdm_path.is_none()
        && let Some((installed, mtime_secs)) = find_installed_cdm_in_root(&shared_root)
    {
        state.installed_version = Some(installed.version);
        state.cdm_path = Some(installed.cdm_path.to_string_lossy().into_owned());
        state.capabilities = Some(installed.capabilities);
        state.status = WidevineInstallStatus::Installed;
        if state.last_updated_epoch_secs.is_none() {
            state.last_updated_epoch_secs = mtime_secs.or_else(|| Some(now_epoch_secs()));
        }
    }

    // Optional override for local development or automated tests pointing directly at a libwidevinecdm.so.
    if let Ok(override_path) = std::env::var("ZENDIA_WIDEVINE_CDM_PATH") {
        let trimmed = override_path.trim();
        if !trimmed.is_empty() && Path::new(trimmed).is_file() {
            let path = PathBuf::from(trimmed);
            let caps = path
                .parent()
                .and_then(|p| p.parent())
                .and_then(|p| p.parent())
                .map(|root| root.join("manifest.json"))
                .filter(|m| m.is_file())
                .or_else(|| path.parent().map(|p| p.join("manifest.json")).filter(|m| m.is_file()))
                .and_then(|m| std::fs::read(m).ok())
                .and_then(|bytes| parse_widevine_manifest(&bytes, "local").ok())
                .unwrap_or_else(|| WidevineCapabilities {
                    version: "local".to_string(),
                    ..WidevineCapabilities::default()
                });
            state.installed_version = Some(caps.version.clone());
            state.cdm_path = Some(trimmed.to_string());
            state.capabilities = Some(caps);
            state.status = WidevineInstallStatus::Installed;
            if state.last_updated_epoch_secs.is_none() {
                state.last_updated_epoch_secs = Some(now_epoch_secs());
            }
        }
    }

    let has_cdm_now = state.cdm_path.is_some();
    core.feed_widevine_state(state);
    sync_cdm_to_hub(&core);

    // Pre-fetch almost immediately (1 s) on first launch when no CDM is installed yet so users finish onboarding or
    // browse a few seconds without ever seeing the "Installing" bar on Spotify; keep 15 s for routine 24 h update checks.
    let default_delay_ms = if has_cdm_now { 15_000 } else { 1_000 };
    let startup_delay_ms = std::env::var("ZENDIA_WIDEVINE_STARTUP_DELAY_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(default_delay_ms);

    let _ = std::thread::Builder::new()
        .name("zendia-widevine-scheduler".to_string())
        .spawn(move || {
            if startup_delay_ms > 0 {
                std::thread::sleep(Duration::from_millis(startup_delay_ms));
            }
            loop {
                let wv = core.widevine_state();
                let missing_cdm = wv.cdm_path.is_none() && wv.activation == WidevineActivation::AlwaysActivate;
                if core.drm_enabled() && (missing_cdm || needs_auto_update_check(&wv, now_epoch_secs())) {
                    run_install_or_update(&core, false);
                }
                std::thread::sleep(Duration::from_secs(3600));
            }
        });
}

/// Pushes the active Widevine CDM path & capabilities to Hub (or clears it when DRM or Widevine is disabled).
pub fn sync_cdm_to_hub(core: &StubBackend) {
    if !WIDEVINE_LIVE_ACTIVE.load(Ordering::Acquire) {
        return;
    }
    let enabled = core.drm_enabled();
    let wv = core.widevine_state();
    if enabled
        && wv.is_ready()
        && let Some(cdm_path) = wv.cdm_path.as_deref()
    {
        let version = wv.installed_version.as_deref().unwrap_or("");
        let caps_json = wv.capabilities_json();
        hub::connection().post_or_log(server::ZendiaSetWidevineCdm {
            cdm_path: Some(ByteString(cdm_path.as_bytes().to_vec())),
            version: Utf8String::from(version),
            capabilities_json: Utf8String::from(caps_json.as_str()),
        });
        return;
    }
    hub::connection().post_or_log(server::ZendiaSetWidevineCdm {
        cdm_path: None,
        version: Utf8String::from(""),
        capabilities_json: Utf8String::from("{}"),
    });
}

/// Handles a page's `widevine.access` embedder request from `requestMediaKeySystemAccess("com.widevine.alpha")`.
///
/// Returns `Some(answer_json)` when it can be answered immediately, or `None` when a background CDM download is
/// started (showing the tab's `Installing` bar and answering once installation completes).
pub fn on_widevine_access_request(
    core: Arc<StubBackend>,
    tab_id: TabId,
    view_id: u64,
    answer_id: u64,
    details_json: &str,
) -> Option<String> {
    if !cfg!(feature = "widevine") {
        return Some(access_denied_json("Widevine is not enabled in this build"));
    }

    let is_private = serde_json::from_str::<serde_json::Value>(details_json)
        .ok()
        .and_then(|v| v.get("isPrivate").and_then(serde_json::Value::as_bool))
        .unwrap_or(false);

    let wv = core.widevine_state();
    if !core.drm_enabled() || wv.activation == WidevineActivation::NeverActivate {
        core.feed_drm_bar(tab_id, Some(DrmBarKind::EnableDrm));
        return Some(access_denied_json("DRM playback is disabled"));
    }

    if wv.is_ready() {
        // Never show a "Playing DRM content" doorhanger (matches old Zendia's Zen patch).
        sync_cdm_to_hub(&core);
        return Some(wv.access_allowed_json(is_private));
    }

    // DRM is enabled, Widevine is set to Always Activate, and the CDM isn't installed yet:
    // show the Installing bar on this tab, queue the request, and download in the background.
    core.feed_drm_bar(tab_id, Some(DrmBarKind::Installing));
    pending_waiters()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(PendingAccessWaiter {
            tab_id,
            view_id,
            answer_id,
            is_private,
        });

    // Re-check after queuing in case an in-flight install finished right before we pushed the waiter.
    let wv_after = core.widevine_state();
    if wv_after.is_ready() {
        sync_cdm_to_hub(&core);
        finish_waiters_success(&core, &wv_after);
        return None;
    }

    trigger_install_or_update(core, false);
    None
}

/// Drops any pending `widevine.access` callbacks for a view whose document navigated away or closed.
pub fn on_view_gone(view_id: u64) {
    pending_waiters()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|w| w.view_id != view_id);
}

/// Shows the tab's Widevine crash notification bar when `ladybird-cdm` exits unexpectedly.
pub fn on_widevine_crashed(core: &StubBackend, tab_id: TabId, version: String) {
    let resolved_version = if version.is_empty() {
        core.widevine_state().installed_version.unwrap_or_default()
    } else {
        version
    };
    core.feed_drm_bar(
        tab_id,
        Some(DrmBarKind::Crashed {
            version: resolved_version,
        }),
    );
}

/// Handles the user clicking **Enable DRM** on a tab's notification bar: syncs Hub and reloads the tab once the CDM
/// is installed (or downloads it first while showing the Installing bar).
pub fn on_enable_from_bar(core: Arc<StubBackend>, tab_id: TabId) {
    if !cfg!(feature = "widevine") {
        return;
    }
    let wv = core.widevine_state();
    if wv.is_ready() {
        sync_cdm_to_hub(&core);
        let _ = core.invoke(Command::NavigationReload {
            tab_id: Some(tab_id),
            bypass_cache: false,
        });
        return;
    }

    core.feed_drm_bar(tab_id, Some(DrmBarKind::Installing));
    reload_after_install_tabs()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(tab_id);
    trigger_install_or_update(core, false);
}

/// Triggers a manual "Check for updates" from Settings → Extensions.
pub fn trigger_manual_check(core: Arc<StubBackend>) {
    if !cfg!(feature = "widevine") {
        return;
    }
    trigger_install_or_update(core, true);
}

fn trigger_install_or_update(core: Arc<StubBackend>, user_initiated: bool) {
    let _ = std::thread::Builder::new()
        .name("zendia-widevine-update".to_string())
        .spawn(move || {
            run_install_or_update(&core, user_initiated);
        });
}

fn run_install_or_update(core: &Arc<StubBackend>, user_initiated: bool) {
    if INSTALL_IN_FLIGHT.swap(true, Ordering::AcqRel) {
        return;
    }
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            INSTALL_IN_FLIGHT.store(false, Ordering::Release);
        }
    }
    let _guard = Guard;

    let mut state = core.widevine_state();
    let had_cdm = state.cdm_path.as_deref().map(Path::new).is_some_and(Path::is_file);
    let current_version = if had_cdm { state.installed_version.clone() } else { None };

    state.status = if had_cdm {
        WidevineInstallStatus::Checking
    } else {
        WidevineInstallStatus::Downloading
    };
    core.feed_widevine_state(state.clone());

    let result = fetch_and_install_widevine(
        &shared_widevine_root_dir(),
        current_version.as_deref(),
        core,
        &mut state,
    );

    let now = now_epoch_secs();
    state.last_checked_epoch_secs = Some(now);

    let mut last_error: Option<String> = None;
    match result {
        Ok(InstallOutcome::Installed {
            version,
            cdm_path,
            capabilities,
        }) => {
            log_widevine_diagnostic(&format!("installed Widevine CDM {version} at {}", cdm_path.display()));
            state.installed_version = Some(version.clone());
            state.cdm_path = Some(cdm_path.to_string_lossy().into_owned());
            state.capabilities = Some(capabilities);
            state.last_updated_epoch_secs = Some(now);
            state.status = WidevineInstallStatus::Installed;
            core.feed_widevine_state(state.clone());
            sync_cdm_to_hub(core);
            finish_waiters_success(core, &state);
            if user_initiated {
                let _ = core.invoke(Command::ToastShow {
                    message: format!("Widevine CDM {version} installed"),
                    timeout_ms: Some(3000),
                    action_label: None,
                    action_command: None,
                });
            }
        }
        Ok(InstallOutcome::UpToDate) => {
            state.status = if had_cdm {
                WidevineInstallStatus::Installed
            } else {
                WidevineInstallStatus::NotInstalled
            };
            core.feed_widevine_state(state.clone());
            if had_cdm {
                sync_cdm_to_hub(core);
                finish_waiters_success(core, &state);
            } else {
                let msg = "Widevine CDM update server reported no package available";
                log_widevine_diagnostic(msg);
                last_error = Some(msg.to_string());
                finish_waiters_error(core, msg);
            }
            if user_initiated {
                let _ = core.invoke(Command::ToastShow {
                    message: "Widevine CDM is up to date".to_string(),
                    timeout_ms: Some(2600),
                    action_label: None,
                    action_command: None,
                });
            }
        }
        Err(err) => {
            eprintln!("zendia: Widevine CDM update/install failed: {err}");
            log_widevine_diagnostic(&format!("Widevine CDM update/install failed: {err}"));
            state.status = if had_cdm {
                // Keep existing working CDM if a background update check failed.
                WidevineInstallStatus::Installed
            } else {
                WidevineInstallStatus::Error(err.clone())
            };
            core.feed_widevine_state(state.clone());
            if had_cdm {
                finish_waiters_success(core, &state);
            } else {
                last_error = Some(err.clone());
                finish_waiters_error(core, &err);
            }
            if user_initiated {
                let _ = core.invoke(Command::ToastShow {
                    message: format!("Widevine update failed: {err}"),
                    timeout_ms: Some(4000),
                    action_label: None,
                    action_command: None,
                });
            }
        }
    }

    // Release in-flight guard and drain any waiters that raced in right before the guard was cleared.
    drop(_guard);
    if state.is_ready() {
        finish_waiters_success(core, &state);
    } else if let Some(err) = last_error {
        finish_waiters_error(core, &err);
    }
}

fn log_widevine_diagnostic(message: &str) {
    #[cfg(target_os = "windows")]
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        use std::io::Write;
        let log_dir = PathBuf::from(local).join("Zendia");
        let _ = std::fs::create_dir_all(&log_dir);
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_dir.join("widevine.log"))
        {
            let _ = writeln!(f, "[{}] {message}", now_epoch_secs());
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = message;
}

enum InstallOutcome {
    Installed {
        version: String,
        cdm_path: PathBuf,
        capabilities: WidevineCapabilities,
    },
    UpToDate,
}

fn fetch_and_install_widevine(
    shared_root_dir: &Path,
    current_version: Option<&str>,
    core: &Arc<StubBackend>,
    state: &mut WidevineState,
) -> Result<InstallOutcome, String> {
    let endpoint = widevine_update_url();
    let req_body = omaha_request_body(current_version);
    let response =
        zendia_site_security::fetch::post_json(&endpoint, req_body.as_bytes(), 1024 * 1024, Duration::from_secs(20))
            .map_err(|e| format!("Omaha request to {endpoint} failed: {e}"))?;

    let package = match parse_omaha_response(&response.bytes)? {
        OmahaCheckResult::UpToDate => return Ok(InstallOutcome::UpToDate),
        OmahaCheckResult::UpdateAvailable(pkg) => pkg,
    };

    if current_version == Some(package.version.as_str()) {
        return Ok(InstallOutcome::UpToDate);
    }

    state.status = WidevineInstallStatus::Downloading;
    core.feed_widevine_state(state.clone());

    let mut last_err = String::from("no download URLs");
    let mut downloaded: Option<Vec<u8>> = None;
    for url in &package.urls {
        match zendia_site_security::fetch::fetch_with_timeout(url, WIDEVINE_MAX_ARCHIVE_BYTES, Duration::from_secs(60))
        {
            Ok(fetched) => {
                downloaded = Some(fetched.bytes);
                break;
            }
            Err(err) => {
                last_err = format!("GET {url}: {err}");
            }
        }
    }

    let archive_bytes = downloaded.ok_or(last_err)?;
    let installed = install_cdm_archive_into_root(
        shared_root_dir,
        &package.version,
        &archive_bytes,
        Some(&package.sha256_hex),
    )?;

    Ok(InstallOutcome::Installed {
        version: installed.version,
        cdm_path: installed.cdm_path,
        capabilities: installed.capabilities,
    })
}

fn finish_waiters_success(core: &Arc<StubBackend>, state: &WidevineState) {
    let waiters: Vec<PendingAccessWaiter> = {
        let mut guard = pending_waiters().lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *guard)
    };
    let mut cleared_tabs = HashSet::new();
    for waiter in waiters {
        if cleared_tabs.insert(waiter.tab_id) {
            core.feed_drm_bar(waiter.tab_id, None);
        }
        let answer = state.access_allowed_json(waiter.is_private);
        send_page_request_answer(waiter.view_id, waiter.answer_id, &answer);
    }

    let reload_tabs: Vec<TabId> = {
        let mut guard = reload_after_install_tabs().lock().unwrap_or_else(|e| e.into_inner());
        guard.drain().collect()
    };
    for tab_id in reload_tabs {
        core.feed_drm_bar(tab_id, None);
        let _ = core.invoke(Command::NavigationReload {
            tab_id: Some(tab_id),
            bypass_cache: false,
        });
    }
}

fn finish_waiters_error(core: &Arc<StubBackend>, err: &str) {
    let waiters: Vec<PendingAccessWaiter> = {
        let mut guard = pending_waiters().lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *guard)
    };
    let answer = access_denied_json(err);
    let mut cleared_tabs = HashSet::new();
    for waiter in waiters {
        if cleared_tabs.insert(waiter.tab_id) {
            core.feed_drm_bar(waiter.tab_id, None);
        }
        send_page_request_answer(waiter.view_id, waiter.answer_id, &answer);
    }

    let reload_tabs: Vec<TabId> = {
        let mut guard = reload_after_install_tabs().lock().unwrap_or_else(|e| e.into_inner());
        guard.drain().collect()
    };
    for tab_id in reload_tabs {
        core.feed_drm_bar(tab_id, None);
    }
}
