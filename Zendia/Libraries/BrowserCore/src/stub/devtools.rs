/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Core command handlers and engine feed hooks for Developer Tools, Task Manager, Compositor Layers, Crash Reports,
//! WebCompat reporting, Undo/Redo, Copy Link to Highlight, Content Blocking, Search Suggestions, and Help commands.

use super::{StubBackend, StubState};
use crate::BrowserCore;
use crate::address_bar::{AddressBarFilter, SearchEngine, SearchSuggestionsState, should_fetch_search_suggestions};
use crate::commands::{Command, CommandError, CommandResult};
use crate::crash_reports::{
    CrashReason, CrashReportSummary, IssueDraft, ReportReviewStatus, TabCrashOverlay, WebCompatReportDraft,
    crash_issue, list_pending_crash_reports, mark_crash_report_seen, read_crash_report, validate_report_url,
    website_issue,
};
use crate::devtools::{
    CompositorLayersSnapshot, DevToolsAction, DevToolsClientLauncher, DevToolsPanelTab, MAX_DEVTOOLS_DOCK_SIZE,
    MIN_DEVTOOLS_DOCK_SIZE, NavigatorCompatMode, ProcessSnapshot, TabPerformanceStats, resolve_user_agent_preset,
};
use crate::events::{Event, ViewRequest};
use crate::model::TabId;
use crate::site_info::TabContentBlocking;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PendingDevToolsAction {
    Launch {
        tab_id: Option<TabId>,
    },
    Inspect {
        tab_id: TabId,
        from_context_menu: bool,
    },
    Dock {
        tab_id: Option<TabId>,
        panel: Option<DevToolsPanelTab>,
        from_context_menu: bool,
    },
}

#[derive(Clone, Debug, Default)]
pub(super) struct InFlightSuggestions {
    pub request_id: u64,
}

fn split_report_dir_and_name(path: &Path, fallback_dir: Option<&Path>) -> Option<(PathBuf, String)> {
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str()))
        && !parent.as_os_str().is_empty()
    {
        return Some((parent.to_path_buf(), name.to_string()));
    }
    let name = path.to_str()?.to_string();
    let dir = fallback_dir?.to_path_buf();
    Some((dir, name))
}

impl StubBackend {
    /// Installs an injectable DevTools client launcher (primarily for unit tests so no real external browser spawns).
    pub fn set_devtools_client_launcher(&self, launcher: Option<DevToolsClientLauncher>) {
        *self.devtools_launcher.lock().unwrap_or_else(|error| error.into_inner()) = launcher;
    }

