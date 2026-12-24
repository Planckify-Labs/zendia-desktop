/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Live per-tab performance monitor bar rendered under the toolbar when `debug.ui.show_tab_performance_monitor` is on
//! (mirrors upstream `UI/Qt/PerformanceMonitorWidget.cpp`: CPU sparkline + CPU / MEM / PEAK / ↓ / ↑ / FPS columns).

use crate::ui::core_view::use_core;
use crate::ui::kit::{Icon, IconSize, surface_glass};
use crate::ui::theme::{ResolvedScheme, ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::devtools::TabPerformanceStats;

/// Compact performance telemetry bar displaying live CPU sparkline, memory, network rates, and compositor FPS.
#[derive(Clone, PartialEq)]
pub struct PerformanceMonitorBar {
    stats_override: Option<TabPerformanceStats>,
    key: DiffKey,
}

impl KeyExt for PerformanceMonitorBar {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Default for PerformanceMonitorBar {
    fn default() -> Self {
        Self::new()
    }
}

impl PerformanceMonitorBar {
    pub fn new() -> Self {
        Self {
            stats_override: None,
            key: DiffKey::None,
        }
    }

    pub fn with_stats(stats: TabPerformanceStats) -> Self {
        Self {
            stats_override: Some(stats),
            key: DiffKey::None,
        }
    }
}

fn cpu_tone_color(theme: &crate::ui::theme::ResolvedTheme, cpu: f64) -> Color {
    if cpu >= 80.0 {
        theme.color(ThemeRole::Danger)
    } else if cpu >= 40.0 {
        theme.color(ThemeRole::Warning)
    } else {
        theme.color(ThemeRole::Accent)
    }
}

impl Component for PerformanceMonitorBar {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();

        let (visible, stats) = if let Some(stats) = &self.stats_override {
            (true, stats.clone())
        } else {
            use crate::ui::core_view::SliceMask;
            // Subscribe only to DEVTOOLS while hidden so tab switches and page stats never re-render this bar.
            let enabled = core
                .read_slices(SliceMask::DEVTOOLS)
                .devtools
                .shows_tab_performance_monitor;
            if !enabled {
                return rect().width(Size::px(0.0)).height(Size::px(0.0)).into_element();
            }
            let model = core.read_slices(SliceMask::TABS | SliceMask::PAGE);
            let stats = model
                .active_tab
                .and_then(|id| model.tab_performance_stats.get(&id).cloned())
                .unwrap_or_default();
            (true, stats)
        };

        if !visible {
            return rect().width(Size::px(0.0)).height(Size::px(0.0)).into_element();
        }

        let shared = stats.other_tabs_sharing_processes > 0;
        let cpu_str = stats
            .cpu_percent
            .map(|c| format!("{c:.1}%{}", if shared { "*" } else { "" }))
            .unwrap_or_else(|| "—".to_string());
        let mem_str = stats
            .memory_bytes
            .map(|b| {
                format!(
                    "{}{}",
                    TabPerformanceStats::format_bytes_decimal(b),
                    if shared { "*" } else { "" }
                )
            })
            .unwrap_or_else(|| "—".to_string());
        let peak_str = stats
            .peak_memory_bytes
            .map(|b| {
                format!(
                    "{}{}",
                    TabPerformanceStats::format_bytes_decimal(b),
                    if shared { "*" } else { "" }
                )
            })
            .unwrap_or_else(|| "—".to_string());
        let down_str = TabPerformanceStats::format_rate(stats.download_bytes_per_second);
        let up_str = TabPerformanceStats::format_rate(stats.upload_bytes_per_second);
        let fps_str = stats
            .frames_per_second
            .map(|f| format!("{:.0}", f.round()))
            .unwrap_or_else(|| "—".to_string());

        let spark_bg = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(26, 255, 255, 255),
            ResolvedScheme::Light => Color::from_argb(18, 0, 0, 0),
        };
        let divider = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(28, 255, 255, 255),
            ResolvedScheme::Light => Color::from_argb(24, 0, 0, 0),
        };

        // Render up to 16 recent CPU samples as a crisp mini sparkline bar chart (48x14px).
        let samples: Vec<f64> = if stats.cpu_history.is_empty() {
            vec![0.0; 12]
        } else {
            let take_from = stats.cpu_history.len().saturating_sub(16);
            stats.cpu_history[take_from..].to_vec()
        };
        let max_sample = samples.iter().copied().fold(25.0_f64, f64::max).max(1.0);
        let bars: Vec<Element> = samples
            .iter()
            .enumerate()
            .map(|(i, &val)| {
                let frac = (val / max_sample).clamp(0.08, 1.0) as f32;
                let h = (frac * 12.0).max(1.5);
                rect()
                    .key(i)
                    .width(Size::px(2.0))
                    .height(Size::px(h))
                    .corner_radius(CornerRadius::new_all(1.0))
                    .background(cpu_tone_color(&theme, val))
                    .into_element()
            })
            .collect();

        let metric = |label_text: &'static str, value_text: String, accent_val: Option<Color>| -> Element {
            rect()
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(4.0)
                .child(
                    label()
                        .text(label_text)
                        .font_size(10.5)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .color(theme.color(ThemeRole::TextMuted))
                        .max_lines(1),
                )
                .child(
                    label()
                        .text(value_text)
                        .font_size(11.5)
                        .font_weight(FontWeight::MEDIUM)
                        .font_family("monospace")
                        .color(accent_val.unwrap_or_else(|| theme.color(ThemeRole::Text)))
                        .max_lines(1),
                )
                .into_element()
        };

        let sep = || -> Element {
            rect()
                .width(Size::px(1.0))
                .height(Size::px(12.0))
                .background(divider)
                .into_element()
        };

        let shared_note = shared.then(|| {
            let n = stats.other_tabs_sharing_processes;
            let suffix = if n == 1 { "other tab" } else { "other tabs" };
            format!("* shared with {n} {suffix}")
        });

        rect()
            .width(Size::fill())
            .padding(Gaps::new(3.0, 8.0, 2.0, 8.0))
            .child(
                surface_glass(8.0).elevated(false).width(Size::fill()).child(
                    rect()
                        .width(Size::fill())
                        .height(Size::px(26.0))
                        .padding(Gaps::new(0.0, 10.0, 0.0, 10.0))
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(10.0)
                        .child(
                            Icon::new("performance")
                                .size(IconSize::Small)
                                .role(ThemeRole::TextMuted),
                        )
                        .child(
                            rect()
                                .width(Size::px(48.0))
                                .height(Size::px(14.0))
                                .padding(Gaps::new(1.0, 2.0, 1.0, 2.0))
                                .corner_radius(CornerRadius::new_all(3.0))
                                .background(spark_bg)
                                .direction(Direction::Horizontal)
                                .main_align(Alignment::End)
                                .cross_align(Alignment::End)
                                .spacing(1.0)
                                .children(bars),
                        )
                        .child(metric(
                            "CPU",
                            cpu_str,
                            stats.cpu_percent.map(|c| cpu_tone_color(&theme, c)),
                        ))
                        .child(sep())
                        .child(metric("MEM", mem_str, None))
                        .child(sep())
                        .child(metric("PEAK", peak_str, None))
                        .child(sep())
                        .child(metric("↓", down_str, None))
                        .child(sep())
                        .child(metric("↑", up_str, None))
                        .child(sep())
                        .child(metric("FPS", fps_str, None))
                        .child(rect().width(Size::flex(1.0)))
                        .maybe_child(shared_note.map(|note| {
                            label()
                                .text(note)
                                .font_size(10.5)
                                .color(theme.color(ThemeRole::TextMuted))
                                .max_lines(1)
                        })),
                ),
            )
            .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
