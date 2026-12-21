/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Hub IPC bridge for Developer Tools, Task Manager, Tab Performance Monitor, Compositor Layers,
//! Crash Reports & WebCompat uploads (`post_report`), Undo/Redo, Copy Link to Highlight,
//! Content Blocking snapshots, and Remote Search Suggestions.

use super::HubTabAdapter;
use crate::hub;
use hub_protocol::ipc_types::hub_server::messages as server;
use hub_protocol::*;
use libipc_rust::wire::{ByteString, Utf8String};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::address_bar::{SearchEngine, parse_opensearch_suggestions};
use zendia_browser_core::commands::{Command, CommandError, CommandResult};
use zendia_browser_core::crash_reports::{
    CrashReason, ReportReviewStatus, ReportSubmissionStage, mark_crash_report_seen, prepare_report_submission,
    reports_endpoint, solve_proof_of_work,
};
use zendia_browser_core::devtools::{
    CompositorLayer, CompositorLayerNode, CompositorLayersSnapshot, CompositorTileHighlight, DebugDumpKind,
    DiscardBlockers, NavigatorCompatMode, PreferredContrast, PreferredMotion, ProcessFrameSnapshot, ProcessPageKind,
    ProcessPageSnapshot, ProcessSnapshot, ProcessTabSnapshot, ProcessType, TabPerformanceStats, VisualContextNodeKind,
};
use zendia_browser_core::model::TabId;
use zendia_browser_core::site_info::{BlockedResource, ContentBlockingStatus, TabContentBlocking};

#[derive(Clone, Debug, Default)]
pub(super) struct CachedCrashState {
    pub active: bool,
    pub failed_url: String,
    pub is_for_memory_limit: bool,
    pub crash_report_name: Option<String>,
    pub crash_report_website: Option<String>,
}

#[derive(Clone, Debug)]
struct PendingSuggestion {
    engine_name: String,
    query: String,
}

#[derive(Clone, Debug)]
enum PendingDumpTarget {
    DebugDump { title: String },
    WebCompat { tab_id: TabId },
}