    /// Seeds DevTools and page-behaviour initial state from Hub's startup snapshot.
    #[allow(clippy::too_many_arguments)]
    pub fn feed_devtools_initial_state(
        &self,
        enabled: bool,
        port: Option<u16>,
        user_agent: String,
        compat_mode: NavigatorCompatMode,
        scripting_enabled: bool,
        blocks_pop_ups: bool,
        shows_tab_performance_monitor: bool,
    ) {
        let next = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.devtools.enabled = enabled;
            state.model.devtools.port = if enabled { port } else { None };
            if !user_agent.is_empty() {
                state.model.devtools.default_user_agent = user_agent.clone();
                state.model.devtools.user_agent = user_agent;
            }
            state.model.devtools.navigator_compatibility_mode = compat_mode;
            state.model.devtools.scripting_enabled = scripting_enabled;
            state.model.devtools.blocks_pop_ups = blocks_pop_ups;
            state.model.devtools.shows_tab_performance_monitor = shows_tab_performance_monitor;
            state.model.devtools.clone()
        };
        self.bus.publish(Event::DevToolsStateChanged { state: next });
    }

    /// Called when Hub reports `AppDidEnableDevtools(port)`.
    pub fn feed_devtools_enabled(&self, port: u16) {
        let (next, pending) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.devtools.enabled = true;
            state.model.devtools.port = Some(port);
            (state.model.devtools.clone(), state.pending_devtools_action.take())
        };
        self.bus.publish(Event::DevToolsStateChanged { state: next });

        if let Some(action) = pending {
            match action {
                PendingDevToolsAction::Launch { tab_id } => {
                    let _ = self.launch_devtools_client_now(tab_id);
                }
                PendingDevToolsAction::Inspect {
                    tab_id,
                    from_context_menu,
                } => {
                    let _ = self.launch_devtools_client_now(Some(tab_id));
                    if from_context_menu && let Some(source) = self.current_tab_source() {
                        let _ = source.inspect_element(tab_id);
                    }
                }
                PendingDevToolsAction::Dock {
                    tab_id,
                    panel,
                    from_context_menu,
                } => {
                    let next = {
                        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                        state.model.devtools.dock_open = true;
                        state.model.devtools.show_external_banner = false;
                        if let Some(panel) = panel {
                            state.model.devtools.active_panel = panel;
                        }
                        if from_context_menu {
                            state.model.devtools.pending_inspect_tab = tab_id;
                        }
                        state.model.devtools.clone()
                    };
                    self.bus.publish(Event::DevToolsStateChanged { state: next });
                }
            }
        }
    }

    /// Called when Hub reports `AppDidDisableDevtools()`.
    pub fn feed_devtools_disabled(&self) {
        let next = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.devtools.enabled = false;
            state.model.devtools.port = None;
            state.model.devtools.dock_open = false;
            state.model.devtools.show_external_banner = false;
            state.model.devtools.pending_inspect_tab = None;
            state.pending_devtools_action = None;
            state.model.devtools.clone()
        };
        self.bus.publish(Event::DevToolsStateChanged { state: next });
    }

    /// Updates the latest Task Manager process snapshots from Hub.
    pub fn feed_process_snapshots(&self, snapshots: Vec<ProcessSnapshot>) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.process_snapshots = snapshots.clone();
        }
        self.bus.publish(Event::ProcessSnapshotsChanged { snapshots });
    }

    /// Updates live performance stats for `tab_id` from Hub.
    pub fn feed_tab_performance_stats(&self, tab_id: TabId, stats: Option<TabPerformanceStats>) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            match &stats {
                Some(stats) => {
                    state.model.tab_performance_stats.insert(tab_id, stats.clone());
                }
                None => {
                    state.model.tab_performance_stats.remove(&tab_id);
                }
            }
        }
        self.bus.publish(Event::TabPerformanceStatsChanged { tab_id, stats });
    }

    /// Updates the live compositor layer tree snapshot for `tab_id`.
    pub fn feed_compositor_layers(&self, tab_id: TabId, snapshot: Option<CompositorLayersSnapshot>) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            match &snapshot {
                Some(snapshot) => {
                    state.model.compositor_layers.insert(tab_id, snapshot.clone());
                }
                None => {
                    state.model.compositor_layers.remove(&tab_id);
                }
            }
        }
        self.bus.publish(Event::CompositorLayersChanged { tab_id, snapshot });
    }

    /// Updates the crash overlay state for `tab_id` (`ViewCrashOverlayStateChange` / `ViewState`).
    pub fn feed_crash_overlay(
        &self,
        tab_id: TabId,
        active: bool,
        reason: CrashReason,
        failed_url: Option<String>,
        report_name: Option<String>,
        report_website: Option<String>,
    ) {
        let overlay = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if !active {
                state.model.tab_crash_overlays.remove(&tab_id);
                None
            } else {
                let fallback_url = state.model.tab(tab_id).map(|t| t.url.clone()).unwrap_or_default();
                let dir = state.model.crash_report_directory.clone();
                let report = match (&dir, &report_name) {
                    (Some(dir), Some(name)) => read_crash_report(dir, name),
                    _ => None,
                };
                let existing = state.model.tab_crash_overlays.get(&tab_id).cloned();
                let next = TabCrashOverlay {
                    active: true,
                    failed_url: failed_url
                        .filter(|u| !u.is_empty())
                        .or_else(|| {
                            existing
                                .as_ref()
                                .map(|o| o.failed_url.clone())
                                .filter(|u| !u.is_empty())
                        })
                        .unwrap_or(fallback_url),
                    is_for_memory_limit: reason == CrashReason::ExceededMemoryLimit,
                    crash_report_name: report_name
                        .or_else(|| existing.as_ref().and_then(|o| o.crash_report_name.clone())),
                    crash_report_website: report_website
                        .or_else(|| report.as_ref().and_then(|r| r.website.clone()))
                        .or_else(|| existing.as_ref().and_then(|o| o.crash_report_website.clone())),
                    report: report.or_else(|| existing.as_ref().and_then(|o| o.report.clone())),
                    status: existing
                        .as_ref()
                        .map(|o| o.status.clone())
                        .unwrap_or(ReportReviewStatus::Reviewing),
                };
                state.model.tab_crash_overlays.insert(tab_id, next.clone());
                Some(next)
            }
        };
        self.bus.publish(Event::TabCrashOverlayChanged { tab_id, overlay });
    }

    /// Attaches a saved crash report file to `tab_id`'s crash overlay (`ViewCrashReportSaved`).
    pub fn feed_crash_report_saved(&self, tab_id: TabId, report_name: String, website: Option<String>) {
        let overlay = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let dir = state.model.crash_report_directory.clone();
            let report = dir.as_deref().and_then(|d| read_crash_report(d, &report_name));
            let tab_url = state.model.tab(tab_id).map(|t| t.url.clone()).unwrap_or_default();
            let entry = state.model.tab_crash_overlays.entry(tab_id).or_default();
            entry.active = true;
            if entry.failed_url.is_empty() {
                entry.failed_url = tab_url;
            }
            entry.crash_report_name = Some(report_name);
            entry.crash_report_website = website
                .filter(|w| !w.is_empty())
                .or_else(|| report.as_ref().and_then(|r| r.website.clone()))
                .or_else(|| entry.crash_report_website.clone());
            if let Some(summary) = report {
                entry.report = Some(summary);
            }
            entry.clone()
        };
        self.bus.publish(Event::TabCrashOverlayChanged {
            tab_id,
            overlay: Some(overlay),
        });
        self.rescan_pending_crash_reports();
    }

    /// Sets the crash report directory reported by Hub at startup and performs an initial scan.
    pub fn feed_crash_report_directory(&self, dir: PathBuf) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.crash_report_directory = Some(dir);
        }
        self.rescan_pending_crash_reports();
    }

    /// Rescans `crash_report_directory` when Hub emits `CrashReportsChanged`.
    pub fn feed_crash_reports_changed(&self) {
        self.rescan_pending_crash_reports();
    }

    /// Updates how far the review of a tab's crash report is.
    fn set_crash_review_status(&self, tab_id: Option<TabId>, status: ReportReviewStatus) {
        if let Some(tab_id) = tab_id {
            let overlay = {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                if let Some(overlay) = state.model.tab_crash_overlays.get_mut(&tab_id) {
                    overlay.status = status.clone();
                    Some(overlay.clone())
                } else {
                    None
                }
            };
            if let Some(overlay) = overlay {
                self.bus.publish(Event::TabCrashOverlayChanged {
                    tab_id,
                    overlay: Some(overlay),
                });
            }
        }
        if status == ReportReviewStatus::Sent {
            self.rescan_pending_crash_reports();
        }
    }

    /// Updates page description metadata on the active WebCompat report draft (from Hub's `ViewPageDescription`).
    pub fn feed_webcompat_page_description(
        &self,
        tab_id: TabId,
        url: String,
        user_agent: String,
        viewport_size: (i32, i32),
        device_pixel_ratio: f64,
        zoom_level: f64,
    ) {
        let draft = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(draft) = state.model.webcompat_draft.as_mut() else {
                return;
            };
            if draft.tab_id != tab_id {
                return;
            }
            if !url.is_empty() {
                draft.url = url;
            }
            if !user_agent.is_empty() {
                draft.user_agent = user_agent;
            }
            draft.viewport_size = viewport_size;
            draft.device_pixel_ratio = device_pixel_ratio;
            draft.zoom_level = zoom_level;
            Some(draft.clone())
        };
        self.bus.publish(Event::WebCompatDraftChanged { draft });
    }

    /// Mirrors `debug.ui.show_tab_performance_monitor` from Hub's `settings.json` into `BrowserModel`.
    pub fn feed_performance_monitor_setting(&self, enabled: bool) {
        let next = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.model.devtools.shows_tab_performance_monitor == enabled {
                return;
            }
            state.model.devtools.shows_tab_performance_monitor = enabled;
            state.model.devtools.clone()
        };
        self.bus.publish(Event::DevToolsStateChanged { state: next });
    }

    /// Adds the description of the engine's features to the open report about a website, once the Hub has it.
    pub fn feed_webcompat_platform_features(&self, tab_id: TabId, features: String) {
        let draft = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(draft) = state.model.webcompat_draft.as_mut() else {
                return;
            };
            if draft.tab_id != tab_id {
                return;
            }
            draft.platform_features = Some(features);
            draft.platform_features_loading = false;
            Some(draft.clone())
        };
        self.bus.publish(Event::WebCompatDraftChanged { draft });
    }

    /// Records the generated `#:~:text=` link-to-highlight URL for `tab_id` (`ViewDidMakeLinkToHighlight`).
    pub fn feed_link_to_highlight(&self, tab_id: TabId, url: Option<String>) {
        let normalized = url.filter(|u| !u.trim().is_empty());
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            match &normalized {
                Some(u) => {
                    state.model.tab_link_to_highlight.insert(tab_id, u.clone());
                }
                None => {
                    state.model.tab_link_to_highlight.remove(&tab_id);
                }
            }
        }
        self.bus.publish(Event::TabLinkToHighlightChanged {
            tab_id,
            url: normalized,
        });
    }

    /// Records live content blocking status and blocked resources for `tab_id` (`ViewContentBlockingChange`).
    pub fn feed_content_blocking(&self, tab_id: TabId, blocking: Option<TabContentBlocking>) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            match &blocking {
                Some(b) => {
                    state.model.tab_content_blocking.insert(tab_id, b.clone());
                }
                None => {
                    state.model.tab_content_blocking.remove(&tab_id);
                }
            }
        }
        self.bus.publish(Event::TabContentBlockingChanged { tab_id, blocking });
    }

    /// Delivers completed remote search suggestions for `request_id` (matching `RequestFinished` from Hub).
    pub fn feed_search_suggestions(&self, request_id: u64, engine_name: &str, query: &str, items: Vec<String>) {
        let next = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(in_flight) = &state.in_flight_suggestions
                && in_flight.request_id != request_id
            {
                return;
            }
            state.in_flight_suggestions = None;
            let low_results_query = if items.is_empty() && query.trim().chars().count() >= 4 {
                Some(query.trim().to_string())
            } else {
                None
            };
            state.model.search_suggestions = SearchSuggestionsState {
                engine_name: engine_name.to_string(),
                query: query.to_string(),
                items,
                last_low_results_query: low_results_query,
            };
            state.model.search_suggestions.clone()
        };
        self.bus.publish(Event::SearchSuggestionsChanged { suggestions: next });
    }

    /// Clears the loading flag when a remote search suggestion request fails or times out.
    pub fn feed_search_suggestions_failed(&self, request_id: u64) {
        let next = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(in_flight) = &state.in_flight_suggestions
                && in_flight.request_id != request_id
            {
                return;
            }
            state.in_flight_suggestions = None;
            state.model.search_suggestions.clone()
        };
        self.bus.publish(Event::SearchSuggestionsChanged { suggestions: next });
    }

    /// Records custom search engines loaded from Hub's `settings.json`.
    pub fn feed_custom_search_engines(&self, engines: Vec<SearchEngine>) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.custom_search_engines = engines.clone();
        }
        self.bus.publish(Event::CustomSearchEnginesChanged { engines });
    }

    /// Stores a completed page debug dump returned by Hub (`ViewPageDumps`).
    pub fn feed_page_dump(&self, title: String, body: String) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.last_page_dump = Some((title.clone(), body.clone()));
        }
        self.bus.publish(Event::PageDumpReceived { title, body });
    }

    fn rescan_pending_crash_reports(&self) {
        let (dir, reports): (Option<PathBuf>, Vec<CrashReportSummary>) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let dir = state.model.crash_report_directory.clone();
            let reports = dir.as_deref().map(list_pending_crash_reports).unwrap_or_default();
            state.model.pending_crash_reports = reports.clone();
            (dir, reports)
        };
        self.bus.publish(Event::PendingCrashReportsChanged {
            reports,
            directory: dir,
        });
    }

    fn launch_devtools_client_now(&self, tab_id: Option<TabId>) -> CommandResult {
        let (enabled, port, target_tab, view_id) = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let target = tab_id.or(state.model.active_tab);
            let view_id = target.and_then(|id| state.model.tab(id)).and_then(|t| t.view_id);
            (state.model.devtools.enabled, state.model.devtools.port, target, view_id)
        };
        if !enabled {
            return Err(CommandError::Failed("DevTools is not enabled".to_string()));
        }
        let custom_launcher = self
            .devtools_launcher
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        if let Some(launcher) = custom_launcher {
            return launcher(port.unwrap_or(6000), view_id).map_err(CommandError::Failed);
        }
        if let Some(source) = self.current_tab_source() {
            source.launch_devtools_client(target_tab)
        } else {
            Ok(())
        }
    }

    fn trigger_devtools_toggle(&self) -> CommandResult {
        if let Some(source) = self.current_tab_source() {
            source.toggle_devtools_enabled()
        } else {
            let now_enabled = {
                let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                !state.model.devtools.enabled
            };
            if now_enabled {
                self.feed_devtools_enabled(6000);
            } else {
                self.feed_devtools_disabled();
            }
            Ok(())
        }
    }

    fn has_custom_devtools_launcher(&self) -> bool {
        self.devtools_launcher
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_some()
    }

    fn close_devtools_dock(&self) -> CommandResult {
        let (next, should_disable_server) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.devtools.dock_open = false;
            state.model.devtools.pending_inspect_tab = None;
            let disable = state.model.devtools.enabled && !state.model.devtools.show_external_banner;
            (state.model.devtools.clone(), disable)
        };
        self.bus.publish(Event::DevToolsStateChanged { state: next });
        if should_disable_server {
            self.trigger_devtools_toggle()
        } else {
            Ok(())
        }
    }

    fn open_devtools_dock(
        &self,
        tab_id: Option<TabId>,
        panel: Option<DevToolsPanelTab>,
        from_context_menu: bool,
    ) -> CommandResult {
        let enabled = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.devtools.enabled
        };
        if enabled {
            let next = {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                state.model.devtools.dock_open = true;
                state.model.devtools.show_external_banner = false;
                if let Some(panel) = panel {
                    state.model.devtools.active_panel = panel;
                }
                if from_context_menu {
                    state.model.devtools.pending_inspect_tab = tab_id;
                }
                state.model.devtools.clone()
            };
            self.bus.publish(Event::DevToolsStateChanged { state: next });
            Ok(())
        } else {
            {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                state.pending_devtools_action = Some(PendingDevToolsAction::Dock {
                    tab_id,
                    panel,
                    from_context_menu,
                });
            }
            self.trigger_devtools_toggle()
        }
    }

    pub(super) fn handle_inspect_element(&self, tab_id: Option<TabId>, from_context_menu: bool) -> CommandResult {
        let target = self.resolve_target_tab(tab_id, "page.inspect_element")?;
        if !self.has_custom_devtools_launcher() {
            return self.open_devtools_dock(Some(target), Some(DevToolsPanelTab::Inspector), from_context_menu);
        }
        let enabled = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.devtools.enabled
        };
        if enabled {
            self.launch_devtools_client_now(Some(target))?;
            if from_context_menu && let Some(source) = self.current_tab_source() {
                return source.inspect_element(target);
            }
            Ok(())
        } else {
            {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                state.pending_devtools_action = Some(PendingDevToolsAction::Inspect {
                    tab_id: target,
                    from_context_menu,
                });
            }
            self.trigger_devtools_toggle()
        }
    }

    pub(super) fn handle_devtools_action(&self, action: DevToolsAction) -> CommandResult {
        let name = action.name().to_string();
        let tab_source = self.current_tab_source();
        match action {
            DevToolsAction::Toggle => {
                {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    if !state.model.devtools.enabled {
                        state.model.devtools.show_external_banner = true;
                    }
                }
                self.trigger_devtools_toggle()
            }
            DevToolsAction::DockToggle => {
                let is_open = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.devtools.dock_open
                };
                if is_open {
                    self.close_devtools_dock()
                } else {
                    self.open_devtools_dock(None, None, false)
                }
            }
            DevToolsAction::DockOpen { panel } => self.open_devtools_dock(None, panel, false),
            DevToolsAction::DockClose => self.close_devtools_dock(),
            DevToolsAction::ToggleSplitConsole => {
                let next = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.devtools.split_console = !state.model.devtools.split_console;
                    state.model.devtools.clone()
                };
                self.bus.publish(Event::DevToolsStateChanged { state: next });
                Ok(())
            }
            DevToolsAction::TriggerInspectElement { tab_id } => {
                let target = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let pending = state.model.devtools.pending_inspect_tab.take();
                    tab_id.or(pending).or(state.model.active_tab)
                };
                let next = self
                    .state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .model
                    .devtools
                    .clone();
                self.bus.publish(Event::DevToolsStateChanged { state: next });
                if let Some(tab_id) = target
                    && let Some(source) = tab_source
                {
                    return source.inspect_element(tab_id);
                }
                Ok(())
            }
            DevToolsAction::SelectPanel { panel } => {
                let next = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.devtools.active_panel = panel;
                    state.model.devtools.clone()
                };
                self.bus.publish(Event::DevToolsStateChanged { state: next });
                Ok(())
            }
            DevToolsAction::SetDockSide { side } => {
                let (next, settings) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.devtools.dock_side = side;
                    state.model.settings.devtools_dock_side = side.as_str().to_string();
                    (state.model.devtools.clone(), state.model.settings.clone())
                };
                self.bus.publish(Event::DevToolsStateChanged { state: next });
                self.bus.publish(Event::BrowserSettingsChanged { settings });
                Ok(())
            }
            DevToolsAction::SetDockSize { size } => {
                let clamped = size.clamp(MIN_DEVTOOLS_DOCK_SIZE, MAX_DEVTOOLS_DOCK_SIZE);
                let (next, settings) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.devtools.dock_size = clamped;
                    state.model.settings.devtools_dock_size = clamped;
                    (state.model.devtools.clone(), state.model.settings.clone())
                };
                self.bus.publish(Event::DevToolsStateChanged { state: next });
                self.bus.publish(Event::BrowserSettingsChanged { settings });
                Ok(())
            }
            DevToolsAction::LaunchClient { tab_id } => {
                // Close native docked DevTools first so LibDevTools' single-client TCP server is free for Firefox.
                let (enabled, was_docked, next_state) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let was_docked = state.model.devtools.dock_open;
                    state.model.devtools.dock_open = false;
                    state.model.devtools.show_external_banner = true;
                    state.model.devtools.pending_inspect_tab = None;
                    (state.model.devtools.enabled, was_docked, state.model.devtools.clone())
                };
                if was_docked {
                    self.bus.publish(Event::DevToolsStateChanged { state: next_state });
                }
                if enabled {
                    self.launch_devtools_client_now(tab_id)
                } else {
                    {
                        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                        state.pending_devtools_action = Some(PendingDevToolsAction::Launch { tab_id });
                    }
                    self.trigger_devtools_toggle()
                }
            }
            DevToolsAction::Console { tab_id } => {
                if !self.has_custom_devtools_launcher() {
                    return self.open_devtools_dock(tab_id, Some(DevToolsPanelTab::Console), false);
                }
                let enabled = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.devtools.enabled
                };
                if enabled {
                    self.launch_devtools_client_now(tab_id)
                } else {
                    {
                        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                        state.pending_devtools_action = Some(PendingDevToolsAction::Launch { tab_id });
                    }
                    self.trigger_devtools_toggle()
                }
            }
            DevToolsAction::Inspect { tab_id } => self.handle_inspect_element(tab_id, false),
            DevToolsAction::TaskManagerOpen => {
                if let Some(source) = tab_source {
                    let _ = source.request_process_snapshots();
                }
                self.request_view(ViewRequest::TaskManagerOpen);
                Ok(())
            }
            DevToolsAction::TaskManagerClose => {
                self.request_view(ViewRequest::TaskManagerClose);
                Ok(())
            }
            DevToolsAction::TaskManagerRefresh => {
                if let Some(source) = tab_source {
                    source.request_process_snapshots()
                } else {
                    Ok(())
                }
            }
            DevToolsAction::TaskManagerTerminate { pid } => {
                if let Some(source) = tab_source {
                    source.terminate_process(pid)
                } else {
                    let snapshots = {
                        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                        state.model.process_snapshots.retain(|p| i64::from(p.pid) != pid);
                        state.model.process_snapshots.clone()
                    };
                    self.bus.publish(Event::ProcessSnapshotsChanged { snapshots });
                    Ok(())
                }
            }
            DevToolsAction::PerformanceMonitorToggle { enabled } => {
                let (next_val, next_state) = self.update_devtools_state(|dt| {
                    dt.shows_tab_performance_monitor = enabled.unwrap_or(!dt.shows_tab_performance_monitor);
                    dt.shows_tab_performance_monitor
                });
                self.bus.publish(Event::DevToolsStateChanged { state: next_state });
                if let Some(source) = tab_source {
                    source.set_shows_tab_performance_monitor(next_val)?;
                }
                Ok(())
            }
            DevToolsAction::CompositorLayersToggle { enabled } => {
                let (next_val, next_state) = self.update_devtools_state(|dt| {
                    dt.shows_compositor_layers = enabled.unwrap_or(!dt.shows_compositor_layers);
                    dt.shows_compositor_layers
                });
                self.bus.publish(Event::DevToolsStateChanged { state: next_state });
                if let Some(source) = tab_source {
                    source.set_shows_compositor_layers(next_val)?;
                }
                Ok(())
            }
            DevToolsAction::CompositorLayersOpen { tab_id } => {
                let (changed, next_state) = self.update_devtools_state(|dt| {
                    let was = dt.shows_compositor_layers;
                    dt.shows_compositor_layers = true;
                    !was
                });
                if changed {
                    self.bus.publish(Event::DevToolsStateChanged { state: next_state });
                    if let Some(source) = tab_source {
                        let _ = source.set_shows_compositor_layers(true);
                    }
                }
                self.request_view(ViewRequest::CompositorLayersOpen { tab_id });
                Ok(())
            }
            DevToolsAction::CompositorLayersClose => {
                self.request_view(ViewRequest::CompositorLayersClose);
                Ok(())
            }
            DevToolsAction::CompositorLayerSetHidden {
                tab_id,
                layer_id,
                hidden,
            } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                let updated = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    if let Some(snap) = state.model.compositor_layers.get_mut(&target)
                        && let Some(layer) = snap.layers.iter_mut().find(|l| l.id == layer_id)
                    {
                        layer.hidden = hidden;
                        Some(snap.clone())
                    } else {
                        None
                    }
                };
                if let Some(snapshot) = updated {
                    self.bus.publish(Event::CompositorLayersChanged {
                        tab_id: target,
                        snapshot: Some(snapshot),
                    });
                }
                if let Some(source) = tab_source {
                    source.compositor_layer_set_hidden(target, layer_id, hidden)?;
                }
                Ok(())
            }
            DevToolsAction::CompositorLayerSelect { tab_id, layer_ids } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                if let Some(source) = tab_source {
                    source.compositor_layer_set_selected(target, &layer_ids)?;
                }
                Ok(())
            }
            DevToolsAction::CompositorLayerHover { tab_id, layer_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                if let Some(source) = tab_source {
                    source.compositor_layer_set_hovered(target, layer_id)?;
                }
                Ok(())
            }
            DevToolsAction::CompositorLayerShowOnly { tab_id, layer_ids } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                let updated = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    if let Some(snap) = state.model.compositor_layers.get_mut(&target) {
                        for layer in &mut snap.layers {
                            layer.hidden = !layer_ids.contains(&layer.id);
                        }
                        Some(snap.clone())
                    } else {
                        None
                    }
                };
                if let Some(snapshot) = updated {
                    self.bus.publish(Event::CompositorLayersChanged {
                        tab_id: target,
                        snapshot: Some(snapshot),
                    });
                }
                if let Some(source) = tab_source {
                    source.compositor_layer_show_only(target, &layer_ids)?;
                }
                Ok(())
            }
            DevToolsAction::CompositorLayerShowAll { tab_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                let updated = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    if let Some(snap) = state.model.compositor_layers.get_mut(&target) {
                        for layer in &mut snap.layers {
                            layer.hidden = false;
                        }
                        Some(snap.clone())
                    } else {
                        None
                    }
                };
                if let Some(snapshot) = updated {
                    self.bus.publish(Event::CompositorLayersChanged {
                        tab_id: target,
                        snapshot: Some(snapshot),
                    });
                }
                if let Some(source) = tab_source {
                    source.compositor_layer_show_all(target)?;
                }
                Ok(())
            }
            DevToolsAction::CompositorLayerResetRasterCounts { tab_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                let updated = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    if let Some(snap) = state.model.compositor_layers.get_mut(&target) {
                        for layer in &mut snap.layers {
                            layer.tiles_rastered_since_reset = 0;
                            layer.raster_causes_since_reset.clear();
                        }
                        snap.summary_since_reset = "0 tiles rastered since reset".to_string();
                        Some(snap.clone())
                    } else {
                        None
                    }
                };
                if let Some(snapshot) = updated {
                    self.bus.publish(Event::CompositorLayersChanged {
                        tab_id: target,
                        snapshot: Some(snapshot),
                    });
                }
                if let Some(source) = tab_source {
                    source.compositor_layer_reset_raster_counts(target)?;
                }
                Ok(())
            }
            DevToolsAction::Dump { tab_id, kind } => {
                let target = if tab_id.is_some() {
                    Some(self.resolve_target_tab(tab_id, &name)?)
                } else {
                    self.model().active_tab
                };
                if let Some(source) = tab_source {
                    source.debug_dump(target, kind)?;
                } else {
                    self.feed_page_dump(
                        kind.label().to_string(),
                        format!("Stub dump for `{}` completed.", kind.as_str()),
                    );
                }
                Ok(())
            }
            DevToolsAction::LineBoxBordersToggle { enabled } => {
                let (next_val, next_state) = self.update_devtools_state(|dt| {
                    dt.shows_line_box_borders = enabled.unwrap_or(!dt.shows_line_box_borders);
                    dt.shows_line_box_borders
                });
                self.bus.publish(Event::DevToolsStateChanged { state: next_state });
                if let Some(source) = tab_source {
                    source.set_shows_line_box_borders(next_val)?;
                }
                Ok(())
            }
            DevToolsAction::CaretHitTestToggle { enabled } => {
                let (next_val, next_state) = self.update_devtools_state(|dt| {
                    dt.shows_caret_hit_test_debug_overlay = enabled.unwrap_or(!dt.shows_caret_hit_test_debug_overlay);
                    dt.shows_caret_hit_test_debug_overlay
                });
                self.bus.publish(Event::DevToolsStateChanged { state: next_state });
                if let Some(source) = tab_source {
                    source.set_shows_caret_hit_test_debug_overlay(next_val)?;
                }
                Ok(())
            }
            DevToolsAction::CollectGarbage { tab_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                if let Some(source) = tab_source {
                    source.debug_collect_garbage(target)?;
                }
                Ok(())
            }
            DevToolsAction::ReportLeakedDocuments { tab_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                if let Some(source) = tab_source {
                    source.debug_report_leaked_documents(target)?;
                }
                Ok(())
            }
            DevToolsAction::CrashPage { tab_id } => {
                let target = self.resolve_target_tab(tab_id, &name)?;
                if let Some(source) = tab_source {
                    source.debug_crash_current_page(target)?;
                } else {
                    self.feed_crash_overlay(target, true, CrashReason::ProcessCrash, None, None, None);
                }
                Ok(())
            }
            DevToolsAction::CrashCompositor => {
                if let Some(source) = tab_source {
                    source.debug_crash_compositor()?;
                }
                Ok(())
            }
            DevToolsAction::SetUserAgent { preset, user_agent } => {
                let (resolved, next_state) = self.update_devtools_state(|dt| {
                    let ua = if let Some(preset_name) = preset.as_deref() {
                        resolve_user_agent_preset(preset_name, &dt.default_user_agent)
                    } else if let Some(custom) = user_agent.as_deref() {
                        if custom.trim().is_empty() {
                            dt.default_user_agent.clone()
                        } else {
                            custom.to_string()
                        }
                    } else {
                        dt.default_user_agent.clone()
                    };
                    dt.user_agent = ua.clone();
                    ua
                });
                self.bus.publish(Event::DevToolsStateChanged { state: next_state });
                if let Some(source) = tab_source {
                    source.set_user_agent(&resolved)?;
                }
                Ok(())
            }
            DevToolsAction::SetCompatMode { mode } => {
                let (_, next_state) = self.update_devtools_state(|dt| {
                    dt.navigator_compatibility_mode = mode;
                });
                self.bus.publish(Event::DevToolsStateChanged { state: next_state });
                if let Some(source) = tab_source {
                    source.set_navigator_compatibility_mode(mode)?;
                }
                Ok(())
            }
            DevToolsAction::ScriptingToggle { enabled } => {
                let (next_val, next_state) = self.update_devtools_state(|dt| {
                    dt.scripting_enabled = enabled.unwrap_or(!dt.scripting_enabled);
                    dt.scripting_enabled
                });
                self.bus.publish(Event::DevToolsStateChanged { state: next_state });
                if let Some(source) = tab_source {
                    source.set_scripting_enabled(next_val)?;
                }
                Ok(())
            }
            DevToolsAction::BlockPopupsToggle { enabled } => {
                let (next_val, next_state) = self.update_devtools_state(|dt| {
                    dt.blocks_pop_ups = enabled.unwrap_or(!dt.blocks_pop_ups);
                    dt.blocks_pop_ups
                });
                self.bus.publish(Event::DevToolsStateChanged { state: next_state });
                if let Some(source) = tab_source {
                    source.set_blocks_pop_ups(next_val)?;
                }
                Ok(())
            }
            DevToolsAction::SetPreferredContrast { contrast } => {
                let (_, next_state) = self.update_devtools_state(|dt| {
                    dt.preferred_contrast = contrast;
                });
                self.bus.publish(Event::DevToolsStateChanged { state: next_state });
                if let Some(source) = tab_source {
                    source.set_preferred_contrast(contrast)?;
                }
                Ok(())
            }
            DevToolsAction::SetPreferredMotion { motion } => {
                let (_, next_state) = self.update_devtools_state(|dt| {
                    dt.preferred_motion = motion;
                });
                self.bus.publish(Event::DevToolsStateChanged { state: next_state });
                if let Some(source) = tab_source {
                    source.set_preferred_motion(motion)?;
                }
                Ok(())
            }
            DevToolsAction::CrashReportsOpen => {
                self.rescan_pending_crash_reports();
                self.request_view(ViewRequest::CrashReportsOpen);
                Ok(())
            }
            DevToolsAction::CrashReportSend {
                tab_id,
                path,
                description,
                website,
            } => {
                let website_opt = match website.as_deref() {
                    Some(raw) if !raw.trim().is_empty() => {
                        let valid = validate_report_url(raw).ok_or_else(|| CommandError::InvalidArgument {
                            command: name.clone(),
                            message: "Website URL must use http:// or https://".to_string(),
                        })?;
                        Some(valid)
                    }
                    _ => None,
                };
                let fallback_dir = self.model().crash_report_directory;
                let found = split_report_dir_and_name(Path::new(&path), fallback_dir.as_deref())
                    .and_then(|(dir, file)| read_crash_report(&dir, &file).map(|report| (dir, file, report)));
                let Some((dir, file, report)) = found else {
                    let message = "The crash report could not be read".to_string();
                    self.set_crash_review_status(
                        tab_id,
                        ReportReviewStatus::Failed {
                            message: message.clone(),
                        },
                    );
                    self.push_toast_message(&message, Some(3000));
                    return Err(CommandError::Failed(message));
                };
                self.open_issue(crash_issue(&report, &description, website_opt.as_deref()))?;
                // It moves to the reports that were seen, so the whole of it is still there.
                let _ = mark_crash_report_seen(&dir, &file);
                self.set_crash_review_status(tab_id, ReportReviewStatus::Sent);
                Ok(())
            }
            DevToolsAction::CrashReportDismiss { tab_id, path } => {
                let fallback_dir = self.model().crash_report_directory;
                if !path.trim().is_empty()
                    && let Some((dir, fname)) = split_report_dir_and_name(Path::new(&path), fallback_dir.as_deref())
                {
                    let _ = mark_crash_report_seen(&dir, &fname);
                }
                self.set_crash_review_status(tab_id, ReportReviewStatus::NotSent);
                self.rescan_pending_crash_reports();
                Ok(())
            }
        }
    }

    pub(super) fn handle_page_undo(&self, tab_id: Option<TabId>) -> CommandResult {
        let target = self.resolve_target_tab(tab_id, "page.undo")?;
        if let Some(source) = self.current_tab_source() {
            source.undo(target)
        } else {
            Ok(())
        }
    }

    pub(super) fn handle_page_redo(&self, tab_id: Option<TabId>) -> CommandResult {
        let target = self.resolve_target_tab(tab_id, "page.redo")?;
        if let Some(source) = self.current_tab_source() {
            source.redo(target)
        } else {
            Ok(())
        }
    }

    pub(super) fn handle_copy_link_to_highlight(&self, tab_id: Option<TabId>) -> CommandResult {
        let target = self.resolve_target_tab(tab_id, "page.copy_link_to_highlight")?;
        let url = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.tab_link_to_highlight.get(&target).cloned()
        };
        let Some(url) = url else {
            return Err(CommandError::TargetNotFound {
                command: "page.copy_link_to_highlight".to_string(),
                target: format!("highlight link for tab {}", target.0),
            });
        };
        self.bus.publish(Event::ClipboardCopyRequested { text: url });
        self.push_toast_message("Link to highlight copied", Some(2500));
        Ok(())
    }

    pub(super) fn handle_page_look_up(&self, tab_id: Option<TabId>, text: Option<String>) -> CommandResult {
        let _target = self.resolve_target_tab(tab_id, "page.look_up")?;
        let Some(term) = text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) else {
            return Err(CommandError::InvalidArgument {
                command: "page.look_up".to_string(),
                message: "no text selected to look up".to_string(),
            });
        };
        if let Err(reason) = crate::desktop::look_up_in_dictionary(&term) {
            self.push_toast_message(&reason, Some(3000));
        }
        Ok(())
    }

    pub(super) fn handle_report_issue(&self, tab_id: Option<TabId>) -> CommandResult {
        let target = self.resolve_target_tab(tab_id, "page.report_issue")?;
        let (url, user_agent, zoom_level) = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let url = state.model.tab(target).map(|t| t.url.clone()).unwrap_or_default();
            let ua = state.model.devtools.user_agent.clone();
            let zoom = f64::from(state.model.zoom_for_tab(target));
            (url, ua, zoom)
        };
        let has_engine = self.current_tab_source().is_some();
        let draft = WebCompatReportDraft {
            tab_id: target,
            url,
            user_agent,
            viewport_size: (1280, 800),
            device_pixel_ratio: 1.0,
            zoom_level,
            platform_features: None,
            platform_features_loading: has_engine,
        };
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.webcompat_draft = Some(draft.clone());
        }
        self.bus.publish(Event::WebCompatDraftChanged { draft: Some(draft) });
        if let Some(source) = self.current_tab_source() {
            let _ = source.request_website_issue_report(target);
        }
        self.request_view(ViewRequest::WebCompatReportOpen);
        Ok(())
    }

    pub(super) fn handle_report_issue_submit(
        &self,
        tab_id: Option<TabId>,
        website: String,
        description: String,
    ) -> CommandResult {
        let valid_url = validate_report_url(&website).ok_or_else(|| CommandError::InvalidArgument {
            command: "page.report_issue.send".to_string(),
            message: "Website URL must use http:// or https://".to_string(),
        })?;
        let draft = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let target = tab_id
                .or_else(|| state.model.webcompat_draft.as_ref().map(|d| d.tab_id))
                .or(state.model.active_tab)
                .ok_or_else(|| CommandError::TargetNotFound {
                    command: "page.report_issue.send".to_string(),
                    target: "active tab".to_string(),
                })?;
            WebCompatReportDraft {
                tab_id: target,
                url: valid_url.clone(),
                ..state.model.webcompat_draft.clone().unwrap_or_default()
            }
        };
        self.open_issue(website_issue(&draft, &description, &valid_url))?;
        self.handle_report_issue_close()
    }

    /// Opens an issue that is filled in, for the user to read and submit on GitHub.
    fn open_issue(&self, issue: IssueDraft) -> CommandResult {
        self.invoke(Command::TabNew {
            url: Some(issue.url),
            after: None,
            activate: true,
        })?;
        if issue.shortened {
            self.push_toast_message("The report was too long for GitHub, so its end is left out", Some(4000));
        }
        Ok(())
    }

    pub(super) fn handle_report_issue_close(&self) -> CommandResult {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.webcompat_draft = None;
        }
        self.bus.publish(Event::WebCompatDraftChanged { draft: None });
        Ok(())
    }

    pub(super) fn handle_search_suggestions_fetch(&self, query: String, filter: AddressBarFilter) -> CommandResult {
        let tab_source = self.current_tab_source();
        let (prev_req, decision, engine_name) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let prev = state.in_flight_suggestions.take().map(|req| req.request_id);
            let is_private = state
                .model
                .active_tab
                .is_some_and(|id| state.model.private_tabs.contains(&id));
            let last_low = state.model.search_suggestions.last_low_results_query.as_deref();
            let sanitized = should_fetch_search_suggestions(
                &query,
                filter,
                is_private,
                &state.model.settings,
                &state.model.search_engine,
                last_low,
            );
            let engine_name = state.model.search_engine.name.clone();
            (prev, sanitized, engine_name)
        };
        if let (Some(source), Some(prev_id)) = (tab_source.as_ref(), prev_req) {
            let _ = source.cancel_search_suggestions(prev_id);
        }

        let Some(sanitized) = decision else {
            let cleared = {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                let keep_low = state.model.search_suggestions.last_low_results_query.clone();
                let was_non_empty = !state.model.search_suggestions.items.is_empty();
                state.model.search_suggestions = SearchSuggestionsState {
                    engine_name: String::new(),
                    query: String::new(),
                    items: Vec::new(),
                    last_low_results_query: if query.trim().is_empty() { None } else { keep_low },
                };
                was_non_empty.then(|| state.model.search_suggestions.clone())
            };
            if let Some(suggestions) = cleared {
                self.bus.publish(Event::SearchSuggestionsChanged { suggestions });
            }
            return Ok(());
        };

        let request_id = tab_source
            .as_ref()
            .and_then(|source| source.request_search_suggestions(&engine_name, &sanitized));

        let next = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(req_id) = request_id {
                state.in_flight_suggestions = Some(InFlightSuggestions { request_id: req_id });
            }
            state.model.search_suggestions.engine_name = engine_name;
            state.model.search_suggestions.query = sanitized;
            state.model.search_suggestions.clone()
        };
        self.bus.publish(Event::SearchSuggestionsChanged { suggestions: next });
        Ok(())
    }

    pub(super) fn handle_search_suggestions_clear(&self) -> CommandResult {
        let prev = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let prev = state.in_flight_suggestions.take().map(|req| req.request_id);
            state.model.search_suggestions = SearchSuggestionsState::default();
            prev
        };
        if let (Some(source), Some(prev_id)) = (self.current_tab_source(), prev) {
            let _ = source.cancel_search_suggestions(prev_id);
        }
        self.bus.publish(Event::SearchSuggestionsChanged {
            suggestions: SearchSuggestionsState::default(),
        });
        Ok(())
    }

    pub(super) fn handle_add_custom_search_engine(
        &self,
        name: String,
        search_url: String,
        suggestions_url: Option<String>,
        make_default: bool,
    ) -> CommandResult {
        if name.trim().is_empty() || search_url.trim().is_empty() {
            return Err(CommandError::InvalidArgument {
                command: "search_engine.add_custom".to_string(),
                message: "name and search_url must not be empty".to_string(),
            });
        }
        let engine = SearchEngine::new(name.trim(), search_url.trim()).with_suggestions_url(suggestions_url);
        let (active_engine, custom_engines, suggestions_enabled) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(existing) = state
                .model
                .custom_search_engines
                .iter_mut()
                .find(|e| e.name.eq_ignore_ascii_case(&engine.name))
            {
                *existing = engine.clone();
            } else {
                state.model.custom_search_engines.push(engine.clone());
            }
            if make_default {
                state.model.search_engine = engine.clone();
            }
            (
                state.model.search_engine.clone(),
                state.model.custom_search_engines.clone(),
                state.model.settings.search_suggestions_enabled,
            )
        };
        self.bus.publish(Event::CustomSearchEnginesChanged {
            engines: custom_engines.clone(),
        });
        if make_default {
            self.bus.publish(Event::SearchEngineChanged {
                engine: active_engine.clone(),
            });
        }
        if let Some(source) = self.current_tab_source() {
            source.sync_search_engine_settings(&active_engine, &custom_engines, suggestions_enabled)?;
        }
        Ok(())
    }

    pub(super) fn handle_help_shortcuts(&self) -> CommandResult {
        let (vim_enabled, mode) = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            (state.model.vim_mode_enabled, state.model.input_mode)
        };
        if vim_enabled {
            self.request_view(ViewRequest::WhichKeyAll { mode });
        } else {
            // Firefox 160 (the old Zendia) opens `about:keyboard`, the shortcuts editor.
            return self.invoke(Command::SettingsOpen {
                group: Some(crate::settings::SettingsGroupId::Shortcuts),
            });
        }
        Ok(())
    }

    pub(super) fn handle_help_release_notes(&self) -> CommandResult {
        let url = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state
                .model
                .updater
                .release_notes_url
                .clone()
                .unwrap_or_else(|| crate::updater::DEFAULT_RELEASE_NOTES_URL.to_string())
        };
        self.invoke(Command::TabNew {
            url: Some(url),
            after: None,
            activate: true,
        })
    }

    pub(super) fn handle_search_selected_text(&self, tab_id: Option<TabId>, query: String) -> CommandResult {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Err(CommandError::InvalidArgument {
                command: "page.search_selected_text".to_string(),
                message: "query must not be empty".to_string(),
            });
        }
        let (search_url, after) = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            (
                state.model.search_engine.search_url_for(trimmed),
                tab_id.or(state.model.active_tab),
            )
        };
        self.invoke(Command::TabNew {
            url: Some(search_url),
            after,
            activate: true,
        })
    }

    fn update_devtools_state<R>(
        &self,
        f: impl FnOnce(&mut crate::devtools::DevToolsState) -> R,
    ) -> (R, crate::devtools::DevToolsState) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let res = f(&mut state.model.devtools);
        (res, state.model.devtools.clone())
    }

    fn push_toast_message(&self, message: &str, timeout_ms: Option<u64>) {
        let _ = self.invoke(Command::ToastShow {
            message: message.to_string(),
            timeout_ms,
            action_label: None,
            action_command: None,
        });
    }

    /// Ensures `StubState` clears per-tab devtools/crash maps when a tab closes.
    pub(super) fn clear_devtools_state_for_closed_tab(state: &mut StubState, tab_id: TabId) {
        state.model.tab_performance_stats.remove(&tab_id);
        state.model.compositor_layers.remove(&tab_id);
        state.model.tab_crash_overlays.remove(&tab_id);
        state.model.tab_link_to_highlight.remove(&tab_id);
        state.model.tab_content_blocking.remove(&tab_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::address_bar::{MAX_RICH_RESULTS, parse_opensearch_suggestions, query_address_bar_filtered};
    use crate::contributions::MenuEntryKind;
    use crate::devtools::{DebugDumpKind, PreferredContrast, PreferredMotion};
    use crate::menus::{ResolvedMenuItem, ask_language_pick, ask_site_pick};
    use crate::site_info::{BlockedResource, ContentBlockingStatus};
    use crate::tab_source::TabSource;
    use std::sync::{Arc, Mutex};

    struct RecordingDevToolsSource {
        calls: Mutex<Vec<String>>,
        next_req: Mutex<u64>,
    }

    impl RecordingDevToolsSource {
        fn new() -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                next_req: Mutex::new(1),
            }
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl TabSource for RecordingDevToolsSource {
        fn new_tab(&self, _url: Option<&str>, _after: Option<TabId>, _activate: bool) -> CommandResult {
            Ok(())
        }
        fn close_tab(&self, _tab_id: TabId, _force: bool) -> CommandResult {
            Ok(())
        }
        fn activate_tab(&self, _tab_id: TabId) -> CommandResult {
            Ok(())
        }
        fn navigate_back(&self, _tab_id: TabId) -> CommandResult {
            Ok(())
        }
        fn navigate_forward(&self, _tab_id: TabId) -> CommandResult {
            Ok(())
        }
        fn reload(&self, _tab_id: TabId, _bypass_cache: bool) -> CommandResult {
            Ok(())
        }
        fn stop_loading(&self, _tab_id: TabId) -> CommandResult {
            Ok(())
        }
        fn load_url(&self, _tab_id: TabId, _input: &str) -> CommandResult {
            Ok(())
        }
        fn toggle_devtools_enabled(&self) -> CommandResult {
            self.calls.lock().unwrap().push("toggle_devtools".to_string());
            Ok(())
        }
        fn launch_devtools_client(&self, tab_id: Option<TabId>) -> CommandResult {
            self.calls
                .lock()
                .unwrap()
                .push(format!("launch_client:{:?}", tab_id.map(|t| t.0)));
            Ok(())
        }
        fn inspect_element(&self, tab_id: TabId) -> CommandResult {
            self.calls.lock().unwrap().push(format!("inspect:{}", tab_id.0));
            Ok(())
        }
        fn undo(&self, tab_id: TabId) -> CommandResult {
            self.calls.lock().unwrap().push(format!("undo:{}", tab_id.0));
            Ok(())
        }
        fn redo(&self, tab_id: TabId) -> CommandResult {
            self.calls.lock().unwrap().push(format!("redo:{}", tab_id.0));
            Ok(())
        }
        fn request_search_suggestions(&self, engine_name: &str, query: &str) -> Option<u64> {
            let mut next = self.next_req.lock().unwrap();
            let id = *next;
            *next += 1;
            self.calls
                .lock()
                .unwrap()
                .push(format!("suggest:{id}:{engine_name}:{query}"));
            Some(id)
        }
        fn sync_search_engine_settings(
            &self,
            engine: &SearchEngine,
            custom_engines: &[SearchEngine],
            _: bool,
        ) -> CommandResult {
            let added: Vec<_> = custom_engines.iter().map(|engine| engine.name.as_str()).collect();
            let call = format!("search:{}+{}", engine.name, added.join(","));
            self.calls.lock().unwrap().push(call);
            Ok(())
        }
        fn cancel_search_suggestions(&self, request_id: u64) -> CommandResult {
            self.calls.lock().unwrap().push(format!("cancel_suggest:{request_id}"));
            Ok(())
        }
        fn debug_dump(&self, tab_id: Option<TabId>, kind: DebugDumpKind) -> CommandResult {
            self.calls
                .lock()
                .unwrap()
                .push(format!("dump:{:?}:{}", tab_id.map(|t| t.0), kind.as_str()));
            Ok(())
        }
        fn set_preferred_contrast(&self, contrast: PreferredContrast) -> CommandResult {
            self.calls
                .lock()
                .unwrap()
                .push(format!("contrast:{}", contrast.as_str()));
            Ok(())
        }
        fn set_preferred_motion(&self, motion: PreferredMotion) -> CommandResult {
            self.calls.lock().unwrap().push(format!("motion:{}", motion.as_str()));
            Ok(())
        }
        fn terminate_process(&self, pid: i64) -> CommandResult {
            self.calls.lock().unwrap().push(format!("terminate:{pid}"));
            Ok(())
        }
    }

    #[test]
    fn a_chosen_search_engine_is_saved_with_the_engine() {
        let core = StubBackend::new();
        let source = Arc::new(RecordingDevToolsSource::new());
        core.attach_tab_source(Arc::clone(&source) as Arc<dyn TabSource>);
        let choose = |name: &str, search_url: &str| {
            core.invoke(Command::SettingsSetSearchEngine {
                name: name.to_string(),
                search_url: search_url.to_string(),
            })
            .unwrap();
        };
        choose("Google", "https://www.google.com/search?q=%s");
        choose("Docs", "https://docs.example/?q=%s");
        choose("Bing", "https://www.bing.com/search?q=%s");
        // NB: The engine only takes a name it knows, so one that somebody added goes along with its address.
        assert_eq!(source.calls(), ["search:Google+", "search:Docs+Docs", "search:Bing+"]);
    }

    #[test]
    fn sending_a_crash_report_opens_a_filled_in_issue() {
        let core = StubBackend::new();
        let dir = std::env::temp_dir().join(format!("zendia-crash-issue-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let name = "2026-12-07T04-55-12Z-WebContent-xyz789.txt";
        let send = || {
            core.invoke(Command::DevTools(DevToolsAction::CrashReportSend {
                tab_id: None,
                path: dir.join(name).to_string_lossy().into_owned(),
                description: "Pressed reload".to_string(),
                website: None,
            }))
        };

        let tabs_before = core.model().tabs.len();
        assert!(send().is_err(), "there is no report yet");
        assert_eq!(core.model().tabs.len(), tabs_before);

        let sample = crate::crash_reports::sample_crash_report_summary();
        std::fs::write(dir.join(name), &sample.raw_text).unwrap();
        send().unwrap();
        let model = core.model();
        let url = &model.tab(model.active_tab.unwrap()).unwrap().url;
        assert!(url.starts_with(crate::crash_reports::NEW_ISSUE_URL), "{url}");
        assert!(dir.join("Seen").join(name).is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn inspect_element_turns_devtools_on_launches_injected_client_and_inspects() {
        type LaunchLog = Arc<Mutex<Vec<(u16, Option<u64>)>>>;
        let core = StubBackend::new();
        let source = Arc::new(RecordingDevToolsSource::new());
        let launches: LaunchLog = Arc::new(Mutex::new(Vec::new()));
        let launches_cb = launches.clone();
        let launcher: DevToolsClientLauncher = Arc::new(move |port, view_id| {
            launches_cb.lock().unwrap().push((port, view_id));
            Ok(())
        });
        core.attach_tab_source(source.clone());
        core.set_devtools_client_launcher(Some(launcher));

        let tab_id = core.model().active_tab.unwrap();
        core.invoke(Command::PageInspectElement { tab_id: Some(tab_id) })
            .unwrap();
        assert_eq!(source.calls(), vec!["toggle_devtools"]);
        assert!(launches.lock().unwrap().is_empty());

        // Hub reports DevTools started on port 6123 -> core automatically launches client and inspects!
        core.feed_devtools_enabled(6123);
        assert!(core.model().devtools.enabled);
        assert_eq!(core.model().devtools.port, Some(6123));
        assert_eq!(launches.lock().unwrap().as_slice(), &[(6123, None)]);
        assert_eq!(
            source.calls(),
            vec!["toggle_devtools", &format!("inspect:{}", tab_id.0)]
        );

        core.feed_devtools_disabled();
        assert!(!core.model().devtools.enabled);
        assert_eq!(core.model().devtools.port, None);
    }

    #[test]
    fn undo_redo_and_copy_link_to_highlight_flow() {
        let core = StubBackend::new();
        let source = Arc::new(RecordingDevToolsSource::new());
        core.attach_tab_source(source.clone());
        let sub = core.subscribe();
        let tab_id = core.model().active_tab.unwrap();

        core.invoke(Command::PageUndo { tab_id: Some(tab_id) }).unwrap();
        core.invoke(Command::PageRedo { tab_id: Some(tab_id) }).unwrap();
        assert_eq!(
            source.calls(),
            vec![format!("undo:{}", tab_id.0), format!("redo:{}", tab_id.0)]
        );

        // Before link arrives, copy fails cleanly.
        assert!(
            core.invoke(Command::PageCopyLinkToHighlight { tab_id: Some(tab_id) })
                .is_err()
        );

        let highlight_url = "https://example.org/doc#:~:text=Liquid%20Glass".to_string();
        core.feed_link_to_highlight(tab_id, Some(highlight_url.clone()));
        while sub.try_recv().is_ok() {}

        core.invoke(Command::PageCopyLinkToHighlight { tab_id: Some(tab_id) })
            .unwrap();
        let mut copied = None;
        while let Ok(ev) = sub.try_recv() {
            if let Event::ClipboardCopyRequested { text } = ev {
                copied = Some(text);
            }
        }
        assert_eq!(copied, Some(highlight_url));
    }

    #[test]
    fn content_blocking_updates_active_site_info() {
        let core = StubBackend::new();
        let tab_id = core.model().active_tab.unwrap();
        core.feed_content_blocking(
            tab_id,
            Some(TabContentBlocking {
                site: Some("example.org".to_string()),
                status: ContentBlockingStatus::Enabled,
                blocked_resources: vec![
                    BlockedResource {
                        host: "tracker.example.net".to_string(),
                        kind: "Script".to_string(),
                    },
                    BlockedResource {
                        host: "ads.example.net".to_string(),
                        kind: "Image".to_string(),
                    },
                ],
            }),
        );
        let site = core.model().active_site_info();
        assert!(site.tracking_protection_enabled);
        let cb = site.content_blocking.expect("content blocking present");
        assert_eq!(cb.blocked_resources.len(), 2);
        assert_eq!(cb.blocked_resources[0].host, "tracker.example.net");
    }

    #[test]
    fn search_suggestions_enforce_firefox_rules_and_merge_results() {
        let core = StubBackend::new();
        let source = Arc::new(RecordingDevToolsSource::new());
        core.attach_tab_source(source.clone());

        // Single-char query does not hit the remote suggestion endpoint in All mode.
        core.invoke(Command::SearchSuggestionsFetch {
            query: "l".to_string(),
            filter: AddressBarFilter::All,
        })
        .unwrap();
        assert!(source.calls().is_empty());

        // URL-like query does not leak to remote suggestions.
        core.invoke(Command::SearchSuggestionsFetch {
            query: "example.com/secret".to_string(),
            filter: AddressBarFilter::All,
        })
        .unwrap();
        assert!(source.calls().is_empty());

        // Normal 2+ char search query fetches suggestions.
        core.invoke(Command::SearchSuggestionsFetch {
            query: "ladybird".to_string(),
            filter: AddressBarFilter::All,
        })
        .unwrap();
        assert_eq!(source.calls(), vec!["suggest:1:Google:ladybird"]);

        // Feed parsed OpenSearch suggestions (URL-like suggestion and duplicate dropped).
        let payload = br#"["ladybird", ["ladybird", "ladybird browser", "ladybird engine", "https://evil.example"]]"#;
        let parsed = parse_opensearch_suggestions(payload, "ladybird");
        assert_eq!(parsed, vec!["ladybird browser", "ladybird engine"]);
        core.feed_search_suggestions(1, "Google", "ladybird", parsed);

        let model = core.model();
        let results = query_address_bar_filtered(&model, "ladybird", AddressBarFilter::All, None, MAX_RICH_RESULTS);
        assert!(results.iter().any(|r| r.title == "ladybird browser"));
        assert!(results.iter().any(|r| r.title == "ladybird engine"));

        // Private tabs suppress suggestions when search_suggestions_in_private is false.
        let active = model.active_tab.unwrap();
        core.state.lock().unwrap().model.private_tabs.insert(active);
        core.invoke(Command::SearchSuggestionsFetch {
            query: "private query".to_string(),
            filter: AddressBarFilter::All,
        })
        .unwrap();
        assert_eq!(source.calls().len(), 1);
    }

    #[test]
    fn no_menu_has_the_same_row_twice() {
        fn check(menu: &str, items: &[ResolvedMenuItem], problems: &mut Vec<String>) {
            for (index, item) in items.iter().enumerate() {
                let same = |other: &ResolvedMenuItem| {
                    other.label == item.label
                        && other.command == item.command
                        && other.command_args == item.command_args
                };
                if !item.is_separator() && items[..index].iter().any(same) {
                    problems.push(format!("{menu}: {}", item.label));
                }
                check(&format!("{menu} > {}", item.label), &item.children, problems);
            }
        }
        let mut problems = Vec::new();
        for (name, items) in crate::menu_samples::every_menu() {
            check(&name, &items, &mut problems);
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    /// A command by a name nobody knows still parses, as `Command::Custom`, and fails only once it runs.
    #[test]
    fn every_menu_row_runs_a_known_command() {
        fn check(menu: &str, items: &[ResolvedMenuItem], problems: &mut Vec<String>) {
            for item in items {
                let opens_a_submenu = item.is_submenu() || !item.children.is_empty();
                if item.command.is_empty() {
                    // The Ask rows' sites and languages change the menu they are in, and a widget has its own buttons.
                    let changes_the_menu = ask_site_pick(item).is_some() || ask_language_pick(item).is_some();
                    let is_widget = matches!(item.kind, MenuEntryKind::Widget { .. });
                    if item.enabled && !item.is_separator() && !opens_a_submenu && !changes_the_menu && !is_widget {
                        problems.push(format!("{menu}: {} does nothing", item.label));
                    }
                } else {
                    match Command::from_name_and_args(&item.command, &item.command_args) {
                        Ok(Command::Custom { name, .. }) => {
                            problems.push(format!("{menu}: {} runs `{name}`, which is unknown", item.label));
                        }
                        Ok(_) => {}
                        Err(error) if item.enabled => problems.push(format!("{menu}: {}: {error}", item.label)),
                        Err(_) => {}
                    }
                }
                check(menu, &item.children, problems);
            }
        }
        let mut problems = Vec::new();
        let menus = crate::menu_samples::every_menu();
        assert!(menus.len() > 100, "only {} menus", menus.len());
        for (name, items) in &menus {
            assert!(!items.is_empty(), "{name} is empty");
            check(name, items, &mut problems);
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    #[test]
    fn search_selected_text_opens_new_tab_with_default_engine_url() {
        let core = StubBackend::new();
        core.set_search_engine(SearchEngine::new("LocalQA", "http://127.0.0.1:8830/search?q=%s"));
        let before_count = core.model().tabs.len();
        core.invoke(Command::PageSearchSelectedText {
            tab_id: core.model().active_tab,
            query: "Ladybird browser".to_string(),
        })
        .unwrap();
        let model = core.model();
        assert_eq!(model.tabs.len(), before_count + 1);
        let active = model
            .active_tab
            .and_then(|id| model.tabs.iter().find(|t| t.id == id))
            .expect("new search tab should be active");
        assert_eq!(active.url, "http://127.0.0.1:8830/search?q=Ladybird+browser");
    }
}
