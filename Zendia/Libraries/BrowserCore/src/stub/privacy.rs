/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Core handling for Settings → Privacy & Security, the Clear Recent History / Clear Data / Clear on Shutdown
//! dialogs, Clear on Exit (with cookie exceptions and crash-safe pending retry), engine settings synchronization
//! (`dnsSettings`, `globalPrivacyControl`, `contentBlockerEnabled`, `contentBlockerEnabledForSite`), and HTTPS-Only
//! Mode URL upgrades.

use super::StubBackend;
use crate::commands::{Command, CommandError, CommandResult};
use crate::events::{Event, ViewRequest};
use crate::model::{DownloadStatus, HistoryEntry};
use crate::privacy::{
    BrowsingDataSizes, ClearDataDialogMode, ClearDataSelection, ClearTimeSpan, CookieException, CookieExceptionPolicy,
    EngineDnsSettings, EnginePrivacySnapshot, HistoryMode, PendingClearOnExit, engine_dns_for_doh,
    host_matches_exception, load_system_certificates, maybe_upgrade_https_only_url, normalize_site_host,
    pending_clear_on_exit_path, remove_pending_clear_on_exit, save_pending_clear_on_exit, take_pending_clear_on_exit,
};
use crate::site_info::{PermissionState, SitePermissionKind};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_PRIVACY_REQUEST_ID: AtomicU64 = AtomicU64::new(1);

fn next_request_id() -> u64 {
    NEXT_PRIVACY_REQUEST_ID.fetch_add(1, Ordering::Relaxed)
}

fn now_unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn is_inactive_download(status: &DownloadStatus) -> bool {
    matches!(
        status,
        DownloadStatus::Completed
            | DownloadStatus::Cancelled
            | DownloadStatus::Failed { .. }
            | DownloadStatus::Damaged { .. }
    )
}

impl StubBackend {
    pub(super) fn publish_privacy_state(&self) {
        let state = {
            let guard = self.state.lock().unwrap_or_else(|error| error.into_inner());
            guard.model.privacy.clone()
        };
        self.bus.publish(Event::PrivacyStateChanged { state: Box::new(state) });
    }