#[derive(Clone)]
struct PendingReportJob {
    tab_id: Option<TabId>,
    is_webcompat: bool,
    crash_report_path: Option<PathBuf>,
    kind: &'static str,
    description: String,
    website: Option<String>,
    diagnostics_filename: String,
    diagnostics_text: String,
    submission_id: String,
    stage: ReportJobStage,
    cancel: Arc<AtomicBool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReportJobStage {
    Challenge,
    Upload,
}

#[derive(Default)]
struct UiCpuSample {
    proc_ticks: u64,
    sampled_at: Option<std::time::Instant>,
}

/// Per-adapter mutable runtime state for DevTools, suggestions, dumps, and report uploads.
#[derive(Default)]
pub(super) struct DevToolsBridgeState {
    pub crash_state: HashMap<u64, CachedCrashState>,
    pending_suggestions: HashMap<u64, PendingSuggestion>,
    pending_dumps: HashMap<u64, PendingDumpTarget>,
    pending_platform_features: HashMap<u64, TabId>,
    pending_reports: HashMap<u64, PendingReportJob>,
    active_report_cancels: HashMap<Option<TabId>, (u64, Arc<AtomicBool>)>,
    ui_cpu_sample: UiCpuSample,
    /// Actual TCP port Hub's `LibDevTools::DevToolsServer` is currently listening on, if active.
    pub hub_devtools_port: Option<u16>,
    /// Whether the user explicitly toggled DevTools on (controls whether the UI shows the DevTools banner).
    pub user_devtools_enabled: bool,
    /// Whether the background AI agent network feed requested `DevToolsServer` to stay running.
    pub agent_network_requested: bool,
    /// True after the user launched an external Firefox DevTools client (so the internal network feed yields).
    pub external_devtools_active: bool,
    /// Optional hook invoked right before launching Firefox DevTools so the internal network client disconnects first.
    pub on_yield_devtools: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Optional hook invoked when external DevTools is toggled back off so the internal network client may reconnect.
    pub on_resume_devtools: Option<Arc<dyn Fn() + Send + Sync>>,
}

fn sample_self_process_snapshot(prev: &mut UiCpuSample) -> ProcessSnapshot {
    let pid = std::process::id() as i32;
    let mut cpu_percent = 0.0f32;
    let mut memory_usage_bytes = 0u64;

    #[cfg(target_os = "linux")]
    {
        if let Ok(stat) = std::fs::read_to_string("/proc/self/stat")
            && let Some(after_comm) = stat.rsplit_once(')').map(|(_, rest)| rest)
        {
            let fields: Vec<&str> = after_comm.split_whitespace().collect();
            // After ')': field 0 is state (3), utime is 14 -> index 11, stime is 15 -> index 12.
            if let (Some(utime), Some(stime)) = (
                fields.get(11).and_then(|s| s.parse::<u64>().ok()),
                fields.get(12).and_then(|s| s.parse::<u64>().ok()),
            ) {
                let total_ticks = utime.saturating_add(stime);
                let now = std::time::Instant::now();
                if let Some(last) = prev.sampled_at {
                    let dt = now.duration_since(last).as_secs_f64();
                    if dt > 0.05 && total_ticks >= prev.proc_ticks {
                        // Linux USER_HZ is 100 ticks/sec on standard x86_64/arm64 kernels.
                        let delta_secs = (total_ticks - prev.proc_ticks) as f64 / 100.0;
                        cpu_percent = ((delta_secs / dt) * 100.0) as f32;
                    }
                }
                prev.proc_ticks = total_ticks;
                prev.sampled_at = Some(now);
            }
        }
        if let Ok(statm) = std::fs::read_to_string("/proc/self/statm")
            && let Some(rss_pages) = statm.split_whitespace().nth(1).and_then(|s| s.parse::<u64>().ok())
        {
            memory_usage_bytes = rss_pages.saturating_mul(4096);
        }
    }

    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

        let proc_handle = unsafe { GetCurrentProcess() };
        let mut creation: FILETIME = unsafe { std::mem::zeroed() };
        let mut exit: FILETIME = unsafe { std::mem::zeroed() };
        let mut kernel: FILETIME = unsafe { std::mem::zeroed() };
        let mut user: FILETIME = unsafe { std::mem::zeroed() };
        if unsafe { GetProcessTimes(proc_handle, &mut creation, &mut exit, &mut kernel, &mut user) } != 0 {
            let ft_to_u64 = |ft: FILETIME| (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
            // 100-nanosecond ticks.
            let total_ticks = ft_to_u64(kernel).saturating_add(ft_to_u64(user));
            let now = std::time::Instant::now();
            if let Some(last) = prev.sampled_at {
                let dt = now.duration_since(last).as_secs_f64();
                if dt > 0.05 && total_ticks >= prev.proc_ticks {
                    let delta_secs = (total_ticks - prev.proc_ticks) as f64 / 10_000_000.0;
                    cpu_percent = ((delta_secs / dt) * 100.0) as f32;
                }
            }
            prev.proc_ticks = total_ticks;
            prev.sampled_at = Some(now);
        }
        let mut pmc: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
        pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        if unsafe { K32GetProcessMemoryInfo(proc_handle, &mut pmc, pmc.cb) } != 0 {
            memory_usage_bytes = pmc.WorkingSetSize as u64;
        }
    }

    ProcessSnapshot {
        child_id: 0,
        pid,
        process_type: ProcessType::UI,
        is_private: false,
        title: Some("Zendia UI".to_string()),
        site_url: None,
        owner_child_id: None,
        cpu_percent,
        memory_usage_bytes,
        page: None,
        tabs: Vec::new(),
        frames: Vec::new(),
    }
}

pub(super) fn convert_content_blocking(snap: &WebView_ContentBlockingSnapshot) -> TabContentBlocking {
    let status = match snap.state {
        WebView_ContentBlockingState::Unavailable => ContentBlockingStatus::Unavailable,
        WebView_ContentBlockingState::Disabled => ContentBlockingStatus::Disabled,
        WebView_ContentBlockingState::SiteDisabled => ContentBlockingStatus::SiteDisabled,
        WebView_ContentBlockingState::Enabled => ContentBlockingStatus::Enabled,
        WebView_ContentBlockingState::NoRules => ContentBlockingStatus::NoRules,
    };
    let blocked_resources = snap
        .blocked_resources
        .iter()
        .map(|r| BlockedResource {
            host: r.host.as_str().unwrap_or_default().to_string(),
            kind: r.kind.as_str().unwrap_or_default().to_string(),
        })
        .collect();
    TabContentBlocking {
        site: snap
            .site
            .as_ref()
            .and_then(|s| s.as_str().ok())
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        status,
        blocked_resources,
    }
}

fn convert_process_type(t: WebView_ProcessType) -> ProcessType {
    match t {
        WebView_ProcessType::Browser => ProcessType::Browser,
        WebView_ProcessType::UI => ProcessType::UI,
        WebView_ProcessType::Hub => ProcessType::Hub,
        WebView_ProcessType::Compositor => ProcessType::Compositor,
        WebView_ProcessType::WebContent => ProcessType::WebContent,
        WebView_ProcessType::RequestServer => ProcessType::RequestServer,
        WebView_ProcessType::ImageDecoder => ProcessType::ImageDecoder,
        WebView_ProcessType::MediaServer => ProcessType::MediaServer,
        WebView_ProcessType::AudioServer => ProcessType::AudioServer,
        WebView_ProcessType::CameraServer => ProcessType::CameraServer,
        WebView_ProcessType::VideoDecoderServer => ProcessType::VideoDecoderServer,
        WebView_ProcessType::WebRTCClient => ProcessType::WebRTCClient,
        WebView_ProcessType::CdmServer => ProcessType::MediaServer,
    }
}

fn convert_page_kind(k: WebView_ProcessPageKind) -> ProcessPageKind {
    match k {
        WebView_ProcessPageKind::TopLevel => ProcessPageKind::TopLevel,
        WebView_ProcessPageKind::Frame => ProcessPageKind::Frame,
    }
}

fn convert_page_snapshot(p: &WebView_ProcessPageSnapshot) -> ProcessPageSnapshot {
    ProcessPageSnapshot {
        view_id: p.view_id,
        url: p.url.as_str().to_string(),
        kind: convert_page_kind(p.kind),
    }
}

fn convert_process_snapshot(s: WebView_ProcessSnapshot) -> ProcessSnapshot {
    ProcessSnapshot {
        child_id: s.child_id,
        pid: s.pid,
        process_type: convert_process_type(s.r#type),
        is_private: s.is_private == WebView_IsPrivate::Yes,
        title: s.title.map(|t| t.to_string_lossy()),
        site_url: s.site_url.map(|u| u.as_str().to_string()),
        owner_child_id: s.owner_child_id,
        cpu_percent: s.cpu_percent,
        memory_usage_bytes: s.memory_usage_bytes,
        page: s.page.as_ref().map(convert_page_snapshot),
        tabs: s
            .tabs
            .into_iter()
            .map(|t| ProcessTabSnapshot {
                title: t.title.to_string_lossy(),
                page: convert_page_snapshot(&t.page),
                discard_blockers_under_memory_pressure: DiscardBlockers(t.discard_blockers_under_memory_pressure.0),
                discard_blockers_after_inactivity: t.discard_blockers_after_inactivity.map(|b| DiscardBlockers(b.0)),
                seconds_until_discarded_after_inactivity: t.seconds_until_discarded_after_inactivity,
            })
            .collect(),
        frames: s
            .frames
            .into_iter()
            .map(|f| ProcessFrameSnapshot {
                url: f.url.as_str().to_string(),
                is_sandboxed: f.is_sandboxed,
            })
            .collect(),
    }
}

fn convert_performance_stats(stats: WebView_TabPerformanceStats) -> TabPerformanceStats {
    TabPerformanceStats {
        cpu_percent: stats.cpu_percent,
        memory_bytes: stats.memory_bytes,
        peak_memory_bytes: stats.peak_memory_bytes,
        download_bytes_per_second: stats.download_bytes_per_second,
        upload_bytes_per_second: stats.upload_bytes_per_second,
        frames_per_second: stats.frames_per_second,
        cpu_history: stats.cpu_history,
        other_tabs_sharing_processes: stats.other_tabs_sharing_processes,
    }
}

fn convert_compositor_layers(desc: Compositing_CompositorLayersDescription) -> CompositorLayersSnapshot {
    CompositorLayersSnapshot {
        layers: desc
            .layers
            .into_iter()
            .map(|l| CompositorLayer {
                id: l.id,
                name: l.name.as_str().unwrap_or_default().to_string(),
                details: l.details.as_str().unwrap_or_default().to_string(),
                rgb_of_outline: l.rgb_of_outline,
                hidden: l.hidden,
                visible_rect: (
                    l.visible_rect_in_viewport.x,
                    l.visible_rect_in_viewport.y,
                    l.visible_rect_in_viewport.width,
                    l.visible_rect_in_viewport.height,
                ),
                nodes: l
                    .nodes
                    .into_iter()
                    .map(|n| CompositorLayerNode {
                        kind: match n.kind {
                            Compositing_VisualContextNodeKind::Spatial => VisualContextNodeKind::Spatial,
                            Compositing_VisualContextNodeKind::Effect => VisualContextNodeKind::Effect,
                        },
                        index: n.index,
                        element: n.element.as_str().unwrap_or_default().to_string(),
                    })
                    .collect(),
                tiles_rastered_since_reset: l.tiles_rastered_since_reset,
                raster_causes_since_reset: l.raster_causes_since_reset.as_str().unwrap_or_default().to_string(),
            })
            .collect(),
        notes: desc
            .notes
            .into_iter()
            .filter_map(|s| s.as_str().ok().map(str::to_string))
            .collect(),
        summary_of_last_frame: desc.summary_of_last_frame.as_str().unwrap_or_default().to_string(),
        tile_highlights: desc
            .tile_highlights
            .into_iter()
            .map(|h| CompositorTileHighlight {
                raster_cause: h.raster_cause.as_str().unwrap_or_default().to_string(),
                rgb: h.rgb,
            })
            .collect(),
        summary_since_reset: desc.summary_since_reset.as_str().unwrap_or_default().to_string(),
        visual_context_tree_structural_epoch: desc.visual_context_tree_structural_epoch,
    }
}

fn generate_submission_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    format!("{nanos:024x}{pid:08x}")
}

impl HubTabAdapter {
    pub(super) fn sync_view_state_devtools(&self, view_id: u64, state: &Hub_ViewState) {
        let tab_id = self.tab_id_for_view(view_id);
        // Content blocking snapshot
        let blocking = convert_content_blocking(&state.content_blocking_snapshot);
        if blocking.status != ContentBlockingStatus::Unavailable || !blocking.blocked_resources.is_empty() {
            self.core.feed_content_blocking(tab_id, Some(blocking));
        }

        // Crash overlay state
        let cached = CachedCrashState {
            active: state.crash_overlay_active,
            failed_url: state.crash_overlay_failed_url.as_str().unwrap_or_default().to_string(),
            is_for_memory_limit: state.crash_overlay_is_for_memory_limit,
            crash_report_name: state
                .crash_report_name
                .as_ref()
                .map(|b| String::from_utf8_lossy(&b.0).into_owned())
                .filter(|s| !s.is_empty()),
            crash_report_website: state
                .crash_report_website
                .as_ref()
                .and_then(|s| s.as_str().ok())
                .filter(|s| !s.is_empty())
                .map(str::to_string),
        };
        let was_active = {
            let mut dt = self.devtools.lock().unwrap_or_else(|e| e.into_inner());
            let prev = dt.crash_state.get(&view_id).is_some_and(|c| c.active);
            dt.crash_state.insert(view_id, cached.clone());
            prev
        };
        if cached.active || was_active {
            let reason = if cached.is_for_memory_limit {
                CrashReason::ExceededMemoryLimit
            } else {
                CrashReason::ProcessCrash
            };
            self.core.feed_crash_overlay(
                tab_id,
                cached.active,
                reason,
                Some(cached.failed_url),
                cached.crash_report_name,
                cached.crash_report_website,
            );
        }
    }

