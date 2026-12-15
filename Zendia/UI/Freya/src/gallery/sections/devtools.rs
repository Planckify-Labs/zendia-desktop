/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Gallery section showcasing Developer Tools, Task Manager, Compositor Layers, Crash Overlays & Crash Report Review,
//! WebCompat Report, Standard Keyboard Shortcuts, Content Blocking Site Panel, and Search Suggestions.

use crate::gallery::registry::GalleryCore;
use crate::gallery::sections::{demo_card, glass_backdrop, state_caption};
use crate::ui::chrome::address_bar::{AddressBarMode, FloatingAddressBarCard, SiteDataPanelCard};
use crate::ui::chrome::menus::AppMenuInteractive;
use crate::ui::devtools::{
    CompositorLayersView, CrashReportsCard, DevToolsBanner, DevToolsDockPane, PerformanceMonitorBar, ShortcutsCard,
    TaskManagerView, WebCompatReportCard,
};
use crate::ui::page::crash_overlay::CrashOverlay;
use freya::prelude::*;
use std::sync::Arc;
use zendia_browser_core::BrowserCore;
use zendia_browser_core::address_bar::SearchSuggestionsState;
use zendia_browser_core::crash_reports::{
    ReportReviewStatus, ReportSubmissionStage, TabCrashOverlay, WebCompatReportDraft, sample_crash_report_summary,
};
use zendia_browser_core::devtools::{
    sample_compositor_layers_snapshot, sample_process_snapshots, sample_tab_performance_stats,
};
use zendia_browser_core::menus::build_app_menu;
use zendia_browser_core::model::TabId;
use zendia_browser_core::site_info::{BlockedResource, ContentBlockingStatus, SiteInfo, TabContentBlocking};
use zendia_keymap::KeyTable;

/// Gallery section for DevTools, Task Manager, Compositor Layers, Crash Reports, Content Blocking, and Search Suggestions.
#[derive(Clone)]
pub struct DevToolsSection {
    pub state_id: String,
    pub gallery_core: Arc<GalleryCore>,
    key: DiffKey,
}

impl PartialEq for DevToolsSection {
    fn eq(&self, other: &Self) -> bool {
        self.state_id == other.state_id && Arc::ptr_eq(&self.gallery_core, &other.gallery_core)
    }
}

