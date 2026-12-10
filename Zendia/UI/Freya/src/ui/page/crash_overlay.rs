/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Full-surface Liquid Glass crash overlay rendered on top of a crashed [`PageSurface`], supporting out-of-memory
//! notices, normal tab crash recovery, and embedded crash-report review and upload.

use crate::ui::core_view::use_core;
use crate::ui::devtools::{CrashReportReviewCard, GlassActionButton, GlassActionTone};
use crate::ui::kit::liquid::use_glass_linger;
use crate::ui::kit::popup_presence::use_last_some;
use crate::ui::kit::{Icon, IconSize, surface_glass};
use crate::ui::theme::{ResolvedScheme, ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::crash_reports::TabCrashOverlay;
use zendia_browser_core::model::TabId;

/// Overlay shown over a tab's page surface whenever its WebContent process crashes or hits the memory limit.
#[derive(Clone, PartialEq)]
pub struct CrashOverlay {
    tab_id: Option<TabId>,
    overlay_override: Option<TabCrashOverlay>,
    key: DiffKey,
}

impl KeyExt for CrashOverlay {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl CrashOverlay {
    pub fn new(tab_id: TabId) -> Self {
        Self {
            tab_id: Some(tab_id),
            overlay_override: None,
            key: DiffKey::None,
        }
    }

    /// Gallery fixture constructor displaying a static [`TabCrashOverlay`] snapshot.
    pub fn with_overlay(overlay: TabCrashOverlay) -> Self {
        Self {
            tab_id: None,
            overlay_override: Some(overlay),
            key: DiffKey::None,
        }
    }
}

impl Component for CrashOverlay {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();

        let overlay = if let Some(ov) = &self.overlay_override {
            Some(ov.clone())
        } else if let Some(tab_id) = self.tab_id {
            core.model()
                .read()
                .tab_crash_overlays
                .get(&tab_id)
                .filter(|o| o.active)
                .cloned()
        } else {
            None
        };

        // After Reload it stays while its glass dematerializes (`LiquidGlassEverywhere.md`, "Every popup moves").
        let open = overlay.is_some();
        let mounted = use_glass_linger(open);
        let last = use_last_some(&overlay);
        let Some(overlay) = last.filter(|_| mounted) else {
            return rect().into_element();
        };

        let backdrop = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(232, 16, 18, 24),
            ResolvedScheme::Light => Color::from_argb(238, 242, 244, 248),
        };
        let badge_bg = if overlay.is_for_memory_limit {
            theme.rgba(ThemeRole::Warning).with_alpha(0.16).to_color()
        } else {
            theme.rgba(ThemeRole::Danger).with_alpha(0.16).to_color()
        };
        let badge_role = if overlay.is_for_memory_limit {
            ThemeRole::Warning
        } else {
            ThemeRole::Danger
        };

        let heading = if overlay.is_for_memory_limit {
            "This tab ran out of memory"
        } else {
            "This tab has crashed"
        };

        let subtitle = if overlay.is_for_memory_limit {
            "Zendia unloaded this page because it exceeded the tab memory limit. Reload to try again."
        } else if overlay.report.is_some() {
            "Something went wrong while displaying this page. You can review and send a crash report below, or reload right away."
        } else {
            "Something went wrong while displaying this page. Reloading usually restores it."
        };

        let tab_id = self.tab_id;
        let reload_core = core.clone();
        let has_report = overlay.report.is_some();

        let card_content = rect()
            .width(Size::px(if has_report { 560.0 } else { 440.0 }))
            .padding(Gaps::new(22.0, 24.0, 22.0, 24.0))
            .spacing(14.0)
            // Icon + title + URL header
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(14.0)
                    .child(
                        rect()
                            .width(Size::px(44.0))
                            .height(Size::px(44.0))
                            .corner_radius(CornerRadius::new_all(12.0))
                            .background(badge_bg)
                            .center()
                            .child(Icon::new("page-crashed").size(IconSize::Large).role(badge_role)),
                    )
                    .child(
                        rect()
                            .width(Size::flex(1.0))
                            .spacing(3.0)
                            .child(
                                label()
                                    .text(heading)
                                    .font_size(17.0)
                                    .font_weight(FontWeight::SEMI_BOLD)
                                    .color(theme.color(ThemeRole::Text)),
                            )
                            .maybe_child((!overlay.failed_url.is_empty()).then(|| {
                                label()
                                    .text(overlay.failed_url.clone())
                                    .font_size(11.5)
                                    .font_family("monospace")
                                    .color(theme.color(ThemeRole::TextMuted))
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis)
                            })),
                    ),
            )
            .child(
                label()
                    .text(subtitle)
                    .font_size(12.5)
                    .color(theme.color(ThemeRole::TextMuted)),
            )
            // Embedded CrashReportReview when a saved crash report is available; otherwise simple Reload CTA
            .child(if let Some(report) = overlay.report {
                CrashReportReviewCard::new(report, overlay.status)
                    .tab_id(tab_id)
                    .website_hint(
                        overlay
                            .crash_report_website
                            .or_else(|| (!overlay.failed_url.is_empty()).then_some(overlay.failed_url.clone())),
                    )
                    .show_reload(true)
                    .into_element()
            } else {
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::End)
                    .spacing(8.0)
                    .child(
                        GlassActionButton::new("Reload page")
                            .icon("reload")
                            .tone(GlassActionTone::Primary)
                            .on_press(move |_| {
                                reload_core.invoke_or_log(Command::NavigationReload {
                                    tab_id,
                                    bypass_cache: false,
                                });
                            }),
                    )
                    .into_element()
            });

        let overlay_root = rect()
            .width(Size::percent(100.0))
            .height(Size::percent(100.0))
            .background(if open { backdrop } else { Color::TRANSPARENT })
            .interactive(if open { Interactive::Yes } else { Interactive::No })
            .center()
            .padding(Gaps::new(24.0, 24.0, 24.0, 24.0))
            .child(surface_glass(16.0).shown(open).child(card_content));

        if self.overlay_override.is_some() {
            overlay_root.into_element()
        } else {
            overlay_root
                .position(Position::new_absolute().left(0.0).top(0.0))
                .layer(Layer::Relative(20))
                .into_element()
        }
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