    /// Registers callbacks used when an external DevTools client needs the single `DevToolsServer` slot.
    pub fn set_devtools_yield_hooks(
        &self,
        on_yield: Arc<dyn Fn() + Send + Sync>,
        on_resume: Arc<dyn Fn() + Send + Sync>,
    ) {
        let mut dt = self.devtools.lock().unwrap_or_else(|e| e.into_inner());
        dt.on_yield_devtools = Some(on_yield);
        dt.on_resume_devtools = Some(on_resume);
    }

    /// The port of Hub's `LibDevTools::DevToolsServer` for the AI agent's network feed, while the user has DevTools on.
    /// `None` when DevTools is off or an external DevTools client owns the single connection slot.
    pub fn ensure_background_devtools_for_network(&self) -> Option<u16> {
        // NB: The DevTools server is an unauthenticated TCP port that any local program can use to read and drive
        //     pages, so only the user turns it on (the DevTools banner shows while it is). The agent's network feed
        //     uses it only then; otherwise it falls back to the Automation World's fetch/XHR capture.
        let mut dt = self.devtools.lock().unwrap_or_else(|e| e.into_inner());
        if dt.external_devtools_active || !dt.user_devtools_enabled {
            return None;
        }
        dt.agent_network_requested = true;
        dt.hub_devtools_port
    }

    pub fn on_devtools_enabled(&self, port: u16) {
        let show_user = {
            let mut dt = self.devtools.lock().unwrap_or_else(|e| e.into_inner());
            dt.hub_devtools_port = Some(port);
            dt.user_devtools_enabled
        };
        if show_user {
            self.core.feed_devtools_enabled(port);
        }
    }

    pub fn on_devtools_disabled(&self) {
        let resume_cb = {
            let mut dt = self.devtools.lock().unwrap_or_else(|e| e.into_inner());
            dt.hub_devtools_port = None;
            dt.user_devtools_enabled = false;
            dt.external_devtools_active = false;
            dt.on_resume_devtools.clone()
        };
        if let Some(cb) = resume_cb {
            cb();
        }
        self.core.feed_devtools_disabled();
    }

    pub fn on_tab_performance_stats(&self, view_id: u64, stats: WebView_TabPerformanceStats) {
        let tab_id = self.tab_id_for_view(view_id);
        self.core
            .feed_tab_performance_stats(tab_id, Some(convert_performance_stats(stats)));
    }

    pub fn on_compositor_layers_change(&self, view_id: u64, layers: Compositing_CompositorLayersDescription) {
        let tab_id = self.tab_id_for_view(view_id);
        self.core
            .feed_compositor_layers(tab_id, Some(convert_compositor_layers(layers)));
    }