impl KeyExt for DevToolsSection {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl DevToolsSection {
    pub fn new(state_id: impl Into<String>, gallery_core: Arc<GalleryCore>) -> Self {
        Self {
            state_id: state_id.into(),
            gallery_core,
            key: DiffKey::None,
        }
    }
}

fn configure_fixture(state_id: &str, gallery_core: &GalleryCore) {
    let mut model = super::gallery_sample_model();
    model.theme = gallery_core.stub().model().theme;
    match state_id {
        "developer-menu" => {
            model.devtools.enabled = true;
            model.devtools.port = Some(6000);
            model.devtools.shows_line_box_borders = true;
            model.devtools.shows_tab_performance_monitor = true;
            model.pending_crash_reports = vec![sample_crash_report_summary()];
        }
        "urlbar-suggestions" => {
            model.settings.search_suggestions_enabled = true;
            let engine_name = model.search_engine.name.clone();
            model.search_suggestions = SearchSuggestionsState {
                engine_name,
                query: "lady".to_string(),
                items: vec![
                    "ladybird browser".to_string(),
                    "ladybird devtools".to_string(),
                    "ladybird engine architecture".to_string(),
                    "ladybird github".to_string(),
                ],
                last_low_results_query: None,
            };
        }
        _ => {}
    }
    gallery_core.stub().replace_model(model);
}

fn sample_webcompat_draft() -> WebCompatReportDraft {
    WebCompatReportDraft {
        tab_id: TabId(1),
        url: "https://example.org/broken-grid".to_string(),
        user_agent: "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Ladybird/0.1".to_string(),
        viewport_size: (1280, 820),
        device_pixel_ratio: 1.0,
        zoom_level: 1.0,
        page_dumps: Some("DOM tree: 142 nodes\nLayout tree: 98 boxes\n".to_string()),
        page_dumps_loading: false,
        platform_features: Some("Linux x86_64 · Skia Vulkan · Site Isolation ON".to_string()),
        platform_features_loading: false,
        status: ReportReviewStatus::Reviewing,
    }
}

fn sample_blocking_site_info(status: ContentBlockingStatus, with_items: bool) -> SiteInfo {
    let mut info = SiteInfo::for_url("https://news.example.org/article");
    info.tracking_protection_enabled = status.is_enabled();
    info.content_blocking = Some(TabContentBlocking {
        site: Some("news.example.org".to_string()),
        status,
        blocked_resources: if with_items {
            vec![
                BlockedResource {
                    host: "analytics.tracker.example".to_string(),
                    kind: "script".to_string(),
                },
                BlockedResource {
                    host: "pixel.ads.example".to_string(),
                    kind: "image".to_string(),
                },
                BlockedResource {
                    host: "beacon.metrics.example".to_string(),
                    kind: "fetch".to_string(),
                },
            ]
        } else {
            Vec::new()
        },
    });
    info
}

impl Component for DevToolsSection {
    fn render(&self) -> impl IntoElement {
        let state_id = self.state_id.as_str();
        let gallery_core = Arc::clone(&self.gallery_core);
        use_hook({
            let state_id = self.state_id.clone();
            let gallery_core = Arc::clone(&gallery_core);
            move || configure_fixture(&state_id, &gallery_core)
        });

        let content: Element = match state_id {
            "banner" => demo_card(
                "DevTools Banner",
                "Liquid Glass banner rendered directly under the toolbar when Ladybird's DevTools server is enabled.",
                glass_backdrop(
                    rect()
                        .width(Size::fill())
                        .spacing(12.0)
                        .child(state_caption("ACTIVE ON PORT 6000"))
                        .child(DevToolsBanner::with_port(6000))
                        .child(state_caption("STACKED WITH PERFORMANCE MONITOR"))
                        .child(
                            rect()
                                .width(Size::fill())
                                .child(DevToolsBanner::with_port(6000))
                                .child(PerformanceMonitorBar::with_stats(sample_tab_performance_stats())),
                        ),
                ),
            ),
            "perf-monitor" => {
                let mut high_cpu = sample_tab_performance_stats();
                high_cpu.cpu_percent = Some(88.4);
                high_cpu.cpu_history = vec![22.0, 38.0, 54.0, 72.0, 86.0, 91.0, 88.4, 84.2, 88.4];
                high_cpu.other_tabs_sharing_processes = 0;
                demo_card(
                    "Tab Performance Monitor",
                    "Live per-tab CPU sparkline, memory, peak memory, network rates, FPS, and shared-process footnote.",
                    glass_backdrop(
                        rect()
                            .width(Size::fill())
                            .spacing(12.0)
                            .child(state_caption("NORMAL LOAD · SHARED PROCESS"))
                            .child(PerformanceMonitorBar::with_stats(sample_tab_performance_stats()))
                            .child(state_caption("HIGH CPU SPIKE (88.4%)"))
                            .child(PerformanceMonitorBar::with_stats(high_cpu)),
                    ),
                )
            }
            "dock-inspector" => rect()
                .width(Size::fill())
                .height(Size::px(420.0))
                .corner_radius(CornerRadius::new_all(12.0))
                .overflow(Overflow::Clip)
                .child(
                    DevToolsDockPane::new()
                        .with_snapshot(crate::devtools_client::DevToolsSnapshot::sample_for_gallery())
                        .with_panel(zendia_browser_core::devtools::DevToolsPanelTab::Inspector),
                )
                .into_element(),
            "dock-console" => rect()
                .width(Size::fill())
                .height(Size::px(420.0))
                .corner_radius(CornerRadius::new_all(12.0))
                .overflow(Overflow::Clip)
                .child(
                    DevToolsDockPane::new()
                        .with_snapshot(crate::devtools_client::DevToolsSnapshot::sample_for_gallery())
                        .with_panel(zendia_browser_core::devtools::DevToolsPanelTab::Console),
                )
                .into_element(),
            "dock-debugger" => rect()
                .width(Size::fill())
                .height(Size::px(420.0))
                .corner_radius(CornerRadius::new_all(12.0))
                .overflow(Overflow::Clip)
                .child(
                    DevToolsDockPane::new()
                        .with_snapshot(crate::devtools_client::DevToolsSnapshot::sample_for_gallery())
                        .with_panel(zendia_browser_core::devtools::DevToolsPanelTab::Debugger),
                )
                .into_element(),
            "dock-style-editor" => rect()
                .width(Size::fill())
                .height(Size::px(420.0))
                .corner_radius(CornerRadius::new_all(12.0))
                .overflow(Overflow::Clip)
                .child(
                    DevToolsDockPane::new()
                        .with_snapshot(crate::devtools_client::DevToolsSnapshot::sample_for_gallery())
                        .with_panel(zendia_browser_core::devtools::DevToolsPanelTab::StyleEditor),
                )
                .into_element(),
            "dock-accessibility" => rect()
                .width(Size::fill())
                .height(Size::px(420.0))
                .corner_radius(CornerRadius::new_all(12.0))
                .overflow(Overflow::Clip)
                .child(
                    DevToolsDockPane::new()
                        .with_snapshot(crate::devtools_client::DevToolsSnapshot::sample_for_gallery())
                        .with_panel(zendia_browser_core::devtools::DevToolsPanelTab::Accessibility),
                )
                .into_element(),
            "dock-network" => rect()
                .width(Size::fill())
                .height(Size::px(420.0))
                .corner_radius(CornerRadius::new_all(12.0))
                .overflow(Overflow::Clip)
                .child(
                    DevToolsDockPane::new()
                        .with_snapshot(crate::devtools_client::DevToolsSnapshot::sample_for_gallery())
                        .with_panel(zendia_browser_core::devtools::DevToolsPanelTab::Network),
                )
                .into_element(),
            "dock-storage" => rect()
                .width(Size::fill())
                .height(Size::px(420.0))
                .corner_radius(CornerRadius::new_all(12.0))
                .overflow(Overflow::Clip)
                .child(
                    DevToolsDockPane::new()
                        .with_snapshot(crate::devtools_client::DevToolsSnapshot::sample_for_gallery())
                        .with_panel(zendia_browser_core::devtools::DevToolsPanelTab::Storage),
                )
                .into_element(),
            "task-manager" => rect()
                .width(Size::fill())
                .height(Size::px(560.0))
                .corner_radius(CornerRadius::new_all(12.0))
                .overflow(Overflow::Clip)
                .child(
                    TaskManagerView::new()
                        .with_snapshots(sample_process_snapshots())
                        .initial_expanded(vec!["regular:ladybird.org".to_string()]),
                )
                .into_element(),
            "task-manager-filtered" => rect()
                .width(Size::fill())
                .height(Size::px(500.0))
                .corner_radius(CornerRadius::new_all(12.0))
                .overflow(Overflow::Clip)
                .child(
                    TaskManagerView::new()
                        .with_snapshots(sample_process_snapshots())
                        .initial_filter("freya"),
                )
                .into_element(),
            "compositor-layers" => rect()
                .width(Size::fill())
                .height(Size::px(540.0))
                .corner_radius(CornerRadius::new_all(12.0))
                .overflow(Overflow::Clip)
                .child(CompositorLayersView::new().with_snapshot(sample_compositor_layers_snapshot()))
                .into_element(),
            "developer-menu" => {
                let key_table = use_hook(KeyTable::standard);
                let items = build_app_menu(&gallery_core.stub().model(), Some(&key_table));
                demo_card(
                    "Developer Submenu",
                    "In-panel app menu opened to the Developer subview with live checkmarks and nested submenus.",
                    glass_backdrop(
                        rect()
                            .width(Size::fill())
                            .center()
                            .child(AppMenuInteractive::new(items, 1.0).initial_open_submenu("zendia.app.developer")),
                    ),
                )
            }
            "crash-normal" => rect()
                .width(Size::fill())
                .height(Size::px(480.0))
                .corner_radius(CornerRadius::new_all(12.0))
                .overflow(Overflow::Clip)
                .child(CrashOverlay::with_overlay(TabCrashOverlay {
                    active: true,
                    failed_url: "https://example.org/heavy-canvas".to_string(),
                    is_for_memory_limit: false,
                    crash_report_name: None,
                    crash_report_website: None,
                    report: None,
                    status: ReportReviewStatus::Reviewing,
                }))
                .into_element(),
            "crash-oom" => rect()
                .width(Size::fill())
                .height(Size::px(480.0))
                .corner_radius(CornerRadius::new_all(12.0))
                .overflow(Overflow::Clip)
                .child(CrashOverlay::with_overlay(TabCrashOverlay {
                    active: true,
                    failed_url: "https://example.org/huge-dataset".to_string(),
                    is_for_memory_limit: true,
                    crash_report_name: None,
                    crash_report_website: None,
                    report: None,
                    status: ReportReviewStatus::Reviewing,
                }))
                .into_element(),
            "crash-review" => rect()
                .width(Size::fill())
                .height(Size::px(600.0))
                .corner_radius(CornerRadius::new_all(12.0))
                .overflow(Overflow::Clip)
                .child(CrashOverlay::with_overlay(TabCrashOverlay {
                    active: true,
                    failed_url: "https://example.org/broken-layout".to_string(),
                    is_for_memory_limit: false,
                    crash_report_name: Some("2026-12-07T04-55-12Z-WebContent-abc123.txt".to_string()),
                    crash_report_website: Some("https://example.org/broken-layout".to_string()),
                    report: Some(sample_crash_report_summary()),
                    status: ReportReviewStatus::Reviewing,
                }))
                .into_element(),
            "crash-sending" => rect()
                .width(Size::fill())
                .height(Size::px(540.0))
                .corner_radius(CornerRadius::new_all(12.0))
                .overflow(Overflow::Clip)
                .child(CrashOverlay::with_overlay(TabCrashOverlay {
                    active: true,
                    failed_url: "https://example.org/broken-layout".to_string(),
                    is_for_memory_limit: false,
                    crash_report_name: Some("2026-12-07T04-55-12Z-WebContent-abc123.txt".to_string()),
                    crash_report_website: Some("https://example.org/broken-layout".to_string()),
                    report: Some(sample_crash_report_summary()),
                    status: ReportReviewStatus::Sending {
                        stage: ReportSubmissionStage::SolvingProof,
                        request_id: Some(7),
                    },
                }))
                .into_element(),
            "crash-sent" => rect()
                .width(Size::fill())
                .height(Size::px(540.0))
                .corner_radius(CornerRadius::new_all(12.0))
                .overflow(Overflow::Clip)
                .child(CrashOverlay::with_overlay(TabCrashOverlay {
                    active: true,
                    failed_url: "https://example.org/broken-layout".to_string(),
                    is_for_memory_limit: false,
                    crash_report_name: Some("2026-12-07T04-55-12Z-WebContent-abc123.txt".to_string()),
                    crash_report_website: Some("https://example.org/broken-layout".to_string()),
                    report: Some(sample_crash_report_summary()),
                    status: ReportReviewStatus::Sent {
                        receipt: "RPT-2026-0042".to_string(),
                    },
                }))
                .into_element(),
            "crash-reports-modal" => demo_card(
                "Crash Reports Modal",
                "Pending on-disk crash reports viewer with selectable report list and embedded review form.",
                glass_backdrop(
                    rect()
                        .width(Size::fill())
                        .center()
                        .child(CrashReportsCard::new().with_reports(vec![sample_crash_report_summary()])),
                ),
            ),
            "webcompat-review" => demo_card(
                "Report Website Issue",
                "WebCompat issue report dialog with editable URL, description, and engine diagnostics preview.",
                glass_backdrop(
                    rect()
                        .width(Size::fill())
                        .center()
                        .child(WebCompatReportCard::new().with_draft(sample_webcompat_draft())),
                ),
            ),
            "shortcuts" => demo_card(
                "Standard Keyboard Shortcuts",
                "Categorized shortcuts dialog opened by Help -> Keyboard Shortcuts in standard mode.",
                glass_backdrop(rect().width(Size::fill()).center().child(ShortcutsCard::new())),
            ),
            "site-panel-blocking" => demo_card(
                "Site Data Panel — Content Blocking",
                "Live Hub content blocking state: active with 3 blocked trackers (left) vs site-disabled shield (right).",
                glass_backdrop(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .main_align(Alignment::center())
                        .spacing(28.0)
                        .child(rect().spacing(6.0).child(state_caption("ENABLED · 3 BLOCKED")).child(
                            SiteDataPanelCard::new(
                                sample_blocking_site_info(ContentBlockingStatus::Enabled, true),
                                Vec::new(),
                            ),
                        ))
                        .child(rect().spacing(6.0).child(state_caption("DISABLED FOR SITE")).child(
                            SiteDataPanelCard::new(
                                sample_blocking_site_info(ContentBlockingStatus::SiteDisabled, false),
                                Vec::new(),
                            ),
                        )),
                ),
            ),
            "urlbar-suggestions" => {
                let query = use_state(|| "lady".to_string());
                let highlighted = use_state(|| Some(0usize));
                demo_card(
                    "Floating Address Bar — Search Suggestions",
                    "Merged heuristic search row + remote OpenSearch suggestions from the active search engine.",
                    glass_backdrop(
                        rect().width(Size::fill()).center().child(
                            FloatingAddressBarCard::new(query, highlighted, AddressBarMode::Normal { new_tab: false })
                                .width(680.0),
                        ),
                    ),
                )
            }
            _ => demo_card(
                "Developer Tools",
                "Unknown devtools gallery state.",
                label().text(state_id.to_string()),
            ),
        };

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(rect().width(Size::fill()).padding(Gaps::new_all(20.0)).child(content))
            .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