    /// Applies HTTPS-Only Mode upgrading to a browser-initiated top-level URL when active for the tab/window context.
    pub fn apply_https_only_upgrade(&self, url: &str, is_private: bool) -> String {
        let (mode, exceptions) = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            (
                state.model.settings.https_only_mode,
                state.model.settings.https_only_exceptions.clone(),
            )
        };
        maybe_upgrade_https_only_url(url, mode, is_private, &exceptions).unwrap_or_else(|| url.to_string())
    }

    /// Whether new visits should be recorded according to the user's History mode (`NeverRemember` or `Custom`).
    pub(crate) fn should_record_history(&self) -> bool {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        match state.model.settings.history_mode {
            HistoryMode::Remember => true,
            HistoryMode::NeverRemember => false,
            HistoryMode::Custom => state.model.settings.remember_browsing_history,
        }
    }

    /// Mirrors engine-owned privacy settings (`globalPrivacyControl`, `contentBlockers`, `dnsSettings`) parsed from
    /// Hub's `zendia_engine_settings` or `SettingsChanged`.
    pub fn feed_engine_privacy_snapshot(&self, snapshot: EnginePrivacySnapshot) {
        let (privacy_state, settings_changed, hosts_changed) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.privacy.engine_loaded = true;
            state.model.privacy.global_privacy_control = snapshot.global_privacy_control;
            state.model.privacy.content_blocker_enabled = snapshot.content_blocker_enabled;
            state.model.privacy.content_blocker_disabled_sites = snapshot.content_blocker_disabled_sites.clone();
            let next_hosts: std::collections::BTreeSet<String> =
                snapshot.content_blocker_disabled_sites.iter().cloned().collect();
            let hosts_changed = if state.model.content_blocker_disabled_hosts != next_hosts {
                state.model.content_blocker_disabled_hosts = next_hosts;
                Some(snapshot.content_blocker_disabled_sites.clone())
            } else {
                None
            };
            state.model.privacy.dns = snapshot.dns.clone();

            // Keep BrowserSettings mirror aligned when the engine changes (e.g. from about:settings).
            let mut changed = false;
            if state.model.settings.global_privacy_control != snapshot.global_privacy_control {
                state.model.settings.global_privacy_control = snapshot.global_privacy_control;
                changed = true;
            }
            if snapshot.dns.custom {
                if !state.model.settings.doh_mode.uses_provider_picker() {
                    state.model.settings.doh_mode = crate::privacy::DohMode::Increased;
                    changed = true;
                }
                let matched = crate::privacy::DohProvider::from_engine_server(&snapshot.dns.server);
                if state.model.settings.doh_provider != matched {
                    state.model.settings.doh_provider = matched;
                    changed = true;
                }
                if matched == crate::privacy::DohProvider::Custom && !snapshot.dns.server.is_empty() {
                    let endpoint = if snapshot.dns.port == snapshot.dns.dns_type.default_port() {
                        snapshot.dns.server.clone()
                    } else {
                        format!("{}:{}", snapshot.dns.server, snapshot.dns.port)
                    };
                    if state.model.settings.doh_custom_uri != endpoint {
                        state.model.settings.doh_custom_uri = endpoint;
                        changed = true;
                    }
                    if state.model.settings.doh_custom_type != snapshot.dns.dns_type {
                        state.model.settings.doh_custom_type = snapshot.dns.dns_type;
                        changed = true;
                    }
                }
                if state.model.settings.doh_dnssec != snapshot.dns.dnssec {
                    state.model.settings.doh_dnssec = snapshot.dns.dnssec;
                    changed = true;
                }
            }
            (
                state.model.privacy.clone(),
                changed.then(|| state.model.settings.clone()),
                hosts_changed,
            )
        };
        self.bus.publish(Event::PrivacyStateChanged {
            state: Box::new(privacy_state),
        });
        if let Some(hosts) = hosts_changed {
            self.bus.publish(Event::ContentBlockerExceptionsChanged { hosts });
        }
        if let Some(settings) = settings_changed {
            self.bus.publish(Event::BrowserSettingsChanged { settings });
        }
    }

    /// Pushes Zendia's saved startup privacy defaults/choices (`global_privacy_control`, `block_popups`, and custom
    /// DoH if configured) to the attached engine so the engine matches the profile on first launch.
    pub fn sync_startup_privacy_settings_to_engine(&self) {
        let Some(source) = self.current_tab_source() else {
            return;
        };
        let (gpc, block_popups, doh_mode, doh_provider, doh_custom_uri, doh_custom_type, doh_dnssec) = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let s = &state.model.settings;
            (
                s.global_privacy_control,
                s.block_popups,
                s.doh_mode,
                s.doh_provider,
                s.doh_custom_uri.clone(),
                s.doh_custom_type,
                s.doh_dnssec,
            )
        };
        let _ = source.set_engine_setting("globalPrivacyControl", if gpc { "true" } else { "false" });
        let _ = source.set_blocks_pop_ups(block_popups);
        if doh_mode.uses_provider_picker()
            && let Ok(dns) = engine_dns_for_doh(doh_mode, doh_provider, &doh_custom_uri, doh_custom_type, doh_dnssec)
        {
            let _ = source.set_engine_setting("dnsSettings", &dns.to_engine_json().to_string());
        }
        // NB: How much the browser stores isn't asked here. Only the Privacy settings show it, which ask when they
        //     open, and the engine has to read all of it to answer: gigabytes, from a disk that is busy with the start.
        self.pull_engine_privacy_snapshot(source.as_ref());
    }

    /// Receives an asynchronous browsing data disk-usage estimate from Hub (`ZendiaBrowsingDataEstimated`).
    pub fn feed_browsing_data_estimate(&self, request_id: u64, sizes: BrowsingDataSizes) {
        let privacy_state = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let p = &mut state.model.privacy;
            // Always refresh the total disk usage figure (every estimate carries totalCacheSize + totalSiteDataSize).
            p.total_sizes = Some(sizes);
            if p.total_estimate_request_id == Some(request_id) {
                p.estimating_total = false;
                p.total_estimate_request_id = None;
            }
            if p.clear_dialog.estimate_request_id == Some(request_id) {
                p.clear_dialog.sizes = Some(sizes);
                p.clear_dialog.estimating = false;
                p.clear_dialog.estimate_request_id = None;
            }
            p.clone()
        };
        self.bus.publish(Event::PrivacyStateChanged {
            state: Box::new(privacy_state),
        });
    }

    /// Receives completion of an asynchronous engine clear request (`ZendiaBrowsingDataCleared`).
    pub fn feed_browsing_data_cleared(&self, request_id: u64, ok: bool) {
        let (privacy_state, was_dialog, was_shutdown) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let was_dialog = state.model.privacy.clear_dialog.clear_request_id == Some(request_id);
            if was_dialog {
                state.model.privacy.clear_dialog.clearing = false;
                state.model.privacy.clear_dialog.clear_request_id = None;
                if ok {
                    state.model.privacy.clear_dialog.open = false;
                    state.model.privacy.clear_dialog.last_error = None;
                } else {
                    state.model.privacy.clear_dialog.last_error =
                        Some("Could not clear all engine browsing data.".to_string());
                }
            }
            let was_shutdown = state.pending_shutdown_clear_request_id == Some(request_id);
            if was_shutdown {
                state.pending_shutdown_clear_request_id = None;
            }
            (state.model.privacy.clone(), was_dialog, was_shutdown)
        };
        if was_shutdown
            && ok
            && let Some(path) = pending_clear_on_exit_path()
        {
            remove_pending_clear_on_exit(&path);
        }
        self.bus.publish(Event::PrivacyStateChanged {
            state: Box::new(privacy_state),
        });
        if was_dialog && ok {
            self.request_view(ViewRequest::ClearDataDialogClose);
            self.request_total_browsing_data_estimate();
        }
    }

    /// Syncs Zendia's `HistoryStore` when the engine reports history was cleared (`AppDidClearHistorySince`), e.g. from
    /// Ladybird's `about:settings`.
    pub fn feed_engine_history_cleared_since(&self, since_secs: Option<u64>) {
        let history = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(store) = state.history_store.as_mut() {
                store.clear(since_secs);
                state.model.history = store.entries();
            } else {
                match since_secs {
                    None => state.model.history.clear(),
                    Some(cutoff) => state.model.history.retain(|entry| entry.visited_at_unix < cutoff),
                }
            }
            Self::forget_cleared_sync_ids_locked(&mut state);
            state.model.history.clone()
        };
        self.bus.publish(Event::HistoryChanged { history });
    }

    /// Returns whether an incomplete Clear-on-Exit sanitization file is waiting to run on startup.
    pub fn has_pending_clear_on_startup(&self) -> bool {
        pending_clear_on_exit_path().is_some_and(|path| path.exists())
    }

    /// Re-runs any clear-on-exit sanitization that did not finish before the previous process exited.
    pub fn run_pending_clear_on_startup(&self) {
        let Some(path) = pending_clear_on_exit_path() else {
            return;
        };
        let Some(pending) = take_pending_clear_on_exit(&path) else {
            return;
        };
        self.execute_clear_now(
            pending.selection,
            None,
            pending.honor_cookie_exceptions,
            &pending.cookie_exempt_hosts,
            None,
        );
    }

    /// Executes configured Clear on Exit actions during graceful shutdown.
    ///
    /// Returns `Some(request_id)` if an async engine `zendia_clear_browsing_data` request is in flight so the runtime
    /// can wait briefly for `ZendiaBrowsingDataCleared` before exiting.
    pub fn perform_clear_on_exit(&self) -> Option<u64> {
        let (selection, exempt_hosts) = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let s = &state.model.settings;
            let mut sel = if s.history_mode == HistoryMode::NeverRemember {
                ClearDataSelection {
                    browsing_history_and_downloads: true,
                    cookies_and_storage: true,
                    cache: true,
                    form_data: true,
                    site_settings: false,
                }
            } else if s.clear_history_on_close {
                s.clear_on_shutdown_selection
            } else {
                ClearDataSelection {
                    browsing_history_and_downloads: false,
                    cookies_and_storage: false,
                    cache: false,
                    form_data: false,
                    site_settings: false,
                }
            };
            if s.delete_cookies_on_close {
                sel.cookies_and_storage = true;
            }
            if !sel.any_selected() {
                return None;
            }
            let exempt: Vec<String> = s
                .cookie_exceptions
                .iter()
                .filter(|e| e.policy == CookieExceptionPolicy::Allow)
                .map(|e| e.host.clone())
                .collect();
            (sel, exempt)
        };

        if let Some(path) = pending_clear_on_exit_path() {
            save_pending_clear_on_exit(
                &path,
                &PendingClearOnExit {
                    selection,
                    honor_cookie_exceptions: true,
                    cookie_exempt_hosts: exempt_hosts.clone(),
                },
            );
        }

        let req_id = self.execute_clear_now(selection, None, true, &exempt_hosts, None);
        if let Some(id) = req_id {
            self.state
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .pending_shutdown_clear_request_id = Some(id);
        } else if let Some(path) = pending_clear_on_exit_path() {
            remove_pending_clear_on_exit(&path);
        }
        req_id
    }

    fn request_total_browsing_data_estimate(&self) {
        let Some(source) = self.current_tab_source() else {
            return;
        };
        let req_id = next_request_id();
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.privacy.estimating_total = true;
            state.model.privacy.total_estimate_request_id = Some(req_id);
        }
        self.publish_privacy_state();
        let _ = source.estimate_browsing_data(req_id, 0);
    }

    fn request_dialog_browsing_data_estimate(&self, time_span: ClearTimeSpan) {
        let Some(source) = self.current_tab_source() else {
            // Without a Hub (gallery / unit tests), clear the estimating flag cleanly.
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.privacy.clear_dialog.estimating = false;
            return;
        };
        let req_id = next_request_id();
        let since_ms = time_span.since_unix_ms(now_unix_ms()).unwrap_or(0);
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.privacy.clear_dialog.estimating = true;
            state.model.privacy.clear_dialog.estimate_request_id = Some(req_id);
        }
        self.publish_privacy_state();
        let _ = source.estimate_browsing_data(req_id, since_ms);
    }

    fn pull_engine_privacy_snapshot(&self, source: &dyn crate::tab_source::TabSource) {
        if let Some(json_str) = source.read_engine_settings()
            && let Some(snapshot) = EnginePrivacySnapshot::from_engine_settings_json(json_str.as_bytes())
        {
            self.feed_engine_privacy_snapshot(snapshot);
        }
    }

    fn handle_privacy_refresh_engine_settings(&self) -> CommandResult {
        if let Some(source) = self.current_tab_source() {
            self.pull_engine_privacy_snapshot(source.as_ref());
            // NB: Opening the Privacy settings asks from two places, and the engine reads all that is stored to answer.
            let is_estimating = {
                let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                state.model.privacy.estimating_total
            };
            if !is_estimating {
                self.request_total_browsing_data_estimate();
            }
        }
        Ok(())
    }

    /// Executes clearing for `selection` since `since_ms` (`None` = everything) across both Zendia's own profile stores
    /// and the attached engine.
    ///
    /// Returns `Some(request_id)` if an async `zendia_clear_browsing_data` call was dispatched to the engine.
    fn execute_clear_now(
        &self,
        selection: ClearDataSelection,
        since_ms: Option<i64>,
        honor_cookie_exceptions: bool,
        cookie_exempt_hosts: &[String],
        dialog_request_id: Option<u64>,
    ) -> Option<u64> {
        let since_secs = since_ms.filter(|ms| *ms > 0).map(|ms| (ms as u64) / 1000);

        // 1. Browsing & download history, closed tabs, closed windows, and session history.
        if selection.browsing_history_and_downloads {
            let (history, removed_downloads, closed_tabs, closed_windows) = {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                if let Some(store) = state.history_store.as_mut() {
                    store.clear(since_secs);
                    state.model.history = store.entries();
                } else {
                    match since_secs {
                        None => state.model.history.clear(),
                        Some(cutoff) => state.model.history.retain(|e| e.visited_at_unix < cutoff),
                    }
                }
                Self::forget_cleared_sync_ids_locked(&mut state);

                // Inactive downloads (Completed, Cancelled, Failed, Damaged) created in the range are cleared;
                // active/queued downloads remain untouched (matching Firefox and Ladybird).
                let mut removed_ids = Vec::new();
                state.model.downloads.retain(|dl| {
                    let remove = is_inactive_download(&dl.status)
                        && since_secs.is_none_or(|cutoff| dl.updated_at_unix >= cutoff);
                    if remove {
                        removed_ids.push(dl.id);
                        false
                    } else {
                        true
                    }
                });

                // Closed tabs within the time range (or all when Everything).
                match since_secs {
                    None => state.model.closed_tabs.clear(),
                    Some(cutoff) => state.model.closed_tabs.retain(|e| e.visited_at_unix < cutoff),
                }

                // Closed windows within the time range (or all when Everything).
                match since_secs {
                    None => state.model.closed_windows.clear(),
                    Some(cutoff) => state.model.closed_windows.retain(|w| w.closed_at_unix < cutoff),
                }

                (
                    state.model.history.clone(),
                    removed_ids,
                    state.model.closed_tabs.clone(),
                    state.model.closed_windows.clone(),
                )
            };

            self.bus.publish(Event::HistoryChanged { history });
            for download_id in removed_downloads {
                self.bus.publish(Event::DownloadRemoved { download_id });
            }
            self.bus.publish(Event::ClosedTabsChanged { closed_tabs });
            self.bus.publish(Event::ClosedWindowsChanged { closed_windows });

            // When clearing Everything, also wipe the saved session file so old tabs/history don't linger on disk.
            if since_secs.is_none()
                && let Some(path) = crate::session_store::session_profile_path()
            {
                let _ = std::fs::remove_file(path);
            }
        }

        // 2. Saved form info (form history).
        if selection.form_data {
            {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                match since_ms.filter(|ms| *ms > 0) {
                    Some(cutoff) => state.autofill_runtime.history.clear_since(cutoff),
                    None => {
                        state.autofill_runtime.history = crate::autofill::FormHistory::default();
                        state.autofill_runtime.history_unread = false;
                    }
                }
                Self::forget_cleared_sync_ids_locked(&mut state);
            }
            self.save_form_history();
        }

        // 3. Site settings (per-site permissions + content blocker disabled sites).
        if selection.site_settings {
            let (updated_sites, store_to_save, engine_resets) = {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                let mut updated = Vec::new();
                let mut engine_resets = Vec::new();
                for info in state.model.site_info.values_mut() {
                    let mut changed = false;
                    for &kind in SitePermissionKind::ALL {
                        if info.permission_state(kind) != PermissionState::Prompt {
                            if !crate::site_store::is_core_stored(kind) {
                                engine_resets.push((info.origin.clone(), kind));
                            }
                            info.set_permission(kind, PermissionState::Prompt);
                            changed = true;
                        }
                    }
                    if !info.open_schemes.is_empty() {
                        info.open_schemes.clear();
                        changed = true;
                    }
                    if !info.tracking_protection_enabled {
                        info.tracking_protection_enabled = true;
                        changed = true;
                    }
                    if changed {
                        updated.push(info.clone());
                    }
                }
                state.model.content_blocker_disabled_hosts.clear();
                state.model.privacy.content_blocker_disabled_sites.clear();
                let store = state.site_store_path.clone().map(|path| {
                    (
                        path,
                        crate::site_store::record_from_sites(
                            state.model.site_info.values(),
                            &state.model.extension_order,
                        ),
                    )
                });
                (updated, store, engine_resets)
            };
            if let Some((path, record)) = store_to_save {
                let _ = crate::site_store::save_site_store_to(&path, &record);
            }
            if let Some(source) = self.current_tab_source() {
                for (origin, kind) in engine_resets {
                    let _ = source.set_site_permission(&origin, kind, PermissionState::Prompt);
                }
                let _ = source.set_content_blocker_disabled_sites(&[]);
                let _ = source.set_autoplay_site_filters(&[]);
            }
            for info in updated_sites {
                self.bus.publish(Event::SiteInfoUpdated { info });
            }
        }

        // 4. Local SiteInfo cookies/storage flags & known hosts for exception-honoring shutdown clear.
        let non_exempt_domains: Vec<String> = if selection.cookies_and_storage {
            let (updated_sites, non_exempt) = {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                let mut known_hosts = BTreeSet::new();
                let mut updated = Vec::new();

                for info in state.model.site_info.values_mut() {
                    let exempt = honor_cookie_exceptions
                        && cookie_exempt_hosts
                            .iter()
                            .any(|exc| host_matches_exception(&info.host, exc));
                    if !info.host.is_empty() && !exempt {
                        known_hosts.insert(info.host.clone());
                    }
                    if !exempt && (info.data.cookie_count > 0 || info.data.storage_bytes > 0) {
                        info.clear_data();
                        updated.push(info.clone());
                    }
                }
                if honor_cookie_exceptions && !cookie_exempt_hosts.is_empty() {
                    for tab in &state.model.tabs {
                        if let Some(host) = normalize_site_host(&tab.url)
                            && !cookie_exempt_hosts.iter().any(|exc| host_matches_exception(&host, exc))
                        {
                            known_hosts.insert(host);
                        }
                    }
                    for entry in &state.model.history {
                        if let Some(host) = normalize_site_host(&entry.url)
                            && !cookie_exempt_hosts.iter().any(|exc| host_matches_exception(&host, exc))
                        {
                            known_hosts.insert(host);
                        }
                    }
                }
                (updated, known_hosts.into_iter().collect::<Vec<String>>())
            };
            for info in updated_sites {
                self.bus.publish(Event::SiteDataCleared {
                    origin: info.origin.clone(),
                });
                self.bus.publish(Event::SiteInfoUpdated { info });
            }
            non_exempt
        } else {
            Vec::new()
        };

        // 5. Engine clearing (`zendia_clear_browsing_data` or per-site `zendia_clear_site_data` when honoring
        //    cookie exceptions on exit).
        let source = self.current_tab_source()?;

        let selective_cookie_clear =
            selection.cookies_and_storage && honor_cookie_exceptions && !cookie_exempt_hosts.is_empty();
        if selective_cookie_clear {
            for host in &non_exempt_domains {
                let domain = source.base_domain(host).unwrap_or_else(|| host.clone());
                let _ = source.clear_site_data(&domain);
            }
            let remaining = ClearDataSelection {
                cookies_and_storage: false,
                ..selection
            };
            if remaining.touches_engine() {
                let req_id = dialog_request_id.unwrap_or_else(next_request_id);
                let options_json = remaining.to_engine_options_json(since_ms).to_string();
                let _ = source.clear_browsing_data(req_id, &options_json);
                return Some(req_id);
            }
            return None;
        }

        if selection.touches_engine() {
            let req_id = dialog_request_id.unwrap_or_else(next_request_id);
            let options_json = selection.to_engine_options_json(since_ms).to_string();
            let _ = source.clear_browsing_data(req_id, &options_json);
            return Some(req_id);
        }
        None
    }

    pub(super) fn handle_privacy_command(&self, command: Command) -> CommandResult {
        match command {
            Command::ClearDataDialogOpen { mode, from_settings } => {
                let time_span = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let s = &state.model.settings;
                    let (time_span, selection) = match mode {
                        ClearDataDialogMode::ClearHistory => (s.clear_data_time_span, s.clear_history_selection),
                        ClearDataDialogMode::ClearSiteData => (ClearTimeSpan::Everything, s.clear_site_data_selection),
                        ClearDataDialogMode::ClearOnShutdown => {
                            (ClearTimeSpan::Everything, s.clear_on_shutdown_selection)
                        }
                    };
                    let dlg = &mut state.model.privacy.clear_dialog;
                    dlg.open = true;
                    dlg.opened_from_settings = from_settings;
                    dlg.mode = mode;
                    dlg.time_span = time_span;
                    dlg.selection = selection;
                    dlg.clearing = false;
                    dlg.clear_request_id = None;
                    dlg.last_error = None;
                    dlg.estimating = mode != ClearDataDialogMode::ClearOnShutdown;
                    time_span
                };
                self.publish_privacy_state();
                if !from_settings {
                    self.request_view(ViewRequest::ClearDataDialogOpen);
                }
                if mode != ClearDataDialogMode::ClearOnShutdown {
                    self.request_dialog_browsing_data_estimate(time_span);
                }
                Ok(())
            }
            Command::ClearDataDialogClose => {
                let was_from_settings = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let dlg = &mut state.model.privacy.clear_dialog;
                    if dlg.clearing {
                        return Ok(());
                    }
                    let from_settings = dlg.opened_from_settings;
                    dlg.open = false;
                    dlg.last_error = None;
                    from_settings
                };
                self.publish_privacy_state();
                if !was_from_settings {
                    self.request_view(ViewRequest::ClearDataDialogClose);
                }
                Ok(())
            }
            Command::ClearDataSetTimeSpan { time_span } => {
                let settings_to_publish = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.privacy.clear_dialog.time_span = time_span;
                    if state.model.privacy.clear_dialog.mode == ClearDataDialogMode::ClearHistory {
                        state.model.settings.clear_data_time_span = time_span;
                        Some(state.model.settings.clone())
                    } else {
                        None
                    }
                };
                if let Some(settings) = settings_to_publish {
                    self.bus.publish(Event::BrowserSettingsChanged { settings });
                }
                self.publish_privacy_state();
                self.request_dialog_browsing_data_estimate(time_span);
                Ok(())
            }
            Command::ClearDataToggleItem { item, checked } => {
                let settings = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let mode = state.model.privacy.clear_dialog.mode;
                    item.set_checked(&mut state.model.privacy.clear_dialog.selection, checked);
                    let updated = state.model.privacy.clear_dialog.selection;
                    match mode {
                        ClearDataDialogMode::ClearHistory => state.model.settings.clear_history_selection = updated,
                        ClearDataDialogMode::ClearSiteData => state.model.settings.clear_site_data_selection = updated,
                        ClearDataDialogMode::ClearOnShutdown => {
                            // Saved on "Save Changes", not immediately on toggle.
                        }
                    }
                    (mode != ClearDataDialogMode::ClearOnShutdown).then(|| state.model.settings.clone())
                };
                self.publish_privacy_state();
                if let Some(settings) = settings {
                    self.bus.publish(Event::BrowserSettingsChanged { settings });
                }
                Ok(())
            }
            Command::ClearDataConfirm => {
                let (mode, time_span, selection, from_settings) = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let dlg = &state.model.privacy.clear_dialog;
                    if !dlg.open || dlg.clearing {
                        return Ok(());
                    }
                    (dlg.mode, dlg.time_span, dlg.selection, dlg.opened_from_settings)
                };

                if mode == ClearDataDialogMode::ClearOnShutdown {
                    let settings = {
                        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                        state.model.settings.clear_on_shutdown_selection = selection;
                        state.model.privacy.clear_dialog.open = false;
                        state.model.settings.clone()
                    };
                    self.bus.publish(Event::BrowserSettingsChanged { settings });
                    self.publish_privacy_state();
                    if !from_settings {
                        self.request_view(ViewRequest::ClearDataDialogClose);
                    }
                    return Ok(());
                }

                if !selection.any_selected() {
                    return Ok(());
                }

                let req_id = next_request_id();
                let settings = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    match mode {
                        ClearDataDialogMode::ClearHistory => {
                            state.model.settings.clear_data_time_span = time_span;
                            state.model.settings.clear_history_selection = selection;
                        }
                        ClearDataDialogMode::ClearSiteData => {
                            state.model.settings.clear_site_data_selection = selection;
                        }
                        ClearDataDialogMode::ClearOnShutdown => {}
                    }
                    state.model.privacy.clear_dialog.clearing = true;
                    state.model.privacy.clear_dialog.clear_request_id = Some(req_id);
                    state.model.privacy.clear_dialog.last_error = None;
                    state.model.settings.clone()
                };
                self.bus.publish(Event::BrowserSettingsChanged { settings });
                self.publish_privacy_state();

                let since_ms = time_span.since_unix_ms(now_unix_ms());
                let waiting_on_engine = self.execute_clear_now(selection, since_ms, false, &[], Some(req_id));
                if waiting_on_engine.is_none() {
                    // All selected categories were local to BrowserCore (or no Hub attached): finish immediately.
                    {
                        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                        state.model.privacy.clear_dialog.clearing = false;
                        state.model.privacy.clear_dialog.clear_request_id = None;
                        state.model.privacy.clear_dialog.open = false;
                    }
                    self.publish_privacy_state();
                    if !from_settings {
                        self.request_view(ViewRequest::ClearDataDialogClose);
                    }
                    self.request_total_browsing_data_estimate();
                }
                Ok(())
            }
            Command::PrivacyRefreshEngineSettings => self.handle_privacy_refresh_engine_settings(),
            Command::PrivacySetGlobalPrivacyControl { enabled } => {
                let settings = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.settings.global_privacy_control = enabled;
                    state.model.privacy.global_privacy_control = enabled;
                    state.model.settings.clone()
                };
                if let Some(source) = self.current_tab_source() {
                    let _ = source.set_engine_setting("globalPrivacyControl", if enabled { "true" } else { "false" });
                }
                self.bus.publish(Event::BrowserSettingsChanged { settings });
                self.publish_privacy_state();
                Ok(())
            }
            Command::PrivacySetContentBlockerEnabled { enabled } => {
                {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.privacy.content_blocker_enabled = enabled;
                }
                if let Some(source) = self.current_tab_source() {
                    let _ = source.set_engine_setting("contentBlockerEnabled", if enabled { "true" } else { "false" });
                }
                self.publish_privacy_state();
                Ok(())
            }
            Command::PrivacySetContentBlockerForSite { site, enabled } => {
                let Some(host) = normalize_site_host(&site) else {
                    return Err(CommandError::InvalidArgument {
                        command: "privacy.set_content_blocker_for_site".to_string(),
                        message: "Enter a valid website address.".to_string(),
                    });
                };
                let (updated_sites, hosts) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    if enabled {
                        state.model.content_blocker_disabled_hosts.remove(&host);
                    } else {
                        state.model.content_blocker_disabled_hosts.insert(host.clone());
                    }
                    let hosts: Vec<String> = state.model.content_blocker_disabled_hosts.iter().cloned().collect();
                    state.model.privacy.content_blocker_disabled_sites = hosts.clone();
                    let mut out = Vec::new();
                    for info in state.model.site_info.values_mut() {
                        if info.host.eq_ignore_ascii_case(&host) && info.tracking_protection_enabled != enabled {
                            info.tracking_protection_enabled = enabled;
                            out.push(info.clone());
                        }
                    }
                    (out, hosts)
                };
                if let Some(source) = self.current_tab_source() {
                    let payload = serde_json::json!({ "site": host, "enabled": enabled }).to_string();
                    let _ = source.set_engine_setting("contentBlockerEnabledForSite", &payload);
                }
                self.bus.publish(Event::ContentBlockerExceptionsChanged { hosts });
                for info in updated_sites {
                    self.bus.publish(Event::SiteInfoUpdated { info });
                }
                self.publish_privacy_state();
                Ok(())
            }
            Command::PrivacyContentBlockerClearExceptions => {
                let (hosts, updated_sites) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let hosts: Vec<String> = state.model.content_blocker_disabled_hosts.iter().cloned().collect();
                    state.model.content_blocker_disabled_hosts.clear();
                    state.model.privacy.content_blocker_disabled_sites.clear();
                    let mut out = Vec::new();
                    for info in state.model.site_info.values_mut() {
                        if !info.tracking_protection_enabled {
                            info.tracking_protection_enabled = true;
                            out.push(info.clone());
                        }
                    }
                    (hosts, out)
                };
                if let Some(source) = self.current_tab_source() {
                    for host in hosts {
                        let payload = serde_json::json!({ "site": host, "enabled": true }).to_string();
                        let _ = source.set_engine_setting("contentBlockerEnabledForSite", &payload);
                    }
                }
                self.bus
                    .publish(Event::ContentBlockerExceptionsChanged { hosts: Vec::new() });
                for info in updated_sites {
                    self.bus.publish(Event::SiteInfoUpdated { info });
                }
                self.publish_privacy_state();
                Ok(())
            }
            Command::PrivacySetDoh {
                mode,
                provider,
                custom_uri,
                custom_type,
                dnssec,
            } => {
                let (next_settings, dns_result) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    if let Some(m) = mode {
                        state.model.settings.doh_mode = m;
                    }
                    if let Some(p) = provider {
                        state.model.settings.doh_provider = p;
                    }
                    if let Some(uri) = custom_uri {
                        state.model.settings.doh_custom_uri = uri.trim().to_string();
                    }
                    if let Some(ty) = custom_type {
                        state.model.settings.doh_custom_type = ty;
                    }
                    if let Some(sec) = dnssec {
                        state.model.settings.doh_dnssec = sec;
                    }
                    let s = &state.model.settings;
                    let res = engine_dns_for_doh(
                        s.doh_mode,
                        s.doh_provider,
                        &s.doh_custom_uri,
                        s.doh_custom_type,
                        s.doh_dnssec,
                    );
                    match &res {
                        Ok(dns) => {
                            state.model.privacy.dns = dns.clone();
                            state.model.privacy.doh_error = None;
                        }
                        Err(msg) => {
                            state.model.privacy.doh_error = Some((*msg).to_string());
                        }
                    }
                    (state.model.settings.clone(), res)
                };

                self.bus.publish(Event::BrowserSettingsChanged {
                    settings: next_settings,
                });
                self.publish_privacy_state();

                match dns_result {
                    Ok(dns) => {
                        if let Some(source) = self.current_tab_source() {
                            let _ = source.set_engine_setting("dnsSettings", &dns.to_engine_json().to_string());
                        }
                        Ok(())
                    }
                    Err(msg) => Err(CommandError::InvalidArgument {
                        command: "privacy.set_doh".to_string(),
                        message: msg.to_string(),
                    }),
                }
            }
            Command::PrivacyDohExceptionAdd { host } => {
                let Some(norm) = normalize_site_host(&host) else {
                    return Err(CommandError::InvalidArgument {
                        command: "privacy.doh.exception_add".to_string(),
                        message: "Enter a valid domain name.".to_string(),
                    });
                };
                let settings = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    if !state.model.settings.doh_exceptions.contains(&norm) {
                        state.model.settings.doh_exceptions.push(norm);
                        state.model.settings.doh_exceptions.sort();
                    }
                    state.model.settings.clone()
                };
                self.bus.publish(Event::BrowserSettingsChanged { settings });
                Ok(())
            }
            Command::PrivacyDohExceptionRemove { host } => {
                let norm = normalize_site_host(&host).unwrap_or(host);
                let settings = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.settings.doh_exceptions.retain(|h| h != &norm);
                    state.model.settings.clone()
                };
                self.bus.publish(Event::BrowserSettingsChanged { settings });
                Ok(())
            }
            Command::PrivacyCookieExceptionSet { host, policy } => {
                let Some(norm) = normalize_site_host(&host) else {
                    return Err(CommandError::InvalidArgument {
                        command: "privacy.cookie_exception.set".to_string(),
                        message: "Enter a valid website address.".to_string(),
                    });
                };
                let settings = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let list = &mut state.model.settings.cookie_exceptions;
                    if let Some(existing) = list.iter_mut().find(|e| e.host == norm) {
                        existing.policy = policy;
                    } else {
                        list.push(CookieException { host: norm, policy });
                        list.sort_by(|a, b| a.host.cmp(&b.host));
                    }
                    state.model.settings.clone()
                };
                self.bus.publish(Event::BrowserSettingsChanged { settings });
                Ok(())
            }
            Command::PrivacyCookieExceptionRemove { host } => {
                let norm = normalize_site_host(&host).unwrap_or(host);
                let settings = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.settings.cookie_exceptions.retain(|e| e.host != norm);
                    state.model.settings.clone()
                };
                self.bus.publish(Event::BrowserSettingsChanged { settings });
                Ok(())
            }
            Command::PrivacyCookieExceptionsClear => {
                let settings = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.settings.cookie_exceptions.clear();
                    state.model.settings.clone()
                };
                self.bus.publish(Event::BrowserSettingsChanged { settings });
                Ok(())
            }
            Command::PrivacySetHttpsOnly { mode } => {
                let settings = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.settings.https_only_mode = mode;
                    state.model.settings.clone()
                };
                self.bus.publish(Event::BrowserSettingsChanged { settings });
                Ok(())
            }
            Command::PrivacyHttpsOnlyExceptionAdd { host } => {
                let Some(norm) = normalize_site_host(&host) else {
                    return Err(CommandError::InvalidArgument {
                        command: "privacy.https_only.exception_add".to_string(),
                        message: "Enter a valid website address.".to_string(),
                    });
                };
                let settings = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    if !state.model.settings.https_only_exceptions.contains(&norm) {
                        state.model.settings.https_only_exceptions.push(norm);
                        state.model.settings.https_only_exceptions.sort();
                    }
                    state.model.settings.clone()
                };
                self.bus.publish(Event::BrowserSettingsChanged { settings });
                Ok(())
            }
            Command::PrivacyHttpsOnlyExceptionRemove { host } => {
                let norm = normalize_site_host(&host).unwrap_or(host);
                let settings = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.settings.https_only_exceptions.retain(|h| h != &norm);
                    state.model.settings.clone()
                };
                self.bus.publish(Event::BrowserSettingsChanged { settings });
                Ok(())
            }
            Command::PrivacyCertificatesOpen => {
                let needs_load = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    !state.model.privacy.certificates_loaded
                };
                if needs_load {
                    let (source, certs) = load_system_certificates();
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.privacy.certificates_source = source;
                    state.model.privacy.certificates = certs;
                    state.model.privacy.certificates_loaded = true;
                }
                {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.privacy.certificates_open = true;
                }
                self.publish_privacy_state();
                Ok(())
            }
            Command::PrivacyCertificatesClose => {
                {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.privacy.certificates_open = false;
                }
                self.publish_privacy_state();
                Ok(())
            }
            other => Err(CommandError::UnknownCommand(other.name().to_string())),
        }
    }
}