    pub fn on_crash_overlay_state_change(&self, view_id: u64, active: bool) {
        let tab_id = self.tab_id_for_view(view_id);
        let cached = {
            let mut dt = self.devtools.lock().unwrap_or_else(|e| e.into_inner());
            let entry = dt.crash_state.entry(view_id).or_default();
            entry.active = active;
            entry.clone()
        };
        let reason = if cached.is_for_memory_limit {
            CrashReason::ExceededMemoryLimit
        } else {
            CrashReason::ProcessCrash
        };
        self.core.feed_crash_overlay(
            tab_id,
            active,
            reason,
            (!cached.failed_url.is_empty()).then_some(cached.failed_url),
            cached.crash_report_name,
            cached.crash_report_website,
        );
    }

    pub fn on_crash_report_saved(&self, view_id: u64) {
        let tab_id = self.tab_id_for_view(view_id);
        let (mut name, mut website) = {
            let dt = self.devtools.lock().unwrap_or_else(|e| e.into_inner());
            dt.crash_state
                .get(&view_id)
                .map(|c| (c.crash_report_name.clone(), c.crash_report_website.clone()))
                .unwrap_or((None, None))
        };
        if name.is_none()
            && let Ok(desc) = hub::connection().send_sync(server::ViewDescription { view_id })
        {
            self.sync_view_state_devtools(view_id, &desc.state);
            name = desc
                .state
                .crash_report_name
                .map(|b| String::from_utf8_lossy(&b.0).into_owned())
                .filter(|s| !s.is_empty());
            website = desc
                .state
                .crash_report_website
                .and_then(|s| s.as_str().ok().map(str::to_string))
                .filter(|s| !s.is_empty());
        }
        if let Some(report_name) = name {
            self.core.feed_crash_report_saved(tab_id, report_name, website);
        } else {
            self.core.feed_crash_reports_changed();
        }
    }

    pub fn on_crash_reports_changed(&self) {
        self.core.feed_crash_reports_changed();
    }

    pub fn on_link_to_highlight(&self, view_id: u64, url: Option<URL_URL>) {
        let tab_id = self.tab_id_for_view(view_id);
        let url_str = url.map(|u| u.as_str().to_string()).filter(|s| !s.is_empty());
        self.core.feed_link_to_highlight(tab_id, url_str);
    }

    pub fn on_content_blocking_change(&self, view_id: u64, snapshot: WebView_ContentBlockingSnapshot) {
        let tab_id = self.tab_id_for_view(view_id);
        self.core
            .feed_content_blocking(tab_id, Some(convert_content_blocking(&snapshot)));
    }

    pub fn on_request_website_issue_report(&self, view_id: u64) {
        let tab_id = self.tab_id_for_view(view_id);
        let _ = self.core.invoke(Command::PageReportIssue { tab_id: Some(tab_id) });
    }

    pub fn on_page_dumps(&self, _view_id: u64, request_id: u64, dumps: Option<Utf8String>) {
        let target = {
            let mut dt = self.devtools.lock().unwrap_or_else(|e| e.into_inner());
            dt.pending_dumps.remove(&request_id)
        };
        let text = dumps
            .and_then(|s| s.as_str().ok().map(str::to_string))
            .unwrap_or_default();
        match target {
            Some(PendingDumpTarget::WebCompat { tab_id }) => {
                self.core.feed_webcompat_diagnostics(tab_id, Some(text), None);
            }
            Some(PendingDumpTarget::DebugDump { title }) => {
                self.core.feed_page_dump(title.clone(), text.clone());
                let bytes = text.len();
                let _ = self.core.invoke(Command::ToastShow {
                    message: format!("{title} captured ({bytes} bytes)"),
                    timeout_ms: Some(3000),
                    action_label: None,
                    action_command: None,
                });
            }
            None => {}
        }
    }

    pub fn on_platform_features_description(&self, request_id: u64, description: ByteString) {
        let tab_id = {
            let mut dt = self.devtools.lock().unwrap_or_else(|e| e.into_inner());
            dt.pending_platform_features.remove(&request_id)
        };
        if let Some(tab_id) = tab_id {
            let text = String::from_utf8_lossy(&description.0).into_owned();
            self.core.feed_webcompat_diagnostics(tab_id, None, Some(text));
        }
    }

    pub fn on_request_finished(
        self: &Arc<Self>,
        request_id: u64,
        had_network_error: bool,
        response_code: Option<u32>,
        _response_headers: Vec<HTTP_Header>,
        body: ByteString,
    ) {
        let suggestion = {
            let mut dt = self.devtools.lock().unwrap_or_else(|e| e.into_inner());
            dt.pending_suggestions.remove(&request_id)
        };
        if let Some(sug) = suggestion {
            if had_network_error || !response_code.is_some_and(|c| (200..300).contains(&c)) {
                self.core.feed_search_suggestions_failed(request_id);
                return;
            }
            let items = parse_opensearch_suggestions(&body.0, &sug.query);
            self.core
                .feed_search_suggestions(request_id, &sug.engine_name, &sug.query, items);
            return;
        }

        let report = {
            let mut dt = self.devtools.lock().unwrap_or_else(|e| e.into_inner());
            dt.pending_reports.remove(&request_id)
        };
        if let Some(job) = report {
            self.handle_report_request_finished(job, had_network_error, response_code, body.0);
        }
    }

    fn handle_report_request_finished(
        self: &Arc<Self>,
        job: PendingReportJob,
        had_network_error: bool,
        response_code: Option<u32>,
        body: Vec<u8>,
    ) {
        if job.cancel.load(Ordering::Relaxed) {
            return;
        }
        let code = response_code.unwrap_or(0);
        if had_network_error || !(200..300).contains(&code) {
            let msg = if had_network_error {
                "Network error while contacting report server".to_string()
            } else {
                let snippet = String::from_utf8_lossy(&body);
                let snippet = snippet.trim();
                if snippet.is_empty() {
                    format!("Report server returned HTTP {code}")
                } else {
                    format!(
                        "Report server returned HTTP {code}: {}",
                        &snippet[..snippet.len().min(160)]
                    )
                }
            };
            self.core.feed_report_submission_status(
                job.tab_id,
                job.is_webcompat,
                ReportReviewStatus::Failed { message: msg },
            );
            return;
        }

        match job.stage {
            ReportJobStage::Challenge => {
                let parsed: serde_json::Value = match serde_json::from_slice(&body) {
                    Ok(v) => v,
                    Err(err) => {
                        self.core.feed_report_submission_status(
                            job.tab_id,
                            job.is_webcompat,
                            ReportReviewStatus::Failed {
                                message: format!("Invalid challenge response: {err}"),
                            },
                        );
                        return;
                    }
                };
                let challenge_id = parsed
                    .get("challenge_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let seed = parsed
                    .get("seed")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let difficulty = parsed
                    .get("difficulty")
                    .or_else(|| parsed.get("expected_work"))
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0);
                if challenge_id.is_empty() || seed.is_empty() {
                    self.core.feed_report_submission_status(
                        job.tab_id,
                        job.is_webcompat,
                        ReportReviewStatus::Failed {
                            message: "Challenge response missing required fields".to_string(),
                        },
                    );
                    return;
                }

                self.core.feed_report_submission_status(
                    job.tab_id,
                    job.is_webcompat,
                    ReportReviewStatus::Sending {
                        stage: ReportSubmissionStage::SolvingProof,
                        request_id: None,
                    },
                );

                let adapter = Arc::clone(self);
                std::thread::spawn(move || {
                    let prepared = prepare_report_submission(
                        &job.submission_id,
                        job.kind,
                        &job.description,
                        job.website.as_deref(),
                        &job.diagnostics_filename,
                        &job.diagnostics_text,
                    );
                    let Some(nonce) = solve_proof_of_work(&seed, difficulty, &job.cancel) else {
                        return;
                    };
                    if job.cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    let req_id = adapter.next_request_id.fetch_add(1, Ordering::Relaxed);
                    let mut next_job = job.clone();
                    next_job.stage = ReportJobStage::Upload;
                    {
                        let mut dt = adapter.devtools.lock().unwrap_or_else(|e| e.into_inner());
                        dt.pending_reports.insert(req_id, next_job);
                        dt.active_report_cancels
                            .insert(job.tab_id, (req_id, Arc::clone(&job.cancel)));
                    }
                    adapter.core.feed_report_submission_status(
                        job.tab_id,
                        job.is_webcompat,
                        ReportReviewStatus::Sending {
                            stage: ReportSubmissionStage::Sending,
                            request_id: Some(req_id),
                        },
                    );
                    let url = URL_URL::from_serialization(format!("{}/v1/reports", reports_endpoint()));
                    let headers = vec![
                        HTTP_Header {
                            name: ByteString(b"Content-Type".to_vec()),
                            value: ByteString(prepared.content_type.into_bytes()),
                        },
                        HTTP_Header {
                            name: ByteString(b"X-Challenge-Id".to_vec()),
                            value: ByteString(challenge_id.into_bytes()),
                        },
                        HTTP_Header {
                            name: ByteString(b"X-Challenge-Nonce".to_vec()),
                            value: ByteString(nonce.to_string().into_bytes()),
                        },
                        HTTP_Header {
                            name: ByteString(b"X-Manifest-Digest".to_vec()),
                            value: ByteString(prepared.manifest_digest.into_bytes()),
                        },
                    ];
                    hub::connection().post_or_log(server::PostReport {
                        request_id: req_id,
                        url,
                        headers,
                        body: ByteString(prepared.multipart_body),
                    });
                });
            }
            ReportJobStage::Upload => {
                if let Some(path) = job.crash_report_path.as_deref()
                    && let (Some(dir), Some(fname)) = (path.parent(), path.file_name().and_then(|n| n.to_str()))
                {
                    let _ = mark_crash_report_seen(dir, fname);
                }
                let receipt = serde_json::from_slice::<serde_json::Value>(&body)
                    .ok()
                    .and_then(|v| {
                        v.get("report_id")
                            .or_else(|| v.get("id"))
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_string)
                    })
                    .unwrap_or_else(|| "Report submitted".to_string());
                self.core.feed_report_submission_status(
                    job.tab_id,
                    job.is_webcompat,
                    ReportReviewStatus::Sent { receipt },
                );
            }
        }
    }

    pub fn node_picker_hover(&self, view_id: u64, x: i32, y: i32) {
        hub::connection().post_or_log(server::ViewNodePickerHover {
            view_id,
            position: Web_DevicePixelPoint { x, y },
        });
    }

    pub fn node_picker_pick(&self, view_id: u64, x: i32, y: i32) {
        hub::connection().post_or_log(server::ViewNodePickerPick {
            view_id,
            position: Web_DevicePixelPoint { x, y },
        });
    }

    pub fn node_picker_preview(&self, view_id: u64, x: i32, y: i32) {
        hub::connection().post_or_log(server::ViewNodePickerPreview {
            view_id,
            position: Web_DevicePixelPoint { x, y },
        });
    }

    pub fn node_picker_cancel(&self, view_id: u64) {
        hub::connection().post_or_log(server::ViewNodePickerCancel { view_id });
    }

    pub fn node_picker_clear(&self, view_id: u64) {
        hub::connection().post_or_log(server::ViewClearNodePicker { view_id });
    }

    // --- TabSource implementation helpers ---

    pub(super) fn do_toggle_devtools_enabled(&self) -> CommandResult {
        enum ToggleAction {
            SendHubToggle,
            ShowExistingPort(u16),
        }
        let action = {
            let mut dt = self.devtools.lock().unwrap_or_else(|e| e.into_inner());
            if !dt.user_devtools_enabled {
                dt.user_devtools_enabled = true;
                if let Some(port) = dt.hub_devtools_port {
                    ToggleAction::ShowExistingPort(port)
                } else {
                    ToggleAction::SendHubToggle
                }
            } else {
                dt.user_devtools_enabled = false;
                dt.external_devtools_active = false;
                // Turning DevTools off closes the server, even while the agent's network feed used it.
                ToggleAction::SendHubToggle
            }
        };
        match action {
            ToggleAction::SendHubToggle => {
                hub::connection().post_or_log(server::ToggleDevtoolsEnabled);
            }
            ToggleAction::ShowExistingPort(port) => {
                self.core.feed_devtools_enabled(port);
            }
        }
        Ok(())
    }