/// Resets engine-side privacy settings when `SettingsGroupId::Privacy` is reset to defaults.
impl StubBackend {
    pub(super) fn sync_privacy_reset_to_engine(&self) {
        let gpc = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let gpc = state.model.settings.global_privacy_control;
            state.model.privacy.global_privacy_control = gpc;
            state.model.privacy.dns = EngineDnsSettings::system();
            state.model.privacy.doh_error = None;
            gpc
        };
        if let Some(source) = self.current_tab_source() {
            let _ = source.set_engine_setting("globalPrivacyControl", if gpc { "true" } else { "false" });
            let _ = source.set_engine_setting("dnsSettings", r#"{"mode":"system"}"#);
            let _ = source.set_blocks_pop_ups(true);
        }
        self.publish_privacy_state();
    }
}

/// Helper used by tests to inspect a `HistoryEntry` timestamp cutoff without duplicating setup.
#[allow(dead_code)]
pub(crate) fn _entry_older_than(entry: &HistoryEntry, cutoff_secs: u64) -> bool {
    entry.visited_at_unix < cutoff_secs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BrowserCore;
    use crate::model::{Download, DownloadId, TabId};
    use crate::privacy::{ClearDataItem, DohMode, DohProvider, EngineDnsType, HttpsOnlyMode};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct MockPrivacySource {
        engine_settings_json: Mutex<String>,
        set_calls: Mutex<Vec<(String, String)>>,
        changes: Mutex<Vec<serde_json::Value>>,
        estimate_calls: Mutex<Vec<(u64, i64)>>,
        clear_calls: Mutex<Vec<(u64, String)>>,
        clear_site_calls: Mutex<Vec<String>>,
        popups_blocked: Mutex<Option<bool>>,
    }

    impl crate::tab_source::TabSource for MockPrivacySource {
        fn new_tab(&self, _: Option<&str>, _: Option<TabId>, _: bool) -> CommandResult {
            Ok(())
        }
        fn close_tab(&self, _: TabId, _: bool) -> CommandResult {
            Ok(())
        }
        fn activate_tab(&self, _: TabId) -> CommandResult {
            Ok(())
        }
        fn navigate_back(&self, _: TabId) -> CommandResult {
            Ok(())
        }
        fn navigate_forward(&self, _: TabId) -> CommandResult {
            Ok(())
        }
        fn reload(&self, _: TabId, _: bool) -> CommandResult {
            Ok(())
        }
        fn stop_loading(&self, _: TabId) -> CommandResult {
            Ok(())
        }
        fn load_url(&self, _: TabId, _: &str) -> CommandResult {
            Ok(())
        }
        fn read_engine_settings(&self) -> Option<String> {
            let s = self.engine_settings_json.lock().unwrap().clone();
            (!s.is_empty()).then_some(s)
        }
        fn set_engine_setting(&self, name: &str, value_json: &str) -> CommandResult {
            self.set_calls
                .lock()
                .unwrap()
                .push((name.to_string(), value_json.to_string()));
            Ok(())
        }
        fn change_engine_settings(&self, changes: serde_json::Value) -> CommandResult {
            self.changes.lock().unwrap().push(changes);
            Ok(())
        }
        fn estimate_browsing_data(&self, request_id: u64, since_ms: i64) -> CommandResult {
            self.estimate_calls.lock().unwrap().push((request_id, since_ms));
            Ok(())
        }
        fn clear_browsing_data(&self, request_id: u64, options_json: &str) -> CommandResult {
            self.clear_calls
                .lock()
                .unwrap()
                .push((request_id, options_json.to_string()));
            Ok(())
        }
        fn clear_site_data(&self, base_domain: &str) -> CommandResult {
            self.clear_site_calls.lock().unwrap().push(base_domain.to_string());
            Ok(())
        }
        fn set_blocks_pop_ups(&self, enabled: bool) -> CommandResult {
            *self.popups_blocked.lock().unwrap() = Some(enabled);
            Ok(())
        }
    }

    #[test]
    fn clear_recent_history_clears_range_across_all_stores_and_preserves_active_downloads() {
        let core = StubBackend::new();
        let mock = Arc::new(MockPrivacySource::default());
        core.attach_tab_source(mock.clone());

        let now = crate::history::current_unix_secs();
        let old = now - 5 * 3600;
        let recent = now - 600;

        {
            let mut state = core.state.lock().unwrap();
            state.model.history = vec![
                HistoryEntry {
                    id: crate::model::HistoryEntryId(1),
                    url: "https://old.example/".into(),
                    title: "Old".into(),
                    visited_at_unix: old,
                    visit_count: 1,
                },
                HistoryEntry {
                    id: crate::model::HistoryEntryId(2),
                    url: "https://recent.example/".into(),
                    title: "Recent".into(),
                    visited_at_unix: recent,
                    visit_count: 1,
                },
            ];
            state.model.closed_tabs = vec![
                HistoryEntry {
                    id: crate::model::HistoryEntryId(3),
                    url: "https://closed-old.example/".into(),
                    title: "Closed Old".into(),
                    visited_at_unix: old,
                    visit_count: 1,
                },
                HistoryEntry {
                    id: crate::model::HistoryEntryId(4),
                    url: "https://closed-recent.example/".into(),
                    title: "Closed Recent".into(),
                    visited_at_unix: recent,
                    visit_count: 1,
                },
            ];
            state.model.downloads = vec![
                Download {
                    id: DownloadId(10),
                    filename: "old.zip".into(),
                    status: DownloadStatus::Completed,
                    updated_at_unix: old,
                    ..Download::default()
                },
                Download {
                    id: DownloadId(11),
                    filename: "recent.zip".into(),
                    status: DownloadStatus::Completed,
                    updated_at_unix: recent,
                    ..Download::default()
                },
                Download {
                    id: DownloadId(12),
                    filename: "active.iso".into(),
                    status: DownloadStatus::InProgress,
                    updated_at_unix: recent,
                    ..Download::default()
                },
            ];
            state
                .autofill_runtime
                .history
                .add("q", "old query", (old as i64) * 1000);
            state
                .autofill_runtime
                .history
                .add("q", "recent query", (recent as i64) * 1000);
        }

        core.invoke(Command::ClearDataDialogOpen {
            mode: ClearDataDialogMode::ClearHistory,
            from_settings: false,
        })
        .unwrap();
        assert!(core.model().privacy.clear_dialog.open);
        assert_eq!(core.model().privacy.clear_dialog.time_span, ClearTimeSpan::LastHour);

        // Enable saved form info as well.
        core.invoke(Command::ClearDataToggleItem {
            item: ClearDataItem::FormData,
            checked: true,
        })
        .unwrap();

        // Simulate engine estimate arriving.
        let est_req = mock.estimate_calls.lock().unwrap().last().unwrap().0;
        core.feed_browsing_data_estimate(
            est_req,
            BrowsingDataSizes {
                cache_size_since: 4096,
                total_cache_size: 8192,
                site_data_size_since: 1024,
                total_site_data_size: 2048,
            },
        );
        assert_eq!(core.model().privacy.clear_dialog.sizes.unwrap().cache_size_since, 4096);

        core.invoke(Command::ClearDataConfirm).unwrap();
        let clear_calls = mock.clear_calls.lock().unwrap().clone();
        assert_eq!(clear_calls.len(), 1);
        let (clear_req_id, payload) = &clear_calls[0];
        let parsed: serde_json::Value = serde_json::from_str(payload).unwrap();
        assert_eq!(parsed["history"], true);
        assert_eq!(parsed["downloadHistory"], true);
        assert_eq!(parsed["siteData"], true);
        assert_eq!(parsed["cachedFiles"], true);
        assert!(parsed["since"].as_i64().unwrap() > 0);

        // Verify local stores cleared for LastHour while preserving older items and active downloads.
        let m = core.model();
        assert_eq!(m.history.len(), 1);
        assert_eq!(m.history[0].url, "https://old.example/");
        assert_eq!(m.closed_tabs.len(), 1);
        assert_eq!(m.closed_tabs[0].url, "https://closed-old.example/");
        assert_eq!(m.downloads.len(), 2);
        assert!(m.downloads.iter().any(|d| d.id == DownloadId(10)));
        assert!(m.downloads.iter().any(|d| d.id == DownloadId(12)));
        {
            let st = core.state.lock().unwrap();
            assert_eq!(st.autofill_runtime.history.entries.len(), 1);
            assert_eq!(st.autofill_runtime.history.entries[0].value, "old query");
        }

        // Complete the engine clear callback and verify dialog closes.
        core.feed_browsing_data_cleared(*clear_req_id, true);
        assert!(!core.model().privacy.clear_dialog.open);
    }

    #[test]
    fn choosing_a_theme_chooses_it_for_websites_too() {
        use crate::model::ThemeScheme;
        use crate::settings::SettingsGroupId;
        use crate::space_appearance::SpaceColorScheme;

        let core = StubBackend::new();
        let mock = Arc::new(MockPrivacySource::default());
        core.attach_tab_source(mock.clone());
        let sent = || std::mem::take(&mut *mock.changes.lock().unwrap());
        let saves = |scheme: &str| vec![serde_json::json!({ "appearance": { "websiteColorScheme": scheme } })];

        // What about:settings chose shows up here, and is not sent back.
        core.feed_engine_website_scheme(ThemeScheme::Light);
        assert_eq!(core.model().theme.websites, ThemeScheme::Light);
        assert!(sent().is_empty());

        // Each way to choose a theme: the settings, the space's picker and the key.
        let toggle = Command::from_name_and_args("theme.toggle_dark", &[]).unwrap();
        for choose in [
            Command::ThemeSet {
                scheme: Some(ThemeScheme::Dark),
                overrides: None,
            },
            Command::SpaceAppearanceSetScheme {
                space_id: None,
                scheme: SpaceColorScheme::Dark,
            },
            toggle,
        ] {
            core.feed_engine_website_scheme(ThemeScheme::Light);
            core.invoke(choose.clone()).unwrap();
            assert_eq!(core.model().theme.websites, ThemeScheme::System, "{choose:?}");
            assert_eq!(sent(), saves("system"), "{choose:?}");
        }

        // Websites alone, without the theme.
        let theme = core.model().theme.scheme;
        core.invoke(Command::from_name_and_args("theme.set_websites", &[("scheme".into(), "dark".into())]).unwrap())
            .unwrap();
        assert_eq!(core.model().theme.scheme, theme);
        assert_eq!(core.model().theme.websites, ThemeScheme::Dark);
        assert_eq!(sent(), saves("dark"));
        assert!(Command::from_name_and_args("theme.set_websites", &[("scheme".into(), "blue".into())]).is_err());

        core.invoke(Command::SettingsResetGroup {
            group: SettingsGroupId::LookAndFeel,
        })
        .unwrap();
        assert_eq!(core.model().theme.websites, ThemeScheme::System);
        assert_eq!(sent(), saves("system"));
    }

    #[test]
    fn websites_are_put_back_to_the_theme_only_once() {
        use crate::model::ThemeScheme;
        use crate::settings::BrowserSettings;

        let core = StubBackend::new();
        let mock = Arc::new(MockPrivacySource::default());
        core.attach_tab_source(mock.clone());
        // A profile from before Zendia had this setting.
        let old: BrowserSettings = serde_json::from_str(r#"{"theme_scheme":"dark"}"#).unwrap();
        core.apply_browser_settings(old);
        core.feed_engine_website_scheme(ThemeScheme::Light);
        assert!(core.follow_theme_on_websites_once());
        assert_eq!(core.model().theme.websites, ThemeScheme::System);
        assert_eq!(
            *mock.changes.lock().unwrap(),
            vec![serde_json::json!({ "appearance": { "websiteColorScheme": "system" } })]
        );

        // The next start, after the user asked for light websites.
        let saved = serde_json::to_string(&core.model().settings).unwrap();
        core.apply_browser_settings(serde_json::from_str(&saved).unwrap());
        core.feed_engine_website_scheme(ThemeScheme::Light);
        assert!(!core.follow_theme_on_websites_once());
        assert_eq!(core.model().theme.websites, ThemeScheme::Light);
        assert_eq!(mock.changes.lock().unwrap().len(), 1);
    }

    #[test]
    fn doh_gpc_and_content_blocker_round_trip_with_engine() {
        let core = StubBackend::new();
        let mock = Arc::new(MockPrivacySource::default());
        core.attach_tab_source(mock.clone());

        core.invoke(Command::PrivacySetGlobalPrivacyControl { enabled: false })
            .unwrap();
        core.invoke(Command::PrivacySetContentBlockerEnabled { enabled: true })
            .unwrap();
        core.invoke(Command::PrivacySetContentBlockerForSite {
            site: "https://news.example.com/article".into(),
            enabled: false,
        })
        .unwrap();
        core.invoke(Command::PrivacySetDoh {
            mode: Some(DohMode::Increased),
            provider: Some(DohProvider::Quad9),
            custom_uri: None,
            custom_type: Some(EngineDnsType::Tls),
            dnssec: Some(true),
        })
        .unwrap();

        let calls = mock.set_calls.lock().unwrap().clone();
        assert!(calls.iter().any(|(k, v)| k == "globalPrivacyControl" && v == "false"));
        assert!(calls.iter().any(|(k, v)| k == "contentBlockerEnabled" && v == "true"));
        assert!(calls.iter().any(|(k, v)| {
            k == "contentBlockerEnabledForSite" && v.contains("news.example.com") && v.contains("false")
        }));
        let dns_call = calls.iter().find(|(k, _)| k == "dnsSettings").unwrap();
        let dns_val: serde_json::Value = serde_json::from_str(&dns_call.1).unwrap();
        assert_eq!(dns_val["mode"], "custom");
        assert_eq!(dns_val["server"], "9.9.9.9");
        assert_eq!(dns_val["port"], 853);
        assert_eq!(dns_val["type"], "tls");
        assert_eq!(dns_val["dnssec"], true);

        // Read back engine settings and verify state updates.
        *mock.engine_settings_json.lock().unwrap() = serde_json::json!({
            "globalPrivacyControl": true,
            "contentBlockers": { "enabled": true, "disabledSites": ["news.example.com"] },
            "dnsSettings": { "mode": "custom", "type": "tls", "server": "9.9.9.9", "port": 853, "dnssec": true }
        })
        .to_string();
        core.invoke(Command::PrivacyRefreshEngineSettings).unwrap();
        let p = core.model().privacy;
        assert!(p.engine_loaded);
        assert!(p.global_privacy_control);
        assert!(p.content_blocker_enabled);
        assert_eq!(p.content_blocker_disabled_sites, vec!["news.example.com"]);
        assert_eq!(p.dns.server, "9.9.9.9");
    }

    #[test]
    fn a_start_does_not_ask_how_much_is_stored() {
        let core = StubBackend::new();
        let mock = Arc::new(MockPrivacySource::default());
        *mock.engine_settings_json.lock().unwrap() = serde_json::json!({ "globalPrivacyControl": true }).to_string();
        core.attach_tab_source(mock.clone());

        core.sync_startup_privacy_settings_to_engine();
        assert!(core.model().privacy.engine_loaded);
        assert!(mock.estimate_calls.lock().unwrap().is_empty());

        core.invoke(Command::PrivacyRefreshEngineSettings).unwrap();
        core.invoke(Command::PrivacyRefreshEngineSettings).unwrap();
        assert_eq!(mock.estimate_calls.lock().unwrap().len(), 1, "one is still under way");
    }

    #[test]
    fn clear_on_exit_honors_cookie_exceptions() {
        let core = StubBackend::new();
        let mock = Arc::new(MockPrivacySource::default());
        core.attach_tab_source(mock.clone());

        {
            let mut st = core.state.lock().unwrap();
            let mut keep = crate::site_info::SiteInfo::for_url("https://keep.example/");
            keep.data.cookie_count = 1;
            let mut drop_site = crate::site_info::SiteInfo::for_url("https://drop.example/");
            drop_site.data.cookie_count = 1;
            st.model.site_info.insert(keep.origin.clone(), keep);
            st.model.site_info.insert(drop_site.origin.clone(), drop_site);
            st.model.settings.delete_cookies_on_close = true;
        }
        core.invoke(Command::PrivacyCookieExceptionSet {
            host: "keep.example".into(),
            policy: CookieExceptionPolicy::Allow,
        })
        .unwrap();

        let _ = core.perform_clear_on_exit();
        let cleared = mock.clear_site_calls.lock().unwrap().clone();
        assert!(cleared.iter().any(|h| h == "drop.example"));
        assert!(!cleared.iter().any(|h| h == "keep.example"));
        assert!(mock.clear_calls.lock().unwrap().is_empty());
    }

    #[test]
    fn https_only_upgrade_and_exceptions() {
        let core = StubBackend::new();
        assert_eq!(
            core.apply_https_only_upgrade("http://example.com/", false),
            "http://example.com/"
        );
        core.invoke(Command::PrivacySetHttpsOnly {
            mode: HttpsOnlyMode::PrivateOnly,
        })
        .unwrap();
        assert_eq!(
            core.apply_https_only_upgrade("http://example.com/", false),
            "http://example.com/"
        );
        assert_eq!(
            core.apply_https_only_upgrade("http://example.com/", true),
            "https://example.com/"
        );
        core.invoke(Command::PrivacyHttpsOnlyExceptionAdd {
            host: "example.com".into(),
        })
        .unwrap();
        assert_eq!(
            core.apply_https_only_upgrade("http://example.com/", true),
            "http://example.com/"
        );
    }
}