    /// Yields the background agent network RDP feed so Zendia's native docked DevTools can connect cleanly.
    pub fn yield_devtools_for_dock(&self) {
        let yield_cb = {
            let mut dt = self.devtools.lock().unwrap_or_else(|e| e.into_inner());
            dt.external_devtools_active = true;
            dt.on_yield_devtools.clone()
        };
        if let Some(cb) = yield_cb {
            cb();
        }
    }

    /// Resumes the background agent network RDP feed after Zendia's native docked DevTools disconnects.
    pub fn resume_devtools_after_dock(&self) {
        let resume_cb = {
            let mut dt = self.devtools.lock().unwrap_or_else(|e| e.into_inner());
            dt.external_devtools_active = false;
            dt.on_resume_devtools.clone()
        };
        if let Some(cb) = resume_cb {
            cb();
        }
    }

    pub(super) fn do_launch_devtools_client(&self, active_tab_id: Option<TabId>) -> CommandResult {
        let yield_cb = {
            let mut dt = self.devtools.lock().unwrap_or_else(|e| e.into_inner());
            dt.external_devtools_active = true;
            dt.on_yield_devtools.clone()
        };
        if let Some(cb) = yield_cb {
            cb();
        }
        if let Some(tab_id) = active_tab_id
            && let Ok(view_id) = self.view_id_for_tab(tab_id, "devtools.launch_client")
        {
            hub::connection().post_or_log(server::ActiveViewChanged { view_id: Some(view_id) });
        }
        hub::connection().post_or_log(server::LaunchDevtoolsClient);
        Ok(())
    }

    pub(super) fn do_request_process_snapshots(&self) -> CommandResult {
        let reply = hub::connection()
            .send_sync(server::ProcessSnapshots)
            .map_err(|err| CommandError::Failed(format!("process_snapshots failed: {err}")))?;
        let self_snap = {
            let mut dt = self.devtools.lock().unwrap_or_else(|e| e.into_inner());
            sample_self_process_snapshot(&mut dt.ui_cpu_sample)
        };
        let mut snapshots = Vec::with_capacity(reply.processes.len() + 1);
        snapshots.push(self_snap);
        for proc_snap in reply.processes {
            snapshots.push(convert_process_snapshot(proc_snap));
        }
        self.core.feed_process_snapshots(snapshots);
        Ok(())
    }

    pub(super) fn do_terminate_process(&self, pid: i64) -> CommandResult {
        let model = self.core.model();
        let target = model
            .process_snapshots
            .iter()
            .find(|p| i64::from(p.pid) == pid || (pid > 0 && p.child_id == pid as u64));
        let Some(snap) = target else {
            return Err(CommandError::TargetNotFound {
                command: "task_manager.terminate".to_string(),
                target: format!("process {pid}"),
            });
        };
        if snap.child_id == 0 || !snap.process_type.can_terminate() {
            return Err(CommandError::Failed(format!(
                "Cannot terminate {} process (PID {})",
                snap.process_type.label(),
                snap.pid
            )));
        }
        let child_id = snap.child_id;
        drop(model);
        let reply = hub::connection()
            .send_sync(server::TerminateProcess { child_id })
            .map_err(|err| CommandError::Failed(format!("terminate_process failed: {err}")))?;
        if !reply.terminated {
            return Err(CommandError::Failed(format!("Process {pid} could not be terminated")));
        }
        let _ = self.do_request_process_snapshots();
        Ok(())
    }

    pub(super) fn do_set_shows_line_box_borders(&self, enabled: bool) -> CommandResult {
        hub::connection().post_or_log(server::SetShowsLineBoxBorders { shows: enabled });
        Ok(())
    }

    pub(super) fn do_set_shows_caret_hit_test_debug_overlay(&self, enabled: bool) -> CommandResult {
        hub::connection().post_or_log(server::SetShowsCaretHitTestDebugOverlay { shows: enabled });
        Ok(())
    }

    pub(super) fn do_set_shows_compositor_layers(&self, enabled: bool) -> CommandResult {
        hub::connection().post_or_log(server::SetShowsCompositorLayers { shows: enabled });
        Ok(())
    }

    pub(super) fn do_set_shows_tab_performance_monitor(&self, enabled: bool) -> CommandResult {
        self.post_settings_change(serde_json::json!({
            "configVariables": {
                "debug.ui.show_tab_performance_monitor": enabled,
            }
        }));
        Ok(())
    }

    pub(super) fn do_compositor_layer_set_hidden(&self, tab_id: TabId, layer_id: u64, hidden: bool) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "devtools.compositor_layers.set_hidden")?;
        hub::connection().post_or_log(server::ViewSetCompositorLayerHidden {
            view_id,
            layer_id,
            hidden,
        });
        Ok(())
    }

    pub(super) fn do_compositor_layer_set_selected(&self, tab_id: TabId, layer_ids: &[u64]) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "devtools.compositor_layers.select")?;
        hub::connection().post_or_log(server::ViewSetSelectedCompositorLayers {
            view_id,
            layer_ids: layer_ids.to_vec(),
        });
        Ok(())
    }

    pub(super) fn do_compositor_layer_set_hovered(&self, tab_id: TabId, layer_id: Option<u64>) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "devtools.compositor_layers.hover")?;
        hub::connection().post_or_log(server::ViewSetHoveredCompositorLayer { view_id, layer_id });
        Ok(())
    }

    pub(super) fn do_compositor_layer_show_only(&self, tab_id: TabId, layer_ids: &[u64]) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "devtools.compositor_layers.show_only")?;
        hub::connection().post_or_log(server::ViewShowOnlyCompositorLayers {
            view_id,
            layer_ids: layer_ids.to_vec(),
        });
        Ok(())
    }

    pub(super) fn do_compositor_layer_show_all(&self, tab_id: TabId) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "devtools.compositor_layers.show_all")?;
        hub::connection().post_or_log(server::ViewShowAllCompositorLayers { view_id });
        Ok(())
    }

    pub(super) fn do_compositor_layer_reset_raster_counts(&self, tab_id: TabId) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "devtools.compositor_layers.reset_raster_counts")?;
        hub::connection().post_or_log(server::ViewResetCompositorLayerRasterCounts { view_id });
        Ok(())
    }

    pub(super) fn do_debug_dump(&self, tab_id: Option<TabId>, kind: DebugDumpKind) -> CommandResult {
        match kind {
            DebugDumpKind::Cookies => {
                hub::connection().post_or_log(server::DumpCookies);
                Ok(())
            }
            DebugDumpKind::GcGraph => {
                let tab_id = tab_id
                    .or(self.core.model().active_tab)
                    .ok_or_else(|| CommandError::TargetNotFound {
                        command: "devtools.dump".to_string(),
                        target: "active tab".to_string(),
                    })?;
                let view_id = self.view_id_for_tab(tab_id, "devtools.dump")?;
                hub::connection().post_or_log(server::ViewDumpGcGraph { view_id });
                Ok(())
            }
            DebugDumpKind::PageDumps => {
                let tab_id = tab_id
                    .or(self.core.model().active_tab)
                    .ok_or_else(|| CommandError::TargetNotFound {
                        command: "devtools.dump".to_string(),
                        target: "active tab".to_string(),
                    })?;
                let view_id = self.view_id_for_tab(tab_id, "devtools.dump")?;
                let request_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
                {
                    let mut dt = self.devtools.lock().unwrap_or_else(|e| e.into_inner());
                    dt.pending_dumps.insert(
                        request_id,
                        PendingDumpTarget::DebugDump {
                            title: kind.label().to_string(),
                        },
                    );
                }
                hub::connection().post_or_log(server::ViewRequestPageDumps { view_id, request_id });
                Ok(())
            }
            other => {
                let tab_id = tab_id
                    .or(self.core.model().active_tab)
                    .ok_or_else(|| CommandError::TargetNotFound {
                        command: "devtools.dump".to_string(),
                        target: "active tab".to_string(),
                    })?;
                let view_id = self.view_id_for_tab(tab_id, "devtools.dump")?;
                if let Some(req) = other.debug_request_name() {
                    hub::connection().post_or_log(server::ViewDebugRequest {
                        view_id,
                        request: ByteString(req.as_bytes().to_vec()),
                        argument: ByteString(Vec::new()),
                    });
                }
                Ok(())
            }
        }
    }

    pub(super) fn do_debug_collect_garbage(&self, tab_id: TabId) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "devtools.collect_garbage")?;
        hub::connection().post_or_log(server::ViewDebugRequest {
            view_id,
            request: ByteString(b"collect-garbage".to_vec()),
            argument: ByteString(Vec::new()),
        });
        Ok(())
    }

    pub(super) fn do_debug_report_leaked_documents(&self, tab_id: TabId) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "devtools.report_leaked_documents")?;
        hub::connection().post_or_log(server::ViewDebugRequest {
            view_id,
            request: ByteString(b"report-leaked-documents".to_vec()),
            argument: ByteString(Vec::new()),
        });
        Ok(())
    }

    pub(super) fn do_debug_crash_current_page(&self, tab_id: TabId) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "devtools.crash_page")?;
        hub::connection().post_or_log(server::ViewDebugRequest {
            view_id,
            request: ByteString(b"crash-web-content".to_vec()),
            argument: ByteString(Vec::new()),
        });
        Ok(())
    }

    pub(super) fn do_debug_crash_compositor(&self) -> CommandResult {
        hub::connection().post_or_log(server::CrashCompositorProcess);
        Ok(())
    }

    pub(super) fn do_set_user_agent(&self, user_agent: &str) -> CommandResult {
        hub::connection().post_or_log(server::SetUserAgentString {
            user_agent: Utf8String::from(user_agent),
        });
        Ok(())
    }

    pub(super) fn do_set_navigator_compatibility_mode(&self, mode: NavigatorCompatMode) -> CommandResult {
        let ipc_mode = match mode {
            NavigatorCompatMode::Chrome => Web_NavigatorCompatibilityMode::Chrome,
            NavigatorCompatMode::Gecko => Web_NavigatorCompatibilityMode::Gecko,
            NavigatorCompatMode::WebKit => Web_NavigatorCompatibilityMode::WebKit,
        };
        hub::connection().post_or_log(server::SetNavigatorCompatibilityMode { mode: ipc_mode });
        Ok(())
    }

    pub(super) fn do_set_scripting_enabled(&self, enabled: bool) -> CommandResult {
        hub::connection().post_or_log(server::SetScriptingEnabled { enabled });
        Ok(())
    }

    pub(super) fn do_set_blocks_pop_ups(&self, enabled: bool) -> CommandResult {
        hub::connection().post_or_log(server::SetBlocksPopUps { blocks: enabled });
        Ok(())
    }

    pub(super) fn do_set_preferred_contrast(&self, contrast: PreferredContrast) -> CommandResult {
        let ipc_contrast = match contrast {
            PreferredContrast::Auto => Web_CSS_PreferredContrast::Auto,
            PreferredContrast::Less => Web_CSS_PreferredContrast::Less,
            PreferredContrast::More => Web_CSS_PreferredContrast::More,
            PreferredContrast::NoPreference => Web_CSS_PreferredContrast::NoPreference,
        };
        hub::connection().post_or_log(server::SetPreferredContrast { contrast: ipc_contrast });
        Ok(())
    }

    pub(super) fn do_set_preferred_motion(&self, motion: PreferredMotion) -> CommandResult {
        let ipc_motion = match motion {
            PreferredMotion::Auto => Web_CSS_PreferredMotion::Auto,
            PreferredMotion::NoPreference => Web_CSS_PreferredMotion::NoPreference,
            PreferredMotion::Reduce => Web_CSS_PreferredMotion::Reduce,
        };
        hub::connection().post_or_log(server::SetPreferredMotion { motion: ipc_motion });
        Ok(())
    }

    pub(super) fn do_undo(&self, tab_id: TabId) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "page.undo")?;
        hub::connection().post_or_log(server::ViewUndo { view_id });
        Ok(())
    }

    pub(super) fn do_redo(&self, tab_id: TabId) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "page.redo")?;
        hub::connection().post_or_log(server::ViewRedo { view_id });
        Ok(())
    }

    pub(super) fn do_request_search_suggestions(&self, engine_name: &str, query: &str) -> Option<u64> {
        let request_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        let is_private = {
            let model = self.core.model();
            model.active_tab.is_some_and(|id| model.private_tabs.contains(&id))
        };
        {
            let mut dt = self.devtools.lock().unwrap_or_else(|e| e.into_inner());
            dt.pending_suggestions.insert(
                request_id,
                PendingSuggestion {
                    engine_name: engine_name.to_string(),
                    query: query.to_string(),
                },
            );
        }
        hub::connection().post_or_log(server::FetchSearchSuggestions {
            request_id,
            engine_name: Utf8String::from(engine_name),
            query: Utf8String::from(query),
            is_private: if is_private {
                WebView_IsPrivate::Yes
            } else {
                WebView_IsPrivate::No
            },
        });
        Some(request_id)
    }

    pub(super) fn do_cancel_search_suggestions(&self, request_id: u64) -> CommandResult {
        {
            let mut dt = self.devtools.lock().unwrap_or_else(|e| e.into_inner());
            dt.pending_suggestions.remove(&request_id);
        }
        hub::connection().post_or_log(server::StopRequest { request_id });
        Ok(())
    }

    pub(super) fn do_sync_search_engine_settings(
        &self,
        engine: &SearchEngine,
        custom_engines: &[SearchEngine],
        suggestions_enabled: bool,
    ) -> CommandResult {
        let custom_json: Vec<serde_json::Value> = custom_engines
            .iter()
            .map(|e| {
                let mut obj = serde_json::json!({
                    "name": e.name,
                    "url": e.search_url,
                });
                if let Some(sug) = &e.suggestions_url {
                    obj["suggestionsUrl"] = serde_json::Value::String(sug.clone());
                }
                obj
            })
            .collect();
        self.post_settings_change(serde_json::json!({
            "searchEngine": {
                "custom": custom_json,
                "engine": engine.name,
                "suggestions": suggestions_enabled,
            }
        }));
        Ok(())
    }

    pub(super) fn do_submit_crash_report(
        &self,
        tab_id: Option<TabId>,
        file_path: &Path,
        description: &str,
        website: Option<&str>,
    ) -> CommandResult {
        let raw_text = std::fs::read_to_string(file_path).map_err(|err| {
            CommandError::Failed(format!("Could not read crash report {}: {err}", file_path.display()))
        })?;
        let filename = file_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("crash-report.txt")
            .to_string();
        self.start_report_submission(
            tab_id,
            false,
            Some(file_path.to_path_buf()),
            "crash",
            description,
            website,
            filename,
            raw_text,
        )
    }

    pub(super) fn do_submit_webcompat_report(
        &self,
        tab_id: TabId,
        website: &str,
        description: &str,
        diagnostics: &str,
    ) -> CommandResult {
        self.start_report_submission(
            Some(tab_id),
            true,
            None,
            "web_compat",
            description,
            Some(website),
            "web-compat-diagnostics.txt".to_string(),
            diagnostics.to_string(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn start_report_submission(
        &self,
        tab_id: Option<TabId>,
        is_webcompat: bool,
        crash_report_path: Option<PathBuf>,
        kind: &'static str,
        description: &str,
        website: Option<&str>,
        diagnostics_filename: String,
        diagnostics_text: String,
    ) -> CommandResult {
        let request_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        let submission_id = generate_submission_id();
        let cancel = Arc::new(AtomicBool::new(false));
        let job = PendingReportJob {
            tab_id,
            is_webcompat,
            crash_report_path,
            kind,
            description: description.to_string(),
            website: website.map(str::to_string),
            diagnostics_filename,
            diagnostics_text,
            submission_id: submission_id.clone(),
            stage: ReportJobStage::Challenge,
            cancel: Arc::clone(&cancel),
        };
        {
            let mut dt = self.devtools.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((prev_id, prev_cancel)) = dt.active_report_cancels.remove(&tab_id) {
                prev_cancel.store(true, Ordering::Relaxed);
                dt.pending_reports.remove(&prev_id);
                hub::connection().post_or_log(server::StopRequest { request_id: prev_id });
            }
            dt.pending_reports.insert(request_id, job);
            dt.active_report_cancels.insert(tab_id, (request_id, cancel));
        }

        self.core.feed_report_submission_status(
            tab_id,
            is_webcompat,
            ReportReviewStatus::Sending {
                stage: ReportSubmissionStage::RequestingChallenge,
                request_id: Some(request_id),
            },
        );

        let challenge_body = serde_json::json!({
            "protocol": 1,
            "kind": kind,
            "submission_id": submission_id,
        })
        .to_string();
        let url = URL_URL::from_serialization(format!("{}/v1/challenges", reports_endpoint()));
        hub::connection().post_or_log(server::PostReport {
            request_id,
            url,
            headers: vec![HTTP_Header {
                name: ByteString(b"Content-Type".to_vec()),
                value: ByteString(b"application/json".to_vec()),
            }],
            body: ByteString(challenge_body.into_bytes()),
        });
        Ok(())
    }

    pub(super) fn do_cancel_report_submission(&self, tab_id: Option<TabId>) -> CommandResult {
        let prev = {
            let mut dt = self.devtools.lock().unwrap_or_else(|e| e.into_inner());
            dt.active_report_cancels.remove(&tab_id)
        };
        if let Some((req_id, cancel)) = prev {
            cancel.store(true, Ordering::Relaxed);
            let mut dt = self.devtools.lock().unwrap_or_else(|e| e.into_inner());
            dt.pending_reports.remove(&req_id);
            drop(dt);
            hub::connection().post_or_log(server::StopRequest { request_id: req_id });
        }
        Ok(())
    }

    pub(super) fn do_request_website_issue_report(&self, tab_id: TabId) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "page.report_issue")?;
        if let Ok(desc) = hub::connection().send_sync(server::ViewPageDescription { view_id }) {
            let url = desc.url.as_str().to_string();
            let ua = desc.user_agent.as_str().unwrap_or_default().to_string();
            self.core.feed_webcompat_page_description(
                tab_id,
                url,
                ua,
                (desc.viewport_size.width, desc.viewport_size.height),
                desc.device_pixel_ratio,
                desc.zoom_level,
            );
        }
        let dumps_req_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        let features_req_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        {
            let mut dt = self.devtools.lock().unwrap_or_else(|e| e.into_inner());
            dt.pending_dumps
                .insert(dumps_req_id, PendingDumpTarget::WebCompat { tab_id });
            dt.pending_platform_features.insert(features_req_id, tab_id);
        }
        hub::connection().post_or_log(server::ViewRequestPageDumps {
            view_id,
            request_id: dumps_req_id,
        });
        hub::connection().post_or_log(server::RequestPlatformFeaturesDescription {
            request_id: features_req_id,
        });
        Ok(())
    }
}
